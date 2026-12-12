//! Changed files of the commits since the merge base, without the working
//! tree and without untracked files.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::{
    ChangedFilesError, NameStatus, RenamedFile, collect_git_name_status,
    committed_changed_files_validated, resolve_git_toplevel, validate_git_ref,
};

/// Get the files that the commits from the merge base of `git_ref` to `HEAD`
/// change. Changes in the working tree and untracked files do not count.
///
/// # Errors
///
/// Returns an error when git cannot resolve the ref or repository state.
pub fn committed_changed_files_since(
    root: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let toplevel = resolve_git_toplevel(root)?;
    committed_changed_files_validated(root, &toplevel, git_ref)
}

/// Detect the files that the commits from the merge base of `git_ref` to
/// `HEAD` rename. Renames in the working tree do not count.
///
/// # Errors
///
/// Returns an error when git cannot resolve the ref or repository state.
pub fn try_get_committed_renamed_files(
    root: &Path,
    git_ref: &str,
) -> Result<Vec<RenamedFile>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let toplevel = resolve_git_toplevel(root)?;
    Ok(committed_name_status(root, &toplevel, git_ref)?.renames)
}

pub(super) fn committed_name_status(
    root: &Path,
    toplevel: &Path,
    git_ref: &str,
) -> Result<NameStatus, ChangedFilesError> {
    let range = format!("{git_ref}...HEAD");
    collect_git_name_status(
        root,
        toplevel,
        &[
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            "--end-of-options",
            &range,
            "--",
        ],
    )
}
