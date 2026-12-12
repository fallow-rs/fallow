//! The run directory of a run with authored text.
//!
//! The instrumented copy of a run with authored mutants (`--mutants`, or the
//! challenge of `fallow mutation laws`) holds the `replace` text of each
//! authored edit. No authored text may stay on disk after the run, so three
//! layers remove the directory:
//!
//! - `Drop` removes it on each return path.
//! - A signal ends Fallow with `exit`, so no `Drop` runs. The directory is
//!   in the signal cleanup of `fallow-process`, which deletes it after the
//!   companions end.
//! - `SIGKILL`, a power loss or a failed delete skip both layers. The run
//!   holds an exclusive lock on the owner file next to the directory, and
//!   the operating system releases the lock when the process ends. The next
//!   run that writes or prunes a run directory removes each authored
//!   directory whose owner lock is free, of any age.
//!
//! Each authored run gets a directory with a unique name, so a run never
//! reuses or removes the directory of another live run. The name prefix
//! [`AUTHORED_PREFIX`] marks the directory, so the prune step finds it with
//! no extra file read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::companion::InstalledCompanion;
use super::companion_temp::{create_locked_dir, private_options, remove_dir};
use super::run_dir::{Layout, RunDir, RunFile, content_hash, layout, write_into};

/// The name prefix of an authored run directory and of its owner file.
pub(super) const AUTHORED_PREFIX: &str = "authored-";
/// The name suffix of the owner file of an authored run directory.
const OWNER_SUFFIX: &str = ".owner";
/// How many names [`write_authored_run_dir`] tries before it gives up.
const CREATE_ATTEMPTS: u32 = 16;
/// How often drop tries to delete the directory. A process of the killed tree
/// can still hold a file for a short time.
const REMOVE_ATTEMPTS: u32 = 5;
/// The pause between two delete attempts.
const REMOVE_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// The run directory of a run with authored text. Drop deletes it.
#[derive(Debug)]
pub struct AuthoredRunDir {
    dir: PathBuf,
    owner_path: PathBuf,
    owner: Option<fs::File>,
    /// The key of the directory in the signal cleanup of `fallow-process`.
    cleanup: u64,
}

