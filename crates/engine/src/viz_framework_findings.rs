//! Visualizer findings of framework and component rules.

use super::*;

pub(super) fn build_framework_findings(
    results: &AnalysisResults,
    index: &FileIndex<'_>,
    root: &Path,
) -> VizFindingAnalysis {
    let mut findings = Vec::new();
    let mut count = 0;
    macro_rules! add {
        ($field:ident, $kind:literal, $title:literal) => {
            count += results.$field.len();
            push_findings(&mut findings, $kind, $title, &results.$field, root, index);
        };
    }
    add!(
        invalid_client_exports,
        "invalid-client-export",
        "Invalid client export"
    );
    add!(
        mixed_client_server_barrels,
        "mixed-client-server-barrel",
        "Mixed client/server barrel"
    );
    add!(
        misplaced_directives,
        "misplaced-directive",
        "Misplaced framework directive"
    );
    add!(
        unprovided_injects,
        "unprovided-inject",
        "Injected value is never provided"
    );
    count += push_database_findings(&mut findings, results, index, root);
    add!(
        unrendered_components,
        "unrendered-component",
        "Component is never rendered"
    );
    add!(route_collisions, "route-collision", "Route collision");
    add!(
        dynamic_segment_name_conflicts,
        "dynamic-segment-conflict",
        "Dynamic segment conflict"
    );
    add!(
        unused_component_props,
        "unused-component-prop",
        "Unused component prop"
    );
    add!(
        absent_component_props,
        "absent-component-prop",
        "Optional prop review candidate"
    );
    count += push_caller_review_findings(&mut findings, results, index, root);
    add!(
        unused_component_emits,
        "unused-component-emit",
        "Unused component event"
    );
    add!(
        unused_component_inputs,
        "unused-component-input",
        "Unused component input"
    );
    add!(
        unused_component_outputs,
        "unused-component-output",
        "Unused component output"
    );
    add!(
        unused_svelte_events,
        "unused-svelte-event",
        "Unused Svelte event"
    );
    count += push_effect_findings(&mut findings, results, index, root);
    add!(
        unused_server_actions,
        "unused-server-action",
        "Unused server action"
    );
    add!(
        unused_load_data_keys,
        "unused-load-data-key",
        "Unused load-data key"
    );
    count += push_component_structure_findings(&mut findings, results, index, root);
    let mut analysis = analysis_from_records(findings, count, count, "findings");
    if results.unused_load_data_keys_global_abstain {
        analysis.availability.reason = Some(
            "Load-data-key analysis abstained because whole-object page data usage was detected"
                .to_string(),
        );
    }
    analysis
}

/// Appends the component structure findings and returns their count.
fn push_component_structure_findings(
    findings: &mut Vec<VizFinding>,
    results: &AnalysisResults,
    index: &FileIndex<'_>,
    root: &Path,
) -> usize {
    macro_rules! add {
        ($field:ident, $kind:literal, $title:literal) => {
            push_findings(findings, $kind, $title, &results.$field, root, index);
        };
    }
    add!(prop_drilling_chains, "prop-drilling", "Prop-drilling chain");
    add!(thin_wrappers, "thin-wrapper", "Thin component wrapper");
    add!(
        duplicate_prop_shapes,
        "duplicate-prop-shape",
        "Duplicate prop shape"
    );
    results.prop_drilling_chains.len()
        + results.thin_wrappers.len()
        + results.duplicate_prop_shapes.len()
}

/// Appends the findings about database writes and returns their count.
fn push_database_findings(
    findings: &mut Vec<VizFinding>,
    results: &AnalysisResults,
    index: &FileIndex<'_>,
    root: &Path,
) -> usize {
    macro_rules! add {
        ($field:ident, $kind:literal, $title:literal) => {
            push_findings(findings, $kind, $title, &results.$field, root, index);
        };
    }
    add!(
        writes_outside_transaction,
        "write-outside-transaction",
        "Write runs outside its transaction"
    );
    add!(
        missing_unique_constraints,
        "missing-unique-constraint",
        "Missing unique constraint"
    );
    results.writes_outside_transaction.len() + results.missing_unique_constraints.len()
}

/// Appends the findings about function callers and returns their count.
fn push_caller_review_findings(
    findings: &mut Vec<VizFinding>,
    results: &AnalysisResults,
    index: &FileIndex<'_>,
    root: &Path,
) -> usize {
    macro_rules! add {
        ($field:ident, $kind:literal, $title:literal) => {
            push_findings(findings, $kind, $title, &results.$field, root, index);
        };
    }
    add!(
        constant_parameters,
        "constant-parameter",
        "Constant parameter review candidate"
    );
    add!(
        unused_return_keys,
        "unused-return-key",
        "Unused return key review candidate"
    );
    add!(
        unused_argument_keys,
        "unused-argument-key",
        "Unused argument key review candidate"
    );
    add!(
        absent_component_slots,
        "absent-component-slot",
        "Absent component slot review candidate"
    );
    add!(
        absent_component_listeners,
        "absent-component-listener",
        "Absent component listener review candidate"
    );
    results.constant_parameters.len()
        + results.unused_return_keys.len()
        + results.unused_argument_keys.len()
        + results.absent_component_slots.len()
        + results.absent_component_listeners.len()
}
