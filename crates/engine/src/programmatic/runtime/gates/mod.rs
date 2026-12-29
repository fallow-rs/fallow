//! Gate decisions for the command hosts and typed reports.
pub(super) mod aggregate;
pub mod baseline;
mod count_scope;
pub use count_scope::CountScope;
/// Schema and per-rule counts of the regression file.
pub mod counts;
pub mod grouping;
pub mod health;
mod options;
pub use options::{
    ArchitectureSelection, BaselinePaths, GateOptions, RegressionOptions, SkippedFiles,
    TypeAwarePolicy,
};
mod selection;
pub use selection::{AnalysisKind, AnalysisSelection};
pub mod semantic;
pub mod stale_threshold_override;
/// Absolute and percentage allowances for finding counts.
pub mod tolerance;
use fallow_config::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_output::exit_code::status_of;
use fallow_output::{
    GateFile, GateFileReason, GateName, GateOutcome, GateOutcomes, GateStatus,
    error_severity_outcome, health_findings_outcome,
};
use fallow_types::envelope::{RegressionResult, RegressionStatus, RegressionToleranceKind};
use std::path::Path;

fn finish(mut gates: GateOutcomes, advisory: bool) -> Option<GateOutcomes> {
    if advisory {
        gates.make_advisory();
    }
    gates.into_option()
}

/// Keep the verdicts of default findings gates when the caller disables enforcement.
#[must_use]
pub fn apply_findings_gate(mut gates: GateOutcomes, enabled: bool) -> GateOutcomes {
    if !enabled {
        // Explicit gates, such as a score floor or a stale baseline, remain active.
        for name in [
            GateName::ErrorSeverityFindings,
            GateName::HealthFindings,
            GateName::DuplicationFindings,
            GateName::AuditVerdict,
        ] {
            if let Some(mut outcome) = gates.get(&name).cloned() {
                outcome.enforced = false;
                gates.insert(name, outcome);
            }
        }
    }
    gates
}

pub use tolerance::Tolerance;

/// Result of a regression check.
#[derive(Debug)]
pub enum RegressionOutcome {
    /// No regression. Current findings are within tolerance.
    Pass {
        /// Finding count in the saved baseline.
        baseline_total: usize,
        /// Finding count in this report.
        current_total: usize,
    },
    /// Regression exceeded tolerance.
    Exceeded {
        /// Finding count in the saved baseline.
        baseline_total: usize,
        /// Finding count in this report.
        current_total: usize,
        /// Allowed increase in the finding count.
        tolerance: Tolerance,
        /// Per-type deltas for human output.
        type_deltas: Vec<(&'static str, i64)>,
    },
    /// Regression check was skipped (e.g., --changed-since active).
    Skipped {
        /// Condition that prevented the comparison.
        reason: &'static str,
    },
}

impl RegressionOutcome {
    /// Whether this outcome should cause a non-zero exit code.
    #[must_use]
    pub const fn is_failure(&self) -> bool {
        matches!(self, Self::Exceeded { .. })
    }
}

/// Returns `current - previous` as an `i64`, saturated at the `i64` bounds.
///
/// Counts are `usize`, so a plain `as i64` cast can wrap on a 64-bit target.
pub fn signed_delta(current: usize, previous: usize) -> i64 {
    if current >= previous {
        i64::try_from(current - previous).unwrap_or(i64::MAX)
    } else {
        i64::try_from(previous - current).map_or(i64::MIN, |gap| -gap)
    }
}

/// Converts a count to `i64`, saturated at `i64::MAX`.
pub fn count_to_i64(count: usize) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// Compare finding counts in the same scope as the report.
pub fn compare_counts(
    results: &fallow_types::results::AnalysisResults,
    baseline_counts: counts::CheckCounts,
    tolerance: Tolerance,
    embedded: bool,
    architecture: ArchitectureSelection,
) -> Result<RegressionOutcome, &'static str> {
    CountScope::from(architecture).compare(results, baseline_counts, None, tolerance, embedded)
}

fn compare_totals(
    results: &fallow_types::results::AnalysisResults,
    baseline_counts: &counts::CheckCounts,
    tolerance: Tolerance,
    embedded: bool,
) -> RegressionOutcome {
    use counts::CheckCounts;
    let current_total = results.total_findings();
    let baseline_total = baseline_counts.total_findings;

    if tolerance.exceeded(baseline_total, current_total) {
        let mut current_counts = CheckCounts::from_results(results);
        if embedded {
            // Config baselines store only a subset of the per-kind counts.
            current_counts =
                CheckCounts::from_config_baseline(&current_counts.to_config_baseline());
        }
        let type_deltas = baseline_counts.deltas(&current_counts);
        RegressionOutcome::Exceeded {
            baseline_total,
            current_total,
            tolerance,
            type_deltas,
        }
    } else {
        RegressionOutcome::Pass {
            baseline_total,
            current_total,
        }
    }
}

