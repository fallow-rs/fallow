//! Human `--summary` table rendering for dead-code and architecture results.

use std::time::Duration;

use crate::report::colorize::Colorize;
use crate::report::sink::outln;
use crate::report::{ArchitectureLayout, Level, plural, severity_to_level};
use fallow_config::RulesConfig;
use fallow_types::output_dead_code::{ReachabilityCaveat, caveat_labels};
use fallow_types::results::AnalysisResults;

use super::{clean_status_line, members, policy_violations_level};

/// The layout of a `--summary` table.
#[derive(Clone, Copy)]
pub(in crate::report) struct SummaryStyle<'a> {
    /// The bold heading above the rows, or `None` for no heading.
    pub(in crate::report) heading: Option<&'a str>,
    /// `Split` puts the architecture rows under their own label.
    pub(in crate::report) layout: ArchitectureLayout,
}

/// The gate result that picks the final status line of a run.
#[derive(Clone, Copy)]
pub(in crate::report) struct RunStatus {
    /// Whether a gate of this run fails it.
    pub(in crate::report) run_fails: bool,
    /// Files an armed `parse-error` gate failed on; see [`clean_status_line`].
    pub(in crate::report) failed_parse_files: usize,
}

/// Print a concise summary showing only category counts, no individual items.
pub(in crate::report) fn print_check_summary(
    results: &AnalysisResults,
    rules: &RulesConfig,
    elapsed: Duration,
    quiet: bool,
    style: SummaryStyle<'_>,
    status: RunStatus,
) {
    let SummaryStyle { heading, layout } = style;
    let RunStatus {
        run_fails,
        failed_parse_files,
    } = status;
    let total = results.total_findings();
    if total == 0 {
        if !quiet {
            errln!("{}", clean_status_line(elapsed, failed_parse_files));
        }
        return;
    }

    if let Some(heading) = heading {
        print_check_summary_heading(heading);
    }

    if layout == ArchitectureLayout::Split {
        let (dead_code, architecture) = split_summary_categories(results, rules);
        print_check_summary_rows(&dead_code);
        let has_dead_code_rows = dead_code.iter().any(|(_, count, _)| *count > 0);
        print_architecture_summary_rows(&architecture, has_dead_code_rows);
    } else {
        print_check_summary_rows(&check_summary_categories(results, rules));
    }
    print_check_summary_total(total);
    print_check_summary_caveat_note(results);

    if !quiet {
        print_check_summary_status(total, elapsed, run_fails);
    }
}

