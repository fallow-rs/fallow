//! The guarded reads below a resolved read scope base.
//!
//! A full guarded read walks each component of a path. The readers of a
//! monorepo read thousands of files in a few directories, so a file in a
//! directory that is known to be inside the base gets a shorter read.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use fallow_io::global_store::read_linked_package_file;
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, is_inside_root, read_bytes_inside_resolved};
use rustc_hash::{FxHashMap, FxHashSet};

use super::project_read::{is_listed_absent, record_traced_file_bytes, record_traced_missing};

/// Values per directory below each scope base, with the
/// [`fallow_config::scope_generation`] of the entries.
type DirsByBase<T> = (u64, FxHashMap<PathBuf, T>);

std::thread_local! {
    /// The directories that this thread found inside each scope base.
    static INSIDE_DIRS: std::cell::RefCell<DirsByBase<FxHashSet<PathBuf>>> =
        std::cell::RefCell::default();

    /// The result of [`is_stable_below`] for each directory.
    #[cfg(unix)]
    static STABLE_DIRS: std::cell::RefCell<DirsByBase<FxHashMap<PathBuf, bool>>> =
        std::cell::RefCell::default();
}

/// The short read cannot prove that a path stays below the base.
pub(super) struct NeedsFullRead;

pub(super) fn is_plain_below(base: &Path, path: &Path) -> bool {
    path.starts_with(base)
        && path.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::RootDir | Component::Prefix(_)
            )
        })
}

/// The guarded read of `path` below the already-resolved scope `base`.
/// See [`prechecked_read`] for the path that walks no components.
pub(super) fn read_inside_scope_with_base(
    base: &Path,
    resolved: Option<&Path>,
    path: &Path,
) -> Option<Vec<u8>> {
    let joined: Cow<'_, Path> = if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(base.join(path))
    };
    if !path.is_absolute() && is_plain_below(base, &joined) && is_listed_absent(&joined) {
        return None;
    }
    if let Ok(bytes) = prechecked_read(base, &joined) {
        return bytes;
    }
    let Some(resolved) = resolved else {
        record_traced_missing(&joined);
        return None;
    };
    let bytes = read_bytes_inside_resolved(base, resolved, path, DEFAULT_MAX_READ_BYTES)
        .ok()
        .or_else(|| read_linked_package_file(resolved, &joined, DEFAULT_MAX_READ_BYTES));
    if let Some(ref data) = bytes {
        record_traced_file_bytes(&joined, data);
    } else {
        record_traced_missing(&joined);
    }
    bytes
}

/// The read of the absolute path `joined` with one `symlink_metadata` call and
/// one open, for a regular file in a directory that is inside `base`.
///
/// `None` means that no readable file is at the path. [`NeedsFullRead`] sends
/// the caller to the full guarded read: for a link, for a directory that is not
/// known to be inside `base`, and for a directory that another user could
/// replace by a link after the check.
pub(super) fn prechecked_read(
    base: &Path,
    joined: &Path,
) -> Result<Option<Vec<u8>>, NeedsFullRead> {
    let dir = joined
        .parent()
        .filter(|_| is_plain_below(base, joined))
        .ok_or(NeedsFullRead);
    // On Windows a metadata read below a link to a network share connects to
    // that host, so the check of the directory comes first there.
    if cfg!(windows)
        && !dir
            .as_ref()
            .is_ok_and(|dir| dir_inside_scope_cached(base, dir))
    {
        return Err(NeedsFullRead);
    }
    let meta = match joined.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            record_traced_missing(joined);
            return Ok(None);
        }
        Err(_) => return Err(NeedsFullRead),
    };
    if meta.file_type().is_symlink() {
        return Err(NeedsFullRead);
    }
    if !meta.is_file() || meta.len() > DEFAULT_MAX_READ_BYTES {
        record_traced_missing(joined);
        return Ok(None);
    }
    let dir = dir?;
    if !dir_inside_scope_cached(base, dir) || !is_stable_below(base, dir) {
        return Err(NeedsFullRead);
    }
    let bytes =
        fallow_io::read_guard::read_bytes_bounded_prechecked(joined, DEFAULT_MAX_READ_BYTES).ok();
    match &bytes {
        Some(data) => record_traced_file_bytes(joined, data),
        None => record_traced_missing(joined),
    }
    Ok(bytes)
}

