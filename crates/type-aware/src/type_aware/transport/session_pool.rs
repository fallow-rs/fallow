//! Bounded warm pool of persistent [`TypeAwareSession`] instances.
//!
//! Long-lived hosts such as the MCP server install one pool for the process so
//! repeated `semantic-queries` calls reuse an existing `ts.Program` sidecar
//! instead of spawning a cold sidecar per call. Before every reused query, the
//! pool fingerprints workspace sources, configs, `extends` targets, declaration
//! outputs, ancestor lockfiles, sibling workspace files, and `node_modules`
//! markers. Source edits inside the project root send incremental
//! `TypeAwareFileChanges`; config, declaration, dependency, or sibling changes
//! drop the old session and spawn a fresh sidecar so stale state cannot leak.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use fallow_types::source_fingerprint::{SourceFingerprint, now_ns};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::{SidecarTarget, TypeAwareError, TypeAwareFileChanges, TypeAwareSession};

const DEFAULT_MAX_ENTRIES: usize = 4;
const MAX_WALK_DEPTH: usize = 64;
const MAX_TRACKED_FILES: usize = 100_000;
const MAX_EXTENDS_DEPTH: usize = 16;
const MAX_ANCESTOR_DEPTH: usize = 16;
const MAX_NODE_MODULES_ENTRIES: usize = 65_536;
const MAX_NM_SUBDIR_DEPTH: usize = 16;

/// Directories skipped completely during workspace fingerprinting.
/// Output dirs such as `build` and `dist` are scanned for `.d.ts` declarations;
/// `node_modules` is fingerprinted separately via install markers and packages.
const SKIPPED_DIRS: &[&str] = &[
    ".cache",
    ".fallow",
    ".git",
    ".hg",
    ".pnpm-store",
    ".svn",
    ".turbo",
    ".yarn",
    "coverage",
    "node_modules",
    "target",
];

/// Output directories where only declaration files (`.d.ts`, `.d.mts`, `.d.cts`) are tracked.
const OUTPUT_DIRS: &[&str] = &[".next", ".nuxt", "build", "dist", "out"];

/// Package subdirectories walked for nested `.d.ts` files inside `node_modules`.
const NM_DECL_SUBDIRS: &[&str] = &["dist", "lib", "types"];

/// `node_modules` install marker paths relative to `node_modules/`.
const NODE_MODULES_MARKERS: &[&str] = &[
    ".modules.yaml",
    ".package-lock.json",
    ".pnpm/lock.yaml",
    ".yarn-integrity",
    ".yarn-state.yml",
];

/// Config and lockfile names tracked in ancestor directories up to the scope base.
const ANCESTOR_INPUT_NAMES: &[&str] = &[
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "jsconfig.json",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "tsconfig.json",
    "yarn.lock",
];

/// Source and JSON module extensions tracked for incremental invalidation.
const SOURCE_EXTENSIONS: &[&str] = &[
    "astro", "cjs", "cts", "js", "json", "jsx", "mdx", "mjs", "mts", "svelte", "ts", "tsx", "vue",
];

static INSTALLED_POOL: RwLock<Option<Arc<WarmTypeAwarePool>>> = RwLock::new(None);

/// Install or replace the process-wide warm type-aware session pool.
///
/// Passing `None` clears the installed pool and shuts down every cached
/// persistent sidecar child process.
pub fn install_session_pool(pool: Option<Arc<WarmTypeAwarePool>>) {
    let previous = {
        let mut slot = INSTALLED_POOL
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *slot, pool)
    };
    if let Some(previous) = previous {
        previous.shutdown();
    }
}

