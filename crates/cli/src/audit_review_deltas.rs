pub use fallow_api::review_deltas::*;

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::check::CheckResult;

/// Compute the exports-aware public-export key set from a check result's retained
/// graph. Returns an empty set when the graph was not retained (off the brief
/// path) so non-brief base snapshots stay cheap. Reuses the check session's
/// workspaces so the exports-aware entry resolution (R4) does not rescan.
pub(super) fn public_api_keys_from_check(
    check: Option<&CheckResult>,
    root: &Path,
) -> FxHashSet<String> {
    let Some(check) = check else {
        return FxHashSet::default();
    };
    let Some(graph) = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())
    else {
        return FxHashSet::default();
    };
    public_export_keys_for(graph, &check.config, &check.workspaces, root)
}

/// Compute the workspace consumers of each public export from a check
/// result's retained graph. Empty when the graph was not retained.
pub(super) fn public_api_consumers_from_check(
    check: &CheckResult,
    root: &Path,
) -> FxHashMap<String, Vec<String>> {
    check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())
        .map(|graph| public_export_consumers_for(graph, &check.config, &check.workspaces, root))
        .unwrap_or_default()
}
