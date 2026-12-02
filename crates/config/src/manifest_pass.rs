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
use std::sync::{LazyLock, PoisonError, RwLock};
use std::time::SystemTime;

use rustc_hash::FxHashMap;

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

/// The number of live [`ManifestReadPass`] guards. A read outside a pass
/// checks only this counter, so it takes no lock.
static ACTIVE_PASSES: AtomicUsize = AtomicUsize::new(0);

static PASS_SOURCES: LazyLock<RwLock<Entries>> = LazyLock::new(RwLock::default);

/// Keeps the manifest read results until the guard drops. When the last
/// live guard drops, the kept results go away.
#[must_use = "the manifest reads are kept only while the guard is alive"]
pub struct ManifestReadPass(());

/// Keep the manifest read results of this analysis pass until the returned
/// guard drops.
pub fn begin_manifest_read_pass() -> ManifestReadPass {
    ACTIVE_PASSES.fetch_add(1, Ordering::SeqCst);
    ManifestReadPass(())
}

impl Drop for ManifestReadPass {
    fn drop(&mut self) {
        if ACTIVE_PASSES.fetch_sub(1, Ordering::SeqCst) == 1 {
            *PASS_SOURCES.write().unwrap_or_else(PoisonError::into_inner) = Entries::default();
        }
    }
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
    if ACTIVE_PASSES.load(Ordering::SeqCst) == 0 || is_below_node_modules(path) {
        return read();
    }
    let key = (scope.map(Path::to_path_buf), path.to_path_buf());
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
        if ACTIVE_PASSES.load(Ordering::SeqCst) > 0 {
            entries.insert(key, (current, result.clone()));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Inside a pass, a second read of an unchanged manifest takes the kept
    /// result. A change of the file, or the end of the pass, reads it again.
    #[test]
    fn a_pass_keeps_a_read_until_the_file_or_the_pass_changes() {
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
}
