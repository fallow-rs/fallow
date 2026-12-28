//! CLI inputs for the shared gate builders.
//!
//! # When an entry appears
//!
//! A loaded baseline adds [`GateName::StaleBaseline`]. A configured duplication
//! threshold adds [`GateName::DuplicationThreshold`].
//!
//! The default exit rule of a command is always in its object, also when no
//! flag armed a gate: `error-severity-findings` on `dead-code`, `check` and the
//! combined run, `health-findings` on `health`, `security-advisory` on
//! `security` and `audit-verdict` on `audit`. A JSON reader then sees a failing
//! run without the exit code. The duplication section reports the number of
//! clone groups at error severity in [`GateName::DuplicationFindings`].
//!
//! `--report-only` keeps each verdict and disables enforcement for all formats.

#[cfg(test)]
use fallow_config::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_output::{GateFile, GateFileReason, GateName, GateOutcome, GateOutcomes, GateStatus};

pub use fallow_output::exit_code::{report_only, set_report_only, status_of};

#[cfg(any(feature = "mutation", test))]
fn finish(mut gates: GateOutcomes) -> Option<GateOutcomes> {
    if report_only() {
        gates.make_advisory();
    }
    gates.into_option().map(apply_findings_policy)
}

static NO_FINDINGS_GATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn set_no_findings_gate(disabled: bool) {
    let _ = NO_FINDINGS_GATE.set(disabled);
}

pub fn findings_gate_disabled() -> bool {
    NO_FINDINGS_GATE.get() == Some(&true) || crate::exit_codes::ci_findings() == Some(false)
}

fn apply_findings_policy(gates: GateOutcomes) -> GateOutcomes {
    fallow_engine::programmatic::gates::apply_findings_gate(gates, !findings_gate_disabled())
}

pub use fallow_engine::programmatic::gates::{
    CheckGateInputs, DuplicationGateInputs, HealthGateInputs, parse_degraded_files,
    parse_error_outcome, sections_parse_error_outcome,
};

/// The one-line reason of a degraded file, for human text: the number of
/// parser errors and whether the parser stopped.
pub fn parse_error_reason(file: &GateFile) -> String {
    if file.reason == Some(GateFileReason::NestingTooDeep) {
        return "nests too deep to parse".to_owned();
    }
    let errors = if file.error_count == 1 {
        "1 parser error".to_owned()
    } else {
        format!("{} parser errors", file.error_count)
    };
    let outcome = if file.panicked {
        "the parser stopped"
    } else {
        "the parser recovered"
    };
    format!("{errors}, {outcome}")
}

/// Print the stderr lines of a failed `parse-error` gate: one status line, then
/// one line per file with its parser outcome.
///
/// Printed also under `--quiet`, like the stale-baseline note: `--ci` implies
/// `--quiet`, and SARIF and CodeClimate have no place for the verdict, so
/// without these lines a CI log shows exit 1 and no reason.
pub fn print_parse_error_gate_failure(files: &[GateFile]) {
    if files.is_empty() {
        return;
    }
    let noun = if files.len() == 1 { "file" } else { "files" };
    errln!(
        "{}",
        crate::report::human_status_line(
            crate::report::HumanStatus::Failure,
            format_args!(
                "Parse-error gate failed: fallow could not parse {} {noun} cleanly.",
                files.len()
            )
        )
    );
    for file in files {
        errln!(
            "  {}: {}",
            fallow_output::display_text(&file.path),
            parse_error_reason(file)
        );
    }
}

pub use fallow_output::error_severity_count;
#[cfg(test)]
pub use fallow_output::{error_severity_outcome, health_findings_outcome};
/// What [`print_exit_reason`] needs to state why a run exits non-zero.
pub struct ExitReason<'a> {
    /// The gates the run evaluated.
    pub gates: Option<&'a GateOutcomes>,
    /// The exit code of the run.
    pub code: u8,
    /// `--fail-on-findings` or `--ci`: the hint then names the flag.
    pub fail_on_findings: bool,
    /// `--quiet`.
    pub quiet: bool,
    /// The output format.
    pub output: fallow_config::OutputFormat,
    /// The gates that already printed their own failure line in this run. The
    /// exit-reason line does not repeat them.
    pub own_lines: &'a [GateName],
}

/// The gates of a dead-code or check print that state their failure on their
/// own line when the run is not quiet: the regression outcome and the
/// type-aware completeness warning.
pub const LOUD_CHECK_GATES: [GateName; 2] = [GateName::Regression, GateName::TypeAwareRequire];

