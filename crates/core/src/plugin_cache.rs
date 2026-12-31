//! Persisted cache for the plugin detection and script analysis prelude stage.
//!
//! Stores [`AggregatedPluginResult`] (including plugin config diagnostics and
//! script-stage outputs) keyed by a complete input manifest:
//! - binary and cache schema version (`PLUGIN_SCRIPT_CACHE_VERSION`);
//! - plugin/script-affecting fields of [`fallow_config::ResolvedConfig`];
//! - workspace `(name, root, is_internal_dependency)` list, parsed manifests,
//!   discovered file paths, and config candidates;
//! - every file read, directory listed, symlink target read, and negative
//!   probe observed while running plugins and scripts, plus root/workspace
//!   manifests, ignore files, lockfiles, and install markers.
//!
//! Validation uses settled [`SourceFingerprint`] metadata first (one `lstat`
//! per watched entry) and falls back to bounded, root-guarded `xxh3_64`
//! streaming content or directory-entry hashing whenever a timestamp is
//! unsettled, a symlink is present, or metadata changed. Any mismatch,
//! missing entry, escaping symlink, oversized file, or unreadable file falls
//! back cleanly to full plugin and script execution.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use fallow_config::{PackageJson, ResolvedConfig, WorkspaceInfo};
use fallow_io::global_store::{linked_package_file, links_dir};
use fallow_io::path_guard::CacheTarget;
use fallow_io::read_guard::{is_inside_resolved_root, open_file_inside_resolved, resolve_root};
use fallow_types::discover::DiscoveredFile;
use fallow_types::source_fingerprint::SourceFingerprint;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

use crate::discover::project_read::{RecordedReadTrace, TracedWarning};
use crate::plugins::AggregatedPluginResult;
use crate::{LoadedWorkspacePackage, PluginScriptInput};

#[path = "plugin_cache_dto.rs"]
mod dto;

use dto::{CachedAggregatedPluginResult, hash_canonical_serde, path_to_utf8};

/// Minimum item count before dispatching snapshot or validation work across Rayon.
const PARALLEL_THRESHOLD: usize = 16;

/// Size cutoff below which watched files are read in one pre-sized buffer
/// instead of zeroing a streaming stack buffer.
const SMALL_WATCHED_FILE_BYTES: u64 = 64 * 1024;

/// On-disk schema version for the plugin and script stage cache.
const PLUGIN_SCRIPT_CACHE_VERSION: u32 = 4030;

/// Filename of the persisted plugin and script cache inside the cache directory.
const PLUGIN_SCRIPT_CACHE_FILE: &str = "plugin-script-cache.bin";

/// Framing magic identifying a plugin and script cache file.
const PLUGIN_SCRIPT_CACHE_MAGIC: [u8; 4] = *b"FLWP";

/// Bytes added by the framing header: 4-byte magic, little-endian `u32`
/// version, and little-endian `u64` payload checksum.
const PLUGIN_SCRIPT_CACHE_HEADER_LEN: usize =
    PLUGIN_SCRIPT_CACHE_MAGIC.len() + size_of::<u32>() + size_of::<u64>();

/// Maximum cache file size accepted on load (256 MiB).
const MAX_PLUGIN_SCRIPT_CACHE_SIZE: u64 = 256 * 1024 * 1024;

/// Maximum single watched file size hashed into the cache manifest (64 MiB).
///
/// Files above this bound are skipped cleanly without being buffered into
/// memory so cold analysis reads them through its normal bounded readers.
const MAX_WATCHED_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum size of a linked worktree `.git` or `commondir` pointer file.
const MAX_GIT_META_BYTES: u64 = 4 * 1024;

/// Maximum size of a linked worktree `info/exclude` file hashed into the manifest.
const MAX_GIT_EXCLUDE_BYTES: u64 = 1024 * 1024;

/// Cache artifacts owned by fallow inside its cache directory.
const FALLOW_CACHE_ARTIFACTS: &[&str] = &[
    ".gitignore",
    "cache.bin",
    "graph-cache.bin",
    "plugin-script-cache.bin",
    "duplication-cache.bin",
    "churn-cache.bin",
    "flag-age-cache.bin",
    "vector-cache.bin",
    "audit-base-snapshot.bin",
    "reusable-snapshot-cache.bin",
    "security-base-snapshot.bin",
];

/// Manifests always watched at the project root and each workspace root.
const PACKAGE_MANIFESTS: &[&str] = &["package.json", "deno.json", "deno.jsonc"];