/// Count the caveated findings across every array the analysis pass stamps,
/// and collect which caveats occur, for the `--summary` footnote.
///
/// `--summary` prints category counts with no per-finding lines to hang a
/// suffix on, so the run-level fact is stated once instead. Everything else is
/// counted per finding, so this is too: "3 of these" is checkable against the
/// full report, where "some" would not be.
fn summary_caveat_rollup(results: &AnalysisResults) -> (usize, Vec<ReachabilityCaveat>) {
    let per_finding: Vec<&[ReachabilityCaveat]> = results
        .unused_files
        .iter()
        .map(|f| f.reachability_caveats.as_slice())
        .chain(
            results
                .unused_exports
                .iter()
                .map(|e| e.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_types
                .iter()
                .map(|e| e.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_enum_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_class_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_store_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_namespace_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_protected_class_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_frozen_object_members
                .iter()
                .map(|m| m.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_dependencies
                .iter()
                .map(|d| d.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|d| d.reachability_caveats.as_slice()),
        )
        .chain(
            results
                .unused_optional_dependencies
                .iter()
                .map(|d| d.reachability_caveats.as_slice()),
        )
        .filter(|caveats| !caveats.is_empty())
        .collect();
    let mut present: Vec<ReachabilityCaveat> =
        per_finding.iter().flat_map(|c| c.iter().copied()).collect();
    present.sort_unstable();
    present.dedup();
    (per_finding.len(), present)
}

/// State the caveat once under the `--summary` totals.
///
/// A CI job that captures `--summary` stdout is a surface that reports a
/// finding without ever printing the finding, so without this the caveat the
/// full report carries is dropped on the floor. Silent when nothing degraded,
/// which keeps a clean run's summary byte-identical.
fn print_check_summary_caveat_note(results: &AnalysisResults) {
    let Some(note) = check_summary_caveat_note(results) else {
        return;
    };
    outln!();
    outln!("  {}", note.dimmed());
}

/// The note's text, split out so it can be asserted without capturing the
/// process-global report sink.
pub(super) fn check_summary_caveat_note(results: &AnalysisResults) -> Option<String> {
    let (caveated, present) = summary_caveat_rollup(results);
    if caveated == 0 {
        return None;
    }
    let labels = caveat_labels(&present)?;
    Some(format!("({caveated} of these carry a caveat: {labels})"))
}

fn print_check_summary_heading(heading: &str) {
    outln!("{}", heading.bold());
    outln!();
}

pub(super) fn check_summary_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    let mut categories = check_summary_core_categories(results, rules);
    categories.extend(check_summary_dependency_categories(results, rules));
    categories.extend(check_summary_catalog_and_override_categories(
        results, rules,
    ));
    categories.extend(check_summary_architecture_categories(results, rules));
    categories.extend(check_summary_framework_correctness_categories(
        results, rules,
    ));
    categories.extend(check_summary_framework_categories(results, rules));
    categories.extend(check_summary_component_health_categories(results));
    categories.extend(check_summary_suppression_categories(results, rules));
    categories
}

fn check_summary_core_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    let mut categories = check_summary_unused_export_categories(results, rules);
    categories.extend(check_summary_member_categories(results, rules));
    categories
}

fn check_summary_unused_export_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Unused files",
            results.unused_files.len(),
            severity_to_level(rules.unused_files),
        ),
        (
            "Unused exports",
            results.unused_exports.len(),
            severity_to_level(rules.unused_exports),
        ),
        (
            "Unused types",
            results.unused_types.len(),
            severity_to_level(rules.unused_types),
        ),
        (
            "Private type leaks",
            results.private_type_leaks.len(),
            severity_to_level(rules.private_type_leaks),
        ),
        (
            "Deprecated exports in use",
            results.deprecated_exports_in_use.len(),
            severity_to_level(rules.deprecated_exports_in_use),
        ),
        (
            "Unused dependencies",
            results.unused_dependencies.len(),
            severity_to_level(rules.unused_dependencies),
        ),
        (
            "Unused dev dependencies",
            results.unused_dev_dependencies.len(),
            severity_to_level(rules.unused_dev_dependencies),
        ),
        (
            "Unused optional dependencies",
            results.unused_optional_dependencies.len(),
            severity_to_level(rules.unused_optional_dependencies),
        ),
    ]
}

fn check_summary_member_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    members::check_summary_member_categories(results, rules)
}

fn check_summary_dependency_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Unlisted dependencies",
            results.unlisted_dependencies.len(),
            severity_to_level(rules.unlisted_dependencies),
        ),
        (
            "Unlisted binaries",
            results.unlisted_binaries.len(),
            severity_to_level(rules.unlisted_binaries),
        ),
        (
            "Duplicate exports",
            results.duplicate_exports.len(),
            severity_to_level(rules.duplicate_exports),
        ),
        (
            "Duplicate export aliases",
            results.duplicate_export_aliases.len(),
            severity_to_level(rules.duplicate_export_aliases),
        ),
        (
            "Type-only dependencies",
            results.type_only_dependencies.len(),
            severity_to_level(rules.type_only_dependencies),
        ),
        (
            "Test-only dependencies",
            results.test_only_dependencies.len(),
            severity_to_level(rules.test_only_dependencies),
        ),
        (
            "Dev dependencies in production",
            results.dev_dependencies_in_production.len(),
            severity_to_level(rules.dev_dependencies_in_production),
        ),
    ]
}

fn check_summary_catalog_and_override_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Unused catalog entries",
            results.unused_catalog_entries.len(),
            severity_to_level(rules.unused_catalog_entries),
        ),
        (
            "Empty catalog groups",
            results.empty_catalog_groups.len(),
            severity_to_level(rules.empty_catalog_groups),
        ),
        (
            "Unresolved catalog references",
            results.unresolved_catalog_references.len(),
            severity_to_level(rules.unresolved_catalog_references),
        ),
        (
            "Unused dependency overrides",
            results.unused_dependency_overrides.len(),
            severity_to_level(rules.unused_dependency_overrides),
        ),
        (
            "Misconfigured dependency overrides",
            results.misconfigured_dependency_overrides.len(),
            severity_to_level(rules.misconfigured_dependency_overrides),
        ),
    ]
}