#[must_use]
/// Convert the comparison to its report representation.
pub fn regression_output(outcome: &RegressionOutcome) -> RegressionResult {
    match outcome {
        RegressionOutcome::Pass {
            baseline_total,
            current_total,
        } => {
            let baseline_total = count_to_i64(*baseline_total);
            let current_total = count_to_i64(*current_total);
            RegressionResult {
                status: RegressionStatus::Pass,
                baseline_total: Some(baseline_total),
                current_total: Some(current_total),
                delta: Some(current_total - baseline_total),
                tolerance: None,
                tolerance_kind: None,
                exceeded: false,
                reason: None,
            }
        }
        RegressionOutcome::Exceeded {
            baseline_total,
            current_total,
            tolerance,
            ..
        } => {
            let baseline_total = count_to_i64(*baseline_total);
            let current_total = count_to_i64(*current_total);
            let (tolerance, tolerance_kind) = match tolerance {
                Tolerance::Percentage(percent) => (*percent, RegressionToleranceKind::Percentage),
                Tolerance::Absolute(count) => (*count as f64, RegressionToleranceKind::Absolute),
            };
            RegressionResult {
                status: RegressionStatus::Exceeded,
                baseline_total: Some(baseline_total),
                current_total: Some(current_total),
                delta: Some(current_total - baseline_total),
                tolerance: Some(tolerance),
                tolerance_kind: Some(tolerance_kind),
                exceeded: true,
                reason: None,
            }
        }
        RegressionOutcome::Skipped { reason } => RegressionResult {
            status: RegressionStatus::Skipped,
            baseline_total: None,
            current_total: None,
            delta: None,
            tolerance: None,
            tolerance_kind: None,
            exceeded: false,
            reason: Some((*reason).to_string()),
        },
    }
}

/// Return true if a required semantic query or identity is incomplete.
pub fn required_type_aware_incomplete(
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> bool {
    let Some(meta) = meta else {
        return false;
    };
    if meta.required_completeness
        != Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete)
    {
        return false;
    }
    meta.identity.as_ref().is_none_or(|identity| {
        identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
    }) || meta
        .queries
        .iter()
        .any(|query| query.status != fallow_types::semantic::SemanticCompleteness::Complete)
}

/// The regression gate's outcome, `None` when no regression comparison ran.
///
/// `Skipped` maps to [`GateStatus::Skipped`] rather than to `pass`: the
/// comparison stood down (a change-scoped run, typically), and reporting that
/// as a pass would assert a judgement nothing made.
pub fn regression_outcome(
    outcome: Option<&RegressionOutcome>,
    enforced: bool,
) -> Option<GateOutcome> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "finding counts never approach the f64 integer limit"
    )]
    fn delta(baseline: usize, current: usize) -> f64 {
        current as f64 - baseline as f64
    }

    let outcome = outcome?;
    Some(match outcome {
        RegressionOutcome::Pass {
            baseline_total,
            current_total,
        } => GateOutcome {
            status: GateStatus::Pass,
            enforced,
            observed: Some(delta(*baseline_total, *current_total)),
            // A pass records no tolerance, matching `regression.tolerance`,
            // which is null on the same outcome.
            threshold: None,
            observed_adjustment: None,
            threshold_label: None,
            files: Vec::new(),
        },
        RegressionOutcome::Exceeded {
            baseline_total,
            current_total,
            tolerance,
            ..
        } => GateOutcome {
            status: GateStatus::Fail,
            enforced,
            observed: Some(delta(*baseline_total, *current_total)),
            // The allowance rather than the tolerance's own number: a
            // percentage tolerance beside an absolute delta renders "12 against
            // 50" for a 50% allowance on a baseline of 3, which is a comparison
            // the reader cannot make. `allowed_delta` mirrors the gate's own
            // rule, so the two numbers are the ones the gate compared.
            threshold: Some(tolerance.allowed_delta(*baseline_total)),
            observed_adjustment: None,
            // The spelling the user passed, so the unit survives onto the
            // grouped envelope, which carries no `regression` object to read
            // `tolerance_kind` from.
            threshold_label: Some(tolerance.label()),
            files: Vec::new(),
        },
        RegressionOutcome::Skipped { .. } => GateOutcome::new(GateStatus::Skipped, enforced),
    })
}