/// Ignore files watched in project roots, workspace roots, and scope ancestors.
const IGNORE_FILES: &[&str] = &[".gitignore", ".ignore"];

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
    manifests_digest: u64,
    git_exclude_digest: u64,
    discovered_files_digest: u64,
    config_candidates_digest: u64,
    watched_files: Vec<WatchedFileEntry>,
    watched_dirs: Vec<WatchedDirEntry>,
    watched_symlinks: Vec<WatchedSymlinkEntry>,
    watched_canonical_paths: Vec<WatchedCanonicalPathEntry>,
    watched_dir_exists: Vec<WatchedPresentPathEntry>,
    watched_file_exists: Vec<WatchedPresentPathEntry>,
    watched_missing: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct WatchedFileEntry {
    path: String,
    fingerprint: SourceFingerprint,
    content_hash: u64,
    is_symlink: bool,
    symlink_target: Option<String>,
    canonical_target: Option<String>,
    is_executable: bool,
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
    canonical_target: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct WatchedPresentPathEntry {
    path: String,
    canonical_target: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct WatchedSymlinkEntry {
    path: String,
    target: String,
}

#[derive(Serialize, Deserialize)]
struct WatchedCanonicalPathEntry {
    path: String,
    canonical: String,
}

#[derive(Clone, Copy)]
struct ScopePaths<'a> {
    base: &'a Path,
    canonical: &'a Path,
}

/// Returns `true` when `cache_dir` is the project root or an ancestor of it.
///
/// Filtering traced paths below `cache_dir` in that configuration would drop
/// project inputs, and writing `.gitignore` in `cache_dir` would mutate the
/// project tree or a parent directory.
pub fn cache_dir_contains_root(cache_dir: &Path, root: &Path) -> bool {
    if root.starts_with(cache_dir) {
        return true;
    }
    match (dunce::canonicalize(cache_dir), dunce::canonicalize(root)) {
        (Ok(canon_cache), Ok(canon_root)) => canon_root.starts_with(&canon_cache),
        _ => false,
    }
}

/// Attempt to load and validate the cached plugin and script stage result.
///
/// Returns `Some((result, elapsed_ms))` only when every manifest input matches
/// the current workspace state. Returns `None` on cache disable, absence,
/// version mismatch, corruption, or any invalidated input.
pub fn try_load(input: &PluginScriptInput<'_>) -> Option<(AggregatedPluginResult, f64)> {
    if input.config.no_cache()
        || cache_dir_contains_root(&input.config.cache_dir, &input.config.root)
    {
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
    if input.config.no_cache()
        || cache_dir_contains_root(&input.config.cache_dir, &input.config.root)
    {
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
    out.extend_from_slice(&xxh3_64(payload).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn read_header(data: &[u8]) -> Option<&[u8]> {
    let (magic, rest) = data.split_first_chunk::<{ PLUGIN_SCRIPT_CACHE_MAGIC.len() }>()?;
    if *magic != PLUGIN_SCRIPT_CACHE_MAGIC {
        return None;
    }
    let (version_bytes, rest) = rest.split_first_chunk::<{ size_of::<u32>() }>()?;
    let version = u32::from_le_bytes(*version_bytes);
    if version != PLUGIN_SCRIPT_CACHE_VERSION {
        return None;
    }
    let (checksum_bytes, payload) = rest.split_first_chunk::<{ size_of::<u64>() }>()?;
    (u64::from_le_bytes(*checksum_bytes) == xxh3_64(payload)).then_some(payload)
}

fn manifest_digests_match(
    manifest: &PluginScriptCacheManifest,
    input: &PluginScriptInput<'_>,
    scope_base: &Path,
) -> bool {
    if manifest.fallow_version != env!("CARGO_PKG_VERSION") {
        return false;
    }
    if manifest.config_digest != compute_config_digest(input.config) {
        return false;
    }
    if manifest.workspaces_digest != compute_workspaces_digest(input.workspaces) {
        return false;
    }
    if compute_manifests_digest(input.root_pkg, input.workspace_pkgs)
        != Some(manifest.manifests_digest)
    {
        return false;
    }
    if compute_git_exclude_digest(&input.config.root, scope_base)
        != Some(manifest.git_exclude_digest)
    {
        return false;
    }
    if manifest.discovered_files_digest != compute_discovered_files_digest(input.files) {
        return false;
    }
    manifest.config_candidates_digest == compute_paths_digest(input.config_candidates)
}

fn is_safe_manifest_path(raw: &str, scope_base: &Path) -> bool {
    if raw.is_empty() {
        return false;
    }
    let path = Path::new(raw);
    if is_clean_below_scope(path, scope_base) {
        return true;
    }
    if !path.is_absolute() {
        return false;
    }
    let Ok(relative) = path.strip_prefix(scope_base) else {
        return false;
    };
    relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
}

fn all_manifest_paths_safe(manifest: &PluginScriptCacheManifest, scope_base: &Path) -> bool {
    manifest
        .watched_files
        .iter()
        .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_dirs
            .iter()
            .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_symlinks
            .iter()
            .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_canonical_paths
            .iter()
            .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_dir_exists
            .iter()
            .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_file_exists
            .iter()
            .all(|entry| is_safe_manifest_path(&entry.path, scope_base))
        && manifest
            .watched_missing
            .iter()
            .all(|path| is_safe_manifest_path(path, scope_base))
}

fn manifest_matches(manifest: &PluginScriptCacheManifest, input: &PluginScriptInput<'_>) -> bool {
    let scope_base = fallow_config::project_scope_base(&input.config.root);
    if !manifest_digests_match(manifest, input, &scope_base) {
        return false;
    }
    if !all_manifest_paths_safe(manifest, &scope_base) {
        return false;
    }
    let Ok(canonical_scope_base) = resolve_root(&scope_base) else {
        return false;
    };
    let scope = ScopePaths {
        base: &scope_base,
        canonical: &canonical_scope_base,
    };

    if !all_maybe_par(&manifest.watched_files, |entry| {
        validate_watched_file(entry, scope)
    }) {
        return false;
    }

    let cache_dir = &input.config.cache_dir;
    if !all_maybe_par(&manifest.watched_dirs, |entry| {
        validate_watched_dir(entry, cache_dir, scope)
    }) {
        return false;
    }

    if !all_maybe_par(&manifest.watched_symlinks, validate_watched_symlink) {
        return false;
    }

    if !all_maybe_par(&manifest.watched_canonical_paths, |entry| {
        validate_watched_canonical_path(entry, scope)
    }) {
        return false;
    }

    if !all_maybe_par(&manifest.watched_dir_exists, |entry| {
        validate_present_path(entry, true, scope)
    }) {
        return false;
    }

    if !all_maybe_par(&manifest.watched_file_exists, |entry| {
        validate_present_path(entry, false, scope)
    }) {
        return false;
    }

    all_maybe_par(
        &manifest.watched_missing,
        |path| match std::fs::symlink_metadata(path) {
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            Ok(_) => false,
        },
    )
}

fn all_maybe_par<T: Sync>(items: &[T], predicate: impl Fn(&T) -> bool + Send + Sync) -> bool {
    if items.len() < PARALLEL_THRESHOLD {
        items.iter().all(predicate)
    } else {
        items.par_iter().all(predicate)
    }
}

fn try_map_maybe_par<T: Sync, U: Send>(
    items: &[T],
    mapper: impl Fn(&T) -> Option<U> + Send + Sync,
) -> Option<Vec<U>> {
    if items.len() < PARALLEL_THRESHOLD {
        items.iter().map(mapper).collect()
    } else {
        items.par_iter().map(mapper).collect()
    }
}

fn cmp_path_bytes(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.as_os_str()
        .as_encoded_bytes()
        .cmp(b.as_os_str().as_encoded_bytes())
}

enum AllowedScopeTarget {
    InScope,
    GlobalStore(String),
}

impl AllowedScopeTarget {
    fn into_canonical_target(self) -> Option<String> {
        match self {
            Self::InScope => None,
            Self::GlobalStore(target) => Some(target),
        }
    }
}

fn resolve_scope_or_store_target(scope: ScopePaths<'_>, path: &Path) -> Option<AllowedScopeTarget> {
    if is_inside_resolved_root(scope.base, scope.canonical, path) {
        return Some(AllowedScopeTarget::InScope);
    }
    let target = linked_package_file(scope.canonical, path)?;
    Some(AllowedScopeTarget::GlobalStore(path_to_utf8(&target)?))
}

fn ancestor_symlink_modified_during_run(
    scope_base: &Path,
    path: &Path,
    read_started_ns: u64,
) -> bool {
    let Ok(relative) = path.strip_prefix(scope_base) else {
        return true;
    };
    let mut current = scope_base.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return true;
        };
        current.push(part);
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            return true;
        };
        if meta.file_type().is_symlink()
            && modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns)
        {
            return true;
        }
    }
    false
}

fn global_store_target_matches(
    scope: ScopePaths<'_>,
    path: &Path,
    expected_canonical: &str,
) -> bool {
    linked_package_file(scope.canonical, path)
        .is_some_and(|target| target.to_str() == Some(expected_canonical))
}

fn validate_present_path(
    entry: &WatchedPresentPathEntry,
    expect_dir: bool,
    scope: ScopePaths<'_>,
) -> bool {
    let path = Path::new(&entry.path);
    let Ok(lmeta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    match entry.canonical_target.as_deref() {
        Some(expected_canonical) => {
            if !global_store_target_matches(scope, path, expected_canonical) {
                return false;
            }
        }
        None => {
            if !is_inside_resolved_root(scope.base, scope.canonical, path) {
                return false;
            }
        }
    }
    let meta = if lmeta.file_type().is_symlink() {
        let Ok(target_meta) = std::fs::metadata(path) else {
            return false;
        };
        target_meta
    } else {
        lmeta
    };
    if expect_dir {
        meta.is_dir()
    } else {
        meta.is_file()
    }
}

fn validate_watched_symlink(entry: &WatchedSymlinkEntry) -> bool {
    std::fs::read_link(&entry.path)
        .is_ok_and(|target| target.to_str() == Some(entry.target.as_str()))
}

fn validate_watched_canonical_path(
    entry: &WatchedCanonicalPathEntry,
    scope: ScopePaths<'_>,
) -> bool {
    let path = Path::new(&entry.path);
    let Ok(resolved) = std::fs::canonicalize(path) else {
        return false;
    };
    if resolved.starts_with(scope.canonical) {
        resolved.to_str() == Some(entry.canonical.as_str())
    } else {
        global_store_target_matches(scope, path, &entry.canonical)
    }
}

fn validate_watched_file(entry: &WatchedFileEntry, scope: ScopePaths<'_>) -> bool {
    let path = Path::new(&entry.path);
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let is_symlink = meta.file_type().is_symlink();
    if is_symlink != entry.is_symlink {
        return false;
    }
    if let Some(expected_canonical) = entry.canonical_target.as_deref()
        && !global_store_target_matches(scope, path, expected_canonical)
    {
        return false;
    }
    let effective_meta = if is_symlink {
        let Ok(target) = std::fs::read_link(path) else {
            return false;
        };
        if entry.symlink_target.as_deref() != target.to_str() {
            return false;
        }
        if entry.canonical_target.is_none()
            && !is_inside_resolved_root(scope.base, scope.canonical, path)
        {
            return false;
        }
        let Ok(target_meta) = std::fs::metadata(path) else {
            return false;
        };
        target_meta
    } else {
        meta
    };

    if !effective_meta.is_file() {
        return false;
    }
    if metadata_is_executable(&effective_meta) != entry.is_executable {
        return false;
    }
    let current_fp = SourceFingerprint::from_metadata(&effective_meta);
    if entry.fingerprint.is_trustworthy_without_content() && current_fp == entry.fingerprint {
        return true;
    }
    if current_fp.file_size != entry.fingerprint.file_size {
        return false;
    }
    hash_file_inside_scope(scope, path).is_some_and(|(_, digest, canonical)| {
        digest == entry.content_hash && canonical == entry.canonical_target
    })
}

fn validate_present_watched_dir(
    path: &Path,
    meta: &std::fs::Metadata,
    saved: &WatchedDirState,
    cache_dir: &Path,
    scope: ScopePaths<'_>,
) -> bool {
    if let Some(expected_canonical) = saved.canonical_target.as_deref()
        && !global_store_target_matches(scope, path, expected_canonical)
    {
        return false;
    }
    if meta.file_type().is_symlink() {
        if saved.canonical_target.is_none()
            && !is_inside_resolved_root(scope.base, scope.canonical, path)
        {
            return false;
        }
        return std::fs::metadata(path).is_ok_and(|target_meta| target_meta.is_dir())
            && hash_dir_entries(path, cache_dir).is_some_and(|hash| hash == saved.entries_hash);
    }
    if !meta.is_dir() {
        return false;
    }
    let current_fp = SourceFingerprint::from_metadata(meta);
    if saved.fingerprint.is_trustworthy_without_content() && current_fp == saved.fingerprint {
        return true;
    }
    if saved.canonical_target.is_none()
        && !is_inside_resolved_root(scope.base, scope.canonical, path)
    {
        return false;
    }
    hash_dir_entries(path, cache_dir).is_some_and(|hash| hash == saved.entries_hash)
}

fn validate_watched_dir(entry: &WatchedDirEntry, cache_dir: &Path, scope: ScopePaths<'_>) -> bool {
    let path = Path::new(&entry.path);
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => entry.state.is_none(),
        Err(_) => false,
        Ok(meta) => entry.state.as_ref().is_some_and(|saved| {
            validate_present_watched_dir(path, &meta, saved, cache_dir, scope)
        }),
    }
}

fn watch_explicit_file(
    path: &Path,
    scope: ScopePaths<'_>,
    file_map: &mut FxHashMap<PathBuf, Option<u64>>,
    missing_set: &mut FxHashSet<PathBuf>,
) -> Option<()> {
    let clean = clean_manifest_path(path, scope.base)?;
    match std::fs::symlink_metadata(&clean) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            missing_set.insert(clean);
            Some(())
        }
        Err(_) => None,
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                resolve_scope_or_store_target(scope, &clean)?;
                let target_meta = std::fs::metadata(&clean).ok()?;
                if !target_meta.is_file() {
                    return None;
                }
                file_map.entry(clean).or_insert(None);
                Some(())
            } else if meta.is_file() {
                file_map.entry(clean).or_insert(None);
                Some(())
            } else {
                None
            }
        }
    }
}

