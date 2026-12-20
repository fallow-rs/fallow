//! The manifest texts that one analysis pass reads.
//!
//! The detectors of one pass read the same `package.json` and `deno.json`
//! files many times: a monorepo with 200 workspaces gives about ten reads of
//! each manifest. While a [`ManifestReadPass`] is alive, each read result is
//! kept, and a later read of the same path takes the kept result. A kept
//! result is used only while the stamp of the file stays the same, so a pass
//! that overlaps an edit reads the new text.
//!
//! A manifest below `node_modules` is not kept: the peer lookup keeps its own
//! results, and the installed manifests would only take memory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::SystemTime;

use rustc_hash::FxHashMap;

use crate::PackageJson;

/// The identity and the last change of a file, or `None` when the file has
/// no metadata. On Unix the stamp also holds the inode and the status change
/// time, so a rewrite with the same size inside one tick of the modification
/// time still gives a new stamp.
type Stamp = Option<FileStamp>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

/// The read results by the scope base and the path of the manifest.
type Entries = FxHashMap<(Option<PathBuf>, PathBuf), (Stamp, Result<String, String>)>;

/// Parsed directory manifest and Deno import map cached for one analysis pass.
#[derive(Debug, Clone)]
pub struct CachedDirProbe {
    pub package_json: Result<Option<PackageJson>, String>,
    pub deno_import_map: Option<(PathBuf, Vec<(String, String)>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DirProbeStamp {
    pkg: Stamp,
    deno_json: Stamp,
    deno_jsonc: Stamp,
}

type DirProbeEntries = FxHashMap<PathBuf, (DirProbeStamp, Arc<CachedDirProbe>)>;

/// The number of live [`ManifestReadPass`] guards. A read outside a pass
/// checks only this counter, so it takes no lock.
static ACTIVE_PASSES: AtomicUsize = AtomicUsize::new(0);

/// The number of live snapshot [`ManifestReadPass`] guards. While positive,
/// cache hits skip per-hit metadata stamp checks.
static SNAPSHOT_PASSES: AtomicUsize = AtomicUsize::new(0);

/// Cached sorted directory entries for disk glob expansion during an active
/// pass. `None` means the directory could not be read or has non-UTF-8 names.
type DirGlobEntries = FxHashMap<PathBuf, Option<(bool, Arc<[Box<str>]>)>>;

static PASS_SOURCES: LazyLock<RwLock<Entries>> = LazyLock::new(RwLock::default);
static PASS_DIR_PROBES: LazyLock<RwLock<DirProbeEntries>> = LazyLock::new(RwLock::default);
static PASS_DIR_GLOBS: LazyLock<RwLock<DirGlobEntries>> = LazyLock::new(RwLock::default);

/// Keeps the manifest read results until the guard drops. When the last
/// live guard drops, the kept results go away.
#[must_use = "the manifest reads are kept only while the guard is alive"]
pub struct ManifestReadPass {
    _canonical_dir_pass: fallow_io::canonical_cache::CanonicalDirPass,
    snapshot: bool,
}

/// Keep the manifest read results of this analysis pass until the returned
/// guard drops.
pub fn begin_manifest_read_pass() -> ManifestReadPass {
    ACTIVE_PASSES.fetch_add(1, Ordering::SeqCst);
    ManifestReadPass {
        _canonical_dir_pass: fallow_io::canonical_cache::join_canonical_dir_pass(),
        snapshot: false,
    }
}

/// Keep the manifest read results of one immutable CLI run until the returned
/// guard drops. Cache hits skip per-hit metadata stamp checks while active.
///
/// Do not use in watch mode, LSP, or commands that edit files during the run.
pub fn begin_snapshot_manifest_read_pass() -> ManifestReadPass {
    SNAPSHOT_PASSES.fetch_add(1, Ordering::SeqCst);
    ACTIVE_PASSES.fetch_add(1, Ordering::SeqCst);
    ManifestReadPass {
        _canonical_dir_pass: fallow_io::canonical_cache::join_canonical_dir_pass(),
        snapshot: true,
    }
}

/// True when a snapshot [`ManifestReadPass`] is currently active.
#[must_use]
pub fn is_snapshot_active() -> bool {
    SNAPSHOT_PASSES.load(Ordering::Acquire) > 0
}

/// Start the canonical directory cache of one analysis (see
/// [`fallow_io::canonical_cache`]). A CLI run is one snapshot, so each
/// analysis in it shares the entries.
pub fn begin_analysis_canonical_dirs() -> fallow_io::canonical_cache::CanonicalDirPass {
    if is_snapshot_active() {
        fallow_io::canonical_cache::join_canonical_dir_pass()
    } else {
        fallow_io::canonical_cache::begin_canonical_dir_pass()
    }
}

fn clear_all_pass_caches() {
    *PASS_SOURCES.write().unwrap_or_else(PoisonError::into_inner) = Entries::default();
    *PASS_DIR_PROBES
        .write()
        .unwrap_or_else(PoisonError::into_inner) = DirProbeEntries::default();
    *PASS_DIR_GLOBS
        .write()
        .unwrap_or_else(PoisonError::into_inner) = DirGlobEntries::default();
}

impl Drop for ManifestReadPass {
    fn drop(&mut self) {
        let clear_for_snapshot_end =
            self.snapshot && SNAPSHOT_PASSES.fetch_sub(1, Ordering::SeqCst) == 1;
        let clear_for_last_pass = ACTIVE_PASSES.fetch_sub(1, Ordering::SeqCst) == 1;
        if clear_for_last_pass || clear_for_snapshot_end {
            clear_all_pass_caches();
        }
    }
}

/// Return cached sorted UTF-8 entry names for `dir` while a snapshot pass is
/// active.
///
/// Returns `Some((all_ascii, entries))` on success, or `None` when no snapshot
/// pass is active, the directory fails to read, or an entry name is not UTF-8.
pub fn cached_dir_entries(dir: &Path) -> Option<(bool, Arc<[Box<str>]>)> {
    if !is_snapshot_active() {
        return None;
    }
    if let Some(entry) = PASS_DIR_GLOBS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(dir)
    {
        return entry.clone();
    }
    let loaded = read_sorted_dir_entries(dir);
    let mut entries = PASS_DIR_GLOBS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if is_snapshot_active() {
        entries.insert(dir.to_path_buf(), loaded.clone());
    }
    loaded
}

fn read_sorted_dir_entries(dir: &Path) -> Option<(bool, Arc<[Box<str>]>)> {
    let read_dir = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some((true, Arc::from([])));
        }
        Err(_) => return None,
    };
    let mut all_ascii = true;
    let mut names: Vec<Box<str>> = Vec::new();
    for entry in read_dir {
        let entry = entry.ok()?;
        let file_name = entry.file_name();
        let name = file_name.to_str()?;
        if !name.is_ascii() {
            all_ascii = false;
        }
        names.push(name.into());
    }
    names.sort_unstable();
    Some((all_ascii, Arc::from(names)))
}

