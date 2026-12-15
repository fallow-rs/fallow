//! Scope semantic checks to the suppression inventory.

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::results::{ActiveSuppression, AnalysisResults};
use std::path::Path;

/// Retain the suppressed candidates that need a semantic check.
pub fn scope_suppressed_candidates(
    config: &ResolvedConfig,
    results: &mut AnalysisResults,
    active: &[ActiveSuppression],
) {
    let scoped_markers: rustc_hash::FxHashSet<(&Path, u32)> = active
        .iter()
        .map(|s| (s.path.as_path(), s.comment_line))
        .collect();
    results.suppressed_semantic_groups.retain(|group| {
        scoped_markers.contains(&(group.stale_entry.path.as_path(), group.stale_entry.line))
            && config
                .resolve_rules_for_path(&group.stale_entry.path)
                .stale_suppressions
                != Severity::Off
    });
    if results.suppressed_semantic_groups.is_empty() {
        return;
    }
    // `fallow suppressions` reports only the suppression inventory, so drop
    // unsuppressed candidates before refinement to dedicate the full query
    // budget to scoped suppressed markers.
    results.unused_class_members.clear();
    results.unused_exports.clear();
    results.unused_types.clear();
    results.test_only_exports.clear();
}

/// List the kinds of suppressed candidates that the semantic check did not verify.
#[must_use]
pub fn unchecked_kinds(results: &AnalysisResults) -> Vec<String> {
    let mut unchecked: Vec<String> = results
        .suppressed_semantic_groups
        .iter()
        .flat_map(|group| {
            group
                .candidates
                .iter()
                .map(|c| c.finding_kind_kebab().to_owned())
        })
        .collect();
    unchecked.sort_unstable();
    unchecked.dedup();
    unchecked
}