/// The stale-baseline gate's outcome, `None` when no baseline was loaded.
///
/// Reads `gate_trips` off the envelope object the run already publishes, so the
/// two can never drift. `enforced` is the opt-in flag: the verdict is published
/// either way, and only the flag decides whether it fails the run.
///
/// A run whose scope differs from the file cannot judge it and stands down.
pub const fn stale_baseline_outcome(
    staleness: Option<&fallow_output::BaselineStaleness>,
    fail_on_stale_baseline: bool,
) -> Option<GateOutcome> {
    let Some(staleness) = staleness else {
        return None;
    };
    if staleness.change_scoped {
        return Some(GateOutcome::new(GateStatus::Skipped, false));
    }
    Some(GateOutcome::new(
        status_of(staleness.gate_trips),
        fail_on_stale_baseline,
    ))
}

/// The `type-aware-fallback` entry: present when the type-aware pass was
/// requested and no sidecar was found. The run then reports the findings that
/// the pass can disprove at `warn`, so they stand down from the findings gate.
#[must_use]
pub fn type_aware_fallback_outcome(sidecar_missing: bool) -> Option<GateOutcome> {
    sidecar_missing.then(|| GateOutcome::new(GateStatus::Skipped, false))
}

/// The `type-aware-unresolved-types` note for the metadata of each type-aware
/// pass of the run: how many `complete` queries have an input gap. `None` when
/// the run did not ask for the `complete` policy or when no such query exists.
///
/// The dead-code and health sections of one run can share a batch. The
/// type-coupling query is then in the metadata of both and counts one time.
pub fn unresolved_types_outcome<'a>(
    required: bool,
    metas: impl IntoIterator<Item = &'a fallow_types::envelope::TypeAwareMeta>,
) -> Option<GateOutcome> {
    if !required {
        return None;
    }
    let metas: Vec<_> = metas.into_iter().collect();
    let affected = metas
        .iter()
        .enumerate()
        .flat_map(|(index, meta)| meta.queries.iter().map(move |query| (index, query)))
        .filter(|(index, query)| {
            query.status == fallow_types::semantic::SemanticCompleteness::Complete
                && !query.input_gaps.is_empty()
                && !metas[..*index]
                    .iter()
                    .flat_map(|earlier| &earlier.queries)
                    .any(|other| {
                        (other.query_id, other.capability) == (query.query_id, query.capability)
                    })
        })
        .count();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a query count never approaches the f64 integer limit"
    )]
    let observed = affected as f64;
    (affected > 0).then(|| GateOutcome::measured(GateStatus::Warn, false, observed, 0.0))
}

/// [`unresolved_types_outcome`] for metadata that records its own policy.
fn meta_unresolved_types_outcome(
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> Option<GateOutcome> {
    let required = meta?.required_completeness
        == Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete);
    unresolved_types_outcome(required, meta)
}

