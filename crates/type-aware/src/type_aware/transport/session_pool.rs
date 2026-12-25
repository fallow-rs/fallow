//! Bounded warm pool of persistent [`TypeAwareSession`] instances.
//!
//! Long-lived hosts such as the MCP server install one pool for the process so
//! repeated type-aware tool calls reuse an existing `ts.Program` sidecar
//! instead of spawning a cold sidecar per call. Before every reused query, the
//! pool fingerprints workspace source and configuration files on disk and sends
//! either exact incremental file changes or a full invalidation so stale
//! findings cannot be returned.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use fallow_types::source_fingerprint::{SourceFingerprint, now_ns};
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::{TypeAwareError, TypeAwareFileChanges, TypeAwareSession};

/// Default maximum number of project roots kept warm in one pool.
const DEFAULT_MAX_ENTRIES: usize = 4;

/// Maximum directory nesting depth scanned when building a workspace snapshot.
const MAX_WALK_DEPTH: usize = 64;

/// Maximum tracked files per workspace snapshot before falling back to full invalidation.
const MAX_TRACKED_FILES: usize = 100_000;

/// Directory names skipped during workspace fingerprinting.
const SKIPPED_DIRS: &[&str] = &[
    ".cache",
    ".fallow",
    ".git",
    ".hg",
    ".next",
    ".nuxt",
    ".pnpm-store",
    ".svn",
    ".turbo",
    ".yarn",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "target",
];

/// Exact configuration and manifest filenames that require full semantic invalidation.
const CONFIG_FILE_NAMES: &[&str] = &[
    ".fallowrc",
    ".fallowrc.json",
    ".fallowrc.jsonc",
    "fallow.config.cjs",
    "fallow.config.js",
    "fallow.config.json",
    "fallow.config.jsonc",
    "fallow.config.mjs",
    "fallow.config.ts",
    "jsconfig.json",
    "package.json",
    "pnpm-workspace.yaml",
    "pnpm-workspace.yml",
    "tsconfig.json",
];

/// Source file extensions tracked for incremental type-aware invalidation.
const SOURCE_EXTENSIONS: &[&str] = &[
    "astro", "cjs", "cts", "js", "jsx", "mdx", "mjs", "mts", "svelte", "ts", "tsx", "vue",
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

/// Counters recording reuse and invalidation activity in a [`WarmTypeAwarePool`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WarmTypeAwareCounts {
    /// Total requests routed through the pool.
    pub requests: usize,
    /// Requests that reused an existing persistent sidecar session.
    pub session_reuses: usize,
    /// New persistent sidecar sessions spawned by the pool.
    pub session_spawns: usize,
    /// Reused requests that sent incremental changes or full invalidation.
    pub invalidations: usize,
}

/// Bounded LRU pool of persistent [`TypeAwareSession`] instances keyed by
/// canonical project root.
pub struct WarmTypeAwarePool {
    limits: WarmTypeAwarePoolLimits,
    entries: Mutex<Vec<PooledSession>>,
    closed: AtomicBool,
    requests: AtomicUsize,
    session_reuses: AtomicUsize,
    session_spawns: AtomicUsize,
    invalidations: AtomicUsize,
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
    /// `read_started_ns`, avoiding false full invalidations for recently
    /// written or Windows config files.
    content_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone)]
struct WorkspaceSnapshot {
    read_started_ns: u64,
    configs: FxHashMap<PathBuf, ConfigStamp>,
    sources: FxHashMap<PathBuf, SourceFingerprint>,
    incomplete: bool,
}

impl WarmTypeAwarePool {
    /// Create a new warm session pool with the given limits.
    #[must_use]
    pub fn new(limits: WarmTypeAwarePoolLimits) -> Self {
        Self {
            limits,
            entries: Mutex::new(Vec::new()),
            closed: AtomicBool::new(false),
            requests: AtomicUsize::new(0),
            session_reuses: AtomicUsize::new(0),
            session_spawns: AtomicUsize::new(0),
            invalidations: AtomicUsize::new(0),
        }
    }

    /// Snapshot the pool's request and reuse counters.
    #[must_use]
    pub fn counts(&self) -> WarmTypeAwareCounts {
        WarmTypeAwareCounts {
            requests: self.requests.load(Ordering::Relaxed),
            session_reuses: self.session_reuses.load(Ordering::Relaxed),
            session_spawns: self.session_spawns.load(Ordering::Relaxed),
            invalidations: self.invalidations.load(Ordering::Relaxed),
        }
    }