fn collect_explicit_watched_paths(
    input: &PluginScriptInput<'_>,
    result: &AggregatedPluginResult,
    scope: ScopePaths<'_>,
    dir_set: &mut FxHashSet<PathBuf>,
    file_map: &mut FxHashMap<PathBuf, Option<u64>>,
    missing_set: &mut FxHashSet<PathBuf>,
) -> Option<()> {
    let all_roots = std::iter::once(input.config.root.as_path())
        .chain(input.workspaces.iter().map(|ws| ws.root.as_path()));

    for dir in all_roots {
        dir_set.insert(clean_manifest_path(dir, scope.base)?);
        dir_set.insert(clean_manifest_path(&dir.join("node_modules"), scope.base)?);
        dir_set.insert(clean_manifest_path(
            &dir.join("node_modules/.bin"),
            scope.base,
        )?);
        for rel in PACKAGE_MANIFESTS
            .iter()
            .chain(IGNORE_FILES)
            .chain(INSTALL_STATE_FILES)
        {
            watch_explicit_file(&dir.join(rel), scope, file_map, missing_set)?;
        }
    }

    collect_ancestor_ignore_paths(&input.config.root, scope, file_map, missing_set)?;

    watch_explicit_file(
        &input.config.root.join("pnpm-workspace.yaml"),
        scope,
        file_map,
        missing_set,
    )?;
    for rel in fallow_config::pnpm_workspace_include_paths(&input.config.root) {
        watch_explicit_file(&input.config.root.join(rel), scope, file_map, missing_set)?;
    }

    for path in result
        .resolved_config_files
        .iter()
        .chain(&result.tsconfig_references)
        .chain(&result.tsconfig_script_targets)
    {
        file_map
            .entry(clean_manifest_path(path, scope.base)?)
            .or_insert(None);
    }
    for jsx_dir in &result.tsconfig_jsx_dirs {
        file_map
            .entry(clean_manifest_path(&jsx_dir.config_path, scope.base)?)
            .or_insert(None);
    }
    Some(())
}