fn check_summary_architecture_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Circular dependencies",
            results.circular_dependencies.len(),
            severity_to_level(rules.circular_dependencies),
        ),
        (
            "Re-export cycles",
            results.re_export_cycles.len(),
            severity_to_level(rules.re_export_cycle),
        ),
        (
            "Package cycles",
            results.package_cycles.len(),
            severity_to_level(rules.package_cycle),
        ),
        (
            "Boundary violations",
            results.boundary_violations.len(),
            severity_to_level(rules.boundary_violation),
        ),
        (
            "Boundary coverage",
            results.boundary_coverage_violations.len(),
            severity_to_level(rules.boundary_coverage),
        ),
        (
            "Boundary calls",
            results.boundary_call_violations.len(),
            severity_to_level(rules.boundary_call_violation),
        ),
        (
            "Policy violations",
            results.policy_violations.len(),
            policy_violations_level(&results.policy_violations),
        ),
    ]
}

fn check_summary_framework_correctness_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Invalid client exports",
            results.invalid_client_exports.len(),
            severity_to_level(rules.invalid_client_export),
        ),
        (
            "Mixed client/server barrels",
            results.mixed_client_server_barrels.len(),
            severity_to_level(rules.mixed_client_server_barrel),
        ),
        (
            "Misplaced directives",
            results.misplaced_directives.len(),
            severity_to_level(rules.misplaced_directive),
        ),
        (
            "Route collisions",
            results.route_collisions.len(),
            severity_to_level(rules.route_collision),
        ),
        (
            "Dynamic segment conflicts",
            results.dynamic_segment_name_conflicts.len(),
            severity_to_level(rules.dynamic_segment_name_conflict),
        ),
    ]
}

fn check_summary_framework_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Unprovided injects",
            results.unprovided_injects.len(),
            severity_to_level(rules.unprovided_injects),
        ),
        (
            "Unrendered components",
            results.unrendered_components.len(),
            severity_to_level(rules.unrendered_components),
        ),
        (
            "Unused component props",
            results.unused_component_props.len(),
            severity_to_level(rules.unused_component_props),
        ),
        (
            "Absent optional component props",
            results.absent_component_props.len(),
            severity_to_level(rules.absent_component_props),
        ),
        (
            "Constant parameters",
            results.constant_parameters.len(),
            severity_to_level(rules.constant_parameters),
        ),
        (
            "Unused return keys",
            results.unused_return_keys.len(),
            severity_to_level(rules.unused_return_keys),
        ),
        (
            "Unused argument keys",
            results.unused_argument_keys.len(),
            severity_to_level(rules.unused_argument_keys),
        ),
        (
            "Absent component slots",
            results.absent_component_slots.len(),
            severity_to_level(rules.absent_component_slots),
        ),
        (
            "Absent component listeners",
            results.absent_component_listeners.len(),
            severity_to_level(rules.absent_component_listeners),
        ),
        (
            "Unused component emits",
            results.unused_component_emits.len(),
            severity_to_level(rules.unused_component_emits),
        ),
        (
            "Unused component inputs",
            results.unused_component_inputs.len(),
            severity_to_level(rules.unused_component_inputs),
        ),
        (
            "Unused component outputs",
            results.unused_component_outputs.len(),
            severity_to_level(rules.unused_component_outputs),
        ),
        (
            "Unused Svelte events",
            results.unused_svelte_events.len(),
            severity_to_level(rules.unused_svelte_events),
        ),
        (
            "Unused Effect layers",
            results.unused_effect_layers.len(),
            severity_to_level(rules.unused_effect_layers),
        ),
        (
            "Unused tagged errors",
            results.unused_tagged_errors.len(),
            severity_to_level(rules.unused_tagged_errors),
        ),
        (
            "Unproduced catch tags",
            results.unproduced_catch_tags.len(),
            severity_to_level(rules.unproduced_catch_tags),
        ),
        (
            "Unused server actions",
            results.unused_server_actions.len(),
            severity_to_level(rules.unused_server_actions),
        ),
        (
            "Unused load data keys",
            results.unused_load_data_keys.len(),
            severity_to_level(rules.unused_load_data_keys),
        ),
    ]
}

/// Component health rows counted in `AnalysisResults::total_findings`.
/// Advisory entries stay out so the displayed rows match `Total`.
fn check_summary_component_health_categories(
    results: &AnalysisResults,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Prop drilling",
            results.enforced_prop_drilling_count(),
            Level::Error,
        ),
        (
            "Thin wrappers",
            results.enforced_thin_wrapper_count(),
            Level::Error,
        ),
        (
            "Duplicate prop shapes",
            results.enforced_duplicate_prop_shape_count(),
            Level::Error,
        ),
    ]
}

