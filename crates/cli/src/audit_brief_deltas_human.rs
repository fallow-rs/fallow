//! The human lines of the diff-aware deltas of the review brief.

use super::ReviewDeltas;
use crate::report::sink::etextln;

/// Print the diff-aware deltas (6.A): boundary/cycle introduced and the
/// exports-aware public-API surface delta (batch-consolidated per R1). Caller
/// has already gated on `!quiet`.
pub(super) fn print_deltas_human(deltas: &ReviewDeltas) {
    for edge in &deltas.boundary_introduced {
        etextln!("  new boundary edge: {edge} (not present at base)");
    }
    for cycle in &deltas.cycle_introduced {
        etextln!("  new circular dependency: {cycle} (not present at base)");
    }
    if !deltas.public_api_added.is_empty() {
        errln!(
            "  public API surface widened by {} export{} (exports-aware)",
            deltas.public_api_added.len(),
            crate::report::plural(deltas.public_api_added.len()),
        );
    }
    if !deltas.public_api_removed.is_empty() {
        errln!(
            "  public API surface narrowed by {} export{} (exports-aware, breaking for external consumers)",
            deltas.public_api_removed.len(),
            crate::report::plural(deltas.public_api_removed.len()),
        );
        for removal in &deltas.public_api_removed {
            if removal.consumers.is_empty() {
                etextln!("    removed {}", removal.export);
            } else {
                etextln!(
                    "    removed {} (imported at base by {})",
                    removal.export,
                    removal.consumers.join(", ")
                );
            }
        }
    }
    if !deltas.public_api_changed.is_empty() {
        errln!(
            "  public API signatures changed: {} export{} (type-aware, review each)",
            deltas.public_api_changed.len(),
            crate::report::plural(deltas.public_api_changed.len()),
        );
        for key in &deltas.public_api_changed {
            etextln!("    changed {key}");
        }
    }
    if let Some(coverage) = &deltas.public_api_signature_coverage {
        for line in signature_coverage_lines(coverage) {
            etextln!("{line}");
        }
    }
    if let Some(contracts) = &deltas.contract_deltas {
        print_contract_deltas_human(contracts);
    }
    for line in crate::audit::manifest_deltas::workspace_change_lines(
        &deltas.workspace_package_added,
        &deltas.workspace_dependency_added,
    ) {
        etextln!("{line}");
    }
    if !deltas.dependency_added.is_empty() {
        etextln!(
            "  new third-party dependenc{}: {}",
            if deltas.dependency_added.len() == 1 {
                "y"
            } else {
                "ies"
            },
            crate::audit::manifest_deltas::dependency_key_names(&deltas.dependency_added)
        );
    }
    if !deltas.dependency_major_bumped.is_empty() {
        etextln!(
            "  major version bump{}: {}",
            crate::report::plural(deltas.dependency_major_bumped.len()),
            crate::audit::manifest_deltas::dependency_key_names(&deltas.dependency_major_bumped)
        );
    }
}

/// The most `skipped` lines of the signature coverage block.
const MAX_SKIPPED_LINES: usize = 10;

/// The human lines of the entry points that the signature comparison skipped.
/// Empty when no entry point is skipped. A `skipped` line names an entry point
/// that the change touches, at most [`MAX_SKIPPED_LINES`] of them. One count
/// line holds the rest, so a fixed gap does not repeat in each brief.
pub fn print_contract_deltas_human(contracts: &fallow_output::ContractDeltas) {
    if !contracts.changed.is_empty() {
        errln!(
            "  export contracts changed: {} export{}",
            contracts.changed.len(),
            crate::report::plural(contracts.changed.len()),
        );
        for item in contracts.changed.iter().take(10) {
            etextln!(
                "    changed {}::{} ({} consumer{})",
                item.file,
                item.export_name,
                item.consumer_count,
                crate::report::plural(item.consumer_count),
            );
        }
    }
    if !contracts.incomplete.is_empty() {
        errln!(
            "  export contracts incomplete: {} export{} (see --format json)",
            contracts.incomplete.len(),
            crate::report::plural(contracts.incomplete.len()),
        );
    }
}