fn collect_ancestor_ignore_paths(
    root: &Path,
    scope: ScopePaths<'_>,
    file_map: &mut FxHashMap<PathBuf, Option<u64>>,
    missing_set: &mut FxHashSet<PathBuf>,
) -> Option<()> {
    let mut current = Some(root);
    while let Some(dir) = current {
        if !dir.starts_with(scope.base) {
            break;
        }
        for name in IGNORE_FILES {
            watch_explicit_file(&dir.join(name), scope, file_map, missing_set)?;
        }
        let git_dir = dir.join(".git");
        if let Ok(meta) = git_dir.symlink_metadata() {
            if meta.is_dir() {
                watch_explicit_file(&git_dir.join("info/exclude"), scope, file_map, missing_set)?;
            } else if meta.is_file() {
                watch_explicit_file(&git_dir, scope, file_map, missing_set)?;
            }
        }
        if dir == scope.base {
            break;
        }
        current = dir.parent();
    }
    Some(())
}

fn is_clean_below_scope(path: &Path, scope_base: &Path) -> bool {
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let base_bytes = scope_base.as_os_str().as_encoded_bytes();
    let Some(rest) = path_bytes.strip_prefix(base_bytes) else {
        return false;
    };
    if rest.is_empty() {
        return path.is_absolute();
    }
    #[cfg(unix)]
    let sep = b'/';
    #[cfg(not(unix))]
    let sep = b'\\';
    let suffix = if base_bytes.last() == Some(&sep) {
        rest
    } else {
        let Some((&first, tail)) = rest.split_first() else {
            return false;
        };
        if first != sep {
            return false;
        }
        tail
    };
    if suffix.is_empty() {
        return false;
    }
    let mut seg_start = 0;
    for (idx, &byte) in suffix.iter().enumerate() {
        #[cfg(not(unix))]
        if byte == b'/' {
            return false;
        }
        if byte == sep {
            let seg = &suffix[seg_start..idx];
            if seg.is_empty() || seg == b"." || seg == b".." {
                return false;
            }
            seg_start = idx + 1;
        }
    }
    let last = &suffix[seg_start..];
    !last.is_empty() && last != b"." && last != b".."
}

