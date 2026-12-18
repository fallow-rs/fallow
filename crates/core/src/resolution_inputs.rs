//! Hash of the non-source files and workspace facts that import resolution
//! reads, for the graph-cache mode.
//!
//! The graph-cache manifest fingerprints discovered source files only. The
//! resolver also reads `package.json` (`imports`, `exports`, `name`), Deno
//! configs (`name`, `exports`, import maps) and every `tsconfig.json` that
//! `oxc_resolver` discovers next to a source file, plus its `extends` and
//! `references` chain. An edit to one of these files changes import targets
//! without a change to any source file, so the mode must cover them.
//!
//! The resolver also reads `node_modules`, so an install changes import
//! targets too. A walk of `node_modules` costs too much, so the hash reads the
//! lockfile and the install marker that the package manager writes on each
//! install. Bun writes no install marker, so for a Bun project the hash reads
//! the package names at the top level of `node_modules`. Deno writes no
//! install marker either, so the hash reads the entry names of the Deno
//! store in `node_modules/.deno`. The graph cache payload keys the versions of
//! hoisted Bun packages (see `fallow_graph::installed_versions`).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use fallow_config::WorkspaceInfo;
use fallow_graph::cache::{CachedResolutionInput, DirEntries, ResolutionInputCache};
use fallow_types::discover::DiscoveredFile;
use fallow_types::source_fingerprint::{SourceFingerprint, now_ns};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};

/// Minimum work items before fanning out to Rayon in resolution input hashing.
const PARALLEL_MIN: usize = 4;

/// Manifests that the resolver loads from the project root and from each
/// workspace root (package maps, Deno names, exports and import maps).
const PACKAGE_MANIFESTS: &[&str] = &["package.json", "deno.json", "deno.jsonc"];

/// Files that `oxc_resolver` looks up in every ancestor directory of an
/// importing file: the nearest `package.json` (for `imports`) and the nearest
/// owning `tsconfig.json` (automatic tsconfig discovery).
const NEAREST_CONFIGS: &[&str] = &["package.json", "tsconfig.json"];

/// Direct-child lockfiles and PnP manifests at the project root, workspace
/// root, or ancestor directory.
const TOP_LEVEL_INSTALL_STATE_FILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    ".pnp.cjs",
    ".pnp.data.json",
];

/// Install markers stored inside `node_modules`.
///
/// `node_modules/.modules.yaml` of pnpm holds an install timestamp, so the
/// hash reads the copy of the lockfile in `node_modules/.pnpm/lock.yaml`
/// instead.
const NODE_MODULES_INSTALL_STATE_FILES: &[&str] = &[
    "node_modules/.package-lock.json",
    "node_modules/.pnpm/lock.yaml",
    "node_modules/.yarn-state.yml",
    "node_modules/.yarn-integrity",
];

/// Lockfiles of Bun. Bun writes no install marker in `node_modules`, so a
/// directory with one of these files keys the package names in its
/// `node_modules` (see [`bun_install_listings_for_dirs`]).
const BUN_LOCKFILES: &[&str] = &["bun.lock", "bun.lockb"];

/// The directory in `node_modules` where the isolated linker of Bun puts one
/// `<name>@<version>` directory for each installed package.
const BUN_STORE_DIR: &str = ".bun";

/// The directory in `node_modules` where Deno, with a `nodeModulesDir`
/// setting, puts one `<name>@<version>` directory for each installed npm
/// package. The top-level entries of `node_modules` are links into it.
const DENO_STORE_DIR: &str = ".deno";

/// Result of hashing resolution inputs, including the refreshed per-file
/// fingerprint cache and directory listings collected during the scan.
pub struct ResolutionInputsOutput {
    /// Combined hash of workspaces, resolution input files, entry targets, and
    /// package manager install state.
    pub hash: u64,
    /// Per-file settled fingerprints and content hashes to persist in the
    /// graph cache for subsequent warm runs.
    pub cache: ResolutionInputCache,
    /// Complete directory listings collected while scanning manifest
    /// directories, reusable for missed-probe validation.
    pub dir_listings: FxHashMap<PathBuf, DirEntries>,
}

/// Hash the workspace `(name, root)` pairs and the content of every resolver
/// input file. Every path is spelled relative to `root`, so a copy of the
/// project under another absolute path hashes the same.
#[cfg(test)]
fn resolution_inputs_hash(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    files: &[DiscoveredFile],
) -> u64 {
    resolution_inputs_hash_with_cache(root, workspaces, files, None).hash
}

struct CollectedResolutionInputs {
    input_paths: Vec<PathBuf>,
    manifest_package_jsons: FxHashSet<PathBuf>,
    dir_listings: FxHashMap<PathBuf, DirEntries>,
    install_states: Vec<(String, bool)>,
    bun_dirs: Vec<PathBuf>,
    deno_candidate_dirs: Vec<PathBuf>,
}