/// The type-aware completeness gate's outcome, `None` unless the `complete`
/// policy was requested.
pub fn type_aware_outcome(
    require: fallow_config::TypeAwareRequire,
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> Option<GateOutcome> {
    if require != fallow_config::TypeAwareRequire::Complete {
        return None;
    }
    let incomplete = required_type_aware_incomplete(meta);
    Some(GateOutcome::new(status_of(incomplete), true))
}

/// The type-aware completeness gate's outcome, read from the metadata of the
/// type-aware pass. `None` unless the metadata records the `complete` policy.
///
/// `health` and `audit` record the policy they resolved in
/// `required_completeness`, and their exit path reads the same predicate,
/// [`required_type_aware_incomplete`], so the entry and the
/// exit code cannot disagree.
pub fn type_aware_meta_outcome(
    meta: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> Option<GateOutcome> {
    let required = meta?.required_completeness
        == Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete);
    required.then(|| GateOutcome::new(status_of(required_type_aware_incomplete(meta)), true))
}

/// The files of a run that did not parse cleanly, sorted by path, for the
/// `parse-error` gate.
///
/// Reads the `source-parse-degraded` and `source-nesting-too-deep` entries of
/// the run's workspace diagnostics, so the gate and `workspace_diagnostics[]` name the same files.
/// Other kinds that set `degrades_analysis` do not count: several of them fire
/// on clean projects.
pub fn parse_degraded_files(root: &Path, diagnostics: &[WorkspaceDiagnostic]) -> Vec<GateFile> {
    let mut files: Vec<GateFile> = diagnostics
        .iter()
        .filter_map(|diagnostic| match diagnostic.kind {
            WorkspaceDiagnosticKind::SourceParseDegraded {
                error_count,
                panicked,
                ..
            } => Some(GateFile {
                path: fallow_types::path_util::display_relative(root, &diagnostic.path),
                error_count,
                panicked,
                reason: None,
            }),
            // The values match what the too-deep module records, so the
            // existing fields keep their meaning for an older consumer.
            WorkspaceDiagnosticKind::SourceNestingTooDeep { .. } => Some(GateFile {
                path: fallow_types::path_util::display_relative(root, &diagnostic.path),
                error_count: 1,
                panicked: true,
                reason: Some(GateFileReason::NestingTooDeep),
            }),
            _ => None,
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    files
}

/// The `parse-error` gate's outcome, `None` unless `--fail-on-parse-error` or
/// the `failOnParseError` config key armed it.
///
/// The exit path reads [`GateOutcome::fails_run`] on this same value, so the
/// entry and the exit code cannot disagree.
pub fn parse_error_outcome(armed: bool, enforced: bool, files: &[GateFile]) -> Option<GateOutcome> {
    armed.then(|| GateOutcome::with_files(status_of(!files.is_empty()), enforced, files.to_vec()))
}

/// The `parse-error` gate of a run with several sections (the bare run and
/// `audit`), `None` unless a section's config arms it.
///
/// Each section is its resolved config and its workspace diagnostics. The flag
/// reaches the config of each section, so the gate is armed when any section
/// holds it, and the files are the union of the sections' degraded files. The
/// entry keeps `enforced: true`, because both callers apply the gate in every
/// output format.
pub fn sections_parse_error_outcome(
    sections: &[(&fallow_config::ResolvedConfig, &[WorkspaceDiagnostic])],
) -> Option<GateOutcome> {
    if !sections
        .iter()
        .any(|(config, _)| config.fail_on_parse_error())
    {
        return None;
    }
    let (first, _) = sections.first()?;
    let diagnostics: Vec<WorkspaceDiagnostic> = sections
        .iter()
        .flat_map(|(_, diagnostics)| diagnostics.iter().cloned())
        .collect();
    parse_error_outcome(true, true, &parse_degraded_files(&first.root, &diagnostics))
}

pub use fallow_output::duplication_threshold_outcome;

/// Both gates use the same measurement. An excluded rule has no percentage.
fn add_clone_gates(gates: &mut GateOutcomes, measurement: crate::duplication::CloneMeasurement) {
    use crate::duplication::CloneMeasurement;
    match measurement {
        CloneMeasurement::Audit => {}
        CloneMeasurement::Skipped { has_threshold } => {
            let skipped = || GateOutcome::new(GateStatus::Skipped, false);
            gates.insert(GateName::DuplicationFindings, skipped());
            gates.insert_if(GateName::DuplicationThreshold, has_threshold.then(skipped));
        }
        CloneMeasurement::Checked {
            errors,
            percentage,
            threshold,
        } => {
            gates.insert_if(
                GateName::DuplicationThreshold,
                duplication_threshold_outcome(threshold, percentage, true),
            );
            let mut outcome = error_severity_outcome(errors, true);
            outcome.threshold = Some(0.0);
            gates.insert(GateName::DuplicationFindings, outcome);
        }
    }
}

/// Collect the gates a dead-code or check run evaluated.
pub struct CheckGateInputs<'a> {
    /// The number of findings at `error` severity.
    pub error_findings: usize,
    /// Result of the count comparison.
    pub regression: Option<&'a RegressionOutcome>,
    /// Matches and stale entries in the loaded baseline.
    pub baseline_staleness: Option<&'a fallow_output::BaselineStaleness>,
    /// Enforce the stale baseline verdict.
    pub fail_on_stale_baseline: bool,
    /// Required level of semantic completeness.
    pub type_aware_require: fallow_config::TypeAwareRequire,
    /// Evidence from the semantic companion.
    pub type_aware_meta: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// No type-aware sidecar was found. See [`type_aware_fallback_outcome`].
    pub type_aware_sidecar_missing: bool,
    /// The `parse-error` gate, when it is armed. See [`parse_error_outcome`].
    pub parse_error: Option<GateOutcome>,
}

/// Build the dead-code envelope's `gate_outcomes`. Always present, because the
/// severity rule always decides the exit code.
pub fn check_gate_outcomes(
    input: &CheckGateInputs<'_>,
    growth: Option<GateOutcome>,
    advisory: bool,
) -> Option<GateOutcomes> {
    let mut gates = GateOutcomes::new();
    gates.insert_if(
        GateName::Regression,
        regression_outcome(input.regression, true),
    );
    gates.insert_if(
        GateName::StaleBaseline,
        stale_baseline_outcome(input.baseline_staleness, input.fail_on_stale_baseline),
    );
    gates.insert_if(GateName::BaselineGrowth, growth);
    gates.insert_if(
        GateName::TypeAwareRequire,
        type_aware_outcome(input.type_aware_require, input.type_aware_meta),
    );
    gates.insert_if(
        GateName::TypeAwareUnresolvedTypes,
        unresolved_types_outcome(
            input.type_aware_require == fallow_config::TypeAwareRequire::Complete,
            input.type_aware_meta,
        ),
    );
    gates.insert_if(
        GateName::TypeAwareFallback,
        type_aware_fallback_outcome(input.type_aware_sidecar_missing),
    );
    gates.insert_if(GateName::ParseError, input.parse_error.clone());
    gates.insert(
        GateName::ErrorSeverityFindings,
        error_severity_outcome(input.error_findings, true),
    );
    finish(gates, advisory)
}

/// The inputs of [`duplication_gate_outcomes`].
pub struct DuplicationGateInputs<'a> {
    /// Clone results before the display limit.
    pub clones: crate::duplication::CloneMeasurement,
    /// Matches and stale entries in the loaded baseline.
    pub baseline_staleness: Option<&'a fallow_output::BaselineStaleness>,
    /// Enforce the stale baseline verdict.
    pub fail_on_stale_baseline: bool,
    /// Number of invalid or stale markers at error severity.
    pub marker_errors: usize,
    /// The `parse-error` gate, when it is armed. See [`parse_error_outcome`].
    pub parse_error: Option<GateOutcome>,
}

/// The gates a duplication run evaluated.
///
/// The threshold verdict is the same [`fallow_output::duplication_threshold_outcome`] call
/// that the exit path makes, so the published status and the process status
/// cannot disagree.
pub fn duplication_gate_outcomes(
    input: &DuplicationGateInputs<'_>,
    growth: Option<GateOutcome>,
    advisory: bool,
) -> Option<GateOutcomes> {
    let DuplicationGateInputs {
        clones,
        baseline_staleness,
        fail_on_stale_baseline,
        marker_errors,
        ref parse_error,
    } = *input;
    let mut gates = GateOutcomes::new();
    gates.insert_if(
        GateName::ErrorSeverityFindings,
        (marker_errors > 0).then(|| error_severity_outcome(marker_errors, true)),
    );
    add_clone_gates(&mut gates, clones);
    gates.insert_if(
        GateName::StaleBaseline,
        stale_baseline_outcome(baseline_staleness, fail_on_stale_baseline),
    );
    gates.insert_if(GateName::BaselineGrowth, growth);
    gates.insert_if(GateName::ParseError, parse_error.clone());
    finish(gates, advisory)
}

/// Measured score and lowest possible score when penalties are missing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScoreRange {
    /// Score measured from the available inputs.
    pub score: f64,
    /// Lowest score possible once unmeasured penalties apply.
    pub lowest: f64,
}