    /// Number of project roots currently retained in the pool.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Returns true when the pool retains no warm sessions.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Close the pool and terminate every retained sidecar session.
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let drained: Vec<PooledSession> = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *entries)
        };
        drop(drained);
    }

    /// Execute one semantic request using a warm session for `root`, spawning a
    /// persistent session on miss and invalidating changed workspace files on hit.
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
        self.requests.fetch_add(1, Ordering::Relaxed);
        let fresh_snapshot = snapshot_workspace(root);

        let (mut entry, changes) = match self.take(root, sidecar) {
            Some(entry) => {
                self.session_reuses.fetch_add(1, Ordering::Relaxed);
                let changes = diff_snapshots(&entry.snapshot, &fresh_snapshot);
                if changes.is_some() {
                    self.invalidations.fetch_add(1, Ordering::Relaxed);
                }
                (entry, changes)
            }
            None => {
                self.session_spawns.fetch_add(1, Ordering::Relaxed);
                let session = TypeAwareSession::new_with_sidecar(root, sidecar)?;
                let entry = PooledSession {
                    root: root.to_path_buf(),
                    sidecar: sidecar.to_path_buf(),
                    session,
                    snapshot: fresh_snapshot.clone(),
                };
                (entry, None)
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
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let mut stale = None;
        let found = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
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
        // Drop any mismatched-sidecar session outside the pool lock.
        drop(stale);
        found
    }

    fn put(&self, entry: PooledSession) {
        if self.closed.load(Ordering::SeqCst) || self.limits.max_entries == 0 {
            drop(entry);
            return;
        }
        let evicted = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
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
        // Terminate evicted sidecars outside the pool lock.
        drop(evicted);
    }
}

impl Drop for WarmTypeAwarePool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn hash_file_contents(path: &Path) -> Option<[u8; 32]> {
    let bytes = std::fs::read(path).ok()?;
    Some(Sha256::digest(&bytes).into())
}

fn is_config_file(name: &str) -> bool {
    CONFIG_FILE_NAMES.contains(&name)
        || ((name.starts_with("tsconfig.") || name.starts_with("jsconfig."))
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json")))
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

fn snapshot_workspace(root: &Path) -> WorkspaceSnapshot {
    let read_started_ns = now_ns();
    let mut snapshot = WorkspaceSnapshot {
        read_started_ns,
        configs: FxHashMap::default(),
        sources: FxHashMap::default(),
        incomplete: false,
    };
    walk_dir(root, root, 0, &mut snapshot);
    snapshot
}

fn walk_dir(root: &Path, dir: &Path, depth: usize, snapshot: &mut WorkspaceSnapshot) {
    if depth > MAX_WALK_DEPTH || snapshot.incomplete {
        snapshot.incomplete = true;
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        snapshot.incomplete = true;
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            snapshot.incomplete = true;
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            snapshot.incomplete = true;
            continue;
        };
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if SKIPPED_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            walk_dir(root, &path, depth + 1, snapshot);
            if snapshot.incomplete {
                return;
            }
            continue;
        }
        #[expect(
            clippy::filetype_is_file,
            reason = "skip special files such as sockets and FIFOs; symlinks and directories are handled above"
        )]
        if !file_type.is_file() {
            continue;
        }
        let is_config = is_config_file(&name_str);
        let is_source = !is_config && is_source_file(&path);
        if !is_config && !is_source {
            continue;
        }
        if snapshot.configs.len() + snapshot.sources.len() >= MAX_TRACKED_FILES {
            snapshot.incomplete = true;
            return;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(metadata) = entry.metadata() else {
            snapshot.incomplete = true;
            continue;
        };
        let fingerprint = SourceFingerprint::from_metadata(&metadata);
        if is_config {
            let content_hash = if fingerprint.is_settled_before(snapshot.read_started_ns) {
                None
            } else {
                let Some(digest) = hash_file_contents(&path) else {
                    snapshot.incomplete = true;
                    continue;
                };
                Some(digest)
            };
            snapshot.configs.insert(
                rel.to_path_buf(),
                ConfigStamp {
                    fingerprint,
                    content_hash,
                },
            );
        } else {
            snapshot.sources.insert(rel.to_path_buf(), fingerprint);
        }
    }
}

