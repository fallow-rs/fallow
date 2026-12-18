//! Persisted cache for the plugin detection and script analysis prelude stage.
//!
//! Stores [`AggregatedPluginResult`] (including plugin config diagnostics and
//! script-stage outputs) keyed by a complete input manifest:
//! - binary and cache schema version (`PLUGIN_SCRIPT_CACHE_VERSION`);
//! - plugin/script-affecting fields of [`fallow_config::ResolvedConfig`];
//! - workspace `(name, root)` list, discovered file paths, and config candidates;
//! - every file read, directory listed, and negative probe observed while
//!   running plugins and scripts, plus root/workspace manifests, lockfiles, and
//!   install markers.
//!
//! Validation uses settled [`SourceFingerprint`] metadata first (one `lstat`
//! per watched entry) and falls back to `xxh3_64` content or directory-entry
//! hashing whenever a timestamp is unsettled, a symlink is present, or metadata
//! changed. Any mismatch, missing entry, or unreadable file falls back cleanly
//! to full plugin and script execution.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Instant;

use fallow_config::{
    AutoImportKind, AutoImportRule, EntryPointRole, JsxImportSourceRule, ResolvedConfig,
    ScopedUsedClassMemberRule, UsedClassMemberRule, WorkspaceInfo,
};
use fallow_graph::resolve::{ScopedPathAlias, WildcardAlias};
use fallow_io::path_guard::CacheTarget;
use fallow_types::discover::DiscoveredFile;
use fallow_types::semantic::SemanticFrameworkContract;
use fallow_types::source_fingerprint::SourceFingerprint;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_64;

use crate::PluginScriptInput;
use crate::discover::project_read::{RecordedReadTrace, TracedWarning};
use crate::plugins::registry::{JsxPackageCreditRule, TsconfigJsxDir};
use crate::plugins::{
    AggregatedPluginResult, CheckedAliasPrefix, DependencyReference, FederationSource,
    FederationSourceTarget, PathRule, PluginConfigDiagnostic, PluginToolingDependencies,
    PluginUsedExportRule, ProductionOutputBundling, ProvidedDependencyRule, RequiredDependency,
    VirtualModuleProviderRule,
};
use crate::scripts::DependencyBinaries;

/// On-disk schema version for the plugin and script stage cache.
const PLUGIN_SCRIPT_CACHE_VERSION: u32 = 4002;

/// Filename of the persisted plugin and script cache inside the cache directory.
const PLUGIN_SCRIPT_CACHE_FILE: &str = "plugin-script-cache.bin";

/// Framing magic identifying a plugin and script cache file.
const PLUGIN_SCRIPT_CACHE_MAGIC: [u8; 4] = *b"FLWP";

/// Bytes added by the framing header: 4-byte magic plus little-endian `u32` version.
const PLUGIN_SCRIPT_CACHE_HEADER_LEN: usize = PLUGIN_SCRIPT_CACHE_MAGIC.len() + 4;

/// Maximum cache file size accepted on load (256 MiB).
const MAX_PLUGIN_SCRIPT_CACHE_SIZE: u64 = 256 * 1024 * 1024;

/// Manifests always watched at the project root and each workspace root.
const PACKAGE_MANIFESTS: &[&str] = &["package.json", "deno.json", "deno.jsonc"];

/// Lockfiles and install markers watched so dependency installs invalidate
/// cached binary maps and plugin tooling state.
const INSTALL_STATE_FILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "node_modules/.package-lock.json",
    "node_modules/.pnpm/lock.yaml",
    "node_modules/.yarn-state.yml",
    "node_modules/.yarn-integrity",
    ".pnp.cjs",
    ".pnp.data.json",
];

#[derive(Serialize, Deserialize)]
struct PluginScriptCacheStore {
    version: u32,
    manifest: PluginScriptCacheManifest,
    result: CachedAggregatedPluginResult,
    warnings: Vec<TracedWarning>,
}