fn collect_resolution_inputs(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    files: &[DiscoveredFile],
    cached: Option<&ResolutionInputCache>,
) -> CollectedResolutionInputs {
    let manifest_dirs: Vec<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .collect();
    let manifest_scans = scan_manifest_dirs(&manifest_dirs);

    let mut dir_listings =
        FxHashMap::with_capacity_and_hasher(manifest_scans.len(), rustc_hash::FxBuildHasher);
    let mut scanned_dirs =
        FxHashSet::with_capacity_and_hasher(manifest_scans.len(), rustc_hash::FxBuildHasher);
    let mut inputs = FxHashSet::default();
    let mut install_states = Vec::with_capacity(manifest_scans.len());
    let mut bun_dirs = Vec::new();
    let mut deno_candidate_dirs = Vec::new();

    for scan in manifest_scans {
        let dir = scan.dir;
        scanned_dirs.insert(dir.to_path_buf());
        dir_listings.insert(dir.to_path_buf(), scan.listing);
        inputs.extend(scan.files);
        install_states.push((
            portable_key(root, &dir.join("node_modules")),
            scan.has_node_modules,
        ));
        if scan.has_bun_lock {
            bun_dirs.push(dir.to_path_buf());
        }
        if scan.has_node_modules {
            deno_candidate_dirs.push(dir.to_path_buf());
        }
    }

    let ancestors: Vec<PathBuf> = fallow_io::audit_snapshot::lookup_ancestors(root)
        .skip(1)
        .map(Path::to_path_buf)
        .collect();
    for dir in &ancestors {
        for name in TOP_LEVEL_INSTALL_STATE_FILES
            .iter()
            .chain(NODE_MODULES_INSTALL_STATE_FILES)
            .chain(NEAREST_CONFIGS)
        {
            insert_if_file(&mut inputs, dir.join(name));
        }
        if BUN_LOCKFILES.iter().any(|name| dir.join(name).is_file()) {
            bun_dirs.push(dir.clone());
        }
        deno_candidate_dirs.push(dir.clone());
    }

    let extra_source_dirs = extra_source_dirs_below_root(root, files, &scanned_dirs);
    inputs.extend(probe_nearest_configs(&extra_source_dirs));

    let tsconfigs: Vec<PathBuf> = inputs
        .iter()
        .filter(|path| is_tsconfig_name(path))
        .cloned()
        .collect();
    inputs.extend(collect_tsconfig_linked_files(root, &tsconfigs, cached));

    let manifest_package_jsons = manifest_dirs
        .iter()
        .map(|dir| dir.join("package.json"))
        .collect();

    CollectedResolutionInputs {
        input_paths: inputs.into_iter().collect(),
        manifest_package_jsons,
        dir_listings,
        install_states,
        bun_dirs,
        deno_candidate_dirs,
    }
}

/// Hash resolution inputs while reusing settled per-file content hashes from
/// `cached` when available.
///
/// Unsettled, symlinked, outside-scope, or metadata-changed files are always
/// re-read and re-hashed.
pub fn resolution_inputs_hash_with_cache(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    files: &[DiscoveredFile],
    cached: Option<&ResolutionInputCache>,
) -> ResolutionInputsOutput {
    let read_started_ns = now_ns();
    let mut hasher = FxHasher::default();

    let mut workspace_keys: Vec<(&str, String)> = workspaces
        .iter()
        .map(|ws| (ws.name.as_str(), portable_key(root, &ws.root)))
        .collect();
    workspace_keys.sort_unstable();
    hash_sorted_slice(&workspace_keys, &mut hasher);

    let mut collected = collect_resolution_inputs(root, workspaces, files, cached);
    let eval_ctx = InputEvalContext {
        root,
        read_started_ns,
        manifest_package_jsons: &collected.manifest_package_jsons,
        cached,
    };
    let evaluated: Vec<EvaluatedInput> = if collected.input_paths.len() < PARALLEL_MIN {
        collected
            .input_paths
            .iter()
            .filter_map(|path| eval_input_file(&eval_ctx, path))
            .collect()
    } else {
        collected
            .input_paths
            .par_iter()
            .filter_map(|path| eval_input_file(&eval_ctx, path))
            .collect()
    };

    let mut hashed_inputs: Vec<(String, u64)> = Vec::with_capacity(evaluated.len());
    let mut cache_entries: Vec<CachedResolutionInput> = Vec::with_capacity(evaluated.len());
    let mut entry_target_paths: Vec<PathBuf> = Vec::new();
    for item in evaluated {
        hashed_inputs.push((item.key, item.content_hash));
        if let Some(cached_item) = item.cache_entry {
            cache_entries.push(cached_item);
        }
        if let Some((dir, targets)) = item.package_entry_targets {
            entry_target_paths.extend(targets.into_iter().map(|target| dir.join(target)));
        }
    }

    hashed_inputs.sort_unstable();
    hash_sorted_slice(&hashed_inputs, &mut hasher);

    let mut entry_targets: Vec<(String, bool)> = if entry_target_paths.len() < PARALLEL_MIN {
        entry_target_paths
            .iter()
            .map(|path| (portable_key(root, path), path.exists()))
            .collect()
    } else {
        entry_target_paths
            .par_iter()
            .map(|path| (portable_key(root, path), path.exists()))
            .collect()
    };
    entry_targets.sort_unstable();
    hash_sorted_slice(&entry_targets, &mut hasher);

    collected.install_states.sort_unstable();
    hash_sorted_slice(&collected.install_states, &mut hasher);

    let mut bun_listings = bun_install_listings_for_dirs(root, &collected.bun_dirs);
    bun_listings.sort_unstable();
    hash_sorted_slice(&bun_listings, &mut hasher);

    let mut deno_listings = deno_store_listings_for_dirs(root, &collected.deno_candidate_dirs);
    deno_listings.sort_unstable();
    hash_sorted_slice(&deno_listings, &mut hasher);

    cache_entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    ResolutionInputsOutput {
        hash: hasher.finish(),
        cache: ResolutionInputCache {
            entries: cache_entries,
        },
        dir_listings: collected.dir_listings,
    }
}

