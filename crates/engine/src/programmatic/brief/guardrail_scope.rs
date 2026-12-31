//! Which weakening signals belong to the change that a gate judges.
//!
//! A merge of the default branch brings in files that the default branch
//! already has. A signal of such a file is no weakening by this change. A
//! comment that hides a new suppression from the review is a signal of its own
//! when a coding agent adds it, because the agent then accepts its own change.

use std::path::{Path, PathBuf};

use fallow_output::{WeakeningKind, WeakeningSignal};
use fallow_types::rules::Rule;
use fallow_types::suppress::SuppressionTarget;

use crate::diff_risk::rel_path;
use crate::repo_refs::run_git;

/// Whether the file at `rel` below `root` is the same as in one of the commits
/// `refs`. A file that neither side has is the same.
#[must_use]
pub fn matches_inherited_file(root: &Path, rel: &str, refs: &[String]) -> bool {
    if refs.is_empty() {
        return false;
    }
    let head = match std::fs::read_to_string(root.join(rel)) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return false,
    };
    refs.iter().any(|git_ref| match &head {
        Some(head) => file_at(root, git_ref, rel)
            .is_some_and(|text| text.trim() == head.replace("\r\n", "\n").trim()),
        None => is_absent_at(root, git_ref, rel),
    })
}

/// The text of a file at a commit, without the surrounding whitespace.
fn file_at(root: &Path, git_ref: &str, rel: &str) -> Option<String> {
    run_git(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            &format!("{git_ref}:./{rel}"),
        ],
    )
    .map(|text| text.replace("\r\n", "\n"))
}

/// Whether git can read the tree of `git_ref` and the tree has no file at `rel`.
fn is_absent_at(root: &Path, git_ref: &str, rel: &str) -> bool {
    run_git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{git_ref}^{{tree}}"),
        ],
    )
    .is_some()
        && run_git(root, &["ls-tree", "--name-only", git_ref, "--", rel]).is_none()
}

/// One `suppression-added` signal for each comment in a changed file that names
/// `added-suppression` and that no commit of `accepted_refs` has in that file.
///
/// Such a comment hides another suppression from the `added-suppression` rule.
/// A committed comment had a review by the person who committed it.
#[must_use]
pub fn unaccepted_approvals<'a>(
    root: &Path,
    changed_files: impl IntoIterator<Item = &'a PathBuf>,
    accepted_refs: &[String],
) -> Vec<WeakeningSignal> {
    let mut signals = Vec::new();
    for path in changed_files {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let comments = approval_comments(path, &text);
        if comments.is_empty() {
            continue;
        }
        let rel = rel_path(path, root);
        let mut accepted: Vec<Vec<String>> = accepted_refs
            .iter()
            .filter_map(|git_ref| file_at(root, git_ref, &rel))
            .map(|text| approval_comments(path, &text))
            .collect();
        for comment in comments {
            // Each commit accepts one copy of a comment, so a second copy of an
            // accepted comment gives a signal.
            let mut is_accepted = false;
            for known in &mut accepted {
                if let Some(index) = known.iter().position(|known| *known == comment) {
                    known.swap_remove(index);
                    is_accepted = true;
                }
            }
            if is_accepted {
                continue;
            }
            signals.push(WeakeningSignal {
                kind: WeakeningKind::SuppressionAdded,
                file: rel.clone(),
                evidence: format!("a new comment accepts its own suppression: {comment}"),
            });
        }
    }
    signals
}

/// The trimmed text of each comment that names `added-suppression`.
fn approval_comments(path: &Path, text: &str) -> Vec<String> {
    if !text.contains("added-suppression") {
        return Vec::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut comment_lines: Vec<u32> = crate::source::suppressions_from_text(path, text)
        .into_iter()
        .filter(|suppression| {
            matches!(
                &suppression.target,
                Some(SuppressionTarget::Finding(rule)) if *rule == Rule::AddedSuppression
            )
        })
        .map(|suppression| suppression.comment_line)
        .collect();
    comment_lines.dedup();
    comment_lines
        .into_iter()
        .filter_map(|line| lines.get((line as usize).checked_sub(1)?))
        .map(|line| line.trim().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_comments_reads_only_comments_that_name_the_rule() {
        let text = "// fallow-ignore-next-line unused-export\nexport const a = 1;\n\
                    // fallow-ignore-next-line added-suppression, unused-export -- ok\n\
                    export const b = 'added-suppression';\n";
        assert_eq!(
            approval_comments(Path::new("a.ts"), text),
            ["// fallow-ignore-next-line added-suppression, unused-export -- ok"]
        );
    }
}