/// What a health run armed, for [`health_gate_outcomes`].
pub struct HealthGateInputs<'a> {
    /// `--report-only`: every entry keeps its verdict with `enforced: false`.
    pub report_only: bool,
    /// `--min-score` with the computed score range, when the gate is armed. A
    /// missing score means that the caller asked for the gate without the
    /// score it compares.
    pub min_score: Option<(f64, Option<ScoreRange>)>,
    /// `--min-severity` with the number of blocking findings at or above the
    /// floor.
    pub min_severity: Option<(fallow_output::FindingSeverity, usize)>,
    /// The coverage-gap gate when it is armed: whether the run has gaps.
    pub coverage_gaps: Option<bool>,
    /// The runtime-coverage gate when a report is present: whether a finding
    /// fails it.
    pub runtime_coverage: Option<bool>,
    /// The loaded baseline, when one was loaded.
    pub baseline_staleness: Option<&'a fallow_output::BaselineStaleness>,
    /// `--fail-on-stale-baseline`.
    pub fail_on_stale_baseline: bool,
    /// The number of complexity findings whose `complexity-*` rule is
    /// `error`.
    pub blocking_findings: usize,
    /// The metadata of the type-aware coupling pass, when it ran.
    pub type_aware_meta: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// The `parse-error` gate, when it is armed, built with `enforced: true`.
    /// `--report-only` clamps it like every health gate.
    pub parse_error: Option<GateOutcome>,
    /// The `stale-threshold-override` gate, when it is armed, built with
    /// `enforced: true`. `--report-only` clamps it like every health gate.
    pub stale_threshold_override: Option<GateOutcome>,
    /// The unmatched-coverage gate, when it is armed, built with
    /// `enforced: true`. `--report-only` clamps it like every health gate.
    pub unmatched_coverage: Option<GateOutcome>,
}