/// Writes a new authored run directory below `<mutation_cache>/runs` with
/// the instrumented `files` and the runtime files of `companion`. First it
/// removes each authored run directory that no live run owns.
///
/// # Errors
///
/// Returns an error for a path that leaves the run directory, for a link in
/// the cache path, after a signal cleanup began, or for an IO error. An
/// error leaves no directory.
pub fn write_authored_run_dir(
    mutation_cache: &Path,
    files: &[RunFile<'_>],
    companion: Option<&InstalledCompanion>,
) -> Result<(RunDir, AuthoredRunDir), String> {
    let Layout {
        runs,
        files,
        expected,
        path_map,
    } = layout(mutation_cache, files, companion)?;
    let failed = |error: io::Error| {
        format!(
            "cannot write the authored run directory below {}: {error}",
            runs.display()
        )
    };
    fs::create_dir_all(&runs).map_err(failed)?;
    sweep_authored(&runs);
    let guard = AuthoredRunDir::create(&runs).map_err(failed)?;
    write_into(&guard.dir, &expected).map_err(failed)?;
    Ok((
        RunDir {
            dir: guard.dir.clone(),
            content_hash: content_hash(&files),
            path_map,
        },
        guard,
    ))
}

impl AuthoredRunDir {
    /// Creates a new empty directory below `runs` with its locked owner file,
    /// registered in the signal cleanup.
    fn create(runs: &Path) -> io::Result<Self> {
        for _ in 0..CREATE_ATTEMPTS {
            let name = format!("{AUTHORED_PREFIX}{}", unique_suffix());
            let dir = runs.join(&name);
            let owner_path = runs.join(format!("{name}{OWNER_SUFFIX}"));
            let created =
                fallow_process::create_cleanup_paths(vec![dir.clone(), owner_path.clone()], || {
                    create_locked_dir(&dir, &owner_path)
                });
            match created {
                Ok((owner, cleanup)) => {
                    return Ok(Self {
                        dir,
                        owner_path,
                        owner: Some(owner),
                        cleanup,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free name for an authored run directory",
        ))
    }

    /// Deletes the directory with `remove` and then the owner file. The
    /// entry stays registered until the paths are gone: a signal during the
    /// delete must still find them.
    fn release(&mut self, remove: impl Fn(&Path) -> bool) {
        let removed = (0..REMOVE_ATTEMPTS).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(REMOVE_PAUSE);
            }
            remove(&self.dir)
        });
        // The lock goes first: Windows cannot delete a file that is open.
        drop(self.owner.take());
        // A directory that is still there keeps its owner file, so that the
        // sweep of a later run can find it and try again.
        if removed {
            let _ = fs::remove_file(&self.owner_path);
        }
        fallow_process::deregister_cleanup_paths(self.cleanup);
    }
}

impl Drop for AuthoredRunDir {
    fn drop(&mut self) {
        self.release(remove_dir);
    }
}

/// A name part that no other directory of this or another process has.
fn unique_suffix() -> String {
    use std::hash::BuildHasher as _;
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let hash = std::collections::hash_map::RandomState::new().hash_one((nanos, sequence));
    format!("{:x}-{hash:016x}", std::process::id())
}

/// True when `name` is the name of an authored run directory.
pub(super) fn is_authored_name(name: &str) -> bool {
    name.starts_with(AUTHORED_PREFIX) && !name.ends_with(OWNER_SUFFIX)
}

/// Removes each authored run directory below `runs` whose owner lock is
/// free. A live run holds the lock of its directory, so its directory stays.
/// The run creates and locks the owner file before the directory, so a
/// directory without an owner file lost the file after a failed delete, and
/// the sweep removes it too. The sweep never follows a link.
pub fn sweep_authored(runs: &Path) {
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().filter(|name| is_authored_name(name)) else {
            continue;
        };
        // `DirEntry::file_type` does not follow a link.
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        remove_unowned(runs, name);
    }
}

/// Removes the authored run directory `name` below `runs` when no live run
/// owns it. The run directory is in the cache directory of the project, not
/// in a shared temp directory, so the owner file of another user needs no
/// check: its mode refuses the open.
pub(super) fn remove_unowned(runs: &Path, name: &str) {
    let dir = runs.join(name);
    let owner_path = runs.join(format!("{name}{OWNER_SUFFIX}"));
    match fs::symlink_metadata(&owner_path) {
        Ok(meta) if meta.is_file() => remove_if_free(&owner_path, &dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let _ = remove_dir(&dir);
        }
        Ok(_) | Err(_) => {}
    }
}