/// Whether only the current user or root can replace a directory from `base`
/// down to `dir`, so the check of a directory stays true until the open. A link
/// below `base` is not stable, because the directories above its target are not
/// checked.
///
/// Windows has no cheap rule for the write access of other users (see
/// [`fallow_io::read_scope`]), so the result is true there.
#[cfg(unix)]
fn is_stable_below(base: &Path, dir: &Path) -> bool {
    let generation = fallow_config::scope_generation();
    let known = STABLE_DIRS
        .try_with(|dirs| {
            let dirs = dirs.borrow();
            (dirs.0 == generation)
                .then(|| dirs.1.get(base)?.get(dir).copied())
                .flatten()
        })
        .ok()
        .flatten();
    if let Some(stable) = known {
        return stable;
    }
    let stable = (dir == base
        || (dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            && dir
                .parent()
                .is_some_and(|parent| parent.starts_with(base) && is_stable_below(base, parent))))
        && fallow_io::read_scope::only_owner_writes(dir);
    let _ = STABLE_DIRS.try_with(|dirs| {
        let mut dirs = dirs.borrow_mut();
        if dirs.0 != generation {
            dirs.1.clear();
            dirs.0 = generation;
        }
        dirs.1
            .entry(base.to_path_buf())
            .or_default()
            .insert(dir.to_path_buf(), stable);
    });
    stable
}

#[cfg(not(unix))]
const fn is_stable_below(_base: &Path, _dir: &Path) -> bool {
    true
}

/// [`dir_inside_scope`] with a copy of its positive answers on this thread,
/// so a repeated check takes no lock.
pub(super) fn dir_inside_scope_cached(base: &Path, dir: &Path) -> bool {
    let generation = fallow_config::scope_generation();
    let known = INSIDE_DIRS
        .try_with(|dirs| {
            let dirs = dirs.borrow();
            dirs.0 == generation && dirs.1.get(base).is_some_and(|inside| inside.contains(dir))
        })
        .unwrap_or(false);
    if known {
        return true;
    }
    let inside = dir_inside_scope(base, dir);
    if inside {
        let _ = INSIDE_DIRS.try_with(|dirs| {
            let mut dirs = dirs.borrow_mut();
            if dirs.0 != generation {
                dirs.1.clear();
                dirs.0 = generation;
            }
            dirs.1
                .entry(base.to_path_buf())
                .or_default()
                .insert(dir.to_path_buf());
        });
    }
    inside
}

/// Whether the directory `dir` resolves inside the scope base `base`. A
/// directory that is not a symlink resolves where its parent resolves, so a
/// directory below a checked parent costs one `lstat`. A directory with a
/// `.` or `..` component, or one that is not spelled below the base, gets
/// the full check, because its text parent is not where it resolves.
fn dir_inside_scope(base: &Path, dir: &Path) -> bool {
    fallow_config::dir_inside_scope_base(base, dir, || {
        let plain = dir.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::RootDir | Component::Prefix(_)
            )
        });
        let parent_below_base = dir
            .parent()
            .filter(|parent| plain && parent.starts_with(base));
        // The parent comes first, so the metadata read follows no link out of
        // the base.
        parent_below_base.is_some_and(|parent| {
            dir_inside_scope(base, parent) && dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        }) || is_inside_root(base, dir)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    /// Another user can replace `shared/sub` after the check, also when the
    /// path reaches it through a link.
    #[test]
    fn a_directory_that_another_user_can_replace_is_not_stable() {
        let dir = tempfile::tempdir().unwrap();
        let base = dunce::canonicalize(dir.path()).unwrap();
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        for name in ["own/sub", "shared/sub"] {
            std::fs::create_dir_all(base.join(name)).unwrap();
            mode(&base.join(name), 0o755);
        }
        mode(&base.join("own"), 0o755);
        mode(&base.join("shared"), 0o777);
        symlink("shared/sub", base.join("link")).unwrap();
        for (name, stable) in [("own/sub", true), ("shared/sub", false), ("link", false)] {
            assert_eq!(is_stable_below(&base, &base.join(name)), stable, "{name}");
        }
    }
}
