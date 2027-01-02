//! Commit identifiers for reports and comparisons.

use std::path::Path;

use super::{git_command, run_git};

/// Short SHA for the current HEAD.
#[must_use]
pub fn short_head_sha(root: &Path) -> Option<String> {
    run_git(root, &["rev-parse", "--short", "HEAD"])
}

/// The abbreviated merge base of `rev` and `HEAD`: the commit that the
/// changed-file diff (`<rev>...HEAD`) starts from.
#[must_use]
pub fn short_merge_base(root: &Path, rev: &str) -> Option<String> {
    let merge_base = run_git(root, &["merge-base", "--end-of-options", rev, "HEAD"])?;
    run_git(root, &["rev-parse", "--short", &merge_base])
}

/// Full SHA for the current HEAD.
///
/// `Ok(None)` means git ran and HEAD does not resolve: the directory is not a
/// repository, or the current branch has no commit yet. `Err` means git could not
/// be started, so a caller can name that cause in its own error text.
///
/// # Errors
///
/// Returns the spawn error when the `git` process cannot be started.
pub fn head_sha(root: &Path) -> std::io::Result<Option<String>> {
    let output = git_command(root).args(["rev-parse", "HEAD"]).output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let value = String::from_utf8_lossy(&output.stdout);
    let trimmed = value.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

/// The branch that `root` is on: the branch name, or `detached:<commit>`.
/// `None` when git reports neither.
///
/// Use it when the `HEAD` file does not hold the answer, for example in a
/// repository with the reftable format.
#[must_use]
pub fn current_branch_token_from_git(root: &Path) -> Option<String> {
    if let Some(reference) = run_git(root, &["symbolic-ref", "-q", "HEAD"]) {
        let branch = reference.strip_prefix("refs/heads/").unwrap_or(&reference);
        return Some(branch.to_owned());
    }
    run_git(root, &["rev-parse", "--verify", "HEAD"]).map(|oid| format!("detached:{oid}"))
}
