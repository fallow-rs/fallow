//! Health reports that need gate verdicts or the semantic companion.

use super::super::{ProgrammaticResult, config_baselines, programmatic_health_error};
use crate::health::{HealthExecutionFlags, HealthGateFlags, HealthScopeInputs, HealthSeams};
use crate::programmatic::analysis_context::{
    changed_files_for_run, resolve_programmatic_analysis_context, workspace_roots_for_workspaces,
};
use crate::programmatic::run::{self, ProgrammaticEntry, resolve_programmatic_run};
use crate::programmatic::{self, ComplexityOptions, ProgrammaticError};
use fallow_output::runtime_output::HealthProgrammaticOutput;
use fallow_types::envelope::TypeAwareMeta;
use std::path::PathBuf;

/// A coupling-only request omits the default complexity and score sections.
#[must_use]
pub fn with_type_coupling(
    sections: crate::health::DerivedHealthSections,
    requested: bool,
) -> crate::health::DerivedHealthSections {
    use crate::health::DerivedHealthSections as Sections;
    if requested && !sections.contains(Sections::ANY_SECTION) {
        Sections::NONE.with(Sections::ANY_SECTION)
    } else {
        sections
    }
}

/// The host provides the verified companion client.
pub type TypeCoupling = fn(
    &fallow_config::ResolvedConfig,
    &[PathBuf],
    fallow_config::TypeAwareRequire,
) -> Result<TypeAwareMeta, ProgrammaticError>;

/// Health selection and comparison inputs for one standalone report.
#[derive(Debug, Clone, Default)]
pub struct HealthReportOptions {
    /// Project, scope and complexity settings.
    pub complexity: ComplexityOptions,
    /// Lowest acceptable health score.
    pub min_score: Option<f64>,
    /// Lowest severity that can block the run.
    pub min_severity: Option<fallow_output::FindingSeverity>,
    /// Read changes from this file instead of Git.
    pub churn_file: Option<PathBuf>,
    /// Write the health snapshot to this path.
    pub save_snapshot: Option<PathBuf>,
    /// Compare with this snapshot. Implies trend output.
    pub trend_from: Option<PathBuf>,
    /// Compare with the newest snapshot.
    pub trend: bool,
    /// Report shallow directories.
    pub shallow_directories: bool,
    /// Request the semantic coupling analysis.
    pub type_coupling: bool,
    /// Host callback for the verified semantic companion.
    pub companion: Option<TypeCoupling>,
    /// Group keys or patterns to keep.
    pub group_filter: Option<Vec<String>>,
}

/// Options accepted by the standalone health runner.
pub trait HealthRequest {
    /// Analyze one project and keep the verdicts with the findings.
    fn execute_health(&self) -> ProgrammaticResult<HealthProgrammaticOutput>;
}

impl HealthRequest for ComplexityOptions {
    fn execute_health(&self) -> ProgrammaticResult<HealthProgrammaticOutput> {
        if self.analysis.gates.group_by.is_some() {
            return run_health_report(&HealthReportOptions {
                complexity: self.clone(),
                ..Default::default()
            });
        }
        super::super::run_health_with_runner(self, &super::super::EngineHealthRunner)
    }
}

impl HealthRequest for HealthReportOptions {
    fn execute_health(&self) -> ProgrammaticResult<HealthProgrammaticOutput> {
        run_health_report(self)
    }
}

/// Validate `--min-score` / `HealthReportOptions::min_score` at the programmatic
/// boundary. Rejects non-finite values and values outside `0.0..=100.0`, and
/// normalizes `-0.0` to `0.0`.
pub fn validate_min_score(min_score: Option<f64>) -> ProgrammaticResult<Option<f64>> {
    match min_score {
        Some(value) if !value.is_finite() || !(0.0..=100.0).contains(&value) => {
            Err(ProgrammaticError::new(
                format!(
                    "Invalid min_score: must be a finite number between 0 and 100 (got {value})"
                ),
                2,
            ))
        }
        Some(0.0) => Ok(Some(0.0)),
        other => Ok(other),
    }
}