#[derive(Serialize, Deserialize)]
struct PluginScriptCacheManifest {
    fallow_version: String,
    config_digest: u64,
    workspaces_digest: u64,
    discovered_files_digest: u64,
    config_candidates_digest: u64,
    watched_files: Vec<WatchedFileEntry>,
    watched_dirs: Vec<WatchedDirEntry>,
    watched_dir_exists: Vec<String>,
    watched_file_exists: Vec<String>,
    watched_missing: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct WatchedFileEntry {
    path: String,
    fingerprint: SourceFingerprint,
    content_hash: u64,
    is_symlink: bool,
    symlink_target: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct WatchedDirEntry {
    path: String,
    state: Option<WatchedDirState>,
}

#[derive(Serialize, Deserialize)]
struct WatchedDirState {
    fingerprint: SourceFingerprint,
    entries_hash: u64,
}

/// Attempt to load and validate the cached plugin and script stage result.
///
/// Returns `Some((result, elapsed_ms))` only when every manifest input matches
/// the current workspace state. Returns `None` on cache disable, absence,
/// version mismatch, corruption, or any invalidated input.
pub fn try_load(input: &PluginScriptInput<'_>) -> Option<(AggregatedPluginResult, f64)> {
    if input.config.no_cache() {
        return None;
    }
    let started = Instant::now();
    let store = load_store(input.config.cache_target())?;
    if !manifest_matches(&store.manifest, input) {
        return None;
    }
    let result = store.result.into_runtime();
    replay_traced_warnings(&store.warnings);
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    tracing::debug!(
        elapsed_ms,
        watched_files = store.manifest.watched_files.len(),
        watched_dirs = store.manifest.watched_dirs.len(),
        "Plugin and script stage cache hit"
    );
    Some((result, elapsed_ms))
}

fn replay_traced_warnings(warnings: &[TracedWarning]) {
    for warning in warnings {
        let emit = warning
            .dedupe_key
            .as_ref()
            .is_none_or(|key| crate::plugins::registry::should_warn(key.clone()));
        if emit {
            tracing::warn!("{}", warning.message);
        }
    }
}

/// Persist the plugin and script stage result alongside its complete input
/// manifest, best-effort.
pub fn save(
    input: &PluginScriptInput<'_>,
    result: &AggregatedPluginResult,
    trace: RecordedReadTrace,
    read_started_ns: u64,
) {
    if input.config.no_cache() {
        return;
    }
    let target = input.config.cache_target();
    if target
        .check(&target.dir().join(PLUGIN_SCRIPT_CACHE_FILE))
        .is_err()
    {
        return;
    }
    let warnings = trace.warnings.clone();
    // Build and verify the manifest before creating `.fallow/` so `config.root`
    // is never mutated before its mid-run modification check.
    let Some(manifest) = build_manifest(input, result, trace, read_started_ns) else {
        tracing::debug!("Skipped plugin and script cache save: input snapshot incomplete");
        return;
    };
    let Some(cached_result) = CachedAggregatedPluginResult::from_runtime(result) else {
        tracing::debug!("Skipped plugin and script cache save: unsupported runtime field");
        return;
    };
    let _ = target.write_gitignore();
    let store = PluginScriptCacheStore {
        version: PLUGIN_SCRIPT_CACHE_VERSION,
        manifest,
        result: cached_result,
        warnings,
    };
    save_store(&store, target);
}

fn load_store(target: CacheTarget<'_>) -> Option<PluginScriptCacheStore> {
    let data = target
        .read_file(PLUGIN_SCRIPT_CACHE_FILE, MAX_PLUGIN_SCRIPT_CACHE_SIZE)
        .ok()?;
    let payload = read_header(&data)?;
    let store: PluginScriptCacheStore = match postcard::from_bytes(payload) {
        Ok(store) => store,
        Err(error) => {
            tracing::debug!("Failed to decode plugin and script cache: {error}");
            return None;
        }
    };
    (store.version == PLUGIN_SCRIPT_CACHE_VERSION).then_some(store)
}

fn save_store(store: &PluginScriptCacheStore, target: CacheTarget<'_>) {
    if target
        .check(&target.dir().join(PLUGIN_SCRIPT_CACHE_FILE))
        .is_err()
    {
        return;
    }
    let _ = target.write_gitignore();
    let Ok(encoded) = postcard::to_allocvec(store) else {
        tracing::debug!("Failed to encode plugin and script cache");
        return;
    };
    if let Err(error) =
        target.write_file(PLUGIN_SCRIPT_CACHE_FILE, &framed(store.version, &encoded))
    {
        tracing::debug!("Failed to write plugin and script cache: {error}");
    }
}

fn framed(version: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PLUGIN_SCRIPT_CACHE_HEADER_LEN + payload.len());
    out.extend_from_slice(&PLUGIN_SCRIPT_CACHE_MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn read_header(data: &[u8]) -> Option<&[u8]> {
    let (header, payload) = data.split_at_checked(PLUGIN_SCRIPT_CACHE_HEADER_LEN)?;
    let (magic, version_bytes) = header.split_at(PLUGIN_SCRIPT_CACHE_MAGIC.len());
    if magic != PLUGIN_SCRIPT_CACHE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(version_bytes.try_into().ok()?);
    (version == PLUGIN_SCRIPT_CACHE_VERSION).then_some(payload)
}

fn manifest_matches(manifest: &PluginScriptCacheManifest, input: &PluginScriptInput<'_>) -> bool {
    if manifest.fallow_version != env!("CARGO_PKG_VERSION") {
        return false;
    }
    if manifest.config_digest != compute_config_digest(input.config) {
        return false;
    }
    if manifest.workspaces_digest != compute_workspaces_digest(input.workspaces) {
        return false;
    }
    if manifest.discovered_files_digest != compute_discovered_files_digest(input.files) {
        return false;
    }
    if manifest.config_candidates_digest != compute_paths_digest(input.config_candidates) {
        return false;
    }

    let files_valid = manifest.watched_files.par_iter().all(validate_watched_file);
    if !files_valid {
        return false;
    }

    let dirs_valid = manifest.watched_dirs.par_iter().all(validate_watched_dir);
    if !dirs_valid {
        return false;
    }

    let dir_exists_valid = manifest
        .watched_dir_exists
        .par_iter()
        .all(|path| Path::new(path).is_dir());
    if !dir_exists_valid {
        return false;
    }

    let file_exists_valid = manifest
        .watched_file_exists
        .par_iter()
        .all(|path| Path::new(path).is_file());
    if !file_exists_valid {
        return false;
    }

    manifest
        .watched_missing
        .par_iter()
        .all(|path| match std::fs::symlink_metadata(path) {
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            Ok(_) => false,
        })
}

fn validate_watched_file(entry: &WatchedFileEntry) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(&entry.path) else {
        return false;
    };
    let is_symlink = meta.file_type().is_symlink();
    if is_symlink != entry.is_symlink {
        return false;
    }
    if is_symlink {
        let Ok(target) = std::fs::read_link(&entry.path) else {
            return false;
        };
        if entry.symlink_target.as_deref() != target.to_str() {
            return false;
        }
        let Ok(target_meta) = std::fs::metadata(&entry.path) else {
            return false;
        };
        if !target_meta.is_file() {
            return false;
        }
        let current_fp = SourceFingerprint::from_metadata(&target_meta);
        if entry.fingerprint.is_trustworthy_without_content() && current_fp == entry.fingerprint {
            return true;
        }
        if current_fp.file_size != entry.fingerprint.file_size {
            return false;
        }
        return std::fs::read(&entry.path).is_ok_and(|bytes| xxh3_64(&bytes) == entry.content_hash);
    }

    if !meta.is_file() {
        return false;
    }
    let current_fp = SourceFingerprint::from_metadata(&meta);
    if entry.fingerprint.is_trustworthy_without_content() && current_fp == entry.fingerprint {
        return true;
    }
    if current_fp.file_size != entry.fingerprint.file_size {
        return false;
    }
    std::fs::read(&entry.path).is_ok_and(|bytes| xxh3_64(&bytes) == entry.content_hash)
}

fn validate_watched_dir(entry: &WatchedDirEntry) -> bool {
    match std::fs::symlink_metadata(&entry.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => entry.state.is_none(),
        Err(_) => false,
        Ok(meta) => {
            let Some(saved) = entry.state.as_ref() else {
                return false;
            };
            if meta.file_type().is_symlink() {
                let Ok(target_meta) = std::fs::metadata(&entry.path) else {
                    return false;
                };
                if !target_meta.is_dir() {
                    return false;
                }
                return hash_dir_entries(Path::new(&entry.path))
                    .is_some_and(|hash| hash == saved.entries_hash);
            }
            if !meta.is_dir() {
                return false;
            }
            let current_fp = SourceFingerprint::from_metadata(&meta);
            if saved.fingerprint.is_trustworthy_without_content() && current_fp == saved.fingerprint
            {
                return true;
            }
            hash_dir_entries(Path::new(&entry.path)).is_some_and(|hash| hash == saved.entries_hash)
        }
    }
}

fn collect_explicit_watched_paths(
    input: &PluginScriptInput<'_>,
    result: &AggregatedPluginResult,
    dir_set: &mut FxHashSet<PathBuf>,
    file_map: &mut FxHashMap<PathBuf, Option<u64>>,
    missing_set: &mut FxHashSet<PathBuf>,
) {
    let all_roots = std::iter::once(input.config.root.as_path())
        .chain(input.workspaces.iter().map(|ws| ws.root.as_path()));

    for dir in all_roots {
        dir_set.insert(dir.to_path_buf());
        dir_set.insert(dir.join("node_modules"));
        dir_set.insert(dir.join("node_modules/.bin"));
        for rel in PACKAGE_MANIFESTS.iter().chain(INSTALL_STATE_FILES) {
            let path = dir.join(rel);
            if path.is_file() {
                file_map.entry(path).or_insert(None);
            } else {
                missing_set.insert(path);
            }
        }
    }

    let pnpm_ws = input.config.root.join("pnpm-workspace.yaml");
    if pnpm_ws.is_file() {
        file_map.entry(pnpm_ws).or_insert(None);
    } else {
        missing_set.insert(pnpm_ws);
    }

    for path in result
        .resolved_config_files
        .iter()
        .chain(&result.tsconfig_references)
        .chain(&result.tsconfig_script_targets)
    {
        file_map.entry(path.clone()).or_insert(None);
    }
    for jsx_dir in &result.tsconfig_jsx_dirs {
        file_map.entry(jsx_dir.config_path.clone()).or_insert(None);
    }
}

fn build_manifest(
    input: &PluginScriptInput<'_>,
    result: &AggregatedPluginResult,
    trace: RecordedReadTrace,
    read_started_ns: u64,
) -> Option<PluginScriptCacheManifest> {
    if trace.poisoned || read_started_ns == 0 {
        return None;
    }
    let cache_dir = &input.config.cache_dir;
    let mut dir_set: FxHashSet<PathBuf> = trace
        .dirs
        .into_iter()
        .filter(|path| !path.starts_with(cache_dir))
        .collect();
    let mut file_map: FxHashMap<PathBuf, Option<u64>> = trace
        .files
        .into_iter()
        .filter(|(path, _)| !path.starts_with(cache_dir))
        .collect();
    let mut missing_set: FxHashSet<PathBuf> = trace
        .missing
        .into_iter()
        .filter(|path| !path.starts_with(cache_dir))
        .collect();
    collect_explicit_watched_paths(input, result, &mut dir_set, &mut file_map, &mut missing_set);

    let mut sorted_files: Vec<(PathBuf, Option<u64>)> =
        file_map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    sorted_files.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    let watched_files: Vec<WatchedFileEntry> = sorted_files
        .par_iter()
        .map(|(path, observed)| snapshot_watched_file(path, *observed, read_started_ns))
        .collect::<Option<Vec<_>>>()?;

    let mut sorted_dirs: Vec<PathBuf> = dir_set.iter().cloned().collect();
    sorted_dirs.sort_unstable();
    let watched_dirs: Vec<WatchedDirEntry> = sorted_dirs
        .par_iter()
        .map(|path| snapshot_watched_dir(path, read_started_ns))
        .collect::<Option<Vec<_>>>()?;

    let existing_watched_dirs: FxHashSet<&Path> = watched_dirs
        .iter()
        .filter(|entry| entry.state.is_some())
        .map(|entry| Path::new(entry.path.as_str()))
        .collect();

    let watched_dir_exists =
        verify_unmodified_present_paths(trace.dir_exists, &dir_set, true, read_started_ns)?;
    let watched_file_exists =
        verify_unmodified_present_paths(trace.file_exists, &file_map, false, read_started_ns)?;
    let watched_missing =
        verify_still_missing_paths(missing_set, &file_map, &dir_set, &existing_watched_dirs)?;

    Some(PluginScriptCacheManifest {
        fallow_version: env!("CARGO_PKG_VERSION").to_owned(),
        config_digest: compute_config_digest(input.config),
        workspaces_digest: compute_workspaces_digest(input.workspaces),
        discovered_files_digest: compute_discovered_files_digest(input.files),
        config_candidates_digest: compute_paths_digest(input.config_candidates),
        watched_files,
        watched_dirs,
        watched_dir_exists,
        watched_file_exists,
        watched_missing,
    })
}

fn modified_during_run(fp: SourceFingerprint, read_started_ns: u64) -> bool {
    fp.mtime_ns >= read_started_ns || fp.ctime_ns >= read_started_ns
}

fn verify_unmodified_present_paths<S>(
    paths: Vec<PathBuf>,
    already_watched: &impl PathLookup<S>,
    expect_dir: bool,
    read_started_ns: u64,
) -> Option<Vec<String>> {
    let mut kept = Vec::new();
    for path in paths {
        if already_watched.contains_path(&path) {
            continue;
        }
        let meta = std::fs::metadata(&path).ok()?;
        let kind_ok = if expect_dir {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !kind_ok || modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns)
        {
            return None;
        }
        kept.push(path_to_utf8(&path)?);
    }
    kept.sort_unstable();
    kept.dedup();
    Some(kept)
}

trait PathLookup<S> {
    fn contains_path(&self, path: &Path) -> bool;
}

impl PathLookup<()> for FxHashSet<PathBuf> {
    fn contains_path(&self, path: &Path) -> bool {
        self.contains(path)
    }
}

impl<V> PathLookup<V> for FxHashMap<PathBuf, V> {
    fn contains_path(&self, path: &Path) -> bool {
        self.contains_key(path)
    }
}

fn verify_still_missing_paths(
    missing_set: FxHashSet<PathBuf>,
    file_map: &FxHashMap<PathBuf, Option<u64>>,
    dir_set: &FxHashSet<PathBuf>,
    existing_watched_dirs: &FxHashSet<&Path>,
) -> Option<Vec<String>> {
    let mut kept = Vec::new();
    for path in missing_set {
        if file_map.contains_key(&path) || dir_set.contains(&path) {
            continue;
        }
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
        if path
            .parent()
            .is_some_and(|parent| existing_watched_dirs.contains(parent))
        {
            continue;
        }
        kept.push(path_to_utf8(&path)?);
    }
    kept.sort_unstable();
    kept.dedup();
    Some(kept)
}

fn snapshot_watched_file(
    path: &Path,
    observed_hash: Option<u64>,
    read_started_ns: u64,
) -> Option<WatchedFileEntry> {
    let path_str = path_to_utf8(path)?;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let is_symlink = meta.file_type().is_symlink();
    let (target_meta, symlink_target) = if is_symlink {
        let target = std::fs::read_link(path).ok()?;
        let target_str = path_to_utf8(&target)?;
        let target_meta = std::fs::metadata(path).ok()?;
        (target_meta, Some(target_str))
    } else {
        (meta, None)
    };
    if !target_meta.is_file() {
        return None;
    }
    let raw_fp = SourceFingerprint::from_metadata(&target_meta);
    if modified_during_run(raw_fp, read_started_ns) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let content_hash = xxh3_64(&bytes);
    if let Some(expected) = observed_hash
        && content_hash != expected
    {
        return None;
    }
    let fingerprint = raw_fp.for_content_read_at(read_started_ns);
    Some(WatchedFileEntry {
        path: path_str,
        fingerprint,
        content_hash,
        is_symlink,
        symlink_target,
    })
}

fn snapshot_watched_dir(path: &Path, read_started_ns: u64) -> Option<WatchedDirEntry> {
    let path_str = path_to_utf8(path)?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(WatchedDirEntry {
            path: path_str,
            state: None,
        }),
        Err(_) => None,
        Ok(meta) => {
            let effective_meta = if meta.file_type().is_symlink() {
                std::fs::metadata(path).ok()?
            } else {
                meta
            };
            if !effective_meta.is_dir() {
                return None;
            }
            let raw_fp = SourceFingerprint::from_metadata(&effective_meta);
            if modified_during_run(raw_fp, read_started_ns) {
                return None;
            }
            let entries_hash = hash_dir_entries(path)?;
            let fingerprint = raw_fp.for_content_read_at(read_started_ns);
            Some(WatchedDirEntry {
                path: path_str,
                state: Some(WatchedDirState {
                    fingerprint,
                    entries_hash,
                }),
            })
        }
    }
}

fn hash_dir_entries(dir: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut items: Vec<(Vec<u8>, u8)> = Vec::new();
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name().into_encoded_bytes();
        if name == b".fallow" {
            continue;
        }
        let kind_tag = entry.file_type().map_or(0, |ft| {
            if ft.is_symlink() {
                1
            } else if ft.is_dir() {
                2
            } else {
                3
            }
        });
        items.push((name, kind_tag));
    }
    items.sort_unstable();
    let mut buf = Vec::with_capacity(items.len() * 24);
    for (name, kind_tag) in items {
        buf.extend_from_slice(&(name.len() as u32).to_le_bytes());
        buf.extend_from_slice(&name);
        buf.push(kind_tag);
    }
    Some(xxh3_64(&buf))
}