/// Return a clone of the currently installed session pool, if any.
pub(super) fn installed() -> Option<Arc<WarmTypeAwarePool>> {
    INSTALLED_POOL
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Capacity limits for a [`WarmTypeAwarePool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarmTypeAwarePoolLimits {
    /// Maximum number of canonical project roots retained in memory.
    /// Evicting an entry terminates its sidecar process.
    max_entries: usize,
}

impl Default for WarmTypeAwarePoolLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }
}

#[cfg(all(test, unix))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WarmTypeAwareCounts {
    requests: usize,
    session_reuses: usize,
    session_spawns: usize,
    invalidations: usize,
}

/// Bounded LRU pool of persistent [`TypeAwareSession`] instances keyed by
/// canonical project root.
pub struct WarmTypeAwarePool {
    limits: WarmTypeAwarePoolLimits,
    entries: Mutex<Vec<PooledSession>>,
    closed: AtomicBool,
    #[cfg(all(test, unix))]
    requests: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, unix))]
    session_reuses: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, unix))]
    session_spawns: std::sync::atomic::AtomicUsize,
    #[cfg(all(test, unix))]
    invalidations: std::sync::atomic::AtomicUsize,
}

struct PooledSession {
    root: PathBuf,
    sidecar: PathBuf,
    from_override: bool,
    run_external_code: bool,
    session: TypeAwareSession,
    snapshot: WorkspaceSnapshot,
}

impl PooledSession {
    fn target(&self) -> SidecarTarget<'_> {
        SidecarTarget {
            path: &self.sidecar,
            from_override: self.from_override,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigStamp {
    disk_path: PathBuf,
    is_dir: bool,
    fingerprint: SourceFingerprint,
    /// Content digest populated only for regular files whose `fingerprint` is
    /// not settled before `read_started_ns`.
    content_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone)]
struct WorkspaceSnapshot {
    read_started_ns: u64,
    configs: FxHashMap<PathBuf, ConfigStamp>,
    sources: FxHashMap<PathBuf, SourceFingerprint>,
    incomplete: bool,
}

#[derive(Debug)]
enum SnapshotDiff {
    Unchanged,
    Incremental(TypeAwareFileChanges),
    Respawn,
}

impl WarmTypeAwarePool {
    /// Create a new warm session pool with the given limits.
    #[must_use]
    pub fn new(limits: WarmTypeAwarePoolLimits) -> Self {
        Self {
            limits,
            entries: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            #[cfg(all(test, unix))]
            requests: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, unix))]
            session_reuses: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, unix))]
            session_spawns: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(test, unix))]
            invalidations: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(all(test, unix))]
    fn counts(&self) -> WarmTypeAwareCounts {
        WarmTypeAwareCounts {
            requests: self.requests.load(Ordering::Relaxed),
            session_reuses: self.session_reuses.load(Ordering::Relaxed),
            session_spawns: self.session_spawns.load(Ordering::Relaxed),
            invalidations: self.invalidations.load(Ordering::Relaxed),
        }
    }

    #[cfg(all(test, unix))]
    fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Close the pool and terminate every retained sidecar session.
    pub fn shutdown(&self) {
        let drained: Vec<PooledSession> = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            self.closed.store(true, Ordering::SeqCst);
            std::mem::take(&mut *entries)
        };
        drop(drained);
    }

    /// Execute one `semantic-queries` request using a warm session for `root`,
    /// spawning a fresh session on miss or config/dependency change, and
    /// applying incremental file changes on source edits.
    pub(super) fn run_semantic_request<Request, Response>(
        &self,
        root: &Path,
        sidecar: SidecarTarget<'_>,
        run_external_code: bool,
        request: &Request,
    ) -> Result<Response, TypeAwareError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        // No later shutdown would end a process that starts now.
        if self.closed.load(Ordering::SeqCst) {
            return Err(TypeAwareError::from(
                "warm type-aware session pool is closed".to_string(),
            ));
        }
        #[cfg(all(test, unix))]
        self.requests.fetch_add(1, Ordering::Relaxed);

        // Take any pooled entry BEFORE snapshotting so `fresh_snapshot` is
        // always strictly newer than `entry.snapshot` under concurrent calls.
        let taken = self.take(root, sidecar, run_external_code);
        let fresh_snapshot = snapshot_workspace(root);

        let (mut entry, changes) = match taken {
            Some(entry) => match diff_snapshots(&entry.snapshot, &fresh_snapshot) {
                SnapshotDiff::Unchanged => {
                    #[cfg(all(test, unix))]
                    self.session_reuses.fetch_add(1, Ordering::Relaxed);
                    (entry, None)
                }
                SnapshotDiff::Incremental(changes) => {
                    #[cfg(all(test, unix))]
                    {
                        self.session_reuses.fetch_add(1, Ordering::Relaxed);
                        self.invalidations.fetch_add(1, Ordering::Relaxed);
                    }
                    (entry, Some(changes))
                }
                SnapshotDiff::Respawn => {
                    drop(entry);
                    #[cfg(all(test, unix))]
                    {
                        self.invalidations.fetch_add(1, Ordering::Relaxed);
                        self.session_spawns.fetch_add(1, Ordering::Relaxed);
                    }
                    (
                        spawn_entry(root, sidecar, run_external_code, fresh_snapshot.clone())?,
                        None,
                    )
                }
            },
            None => {
                #[cfg(all(test, unix))]
                self.session_spawns.fetch_add(1, Ordering::Relaxed);
                (
                    spawn_entry(root, sidecar, run_external_code, fresh_snapshot.clone())?,
                    None,
                )
            }
        };

        let response = entry
            .session
            .run_semantic_request(root, request, changes.as_ref())?;
        entry.snapshot = fresh_snapshot;
        self.put(entry);
        Ok(response)
    }

    fn take(
        &self,
        root: &Path,
        sidecar: SidecarTarget<'_>,
        run_external_code: bool,
    ) -> Option<PooledSession> {
        let mut stale = None;
        let found = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if self.closed.load(Ordering::SeqCst) {
                return None;
            }
            let index = entries.iter().position(|entry| {
                entry.root == root && entry.run_external_code == run_external_code
            })?;
            let entry = entries.remove(index);
            drop(entries);
            if entry.target() == sidecar {
                Some(entry)
            } else {
                stale = Some(entry);
                None
            }
        };
        drop(stale);
        found
    }

    fn put(&self, entry: PooledSession) {
        if self.limits.max_entries == 0 {
            drop(entry);
            return;
        }
        let evicted = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if self.closed.load(Ordering::SeqCst) {
                drop(entries);
                drop(entry);
                return;
            }
            let mut evicted = Vec::new();
            if let Some(existing) = entries.iter().position(|item| {
                item.root == entry.root && item.run_external_code == entry.run_external_code
            }) {
                evicted.push(entries.remove(existing));
            }
            while entries.len() >= self.limits.max_entries {
                evicted.push(entries.remove(0));
            }
            entries.push(entry);
            evicted
        };
        drop(evicted);
    }
}

impl Drop for WarmTypeAwarePool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_entry(
    root: &Path,
    sidecar: SidecarTarget<'_>,
    run_external_code: bool,
    snapshot: WorkspaceSnapshot,
) -> Result<PooledSession, TypeAwareError> {
    let session = TypeAwareSession::new_with_sidecar(root, sidecar, run_external_code)?;
    Ok(PooledSession {
        root: root.to_path_buf(),
        sidecar: sidecar.path.to_path_buf(),
        from_override: sidecar.from_override,
        run_external_code,
        session,
        snapshot,
    })
}

fn hash_file_contents(path: &Path) -> Option<[u8; 32]> {
    let bytes = std::fs::read(path).ok()?;
    Some(Sha256::digest(&bytes).into())
}

fn is_declaration_file(name: &str) -> bool {
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

fn is_tsconfig_like(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    (name.starts_with("tsconfig") || name.starts_with("jsconfig"))
        && Path::new(name).extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("jsonc")
        })
}

fn is_source_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            SOURCE_EXTENSIONS
                .iter()
                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        })
}

fn record_config_stamp(
    snapshot: &mut WorkspaceSnapshot,
    key: PathBuf,
    path: &Path,
    metadata: &std::fs::Metadata,
) {
    let is_dir = metadata.is_dir();
    let fingerprint = SourceFingerprint::from_metadata(metadata);
    let content_hash = if is_dir || fingerprint.is_settled_before(snapshot.read_started_ns) {
        None
    } else {
        let Some(digest) = hash_file_contents(path) else {
            snapshot.incomplete = true;
            return;
        };
        Some(digest)
    };
    snapshot.configs.insert(
        key,
        ConfigStamp {
            disk_path: path.to_path_buf(),
            is_dir,
            fingerprint,
            content_hash,
        },
    );
}

fn snapshot_workspace(root: &Path) -> WorkspaceSnapshot {
    let scope_base = fallow_config::project_scope_base(root);
    let scope_base = dunce::canonicalize(&scope_base).unwrap_or(scope_base);
    let mut walker = SnapshotWalker {
        root,
        skip_subtree: None,
        all_as_config: false,
        snapshot: WorkspaceSnapshot {
            read_started_ns: now_ns(),
            configs: FxHashMap::default(),
            sources: FxHashMap::default(),
            incomplete: false,
        },
        tsconfig_paths: Vec::new(),
    };
    walker.walk_dir(root, 0, false);

    // When `root` is a sub-package of a monorepo, also track sibling workspace
    // sources and configs under `scope_base` as config inputs (respawning on
    // edit, since `cli.mjs` rejects file_changes outside `root`).
    if scope_base != root && root.starts_with(&scope_base) {
        walker.skip_subtree = Some(root);
        walker.all_as_config = true;
        walker.walk_dir(&scope_base, 0, false);
        walker.skip_subtree = None;
        walker.all_as_config = false;
    }

    let mut nm_budget = MAX_NODE_MODULES_ENTRIES;
    snapshot_ancestors(
        root,
        &scope_base,
        &mut walker.snapshot,
        &mut walker.tsconfig_paths,
        &mut nm_budget,
    );
    snapshot_node_modules(
        &root.join("node_modules"),
        root,
        &mut walker.snapshot,
        &mut nm_budget,
    );

    let mut visited = FxHashSet::default();
    for config_path in walker.tsconfig_paths {
        follow_tsconfig_extends(
            &config_path,
            &scope_base,
            0,
            &mut visited,
            &mut walker.snapshot,
        );
    }
    walker.snapshot
}

struct SnapshotWalker<'a> {
    root: &'a Path,
    skip_subtree: Option<&'a Path>,
    all_as_config: bool,
    snapshot: WorkspaceSnapshot,
    tsconfig_paths: Vec<PathBuf>,
}

impl SnapshotWalker<'_> {
    fn walk_dir(&mut self, dir: &Path, depth: usize, declarations_only: bool) {
        if depth > MAX_WALK_DEPTH || self.snapshot.incomplete {
            self.snapshot.incomplete = true;
            return;
        }
        if self.skip_subtree.is_some_and(|skip| dir == skip) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            self.snapshot.incomplete = true;
            return;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.snapshot.incomplete = true;
                continue;
            };
            self.visit_entry(&entry, depth, declarations_only);
            if self.snapshot.incomplete {
                return;
            }
        }
    }

    fn visit_entry(&mut self, entry: &std::fs::DirEntry, depth: usize, declarations_only: bool) {
        let Ok(file_type) = entry.file_type() else {
            self.snapshot.incomplete = true;
            return;
        };
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();

        if file_type.is_dir() {
            if !SKIPPED_DIRS.contains(&name_str.as_ref()) {
                let child_decl_only = declarations_only || OUTPUT_DIRS.contains(&name_str.as_ref());
                self.walk_dir(&path, depth + 1, child_decl_only);
            }
            return;
        }

        let Some(metadata) = self.regular_file_metadata(entry, &path, file_type) else {
            return;
        };
        self.record_file(&path, &name_str, &metadata, declarations_only);
    }

    fn regular_file_metadata(
        &mut self,
        entry: &std::fs::DirEntry,
        path: &Path,
        file_type: std::fs::FileType,
    ) -> Option<std::fs::Metadata> {
        if file_type.is_symlink() {
            let meta = std::fs::metadata(path).ok()?;
            return meta.is_file().then_some(meta);
        }
        #[expect(
            clippy::filetype_is_file,
            reason = "skip special files such as sockets and FIFOs; symlinks and directories are handled above"
        )]
        if !file_type.is_file() {
            return None;
        }
        match entry.metadata() {
            Ok(meta) => Some(meta),
            Err(_) => {
                self.snapshot.incomplete = true;
                None
            }
        }
    }

    fn record_file(
        &mut self,
        path: &Path,
        name: &str,
        metadata: &std::fs::Metadata,
        declarations_only: bool,
    ) {
        if declarations_only {
            if is_declaration_file(name) {
                self.insert_config_or_overflow(path, metadata);
            }
            return;
        }

        let is_config = fallow_config::is_session_input_file(path);
        let is_source = !is_config && is_source_file(path);
        if !is_config && !is_source {
            return;
        }
        if self.at_file_limit() {
            self.snapshot.incomplete = true;
            return;
        }
        if is_config || self.all_as_config {
            let key = path
                .strip_prefix(self.root)
                .map_or_else(|_| path.to_path_buf(), Path::to_path_buf);
            record_config_stamp(&mut self.snapshot, key, path, metadata);
            if is_config && is_tsconfig_like(path) {
                self.tsconfig_paths.push(path.to_path_buf());
            }
        } else if let Ok(rel) = path.strip_prefix(self.root) {
            self.snapshot.sources.insert(
                rel.to_path_buf(),
                SourceFingerprint::from_metadata(metadata),
            );
        }
    }

    fn insert_config_or_overflow(&mut self, path: &Path, metadata: &std::fs::Metadata) {
        if self.at_file_limit() {
            self.snapshot.incomplete = true;
            return;
        }
        let key = path
            .strip_prefix(self.root)
            .map_or_else(|_| path.to_path_buf(), Path::to_path_buf);
        record_config_stamp(&mut self.snapshot, key, path, metadata);
    }

    fn at_file_limit(&self) -> bool {
        self.snapshot.configs.len() + self.snapshot.sources.len() >= MAX_TRACKED_FILES
    }
}

fn snapshot_ancestors(
    root: &Path,
    scope_base: &Path,
    snapshot: &mut WorkspaceSnapshot,
    tsconfig_paths: &mut Vec<PathBuf>,
    nm_budget: &mut usize,
) {
    if root == scope_base {
        return;
    }
    let mut current = root.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(dir) = current else {
            break;
        };
        snapshot_ancestor_dir(dir, root, snapshot, tsconfig_paths, nm_budget);
        if dir == scope_base {
            break;
        }
        current = dir.parent();
    }
}

fn snapshot_ancestor_dir(
    dir: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    tsconfig_paths: &mut Vec<PathBuf>,
    nm_budget: &mut usize,
) {
    for name in ANCESTOR_INPUT_NAMES {
        let candidate = dir.join(name);
        if let Ok(meta) = std::fs::metadata(&candidate)
            && meta.is_file()
        {
            record_config_stamp(snapshot, candidate.clone(), &candidate, &meta);
            if is_tsconfig_like(&candidate) {
                tsconfig_paths.push(candidate);
            }
        }
    }
    snapshot_node_modules(&dir.join("node_modules"), root, snapshot, nm_budget);
}

fn snapshot_node_modules(
    nm_dir: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    let Ok(nm_meta) = std::fs::metadata(nm_dir) else {
        return;
    };
    if !nm_meta.is_dir() {
        return;
    }
    let key = nm_dir.strip_prefix(root).unwrap_or(nm_dir).to_path_buf();
    record_config_stamp(snapshot, key, nm_dir, &nm_meta);
    snapshot_nm_markers(nm_dir, root, snapshot);
    snapshot_nm_entries(nm_dir, root, snapshot, budget);
}

fn snapshot_nm_markers(nm_dir: &Path, root: &Path, snapshot: &mut WorkspaceSnapshot) {
    for marker in NODE_MODULES_MARKERS {
        let path = nm_dir.join(marker);
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
        {
            let key = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            record_config_stamp(snapshot, key, &path, &meta);
        }
    }
}

fn snapshot_nm_entries(
    nm_dir: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    let Ok(entries) = std::fs::read_dir(nm_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if name_str.starts_with('@') {
            snapshot_nm_scoped_dir(&path, root, snapshot, budget);
        } else {
            snapshot_nm_package(&path, root, snapshot, budget);
        }
        if snapshot.incomplete {
            return;
        }
    }
}

fn snapshot_nm_scoped_dir(
    scope_dir: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    let Ok(scoped) = std::fs::read_dir(scope_dir) else {
        return;
    };
    for pkg in scoped.flatten() {
        snapshot_nm_package(&pkg.path(), root, snapshot, budget);
        if snapshot.incomplete {
            return;
        }
    }
}

fn snapshot_nm_package(
    pkg_dir: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    let Ok(entries) = std::fs::read_dir(pkg_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        if name_str == "package.json" {
            record_nm_file(&path, root, snapshot, budget);
            snapshot_nm_declared_types(pkg_dir, &path, root, snapshot, budget);
        } else if is_declaration_file(&name_str) {
            record_nm_file(&path, root, snapshot, budget);
        } else if NM_DECL_SUBDIRS.contains(&name_str.as_ref()) {
            snapshot_nm_decl_subdir(&path, root, 0, snapshot, budget);
        }
        if snapshot.incomplete {
            return;
        }
    }
}

fn snapshot_nm_declared_types(
    pkg_dir: &Path,
    pkg_json: &Path,
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    let Ok(raw) = std::fs::read_to_string(pkg_json) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    for field in ["types", "typings"] {
        if let Some(rel) = json.get(field).and_then(serde_json::Value::as_str) {
            record_nm_file(&pkg_dir.join(rel), root, snapshot, budget);
        }
    }
}

fn snapshot_nm_decl_subdir(
    dir: &Path,
    root: &Path,
    depth: usize,
    snapshot: &mut WorkspaceSnapshot,
    budget: &mut usize,
) {
    if snapshot.incomplete {
        return;
    }
    if depth >= MAX_NM_SUBDIR_DEPTH {
        snapshot.incomplete = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            snapshot_nm_decl_subdir(&path, root, depth + 1, snapshot, budget);
        } else if is_declaration_file(&name_str) {
            record_nm_file(&path, root, snapshot, budget);
        }
        if snapshot.incomplete {
            return;
        }
    }
}

fn record_nm_file(path: &Path, root: &Path, snapshot: &mut WorkspaceSnapshot, budget: &mut usize) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    if *budget == 0 {
        snapshot.incomplete = true;
        return;
    }
    *budget -= 1;
    let key = path.strip_prefix(root).unwrap_or(path).to_path_buf();
    record_config_stamp(snapshot, key, path, &meta);
}

fn follow_tsconfig_extends(
    config_path: &Path,
    scope_base: &Path,
    depth: usize,
    visited: &mut FxHashSet<PathBuf>,
    snapshot: &mut WorkspaceSnapshot,
) {
    if depth >= MAX_EXTENDS_DEPTH {
        return;
    }
    let canonical = dunce::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    if !visited.insert(canonical.clone()) {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&canonical) else {
        return;
    };
    let Some(base_dir) = canonical.parent() else {
        return;
    };
    for spec in extract_extends_specifiers(&raw) {
        let Some(target) = resolve_extends_target(base_dir, scope_base, &spec) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(&target) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        record_config_stamp(snapshot, target.clone(), &target, &meta);
        follow_tsconfig_extends(&target, scope_base, depth + 1, visited, snapshot);
    }
}

fn extract_extends_specifiers(raw: &str) -> Vec<String> {
    let stripped = strip_jsonc(raw);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&stripped) else {
        return Vec::new();
    };
    match value.get("extends") {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn resolve_extends_target(base_dir: &Path, scope_base: &Path, spec: &str) -> Option<PathBuf> {
    if spec.starts_with('.') || Path::new(spec).is_absolute() {
        return resolve_tsconfig_candidate(&base_dir.join(spec));
    }
    let mut current = Some(base_dir);
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(dir) = current else {
            break;
        };
        if let Some(found) = resolve_tsconfig_candidate(&dir.join("node_modules").join(spec)) {
            return Some(found);
        }
        if dir == scope_base {
            break;
        }
        current = dir.parent();
    }
    None
}

fn resolve_tsconfig_candidate(candidate: &Path) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    let with_json = PathBuf::from(format!("{}.json", candidate.display()));
    if with_json.is_file() {
        return Some(with_json);
    }
    let nested = candidate.join("tsconfig.json");
    nested.is_file().then_some(nested)
}

/// Strip `//` line comments, `/* */` block comments, and trailing commas so
/// `serde_json` can parse `tsconfig.json` / `tsconfig.jsonc` files.
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            out.push(b);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i]);
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push(b);
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(b);
            i += 1;
        }
    }
    remove_trailing_commas(&String::from_utf8_lossy(&out))
}