fn hash_sorted_slice<T: Hash>(items: &[T], hasher: &mut FxHasher) {
    items.len().hash(hasher);
    for item in items {
        item.hash(hasher);
    }
}

struct ManifestDirScan<'a> {
    dir: &'a Path,
    listing: DirEntries,
    files: Vec<PathBuf>,
    has_node_modules: bool,
    has_bun_lock: bool,
}

fn scan_manifest_dirs<'a>(dirs: &[&'a Path]) -> Vec<ManifestDirScan<'a>> {
    if dirs.len() < PARALLEL_MIN {
        dirs.iter().map(|&dir| scan_one_manifest_dir(dir)).collect()
    } else {
        dirs.par_iter()
            .map(|&dir| scan_one_manifest_dir(dir))
            .collect()
    }
}

/// Scan one root or workspace directory with a single `read_dir` call.
///
/// The directory listing short-circuits absent manifests, lockfiles, tsconfigs,
/// and `node_modules` without per-file `stat` calls, while falling back to
/// direct filesystem checks on non-ASCII names or listing errors.
fn scan_one_manifest_dir(dir: &Path) -> ManifestDirScan<'_> {
    let (listing, listed_tsconfigs) = read_manifest_dir_listing(dir);
    match &listing {
        DirEntries::Missing => ManifestDirScan {
            dir,
            listing,
            files: Vec::new(),
            has_node_modules: false,
            has_bun_lock: false,
        },
        DirEntries::AsciiLower(_) => scan_manifest_dir_with_listing(dir, listing, listed_tsconfigs),
        DirEntries::Unknown => scan_manifest_dir_unlisted(dir, listing),
    }
}

fn scan_manifest_dir_with_listing(
    dir: &Path,
    listing: DirEntries,
    listed_tsconfigs: Vec<PathBuf>,
) -> ManifestDirScan<'_> {
    let top_level = PACKAGE_MANIFESTS
        .iter()
        .chain(TOP_LEVEL_INSTALL_STATE_FILES)
        .copied()
        .filter(|name| !listing.lacks(name));
    let (mut files, has_bun_lock) = collect_manifest_candidates(dir, top_level);
    files.extend(
        listed_tsconfigs
            .into_iter()
            .filter(|config| config.is_file()),
    );

    let has_node_modules = !listing.lacks("node_modules") && dir.join("node_modules").is_dir();
    if has_node_modules {
        let (nm_files, _) =
            collect_manifest_candidates(dir, NODE_MODULES_INSTALL_STATE_FILES.iter().copied());
        files.extend(nm_files);
    }

    ManifestDirScan {
        dir,
        listing,
        files,
        has_node_modules,
        has_bun_lock,
    }
}

fn scan_manifest_dir_unlisted(dir: &Path, listing: DirEntries) -> ManifestDirScan<'_> {
    let all_candidates = PACKAGE_MANIFESTS
        .iter()
        .chain(TOP_LEVEL_INSTALL_STATE_FILES)
        .chain(NODE_MODULES_INSTALL_STATE_FILES)
        .copied();
    let (mut files, has_bun_lock) = collect_manifest_candidates(dir, all_candidates);
    files.extend(root_level_tsconfigs(dir));
    let has_node_modules = dir.join("node_modules").is_dir();

    ManifestDirScan {
        dir,
        listing,
        files,
        has_node_modules,
        has_bun_lock,
    }
}