fn diff_snapshots(
    prev: &WorkspaceSnapshot,
    fresh: &WorkspaceSnapshot,
) -> Option<TypeAwareFileChanges> {
    let invalidate_all = || {
        Some(TypeAwareFileChanges {
            invalidate_all: true,
            ..TypeAwareFileChanges::default()
        })
    };
    if prev.incomplete || fresh.incomplete || prev.configs.len() != fresh.configs.len() {
        return invalidate_all();
    }
    for (path, prev_stamp) in &prev.configs {
        let Some(fresh_stamp) = fresh.configs.get(path) else {
            return invalidate_all();
        };
        let same_settled = prev_stamp
            .fingerprint
            .is_settled_before(prev.read_started_ns)
            && prev_stamp.fingerprint == fresh_stamp.fingerprint;
        let same_hashed = prev_stamp.content_hash.is_some()
            && prev_stamp.content_hash == fresh_stamp.content_hash;
        if !same_settled && !same_hashed {
            return invalidate_all();
        }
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
        return None;
    }

    changed.sort();
    created.sort();
    deleted.sort();
    Some(TypeAwareFileChanges {
        changed,
        created,
        deleted,
        invalidate_all: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn unchanged_settled_workspace_produces_no_changes() {
        let fp = SourceFingerprint::with_ctime(1_000, 1_000, 42);
        let prev = settled_snapshot(&[("tsconfig.json", fp)], &[("src/a.ts", fp)]);
        let fresh = settled_snapshot(&[("tsconfig.json", fp)], &[("src/a.ts", fp)]);
        assert!(diff_snapshots(&prev, &fresh).is_none());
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
        let changes = diff_snapshots(&prev, &fresh).expect("expected incremental changes");
        assert!(!changes.invalidate_all);
        assert_eq!(changes.changed, vec![PathBuf::from("src/a.ts")]);
        assert_eq!(changes.created, vec![PathBuf::from("src/added.ts")]);
        assert_eq!(changes.deleted, vec![PathBuf::from("src/removed.ts")]);
    }

    #[test]
    fn tsconfig_or_package_json_change_triggers_full_invalidation() {
        let fp1 = SourceFingerprint::with_ctime(1_000, 1_000, 42);
        let fp2 = SourceFingerprint::with_ctime(2_000, 2_000, 43);
        let prev = settled_snapshot(&[("tsconfig.json", fp1)], &[("src/a.ts", fp1)]);
        let fresh = settled_snapshot(&[("tsconfig.json", fp2)], &[("src/a.ts", fp1)]);
        let changes = diff_snapshots(&prev, &fresh).expect("expected full invalidation");
        assert!(changes.invalidate_all);
    }

    #[test]
    fn unsettled_source_fingerprint_marks_file_changed_conservatively() {
        let unsettled = SourceFingerprint::with_ctime(9_999_999_999, 9_999_999_999, 42);
        let settled_cfg = SourceFingerprint::with_ctime(1_000, 1_000, 10);
        let prev = settled_snapshot(&[("package.json", settled_cfg)], &[("src/a.ts", unsettled)]);
        let fresh = settled_snapshot(&[("package.json", settled_cfg)], &[("src/a.ts", unsettled)]);
        let changes = diff_snapshots(&prev, &fresh).expect("unsettled file must revalidate");
        assert!(!changes.invalidate_all);
        assert_eq!(changes.changed, vec![PathBuf::from("src/a.ts")]);
    }

    #[test]
    fn snapshot_workspace_classifies_configs_and_sources_and_skips_node_modules() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        std::fs::create_dir_all(root.join("src")).expect("src");
        std::fs::create_dir_all(root.join("node_modules/pkg")).expect("node_modules");
        std::fs::write(root.join("package.json"), "{}").expect("pkg");
        std::fs::write(root.join("tsconfig.app.json"), "{}").expect("tsconfig");
        std::fs::write(root.join("src/index.ts"), "export const x = 1;").expect("index");
        std::fs::write(
            root.join("node_modules/pkg/index.ts"),
            "export const y = 2;",
        )
        .expect("nm");

        let snap = snapshot_workspace(root);
        assert!(!snap.incomplete);
        assert!(snap.configs.contains_key(Path::new("package.json")));
        assert!(snap.configs.contains_key(Path::new("tsconfig.app.json")));
        assert!(snap.sources.contains_key(Path::new("src/index.ts")));
        assert!(
            !snap
                .sources
                .contains_key(Path::new("node_modules/pkg/index.ts"))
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
    fn pool_reuses_persistent_session_invalidates_edits_evicts_lru_and_shuts_down() {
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

        // First call spawns a session; second call reuses the exact same PID.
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

        // Editing a source file passes incremental file changes to the warm session.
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
        assert_eq!(changes["invalidate_all"], serde_json::json!(null));
        assert!(
            changes["changed"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == "src/a.ts")),
            "expected src/a.ts in changed: {changes}"
        );

        // Editing tsconfig.json triggers full invalidation.
        std::fs::write(
            root1.join("tsconfig.json"),
            r#"{"compilerOptions":{"strict":true}}"#,
        )
        .expect("edit tsconfig");
        let r4: Resp = pool
            .run_semantic_request(&root1, &sidecar, &Req { tag: 4 })
            .expect("req 4");
        assert_eq!(r4.pid, r1.pid);
        assert_eq!(
            r4.file_changes.expect("tsconfig change must invalidate")["invalidate_all"],
            serde_json::json!(true)
        );

        // Bounded LRU eviction: max_entries = 2 evicts root1 when root2 and root3 are added.
        let _: Resp = pool
            .run_semantic_request(&root2, &sidecar, &Req { tag: 5 })
            .expect("req root2");
        let _: Resp = pool
            .run_semantic_request(&root3, &sidecar, &Req { tag: 6 })
            .expect("req root3");
        assert_eq!(pool.len(), 2);

        // Shutdown drains and terminates all retained sessions.
        pool.shutdown();
        assert!(pool.is_empty());
    }
}