fn dir_probe_stamp(dir: &Path) -> DirProbeStamp {
    DirProbeStamp {
        pkg: stamp(&dir.join("package.json")),
        deno_json: stamp(&dir.join("deno.json")),
        deno_jsonc: stamp(&dir.join("deno.jsonc")),
    }
}

/// Reuse a parsed directory manifest probe across stages while a
/// [`ManifestReadPass`] is active and the manifest file stamps stay unchanged.
pub fn probe_dir_kept(dir: &Path, load: impl FnOnce() -> CachedDirProbe) -> Arc<CachedDirProbe> {
    if ACTIVE_PASSES.load(Ordering::Acquire) == 0 || is_below_node_modules(dir) {
        return Arc::new(load());
    }
    if SNAPSHOT_PASSES.load(Ordering::Acquire) > 0 {
        return probe_dir_kept_snapshot(dir, load);
    }
    let current = dir_probe_stamp(dir);
    if let Some((kept_stamp, kept)) = PASS_DIR_PROBES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(dir)
        && *kept_stamp == current
    {
        return Arc::clone(kept);
    }
    let arc = Arc::new(load());
    if arc.package_json.is_ok() {
        let mut entries = PASS_DIR_PROBES
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if ACTIVE_PASSES.load(Ordering::Acquire) > 0 {
            entries.insert(dir.to_path_buf(), (current, Arc::clone(&arc)));
        }
    }
    arc
}

