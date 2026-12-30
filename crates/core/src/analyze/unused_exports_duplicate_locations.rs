//! The locations that one `duplicate-export` group reports.

use rustc_hash::FxHashSet;

use super::{AliasedStarImports, ExportEntry, partition_by_common_importer};
use crate::analyze::{LineOffsetsMap, byte_offset_to_line_col};
use crate::graph::ModuleGraph;
use crate::results::DuplicateLocation;
use crate::suppress::{Rule, SuppressionContext};

/// What each export name of one run shares to find its origins and turn them
/// into its locations.
pub(super) struct DuplicateReport<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'a>,
    pub(super) suppressions: &'a SuppressionContext<'a>,
    pub(super) aliased_star_imports: AliasedStarImports<'a>,
}

/// The locations that the independent origins of one export name report. A
/// next-line comment removes its location. The comment counts as used only when
/// the group reports that location, so a comment that hides nothing is stale.
pub(super) fn reported_duplicate_locations(
    entries: Vec<ExportEntry>,
    export_name: &str,
    report: &DuplicateReport<'_>,
) -> Vec<DuplicateLocation> {
    let location = |entry: &ExportEntry| {
        let (line, col) =
            byte_offset_to_line_col(report.line_offsets_by_file, entry.file_id, entry.span_start);
        DuplicateLocation {
            path: entry.path.clone(),
            line,
            col,
        }
    };

    let reported = duplicate_entry_indices(&entries, export_name, report.graph);
    // Ask about each reported location, so that no comment on one is stale.
    let hidden: FxHashSet<usize> = reported
        .iter()
        .copied()
        .filter(|&i| {
            let line = location(&entries[i]).line;
            report
                .suppressions
                .is_suppressed(entries[i].file_id, line, Rule::DuplicateExport)
        })
        .collect();
    if hidden.is_empty() {
        return reported.iter().map(|&i| location(&entries[i])).collect();
    }

    // Group the rest again: a hidden location can be the only connection
    // between two others.
    let kept: Vec<ExportEntry> = entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, entry)| (!hidden.contains(&i)).then_some(entry))
        .collect();
    duplicate_entry_indices(&kept, export_name, report.graph)
        .into_iter()
        .map(|i| location(&kept[i]))
        .collect()
}

/// Partition `entries` into connected components, where two entries are
/// connected when they share a common importer, and give the entries of each
/// component that holds a duplicate. This prevents a cross-package member (e.g.
/// a backend `class Label` that no frontend module imports) from inflating the
/// value count and defeating the value+type self-suppression check that applies
/// only to the frontend component.
fn duplicate_entry_indices(
    entries: &[ExportEntry],
    export_name: &str,
    graph: &ModuleGraph,
) -> Vec<usize> {
    partition_by_common_importer(entries, export_name, graph)
        .into_iter()
        .filter(|component| is_duplicate_component(component, entries))
        .flatten()
        .collect()
}

/// Whether one importer-connected component holds a duplicate. An unrelated
/// singleton does not, and neither does the TypeScript value+type self-pair (a
/// runtime value re-declared alongside its type alias).
fn is_duplicate_component(component: &[usize], entries: &[ExportEntry]) -> bool {
    if component.len() <= 1 {
        return false;
    }
    let type_count = component
        .iter()
        .filter(|&&i| entries[i].is_type_only)
        .count();
    !(component.len() == 2 && type_count == 1)
}