fn collect_manifest_candidates<'a>(
    dir: &Path,
    names: impl Iterator<Item = &'a str>,
) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::new();
    let mut has_bun_lock = false;
    for name in names {
        let path = dir.join(name);
        if path.is_file() {
            has_bun_lock |= BUN_LOCKFILES.contains(&name);
            files.push(path);
        }
    }
    (files, has_bun_lock)
}

/// Read `dir` once to build [`DirEntries`] and collect candidate
/// `tsconfig*.json` / `tsconfig*.jsonc` paths at the same time.
fn read_manifest_dir_listing(dir: &Path) -> (DirEntries, Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return (DirEntries::Missing, Vec::new());
        }
        Err(_) => return (DirEntries::Unknown, Vec::new()),
    };
    let mut names = FxHashSet::default();
    let mut tsconfigs = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return (DirEntries::Unknown, Vec::new());
        };
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().filter(|name| name.is_ascii()) else {
            return (DirEntries::Unknown, Vec::new());
        };
        let lower = name.to_ascii_lowercase();
        let entry_path = dir.join(&file_name);
        if is_tsconfig_name(&entry_path) {
            tsconfigs.push(entry_path);
        }
        names.insert(lower.into_boxed_str());
    }
    (DirEntries::AsciiLower(names), tsconfigs)
}

fn extra_source_dirs_below_root(
    root: &Path,
    files: &[DiscoveredFile],
    already_scanned: &FxHashSet<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = FxHashSet::default();
    for file in files {
        let mut dir = file.path.parent();
        while let Some(current) = dir {
            if !current.starts_with(root) || !dirs.insert(current.to_path_buf()) {
                break;
            }
            dir = current.parent();
        }
    }
    dirs.retain(|d| !already_scanned.contains(d));
    dirs.into_iter().collect()
}

fn probe_nearest_configs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let probe_dir = |dir: &PathBuf| {
        let mut found = Vec::new();
        for name in NEAREST_CONFIGS {
            let path = dir.join(name);
            if path.is_file() {
                found.push(path);
            }
        }
        found
    };
    if dirs.len() < PARALLEL_MIN {
        dirs.iter().flat_map(probe_dir).collect()
    } else {
        dirs.par_iter().flat_map(probe_dir).collect()
    }
}

fn collect_tsconfig_linked_files(
    root: &Path,
    tsconfigs: &[PathBuf],
    cached: Option<&ResolutionInputCache>,
) -> Vec<PathBuf> {
    let linked_for = |config: &PathBuf| {
        if let Some(cache) = cached {
            let key = portable_key(root, config);
            if let Some(hit) = cache.get(&key)
                && !hit.tsconfig_has_links
                && hit.fingerprint.is_trustworthy_without_content()
                && let Ok(lmeta) = config.symlink_metadata()
                && !lmeta.file_type().is_symlink()
                && lmeta.is_file()
                && SourceFingerprint::from_metadata(&lmeta) == hit.fingerprint
            {
                return Vec::new();
            }
        }
        fallow_config::tsconfig_linked_files(config)
    };
    if tsconfigs.len() < PARALLEL_MIN {
        tsconfigs.iter().flat_map(linked_for).collect()
    } else {
        tsconfigs.par_iter().flat_map(linked_for).collect()
    }
}

struct EvaluatedInput {
    key: String,
    content_hash: u64,
    cache_entry: Option<CachedResolutionInput>,
    package_entry_targets: Option<(PathBuf, Vec<String>)>,
}

struct InputEvalContext<'a> {
    root: &'a Path,
    read_started_ns: u64,
    manifest_package_jsons: &'a FxHashSet<PathBuf>,
    cached: Option<&'a ResolutionInputCache>,
}

