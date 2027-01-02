//! The base ref that an audit compares with, and its shallow clone rule.

use std::path::Path;

use crate::changed_files::{absolute_git_path, git_path_line, run_in_resolved_dir};
use crate::repo_refs::run_git;

/// Resolved base ref for changed-code audit.
#[derive(Debug, Clone)]
pub struct ResolvedAuditBase {
    /// The base as the caller named it, or the commit that detection found.
    /// Reports show it. An audit reads the base files at
    /// [`Self::compare_commit`].
    pub git_ref: String,
    /// Human-readable source of the resolved ref.
    pub description: Option<String>,
    /// Commits of the remote default branch that the change merged after
    /// `git_ref`. A finding that one of them has is inherited, not
    /// introduced. Only an auto-detected base has them.
    pub inherited_refs: Vec<String>,
    /// Auto-detection found the ref. No caller and no environment variable
    /// named it.
    pub(crate) detected: bool,
}

impl ResolvedAuditBase {
    /// The commit that the audit compares with: the merge base of `git_ref`
    /// and `HEAD`, or of `git_ref` and the commit that concludes a pending
    /// merge. Returns `git_ref` when git finds no merge base. An audit has
    /// stopped before that point, because git cannot list the changed files
    /// either.
    #[must_use]
    pub fn compare_commit(&self, root: &Path) -> String {
        compare_commit(root, &self.git_ref).unwrap_or_else(|| self.git_ref.clone())
    }

    /// Whether the audit would compare HEAD with itself because a shallow
    /// clone of `root` gave it no base. True when auto-detection found the
    /// base, the repository is a shallow clone, and the base is the HEAD
    /// commit. A CI checkout with `fetch-depth: 1` has this shape: the only
    /// commit that the clone has is HEAD, so every detected base is HEAD.
    #[must_use]
    pub fn is_head_of_shallow_clone(&self, root: &Path) -> bool {
        let rev_parse = |rev: &str| run_git(root, &["rev-parse", rev]);
        if !self.detected || rev_parse("--is-shallow-repository").as_deref() != Some("true") {
            return false;
        }
        let base = rev_parse(&format!("{}^{{commit}}", self.git_ref));
        base.is_some() && base == rev_parse("HEAD")
    }
}

/// The commit that holds the base side of a comparison with `git_ref`: the
/// merge base of `git_ref` and `HEAD`, as for the changed files. The tip of a
/// base branch holds commits that are no part of the change.
///
/// - During a merge that has no commit yet, this is the merge base of the
///   commit that concludes the merge. The work that this merge brings in from
///   `git_ref` is then no part of the change either.
/// - A stopped rebase or cherry-pick has no such commit. The picked change
///   belongs to the branch, so only `HEAD` counts.
/// - When a history has more than one merge base, git gives the one that
///   `git diff <git_ref>...HEAD` uses for the changed files.
///
/// Returns `None` when git finds no merge base, for example in a shallow clone
/// or for a branch with an unrelated history.
pub fn compare_commit(root: &Path, git_ref: &str) -> Option<String> {
    let merge_heads = pending_merge_heads(root);
    let mut args = vec!["merge-base", "--end-of-options", git_ref, "HEAD"];
    args.extend(merge_heads.split_whitespace());
    run_git(root, &args)
}

/// The commits that a merge without a commit brings in, one on each line. The
/// revision `MERGE_HEAD` gives only the first commit of an octopus merge. Each
/// linked worktree has its own file, so git supplies the path.
fn pending_merge_heads(root: &Path) -> String {
    let mut command = crate::git_env::git_command(root);
    command.args(["rev-parse", "--git-path", "MERGE_HEAD"]);
    let dir = run_in_resolved_dir(&mut command, root);
    command
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let path = absolute_git_path(&dir, git_path_line(&output.stdout)?);
            std::fs::read_to_string(path).ok()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ResolvedAuditBase, compare_commit};
    use crate::git_fixture::{fixture_git as git, fixture_git_capture as git_capture};

    fn commit(root: &Path, message: &str) -> String {
        git(
            root,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        git_capture(root, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// `main` and `feature` each have one commit after the fork point. The
    /// checkout is on `feature`. Returns the fork point, then both tips.
    fn diverged(root: &Path) -> [String; 3] {
        git(root, &["init", "-b", "main"]);
        let fork = commit(root, "fork point");
        git(root, &["checkout", "-b", "feature"]);
        let feature = commit(root, "feature");
        git(root, &["checkout", "main"]);
        let main = commit(root, "main moves");
        git(root, &["checkout", "feature"]);
        [fork, main, feature]
    }

    #[test]
    fn compare_commit_is_the_merge_base() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let [fork, main, feature] = diverged(root);
        let compare = |git_ref: &str| compare_commit(root, git_ref);

        assert_eq!(compare("main").as_ref(), Some(&fork));
        assert_eq!(compare("HEAD").as_ref(), Some(&feature));
        git(root, &["checkout", "--detach"]);
        assert_eq!(compare("main").as_ref(), Some(&fork), "detached HEAD");

        git(root, &["merge", "--no-ff", "--no-commit", "main"]);
        assert_eq!(compare("main").as_ref(), Some(&main), "pending merge");
        assert_eq!(compare(&fork).as_ref(), Some(&fork), "a fixed commit");
        assert_eq!(compare("HEAD").as_ref(), Some(&feature), "HEAD");
        let nested = root.join("packages/app");
        std::fs::create_dir_all(&nested).expect("nested dir");
        assert_eq!(compare_commit(&nested, "main"), Some(main), "subdirectory");
    }

    #[test]
    fn a_pending_octopus_merge_counts_each_merged_commit() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let [fork, main, _] = diverged(root);
        git(root, &["checkout", "-b", "side", &fork]);
        commit(root, "side");
        git(root, &["checkout", "feature"]);
        git(root, &["merge", "--no-ff", "--no-commit", "side", "main"]);
        assert_eq!(compare_commit(root, "main"), Some(main));
    }

    #[test]
    fn a_pending_merge_counts_only_in_its_own_worktree() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path().join("repo");
        let linked = project.path().join("linked");
        std::fs::create_dir(&root).expect("repo dir");
        let [fork, main, _] = diverged(&root);
        let path = linked.to_str().expect("UTF-8 path");
        git(&root, &["worktree", "add", "-b", "other", path, "feature"]);
        git(&linked, &["merge", "--no-ff", "--no-commit", "main"]);
        assert_eq!(compare_commit(&linked, "main"), Some(main));
        assert_eq!(compare_commit(&root, "main"), Some(fork));
    }

    #[test]
    fn a_history_without_a_merge_base_gives_no_commit() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        diverged(root);
        git(root, &["checkout", "--orphan", "unrelated"]);
        commit(root, "unrelated");
        assert_eq!(compare_commit(root, "main"), None);
        assert_eq!(compare_commit(root, "missing"), None);

        let base = ResolvedAuditBase {
            git_ref: "main".to_owned(),
            description: None,
            inherited_refs: Vec::new(),
            detected: false,
        };
        assert_eq!(base.compare_commit(root), "main");
    }
}