/// Removes `dir` and then `owner_path` when no live process holds the lock
/// of the owner file. The open does not follow a link.
fn remove_if_free(owner_path: &Path, dir: &Path) {
    let Ok(owner) = private_options().open(owner_path) else {
        return;
    };
    if owner.try_lock().is_err() {
        return;
    }
    let removed = remove_dir(dir);
    drop(owner);
    if removed {
        let _ = fs::remove_file(owner_path);
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;

    const MARKER: &str = "ZZ-authored-text-6109";

    fn files() -> [RunFile<'static>; 1] {
        [RunFile {
            path: "src/a.js",
            code: "export const a = \"ZZ-authored-text-6109\";\n",
        }]
    }

    fn holds_marker(root: &Path) -> bool {
        walk(root).iter().any(|path| {
            fs::read(path).is_ok_and(|bytes| {
                bytes
                    .windows(MARKER.len())
                    .any(|window| window == MARKER.as_bytes())
            })
        })
    }

    fn walk(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                if entry.file_type().unwrap().is_dir() {
                    stack.push(entry.path());
                } else {
                    found.push(entry.path());
                }
            }
        }
        found
    }

    #[test]
    fn drop_removes_the_directory_and_its_owner_file() {
        let cache = tempfile::tempdir().unwrap();
        let (run, guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        assert!(run.dir.join("files/src/a.js").is_file());
        assert!(holds_marker(cache.path()));
        drop(guard);
        assert!(!holds_marker(cache.path()));
        assert_eq!(fs::read_dir(cache.path().join("runs")).unwrap().count(), 0);
    }

    /// A signal ends Fallow without a drop, so the signal cleanup must know
    /// the directory from its creation until it is gone.
    #[test]
    fn the_paths_stay_registered_while_drop_deletes_them() {
        let cache = tempfile::tempdir().unwrap();
        let (_, mut guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        let cleanup = guard.cleanup;
        assert!(fallow_process::is_cleanup_registered(cleanup));
        let registered = std::cell::Cell::new(false);
        guard.release(|dir| {
            registered.set(fallow_process::is_cleanup_registered(cleanup));
            remove_dir(dir)
        });
        assert!(registered.get(), "drop deregisters before the delete");
        assert!(!fallow_process::is_cleanup_registered(cleanup));
        drop(guard);
        assert!(!holds_marker(cache.path()));
    }

    /// A `SIGKILL` skips the drop and the signal cleanup. The owner lock is
    /// free after the process ends, so the next run removes the directory.
    #[test]
    fn the_next_run_removes_a_directory_whose_owner_lock_is_free() {
        let cache = tempfile::tempdir().unwrap();
        let (left, mut guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        // The end of the process releases the lock and skips each cleanup.
        // A drop alone does not free the lock: a child that a parallel test
        // forks keeps a copy of the descriptor until it calls exec. The
        // unlock frees the lock for each copy.
        let owner = guard.owner.take().unwrap();
        owner.unlock().unwrap();
        drop(owner);
        fallow_process::deregister_cleanup_paths(guard.cleanup);
        let _ = std::mem::ManuallyDrop::new(guard);

        let (_, next) = write_authored_run_dir(cache.path(), &[], None).unwrap();
        assert!(!left.dir.exists(), "the sweep keeps an unowned directory");
        assert!(!holds_marker(cache.path()));
        drop(next);
    }

    /// The sweep of a concurrent run must not remove a directory in use.
    #[test]
    fn the_sweep_keeps_a_directory_whose_owner_lock_is_held() {
        let cache = tempfile::tempdir().unwrap();
        let (live, guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        sweep_authored(&cache.path().join("runs"));
        assert!(live.dir.join("files/src/a.js").is_file());
        drop(guard);
    }

    /// A failed delete can remove the owner file and keep the directory.
    #[test]
    fn the_sweep_removes_a_directory_without_an_owner_file() {
        let cache = tempfile::tempdir().unwrap();
        let runs = cache.path().join("runs");
        let orphan = runs.join(format!("{AUTHORED_PREFIX}orphan"));
        fs::create_dir_all(orphan.join("files")).unwrap();
        fs::write(orphan.join("files/a.js"), MARKER).unwrap();
        sweep_authored(&runs);
        assert!(!orphan.exists());
    }

    #[test]
    fn two_runs_get_two_directories() {
        let cache = tempfile::tempdir().unwrap();
        let (first, first_guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        let (second, second_guard) = write_authored_run_dir(cache.path(), &files(), None).unwrap();
        assert_ne!(first.dir, second.dir);
        drop(first_guard);
        assert!(second.dir.join("files/src/a.js").is_file());
        drop(second_guard);
    }

    #[test]
    fn a_path_outside_the_run_directory_is_refused_and_leaves_nothing() {
        let cache = tempfile::tempdir().unwrap();
        let bad = [RunFile {
            path: "../escape.js",
            code: MARKER,
        }];
        assert!(write_authored_run_dir(cache.path(), &bad, None).is_err());
        assert!(!holds_marker(cache.path()));
    }
}