fn eval_input_file(ctx: &InputEvalContext<'_>, path: &Path) -> Option<EvaluatedInput> {
    let root = ctx.root;
    let key = portable_key(root, path);
    let needs_entry_targets = ctx.manifest_package_jsons.contains(path);
    let is_tsconfig = is_tsconfig_name(path);
    let cached_entry = ctx.cached.and_then(|cache| cache.get(&key));
    let read_started_ns = ctx.read_started_ns;
    let lmeta = path.symlink_metadata().ok()?;
    if lmeta.file_type().is_symlink() {
        // Symlinks are never trusted from cached metadata: the target or its
        // contents can change without altering the link's own lstat metadata.
        if let Some(bytes) = crate::discover::project_read::read_project_bytes(root, path) {
            let content_hash = ResolutionInputCache::content_hash(&bytes);
            let package_entry_targets = needs_entry_targets.then(|| {
                (
                    path.parent().unwrap_or(root).to_path_buf(),
                    extract_package_entry_targets(&bytes),
                )
            });
            return Some(EvaluatedInput {
                key,
                content_hash,
                cache_entry: None,
                package_entry_targets,
            });
        }
        let metadata = std::fs::metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_file)?;
        return Some(EvaluatedInput {
            key,
            content_hash: outside_scope_hash_from_meta(&metadata),
            cache_entry: None,
            package_entry_targets: None,
        });
    }

    if !lmeta.is_file() {
        return None;
    }

    let in_scope = lmeta.len() <= fallow_io::read_guard::DEFAULT_MAX_READ_BYTES
        && crate::discover::project_read::is_non_symlink_file_in_scope(root, path);

    if in_scope {
        let current_fp = SourceFingerprint::from_metadata(&lmeta);
        if let Some(hit) = cached_entry
            && hit.fingerprint.is_trustworthy_without_content()
            && hit.fingerprint == current_fp
            && (!needs_entry_targets || hit.package_entry_targets.is_some())
        {
            let package_entry_targets = needs_entry_targets.then(|| {
                (
                    path.parent().unwrap_or(root).to_path_buf(),
                    hit.package_entry_targets.clone().unwrap_or_default(),
                )
            });
            return Some(EvaluatedInput {
                key,
                content_hash: hit.content_hash,
                cache_entry: Some(hit.clone()),
                package_entry_targets,
            });
        }

        if let Some(bytes) = crate::discover::project_read::read_project_bytes(root, path) {
            let content_hash = ResolutionInputCache::content_hash(&bytes);
            let stored_fp = current_fp.for_content_read_at(read_started_ns);
            let tsconfig_has_links = is_tsconfig && bytes_may_have_tsconfig_links(&bytes);
            let extracted_targets =
                needs_entry_targets.then(|| extract_package_entry_targets(&bytes));
            let cache_entry = CachedResolutionInput {
                key: key.clone(),
                fingerprint: stored_fp,
                content_hash,
                tsconfig_has_links,
                package_entry_targets: extracted_targets.clone(),
            };
            let package_entry_targets = extracted_targets
                .map(|targets| (path.parent().unwrap_or(root).to_path_buf(), targets));
            return Some(EvaluatedInput {
                key,
                content_hash,
                cache_entry: Some(cache_entry),
                package_entry_targets,
            });
        }
    }

    Some(EvaluatedInput {
        key,
        content_hash: outside_scope_hash_from_meta(&lmeta),
        cache_entry: None,
        package_entry_targets: None,
    })
}

fn outside_scope_hash_from_meta(metadata: &std::fs::Metadata) -> u64 {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    let key = format!("outside-scope:{}:{modified}", metadata.len());
    ResolutionInputCache::content_hash(key.as_bytes())
}