/// The gates a health run armed.
///
/// The default findings gate gives way to the severity gate when the
/// command sets `--min-severity`.
pub fn health_gate_outcomes(
    input: &HealthGateInputs<'_>,
    growth: Option<GateOutcome>,
    advisory: bool,
) -> Option<GateOutcomes> {
    let mut gates = GateOutcomes::new();
    gates.insert_if(
        GateName::TypeAwareRequire,
        type_aware_meta_outcome(input.type_aware_meta),
    );
    gates.insert_if(
        GateName::TypeAwareUnresolvedTypes,
        meta_unresolved_types_outcome(input.type_aware_meta),
    );

    if let Some((threshold, range)) = input.min_score {
        gates.insert(
            GateName::HealthMinScore,
            range.map_or_else(
                || GateOutcome::new(GateStatus::Skipped, false),
                |range| {
                    let status = if range.score < threshold {
                        GateStatus::Fail
                    } else if range.lowest < threshold {
                        GateStatus::Skipped
                    } else {
                        GateStatus::Pass
                    };
                    GateOutcome::measured(status, true, range.score, threshold)
                },
            ),
        );
    }

    if let Some((floor, reached)) = input.min_severity {
        gates.insert(
            GateName::HealthMinSeverity,
            GateOutcome::counted(
                status_of(reached > 0),
                true,
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a finding count never approaches the f64 integer limit"
                )]
                {
                    reached as f64
                },
                severity_floor_label(floor),
            ),
        );
    }

    if let Some(has_gaps) = input.coverage_gaps {
        gates.insert(
            GateName::HealthCoverageGaps,
            GateOutcome::new(status_of(has_gaps), true),
        );
    }

    // Armed by `--runtime-coverage`, so it sits with the flag-armed gates:
    // without it, a run whose only gate is runtime coverage exits 1 and
    // publishes nothing.
    if let Some(failing) = input.runtime_coverage {
        gates.insert(
            GateName::HealthRuntimeCoverage,
            GateOutcome::new(status_of(failing), true),
        );
    }

    gates.insert_if(
        GateName::StaleBaseline,
        stale_baseline_outcome(input.baseline_staleness, input.fail_on_stale_baseline),
    );
    gates.insert_if(GateName::BaselineGrowth, growth);

    gates.insert_if(GateName::ParseError, input.parse_error.clone());
    gates.insert_if(
        GateName::StaleThresholdOverride,
        input.stale_threshold_override.clone(),
    );
    gates.insert_if(
        GateName::HealthUnmatchedCoverage,
        input.unmatched_coverage.clone(),
    );

    // With `--min-severity` the findings gate IS the severity gate, recorded
    // above under its own name.
    if input.min_severity.is_none() {
        gates.insert(
            GateName::HealthFindings,
            health_findings_outcome(input.blocking_findings, true),
        );
    }

    finish(gates, input.report_only || advisory)
}

/// The wire spelling of a severity floor, for `threshold_label`.
const fn severity_floor_label(severity: fallow_output::FindingSeverity) -> &'static str {
    match severity {
        fallow_output::FindingSeverity::Moderate => "moderate",
        fallow_output::FindingSeverity::High => "high",
        fallow_output::FindingSeverity::Critical => "critical",
    }
}

/// Evidence for the audit envelope, including gates supplied by the host.
pub struct AuditGateInputs<'a> {
    /// Verdict of the audit comparison.
    pub verdict: GateStatus,
    /// At least one section loaded a baseline.
    pub loaded_any_baseline: bool,
    /// Evidence of the semantic pass.
    pub type_aware_meta: Option<&'a fallow_types::envelope::TypeAwareMeta>,
    /// The semantic companion was unavailable.
    pub type_aware_sidecar_missing: bool,
    /// Parse failures in the selected sections.
    pub parse_error: Option<GateOutcome>,
    /// A change weakened the checks.
    pub guardrail_weakening: Option<GateOutcome>,
    /// A saved baseline grew.
    pub growth: Option<GateOutcome>,
}

/// A change-scoped audit cannot judge a full-project baseline.
pub fn audit_gate_outcomes(input: AuditGateInputs<'_>, advisory: bool) -> Option<GateOutcomes> {
    let AuditGateInputs {
        verdict,
        loaded_any_baseline,
        type_aware_meta,
        type_aware_sidecar_missing,
        parse_error,
        guardrail_weakening,
        growth,
    } = input;
    let mut gates = GateOutcomes::new();
    gates.insert(GateName::AuditVerdict, GateOutcome::new(verdict, true));
    gates.insert_if(GateName::GuardrailWeakening, guardrail_weakening);
    gates.insert_if(
        GateName::TypeAwareRequire,
        type_aware_meta_outcome(type_aware_meta),
    );
    gates.insert_if(
        GateName::TypeAwareUnresolvedTypes,
        meta_unresolved_types_outcome(type_aware_meta),
    );
    gates.insert_if(
        GateName::TypeAwareFallback,
        type_aware_fallback_outcome(type_aware_sidecar_missing),
    );
    gates.insert_if(GateName::ParseError, parse_error);
    gates.insert_if(GateName::BaselineGrowth, growth);
    if loaded_any_baseline {
        gates.insert(
            GateName::StaleBaseline,
            GateOutcome::new(GateStatus::Skipped, false),
        );
    }
    finish(gates, advisory)
}

