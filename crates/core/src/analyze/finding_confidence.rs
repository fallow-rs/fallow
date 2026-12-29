//! Set `confidence` and `confidence_reasons` on the unused-file, unused-export
//! and unused-type findings.
//!
//! A reason lowers the confidence only. This pass does not remove, filter or
//! reorder a finding, and it does not change its actions or its severity.

use std::path::Path;

use fallow_types::output_dead_code::{ConfidenceReason, FindingConfidence};
use fallow_types::path_util::is_off_graph_consumer_path;
use rustc_hash::FxHashSet;

use crate::extract::ModuleInfo;
use crate::graph::ModuleGraph;
use crate::results::AnalysisResults;

/// Set the confidence of each finding from its path below `root` and from the
/// header fact of its module.
pub(super) fn annotate(
    results: &mut AnalysisResults,
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    root: &Path,
) {
    let generated_headers: FxHashSet<&Path> = modules
        .iter()
        .filter(|module| module.has_generated_header())
        .filter_map(|module| graph.module(module.file_id))
        .map(|node| node.path.as_path())
        .collect();
    let marked = modules
        .iter()
        .filter(|module| {
            module
                .module_flags
                .contains(fallow_types::extract::ModuleFlags::HAS_DO_NOT_EDIT_DIRECTIVE)
        })
        .filter_map(|module| graph.module(module.file_id))
        .map(|node| node.path.clone());
    results.generated_files = fallow_types::results::GeneratedFiles::Headers(std::sync::Arc::new(
        generated_headers
            .iter()
            .map(|path| path.to_path_buf())
            .chain(marked)
            .collect(),
    ));
    let reasons_for = |path: &Path| {
        let relative = path.strip_prefix(root).ok();
        let mut reasons = Vec::new();
        if generated_headers.contains(path)
            || relative.is_some_and(|relative| fallow_extract::is_generated_file(relative, ""))
        {
            reasons.push(ConfidenceReason::GeneratedFile);
        }
        if relative.is_some_and(is_off_graph_consumer_path) {
            reasons.push(ConfidenceReason::OffGraphConsumerDir);
        }
        reasons
    };

    for finding in &mut results.unused_files {
        finding.confidence_reasons = reasons_for(&finding.file.path);
        finding.confidence = FindingConfidence::from_reasons(&finding.confidence_reasons);
    }
    for finding in &mut results.unused_exports {
        finding.confidence_reasons = reasons_for(&finding.export.path);
        finding.confidence = FindingConfidence::from_reasons(&finding.confidence_reasons);
    }
    for finding in &mut results.unused_types {
        finding.confidence_reasons = reasons_for(&finding.export.path);
        finding.confidence = FindingConfidence::from_reasons(&finding.confidence_reasons);
    }
}