/// Print the `type-aware-unresolved-types` note of a run.
pub fn print_unresolved_types_note(gates: Option<&GateOutcomes>, quiet: bool) {
    let count = gates
        .and_then(|gates| gates.get(&GateName::TypeAwareUnresolvedTypes))
        .and_then(|note| note.observed);
    if let Some(count) = count.filter(|_| !quiet) {
        errln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                format_args!(
                    "Type-aware: an unresolved import can hide a use or a type from {count} complete query result(s). Set typeAware.unresolvedTypes to \"incomplete\" to fail the completeness gate on them."
                )
            )
        );
    }
}

/// Print the line that names the gates behind a non-zero exit code.
///
/// Printed under `--quiet` and for every format except the human report, like
/// the parse-error and stale-baseline lines: `--ci` implies `--quiet`, and the
/// machine formats have no place for the verdict. A human report without
/// `--quiet` already shows the findings and the score, so it gets no line. The
/// line goes to stderr, so the machine output on stdout stays unchanged.
pub fn print_exit_reason(reason: &ExitReason<'_>) {
    print_exit_reason_with_hint(reason, None);
}

/// Like [`print_exit_reason`], with an optional trailing sentence appended to
/// the single failure line (for example, how to list findings when a failing
/// health view omitted the findings section).
pub fn print_exit_reason_with_hint(reason: &ExitReason<'_>, extra_hint: Option<&str>) {
    if let Some(line) =
        format_exit_reason_line(reason, extra_hint, crate::requests::run_incomplete())
    {
        errln!(
            "{}",
            crate::report::human_status_line(crate::report::HumanStatus::Failure, line)
        );
    }
}

fn format_exit_reason_line(
    reason: &ExitReason<'_>,
    extra_hint: Option<&str>,
    run_incomplete: bool,
) -> Option<String> {
    // An incomplete comparison or an unwritten report file elevates the process exit code to 2 in `lib.rs`,
    // so an `Exit code 1` gate line on stderr would contradict the actual exit.
    if run_incomplete {
        return None;
    }
    if !reason.quiet && matches!(reason.output, fallow_config::OutputFormat::Human) {
        return None;
    }
    let mut line = crate::report::gate_outcome_text::exit_reason_line(
        reason.gates,
        reason.code,
        reason.fail_on_findings,
        reason.own_lines,
    )?;
    if let Some(hint) = extra_hint {
        line.push(' ');
        line.push_str(hint);
    }
    Some(line)
}

#[cfg(test)]
use fallow_engine::programmatic::gates::{
    duplication_threshold_outcome, regression_outcome, stale_baseline_outcome,
    type_aware_meta_outcome,
};

pub fn check_gate_outcomes(input: &CheckGateInputs<'_>) -> Option<GateOutcomes> {
    fallow_engine::programmatic::gates::check_gate_outcomes(
        input,
        crate::baseline_growth::recorded_outcome(crate::baseline_growth::GrowthOwner::DeadCode),
        report_only(),
    )
    .map(apply_findings_policy)
}

pub fn duplication_gate_outcomes(input: &DuplicationGateInputs<'_>) -> Option<GateOutcomes> {
    fallow_engine::programmatic::gates::duplication_gate_outcomes(
        input,
        crate::baseline_growth::recorded_outcome(crate::baseline_growth::GrowthOwner::Duplication),
        report_only(),
    )
    .map(apply_findings_policy)
}
pub fn health_gate_outcomes(input: &HealthGateInputs<'_>) -> Option<GateOutcomes> {
    fallow_engine::programmatic::gates::health_gate_outcomes(
        input,
        crate::baseline_growth::recorded_outcome(crate::baseline_growth::GrowthOwner::Health),
        report_only(),
    )
    .map(apply_findings_policy)
}

/// Apply the CLI enforcement policy before the runner saves the report.
#[cfg(any(feature = "mutation", test))]
pub fn mutation_gate_outcomes(
    measured: fallow_output::MutationGateMeasurements,
    min_score: Option<f64>,
    min_coverage: Option<f64>,
) -> Option<GateOutcomes> {
    fallow_engine::programmatic::mutation::mutation_gate_outcomes(measured, min_score, min_coverage)
        .and_then(finish)
}