fn clean_manifest_path(path: &Path, scope_base: &Path) -> Option<PathBuf> {
    if is_clean_below_scope(path, scope_base) {
        return Some(path.to_path_buf());
    }
    if !path.is_absolute() {
        return None;
    }
    let relative = path.strip_prefix(scope_base).ok()?;
    let mut out = scope_base.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if out == scope_base {
                    return None;
                }
                if out
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.file_type().is_symlink())
                {
                    return None;
                }
                out.pop();
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn clean_manifest_path_owned(path: PathBuf, scope_base: &Path) -> Option<PathBuf> {
    if is_clean_below_scope(&path, scope_base) {
        return Some(path);
    }
    clean_manifest_path(&path, scope_base)
}

fn is_cache_artifact_name(name: &[u8]) -> bool {
    FALLOW_CACHE_ARTIFACTS
        .iter()
        .any(|artifact| artifact.as_bytes() == name)
        || name.ends_with(b".tmp")
        || name.ends_with(b".lock")
}

fn is_default_fallow_cache_dir(cache_dir: &Path) -> bool {
    cache_dir.file_name().is_some_and(|name| name == ".fallow")
}

fn is_cache_internal_path(path: &Path, cache_dir: &Path) -> bool {
    if is_default_fallow_cache_dir(cache_dir) {
        return path.starts_with(cache_dir);
    }
    path.parent() == Some(cache_dir)
        && path
            .file_name()
            .is_some_and(|name| is_cache_artifact_name(name.as_encoded_bytes()))
}

fn normalize_traced_paths(
    paths: Vec<PathBuf>,
    cache_dir: &Path,
    scope_base: &Path,
) -> Option<FxHashSet<PathBuf>> {
    let mut out = FxHashSet::default();
    for path in paths {
        if is_cache_internal_path(&path, cache_dir) {
            continue;
        }
        out.insert(clean_manifest_path_owned(path, scope_base)?);
    }
    Some(out)
}

fn normalize_traced_files(
    files: Vec<(PathBuf, Option<u64>)>,
    cache_dir: &Path,
    scope_base: &Path,
) -> Option<FxHashMap<PathBuf, Option<u64>>> {
    let mut out: FxHashMap<PathBuf, Option<u64>> = FxHashMap::default();
    for (path, observed) in files {
        if is_cache_internal_path(&path, cache_dir) {
            continue;
        }
        let clean = clean_manifest_path_owned(path, scope_base)?;
        match out.get_mut(&clean) {
            Some(existing) => match (*existing, observed) {
                (Some(prev), Some(next)) if prev != next => return None,
                (None, Some(next)) => *existing = Some(next),
                _ => {}
            },
            None => {
                out.insert(clean, observed);
            }
        }
    }
    Some(out)
}