fn probe_dir_kept_snapshot(
    dir: &Path,
    load: impl FnOnce() -> CachedDirProbe,
) -> Arc<CachedDirProbe> {
    if let Some((_, kept)) = PASS_DIR_PROBES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(dir)
    {
        return Arc::clone(kept);
    }
    let arc = Arc::new(load());
    if arc.package_json.is_ok() {
        let mut entries = PASS_DIR_PROBES
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if ACTIVE_PASSES.load(Ordering::Acquire) > 0 {
            let empty_stamp = DirProbeStamp {
                pkg: None,
                deno_json: None,
                deno_jsonc: None,
            };
            entries.insert(dir.to_path_buf(), (empty_stamp, Arc::clone(&arc)));
        }
    }
    arc
}

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let (inode, changed) = {
        use std::os::unix::fs::MetadataExt;
        (meta.ino(), (meta.ctime(), meta.ctime_nsec()))
    };
    Some(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        inode,
        #[cfg(unix)]
        changed,
    })
}

fn is_below_node_modules(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "node_modules")
}

/// The result of `read` for the manifest at `path` with the scope base
/// `scope`. Outside a pass, `read` runs each time. Inside a pass, a kept
/// result with the current stamp of the file is used. The stamp check makes
/// a kept result safe also when two passes overlap an edit of the file.
///
/// Only a read that succeeds, or a read of a file that does not exist, is
/// kept. Another error can be transient, so a later read tries again.
pub fn read_kept(
    scope: Option<&Path>,
    path: &Path,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    if ACTIVE_PASSES.load(Ordering::Acquire) == 0 || is_below_node_modules(path) {
        return read();
    }
    let key = (scope.map(Path::to_path_buf), path.to_path_buf());
    if SNAPSHOT_PASSES.load(Ordering::Acquire) > 0 {
        return read_kept_snapshot(key, path, read);
    }
    let current = stamp(path);
    if let Some((kept_stamp, kept)) = PASS_SOURCES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        && *kept_stamp == current
    {
        return kept.clone();
    }
    let result = read();
    if result.is_ok() || current.is_none() {
        let mut entries = PASS_SOURCES.write().unwrap_or_else(PoisonError::into_inner);
        // The last guard clears the map under this lock after it lowers the
        // count, so a check here keeps no entry past the end of the pass.
        if ACTIVE_PASSES.load(Ordering::Acquire) > 0 {
            entries.insert(key, (current, result.clone()));
        }
    }
    result
}

