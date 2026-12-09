pub use fallow_api::review_deltas::*;

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit_brief::ReviewDeltas;
use crate::check::CheckResult;

/// The review deltas of the head check against the base snapshot, when both
/// exist.
pub(super) fn compute_review_deltas(
    check: Option<&CheckResult>,
    base_snapshot: Option<&fallow_api::audit_run::AuditKeySnapshot>,
) -> Option<ReviewDeltas> {
    check.zip(base_snapshot).map(|(check, base)| {
        let head_public_api = check.public_api_keys.clone().unwrap_or_default();
        build_review_deltas(
            &boundary_edge_keys(&check.results.boundary_violations),
            &cycle_keys(&check.results.circular_dependencies, &check.config.root),
            &head_public_api,
            check.public_api_signatures.complete(),
            base,
        )
    })
}

/// Build the deltas from head sets vs the base snapshot, sorted for
/// determinism. An addition compares against every base, a removal against
/// the keys that every base exposes. A signature change compares the head
/// fingerprints with those of every base.
#[must_use]
fn build_review_deltas(
    head_boundary: &FxHashSet<String>,
    head_cycles: &FxHashSet<String>,
    head_public_api: &FxHashSet<String>,
    head_signatures: Option<&FxHashMap<String, String>>,
    base: &fallow_api::audit_run::AuditKeySnapshot,
) -> ReviewDeltas {
    ReviewDeltas {
        boundary_introduced: introduced_keys(head_boundary, &base.boundary_edges),
        cycle_introduced: introduced_keys(head_cycles, &base.cycles),
        public_api_added: introduced_keys(head_public_api, &base.public_api),
        public_api_removed: public_api_removals(
            head_public_api,
            base.public_api_removal_base(),
            &base.public_api_consumers,
        ),
        public_api_changed: public_api_signature_changes(
            head_signatures,
            base.public_api_signature_bases().as_deref(),
        ),
        dependency_added: Vec::new(),
        dependency_major_bumped: Vec::new(),
        workspace_dependency_added: Vec::new(),
        workspace_package_added: Vec::new(),
    }
}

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

/// Aggregate per-(changed, consumer) coordination gaps into ONE contract anchor
/// per changed file (R1 batch-consolidate), with the distinct-consumer count as
/// the blast and the union of consumed symbols as the contract. Sorted by changed
/// file for deterministic output.
pub(super) fn aggregate_coordination_gaps(
    gaps: &[fallow_engine::module_graph::CoordinationGapPaths],
) -> Vec<crate::audit_decision_surface::CoordinationAnchor> {
    use crate::audit_decision_surface::CoordinationAnchor;
    let mut by_file: FxHashMap<String, (u64, FxHashSet<String>)> = FxHashMap::default();
    for gap in gaps {
        let entry = by_file
            .entry(gap.changed_file.clone())
            .or_insert_with(|| (0, FxHashSet::default()));
        entry.0 += 1;
        for symbol in &gap.consumed_symbols {
            entry.1.insert(symbol.clone());
        }
    }
    let mut anchors: Vec<CoordinationAnchor> = by_file
        .into_iter()
        .map(|(changed_file, (consumer_count, symbols))| {
            let mut consumed_symbols: Vec<String> = symbols.into_iter().collect();
            consumed_symbols.sort_unstable();
            CoordinationAnchor {
                changed_file,
                consumed_symbols,
                consumer_count,
                line: 0,
            }
        })
        .collect();
    anchors.sort_by(|a, b| a.changed_file.cmp(&b.changed_file));
    anchors
}

/// The 1-based declaration line of the first of `symbols` that `rel`
/// exports, else of its first export. `0` when the file has no recorded export.
pub(super) fn resolve_export_line(
    export_lines: Option<&FxHashMap<String, Vec<(String, u32)>>>,
    rel: &str,
    symbols: &[String],
) -> u32 {
    let Some(exports) = export_lines.and_then(|map| map.get(rel)) else {
        return 0;
    };
    exports
        .iter()
        .find(|(name, _)| symbols.iter().any(|s| name == s))
        .or_else(|| exports.first())
        .map_or(0, |(_, line)| *line)
}