fn verify_disk_manifests_unchanged(input: &PluginScriptInput<'_>, expected_digest: u64) -> bool {
    let disk_root_pkg = fallow_config::load_dir_package_json(&input.config.root);
    let disk_workspace_pkgs = crate::load_workspace_packages(input.workspaces);
    compute_manifests_digest(disk_root_pkg.as_ref(), &disk_workspace_pkgs) == Some(expected_digest)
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
    let manifests_digest = compute_manifests_digest(input.root_pkg, input.workspace_pkgs)?;
    if !verify_disk_manifests_unchanged(input, manifests_digest) {
        return None;
    }

    let scope_base = fallow_config::project_scope_base(&input.config.root);
    let git_exclude_digest = compute_git_exclude_digest(&input.config.root, &scope_base)?;
    let canonical_scope_base = resolve_root(&scope_base).ok()?;
    let scope = ScopePaths {
        base: &scope_base,
        canonical: &canonical_scope_base,
    };
    let cache_dir = &input.config.cache_dir;

    let mut dir_set = normalize_traced_paths(trace.dirs, cache_dir, scope.base)?;
    let mut file_map = normalize_traced_files(trace.files, cache_dir, scope.base)?;
    let mut missing_set = normalize_traced_paths(trace.missing, cache_dir, scope.base)?;
    let symlink_set = normalize_traced_paths(trace.symlinks, cache_dir, scope.base)?;
    let canonical_path_set = normalize_traced_paths(trace.canonical_paths, cache_dir, scope.base)?;

    collect_explicit_watched_paths(
        input,
        result,
        scope,
        &mut dir_set,
        &mut file_map,
        &mut missing_set,
    )?;

    let mut sorted_files: Vec<(PathBuf, Option<u64>)> =
        file_map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    sorted_files.sort_unstable_by(|(a, _), (b, _)| cmp_path_bytes(a, b));
    let watched_files = try_map_maybe_par(&sorted_files, |(path, observed)| {
        snapshot_watched_file(path, *observed, read_started_ns, scope)
    })?;

    let mut sorted_dirs: Vec<PathBuf> = dir_set.iter().cloned().collect();
    sorted_dirs.sort_unstable_by(|a, b| cmp_path_bytes(a, b));
    let watched_dirs = try_map_maybe_par(&sorted_dirs, |path| {
        snapshot_watched_dir(path, cache_dir, read_started_ns, scope)
    })?;

    let mut sorted_symlinks: Vec<PathBuf> = symlink_set
        .into_iter()
        .filter(|path| !file_map.contains_key(path))
        .collect();
    sorted_symlinks.sort_unstable_by(|a, b| cmp_path_bytes(a, b));
    let watched_symlinks = try_map_maybe_par(&sorted_symlinks, |path| {
        snapshot_watched_symlink(path, read_started_ns)
    })?;

    let mut sorted_canonical_paths: Vec<PathBuf> = canonical_path_set.into_iter().collect();
    sorted_canonical_paths.sort_unstable_by(|a, b| cmp_path_bytes(a, b));
    let watched_canonical_paths = try_map_maybe_par(&sorted_canonical_paths, |path| {
        snapshot_watched_canonical_path(path, scope)
    })?;

    let existing_watched_dirs: FxHashSet<&Path> = watched_dirs
        .iter()
        .filter(|entry| entry.state.is_some())
        .map(|entry| Path::new(entry.path.as_str()))
        .collect();

    let watched_dir_exists = verify_unmodified_present_paths(
        trace.dir_exists,
        &dir_set,
        true,
        read_started_ns,
        cache_dir,
        scope,
    )?;
    let watched_file_exists = verify_unmodified_present_paths(
        trace.file_exists,
        &file_map,
        false,
        read_started_ns,
        cache_dir,
        scope,
    )?;
    let watched_missing =
        verify_still_missing_paths(missing_set, &file_map, &dir_set, &existing_watched_dirs)?;

    Some(PluginScriptCacheManifest {
        fallow_version: env!("CARGO_PKG_VERSION").to_owned(),
        config_digest: compute_config_digest(input.config),
        workspaces_digest: compute_workspaces_digest(input.workspaces),
        manifests_digest,
        git_exclude_digest,
        discovered_files_digest: compute_discovered_files_digest(input.files),
        config_candidates_digest: compute_paths_digest(input.config_candidates),
        watched_files,
        watched_dirs,
        watched_symlinks,
        watched_canonical_paths,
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
    cache_dir: &Path,
    scope: ScopePaths<'_>,
) -> Option<Vec<WatchedPresentPathEntry>> {
    let mut kept = Vec::new();
    for path in paths {
        if is_cache_internal_path(&path, cache_dir) {
            continue;
        }
        let clean = clean_manifest_path(&path, scope.base)?;
        if already_watched.contains_path(&clean) {
            continue;
        }
        let lmeta = std::fs::symlink_metadata(&clean).ok()?;
        let canonical_target =
            resolve_scope_or_store_target(scope, &clean)?.into_canonical_target();
        if canonical_target.is_some()
            && ancestor_symlink_modified_during_run(scope.base, &clean, read_started_ns)
        {
            return None;
        }
        let meta = if lmeta.file_type().is_symlink() {
            if modified_during_run(SourceFingerprint::from_metadata(&lmeta), read_started_ns) {
                return None;
            }
            std::fs::metadata(&clean).ok()?
        } else {
            lmeta
        };
        let kind_ok = if expect_dir {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !kind_ok || modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns)
        {
            return None;
        }
        kept.push(WatchedPresentPathEntry {
            path: path_to_utf8(&clean)?,
            canonical_target,
        });
    }
    kept.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    kept.dedup_by(|a, b| a.path == b.path);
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

fn resolve_allowed_file_target<'a>(
    scope: ScopePaths<'a>,
    path: &Path,
) -> Option<(Cow<'a, Path>, PathBuf, Option<String>)> {
    let joined = if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(scope.base.join(path))
    };
    let resolved = std::fs::canonicalize(&joined).ok()?;
    if resolved.starts_with(scope.canonical) {
        return Some((Cow::Borrowed(scope.canonical), resolved, None));
    }
    let target = linked_package_file(scope.canonical, &joined)?;
    let links = links_dir(&target)?;
    let canonical_target = path_to_utf8(&target)?;
    Some((Cow::Owned(links), target, Some(canonical_target)))
}

fn hash_file_inside_scope(
    scope: ScopePaths<'_>,
    path: &Path,
) -> Option<(std::fs::Metadata, u64, Option<String>)> {
    let (open_root, resolved, canonical_target) = resolve_allowed_file_target(scope, path)?;
    let mut file = open_file_inside_resolved(&open_root, &resolved).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_WATCHED_FILE_BYTES {
        return None;
    }
    if meta.len() <= SMALL_WATCHED_FILE_BYTES {
        let mut data = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
        file.take(MAX_WATCHED_FILE_BYTES + 1)
            .read_to_end(&mut data)
            .ok()?;
        if (data.len() as u64) > MAX_WATCHED_FILE_BYTES {
            return None;
        }
        return Some((meta, xxh3_64(&data), canonical_target));
    }
    let mut hasher = Xxh3::new();
    let mut buf = [0_u8; 8192];
    let mut total = 0_u64;
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        total = total.checked_add(read as u64)?;
        if total > MAX_WATCHED_FILE_BYTES {
            return None;
        }
        hasher.update(&buf[..read]);
    }
    Some((meta, hasher.digest(), canonical_target))
}

#[cfg(unix)]
fn metadata_is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
const fn metadata_is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

fn snapshot_watched_symlink(path: &Path, read_started_ns: u64) -> Option<WatchedSymlinkEntry> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_symlink() {
        return None;
    }
    if modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns) {
        return None;
    }
    let target = std::fs::read_link(path).ok()?;
    Some(WatchedSymlinkEntry {
        path: path_to_utf8(path)?,
        target: path_to_utf8(&target)?,
    })
}

fn snapshot_watched_canonical_path(
    path: &Path,
    scope: ScopePaths<'_>,
) -> Option<WatchedCanonicalPathEntry> {
    let resolved = std::fs::canonicalize(path).ok()?;
    let canonical = if resolved.starts_with(scope.canonical) {
        path_to_utf8(&resolved)?
    } else {
        let target = linked_package_file(scope.canonical, path)?;
        path_to_utf8(&target)?
    };
    Some(WatchedCanonicalPathEntry {
        path: path_to_utf8(path)?,
        canonical,
    })
}

