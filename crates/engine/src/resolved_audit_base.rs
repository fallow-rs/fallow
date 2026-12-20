//! The base ref that an audit compares with, and its shallow clone rule.

use std::path::Path;

use crate::repo_refs::run_git;

/// Resolved base ref for changed-code audit.
#[derive(Debug, Clone)]
pub struct ResolvedAuditBase {
    /// Git ref or SHA used for comparison.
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