fn run_health_report(
    request: &HealthReportOptions,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    let min_score = validate_min_score(request.min_score)?;
    let options = &request.complexity;
    programmatic::validate_complexity_options(options)?;
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        resolved.ensure_not_cancelled("health analysis")?;
        let run = resolve_programmatic_run(&options.analysis, &ProgrammaticEntry::Health)?;
        let health = run::runnable(&run, fallow_config::PlannedAnalysis::Health)?;
        config_baselines::load_run_baselines(
            &resolved,
            run.config(),
            config_baselines::BaselineLoad {
                readers: config_baselines::BaselineReaders {
                    dead_code: false,
                    health: true,
                    duplication: false,
                },
                explicit_dead_code: None,
            },
        )?;
        let settings = &options.analysis.gates;
        let (mut opts, type_aware) =
            execution_options(request, min_score, &resolved, &run, health.config())?;
        let trend_from = request
            .trend_from
            .as_ref()
            .map(|path| resolved.root().join(path));
        opts.trend_from = trend_from.as_deref();
        let map_err = |error| programmatic_health_error("health", error);
        let prepared =
            programmatic::prepare_health_pipeline(&opts, health.config().clone(), health, 0.0)
                .map_err(|error| ProgrammaticError::new(error.to_string(), 2))?;
        let scope = HealthScopeInputs {
            changed_files: changed_files_for_run(&resolved)?,
            diff_index: resolved.diff_index(),
            ws_roots: workspace_roots_for_workspaces(
                &resolved,
                &prepared.workspaces,
                &prepared.config.ignore_workspaces,
            )?,
            group_resolver: settings
                .group_by
                .map(|mode| super::grouping::for_config(mode, &prepared.config))
                .transpose()?,
        };
        resolved.measure_changed_since_scope(prepared.files.iter().map(|file| file.path.as_path()));
        let host_provider = options.analysis.runtime_coverage_provider.map(|analyze| {
            programmatic::extensions::HostCoverageProvider {
                analyze,
                cancellation: options.analysis.cancellation.as_deref(),
            }
        });
        let provider: &dyn crate::health::RuntimeCoverageProvider = match host_provider.as_ref() {
            Some(provider) => provider,
            None => &programmatic::extensions::ExtensionCoverageProvider,
        };
        let seams = HealthSeams {
            runtime_coverage_provider: Some(provider),
            note_graph_structure: &|_, _| {},
        };
        let (mut result, _) =
            programmatic::execute_health_pipeline(&opts, prepared, scope, &seams, None)
                .map_err(map_err)?;
        resolved.ensure_not_cancelled("health report")?;
        result.type_aware_meta = type_aware;
        let run = super::super::programmatic_health_run_from_engine_result(
            result,
            &resolved,
            &opts.gates,
        );
        Ok(super::super::assemble_health_programmatic_output(
            options, run,
        ))
    })
}

fn execution_options<'a>(
    request: &'a HealthReportOptions,
    min_score: Option<f64>,
    resolved: &'a programmatic::ProgrammaticAnalysisContext,
    run: &crate::resolved_run::ResolvedRun,
    config: &fallow_config::ResolvedConfig,
) -> ProgrammaticResult<(
    crate::health::HealthExecutionOptions<'a>,
    Option<TypeAwareMeta>,
)> {
    let options = &request.complexity;
    let settings = &options.analysis.gates;
    let mut sections = programmatic::options::complexity_section_options(options);
    use programmatic::ComplexitySectionOptions as Sections;
    let trend = request.trend || request.trend_from.is_some();
    sections = sections
        .with_value(Sections::TYPE_COUPLING, request.type_coupling)
        .with_value(Sections::TREND, trend)
        .with_value(Sections::SCORE_GATE, min_score.is_some())
        .with_value(
            Sections::SNAPSHOT_REQUESTED,
            request.save_snapshot.is_some(),
        )
        .with_value(Sections::SHALLOW_DIRECTORIES, request.shallow_directories);
    let derived = programmatic::derive_complexity_sections(&sections);
    use programmatic::DerivedComplexityOptions as Derived;
    let mut execution = programmatic::derive_complexity_run_options(options);
    execution.sections = derived;
    let mut opts = super::super::health_execution_options(resolved, options, &execution);
    opts.flags = opts
        .flags
        .with(HealthExecutionFlags::STANDALONE)
        .with_value(HealthExecutionFlags::TREND, trend);
    opts.gates.min_score = min_score;
    opts.gates.min_severity = request.min_severity;
    opts.output = fallow_config::OutputFormat::Json;
    opts.group_by = settings.group_by;
    opts.gates = standalone_gate_options_for_config(&opts.gates, config);
    opts.group_filter = request.group_filter.as_deref();
    opts.churn_file = request.churn_file.as_deref();

    opts.save_snapshot = request
        .save_snapshot
        .as_ref()
        .map(|path| resolved.root().join(path));
    let map_err = |error| programmatic_health_error("health", error);
    crate::health::validate_health_churn_file(&opts).map_err(map_err)?;
    let semantic = super::super::type_aware_config::resolved_options(run)?;
    let enabled = semantic.requested();
    let type_aware = if request.type_coupling
        || (enabled && request.min_severity.is_none() && !derived.contains(Derived::ANY_SECTION))
    {
        if !enabled {
            return Err(ProgrammaticError::new(
                "--type-coupling requires --type-aware or typeAware.enabled in config",
                2,
            ));
        }
        let meta = type_coupling_meta(request.companion, config, &semantic)?;
        opts.analysis_identity = meta.identity.clone().unwrap_or_default();
        Some(meta)
    } else {
        None
    };
    Ok((opts, type_aware))
}