fn snapshot_watched_file(
    path: &Path,
    observed_hash: Option<u64>,
    read_started_ns: u64,
    scope: ScopePaths<'_>,
) -> Option<WatchedFileEntry> {
    let path_str = path_to_utf8(path)?;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let is_symlink = meta.file_type().is_symlink();
    let symlink_target = if is_symlink {
        if modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns) {
            return None;
        }
        let target = std::fs::read_link(path).ok()?;
        let target_str = path_to_utf8(&target)?;
        resolve_scope_or_store_target(scope, path)?;
        Some(target_str)
    } else {
        None
    };
    let (target_meta, content_hash, canonical_target) = hash_file_inside_scope(scope, path)?;
    if canonical_target.is_some()
        && ancestor_symlink_modified_during_run(scope.base, path, read_started_ns)
    {
        return None;
    }
    let raw_fp = SourceFingerprint::from_metadata(&target_meta);
    if modified_during_run(raw_fp, read_started_ns) {
        return None;
    }
    if let Some(expected) = observed_hash
        && content_hash != expected
    {
        return None;
    }
    let is_executable = metadata_is_executable(&target_meta);
    let fingerprint = raw_fp.for_content_read_at(read_started_ns);
    Some(WatchedFileEntry {
        path: path_str,
        fingerprint,
        content_hash,
        is_symlink,
        symlink_target,
        canonical_target,
        is_executable,
    })
}

fn snapshot_watched_dir(
    path: &Path,
    cache_dir: &Path,
    read_started_ns: u64,
    scope: ScopePaths<'_>,
) -> Option<WatchedDirEntry> {
    let path_str = path_to_utf8(path)?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(WatchedDirEntry {
            path: path_str,
            state: None,
        }),
        Err(_) => None,
        Ok(meta) => {
            let canonical_target =
                resolve_scope_or_store_target(scope, path)?.into_canonical_target();
            if canonical_target.is_some()
                && ancestor_symlink_modified_during_run(scope.base, path, read_started_ns)
            {
                return None;
            }
            let effective_meta = if meta.file_type().is_symlink() {
                if modified_during_run(SourceFingerprint::from_metadata(&meta), read_started_ns) {
                    return None;
                }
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
            let entries_hash = hash_dir_entries(path, cache_dir)?;
            let fingerprint = raw_fp.for_content_read_at(read_started_ns);
            Some(WatchedDirEntry {
                path: path_str,
                state: Some(WatchedDirState {
                    fingerprint,
                    entries_hash,
                    canonical_target,
                }),
            })
        }
    }
}