fn compute_config_digest(config: &ResolvedConfig) -> u64 {
    let mut hasher = FxHasher::default();
    config.root.hash(&mut hasher);
    fallow_config::project_scope_base(&config.root).hash(&mut hasher);
    config.production().hash(&mut hasher);
    config.auto_imports().hash(&mut hasher);
    config.cache_config_hash.hash(&mut hasher);
    config.user_ignore_pattern_count.hash(&mut hasher);
    config.ignore_patterns.user_patterns().hash(&mut hasher);
    config.ignore_workspaces.patterns().hash(&mut hasher);
    config.ignore_command_entries.hash(&mut hasher);
    config.external_plugins.len().hash(&mut hasher);
    for plugin in &config.external_plugins {
        if let Ok(bytes) = postcard::to_allocvec(plugin) {
            bytes.hash(&mut hasher);
        } else {
            plugin.name.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn compute_workspaces_digest(workspaces: &[WorkspaceInfo]) -> u64 {
    let mut keys: Vec<(&str, &Path)> = workspaces
        .iter()
        .map(|ws| (ws.name.as_str(), ws.root.as_path()))
        .collect();
    keys.sort_unstable();
    let mut hasher = FxHasher::default();
    keys.len().hash(&mut hasher);
    for key in keys {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

fn compute_discovered_files_digest(files: &[DiscoveredFile]) -> u64 {
    let mut paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    paths.sort_unstable();
    let mut hasher = FxHasher::default();
    paths.len().hash(&mut hasher);
    for path in paths {
        path.hash(&mut hasher);
    }
    hasher.finish()
}

fn compute_paths_digest(paths: &[PathBuf]) -> u64 {
    let mut refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    refs.sort_unstable();
    let mut hasher = FxHasher::default();
    refs.len().hash(&mut hasher);
    for path in refs {
        path.hash(&mut hasher);
    }
    hasher.finish()
}

fn path_to_utf8(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

fn opt_path_to_utf8(path: Option<&Path>) -> Result<Option<String>, ()> {
    path.map(|p| path_to_utf8(p).ok_or(())).transpose()
}

fn paths_to_utf8(paths: &[PathBuf]) -> Option<Vec<String>> {
    paths.iter().map(|path| path_to_utf8(path)).collect()
}

fn path_pairs_to_utf8(pairs: &[(PathBuf, String)]) -> Option<Vec<(String, String)>> {
    pairs
        .iter()
        .map(|(path, label)| Some((path_to_utf8(path)?, label.clone())))
        .collect()
}

fn utf8_to_paths(paths: Vec<String>) -> Vec<PathBuf> {
    paths.into_iter().map(PathBuf::from).collect()
}

fn utf8_pairs_to_paths(pairs: Vec<(String, String)>) -> Vec<(PathBuf, String)> {
    pairs
        .into_iter()
        .map(|(path, label)| (PathBuf::from(path), label))
        .collect()
}

#[derive(Serialize, Deserialize)]
struct CachedDependencyBinaries {
    root: String,
    bin_map: Vec<(String, String)>,
    declared_packages: Vec<String>,
}

impl CachedDependencyBinaries {
    fn from_runtime(bins: &DependencyBinaries) -> Option<Self> {
        let mut bin_map: Vec<(String, String)> = bins
            .bin_map()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        bin_map.sort_unstable();
        let mut declared_packages: Vec<String> = bins.declared_packages().iter().cloned().collect();
        declared_packages.sort_unstable();
        Some(Self {
            root: path_to_utf8(bins.root())?,
            bin_map,
            declared_packages,
        })
    }

    fn into_runtime(self) -> DependencyBinaries {
        let bin_map: FxHashMap<String, String> = self.bin_map.into_iter().collect();
        let declared_packages: FxHashSet<String> = self.declared_packages.into_iter().collect();
        DependencyBinaries::new(PathBuf::from(self.root), bin_map, declared_packages)
    }
}

#[derive(Serialize, Deserialize)]
struct CachedDependencyReference {
    name: String,
    plugin: String,
    config: Option<String>,
    manifest: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedPluginToolingDependencies {
    plugin: String,
    dependencies: Vec<String>,
    references: Vec<String>,
    own_config: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedPluginConfigDiagnostic {
    config_path: String,
    plugin: String,
    key: String,
    reason: String,
    effect: crate::plugins::PluginConfigEffect,
}

#[derive(Serialize, Deserialize)]
struct CachedTsconfigJsxDir {
    dir: String,
    config_path: String,
    automatic_react: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedScopedPathAlias {
    scope: String,
    prefix: String,
    replacement: String,
}

#[derive(Serialize, Deserialize)]
struct CachedWildcardAlias {
    scope: String,
    find_prefix: String,
    find_suffix: String,
    target_prefix: String,
    target_suffix: String,
}

#[derive(Serialize, Deserialize)]
enum CachedAutoImportKind {
    Named,
    Default,
    DefaultComponent,
}

#[derive(Serialize, Deserialize)]
struct CachedAutoImportRule {
    name: String,
    source: String,
    kind: CachedAutoImportKind,
    scope: Vec<String>,
}

#[derive(Serialize, Deserialize)]
enum CachedUsedClassMemberRule {
    Name(String),
    Scoped {
        extends: Option<String>,
        implements: Option<String>,
        members: Vec<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct CachedJsxImportSourceRule {
    source: String,
    config_dir: String,
    include: Vec<String>,
    exclude: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedJsxPackageCreditRule {
    rule: CachedJsxImportSourceRule,
    plugin: String,
    config_path: String,
}

#[derive(Serialize, Deserialize)]
enum CachedFederationKey {
    Exposes,
    Remotes,
}

#[derive(Serialize, Deserialize)]
enum CachedRequiredProviders {
    None,
    EffectTsgo,
}

#[derive(Serialize, Deserialize)]
struct CachedRequiredDependency {
    package_name: String,
    config_path: String,
    line: u32,
    col: u32,
    dev_only: bool,
    provided_by: CachedRequiredProviders,
    credits_every_manifest: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedFederationSource {
    target: FederationSourceTarget,
    config_path: String,
    plugin: String,
    key: CachedFederationKey,
}

#[derive(Serialize, Deserialize)]
struct CachedAggregatedPluginResult {
    entry_patterns: Vec<(PathRule, String)>,
    replaced_entry_plugins: Vec<String>,
    config_entry_patterns: Vec<(String, String)>,
    replaced_used_export_plugins: Vec<String>,
    config_used_export_patterns: Vec<(String, String)>,
    entry_point_roles: Vec<(String, EntryPointRole)>,
    config_patterns: Vec<String>,
    always_used: Vec<(String, String)>,
    used_exports: Vec<PluginUsedExportRule>,
    config_export_credits: Vec<PluginUsedExportRule>,
    used_class_members: Vec<CachedUsedClassMemberRule>,
    framework_class_member_contracts: Vec<SemanticFrameworkContract>,
    referenced_dependencies: Vec<String>,
    package_referenced_dependencies: Vec<(String, String)>,
    required_dependencies: Vec<CachedRequiredDependency>,
    dependency_references: Vec<CachedDependencyReference>,
    discovered_always_used: Vec<(String, String)>,
    project_root_always_used: Vec<(String, String)>,
    setup_files: Vec<(String, String)>,
    tooling_dependencies: Vec<String>,
    plugin_tooling: Vec<CachedPluginToolingDependencies>,
    script_used_packages: Vec<String>,
    dependency_binaries: CachedDependencyBinaries,
    dev_dependency_names: Vec<String>,
    virtual_module_prefixes: Vec<String>,
    virtual_package_suffixes: Vec<String>,
    generated_import_patterns: Vec<String>,
    generated_type_import_prefixes: Vec<String>,
    virtual_module_providers: Vec<VirtualModuleProviderRule>,
    path_aliases: Vec<(String, String)>,
    scoped_path_aliases: Vec<CachedScopedPathAlias>,
    wildcard_aliases: Vec<CachedWildcardAlias>,
    checked_alias_prefixes: Vec<CheckedAliasPrefix>,
    auto_imports: Vec<CachedAutoImportRule>,
    active_plugins: Vec<String>,
    active_plugin_scopes: Vec<(String, String)>,
    fixture_patterns: Vec<(String, String, Option<String>)>,
    scss_include_paths: Vec<String>,
    static_dir_mappings: Vec<(String, String)>,
    framework_static_dir_mappings: Vec<(String, String)>,
    provided_dependencies: Vec<ProvidedDependencyRule>,
    config_diagnostics: Vec<CachedPluginConfigDiagnostic>,
    federation_sources: Vec<CachedFederationSource>,
    jsx_import_sources: Vec<CachedJsxImportSourceRule>,
    jsx_package_credits: Vec<CachedJsxPackageCreditRule>,
    tsconfig_jsx_dirs: Vec<CachedTsconfigJsxDir>,
    tsconfig_references: Vec<String>,
    tsconfig_script_targets: Vec<String>,
    web_server_app_dirs: Vec<String>,
    resolved_config_files: Vec<String>,
    production_output_bundling: Vec<(String, String, ProductionOutputBundling)>,
}

impl CachedAggregatedPluginResult {
    fn from_runtime(r: &AggregatedPluginResult) -> Option<Self> {
        Some(Self {
            entry_patterns: r.entry_patterns.clone(),
            replaced_entry_plugins: sorted_set(&r.replaced_entry_plugins),
            config_entry_patterns: sorted_pair_set(&r.config_entry_patterns),
            replaced_used_export_plugins: sorted_set(&r.replaced_used_export_plugins),
            config_used_export_patterns: sorted_pair_set(&r.config_used_export_patterns),
            entry_point_roles: sorted_role_map(&r.entry_point_roles),
            config_patterns: r.config_patterns.clone(),
            always_used: r.always_used.clone(),
            used_exports: r.used_exports.clone(),
            config_export_credits: r.config_export_credits.clone(),
            used_class_members: cached_used_class_members(&r.used_class_members),
            framework_class_member_contracts: r.framework_class_member_contracts.clone(),
            referenced_dependencies: r.referenced_dependencies.clone(),
            package_referenced_dependencies: path_pairs_to_utf8(
                &r.package_referenced_dependencies,
            )?,
            required_dependencies: cached_required_dependencies(&r.required_dependencies)?,
            dependency_references: cached_dependency_references(&r.dependency_references)?,
            discovered_always_used: r.discovered_always_used.clone(),
            project_root_always_used: r.project_root_always_used.clone(),
            setup_files: path_pairs_to_utf8(&r.setup_files)?,
            tooling_dependencies: r.tooling_dependencies.clone(),
            plugin_tooling: cached_plugin_tooling(&r.plugin_tooling)?,
            script_used_packages: sorted_set(&r.script_used_packages),
            dependency_binaries: CachedDependencyBinaries::from_runtime(&r.dependency_binaries)?,
            dev_dependency_names: sorted_set(&r.dev_dependency_names),
            virtual_module_prefixes: r.virtual_module_prefixes.clone(),
            virtual_package_suffixes: r.virtual_package_suffixes.clone(),
            generated_import_patterns: r.generated_import_patterns.clone(),
            generated_type_import_prefixes: r.generated_type_import_prefixes.clone(),
            virtual_module_providers: r.virtual_module_providers.clone(),
            path_aliases: r.path_aliases.clone(),
            scoped_path_aliases: cached_scoped_aliases(&r.scoped_path_aliases),
            wildcard_aliases: cached_wildcard_aliases(&r.wildcard_aliases),
            checked_alias_prefixes: r.checked_alias_prefixes.clone(),
            auto_imports: cached_auto_imports(&r.auto_imports)?,
            active_plugins: r.active_plugins.clone(),
            active_plugin_scopes: r.active_plugin_scopes.clone(),
            fixture_patterns: r.fixture_patterns.clone(),
            scss_include_paths: paths_to_utf8(&r.scss_include_paths)?,
            static_dir_mappings: path_pairs_to_utf8(&r.static_dir_mappings)?,
            framework_static_dir_mappings: path_pairs_to_utf8(&r.framework_static_dir_mappings)?,
            provided_dependencies: r.provided_dependencies.clone(),
            config_diagnostics: cached_config_diagnostics(&r.config_diagnostics)?,
            federation_sources: cached_federation_sources(&r.federation_sources)?,
            jsx_import_sources: r
                .jsx_import_sources
                .iter()
                .map(cached_jsx_rule)
                .collect::<Option<Vec<_>>>()?,
            jsx_package_credits: cached_jsx_credits(&r.jsx_package_credits)?,
            tsconfig_jsx_dirs: cached_tsconfig_jsx_dirs(&r.tsconfig_jsx_dirs)?,
            tsconfig_references: paths_to_utf8(&r.tsconfig_references)?,
            tsconfig_script_targets: paths_to_utf8(&r.tsconfig_script_targets)?,
            web_server_app_dirs: paths_to_utf8(&r.web_server_app_dirs)?,
            resolved_config_files: sorted_path_set(&r.resolved_config_files)?,
            production_output_bundling: r.production_output_bundling.clone(),
        })
    }

    fn into_runtime(self) -> AggregatedPluginResult {
        AggregatedPluginResult {
            entry_patterns: self.entry_patterns,
            replaced_entry_plugins: self.replaced_entry_plugins.into_iter().collect(),
            config_entry_patterns: self.config_entry_patterns.into_iter().collect(),
            replaced_used_export_plugins: self.replaced_used_export_plugins.into_iter().collect(),
            config_used_export_patterns: self.config_used_export_patterns.into_iter().collect(),
            entry_point_roles: self.entry_point_roles.into_iter().collect(),
            config_patterns: self.config_patterns,
            always_used: self.always_used,
            used_exports: self.used_exports,
            config_export_credits: self.config_export_credits,
            used_class_members: runtime_used_class_members(self.used_class_members),
            framework_class_member_contracts: self.framework_class_member_contracts,
            referenced_dependencies: self.referenced_dependencies,
            package_referenced_dependencies: utf8_pairs_to_paths(
                self.package_referenced_dependencies,
            ),
            required_dependencies: runtime_required_dependencies(self.required_dependencies),
            dependency_references: runtime_dependency_references(self.dependency_references),
            discovered_always_used: self.discovered_always_used,
            project_root_always_used: self.project_root_always_used,
            setup_files: utf8_pairs_to_paths(self.setup_files),
            tooling_dependencies: self.tooling_dependencies,
            plugin_tooling: runtime_plugin_tooling(self.plugin_tooling),
            script_used_packages: self.script_used_packages.into_iter().collect(),
            dependency_binaries: self.dependency_binaries.into_runtime(),
            dev_dependency_names: self.dev_dependency_names.into_iter().collect(),
            virtual_module_prefixes: self.virtual_module_prefixes,
            virtual_package_suffixes: self.virtual_package_suffixes,
            generated_import_patterns: self.generated_import_patterns,
            generated_type_import_prefixes: self.generated_type_import_prefixes,
            virtual_module_providers: self.virtual_module_providers,
            path_aliases: self.path_aliases,
            scoped_path_aliases: runtime_scoped_aliases(self.scoped_path_aliases),
            wildcard_aliases: runtime_wildcard_aliases(self.wildcard_aliases),
            checked_alias_prefixes: self.checked_alias_prefixes,
            auto_imports: runtime_auto_imports(self.auto_imports),
            active_plugins: self.active_plugins,
            active_plugin_scopes: self.active_plugin_scopes,
            fixture_patterns: self.fixture_patterns,
            scss_include_paths: utf8_to_paths(self.scss_include_paths),
            static_dir_mappings: utf8_pairs_to_paths(self.static_dir_mappings),
            framework_static_dir_mappings: utf8_pairs_to_paths(self.framework_static_dir_mappings),
            provided_dependencies: self.provided_dependencies,
            config_diagnostics: runtime_config_diagnostics(self.config_diagnostics),
            federation_sources: runtime_federation_sources(self.federation_sources),
            jsx_import_sources: self
                .jsx_import_sources
                .into_iter()
                .map(runtime_jsx_rule)
                .collect(),
            jsx_package_credits: runtime_jsx_credits(self.jsx_package_credits),
            tsconfig_jsx_dirs: runtime_tsconfig_jsx_dirs(self.tsconfig_jsx_dirs),
            tsconfig_references: utf8_to_paths(self.tsconfig_references),
            tsconfig_script_targets: utf8_to_paths(self.tsconfig_script_targets),
            web_server_app_dirs: utf8_to_paths(self.web_server_app_dirs),
            resolved_config_files: self
                .resolved_config_files
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            production_output_bundling: self.production_output_bundling,
        }
    }
}

fn cached_dependency_references(
    refs: &[DependencyReference],
) -> Option<Vec<CachedDependencyReference>> {
    refs.iter()
        .map(|entry| {
            Some(CachedDependencyReference {
                name: entry.name.clone(),
                plugin: entry.plugin.clone(),
                config: opt_path_to_utf8(entry.config.as_deref()).ok()?,
                manifest: opt_path_to_utf8(entry.manifest.as_deref()).ok()?,
            })
        })
        .collect()
}

fn runtime_dependency_references(refs: Vec<CachedDependencyReference>) -> Vec<DependencyReference> {
    refs.into_iter()
        .map(|entry| DependencyReference {
            name: entry.name,
            plugin: entry.plugin,
            config: entry.config.map(PathBuf::from),
            manifest: entry.manifest.map(PathBuf::from),
        })
        .collect()
}

fn cached_plugin_tooling(
    entries: &[PluginToolingDependencies],
) -> Option<Vec<CachedPluginToolingDependencies>> {
    entries
        .iter()
        .map(|entry| {
            Some(CachedPluginToolingDependencies {
                plugin: entry.plugin.clone(),
                dependencies: entry.dependencies.clone(),
                references: entry.references.clone(),
                own_config: opt_path_to_utf8(entry.own_config.as_deref()).ok()?,
            })
        })
        .collect()
}

fn runtime_plugin_tooling(
    entries: Vec<CachedPluginToolingDependencies>,
) -> Vec<PluginToolingDependencies> {
    entries
        .into_iter()
        .map(|entry| PluginToolingDependencies {
            plugin: entry.plugin,
            dependencies: entry.dependencies,
            references: entry.references,
            own_config: entry.own_config.map(PathBuf::from),
        })
        .collect()
}

fn cached_config_diagnostics(
    diags: &[PluginConfigDiagnostic],
) -> Option<Vec<CachedPluginConfigDiagnostic>> {
    diags
        .iter()
        .map(|diag| {
            Some(CachedPluginConfigDiagnostic {
                config_path: path_to_utf8(&diag.config_path)?,
                plugin: diag.plugin.clone(),
                key: diag.key.clone(),
                reason: diag.reason.clone(),
                effect: diag.effect,
            })
        })
        .collect()
}

fn runtime_config_diagnostics(
    diags: Vec<CachedPluginConfigDiagnostic>,
) -> Vec<PluginConfigDiagnostic> {
    diags
        .into_iter()
        .map(|diag| PluginConfigDiagnostic {
            config_path: PathBuf::from(diag.config_path),
            plugin: diag.plugin,
            key: diag.key,
            reason: diag.reason,
            effect: diag.effect,
        })
        .collect()
}

fn cached_tsconfig_jsx_dirs(dirs: &[TsconfigJsxDir]) -> Option<Vec<CachedTsconfigJsxDir>> {
    dirs.iter()
        .map(|entry| {
            Some(CachedTsconfigJsxDir {
                dir: path_to_utf8(&entry.dir)?,
                config_path: path_to_utf8(&entry.config_path)?,
                automatic_react: entry.automatic_react,
            })
        })
        .collect()
}

fn runtime_tsconfig_jsx_dirs(dirs: Vec<CachedTsconfigJsxDir>) -> Vec<TsconfigJsxDir> {
    dirs.into_iter()
        .map(|entry| TsconfigJsxDir {
            dir: PathBuf::from(entry.dir),
            config_path: PathBuf::from(entry.config_path),
            automatic_react: entry.automatic_react,
        })
        .collect()
}

fn cached_federation_sources(sources: &[FederationSource]) -> Option<Vec<CachedFederationSource>> {
    sources
        .iter()
        .map(|src| {
            let key = match src.key {
                "exposes" => CachedFederationKey::Exposes,
                "remotes" => CachedFederationKey::Remotes,
                _ => return None,
            };
            Some(CachedFederationSource {
                target: src.target.clone(),
                config_path: path_to_utf8(&src.config_path)?,
                plugin: src.plugin.clone(),
                key,
            })
        })
        .collect()
}

fn runtime_federation_sources(sources: Vec<CachedFederationSource>) -> Vec<FederationSource> {
    sources
        .into_iter()
        .map(|src| FederationSource {
            target: src.target,
            config_path: PathBuf::from(src.config_path),
            plugin: src.plugin,
            key: match src.key {
                CachedFederationKey::Exposes => "exposes",
                CachedFederationKey::Remotes => "remotes",
            },
        })
        .collect()
}

fn cached_required_dependencies(
    deps: &[RequiredDependency],
) -> Option<Vec<CachedRequiredDependency>> {
    deps.iter()
        .map(|req| {
            let provided_by = match req.provided_by {
                [] => CachedRequiredProviders::None,
                ["@effect/tsgo"] => CachedRequiredProviders::EffectTsgo,
                _ => return None,
            };
            Some(CachedRequiredDependency {
                package_name: req.package_name.clone(),
                config_path: path_to_utf8(&req.config_path)?,
                line: req.line,
                col: req.col,
                dev_only: req.dev_only,
                provided_by,
                credits_every_manifest: req.credits_every_manifest,
            })
        })
        .collect()
}

fn runtime_required_dependencies(deps: Vec<CachedRequiredDependency>) -> Vec<RequiredDependency> {
    deps.into_iter()
        .map(|req| RequiredDependency {
            package_name: req.package_name,
            config_path: PathBuf::from(req.config_path),
            line: req.line,
            col: req.col,
            dev_only: req.dev_only,
            provided_by: match req.provided_by {
                CachedRequiredProviders::None => &[],
                CachedRequiredProviders::EffectTsgo => &["@effect/tsgo"],
            },
            credits_every_manifest: req.credits_every_manifest,
        })
        .collect()
}

fn cached_scoped_aliases(aliases: &[ScopedPathAlias]) -> Vec<CachedScopedPathAlias> {
    aliases
        .iter()
        .map(|a| CachedScopedPathAlias {
            scope: a.scope.clone(),
            prefix: a.prefix.clone(),
            replacement: a.replacement.clone(),
        })
        .collect()
}

fn runtime_scoped_aliases(aliases: Vec<CachedScopedPathAlias>) -> Vec<ScopedPathAlias> {
    aliases
        .into_iter()
        .map(|a| ScopedPathAlias {
            scope: a.scope,
            prefix: a.prefix,
            replacement: a.replacement,
        })
        .collect()
}

fn cached_wildcard_aliases(aliases: &[WildcardAlias]) -> Vec<CachedWildcardAlias> {
    aliases
        .iter()
        .map(|a| CachedWildcardAlias {
            scope: a.scope.clone(),
            find_prefix: a.find_prefix.clone(),
            find_suffix: a.find_suffix.clone(),
            target_prefix: a.target_prefix.clone(),
            target_suffix: a.target_suffix.clone(),
        })
        .collect()
}

fn runtime_wildcard_aliases(aliases: Vec<CachedWildcardAlias>) -> Vec<WildcardAlias> {
    aliases
        .into_iter()
        .map(|a| WildcardAlias {
            scope: a.scope,
            find_prefix: a.find_prefix,
            find_suffix: a.find_suffix,
            target_prefix: a.target_prefix,
            target_suffix: a.target_suffix,
        })
        .collect()
}

fn cached_auto_imports(rules: &[AutoImportRule]) -> Option<Vec<CachedAutoImportRule>> {
    rules
        .iter()
        .map(|rule| {
            Some(CachedAutoImportRule {
                name: rule.name.clone(),
                source: path_to_utf8(&rule.source)?,
                kind: match rule.kind {
                    AutoImportKind::Named => CachedAutoImportKind::Named,
                    AutoImportKind::Default => CachedAutoImportKind::Default,
                    AutoImportKind::DefaultComponent => CachedAutoImportKind::DefaultComponent,
                },
                scope: paths_to_utf8(&rule.scope)?,
            })
        })
        .collect()
}

fn runtime_auto_imports(rules: Vec<CachedAutoImportRule>) -> Vec<AutoImportRule> {
    rules
        .into_iter()
        .map(|rule| AutoImportRule {
            name: rule.name,
            source: PathBuf::from(rule.source),
            kind: match rule.kind {
                CachedAutoImportKind::Named => AutoImportKind::Named,
                CachedAutoImportKind::Default => AutoImportKind::Default,
                CachedAutoImportKind::DefaultComponent => AutoImportKind::DefaultComponent,
            },
            scope: utf8_to_paths(rule.scope),
        })
        .collect()
}

fn cached_jsx_credits(credits: &[JsxPackageCreditRule]) -> Option<Vec<CachedJsxPackageCreditRule>> {
    credits
        .iter()
        .map(|credit| {
            Some(CachedJsxPackageCreditRule {
                rule: cached_jsx_rule(&credit.rule)?,
                plugin: credit.plugin.clone(),
                config_path: path_to_utf8(&credit.config_path)?,
            })
        })
        .collect()
}

fn runtime_jsx_credits(credits: Vec<CachedJsxPackageCreditRule>) -> Vec<JsxPackageCreditRule> {
    credits
        .into_iter()
        .map(|credit| JsxPackageCreditRule {
            rule: runtime_jsx_rule(credit.rule),
            plugin: credit.plugin,
            config_path: PathBuf::from(credit.config_path),
        })
        .collect()
}

fn cached_used_class_members(rules: &[UsedClassMemberRule]) -> Vec<CachedUsedClassMemberRule> {
    rules
        .iter()
        .map(|rule| match rule {
            UsedClassMemberRule::Name(name) => CachedUsedClassMemberRule::Name(name.clone()),
            UsedClassMemberRule::Scoped(scoped) => CachedUsedClassMemberRule::Scoped {
                extends: scoped.extends.clone(),
                implements: scoped.implements.clone(),
                members: scoped.members.clone(),
            },
        })
        .collect()
}

fn runtime_used_class_members(rules: Vec<CachedUsedClassMemberRule>) -> Vec<UsedClassMemberRule> {
    rules
        .into_iter()
        .map(|rule| match rule {
            CachedUsedClassMemberRule::Name(name) => UsedClassMemberRule::Name(name),
            CachedUsedClassMemberRule::Scoped {
                extends,
                implements,
                members,
            } => UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
                extends,
                implements,
                members,
            }),
        })
        .collect()
}

fn cached_jsx_rule(rule: &JsxImportSourceRule) -> Option<CachedJsxImportSourceRule> {
    Some(CachedJsxImportSourceRule {
        source: rule.source.clone(),
        config_dir: path_to_utf8(&rule.config_dir)?,
        include: rule.include.clone(),
        exclude: rule.exclude.clone(),
    })
}

fn runtime_jsx_rule(rule: CachedJsxImportSourceRule) -> JsxImportSourceRule {
    JsxImportSourceRule {
        source: rule.source,
        config_dir: PathBuf::from(rule.config_dir),
        include: rule.include,
        exclude: rule.exclude,
    }
}

fn sorted_set(set: &FxHashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = set.iter().cloned().collect();
    out.sort_unstable();
    out
}

fn sorted_pair_set(set: &FxHashSet<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = set.iter().cloned().collect();
    out.sort_unstable();
    out
}

fn sorted_path_set(set: &FxHashSet<PathBuf>) -> Option<Vec<String>> {
    let mut out: Vec<String> = set
        .iter()
        .map(|path| path_to_utf8(path))
        .collect::<Option<Vec<_>>>()?;
    out.sort_unstable();
    Some(out)
}

fn sorted_role_map(map: &FxHashMap<String, EntryPointRole>) -> Vec<(String, EntryPointRole)> {
    let mut out: Vec<(String, EntryPointRole)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    out.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    out
}

#[cfg(test)]
#[path = "plugin_cache_tests.rs"]
mod tests;