fn remove_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            out.push(b);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i]);
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push(b);
        } else if b == b',' && next_non_ws_is_closer(bytes, i + 1) {
            // Drop trailing comma before `}` or `]`.
        } else {
            out.push(b);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn next_non_ws_is_closer(bytes: &[u8], mut idx: usize) -> bool {
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    idx < bytes.len() && matches!(bytes[idx], b'}' | b']')
}

fn config_stamp_unchanged(
    prev_read_started_ns: u64,
    prev_stamp: &ConfigStamp,
    fresh_stamp: &ConfigStamp,
) -> bool {
    if prev_stamp.is_dir || fresh_stamp.is_dir {
        return prev_stamp.is_dir == fresh_stamp.is_dir
            && prev_stamp.fingerprint == fresh_stamp.fingerprint;
    }
    if prev_stamp
        .fingerprint
        .is_settled_before(prev_read_started_ns)
        && prev_stamp.fingerprint == fresh_stamp.fingerprint
    {
        return true;
    }
    if prev_stamp.content_hash.is_some() && prev_stamp.content_hash == fresh_stamp.content_hash {
        return true;
    }
    // Settle transition: call 1 stored a hash because the file was young, and
    // call 2 saw the same metadata now settled. Hash the file once to avoid a
    // spurious respawn across the settle boundary.
    if prev_stamp.fingerprint == fresh_stamp.fingerprint
        && let Some(prev_hash) = prev_stamp.content_hash
        && fresh_stamp.content_hash.is_none()
    {
        return hash_file_contents(&fresh_stamp.disk_path) == Some(prev_hash);
    }
    false
}

fn configs_changed(prev: &WorkspaceSnapshot, fresh: &WorkspaceSnapshot) -> bool {
    if prev.incomplete || fresh.incomplete || prev.configs.len() != fresh.configs.len() {
        return true;
    }
    prev.configs.iter().any(|(path, prev_stamp)| {
        let Some(fresh_stamp) = fresh.configs.get(path) else {
            return true;
        };
        !config_stamp_unchanged(prev.read_started_ns, prev_stamp, fresh_stamp)
    })
}

fn diff_snapshots(prev: &WorkspaceSnapshot, fresh: &WorkspaceSnapshot) -> SnapshotDiff {
    if configs_changed(prev, fresh) {
        return SnapshotDiff::Respawn;
    }

    let mut changed = Vec::new();
    let mut created = Vec::new();
    let mut deleted = Vec::new();

    for (path, fresh_fp) in &fresh.sources {
        match prev.sources.get(path) {
            None => created.push(path.clone()),
            Some(prev_fp) => {
                if fresh_fp != prev_fp || !prev_fp.is_settled_before(prev.read_started_ns) {
                    changed.push(path.clone());
                }
            }
        }
    }
    for path in prev.sources.keys() {
        if !fresh.sources.contains_key(path) {
            deleted.push(path.clone());
        }
    }

    if changed.is_empty() && created.is_empty() && deleted.is_empty() {
        return SnapshotDiff::Unchanged;
    }

    changed.sort();
    created.sort();
    deleted.sort();
    SnapshotDiff::Incremental(TypeAwareFileChanges {
        changed,
        created,
        deleted,
        invalidate_all: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::type_aware::transport::{sibling, tests::lock_sidecar_lifecycle_tests};
    #[cfg(unix)]
    use serde::Deserialize;

    fn settled_snapshot(
        configs: &[(&str, SourceFingerprint)],
        sources: &[(&str, SourceFingerprint)],
    ) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            read_started_ns: 10_000_000_000,
            configs: configs
                .iter()
                .map(|(path, fp)| {
                    (
                        PathBuf::from(path),
                        ConfigStamp {
                            disk_path: PathBuf::from(path),
                            is_dir: false,
                            fingerprint: *fp,
                            content_hash: None,
                        },
                    )
                })
                .collect(),
            sources: sources
                .iter()
                .map(|(path, fp)| (PathBuf::from(path), *fp))
                .collect(),
            incomplete: false,
        }
    }

    #[test]
    fn unchanged_settled_workspace_produces_unchanged() {
        let fp = SourceFingerprint::with_ctime(1_000, 1_000, 42);
        let prev = settled_snapshot(&[("tsconfig.json", fp)], &[("src/a.ts", fp)]);
        let fresh = settled_snapshot(&[("tsconfig.json", fp)], &[("src/a.ts", fp)]);
        assert!(matches!(
            diff_snapshots(&prev, &fresh),
            SnapshotDiff::Unchanged
        ));
    }

    #[test]
    fn settle_transition_and_directory_stamps_do_not_cause_spurious_respawn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = dir.path().join("tsconfig.json");
        std::fs::write(&cfg, "{}").expect("write cfg");
        let hash = hash_file_contents(&cfg).expect("hash");

        let fp_unsettled = SourceFingerprint::with_ctime(9_999_999_999, 9_999_999_999, 2);
        let prev_stamp = ConfigStamp {
            disk_path: cfg.clone(),
            is_dir: false,
            fingerprint: fp_unsettled,
            content_hash: Some(hash),
        };
        let fresh_stamp = ConfigStamp {
            disk_path: cfg,
            is_dir: false,
            fingerprint: fp_unsettled,
            content_hash: None,
        };
        assert!(
            config_stamp_unchanged(10_000_000_000, &prev_stamp, &fresh_stamp),
            "unsettled-to-settled transition with identical file must not respawn"
        );

        // Windows directories have ctime == 0 and no content hash.
        let win_dir_fp = SourceFingerprint::new(1_000, 0);
        let dir_stamp = ConfigStamp {
            disk_path: PathBuf::from("node_modules"),
            is_dir: true,
            fingerprint: win_dir_fp,
            content_hash: None,
        };
        assert!(
            config_stamp_unchanged(10_000_000_000, &dir_stamp, &dir_stamp),
            "unchanged directory stamp with ctime == 0 must not respawn"
        );
    }

    #[test]
    fn source_edit_add_and_delete_produce_incremental_changes() {
        let fp1 = SourceFingerprint::with_ctime(1_000, 1_000, 42);
        let fp2 = SourceFingerprint::with_ctime(2_000, 2_000, 45);
        let prev = settled_snapshot(
            &[("tsconfig.json", fp1)],
            &[("src/a.ts", fp1), ("src/removed.ts", fp1)],
        );
        let fresh = settled_snapshot(
            &[("tsconfig.json", fp1)],
            &[("src/a.ts", fp2), ("src/added.ts", fp2)],
        );
        let SnapshotDiff::Incremental(changes) = diff_snapshots(&prev, &fresh) else {
            panic!("expected incremental changes");
        };
        assert!(!changes.invalidate_all);
        assert_eq!(changes.changed, vec![PathBuf::from("src/a.ts")]);
        assert_eq!(changes.created, vec![PathBuf::from("src/added.ts")]);
        assert_eq!(changes.deleted, vec![PathBuf::from("src/removed.ts")]);
    }

    #[test]
    fn tsconfig_change_triggers_respawn() {
        let fp1 = SourceFingerprint::with_ctime(1_000, 1_000, 42);
        let fp2 = SourceFingerprint::with_ctime(2_000, 2_000, 43);
        let prev = settled_snapshot(&[("tsconfig.json", fp1)], &[("src/a.ts", fp1)]);
        let fresh = settled_snapshot(&[("tsconfig.json", fp2)], &[("src/a.ts", fp1)]);
        assert!(matches!(
            diff_snapshots(&prev, &fresh),
            SnapshotDiff::Respawn
        ));
    }

    #[test]
    fn tracks_monorepo_siblings_hoisted_extends_ancestor_lockfile_and_nested_nm_dts() {
        let temp = tempfile::tempdir().expect("tempdir");
        let repo = dunce::canonicalize(temp.path()).expect("canonical");
        let app = repo.join("packages/app");
        let lib = repo.join("packages/lib");
        std::fs::create_dir_all(app.join("src")).expect("app src");
        std::fs::create_dir_all(app.join("node_modules/dep/dist")).expect("dep dist");
        std::fs::create_dir_all(lib.join("src")).expect("lib src");
        std::fs::create_dir_all(repo.join("node_modules/@acme/tsconfig")).expect("hoisted");

        std::fs::write(
            repo.join("pnpm-workspace.yaml"),
            "packages:\n  - packages/*\n",
        )
        .expect("pnpm-workspace");
        std::fs::write(repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").expect("lock");
        std::fs::write(
            repo.join("node_modules/@acme/tsconfig/base.json"),
            r#"{"compilerOptions":{"strict":true}}"#,
        )
        .expect("hoisted base");
        std::fs::write(
            app.join("tsconfig.json"),
            r#"{"extends":"@acme/tsconfig/base.json"}"#,
        )
        .expect("app tsconfig");
        std::fs::write(app.join("src/index.ts"), "export const a = 1;").expect("app index");
        std::fs::write(lib.join("src/index.ts"), "export const lib = 1;").expect("lib index");
        std::fs::write(
            app.join("node_modules/dep/package.json"),
            r#"{"name":"dep","types":"dist/index.d.ts"}"#,
        )
        .expect("dep pkg");
        std::fs::write(
            app.join("node_modules/dep/dist/index.d.ts"),
            "export type Dep = 1;",
        )
        .expect("dep dts");

        // 1. Sibling source edit outside `packages/app` triggers Respawn.
        let s1 = snapshot_workspace(&app);
        std::fs::write(lib.join("src/index.ts"), "export const lib = 2;").expect("edit lib");
        assert!(matches!(
            diff_snapshots(&s1, &snapshot_workspace(&app)),
            SnapshotDiff::Respawn
        ));

        // 2. Hoisted `@acme/tsconfig/base.json` edit triggers Respawn.
        let s2 = snapshot_workspace(&app);
        std::fs::write(
            repo.join("node_modules/@acme/tsconfig/base.json"),
            r#"{"compilerOptions":{"strict":false}}"#,
        )
        .expect("edit hoisted");
        assert!(matches!(
            diff_snapshots(&s2, &snapshot_workspace(&app)),
            SnapshotDiff::Respawn
        ));

        // 3. Ancestor `pnpm-lock.yaml` edit triggers Respawn.
        let s3 = snapshot_workspace(&app);
        std::fs::write(repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.1'\n").expect("edit lock");
        assert!(matches!(
            diff_snapshots(&s3, &snapshot_workspace(&app)),
            SnapshotDiff::Respawn
        ));

        // 4. Nested `node_modules/dep/dist/index.d.ts` edit triggers Respawn.
        let s4 = snapshot_workspace(&app);
        std::fs::write(
            app.join("node_modules/dep/dist/index.d.ts"),
            "export type Dep = 2;",
        )
        .expect("edit nested dts");
        assert!(matches!(
            diff_snapshots(&s4, &snapshot_workspace(&app)),
            SnapshotDiff::Respawn
        ));

        // 5. Hoisted ancestor `node_modules/hoisted-dep/dist/index.d.ts` edit triggers Respawn,
        //    and ancestor install markers use unique absolute keys without colliding with root.
        std::fs::create_dir_all(repo.join("node_modules/hoisted-dep/dist")).expect("hoisted dep");
        std::fs::write(
            repo.join("node_modules/hoisted-dep/package.json"),
            r#"{"name":"hoisted-dep","types":"dist/index.d.ts"}"#,
        )
        .expect("hoisted pkg");
        std::fs::write(
            repo.join("node_modules/hoisted-dep/dist/index.d.ts"),
            "export type Hoisted = 1;",
        )
        .expect("hoisted dts");
        std::fs::write(repo.join("node_modules/.modules.yaml"), "v: 1\n").expect("ancestor marker");
        std::fs::write(app.join("node_modules/.modules.yaml"), "v: 1\n").expect("app marker");

        let s5 = snapshot_workspace(&app);
        std::fs::write(
            repo.join("node_modules/hoisted-dep/dist/index.d.ts"),
            "export type Hoisted = 2;",
        )
        .expect("edit hoisted dts");
        assert!(
            matches!(
                diff_snapshots(&s5, &snapshot_workspace(&app)),
                SnapshotDiff::Respawn
            ),
            "in-place edit to hoisted ancestor node_modules .d.ts must trigger Respawn"
        );

        let s6 = snapshot_workspace(&app);
        std::fs::write(repo.join("node_modules/.modules.yaml"), "v: 2\n")
            .expect("edit ancestor marker");
        assert!(
            matches!(
                diff_snapshots(&s6, &snapshot_workspace(&app)),
                SnapshotDiff::Respawn
            ),
            "editing ancestor node_modules marker must not collide with root marker key"
        );
    }

    #[test]
    fn large_node_modules_stays_complete_and_unchanged() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(temp.path()).expect("canonical");
        std::fs::create_dir(root.join(".git")).expect(".git");
        std::fs::write(root.join("tsconfig.json"), "{}").expect("tsconfig");

        // Create 2,100 declaration files across 30 packages (> old 2,000 cap).
        for pkg in 0..30 {
            let dist = root.join(format!("node_modules/pkg-{pkg}/dist"));
            std::fs::create_dir_all(&dist).expect("dist");
            for idx in 0..70 {
                std::fs::write(
                    dist.join(format!("f{idx}.d.ts")),
                    "export declare const x: number;\n",
                )
                .expect("write dts");
            }
        }

        let s1 = snapshot_workspace(&root);
        assert!(
            !s1.incomplete,
            "2,100 node_modules .d.ts files must stay within budget"
        );
        let s2 = snapshot_workspace(&root);
        assert!(matches!(diff_snapshots(&s1, &s2), SnapshotDiff::Unchanged));
    }

    #[test]
    fn unrelated_parent_package_outside_scope_base_does_not_respawn() {
        let outer = tempfile::tempdir().expect("outer");
        let outer_root = dunce::canonicalize(outer.path()).expect("canonical outer");
        let project = outer_root.join("standalone");
        std::fs::create_dir_all(project.join(".git")).expect(".git");
        std::fs::write(project.join("tsconfig.json"), "{}").expect("tsconfig");
        std::fs::write(outer_root.join("package.json"), r#"{"name":"outer-1"}"#).expect("outer");

        let s1 = snapshot_workspace(&project);
        std::fs::write(outer_root.join("package.json"), r#"{"name":"outer-2"}"#)
            .expect("edit outer");
        let s2 = snapshot_workspace(&project);
        assert!(
            matches!(diff_snapshots(&s1, &s2), SnapshotDiff::Unchanged),
            "edits outside scope_base must not trigger respawn"
        );
    }

    #[cfg(unix)]
    fn write_fake_session_sidecar(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let sidecar = dir.join("fake-sidecar.mjs");
        std::fs::write(
            &sidecar,
            r#"#!/usr/bin/env node
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.type === "shutdown") process.exit(0);
  const out = {
    request_id: msg.request_id,
    revision: msg.revision,
    response: {
      pid: process.pid,
      revision: msg.revision,
      file_changes: msg.file_changes ?? null,
    },
  };
  process.stdout.write(JSON.stringify(out) + "\n");
});
"#,
        )
        .expect("write fake sidecar");
        let mut perms = std::fs::metadata(&sidecar).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&sidecar, perms).expect("chmod");
        sidecar
    }

    #[cfg(unix)]
    #[test]
    fn pool_reuses_persistent_session_respawns_on_tsconfig_evicts_lru_and_shuts_down() {
        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let sidecar_dir = tempfile::tempdir().expect("sidecar dir");
        let sidecar = write_fake_session_sidecar(sidecar_dir.path());

        let make_project = || {
            let dir = tempfile::tempdir().expect("project");
            std::fs::create_dir_all(dir.path().join("src")).expect("src");
            std::fs::write(dir.path().join("tsconfig.json"), "{}").expect("tsconfig");
            std::fs::write(dir.path().join("src/a.ts"), "export const a = 1;\n").expect("a.ts");
            let root = dunce::canonicalize(dir.path()).expect("canonical");
            (dir, root)
        };

        let (_d1, root1) = make_project();
        let (_d2, root2) = make_project();
        let (_d3, root3) = make_project();

        #[derive(Serialize)]
        struct Req {
            tag: u32,
        }
        #[derive(Deserialize, Debug)]
        struct Resp {
            pid: u32,
            revision: u64,
            file_changes: Option<serde_json::Value>,
        }

        let pool = WarmTypeAwarePool::new(WarmTypeAwarePoolLimits { max_entries: 2 });

        let r1: Resp = pool
            .run_semantic_request(&root1, sibling(&sidecar), false, &Req { tag: 1 })
            .expect("req 1");
        let r2: Resp = pool
            .run_semantic_request(&root1, sibling(&sidecar), false, &Req { tag: 2 })
            .expect("req 2");
        assert_eq!(
            r1.pid, r2.pid,
            "warm pool must reuse persistent sidecar PID"
        );
        assert_eq!(r2.revision, 2);
        assert_eq!(pool.counts().session_spawns, 1);
        assert_eq!(pool.counts().session_reuses, 1);

        std::fs::write(
            root1.join("src/a.ts"),
            "export const a = 2;\nexport const b = 3;\n",
        )
        .expect("edit a.ts");
        let r3: Resp = pool
            .run_semantic_request(&root1, sibling(&sidecar), false, &Req { tag: 3 })
            .expect("req 3");
        assert_eq!(r3.pid, r1.pid);
        let changes = r3.file_changes.expect("edit must send file_changes");
        assert!(
            changes["changed"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == "src/a.ts")),
            "expected src/a.ts in changed: {changes}"
        );

        std::fs::write(
            root1.join("tsconfig.json"),
            r#"{"compilerOptions":{"strict":true}}"#,
        )
        .expect("edit tsconfig");
        let r4: Resp = pool
            .run_semantic_request(&root1, sibling(&sidecar), false, &Req { tag: 4 })
            .expect("req 4");
        assert_ne!(
            r4.pid, r1.pid,
            "tsconfig edit must respawn a fresh sidecar process"
        );
        assert_eq!(r4.revision, 1);
        assert!(r4.file_changes.is_none());

        let _: Resp = pool
            .run_semantic_request(&root2, sibling(&sidecar), false, &Req { tag: 5 })
            .expect("req root2");
        let _: Resp = pool
            .run_semantic_request(&root3, sibling(&sidecar), false, &Req { tag: 6 })
            .expect("req root3");
        assert_eq!(pool.len(), 2);

        pool.shutdown();
        assert_eq!(pool.len(), 0);

        let error = pool
            .run_semantic_request::<_, Resp>(&root1, sibling(&sidecar), false, &Req { tag: 7 })
            .expect_err("a closed pool must refuse the request");
        assert!(error.to_string().contains("pool is closed"), "{error}");
        assert_eq!(pool.counts().session_spawns, 4);
    }

    #[cfg(unix)]
    static INSTALLED_POOL_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[cfg(unix)]
    #[test]
    fn run_semantic_request_bypasses_installed_pool_for_call_evidence() {
        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        use std::os::unix::fs::PermissionsExt;

        let _guard = INSTALLED_POOL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let sidecar = root.join("oneshot-only.mjs");
        std::fs::write(
            &sidecar,
            r#"#!/usr/bin/env node
if (process.argv.includes("--session")) {
  process.stderr.write("must not run in session mode\n");
  process.exit(2);
}
let body = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (c) => { body += c; });
process.stdin.on("end", () => {
  const req = JSON.parse(body);
  process.stdout.write(JSON.stringify({ ok: req.operation }) + "\n");
});
"#,
        )
        .expect("write sidecar");
        let mut perms = std::fs::metadata(&sidecar).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&sidecar, perms).expect("chmod");

        #[derive(Serialize)]
        struct CallEvidenceReq {
            operation: &'static str,
        }
        #[derive(Deserialize)]
        struct Resp {
            ok: String,
        }

        let pool = Arc::new(WarmTypeAwarePool::new(WarmTypeAwarePoolLimits::default()));
        install_session_pool(Some(Arc::clone(&pool)));
        let resp: Resp = super::super::run_semantic_request_with_sidecar(
            sibling(&sidecar),
            &root,
            false,
            &CallEvidenceReq {
                operation: "call-evidence",
            },
        )
        .expect("call-evidence via run_semantic_request must bypass session pool");
        assert_eq!(resp.ok, "call-evidence");
        assert_eq!(pool.counts().requests, 0);

        // Contrast: pooled semantic-queries routing hits the installed pool.
        let session_sidecar = write_fake_session_sidecar(&root);
        let (_, from_pool): (serde_json::Value, bool) =
            super::super::run_pooled_semantic_request_with_sidecar(
                sibling(&session_sidecar),
                &root,
                false,
                &CallEvidenceReq {
                    operation: "semantic-queries",
                },
            )
            .expect("pooled semantic-queries succeeds");
        assert!(from_pool);
        assert_eq!(pool.counts().requests, 1);
        install_session_pool(None);
    }

    #[cfg(unix)]
    #[test]
    fn warm_pool_isolates_sessions_by_run_external_code() {
        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        std::fs::write(root.join("tsconfig.json"), "{}").expect("tsconfig");
        let sidecar_dir = tempfile::tempdir().expect("sidecar dir");
        let sidecar = sidecar_dir.path().join("ext-code-session.mjs");
        std::fs::write(
            &sidecar,
            r#"#!/usr/bin/env node
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin });
for await (const line of rl) {
  if (!line.trim()) continue;
  const env = JSON.parse(line);
  if (env.type === "shutdown") process.exit(0);
  process.stdout.write(JSON.stringify({
    request_id: env.request_id,
    revision: env.revision,
    response: {
      pid: process.pid,
      external_code: process.env.FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE ?? null,
    },
  }) + "\n");
}
"#,
        )
        .expect("write sidecar");
        let mut perms = std::fs::metadata(&sidecar).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&sidecar, perms).expect("chmod");

        #[derive(Serialize)]
        struct Req;
        #[derive(Deserialize, Debug)]
        struct Resp {
            pid: u32,
            external_code: Option<String>,
        }

        let pool = WarmTypeAwarePool::new(WarmTypeAwarePoolLimits { max_entries: 4 });
        let off_1: Resp = pool
            .run_semantic_request(&root, sibling(&sidecar), false, &Req)
            .expect("off 1");
        let on_1: Resp = pool
            .run_semantic_request(&root, sibling(&sidecar), true, &Req)
            .expect("on 1");
        let off_2: Resp = pool
            .run_semantic_request(&root, sibling(&sidecar), false, &Req)
            .expect("off 2");
        let on_2: Resp = pool
            .run_semantic_request(&root, sibling(&sidecar), true, &Req)
            .expect("on 2");

        assert_eq!(off_1.external_code, None);
        assert_eq!(on_1.external_code.as_deref(), Some("1"));
        assert_ne!(
            off_1.pid, on_1.pid,
            "sessions with different run_external_code flags must not collide"
        );
        assert_eq!(off_1.pid, off_2.pid);
        assert_eq!(on_1.pid, on_2.pid);
        assert_eq!(pool.len(), 2);
        pool.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn run_external_code_bypasses_installed_warm_pool() {
        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        use std::os::unix::fs::PermissionsExt;

        let _guard = INSTALLED_POOL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let sidecar = root.join("oneshot-ext-code.mjs");
        std::fs::write(
            &sidecar,
            r#"#!/usr/bin/env node
if (process.argv.includes("--session")) {
  process.stderr.write("run_external_code must bypass warm session pool\n");
  process.exit(2);
}
let body = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (c) => { body += c; });
process.stdin.on("end", () => {
  process.stdout.write(JSON.stringify({
    external_code: process.env.FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE ?? null,
  }) + "\n");
});
"#,
        )
        .expect("write sidecar");
        let mut perms = std::fs::metadata(&sidecar).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&sidecar, perms).expect("chmod");

        #[derive(Serialize)]
        struct Req;
        #[derive(Deserialize, Debug)]
        struct Resp {
            external_code: Option<String>,
        }

        let pool = Arc::new(WarmTypeAwarePool::new(WarmTypeAwarePoolLimits::default()));
        install_session_pool(Some(Arc::clone(&pool)));
        let (resp, from_pool): (Resp, bool) =
            super::super::run_pooled_semantic_request_with_sidecar(
                sibling(&sidecar),
                &root,
                true,
                &Req,
            )
            .expect("one-shot request with run_external_code succeeds");
        assert!(!from_pool, "run_external_code must not use warm pool");
        assert_eq!(resp.external_code.as_deref(), Some("1"));
        assert_eq!(pool.counts().requests, 0);
        assert_eq!(pool.len(), 0);
        install_session_pool(None);
    }
}