fn hash_dir_entries(dir: &Path, cache_dir: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(dir).ok()?;
    let skip_cache_name = is_default_fallow_cache_dir(cache_dir)
        .then(|| {
            cache_dir
                .parent()
                .filter(|parent| *parent == dir)
                .and_then(|_| cache_dir.file_name())
                .map(|name| name.as_encoded_bytes())
        })
        .flatten();
    let in_custom_cache_dir = !is_default_fallow_cache_dir(cache_dir) && dir == cache_dir;
    let mut items: Vec<(Vec<u8>, u8)> = Vec::new();
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name().into_encoded_bytes();
        if name == b".fallow"
            || skip_cache_name.is_some_and(|skip| name.as_slice() == skip)
            || (in_custom_cache_dir && is_cache_artifact_name(&name))
        {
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
    config.entry_patterns.hash(&mut hasher);
    config.dynamically_loaded.hash(&mut hasher);
    config.user_ignore_pattern_count.hash(&mut hasher);
    config.ignore_patterns.user_patterns().hash(&mut hasher);
    config
        .ignore_patterns
        .exception_patterns()
        .hash(&mut hasher);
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
    let mut keys: Vec<(&str, &[u8], bool)> = workspaces
        .iter()
        .map(|ws| {
            (
                ws.name.as_str(),
                ws.root.as_os_str().as_encoded_bytes(),
                ws.is_internal_dependency,
            )
        })
        .collect();
    keys.sort_unstable();
    let mut hasher = FxHasher::default();
    keys.len().hash(&mut hasher);
    for key in keys {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

fn hash_canonical_package_json(hasher: &mut Xxh3, pkg: &PackageJson) -> Option<()> {
    hash_canonical_serde(hasher, pkg)
}

fn compute_manifests_digest(
    root_pkg: Option<&PackageJson>,
    workspace_pkgs: &[LoadedWorkspacePackage],
) -> Option<u64> {
    let mut hasher = Xxh3::new();
    match root_pkg {
        Some(pkg) => {
            hasher.update(&[1]);
            hash_canonical_package_json(&mut hasher, pkg)?;
        }
        None => hasher.update(&[0]),
    }
    let mut ordered: Vec<&LoadedWorkspacePackage> = workspace_pkgs.iter().collect();
    ordered.sort_unstable_by(|(a, _), (b, _)| {
        cmp_path_bytes(&a.root, &b.root).then(a.name.cmp(&b.name))
    });
    hasher.update(&(ordered.len() as u64).to_le_bytes());
    for (ws, pkg) in ordered {
        let root_bytes = ws.root.as_os_str().as_encoded_bytes();
        hasher.update(&(root_bytes.len() as u64).to_le_bytes());
        hasher.update(root_bytes);
        hasher.update(&(ws.name.len() as u64).to_le_bytes());
        hasher.update(ws.name.as_bytes());
        hash_canonical_package_json(&mut hasher, pkg)?;
    }
    Some(hasher.digest())
}

fn hash_optional_regular_file(hasher: &mut Xxh3, path: &Path, max_bytes: u64) -> Option<()> {
    match fallow_io::read_guard::read_regular_up_to(path, max_bytes) {
        Ok(bytes) => {
            hasher.update(&[1]);
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
            Some(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            hasher.update(&[0]);
            Some(())
        }
        Err(_) => None,
    }
}

fn resolve_worktree_git_dirs(dir: &Path, git_file: &Path) -> Option<(PathBuf, PathBuf)> {
    let bytes = fallow_io::read_guard::read_regular_up_to(git_file, MAX_GIT_META_BYTES).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let raw_gitdir = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?
        .trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let worktree_git_dir = {
        let candidate = Path::new(raw_gitdir);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            dir.join(candidate)
        }
    };
    let common_git_dir = match fallow_io::read_guard::read_regular_up_to(
        &worktree_git_dir.join("commondir"),
        MAX_GIT_META_BYTES,
    ) {
        Ok(common_bytes) => {
            let rel = std::str::from_utf8(&common_bytes).ok()?.trim();
            if rel.is_empty() {
                worktree_git_dir.clone()
            } else {
                let candidate = Path::new(rel);
                if candidate.is_absolute() {
                    candidate.to_path_buf()
                } else {
                    worktree_git_dir.join(candidate)
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => worktree_git_dir.clone(),
        Err(_) => return None,
    };
    Some((worktree_git_dir, common_git_dir))
}

fn hash_global_git_excludes(hasher: &mut Xxh3) -> Option<()> {
    match ignore::gitignore::gitconfig_excludes_path() {
        Some(path) => {
            hasher.update(&[1]);
            let raw = path.as_os_str().as_encoded_bytes();
            hasher.update(&(raw.len() as u64).to_le_bytes());
            hasher.update(raw);
            hash_optional_regular_file(hasher, &path, MAX_GIT_EXCLUDE_BYTES)
        }
        None => {
            hasher.update(&[0]);
            Some(())
        }
    }
}

fn hash_worktree_excludes(hasher: &mut Xxh3, dir: &Path, git_path: &Path) -> Option<()> {
    let (worktree_git_dir, common_git_dir) = resolve_worktree_git_dirs(dir, git_path)?;
    hash_optional_regular_file(
        hasher,
        &common_git_dir.join("info/exclude"),
        MAX_GIT_EXCLUDE_BYTES,
    )?;
    if worktree_git_dir != common_git_dir {
        hash_optional_regular_file(
            hasher,
            &worktree_git_dir.join("info/exclude"),
            MAX_GIT_EXCLUDE_BYTES,
        )?;
    }
    Some(())
}

fn hash_git_entry_excludes(hasher: &mut Xxh3, dir: &Path, git_path: &Path) -> Option<bool> {
    let Ok(meta) = git_path.symlink_metadata() else {
        return Some(false);
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(git_path).ok()?;
        let target_bytes = target.as_os_str().as_encoded_bytes();
        hasher.update(&[2]);
        hasher.update(&(target_bytes.len() as u64).to_le_bytes());
        hasher.update(target_bytes);
        if git_path.is_dir() {
            hash_optional_regular_file(
                hasher,
                &git_path.join("info/exclude"),
                MAX_GIT_EXCLUDE_BYTES,
            )?;
        } else if git_path.is_file() {
            hash_worktree_excludes(hasher, dir, git_path)?;
        }
        return Some(true);
    }
    if meta.is_file() {
        hasher.update(&[1]);
        hash_worktree_excludes(hasher, dir, git_path)?;
        return Some(true);
    }
    Some(meta.is_dir())
}

fn hash_parent_ignore_files(hasher: &mut Xxh3, scope_base: &Path) {
    let mut current = scope_base.parent();
    let mut depth = 0_usize;
    while let Some(dir) = current {
        if depth >= 64 {
            break;
        }
        depth += 1;
        let ignore_path = dir.join(".ignore");
        match fallow_io::read_guard::read_regular_up_to(&ignore_path, MAX_GIT_EXCLUDE_BYTES) {
            Ok(bytes) => {
                hasher.update(&[1]);
                hasher.update(&(bytes.len() as u64).to_le_bytes());
                hasher.update(&bytes);
            }
            Err(_) => hasher.update(&[0]),
        }
        current = dir.parent();
    }
}

fn compute_git_exclude_digest(root: &Path, scope_base: &Path) -> Option<u64> {
    let mut hasher = Xxh3::new();
    hash_global_git_excludes(&mut hasher)?;
    hash_parent_ignore_files(&mut hasher, scope_base);
    let mut current = Some(root);
    while let Some(dir) = current {
        if !dir.starts_with(scope_base) {
            break;
        }
        if hash_git_entry_excludes(&mut hasher, dir, &dir.join(".git"))? {
            break;
        }
        if dir == scope_base {
            break;
        }
        current = dir.parent();
    }
    Some(hasher.digest())
}

fn compute_discovered_files_digest(files: &[DiscoveredFile]) -> u64 {
    let mut paths: Vec<&[u8]> = files
        .iter()
        .map(|file| file.path.as_os_str().as_encoded_bytes())
        .collect();
    paths.sort_unstable();
    let mut hasher = FxHasher::default();
    paths.len().hash(&mut hasher);
    for path in paths {
        path.hash(&mut hasher);
    }
    hasher.finish()
}

fn compute_paths_digest(paths: &[PathBuf]) -> u64 {
    let mut refs: Vec<&[u8]> = paths
        .iter()
        .map(|path| path.as_os_str().as_encoded_bytes())
        .collect();
    refs.sort_unstable();
    let mut hasher = FxHasher::default();
    refs.len().hash(&mut hasher);
    for path in refs {
        path.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
#[path = "plugin_cache_tests.rs"]
mod tests;