fn read_kept_snapshot(
    key: (Option<PathBuf>, PathBuf),
    path: &Path,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    if let Some((_, kept)) = PASS_SOURCES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return kept.clone();
    }
    let result = read();
    if result.is_ok() || stamp(path).is_none() {
        let mut entries = PASS_SOURCES.write().unwrap_or_else(PoisonError::into_inner);
        if ACTIVE_PASSES.load(Ordering::Acquire) > 0 {
            entries.insert(key, (None, result.clone()));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Mutex;

    use super::*;

    /// Serialize tests that observe process-global `ACTIVE_PASSES` transitions.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Inside a pass, a second read of an unchanged manifest takes the kept
    /// result. A change of the file, or the end of the pass, reads it again.
    #[test]
    fn a_pass_keeps_a_read_until_the_file_or_the_pass_changes() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("package.json");
        std::fs::write(&path, r#"{"name":"a"}"#).expect("write manifest");
        let reads = Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            std::fs::read_to_string(&path).map_err(|e| e.to_string())
        };

        let pass = begin_manifest_read_pass();
        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"a"}"#)
        );
        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"a"}"#)
        );
        assert_eq!(reads.get(), 1);

        std::fs::write(&path, r#"{"name":"bb"}"#).expect("rewrite manifest");
        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"bb"}"#)
        );
        assert_eq!(reads.get(), 2);
        drop(pass);

        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"bb"}"#)
        );
        assert_eq!(reads.get(), 3);
    }

    /// A manifest below `node_modules` and a failed read of an existing file
    /// are not kept, so each read inside the pass reads again.
    #[test]
    fn a_pass_does_not_keep_installed_manifests_or_errors() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("temp dir");
        let installed = dir.path().join("node_modules/lib");
        std::fs::create_dir_all(&installed).expect("create installed package");
        let installed = installed.join("package.json");
        let plain = dir.path().join("package.json");
        for path in [&installed, &plain] {
            std::fs::write(path, "{}").expect("write manifest");
        }
        let reads = Cell::new(0);

        let _pass = begin_manifest_read_pass();
        for _ in 0..2 {
            let _ = read_kept(None, &installed, || {
                reads.set(reads.get() + 1);
                Ok(String::new())
            });
            let _ = read_kept(None, &plain, || {
                reads.set(reads.get() + 1);
                Err("transient".to_string())
            });
        }
        assert_eq!(reads.get(), 4);
    }

    #[test]
    fn dir_probe_cache_reuses_until_manifest_or_deno_changes_or_pass_ends() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("temp dir");
        let pkg_path = dir.path().join("package.json");
        std::fs::write(&pkg_path, r#"{"name":"a"}"#).expect("write package.json");
        let loads = Cell::new(0);
        let load = || {
            loads.set(loads.get() + 1);
            CachedDirProbe {
                package_json: Ok(Some(PackageJson::default())),
                deno_import_map: None,
            }
        };

        let outer = begin_manifest_read_pass();
        let inner = begin_manifest_read_pass();
        let _ = probe_dir_kept(dir.path(), load);
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 1);

        // Dropping an inner guard keeps the outer pass cache alive.
        drop(inner);
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 1);

        // Editing package.json invalidates the cached probe.
        std::fs::write(&pkg_path, r#"{"name":"bb"}"#).expect("edit package.json");
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 2);

        // Creating deno.jsonc, then higher-priority deno.json, invalidates each time.
        std::fs::write(dir.path().join("deno.jsonc"), "{}").expect("write deno.jsonc");
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 3);
        std::fs::write(dir.path().join("deno.json"), "{}").expect("write deno.json");
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 4);

        drop(outer);
        let _ = probe_dir_kept(dir.path(), load);
        assert_eq!(loads.get(), 5);
    }

    #[test]
    fn dir_probe_cache_skips_node_modules_and_errors() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("temp dir");
        let installed = dir.path().join("node_modules/pkg");
        std::fs::create_dir_all(&installed).expect("create installed dir");
        std::fs::write(installed.join("package.json"), "{}").expect("write installed pkg");
        std::fs::write(dir.path().join("package.json"), "{}").expect("write root pkg");
        let loads = Cell::new(0);

        let _pass = begin_manifest_read_pass();
        for _ in 0..2 {
            let _ = probe_dir_kept(&installed, || {
                loads.set(loads.get() + 1);
                CachedDirProbe {
                    package_json: Ok(Some(PackageJson::default())),
                    deno_import_map: None,
                }
            });
            let _ = probe_dir_kept(dir.path(), || {
                loads.set(loads.get() + 1);
                CachedDirProbe {
                    package_json: Err("bad json".to_string()),
                    deno_import_map: None,
                }
            });
        }
        assert_eq!(loads.get(), 4);
    }

    #[test]
    fn snapshot_pass_reuses_without_stamp_check_and_clears_on_drop() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("package.json");
        std::fs::write(&path, r#"{"name":"a"}"#).expect("write manifest");
        let reads = Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            std::fs::read_to_string(&path).map_err(|e| e.to_string())
        };

        let pass = begin_snapshot_manifest_read_pass();
        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"a"}"#)
        );
        std::fs::write(&path, r#"{"name":"bb"}"#).expect("rewrite manifest");
        // Snapshot pass trusts cached entry without checking metadata until drop.
        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"a"}"#)
        );
        assert_eq!(reads.get(), 1);
        drop(pass);

        assert_eq!(
            read_kept(None, &path, read).as_deref(),
            Ok(r#"{"name":"bb"}"#)
        );
        assert_eq!(reads.get(), 2);
    }
}
