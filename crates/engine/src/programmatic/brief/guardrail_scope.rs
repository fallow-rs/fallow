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

/// One weakening signal for each comment in a changed file that names
/// `added-suppression` or `weakened-test` and that no commit of `accepted_refs`
/// has in that file.
///
/// Such a comment hides a suppression or weakened check from diff-risk.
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
        let mut accepted: Vec<Vec<ApprovalComment>> = accepted_refs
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
            let (kind, evidence) = match comment.rule {
                Rule::AddedSuppression => (
                    WeakeningKind::SuppressionAdded,
                    format!(
                        "a new comment accepts its own suppression: {}",
                        comment.text
                    ),
                ),
                Rule::WeakenedTest if crate::diff_risk::text::is_coverage_config_path(&rel) => (
                    WeakeningKind::ThresholdLowered,
                    format!(
                        "a new comment accepts its own threshold weakening: {}",
                        comment.text
                    ),
                ),
                Rule::WeakenedTest => (
                    WeakeningKind::TestWeakened,
                    format!(
                        "a new comment accepts its own test weakening: {}",
                        comment.text
                    ),
                ),
                _ => continue,
            };
            signals.push(WeakeningSignal {
                kind,
                file: rel.clone(),
                evidence,
            });
        }
    }
    signals
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ApprovalComment {
    rule: Rule,
    text: String,
}

/// The rule and trimmed text of each comment that names `added-suppression` or
/// `weakened-test`.
fn approval_comments(path: &Path, text: &str) -> Vec<ApprovalComment> {
    if !text.contains("added-suppression") && !text.contains("weakened-test") {
        return Vec::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut seen: Vec<(u32, Rule)> = Vec::new();
    for suppression in crate::source::suppressions_from_text(path, text) {
        if let Some(SuppressionTarget::Finding(
            rule @ (Rule::AddedSuppression | Rule::WeakenedTest),
        )) = suppression.target
        {
            let entry = (suppression.comment_line, rule);
            if !seen.contains(&entry) {
                seen.push(entry);
            }
        }
    }
    seen.into_iter()
        .filter_map(|(line, rule)| {
            let line_text = lines.get((line as usize).checked_sub(1)?)?;
            Some(ApprovalComment {
                rule,
                text: line_text.trim().to_owned(),
            })
        })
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
            [ApprovalComment {
                rule: Rule::AddedSuppression,
                text: "// fallow-ignore-next-line added-suppression, unused-export -- ok"
                    .to_owned(),
            }]
        );
    }

    #[test]
    fn unaccepted_weakened_test_approvals_classify_thresholds_and_tests() {
        let dir = tempfile::tempdir().expect("temp dir");
        let vitest = dir.path().join("vitest.config.ts");
        let test_file = dir.path().join("src/auth.test.ts");
        std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
        std::fs::write(
            &vitest,
            "// fallow-ignore-file weakened-test\nexport default {};\n",
        )
        .expect("write vitest");
        std::fs::write(
            &test_file,
            "// fallow-ignore-next-line weakened-test\nit.skip('a', () => {});\n",
        )
        .expect("write test");

        let changed = [vitest, test_file];
        let mut signals = unaccepted_approvals(dir.path(), &changed, &[]);
        signals.sort_by(|a, b| a.file.cmp(&b.file));
        assert_eq!(signals.len(), 2, "{signals:?}");
        assert_eq!(signals[0].file, "src/auth.test.ts");
        assert_eq!(signals[0].kind, WeakeningKind::TestWeakened);
        assert_eq!(signals[1].file, "vitest.config.ts");
        assert_eq!(signals[1].kind, WeakeningKind::ThresholdLowered);
    }
}
