//! Capture semantic evidence eligibility before report filters alter findings.

use fallow_config::ResolvedConfig;
use fallow_types::results::{
    AnalysisResults, SuppressedSemanticCandidate, SuppressedSemanticGroup,
};

use crate::graph::ModuleGraph;
use crate::plugins::AggregatedPluginResult;

pub(super) fn attach(
    results: &mut AnalysisResults,
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    plugins: Option<&AggregatedPluginResult>,
) {
    results.semantic_reachable_files = graph
        .modules()
        .iter()
        .filter(|module| module.is_reachable())
        .map(|module| module.path.clone())
        .collect();
    if config.type_aware.enabled {
        if !results.test_only_exports.is_empty() {
            results.semantic_test_side_files = crate::test_side::test_side_files(graph, config)
                .into_iter()
                .filter_map(|file| graph.module(file).map(|module| module.path.clone()))
                .collect();
        }
        results.semantic_framework_contracts = plugins.map_or_else(Vec::new, |plugins| {
            plugins.framework_class_member_contracts.clone()
        });
    }
}

/// Attach suppressed refinable candidates for the optional type-aware pass,
/// and populate `semantic_test_side_files` when suppressed `test-only-export`
/// candidates need production-file disambiguation.
pub(super) fn attach_suppressed_candidates(
    results: &mut AnalysisResults,
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    groups: Vec<SuppressedSemanticGroup>,
) {
    if !config.type_aware.enabled || groups.is_empty() {
        return;
    }
    if results.semantic_test_side_files.is_empty()
        && groups.iter().any(|group| {
            group
                .candidates
                .iter()
                .any(|c| matches!(c, SuppressedSemanticCandidate::TestOnlyExport { .. }))
        })
    {
        results.semantic_test_side_files = crate::test_side::test_side_files(graph, config)
            .into_iter()
            .filter_map(|file| graph.module(file).map(|module| module.path.clone()))
            .collect();
    }
    results.suppressed_semantic_groups = groups;
}