/// Query the verified semantic companion for type coupling, degrade errors
/// under `best-effort`, and record the required completeness policy.
pub(in crate::programmatic::runtime) fn type_coupling_meta(
    companion: Option<TypeCoupling>,
    config: &fallow_config::ResolvedConfig,
    semantic: &programmatic::TypeAwareOptions,
) -> ProgrammaticResult<TypeAwareMeta> {
    let companion = companion.ok_or_else(|| {
        ProgrammaticError::new("Type coupling requires a semantic companion", 2)
            .with_code(run::TYPE_AWARE_CONFIG_UNSUPPORTED)
    })?;
    let projects = &semantic.projects;
    let require = semantic.require;
    let mut meta = companion(config, projects, require)
        .or_else(|error| super::semantic::degrade(error, &config.root, require, false))?;
    meta.required_completeness = Some(require.into());
    Ok(meta)
}

use super::stale_threshold_override;
use crate::health::{HealthAnalysisResult, HealthGateOptions};
/// Resolve the command overrides and the project gate settings.
pub fn standalone_gate_options<R>(
    opts: &HealthGateOptions,
    result: &HealthAnalysisResult<R>,
) -> crate::health::HealthGateOptions {
    standalone_gate_options_for_config(opts, &result.config)
}

fn standalone_gate_options_for_config(
    opts: &HealthGateOptions,
    config: &fallow_config::ResolvedConfig,
) -> HealthGateOptions {
    HealthGateOptions {
        flags: opts
            .flags
            .with_value(
                HealthGateFlags::FAIL_ON_PARSE_ERROR,
                config.fail_on_parse_error(),
            )
            .with_value(
                HealthGateFlags::FAIL_ON_UNMATCHED_COVERAGE,
                opts.flags
                    .contains(HealthGateFlags::FAIL_ON_UNMATCHED_COVERAGE)
                    || config.health.fail_on_unmatched_coverage,
            ),
        stale_threshold_override: opts
            .stale_threshold_override
            .or(config.health.fail_on_stale_threshold_override),
        ..*opts
    }
}

/// Measure the gates against the same report that the host renders.
pub fn inputs<'a, R>(
    result: &'a HealthAnalysisResult<R>,
    options: &HealthGateOptions,
) -> super::HealthGateInputs<'a> {
    super::HealthGateInputs {
        report_only: options.flags.contains(HealthGateFlags::REPORT_ONLY),
        min_score: options.min_score.map(|threshold| {
            (
                threshold,
                result
                    .report
                    .health_score
                    .as_ref()
                    .map(|score| super::ScoreRange {
                        score: score.score,
                        lowest: crate::vital_signs::lowest_score(
                            score.score,
                            result.unmeasured_score_points,
                        ),
                    }),
            )
        }),
        min_severity: options
            .min_severity
            .map(|floor| (floor, result.findings_gate.blocking_at_or_above(floor))),
        coverage_gaps: result
            .should_fail_on_coverage_gaps
            .then_some(result.coverage_gaps_has_error_findings),
        runtime_coverage: result
            .report
            .runtime_coverage
            .is_some()
            .then(|| has_failing_runtime_coverage(result)),
        baseline_staleness: result.report.summary.baseline_staleness.as_ref(),
        fail_on_stale_baseline: options
            .flags
            .contains(HealthGateFlags::FAIL_ON_STALE_BASELINE),
        blocking_findings: blocking_findings_count(result),
        type_aware_meta: result.type_aware_meta.as_ref(),
        parse_error: health_parse_error_outcome(result, options),
        stale_threshold_override: health_stale_threshold_override_outcome(result, options),
        unmatched_coverage: unmatched_coverage_outcome(result, options),
    }
}

/// The `stale-threshold-override` gate of a health run, `None` unless the
/// gate is armed. Built with `enforced: true`; the gate builder clamps it
/// under `--report-only`.
fn health_stale_threshold_override_outcome<R>(
    result: &HealthAnalysisResult<R>,
    options: &HealthGateOptions,
) -> Option<fallow_output::GateOutcome> {
    let level = options
        .stale_threshold_override
        .and_then(fallow_config::FailOnStaleThresholdOverride::level);
    let verdict = level.and_then(|level| stale_threshold_override::result_verdict(result, level));
    stale_threshold_override::outcome(level, verdict.as_ref(), true)
}

