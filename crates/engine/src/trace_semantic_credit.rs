//! Checker-backed use credit for an export trace (issue #5690).

use std::path::Path;

use fallow_types::trace::ExportTrace;
use rustc_hash::FxHashSet;

use super::trace_impl::ModulePathLookup;
use crate::graph::ModuleGraph;

/// Credit an export that the module graph cannot see a use of, when the
/// checker found a read of it in a reachable file (issue #5690).
///
/// The unused-export scan drops such an export through the same evidence, so
/// the trace must not call it unused. A re-export declaration is not a read.
/// Call this after
/// [`reconcile_semantic_trace_reachability`](super::trace_impl::reconcile_semantic_trace_reachability).
pub fn credit_semantic_export_use(graph: &ModuleGraph, root: &Path, trace: &mut ExportTrace) {
    if trace.is_used || !trace.file_reachable || trace.star_export_ambiguity.is_some() {
        return;
    }
    let Some(semantic) = &trace.semantic else {
        return;
    };
    if semantic.assertion != "references-found" {
        return;
    }
    let lookup = ModulePathLookup::new(graph, root);
    let reading_files: FxHashSet<&Path> = semantic
        .references
        .iter()
        .filter(|reference| !reference.role.contains("re-export"))
        .filter(|reference| {
            lookup
                .matching(&reference.path.to_string_lossy())
                .iter()
                .any(|&index| graph.modules()[index].is_reachable())
        })
        .map(|reference| reference.path.as_path())
        .collect();
    if reading_files.is_empty() {
        return;
    }
    trace.is_used = true;
    trace.reachability_caveats.clear();
    trace.unread_sources.clear();
    trace.kept_by_tag = None;
    trace.kept_by_signature = None;
    trace.reason = format!(
        "Type-aware analysis found a use in {} reachable file(s). The module graph has no import \
         of the export",
        reading_files.len()
    );
}