pub fn signature_coverage_lines(
    coverage: &fallow_output::PublicApiSignatureCoverage,
) -> Vec<String> {
    let skipped = &coverage.entry_points_skipped;
    if skipped.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!(
        "  public API signatures not compared: {} entry point{} (type-aware)",
        skipped.len(),
        crate::report::plural(skipped.len()),
    )];
    let named = skipped
        .iter()
        .filter(|entry| entry.touched)
        .take(MAX_SKIPPED_LINES)
        .collect::<Vec<_>>();
    for entry in &named {
        lines.push(format!(
            "    skipped {} ({})",
            entry.entry_point,
            skipped_reason_text(entry)
        ));
    }
    let rest = skipped.len() - named.len();
    if rest > 0 {
        let touched_rest = skipped.iter().filter(|entry| entry.touched).count() - named.len();
        let more = if named.is_empty() { "" } else { " more" };
        let qualifier = if touched_rest == 0 {
            " that this change does not touch"
        } else {
            ""
        };
        lines.push(format!("    {rest}{more}{qualifier} (see --format json)"));
    }
    lines
}

/// The text of the reasons of one skipped entry point. When only one side
/// has a gap, the text ends with `, base only` or `, head only`.
fn skipped_reason_text(entry: &fallow_output::SkippedSignatureEntryPoint) -> String {
    let project = entry.project.as_deref();
    match (entry.base.as_deref(), entry.head.as_deref()) {
        (Some(base), Some(head)) if base == head => reason_text(head, project),
        (Some(base), Some(head)) => format!(
            "head: {}, base: {}",
            reason_text(head, project),
            reason_text(base, project)
        ),
        (Some(base), None) => format!("{}, base only", reason_text(base, project)),
        (None, Some(head)) => format!("{}, head only", reason_text(head, project)),
        (None, None) => "no reason".to_string(),
    }
}

fn reason_text(reason: &str, project: Option<&str>) -> String {
    match reason {
        "unknown-entry-point" => "in no TypeScript project".to_string(),
        "declaration-file" => "declaration file".to_string(),
        "wildcard-subpath" => "wildcard subpath".to_string(),
        "blocking-diagnostics" => project.map_or_else(
            || "blocking diagnostics".to_string(),
            |project| format!("{project} has blocking diagnostics"),
        ),
        "evidence-limit" => "too many exports for one query".to_string(),
        "signatures-unavailable" => "no signature data".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::signature_coverage_lines;
    use fallow_output::{PublicApiSignatureCoverage, SkippedSignatureEntryPoint};

    fn skipped(
        entry_point: &str,
        base: Option<&str>,
        head: Option<&str>,
        project: Option<&str>,
        touched: bool,
    ) -> SkippedSignatureEntryPoint {
        SkippedSignatureEntryPoint {
            entry_point: entry_point.to_string(),
            base: base.map(str::to_string),
            head: head.map(str::to_string),
            project: project.map(str::to_string),
            touched,
        }
    }

    #[test]
    fn signature_coverage_lines_caps_touched_rows_and_formats_side_qualifiers() {
        let mut entries = vec![
            skipped(
                "packages/a/src/index.ts",
                None,
                Some("blocking-diagnostics"),
                Some("packages/a/tsconfig.json"),
                true,
            ),
            skipped(
                "packages/b/src/index.ts",
                Some("evidence-limit"),
                None,
                None,
                true,
            ),
            skipped(
                "packages/c/src/index.ts",
                Some("signatures-unavailable"),
                Some("unknown-entry-point"),
                None,
                true,
            ),
        ];
        for index in 3..12 {
            entries.push(skipped(
                &format!("packages/p{index:02}/src/index.ts"),
                Some("declaration-file"),
                Some("declaration-file"),
                None,
                true,
            ));
        }
        let lines = signature_coverage_lines(&PublicApiSignatureCoverage {
            entry_points_compared: Vec::new(),
            entry_points_skipped: entries,
            entry_points_out_of_scope: Vec::new(),
        });

        assert_eq!(
            lines[0],
            "  public API signatures not compared: 12 entry points (type-aware)"
        );
        assert_eq!(
            lines[1],
            "    skipped packages/a/src/index.ts (packages/a/tsconfig.json has blocking diagnostics, head only)"
        );
        assert_eq!(
            lines[2],
            "    skipped packages/b/src/index.ts (too many exports for one query, base only)"
        );
        assert_eq!(
            lines[3],
            "    skipped packages/c/src/index.ts (head: in no TypeScript project, base: no signature data)"
        );
        assert_eq!(lines.len(), 12);
        assert_eq!(lines[11], "    2 more (see --format json)");
    }
}
