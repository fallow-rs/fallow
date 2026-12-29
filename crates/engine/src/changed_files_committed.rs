//! Changed files of the commits since the merge base, without the working
//! tree and without untracked files.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::{
    ChangedFilesError, NameStatus, RenamedFile, collect_git_name_status,
    committed_changed_files_validated, git_command, resolve_git_toplevel, spawn_output,
    validate_git_ref,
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
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "-z",
            "--find-renames",
            "--end-of-options",
            &range,
            "--",
        ],
    )
}

/// True when Git stderr indicates a missing promisor object under
/// `GIT_NO_LAZY_FETCH=1`.
fn is_lazy_fetch_disabled_error(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    text.contains("lazy fetching disabled") || text.contains("promisor remote")
}

/// Run a `git diff` command and, if it fails because lazy fetching is disabled
/// in a partial clone, safely prefetch the diff's missing blobs once and retry.
pub(super) fn spawn_diff_with_promisor_retry(
    cwd: &Path,
    args: &[&str],
) -> Result<std::process::Output, ChangedFilesError> {
    let output = spawn_output(&mut git_command(cwd, args))
        .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
    if output.status.success() || !is_lazy_fetch_disabled_error(&output.stderr) {
        return Ok(output);
    }
    let Some(rev) = diff_revision_arg(args) else {
        return Ok(output);
    };
    let raw_args = [
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=dirty",
        "--raw",
        "--no-renames",
        "--no-abbrev",
        "--end-of-options",
        rev,
        "--",
    ];
    let Ok(raw) = spawn_output(&mut git_command(cwd, &raw_args)) else {
        return Ok(output);
    };
    if !raw.status.success() || !crate::churn::prefetch::prefetch_raw_diff_blobs(cwd, &raw.stdout) {
        return Ok(output);
    }
    spawn_output(&mut git_command(cwd, args))
        .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))
}

/// Extract the revision or revision range passed to a `git diff` helper call.
fn diff_revision_arg<'a>(args: &[&'a str]) -> Option<&'a str> {
    if let Some(pos) = args.iter().position(|arg| *arg == "--end-of-options") {
        return args.get(pos + 1).copied().filter(|arg| *arg != "--");
    }
    let sep = args.iter().position(|arg| *arg == "--")?;
    sep.checked_sub(1)
        .and_then(|idx| args.get(idx).copied())
        .filter(|arg| !arg.starts_with('-'))
}