/// Conservative check for whether a tsconfig file may contain `extends` or
/// `references` keys (or Unicode escapes that could spell them).
fn bytes_may_have_tsconfig_links(bytes: &[u8]) -> bool {
    contains_subslice(bytes, b"extends")
        || contains_subslice(bytes, b"references")
        || contains_subslice(bytes, b"\\u")
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn bun_install_listings_for_dirs(root: &Path, dirs: &[PathBuf]) -> Vec<(String, Vec<String>)> {
    let mut unique: Vec<&PathBuf> = dirs.iter().collect();
    unique.sort_unstable();
    unique.dedup();
    let read_one = |dir: &&PathBuf| {
        let node_modules = dir.join("node_modules");
        let names = node_modules_package_names(&node_modules)?;
        Some((portable_key(root, &node_modules), names))
    };
    if unique.len() < PARALLEL_MIN {
        unique.iter().filter_map(read_one).collect()
    } else {
        unique.par_iter().filter_map(read_one).collect()
    }
}

fn deno_store_listings_for_dirs(root: &Path, dirs: &[PathBuf]) -> Vec<(String, Vec<String>)> {
    let mut unique: Vec<&PathBuf> = dirs.iter().collect();
    unique.sort_unstable();
    unique.dedup();
    let read_one = |dir: &&PathBuf| {
        let store = dir.join("node_modules").join(DENO_STORE_DIR);
        let mut names: Vec<String> = dir_entry_names(&store)?
            .into_iter()
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort_unstable();
        Some((portable_key(root, &store), names))
    };
    if unique.len() < PARALLEL_MIN {
        unique.iter().filter_map(read_one).collect()
    } else {
        unique.par_iter().filter_map(read_one).collect()
    }
}

fn node_modules_package_names(node_modules: &Path) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for name in dir_entry_names(node_modules)? {
        let nested = name.starts_with('@') || name == BUN_STORE_DIR;
        if nested {
            for child in dir_entry_names(&node_modules.join(&name)).unwrap_or_default() {
                names.push(format!("{name}/{child}"));
            }
        } else if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort_unstable();
    Some(names)
}

fn dir_entry_names(dir: &Path) -> Option<Vec<String>> {
    let entries = std::fs::read_dir(dir).ok()?;
    Some(
        entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
    )
}

/// `package.json` fields whose paths the resolver follows for a package
/// import. `exports` is read separately because it nests.
const PACKAGE_ENTRY_FIELDS: &[&str] = &["main", "module", "types", "typings"];

/// Extract static relative entry target paths from a `package.json` payload.
fn extract_package_entry_targets(content: &[u8]) -> Vec<String> {
    let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let mut raw_targets = Vec::new();
    for field in PACKAGE_ENTRY_FIELDS {
        if let Some(serde_json::Value::String(target)) = manifest.get(*field) {
            raw_targets.push(target.as_str());
        }
    }
    if let Some(exports) = manifest.get("exports") {
        collect_export_targets(exports, &mut raw_targets);
    }
    let mut targets = Vec::new();
    for target in raw_targets {
        if target.contains('*') {
            continue;
        }
        let relative = target.strip_prefix("./").unwrap_or(target);
        if relative.is_empty() || relative.starts_with('/') {
            continue;
        }
        targets.push(relative.to_owned());
    }
    targets
}

#[cfg(all(test, unix))]
fn package_entry_target_states(root: &Path, workspaces: &[WorkspaceInfo]) -> Vec<(String, bool)> {
    let mut states = Vec::new();
    let package_dirs = std::iter::once(root).chain(workspaces.iter().map(|ws| ws.root.as_path()));
    for dir in package_dirs {
        let Some(content) =
            crate::discover::project_read::read_project_bytes(root, &dir.join("package.json"))
        else {
            continue;
        };
        for relative in extract_package_entry_targets(&content) {
            let path = dir.join(relative);
            states.push((portable_key(root, &path), path.exists()));
        }
    }
    states
}

fn collect_export_targets<'a>(value: &'a serde_json::Value, targets: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::String(target) => targets.push(target),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_export_targets(item, targets);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_export_targets(item, targets);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
fn input_fingerprint(root: &Path, path: &Path) -> Option<Vec<u8>> {
    if let Some(content) = crate::discover::project_read::read_project_bytes(root, path) {
        return Some(content);
    }
    let metadata = std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(format!("outside-scope:{}:{modified}", metadata.len()).into_bytes())
}

fn insert_if_file(inputs: &mut FxHashSet<PathBuf>, path: PathBuf) {
    if path.is_file() {
        inputs.insert(path);
    }
}

fn root_level_tsconfigs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_tsconfig_name(path) && path.is_file())
        .collect()
}

fn is_tsconfig_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("tsconfig"))
        && path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc")
        })
}