fn check_summary_suppression_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Stale suppressions",
            results
                .stale_suppressions
                .iter()
                .filter(|s| !s.missing_reason)
                .count(),
            severity_to_level(rules.stale_suppressions),
        ),
        (
            "Missing suppression reasons",
            results
                .stale_suppressions
                .iter()
                .filter(|s| s.missing_reason)
                .count(),
            severity_to_level(rules.require_suppression_reason),
        ),
    ]
}

fn print_check_summary_rows(categories: &[(&str, usize, Level)]) {
    for (name, count, level) in categories {
        if *count > 0 {
            outln!("  {}  {name}", colored_summary_count(*count, *level));
        }
    }
}

/// The rows of the architecture findings in a `--summary` table.
pub(super) const ARCHITECTURE_SUMMARY_ROWS: [&str; 7] = [
    "Circular dependencies",
    "Re-export cycles",
    "Package cycles",
    "Boundary violations",
    "Boundary coverage",
    "Boundary calls",
    "Policy violations",
];

/// One `--summary` row: the label, the count and the level of the count.
type SummaryRow = (&'static str, usize, Level);

/// Split the summary rows into the dead-code rows and the architecture rows,
/// each in the order of [`check_summary_categories`].
pub(super) fn split_summary_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> (Vec<SummaryRow>, Vec<SummaryRow>) {
    check_summary_categories(results, rules)
        .into_iter()
        .partition(|(name, _, _)| !ARCHITECTURE_SUMMARY_ROWS.contains(name))
}

/// Print the architecture rows under their own "Architecture" label, like the
/// "Architecture" category of the bare `fallow` report. Prints nothing without
/// a row. A blank line separates the label from dead-code rows above it.
fn print_architecture_summary_rows(categories: &[(&str, usize, Level)], after_rows: bool) {
    if categories.iter().all(|(_, count, _)| *count == 0) {
        return;
    }
    if after_rows {
        outln!();
    }
    outln!("  {}", "Architecture".bold());
    print_check_summary_rows(categories);
}

fn colored_summary_count(count: usize, level: Level) -> String {
    let count_str = format!("{count:>6}");
    match level {
        Level::Error => count_str.red().bold().to_string(),
        Level::Warn => count_str.yellow().to_string(),
        Level::Info => count_str.dimmed().to_string(),
    }
}

fn print_check_summary_total(total: usize) {
    outln!();
    let total_str = format!("{total:>6}");
    outln!("  {}  {}", total_str.bold(), "Total".bold());
}

fn print_check_summary_status(total: usize, elapsed: Duration, run_fails: bool) {
    super::super::print_check_status_line(
        &format!(
            "{total} finding{} ({:.2}s)",
            plural(total),
            elapsed.as_secs_f64()
        ),
        run_fails,
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_config::{RulesConfig, Severity};
    use fallow_types::output_dead_code::{
        BoundaryCallViolationFinding, BoundaryCoverageViolationFinding, UnusedFileFinding,
    };
    use fallow_types::results::{
        AnalysisResults, BoundaryCallViolation, BoundaryCoverageViolation,
        TOTAL_FINDING_RESULT_KEYS, UnusedFile,
    };
    use serde_json::Value;

    use super::*;

    const ONE_FINDING_PER_KEY: &str = include_str!("check_summary_footer_fixture.json");
    const COMPONENT_HEALTH_KEYS: [&str; 3] = [
        "prop_drilling_chains",
        "thin_wrappers",
        "duplicate_prop_shapes",
    ];

    fn results_with_key(key: &str, copies: usize) -> AnalysisResults {
        let fixture: Value = serde_json::from_str(ONE_FINDING_PER_KEY).unwrap();
        let finding = fixture
            .get(key)
            .unwrap_or_else(|| panic!("missing `{key}` in check_summary_footer_fixture.json"));
        let mut results = serde_json::to_value(AnalysisResults::default()).unwrap();
        results[key] = Value::Array(vec![finding.clone(); copies]);
        serde_json::from_value(results).unwrap()
    }

    #[test]
    fn summary_categories_include_boundary_coverage_and_boundary_calls() {
        let root = PathBuf::from("/project");
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: root.join("src/unused.ts"),
            }));
        results
            .boundary_coverage_violations
            .push(BoundaryCoverageViolationFinding::with_actions(
                BoundaryCoverageViolation {
                    path: root.join("src/unzoned.ts"),
                    line: 1,
                    col: 0,
                },
            ));
        results
            .boundary_call_violations
            .push(BoundaryCallViolationFinding::with_actions(
                BoundaryCallViolation {
                    path: root.join("src/domain/clock.ts"),
                    line: 2,
                    col: 4,
                    zone: "domain".to_string(),
                    callee: "Date.now".to_string(),
                    pattern: "Date.now".to_string(),
                },
            ));

        let rules = RulesConfig {
            boundary_coverage: Severity::Warn,
            boundary_call_violation: Severity::Error,
            ..RulesConfig::default()
        };

        let categories = check_summary_categories(&results, &rules);
        let coverage = categories
            .iter()
            .find(|(name, _, _)| *name == "Boundary coverage")
            .expect("Boundary coverage row");
        assert_eq!(coverage.1, 1);
        assert!(matches!(coverage.2, Level::Warn));

        let calls = categories
            .iter()
            .find(|(name, _, _)| *name == "Boundary calls")
            .expect("Boundary calls row");
        assert_eq!(calls.1, 1);
        assert!(matches!(calls.2, Level::Error));

        let sum: usize = categories.iter().map(|(_, count, _)| *count).sum();
        assert_eq!(sum, results.total_findings());

        let (dead_code, architecture) = split_summary_categories(&results, &rules);
        assert!(
            dead_code
                .iter()
                .all(|(name, _, _)| *name != "Boundary coverage" && *name != "Boundary calls"),
            "boundary rows must be in the architecture partition"
        );
        let arch_sum: usize = architecture.iter().map(|(_, count, _)| *count).sum();
        assert_eq!(arch_sum, 2);
        let dead_sum: usize = dead_code.iter().map(|(_, count, _)| *count).sum();
        assert_eq!(dead_sum, 1);
    }

    #[test]
    fn every_counted_category_sums_to_total_findings_and_excludes_advisory_entries() {
        let rules = RulesConfig::default();
        let fixture: Value = serde_json::from_str(ONE_FINDING_PER_KEY).unwrap();

        // Check every counted category individually so no key can be omitted.
        let all_keys = TOTAL_FINDING_RESULT_KEYS
            .iter()
            .copied()
            .chain(COMPONENT_HEALTH_KEYS);
        for key in all_keys.clone() {
            let single = results_with_key(key, 1);
            assert_eq!(single.total_findings(), 1, "fixture entry for `{key}`");
            let sum: usize = check_summary_categories(&single, &rules)
                .iter()
                .map(|(_, count, _)| *count)
                .sum();
            assert_eq!(sum, 1, "summary rows must include counted category `{key}`");
        }

        // Populate every counted category with a distinct count plus advisory-only
        // component health findings that total_findings() does not count.
        let mut combined = serde_json::to_value(AnalysisResults::default()).unwrap();
        for (idx, key) in all_keys.enumerate() {
            let finding = fixture.get(key).unwrap();
            let mut entries = vec![finding.clone(); idx + 1];
            if COMPONENT_HEALTH_KEYS.contains(&key) {
                let mut advisory = finding.clone();
                advisory
                    .as_object_mut()
                    .unwrap()
                    .remove("effective_severity");
                entries.push(advisory);
            }
            combined[key] = Value::Array(entries);
        }
        let results: AnalysisResults = serde_json::from_value(combined).unwrap();

        let categories = check_summary_categories(&results, &rules);
        let sum: usize = categories.iter().map(|(_, count, _)| *count).sum();
        assert_eq!(sum, results.total_findings());

        let (dead_code, architecture) = split_summary_categories(&results, &rules);
        let split_sum: usize = dead_code
            .iter()
            .chain(&architecture)
            .map(|(_, count, _)| *count)
            .sum();
        assert_eq!(split_sum, results.total_findings());

        // Advisory-only component health entries produce zero summary rows.
        let mut advisory_only = serde_json::to_value(AnalysisResults::default()).unwrap();
        for key in COMPONENT_HEALTH_KEYS {
            let mut advisory = fixture.get(key).unwrap().clone();
            advisory
                .as_object_mut()
                .unwrap()
                .remove("effective_severity");
            advisory_only[key] = Value::Array(vec![advisory]);
        }
        let advisory_results: AnalysisResults = serde_json::from_value(advisory_only).unwrap();
        assert_eq!(advisory_results.total_findings(), 0);
        let advisory_sum: usize = check_summary_categories(&advisory_results, &rules)
            .iter()
            .map(|(_, count, _)| *count)
            .sum();
        assert_eq!(advisory_sum, 0);
    }
}
