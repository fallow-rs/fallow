//! Bounded warm pool of persistent [`TypeAwareSession`] instances.
//!
//! Long-lived hosts such as the MCP server install one pool for the process so
//! repeated `semantic-queries` calls reuse an existing `ts.Program` sidecar
//! instead of spawning a cold sidecar per call. Before every reused query, the
//! pool fingerprints workspace sources, configs, `extends` targets, declaration
//! outputs, and `node_modules` markers. Source edits send incremental
//! `TypeAwareFileChanges`; config, declaration, or dependency changes drop the
//! old session and spawn a fresh sidecar so stale `tsconfig` state cannot leak.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use fallow_types::source_fingerprint::{SourceFingerprint, now_ns};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::{TypeAwareError, TypeAwareFileChanges, TypeAwareSession};

const DEFAULT_MAX_ENTRIES: usize = 4;
const MAX_WALK_DEPTH: usize = 64;
const MAX_TRACKED_FILES: usize = 100_000;
const MAX_EXTENDS_DEPTH: usize = 16;
const MAX_ANCESTOR_DEPTH: usize = 16;
const MAX_NODE_MODULES_ENTRIES: usize = 2_000;

/// Directories skipped completely during workspace fingerprinting.
/// Output dirs such as `build` and `dist` are scanned for `.d.ts` declarations;
/// `node_modules` is fingerprinted separately via install markers and direct packages.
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

/// `node_modules` install marker paths relative to `node_modules/`.
const NODE_MODULES_MARKERS: &[&str] = &[
    ".modules.yaml",
    ".package-lock.json",
    ".pnpm/lock.yaml",
    ".yarn-integrity",
    ".yarn-state.yml",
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
    pub max_entries: usize,
}

impl Default for WarmTypeAwarePoolLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }
}

#[cfg(test)]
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
    #[cfg(test)]
    requests: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    session_reuses: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    session_spawns: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    invalidations: std::sync::atomic::AtomicUsize,
}

struct PooledSession {
    root: PathBuf,
    sidecar: PathBuf,
    session: TypeAwareSession,
    snapshot: WorkspaceSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigStamp {
    fingerprint: SourceFingerprint,
    /// Content digest populated only when `fingerprint` is not settled before
    /// `read_started_ns`, avoiding false respawns for recently written or
    /// Windows config files.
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
            #[cfg(test)]
            requests: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            session_reuses: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            session_spawns: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            invalidations: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    fn counts(&self) -> WarmTypeAwareCounts {
        WarmTypeAwareCounts {
            requests: self.requests.load(Ordering::Relaxed),
            session_reuses: self.session_reuses.load(Ordering::Relaxed),
            session_spawns: self.session_spawns.load(Ordering::Relaxed),
            invalidations: self.invalidations.load(Ordering::Relaxed),
        }
    }

    #[cfg(test)]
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
        sidecar: &Path,
        request: &Request,
    ) -> Result<Response, TypeAwareError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        #[cfg(test)]
        self.requests.fetch_add(1, Ordering::Relaxed);

        // Take any pooled entry BEFORE snapshotting so `fresh_snapshot` is
        // always strictly newer than `entry.snapshot` under concurrent calls.
        let taken = self.take(root, sidecar);
        let fresh_snapshot = snapshot_workspace(root);

        let (mut entry, changes) = match taken {
            Some(entry) => match diff_snapshots(&entry.snapshot, &fresh_snapshot) {
                SnapshotDiff::Unchanged => {
                    #[cfg(test)]
                    self.session_reuses.fetch_add(1, Ordering::Relaxed);
                    (entry, None)
                }
                SnapshotDiff::Incremental(changes) => {
                    #[cfg(test)]
                    {
                        self.session_reuses.fetch_add(1, Ordering::Relaxed);
                        self.invalidations.fetch_add(1, Ordering::Relaxed);
                    }
                    (entry, Some(changes))
                }
                SnapshotDiff::Respawn => {
                    // Drop the old session so config/dependency changes start
                    // from a fresh sidecar process and freshly parsed tsconfig.
                    drop(entry);
                    #[cfg(test)]
                    {
                        self.invalidations.fetch_add(1, Ordering::Relaxed);
                        self.session_spawns.fetch_add(1, Ordering::Relaxed);
                    }
                    (spawn_entry(root, sidecar, fresh_snapshot.clone())?, None)
                }
            },
            None => {
                #[cfg(test)]
                self.session_spawns.fetch_add(1, Ordering::Relaxed);
                (spawn_entry(root, sidecar, fresh_snapshot.clone())?, None)
            }
        };