/// Spell `path` relative to `root`, with `../` steps for a path outside the
/// root (an ancestor `tsconfig.json`, an `extends` target in a parent repo).
fn portable_key(root: &Path, path: &Path) -> String {
    for (depth, base) in root.ancestors().enumerate() {
        if let Ok(rest) = path.strip_prefix(base) {
            let mut key = "../".repeat(depth);
            key.push_str(&rest.to_string_lossy().replace('\\', "/"));
            return key;
        }
    }
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_key_spells_inside_and_outside_paths_relative_to_root() {
        let root = Path::new("/repo/app");
        assert_eq!(
            portable_key(root, Path::new("/repo/app/src/a.json")),
            "src/a.json"
        );
        assert_eq!(
            portable_key(root, Path::new("/repo/tsconfig.json")),
            "../tsconfig.json"
        );
        assert_eq!(portable_key(root, Path::new("/repo/app")), "");
    }

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }

    #[test]
    fn install_markers_of_root_and_workspaces_key_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        let workspace_root = root.join("packages/ui");
        let workspaces = vec![WorkspaceInfo {
            root: workspace_root.clone(),
            name: "ui".to_string(),
            is_internal_dependency: false,
        }];
        let root_marker = root.join("node_modules/.package-lock.json");
        let workspace_marker = workspace_root.join("node_modules/.yarn-state.yml");
        write(&root_marker, "a@1\n");
        write(&workspace_marker, "b@1\n");
        let initial = resolution_inputs_hash(&root, &workspaces, &[]);

        write(&root_marker, "a@1\n");
        assert_eq!(
            resolution_inputs_hash(&root, &workspaces, &[]),
            initial,
            "a rewrite with the same content must keep the hash"
        );

        write(&root_marker, "a@2\n");
        let root_changed = resolution_inputs_hash(&root, &workspaces, &[]);
        assert_ne!(root_changed, initial);

        write(&workspace_marker, "b@2\n");
        assert_ne!(
            resolution_inputs_hash(&root, &workspaces, &[]),
            root_changed
        );
    }

    #[test]
    fn bun_install_with_the_same_lockfile_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        write(&root.join("bun.lock"), "{}\n");
        write(&root.join("node_modules/a/package.json"), "{}");
        write(&root.join("node_modules/.cache/tool/data"), "1");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        write(&root.join("node_modules/.cache/tool/other"), "2");
        assert_eq!(
            resolution_inputs_hash(&root, &[], &[]),
            initial,
            "a tool cache in node_modules must keep the hash"
        );

        write(&root.join("node_modules/@scope/b/package.json"), "{}");
        let scoped = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(scoped, initial, "a scoped package install must change it");

        write(&root.join("node_modules/.bun/c@1.0.0/node_modules/c/x"), "");
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            scoped,
            "a package in the isolated store must change it"
        );
    }

    #[test]
    fn deno_lockfile_of_root_workspace_and_parent_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/app");
        let workspace_root = root.join("packages/ui");
        let workspaces = vec![WorkspaceInfo {
            root: workspace_root.clone(),
            name: "ui".to_string(),
            is_internal_dependency: false,
        }];
        let lockfiles = [
            root.join("deno.lock"),
            workspace_root.join("deno.lock"),
            temp.path().join("repo/deno.lock"),
        ];
        for lockfile in &lockfiles {
            write(lockfile, r#"{"version":"5"}"#);
        }
        let mut previous = resolution_inputs_hash(&root, &workspaces, &[]);
        for lockfile in &lockfiles {
            write(lockfile, r#"{"version":"5","npm":{"ms@2.1.3":{}}}"#);
            let next = resolution_inputs_hash(&root, &workspaces, &[]);
            assert_ne!(next, previous, "{} must key the hash", lockfile.display());
            previous = next;
        }
    }

    #[test]
    fn deno_store_entries_key_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        let store = root.join("node_modules/.deno");
        write(&store.join("ms@2.1.3/node_modules/ms/package.json"), "{}");
        write(&store.join(".deno.lock"), "");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        write(&store.join(".setup-cache.bin"), "state");
        assert_eq!(
            resolution_inputs_hash(&root, &[], &[]),
            initial,
            "a Deno state file in the store must keep the hash"
        );

        std::fs::rename(store.join("ms@2.1.3"), store.join("ms@2.1.2")).expect("rename");
        let downgraded = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(downgraded, initial, "a version change must change it");

        write(
            &store.join("chalk@5.6.2/node_modules/chalk/package.json"),
            "{}",
        );
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            downgraded,
            "a new package in the store must change it"
        );
    }

    #[test]
    fn lockfile_above_the_root_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/packages/app");
        std::fs::create_dir_all(&root).expect("root");
        let lockfile = temp.path().join("repo/pnpm-lock.yaml");
        write(&lockfile, "a: 1\n");
        let initial = resolution_inputs_hash(&root, &[], &[]);
        // Change the size because both writes can have the same modification time.
        write(&lockfile, "a: 10\n");
        assert_ne!(resolution_inputs_hash(&root, &[], &[]), initial);
    }

    #[test]
    fn yarn_pnp_manifest_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/packages/app");
        std::fs::create_dir_all(&root).expect("root");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        let manifest = temp.path().join("repo/.pnp.cjs");
        write(&manifest, "// pnp v1\n");
        let with_pnp = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(
            with_pnp, initial,
            "a new PnP manifest above the root must change it"
        );

        write(&root.join(".pnp.data.json"), "{}");
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            with_pnp,
            "a PnP data file at the root must change it"
        );
    }

    #[test]
    fn tsconfig_names_match_root_level_variants_only() {
        assert!(is_tsconfig_name(Path::new("tsconfig.json")));
        assert!(is_tsconfig_name(Path::new("tsconfig.app.jsonc")));
        assert!(!is_tsconfig_name(Path::new("package.json")));
        assert!(!is_tsconfig_name(Path::new("tsconfig.ts")));
    }

    /// A file in the read scope keys by content. A file above the scope keys
    /// by size and modification time. A missing file gives no key.
    #[test]
    fn input_fingerprint_keys_by_content_in_scope_and_by_size_above_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(dir.path()).expect("canonical");
        let root = base.join("project");
        let own = root.join("tsconfig.json");
        let above = base.join("tsconfig.base.json");
        write(&own, "{}");
        write(&above, "{}");
        fallow_config::clear_project_scope_bases();

        assert_eq!(input_fingerprint(&root, &own), Some(b"{}".to_vec()));
        let before = input_fingerprint(&root, &above).expect("key above the scope");
        assert!(before.starts_with(b"outside-scope:2:"));
        write(&above, "{ }");
        let after = input_fingerprint(&root, &above).expect("key above the scope");
        assert!(after.starts_with(b"outside-scope:3:"));
        assert_ne!(before, after);
        assert_eq!(input_fingerprint(&root, &root.join("missing.json")), None);
    }

    /// A `package.json` that links out of the root does not key the mode.
    #[test]
    #[cfg(unix)]
    fn a_manifest_that_links_out_of_the_root_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(
            outside.join("package.json"),
            r#"{"main":"./dist/index.js"}"#,
        )
        .expect("write");
        std::os::unix::fs::symlink(outside.join("package.json"), root.join("package.json"))
            .expect("link");
        assert!(package_entry_target_states(&root, &[]).is_empty());
    }

    #[test]
    fn unsettled_same_second_edit_never_trusts_cached_fingerprint() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let pkg = root.join("package.json");
        write(&pkg, r#"{"name":"app","main":"./a.js"}"#);

        let first = resolution_inputs_hash_with_cache(&root, &[], &[], None);
        let cached_entry = first
            .cache
            .get("package.json")
            .expect("package.json cached");
        assert!(
            !cached_entry.fingerprint.is_trustworthy_without_content(),
            "freshly written file inside settle window must clear ctime_ns"
        );

        // Same-size, same-second edit must re-read and change the hash.
        write(&pkg, r#"{"name":"app","main":"./b.js"}"#);
        let second = resolution_inputs_hash_with_cache(&root, &[], &[], Some(&first.cache));
        assert_ne!(
            first.hash, second.hash,
            "same-size edit to unsettled file must invalidate resolution_inputs_hash"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_manifest_is_always_reread_and_never_cached() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let target = root.join("real-tsconfig.json");
        let link = root.join("tsconfig.json");
        write(&target, r#"{"compilerOptions":{"baseUrl":"./a"}}"#);
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        let first = resolution_inputs_hash_with_cache(&root, &[], &[], None);
        assert!(
            first.cache.get("tsconfig.json").is_none(),
            "symlinked resolution input must not store a trustworthy cache entry"
        );

        // Edit the target behind the symlink; link lstat does not change.
        write(&target, r#"{"compilerOptions":{"baseUrl":"./b"}}"#);
        let second = resolution_inputs_hash_with_cache(&root, &[], &[], Some(&first.cache));
        assert_ne!(
            first.hash, second.hash,
            "editing symlink target must invalidate resolution_inputs_hash"
        );
    }

    #[test]
    fn settled_cached_entry_hits_and_misses_on_metadata_change() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let tsconfig = root.join("tsconfig.json");
        write(&tsconfig, r#"{"compilerOptions":{"strict":true}}"#);

        let cold = resolution_inputs_hash_with_cache(&root, &[], &[], None);
        let mut settled_cache = cold.cache.clone();
        // Simulate a settled fingerprint matching current on-disk metadata.
        let lmeta = tsconfig.symlink_metadata().expect("lstat");
        let real_fp = SourceFingerprint::from_metadata(&lmeta);
        if real_fp.is_trustworthy_without_content() {
            let entry = settled_cache
                .entries
                .iter_mut()
                .find(|e| e.key == "tsconfig.json")
                .expect("tsconfig entry");
            entry.fingerprint = real_fp;

            let warm = resolution_inputs_hash_with_cache(&root, &[], &[], Some(&settled_cache));
            assert_eq!(warm.hash, cold.hash);

            // Change file size/content so metadata no longer matches.
            write(&tsconfig, r#"{"compilerOptions":{"strict":false}}"#);
            let after_edit =
                resolution_inputs_hash_with_cache(&root, &[], &[], Some(&settled_cache));
            assert_ne!(after_edit.hash, cold.hash);
        }
    }

    #[test]
    fn intermediate_tsconfig_between_workspace_and_root_keys_the_hash() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let workspace_root = root.join("packages/app");
        let source_file = workspace_root.join("src/index.ts");
        let intermediate_tsconfig = root.join("packages/tsconfig.json");

        write(
            &root.join("package.json"),
            r#"{"workspaces":["packages/*"]}"#,
        );
        write(&workspace_root.join("package.json"), r#"{"name":"app"}"#);
        write(
            &intermediate_tsconfig,
            r#"{"compilerOptions":{"baseUrl":"./a"}}"#,
        );
        write(&source_file, "export const x = 1;\n");

        let workspaces = vec![WorkspaceInfo {
            root: workspace_root,
            name: "app".to_string(),
            is_internal_dependency: false,
        }];
        let files = vec![DiscoveredFile {
            id: fallow_types::discover::FileId(0),
            path: source_file,
            size_bytes: 20,
        }];

        let before = resolution_inputs_hash(&root, &workspaces, &files);
        write(
            &intermediate_tsconfig,
            r#"{"compilerOptions":{"baseUrl":"./b"}}"#,
        );
        let after = resolution_inputs_hash(&root, &workspaces, &files);
        assert_ne!(
            before, after,
            "editing packages/tsconfig.json between workspace root and project root must change resolution_inputs_hash"
        );
    }
}
