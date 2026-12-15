//! The ownership section of the review brief.

use std::path::PathBuf;

use rustc_hash::FxHashSet;

use crate::check::CheckResult;
use fallow_engine::module_graph::relative_key_path;

/// Compute the owner-group reach of the change from the CODEOWNERS file.
/// `None` when no CODEOWNERS file is found or the file cannot be read. A
/// configured path that fails prints a warning. Reads no git history, so
/// the section does not depend on the churn walk behind routing.
pub(super) fn compute_ownership(
    check: &CheckResult,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<fallow_output::OwnershipFacts> {
    let root = check.config.root.as_path();
    let codeowners =
        match fallow_engine::programmatic::ownership::load_codeowners(root, &check.config) {
            Ok(codeowners) => codeowners?,
            Err(reason) => {
                tracing::warn!("{reason}. The review brief has no ownership section.");
                return None;
            }
        };
    let mut changed: Vec<String> = changed_files
        .iter()
        .map(|path| relative_key_path(path, root))
        .collect();
    changed.sort_unstable();
    changed.dedup();
    let affected = check
        .impact_closure
        .as_ref()
        .map_or(&[][..], |closure| closure.affected_not_shown.as_slice());
    Some(
        fallow_engine::programmatic::ownership::compute_ownership_facts(
            &codeowners,
            &changed,
            affected,
            check.partition_order.as_ref(),
        ),
    )
}