        let response = entry
            .session
            .run_semantic_request(root, request, changes.as_ref())?;
        entry.snapshot = fresh_snapshot;
        self.put(entry);
        Ok(response)
    }

    fn take(&self, root: &Path, sidecar: &Path) -> Option<PooledSession> {
        let mut stale = None;
        let found = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if self.closed.load(Ordering::SeqCst) {
                return None;
            }
            let index = entries.iter().position(|entry| entry.root == root)?;
            let entry = entries.remove(index);
            drop(entries);
            if entry.sidecar == sidecar {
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
            if let Some(existing) = entries.iter().position(|item| item.root == entry.root) {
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
    sidecar: &Path,
    snapshot: WorkspaceSnapshot,
) -> Result<PooledSession, TypeAwareError> {
    let session = TypeAwareSession::new_with_sidecar(root, sidecar)?;
    Ok(PooledSession {
        root: root.to_path_buf(),
        sidecar: sidecar.to_path_buf(),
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
    let fingerprint = SourceFingerprint::from_metadata(metadata);
    let content_hash =
        if fingerprint.is_settled_before(snapshot.read_started_ns) || metadata.is_dir() {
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
            fingerprint,
            content_hash,
        },
    );
}

fn snapshot_workspace(root: &Path) -> WorkspaceSnapshot {
    let mut walker = SnapshotWalker {
        root,
        snapshot: WorkspaceSnapshot {
            read_started_ns: now_ns(),
            configs: FxHashMap::default(),
            sources: FxHashMap::default(),
            incomplete: false,
        },
        tsconfig_paths: Vec::new(),
    };
    walker.walk_dir(root, 0, false);
    snapshot_ancestors(root, &mut walker.snapshot, &mut walker.tsconfig_paths);
    snapshot_node_modules(&root.join("node_modules"), root, &mut walker.snapshot);

    let mut visited = FxHashSet::default();
    for config_path in walker.tsconfig_paths {
        follow_tsconfig_extends(&config_path, 0, &mut visited, &mut walker.snapshot);
    }
    walker.snapshot
}

struct SnapshotWalker<'a> {
    root: &'a Path,
    snapshot: WorkspaceSnapshot,
    tsconfig_paths: Vec<PathBuf>,
}

impl SnapshotWalker<'_> {
    fn walk_dir(&mut self, dir: &Path, depth: usize, declarations_only: bool) {
        if depth > MAX_WALK_DEPTH || self.snapshot.incomplete {
            self.snapshot.incomplete = true;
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

        // Follow symlinks to regular files, but never recurse into symlinked directories.
        let metadata = if file_type.is_symlink() {
            let Ok(meta) = std::fs::metadata(&path) else {
                return;
            };
            if !meta.is_file() {
                return;
            }
            meta
        } else {
            #[expect(
                clippy::filetype_is_file,
                reason = "skip special files such as sockets and FIFOs; symlinks and directories are handled above"
            )]
            if !file_type.is_file() {
                return;
            }
            let Ok(meta) = entry.metadata() else {
                self.snapshot.incomplete = true;
                return;
            };
            meta
        };

        self.record_file(&path, &name_str, &metadata, declarations_only);
    }

    fn record_file(
        &mut self,
        path: &Path,
        name: &str,
        metadata: &std::fs::Metadata,
        declarations_only: bool,
    ) {
        if declarations_only {
            if !is_declaration_file(name) {
                return;
            }
            if self.at_file_limit() {
                self.snapshot.incomplete = true;
                return;
            }
            if let Ok(rel) = path.strip_prefix(self.root) {
                record_config_stamp(&mut self.snapshot, rel.to_path_buf(), path, metadata);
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
        let Ok(rel) = path.strip_prefix(self.root) else {
            return;
        };
        if is_config {
            record_config_stamp(&mut self.snapshot, rel.to_path_buf(), path, metadata);
            if is_tsconfig_like(path) {
                self.tsconfig_paths.push(path.to_path_buf());
            }
        } else {
            self.snapshot.sources.insert(
                rel.to_path_buf(),
                SourceFingerprint::from_metadata(metadata),
            );
        }
    }

    fn at_file_limit(&self) -> bool {
        self.snapshot.configs.len() + self.snapshot.sources.len() >= MAX_TRACKED_FILES
    }
}

fn snapshot_ancestors(
    root: &Path,
    snapshot: &mut WorkspaceSnapshot,
    tsconfig_paths: &mut Vec<PathBuf>,
) {
    let mut current = root.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(dir) = current else {
            break;
        };
        for name in ["package.json", "tsconfig.json", "jsconfig.json"] {
            let candidate = dir.join(name);
            let Ok(meta) = std::fs::metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            record_config_stamp(snapshot, candidate.clone(), &candidate, &meta);
            if is_tsconfig_like(&candidate) {
                tsconfig_paths.push(candidate);
            }
        }
        current = dir.parent();
    }
}

fn snapshot_node_modules(nm_dir: &Path, root: &Path, snapshot: &mut WorkspaceSnapshot) {
    let Ok(nm_meta) = std::fs::metadata(nm_dir) else {
        return;
    };
    if !nm_meta.is_dir() {
        return;
    }
    record_config_stamp(snapshot, PathBuf::from("node_modules"), nm_dir, &nm_meta);

    for marker in NODE_MODULES_MARKERS {
        let path = nm_dir.join(marker);
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
        {
            let key = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            record_config_stamp(snapshot, key, &path, &meta);
        }
    }

    let Ok(entries) = std::fs::read_dir(nm_dir) else {
        return;
    };
    let mut budget = MAX_NODE_MODULES_ENTRIES;
    for entry in entries.flatten() {
        if budget == 0 {
            break;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if name_str.starts_with('@') {
            if let Ok(scoped) = std::fs::read_dir(&path) {
                for pkg in scoped.flatten() {
                    if budget == 0 {
                        break;
                    }
                    snapshot_nm_package(&pkg.path(), root, snapshot, &mut budget);
                }
            }
        } else {
            snapshot_nm_package(&path, root, snapshot, &mut budget);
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
        if *budget == 0 {
            return;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str != "package.json" && !is_declaration_file(&name_str) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        *budget -= 1;
        let key = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        record_config_stamp(snapshot, key, &path, &meta);
    }
}

fn follow_tsconfig_extends(
    config_path: &Path,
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
        let Some(target) = resolve_extends_target(base_dir, &spec) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(&target) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        record_config_stamp(snapshot, target.clone(), &target, &meta);
        follow_tsconfig_extends(&target, depth + 1, visited, snapshot);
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

fn resolve_extends_target(base_dir: &Path, spec: &str) -> Option<PathBuf> {
    let candidate = if spec.starts_with('.') || Path::new(spec).is_absolute() {
        base_dir.join(spec)
    } else {
        base_dir.join("node_modules").join(spec)
    };
    if candidate.is_file() {
        return Some(candidate);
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

fn configs_changed(prev: &WorkspaceSnapshot, fresh: &WorkspaceSnapshot) -> bool {
    if prev.incomplete || fresh.incomplete || prev.configs.len() != fresh.configs.len() {
        return true;
    }
    prev.configs.iter().any(|(path, prev_stamp)| {
        let Some(fresh_stamp) = fresh.configs.get(path) else {
            return true;
        };
        let same_settled = prev_stamp
            .fingerprint
            .is_settled_before(prev.read_started_ns)
            && prev_stamp.fingerprint == fresh_stamp.fingerprint;
        let same_hashed = prev_stamp.content_hash.is_some()
            && prev_stamp.content_hash == fresh_stamp.content_hash;
        !same_settled && !same_hashed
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
    fn tracks_extends_targets_build_dts_node_modules_and_json_modules() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(temp.path()).expect("canonical");
        std::fs::create_dir_all(root.join("config")).expect("config dir");
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        std::fs::create_dir_all(root.join("build")).expect("build dir");
        std::fs::create_dir_all(root.join("node_modules/dep")).expect("nm dep");

        std::fs::write(
            root.join("config/base.json"),
            r#"{"compilerOptions":{"strict":true}}"#,
        )
        .expect("base.json");
        std::fs::write(
            root.join("tsconfig.json"),
            "// comment\n{\"extends\":\"./config/base.json\",}\n",
        )
        .expect("tsconfig");
        std::fs::write(root.join("src/index.ts"), "export const x = 1;").expect("index");
        std::fs::write(root.join("src/data.json"), r#"{"ok":true}"#).expect("data.json");
        std::fs::write(root.join("build/gen.d.ts"), "export declare const g: 1;").expect("gen");
        std::fs::write(
            root.join("node_modules/dep/index.d.ts"),
            "export type D = 1;",
        )
        .expect("dep dts");

        let before = snapshot_workspace(&root);
        assert!(before.sources.contains_key(Path::new("src/data.json")));
        assert!(before.configs.contains_key(Path::new("build/gen.d.ts")));
        assert!(
            before
                .configs
                .contains_key(Path::new("node_modules/dep/index.d.ts"))
        );

        // Editing an `extends` target triggers Respawn.
        std::fs::write(
            root.join("config/base.json"),
            r#"{"compilerOptions":{"strict":false}}"#,
        )
        .expect("edit base.json");
        assert!(matches!(
            diff_snapshots(&before, &snapshot_workspace(&root)),
            SnapshotDiff::Respawn
        ));

        // Editing a `.d.ts` inside `build/` triggers Respawn.
        let before_dts = snapshot_workspace(&root);
        std::fs::write(root.join("build/gen.d.ts"), "export declare const g: 2;")
            .expect("edit gen.d.ts");
        assert!(matches!(
            diff_snapshots(&before_dts, &snapshot_workspace(&root)),
            SnapshotDiff::Respawn
        ));

        // Editing a `.d.ts` inside `node_modules/dep/` triggers Respawn.
        let before_nm = snapshot_workspace(&root);
        std::fs::write(
            root.join("node_modules/dep/index.d.ts"),
            "export type D = 2;",
        )
        .expect("edit dep dts");
        assert!(matches!(
            diff_snapshots(&before_nm, &snapshot_workspace(&root)),
            SnapshotDiff::Respawn
        ));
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
            .run_semantic_request(&root1, &sidecar, &Req { tag: 1 })
            .expect("req 1");
        let r2: Resp = pool
            .run_semantic_request(&root1, &sidecar, &Req { tag: 2 })
            .expect("req 2");
        assert_eq!(
            r1.pid, r2.pid,
            "warm pool must reuse persistent sidecar PID"
        );
        assert_eq!(r2.revision, 2);
        assert_eq!(pool.counts().session_spawns, 1);
        assert_eq!(pool.counts().session_reuses, 1);

        // Editing a source file sends incremental changes to the warm session.
        std::fs::write(
            root1.join("src/a.ts"),
            "export const a = 2;\nexport const b = 3;\n",
        )
        .expect("edit a.ts");
        let r3: Resp = pool
            .run_semantic_request(&root1, &sidecar, &Req { tag: 3 })
            .expect("req 3");
        assert_eq!(r3.pid, r1.pid);
        let changes = r3.file_changes.expect("edit must send file_changes");
        assert!(
            changes["changed"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == "src/a.ts")),
            "expected src/a.ts in changed: {changes}"
        );

        // Editing tsconfig.json respawns a fresh sidecar process (new PID, revision 1).
        std::fs::write(
            root1.join("tsconfig.json"),
            r#"{"compilerOptions":{"strict":true}}"#,
        )
        .expect("edit tsconfig");
        let r4: Resp = pool
            .run_semantic_request(&root1, &sidecar, &Req { tag: 4 })
            .expect("req 4");
        assert_ne!(
            r4.pid, r1.pid,
            "tsconfig edit must respawn a fresh sidecar process"
        );
        assert_eq!(r4.revision, 1);
        assert!(r4.file_changes.is_none());

        // Bounded LRU eviction: max_entries = 2 keeps at most 2 entries.
        let _: Resp = pool
            .run_semantic_request(&root2, &sidecar, &Req { tag: 5 })
            .expect("req root2");
        let _: Resp = pool
            .run_semantic_request(&root3, &sidecar, &Req { tag: 6 })
            .expect("req root3");
        assert_eq!(pool.len(), 2);

        pool.shutdown();
        assert_eq!(pool.len(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn non_semantic_query_requests_bypass_installed_pool() {
        use std::os::unix::fs::PermissionsExt;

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

        // Even with a warm pool installed, `run_sidecar_json` (the path used by
        // `run_semantic_request` for call-evidence and mutant-typecheck) stays one-shot.
        let pool = Arc::new(WarmTypeAwarePool::new(WarmTypeAwarePoolLimits::default()));
        install_session_pool(Some(Arc::clone(&pool)));
        let resp: Resp = super::super::run_sidecar_json(
            &sidecar,
            &root,
            &CallEvidenceReq {
                operation: "call-evidence",
            },
            super::super::sidecar_timeout(),
            super::super::MAX_SEMANTIC_RESPONSE_BYTES,
        )
        .expect("call-evidence must bypass session pool");
        assert_eq!(resp.ok, "call-evidence");
        assert_eq!(pool.counts().requests, 0);
        install_session_pool(None);
    }
}