/// What the sections of a bare `fallow` run concluded, for
/// [`combined_gate_outcomes`].
pub struct CombinedGateInputs<'a> {
    /// The regression outcome of the dead-code section.
    pub regression: Option<&'a RegressionOutcome>,
    /// The baselines each section loaded: dead code, duplication, health.
    pub baselines: [Option<fallow_output::BaselineStaleness>; 3],
    /// `--fail-on-stale-baseline`.
    pub fail_on_stale_baseline: bool,
    /// The type-aware completeness gate when the run requested it: whether
    /// it failed.
    pub type_aware_failed: Option<bool>,
    /// The metadata of the type-aware pass of each section that ran one.
    pub type_aware_metas: Vec<&'a fallow_types::envelope::TypeAwareMeta>,
    /// No type-aware sidecar was found for the dead-code section. See
    /// [`type_aware_fallback_outcome`].
    pub type_aware_sidecar_missing: bool,
    /// Clone results when the duplication section ran.
    pub duplication: Option<crate::duplication::CloneMeasurement>,
    /// The number of findings at `error` severity in the dead-code section,
    /// when it ran.
    pub error_findings: Option<usize>,
    /// The number of findings in the health section whose `complexity-*`
    /// rule is `error`, when it ran.
    pub health_blocking_findings: Option<usize>,
    /// The coverage-gap gate of the health section when the `coverage-gap`
    /// rule is `error`: whether the run has gaps.
    pub health_coverage_gaps: Option<bool>,
    /// The `parse-error` gate, when it is armed. The combined run applies it
    /// in every output format, so it keeps `enforced: true`.
    pub parse_error: Option<GateOutcome>,
}

/// All formats use the same section gates.
pub fn combined_gate_outcomes(
    input: &CombinedGateInputs<'_>,
    growth: Option<GateOutcome>,
    advisory: bool,
) -> Option<GateOutcomes> {
    let mut gates = GateOutcomes::new();
    gates.insert_if(
        GateName::Regression,
        regression_outcome(input.regression, true),
    );
    gates.insert_if(
        GateName::StaleBaseline,
        merged_stale_baseline_outcome(&input.baselines, input.fail_on_stale_baseline),
    );
    gates.insert_if(GateName::BaselineGrowth, growth);
    if let Some(failed) = input.type_aware_failed {
        gates.insert(
            GateName::TypeAwareRequire,
            GateOutcome::new(status_of(failed), true),
        );
    }
    gates.insert_if(
        GateName::TypeAwareUnresolvedTypes,
        unresolved_types_outcome(
            input.type_aware_failed.is_some(),
            input.type_aware_metas.iter().copied(),
        ),
    );
    gates.insert_if(
        GateName::TypeAwareFallback,
        type_aware_fallback_outcome(input.type_aware_sidecar_missing),
    );
    gates.insert_if(GateName::ParseError, input.parse_error.clone());
    if let Some(measurement) = input.duplication {
        add_clone_gates(&mut gates, measurement);
    }
    if let Some(error_findings) = input.error_findings {
        gates.insert(
            GateName::ErrorSeverityFindings,
            error_severity_outcome(error_findings, true),
        );
    }
    if let Some(blocking) = input.health_blocking_findings {
        gates.insert(
            GateName::HealthFindings,
            health_findings_outcome(blocking, true),
        );
    }
    if let Some(has_gaps) = input.health_coverage_gaps {
        gates.insert(
            GateName::HealthCoverageGaps,
            GateOutcome::new(status_of(has_gaps), true),
        );
    }
    finish(gates, advisory)
}

/// One stale-baseline verdict for several loaded baselines: `fail` when any
/// baseline trips, else `pass` when any was judged, else the first stand-down.
pub(crate) fn merged_stale_baseline_outcome(
    baselines: &[Option<fallow_output::BaselineStaleness>],
    fail_on_stale_baseline: bool,
) -> Option<GateOutcome> {
    let outcomes: Vec<GateOutcome> = baselines
        .iter()
        .filter_map(|staleness| stale_baseline_outcome(staleness.as_ref(), fail_on_stale_baseline))
        .collect();
    let judged = |status: GateStatus| {
        outcomes
            .iter()
            .find(|outcome| outcome.status == status)
            .cloned()
    };
    judged(GateStatus::Fail)
        .or_else(|| judged(GateStatus::Pass))
        .or_else(|| outcomes.first().cloned())
}