/// Add the `mutation-regression` gate to the gates of a mutation run.
#[cfg(any(feature = "mutation", test))]
pub fn with_mutation_regression(
    gates: Option<GateOutcomes>,
    regression: fallow_output::GateOutcome,
) -> Option<GateOutcomes> {
    let mut gates = gates.unwrap_or_default();
    gates.insert(fallow_output::GateName::MutationRegression, regression);
    finish(gates)
}

/// The audit verdict, for the envelope's `gate_outcomes`.
///
/// The only three-valued gate: the warn tier reports `warn` and does not
/// collapse onto `pass`. Always present, because `fallow audit` always reaches
/// a verdict. A loaded baseline adds a `skipped`, unenforced `stale-baseline`
/// entry: every audit narrows to the changed files, so a whole-project baseline
/// cannot be judged. One entry stands for up to three baselines. A dead-code
/// pass that ran under the `complete` type-aware policy adds a
/// `type-aware-require` entry, because that gate also decides the exit code.
/// An armed `parse-error` gate adds its entry for the same reason.
pub fn audit_gate_outcomes(
    verdict: GateStatus,
    loaded_any_baseline: bool,
    type_aware_meta: Option<&fallow_types::envelope::TypeAwareMeta>,
    type_aware_sidecar_missing: bool,
    parse_error: Option<GateOutcome>,
    guardrail_weakening: Option<GateOutcome>,
) -> Option<GateOutcomes> {
    fallow_engine::programmatic::gates::audit_gate_outcomes(
        fallow_engine::programmatic::gates::AuditGateInputs {
            verdict,
            loaded_any_baseline,
            type_aware_meta,
            type_aware_sidecar_missing,
            parse_error,
            guardrail_weakening,
            growth: crate::baseline_growth::recorded_outcome(
                crate::baseline_growth::GrowthOwner::Audit,
            ),
        },
        report_only(),
    )
    .map(apply_findings_policy)
}

pub use fallow_engine::programmatic::gates::CombinedGateInputs;

