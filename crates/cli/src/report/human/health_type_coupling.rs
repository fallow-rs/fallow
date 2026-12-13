//! The opt-in type-coupling section of the human health report.

use crate::report::colorize::Colorize;

pub(super) fn render_type_coupling(
    lines: &mut Vec<String>,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) {
    let Some(coupling) = type_aware.and_then(|meta| meta.type_coupling.as_ref()) else {
        return;
    };
    lines.push(String::new());
    lines.push("Type coupling".bold().to_string());
    lines.push(format!(
        "  {}",
        crate::report::human_status_line(
            crate::report::semantic_status(coupling.status),
            format_args!("Proof: {} ({:?})", coupling.assertion, coupling.status)
        )
    ));
    if let Some(summary) = &coupling.summary {
        lines.push(format!(
            "  Scope: {}, {}, {} API entry point{}, {} of {} files coupled ({:.1}%), {} edges",
            summary.scope,
            summary.direction,
            summary.api_entry_point_count,
            crate::report::plural(summary.api_entry_point_count),
            summary.distinct_coupled_files,
            summary.project_size,
            summary.coupled_file_pct,
            summary.edge_count
        ));
        lines.push(format!(
            "  Connections: p50 {:.1}, p90 {:.1}; public API depends on: p95 {:.1}, public types used by: p95 {:.1}",
            summary.p50_distinct_connections,
            summary.p90_distinct_connections,
            summary.p95_public_api_depends_on,
            summary.p95_public_types_used_by
        ));
        lines.push(format!(
            "  High coupling: {:.1}%, top concentration: {:.1}%, type cycles: {}",
            summary.high_coupling_pct,
            summary.concentration * 100.0,
            summary.cycle_count
        ));
    }
    for file in coupling.top_contributors.iter().take(10) {
        lines.push(format!(
            "    {}: depends on {}, used by {}",
            file.path.display(),
            file.public_api_depends_on,
            file.public_types_used_by
        ));
    }
    for cycle in coupling.cycles.iter().take(5) {
        lines.push(format!(
            "    Cycle: {}",
            cycle
                .files
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" -> ")
        ));
    }
    for action in &coupling.actions {
        lines.push(format!("  Next: {action}"));
    }
    if let Some(meta) = type_aware {
        lines.extend(crate::report::format_type_aware_blocking_diagnostics(meta));
    }
}