/// The unmatched-coverage gate of a health run, `None` unless it is armed.
/// Built with `enforced: true`; the gate builder clamps it under
/// `--report-only`. Without a coverage map, the gate fails and compares no
/// number.
pub fn unmatched_coverage_outcome<R>(
    result: &HealthAnalysisResult<R>,
    options: &HealthGateOptions,
) -> Option<fallow_output::GateOutcome> {
    use fallow_output::{GateOutcome, GateStatus};

    if !options
        .flags
        .contains(HealthGateFlags::FAIL_ON_UNMATCHED_COVERAGE)
    {
        return None;
    }
    // The engine fills `crap_unmatched` whenever the gate is armed and a
    // coverage map is loaded, so an absent list means that no map was loaded.
    if result.report.crap_unmatched.is_none() {
        return Some(GateOutcome::new(GateStatus::Fail, true));
    }
    let unmatched = gated_unmatched_functions(&result.report).count();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a function count never approaches the f64 integer limit"
    )]
    let observed = unmatched as f64;
    Some(GateOutcome::measured(
        super::status_of(unmatched > 0),
        true,
        observed,
        0.0,
    ))
}

/// The `crap_unmatched` entries that the unmatched-coverage gate counts. An
/// Angular template unit can never match a coverage map, so it does not count.
pub fn gated_unmatched_functions(
    report: &fallow_output::HealthReport,
) -> impl Iterator<Item = &fallow_output::CrapUnmatchedFunction> {
    report
        .crap_unmatched
        .iter()
        .flatten()
        .filter(|function| function.reason != fallow_output::CrapUnmatchedReason::TemplateInherited)
}

/// The `parse-error` gate of a health run, `None` unless this print owns the
/// gate and the gate is armed. Built with `enforced: true`; the gate builder
/// clamps it under `--report-only`.
fn health_parse_error_outcome<R>(
    result: &HealthAnalysisResult<R>,
    options: &HealthGateOptions,
) -> Option<fallow_output::GateOutcome> {
    super::parse_error_outcome(
        options.flags.contains(HealthGateFlags::FAIL_ON_PARSE_ERROR),
        true,
        &super::parse_degraded_files(&result.config.root, &result.workspace_diagnostics),
    )
}

/// Health findings with error severity for the default gate.
///
/// The gate counts complexity findings and invalid comments before `--top`
/// and section selection limit the lists. Output format does not affect the verdict.
pub fn blocking_findings_count<R>(result: &HealthAnalysisResult<R>) -> usize {
    result.findings_gate.blocking()
        + result
            .report
            .styling_findings
            .iter()
            .filter(|finding| finding.blocks())
            .count()
}

fn has_failing_runtime_coverage<R>(result: &HealthAnalysisResult<R>) -> bool {
    // Signals cover every finding left after the baseline, before `--top`.
    result
        .report
        .runtime_coverage
        .as_ref()
        .is_some_and(|report| {
            report
                .signals
                .contains(&fallow_output::RuntimeCoverageSignal::ColdCodeDetected)
        })
}

#[cfg(test)]
mod min_score_tests {
    use super::*;

    #[test]
    fn run_health_report_rejects_non_finite_and_out_of_range_min_score() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"min-score-api","main":"src/index.ts"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/index.ts"),
            "export function ok(): number { return 1; }\n",
        )
        .unwrap();

        for invalid in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, -1.0, 101.0] {
            let mut request = HealthReportOptions::default();
            request.complexity.analysis.root = Some(dir.path().to_path_buf());
            request.min_score = Some(invalid);
            let err = run_health_report(&request)
                .expect_err(&format!("min_score {invalid:?} must be rejected"));
            assert_eq!(err.exit_code, 2, "min_score {invalid:?}: {err:?}");
        }

        for valid in [0.0, -0.0, 100.0] {
            let mut request = HealthReportOptions::default();
            request.complexity.analysis.root = Some(dir.path().to_path_buf());
            request.min_score = Some(valid);
            let output = run_health_report(&request)
                .unwrap_or_else(|err| panic!("min_score {valid:?} must succeed: {err:?}"));
            let gate = output
                .gate_outcomes
                .as_ref()
                .expect("gate outcomes")
                .get(&fallow_output::GateName::HealthMinScore)
                .expect("health-min-score gate outcome");
            let expected = if valid == 0.0 { 0.0 } else { valid };
            assert_eq!(gate.threshold, Some(expected));
            if valid == 0.0 {
                assert!(
                    !gate.threshold.unwrap().is_sign_negative(),
                    "-0.0 must normalize to 0.0"
                );
            }
        }
    }
}