pub fn combined_gate_outcomes(input: &CombinedGateInputs<'_>) -> Option<GateOutcomes> {
    fallow_engine::programmatic::gates::combined_gate_outcomes(
        input,
        crate::baseline_growth::recorded_outcome(crate::baseline_growth::GrowthOwner::Combined),
        report_only(),
    )
    .map(apply_findings_policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_that_arms_nothing_still_states_the_default_rule() {
        let gates = check_gate_outcomes(&CheckGateInputs {
            error_findings: 1,
            regression: None,
            baseline_staleness: None,
            fail_on_stale_baseline: false,
            type_aware_require: fallow_config::TypeAwareRequire::BestEffort,
            type_aware_meta: None,
            type_aware_sidecar_missing: false,
            parse_error: None,
        })
        .expect("the default exit rule is always published");
        let outcome = gates
            .get(&GateName::ErrorSeverityFindings)
            .expect("the default exit rule");
        assert_eq!(outcome.status, GateStatus::Fail);
        assert!(outcome.fails_run());
    }

    /// The object has to explain the exit code it sits beside, so once it
    /// exists the rule that actually decides that exit code is in it.
    #[test]
    fn the_object_always_carries_the_rule_that_decides_the_exit_code() {
        let gates = check_gate_outcomes(&CheckGateInputs {
            error_findings: 1,
            regression: Some(&crate::regression::RegressionOutcome::Pass {
                baseline_total: 1,
                current_total: 1,
            }),
            baseline_staleness: None,
            fail_on_stale_baseline: false,
            type_aware_require: fallow_config::TypeAwareRequire::BestEffort,
            type_aware_meta: None,
            type_aware_sidecar_missing: false,
            parse_error: None,
        })
        .expect("the regression gate armed the object");
        assert_eq!(
            gates.get(&GateName::Regression).expect("armed").status,
            GateStatus::Pass
        );
        let outcome = gates
            .get(&GateName::ErrorSeverityFindings)
            .expect("the default exit rule joins the object");
        assert_eq!(outcome.status, GateStatus::Fail);
        assert!(outcome.enforced);
    }

    #[test]
    fn a_published_baseline_verdict_is_unenforced_without_the_flag() {
        let staleness = fallow_output::BaselineStaleness {
            baseline_entries: 8,
            matched_entries: 3,
            stale_entries: 5,
            tightenable_entries: None,
            current_findings: 0,
            remaining_findings: None,
            change_scoped: false,
            stale: false,
            warning: fallow_output::BaselineStalenessAdvisory::None,
            gate_trips: true,
            moved_entries: 0,
            unrecognised_format: false,
            saved_by: None,
            format: None,
            scope_reasons: fallow_output::BaselineScopeReasons::empty(),
            source: None,
        };
        let unarmed = stale_baseline_outcome(Some(&staleness), false).expect("verdict published");
        assert_eq!(unarmed.status, GateStatus::Fail);
        assert!(!unarmed.enforced);
        assert!(!unarmed.fails_run());

        let armed = stale_baseline_outcome(Some(&staleness), true).expect("verdict published");
        assert!(armed.fails_run());
    }

    #[test]
    fn a_change_scoped_baseline_run_stands_down() {
        let staleness = fallow_output::BaselineStaleness {
            baseline_entries: 8,
            matched_entries: 0,
            stale_entries: 8,
            tightenable_entries: None,
            current_findings: 0,
            remaining_findings: None,
            change_scoped: true,
            stale: false,
            warning: fallow_output::BaselineStalenessAdvisory::None,
            gate_trips: false,
            moved_entries: 0,
            unrecognised_format: false,
            saved_by: None,
            format: None,
            scope_reasons: fallow_output::BaselineScopeReasons::empty()
                .with(fallow_output::ScopeReason::Production),
            source: None,
        };
        let outcome = stale_baseline_outcome(Some(&staleness), true).expect("verdict published");
        assert_eq!(outcome.status, GateStatus::Skipped);
        assert!(!outcome.fails_run());
    }

    #[test]
    fn only_an_absent_threshold_disables_the_duplication_gate() {
        assert!(duplication_threshold_outcome(None, 100.0, true).is_none());
        let outcome = duplication_threshold_outcome(Some(5.0), 100.0, true).expect("gate armed");
        assert_eq!(outcome.status, GateStatus::Fail);
        assert_eq!(outcome.observed, Some(100.0));
        assert_eq!(outcome.threshold, Some(5.0));
    }

    #[test]
    fn a_skipped_regression_comparison_is_not_a_pass() {
        let outcome = regression_outcome(
            Some(&crate::regression::RegressionOutcome::Skipped {
                reason: "changed-since",
            }),
            true,
        )
        .expect("comparison ran");
        assert_eq!(outcome.status, GateStatus::Skipped);
    }

    fn type_aware_meta(
        required: fallow_types::semantic::SemanticCompletenessRequirement,
        completeness: fallow_types::semantic::SemanticCompleteness,
    ) -> fallow_types::envelope::TypeAwareMeta {
        fallow_types::envelope::TypeAwareMeta {
            required_completeness: Some(required),
            identity: Some(fallow_types::semantic::SemanticAnalysisIdentity {
                completeness,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn the_type_aware_entry_follows_the_recorded_policy() {
        use fallow_types::semantic::{SemanticCompleteness, SemanticCompletenessRequirement};

        assert_eq!(type_aware_meta_outcome(None), None);
        let best_effort = type_aware_meta(
            SemanticCompletenessRequirement::BestEffort,
            SemanticCompleteness::Partial,
        );
        assert_eq!(type_aware_meta_outcome(Some(&best_effort)), None);

        let complete = type_aware_meta(
            SemanticCompletenessRequirement::Complete,
            SemanticCompleteness::Complete,
        );
        let partial = type_aware_meta(
            SemanticCompletenessRequirement::Complete,
            SemanticCompleteness::Partial,
        );
        for (meta, status) in [(&complete, GateStatus::Pass), (&partial, GateStatus::Fail)] {
            let outcome = type_aware_meta_outcome(Some(meta)).expect("the policy arms the gate");
            assert_eq!(outcome.status, status);
            assert!(outcome.enforced);
            assert_eq!(
                crate::exit_codes::gate_exit_code(GateName::TypeAwareRequire, outcome.status),
                u8::from(crate::report::ci::required_type_aware_incomplete(Some(
                    meta
                ))),
                "the entry and the exit path read one predicate"
            );
        }
    }

    fn degraded(root: &std::path::Path, file: &str, panicked: bool) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic::new(
            root,
            root.join(file),
            WorkspaceDiagnosticKind::SourceParseDegraded {
                error_count: 2,
                panicked,
                flow_syntax: false,
            },
        )
    }

    #[test]
    fn only_parse_degraded_files_count_and_they_come_sorted_and_relative() {
        let root = std::path::Path::new("/project");
        let diagnostics = vec![
            degraded(root, "src/z.ts", false),
            WorkspaceDiagnostic::new(
                root,
                root.join("node_modules"),
                WorkspaceDiagnosticKind::NodeModulesMissing,
            ),
            degraded(root, "src/a.tsx", true),
            degraded(root, "src/a.tsx", true),
        ];
        let files = parse_degraded_files(root, &diagnostics);
        assert_eq!(
            files,
            vec![
                GateFile {
                    path: "src/a.tsx".to_owned(),
                    error_count: 2,
                    panicked: true,
                    reason: None,
                },
                GateFile {
                    path: "src/z.ts".to_owned(),
                    error_count: 2,
                    panicked: false,
                    reason: None,
                },
            ]
        );
        assert_eq!(
            parse_error_reason(&files[0]),
            "2 parser errors, the parser stopped"
        );
    }

    #[test]
    fn an_unarmed_parse_error_gate_publishes_nothing() {
        let files = [GateFile {
            path: "src/a.ts".to_owned(),
            error_count: 1,
            panicked: false,
            reason: None,
        }];
        assert_eq!(parse_error_outcome(false, true, &files), None);
        let armed = parse_error_outcome(true, true, &files).expect("armed");
        assert!(armed.fails_run());
        assert_eq!(armed.observed, Some(1.0));
        let clean = parse_error_outcome(true, true, &[]).expect("armed");
        assert_eq!(clean.status, GateStatus::Pass);
    }

    #[test]
    fn report_only_clamps_the_parse_error_entry() {
        let files = vec![GateFile {
            path: "src/a.ts".to_owned(),
            error_count: 1,
            panicked: false,
            reason: None,
        }];
        let gates = health_gate_outcomes(&HealthGateInputs {
            report_only: true,
            min_score: None,
            min_severity: None,
            coverage_gaps: None,
            runtime_coverage: None,
            baseline_staleness: None,
            fail_on_stale_baseline: false,
            blocking_findings: 0,
            type_aware_meta: None,
            parse_error: parse_error_outcome(true, true, &files),
            stale_threshold_override: None,
            unmatched_coverage: None,
        })
        .expect("health always states its default rule");
        let entry = gates.get(&GateName::ParseError).expect("armed");
        assert_eq!(entry.status, GateStatus::Fail);
        assert!(!entry.fails_run());
    }

    #[test]
    fn report_only_preserves_the_type_aware_verdict() {
        use fallow_types::semantic::{SemanticCompleteness, SemanticCompletenessRequirement};

        let partial = type_aware_meta(
            SemanticCompletenessRequirement::Complete,
            SemanticCompleteness::Partial,
        );
        let gates = health_gate_outcomes(&HealthGateInputs {
            report_only: true,
            min_score: None,
            min_severity: None,
            coverage_gaps: None,
            runtime_coverage: None,
            baseline_staleness: None,
            fail_on_stale_baseline: false,
            blocking_findings: 0,
            type_aware_meta: Some(&partial),
            parse_error: None,
            stale_threshold_override: None,
            unmatched_coverage: None,
        })
        .expect("health always states its default rule");
        let json = serde_json::to_value(&gates).expect("gate outcomes serialize");
        assert_eq!(
            json["type-aware-require"],
            serde_json::json!({ "status": "fail", "enforced": false })
        );
        assert_eq!(json["health-findings"]["enforced"], false);
    }

    fn combined_inputs(fail_on_findings: bool) -> CombinedGateInputs<'static> {
        CombinedGateInputs {
            regression: None,
            baselines: [None, None, None],
            fail_on_stale_baseline: false,
            type_aware_failed: None,
            type_aware_metas: Vec::new(),
            type_aware_sidecar_missing: false,
            duplication: Some(fallow_engine::duplication::CloneMeasurement::Checked {
                errors: if fail_on_findings { 3 } else { 1 },
                percentage: 40.0,
                threshold: Some(1.0),
            }),
            error_findings: Some(1),
            health_blocking_findings: Some(1),
            health_coverage_gaps: Some(true),
            parse_error: None,
        }
    }

    #[test]
    fn combined_gates_apply_with_or_without_warning_promotion() {
        for fail_on_findings in [false, true] {
            let gates = combined_gate_outcomes(&combined_inputs(fail_on_findings))
                .expect("the combined run states its default rules");
            for name in [
                GateName::ErrorSeverityFindings,
                GateName::HealthFindings,
                GateName::HealthCoverageGaps,
                GateName::DuplicationThreshold,
                GateName::DuplicationFindings,
            ] {
                let entry = gates.get(&name).expect("every entry is armed here");
                assert_eq!(entry.status, GateStatus::Fail, "{name:?}");
                assert!(entry.enforced, "{name:?}");
            }
            assert!(gates.fails_run());
        }
    }

    fn measured(
        score: Option<f64>,
        coverage: Option<f64>,
    ) -> fallow_output::MutationGateMeasurements {
        fallow_output::MutationGateMeasurements {
            score,
            coverage,
            unproven_kills: 0,
        }
    }

    fn mutation_entry(score: Option<f64>, min_score: Option<f64>) -> Option<GateOutcome> {
        mutation_gate_outcomes(measured(score, None), min_score, None)
            .and_then(|gates| gates.get(&GateName::MutationMinScore).cloned())
    }

    fn mutation_coverage_entry(
        coverage: Option<f64>,
        min_coverage: Option<f64>,
    ) -> Option<GateOutcome> {
        mutation_gate_outcomes(measured(None, coverage), None, min_coverage)
            .and_then(|gates| gates.get(&GateName::MutationMinCoverage).cloned())
    }

    #[test]
    fn a_mutation_score_below_the_minimum_fails_the_enforced_gate() {
        assert_eq!(
            mutation_entry(Some(0.625), Some(80.0)),
            Some(GateOutcome::measured(GateStatus::Fail, true, 62.5, 80.0))
        );
    }

    #[test]
    fn a_mutation_score_equal_to_the_minimum_passes() {
        assert_eq!(
            mutation_entry(Some(0.5), Some(50.0)),
            Some(GateOutcome::measured(GateStatus::Pass, true, 50.0, 50.0))
        );
    }

    #[test]
    fn a_mutation_run_with_no_counted_mutant_skips_the_gate() {
        let entry = mutation_entry(None, Some(80.0)).expect("a minimum arms the gate");
        assert_eq!(entry.status, GateStatus::Skipped);
        assert!(entry.enforced);
        assert_eq!(entry.observed, None);
        assert_eq!(entry.threshold, Some(80.0));
    }

    #[test]
    fn a_mutation_run_without_a_minimum_has_no_gate_object() {
        assert!(mutation_gate_outcomes(measured(Some(0.1), Some(0.1)), None, None).is_none());
        assert!(mutation_gate_outcomes(measured(None, None), None, None).is_none());
    }

    #[test]
    fn a_mutation_coverage_gate_evaluates_independently_and_alongside_min_score() {
        assert_eq!(
            mutation_coverage_entry(Some(0.625), Some(80.0)),
            Some(GateOutcome::measured(GateStatus::Fail, true, 62.5, 80.0))
        );
        assert_eq!(
            mutation_coverage_entry(Some(0.8), Some(80.0)),
            Some(GateOutcome::measured(GateStatus::Pass, true, 80.0, 80.0))
        );
        let skipped = mutation_coverage_entry(None, Some(80.0)).expect("a minimum arms the gate");
        assert_eq!(skipped.status, GateStatus::Skipped);
        assert!(skipped.enforced);
        assert_eq!(skipped.observed, None);
        assert_eq!(skipped.threshold, Some(80.0));

        let both = mutation_gate_outcomes(measured(Some(0.9), Some(0.5)), Some(80.0), Some(75.0))
            .expect("both minimums armed");
        assert_eq!(
            both.get(&GateName::MutationMinScore),
            Some(&GateOutcome::measured(GateStatus::Pass, true, 90.0, 80.0))
        );
        assert_eq!(
            both.get(&GateName::MutationMinCoverage),
            Some(&GateOutcome::measured(GateStatus::Fail, true, 50.0, 75.0))
        );
        assert!(both.fails_run());
    }

    #[test]
    fn exit_reason_line_is_suppressed_when_the_run_is_incomplete() {
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::ErrorSeverityFindings,
            GateOutcome::new(GateStatus::Fail, true),
        );
        let reason = ExitReason {
            gates: Some(&gates),
            code: 1,
            fail_on_findings: false,
            quiet: true,
            output: fallow_config::OutputFormat::Json,
            own_lines: &[],
        };

        let normal = format_exit_reason_line(&reason, None, false)
            .expect("normal gate failure prints an exit reason line");
        assert!(normal.contains("Exit code 1"));
        assert_eq!(format_exit_reason_line(&reason, None, true), None);
    }
}
