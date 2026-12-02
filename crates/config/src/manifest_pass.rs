//! The manifest texts that one analysis pass reads.
//!
//! The detectors of one pass read the same `package.json` and `deno.json`
//! files many times: a monorepo with 200 workspaces gives about ten reads of
//! each manifest. While a [`ManifestReadPass`] is alive, each read result is
//! kept, and a later read of the same path takes the kept result. A kept
//! result is used only while the modification time and the size of the file
//! stay the same, so a pass that overlaps an edit reads the new text.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock};
use std::time::SystemTime;

use rustc_hash::FxHashMap;

/// The modification time and the size of a file, or `None` when the file
/// has no metadata.
type Stamp = Option<(SystemTime, u64)>;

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
    Some((meta.modified().ok()?, meta.len()))
}

/// The result of `read` for the manifest at `path` with the scope base
/// `scope`. Outside a pass, `read` runs each time. Inside a pass, a kept
/// result with the current stamp of the file is used. The stamp check makes
/// a kept result safe also when two passes overlap an edit of the file.
pub fn read_kept(
    scope: Option<&Path>,
    path: &Path,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    if ACTIVE_PASSES.load(Ordering::SeqCst) == 0 {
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
    if ACTIVE_PASSES.load(Ordering::SeqCst) > 0 {
        PASS_SOURCES
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, (current, result.clone()));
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
}