pub(super) fn apply_regression(
    output: &mut fallow_output::runtime_output::DeadCodeProgrammaticOutput,
    request: &RegressionOptions,
    resolved: &crate::programmatic::ProgrammaticAnalysisContext,
    scope: &CountScope,
    files: &[std::path::PathBuf],
    advisory: bool,
) -> Result<(), fallow_output::ProgrammaticError> {
    let report = &mut output.output;
    let scoped = !files.is_empty()
        || resolved.changed_since().is_some()
        || resolved.workspace().is_some()
        || resolved.changed_workspaces().is_some()
        || !report.package_baselines.is_empty();
    let outcome = if scoped {
        RegressionOutcome::Skipped {
            reason: SCOPED_REGRESSION,
        }
    } else {
        let path = output.root.join(&request.regression_baseline);
        let invalid = |message: String| {
            fallow_output::ProgrammaticError::new(message, 2)
                .with_context("regression_baseline")
                .with_code("FALLOW_REGRESSION_BASELINE_INVALID")
        };
        use baseline::LoadError;
        let baseline = baseline::load(Some(&output.root), &path).map_err(|error| {
            let reason = match error {
                LoadError::Read(error) => error.to_string(),
                LoadError::RemovedKey(hint) => hint.to_owned(),
                LoadError::MissingVersion => "missing schema_version".to_owned(),
                LoadError::Parse(position) => position,
                LoadError::Version(version, _) => format!("unsupported schema version {version}"),
            };
            invalid(format!(
                "invalid regression baseline '{}': {reason}",
                path.display()
            ))
        })?;
        let current = report
            .meta
            .as_ref()
            .and_then(|m| m.type_aware.as_ref())
            .and_then(|m| m.identity.clone())
            .unwrap_or_default();
        let fields = baseline.analysis_identity.incompatible_fields(&current);
        if !fields.is_empty() {
            return Err(invalid(format!(
                "regression baseline has an incompatible analysis identity in: {}",
                fields.join(", ")
            )));
        }
        let counts = baseline
            .dead_code
            .ok_or_else(|| invalid("regression baseline has no dead_code data".into()))?;
        scope
            .compare(
                &report.results,
                counts,
                baseline.count_settings.as_deref(),
                request.tolerance,
                false,
            )
            .map_err(|message| {
                invalid(format!(
                    "{message} Save new counts with --save-regression-baseline."
                ))
            })?
    };
    report.regression = Some(regression_output(&outcome));
    report.gate_outcomes.get_or_insert_default().insert_if(
        GateName::Regression,
        regression_outcome(Some(&outcome), !advisory),
    );
    if scoped {
        output.exit_code = 2;
    } else {
        output.exit_code = output
            .exit_code
            .max(exit_code(report.gate_outcomes.as_ref()));
    }
    Ok(())
}
/// Reason for a skipped project-wide comparison.
pub const SCOPED_REGRESSION: &str = "--changed-since or --workspace is active; regression check skipped \
                      (counts not comparable to full-project baseline)";

/// Return true when `health-min-score` stood down because a penalty was not fully measured.
#[must_use]
pub fn min_score_unjudged(gates: Option<&GateOutcomes>) -> bool {
    gates
        .and_then(|gates| gates.get(&GateName::HealthMinScore))
        .is_some_and(|gate| gate.status == GateStatus::Skipped && gate.observed.is_some())
}

/// Whether the run cannot judge the loaded baseline. An armed stale-baseline
/// gate then fails the run with exit code 2, because the required comparison
/// did not happen.
#[must_use]
pub const fn baseline_unjudged(
    baseline: &fallow_output::BaselineStaleness,
    less_complete: bool,
) -> bool {
    less_complete || (baseline.change_scoped && baseline.baseline_entries > 0)
}

pub(super) fn status_with_baseline(
    gates: Option<&GateOutcomes>,
    baseline: Option<&fallow_output::BaselineStaleness>,
    enforce: bool,
) -> u8 {
    if enforce && baseline.is_some_and(|baseline| baseline_unjudged(baseline, false)) {
        return 2;
    }
    exit_code(gates)
}

/// Exit status for the enforced verdicts of a completed analysis.
#[must_use]
pub fn exit_code(gates: Option<&GateOutcomes>) -> u8 {
    let Some(gates) = gates else { return 0 };
    GateName::ALL
        .into_iter()
        .filter(|name| gates.get(name).is_some_and(GateOutcome::fails_run))
        .map(GateName::failure_code)
        .max()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
