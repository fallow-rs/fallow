use crate::check::CheckFlags;
use crate::duplication::DuplicationFlags;
use fallow_engine::health::HealthGateFlags;
use fallow_engine::programmatic::{CheckDuplicationSchedule, CombinedPlan};
use std::process::ExitCode;
use std::time::Instant;

use fallow_config::{
    ConfigKey, OutputFormat, PlannedAnalysis, ProductionAnalysis, RunCommand, RunRequest,
};

use crate::AnalysisKind;
use crate::check::{
    ArchitectureSelection, CheckOptions, CheckResult, FindingFilters, TraceOptions, WalkedFilesSlot,
};
use crate::duplication::{DuplicationOptions, DuplicationOverrides, DuplicationResult};
use crate::health::{HealthOptions, HealthResult};
use crate::regression;
use crate::report;

mod impact;
mod orientation;
mod output;
pub mod report_probes;
mod shared_parse;

pub use orientation::print_entry_point_summary;

use impact::{record_combined_cache_state, record_combined_impact};
use output::{handle_regression_and_summary, print_combined_exit_reason, print_combined_report};
pub use shared_parse::CombinedDuplicationOnParse;

fallow_types::flag_set! {
    /// Flags for [`CombinedOptions`].
    pub(crate) struct CombinedFlags {
        NO_CACHE,
        QUIET,
        ALLOW_REMOTE_EXTENDS,
        FAIL_ON_FINDINGS,
        /// `--no-package-baselines`: ignore `workspaces.changedSince` for this run.
        NO_PACKAGE_BASELINES,
        HEALTH_BASELINE_MODE_EXPLICIT,
        /// Fail the run when a loaded baseline of any sub-pass has entries that
        /// match nothing.
        FAIL_ON_STALE_BASELINE,
        PRODUCTION,
        EXPLAIN,
        EXPLAIN_SKIPPED,
        PERFORMANCE,
        SUMMARY,
        RUN_CHECK,
        RUN_DUPLICATION,
        RUN_HEALTH,
        INCLUDE_ENTRY_EXPORTS,
        /// Keep the export and member findings of unused files (`--show-cascade`).
        SHOW_CASCADE,
        /// `--fail-on-parse-error`. The combined run applies the `parse-error`
        /// gate once over the dead-code and health sections, in every format.
        FAIL_ON_PARSE_ERROR,
    }
}

pub struct CombinedOptions<'a> {
    pub root: &'a std::path::Path,
    pub config_path: &'a Option<std::path::PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: CombinedFlags,
    pub threads: usize,
    pub sarif_file: Option<&'a std::path::Path>,
    pub changed_since: Option<&'a str>,
    pub baseline: Option<&'a std::path::Path>,
    pub save_baseline: Option<&'a std::path::Path>,
    /// The duplication baseline (`baselines.duplication`), applied as standalone
    /// `duplication --baseline` applies it.
    pub duplication_baseline: Option<&'a std::path::Path>,
    /// The health baseline (`baselines.health`), applied as standalone
    /// `health --baseline` applies it.
    pub health_baseline: Option<&'a std::path::Path>,
    pub health_baseline_mode: fallow_engine::baseline::HealthBaselineMode,
    pub production_dead_code: Option<bool>,
    pub production_health: Option<bool>,
    pub production_duplication: Option<bool>,
    /// The resolved run of the bare `fallow` command. Each analysis reads its
    /// config and production mode from it.
    pub run: &'a fallow_engine::resolved_run::ResolvedRun,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    pub group_by: Option<crate::GroupBy>,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [std::path::PathBuf],
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    /// Which dead-code findings the run reports (`--only-analyses architecture`,
    /// `--skip-analyses architecture`).
    pub architecture: ArchitectureSelection,
    pub coverage: Option<&'a std::path::Path>,
    pub coverage_root: Option<&'a std::path::Path>,
    /// Positional `[PATH]` scope from bare `fallow [PATH]`: root-joined
    /// absolute file or directory inside the root, threaded into the
    /// check/duplication/health sub-pipelines. `None` means whole-project scope.
    pub scope: Option<std::path::PathBuf>,
    pub regression_opts: regression::RegressionOpts<'a>,
}

/// Resolve which analyses to run based on --only-analyses/--skip-analyses flags.
/// Precondition: only and skip must not both be non-empty (validated in main.rs).
///
/// `architecture` reports a part of the dead-code analysis, so `--only-analyses
/// architecture` runs that analysis. See [`resolve_architecture_selection`].
pub fn resolve_analyses(only: &[AnalysisKind], skip: &[AnalysisKind]) -> (bool, bool, bool) {
    let (only, skip) = planned_lists(fallow_config::CommandKind::Combined, only, skip);
    let request = RunRequest::from_lists(RunCommand::Combined, &only, &skip);
    (
        request.requested(PlannedAnalysis::DeadCode),
        request.requested(PlannedAnalysis::Duplication),
        request.requested(PlannedAnalysis::Health),
    )
}

/// Dead code and architecture share one graph pass. Bare runs skip the
/// pass only when both reports are disabled. Audit has one shared gate.
pub fn planned_lists(
    command: fallow_config::CommandKind,
    only: &[AnalysisKind],
    skip: &[AnalysisKind],
) -> (Vec<PlannedAnalysis>, Vec<PlannedAnalysis>) {
    let selection = analysis_selection(command, only, skip);
    (selection.only, selection.skip)
}

pub fn analysis_selection(
    command: fallow_config::CommandKind,
    only: &[AnalysisKind],
    skip: &[AnalysisKind],
) -> fallow_engine::programmatic::AnalysisSelection {
    use fallow_engine::programmatic::{AnalysisKind as Kind, AnalysisSelection};
    let names = |list: &[AnalysisKind]| {
        list.iter()
            .map(|kind| match kind {
                AnalysisKind::DeadCode => Kind::DeadCode,
                AnalysisKind::Duplication => Kind::Duplication,
                AnalysisKind::Health => Kind::Health,
                AnalysisKind::Architecture => Kind::Architecture,
            })
            .collect::<Vec<_>>()
    };
    AnalysisSelection::from_lists(command, &names(only), &names(skip))
}

/// Which analyses the bare `fallow` run executes.
#[derive(Clone, Copy)]
pub struct BareAnalyses {
    pub run_check: bool,
    pub run_duplication: bool,
    pub run_health: bool,
}

/// Read the active analyses from the plan for a combined run or audit.
pub fn bare_analyses(plan: fallow_config::RunPlan) -> BareAnalyses {
    BareAnalyses {
        run_check: plan.dead_code.runs(),
        run_duplication: plan.duplication.runs(),
        run_health: plan.health.runs(),
    }
}

/// The pending run of a bare `fallow` invocation and its analyses. The plan
/// needs the run, so a config that fails validation stops the bare run here,
/// before its flag checks.
pub fn begin_bare_run(
    dispatch: &crate::DispatchContext<'_>,
) -> Result<(crate::cli_production::PendingRun, BareAnalyses), ExitCode> {
    let pending = dispatch.begin_run()?;
    let plan = crate::cli_production::run_plan(dispatch.checked_run(&pending)?);
    let analyses = bare_analyses(plan);
    Ok((pending, analyses))
}

/// Select the requested report from the shared analysis.
pub fn resolve_architecture_selection(
    only: &[AnalysisKind],
    skip: &[AnalysisKind],
) -> ArchitectureSelection {
    analysis_selection(fallow_config::CommandKind::Combined, only, skip).architecture
}

pub fn run_combined(opts: &CombinedOptions<'_>) -> ExitCode {
    if let Some(code) = refuse_badge_for_combined_run(opts) {
        return code;
    }
    // Combined saves through its dead-code sub-pass, which is the last step of a
    // full three-analysis run.
    if let Some(code) = crate::baseline_gate::refuse_save_before_analysis(
        opts.root,
        opts.save_baseline,
        fallow_engine::baseline::BaselineKind::DeadCode,
        opts.output,
    ) {
        return code;
    }
    let start = Instant::now();
    let _probes = report_probes::begin(&report_probe_request(opts));
    let CombinedResults {
        check: check_result,
        duplication: duplication_result,
        health: mut health_result,
    } = match execute_sections(opts, &FindingFilters::default(), true) {
        Ok(results) => results,
        Err(code) => return code,
    };
    if let Some(result) = health_result.as_mut() {
        crate::health::annotate_loaded_health_baseline(result, opts.health_baseline);
    }

    let total_elapsed = start.elapsed();
    finish_combined_run(
        opts,
        check_result.as_ref(),
        duplication_result.as_ref(),
        health_result.as_ref(),
        total_elapsed,
    )
}

/// The repository facts that the report of this run reads.
fn report_probe_request<'a>(opts: &'a CombinedOptions<'a>) -> report_probes::ProbeRequest<'a> {
    let duplication_off = crate::cli_production::run_plan(opts.run)
        .duplication
        .off_by(ConfigKey::DuplicationEnabled);
    report_probes::ProbeRequest {
        root: opts.root,
        plugin_base: opts.run.config().config_base(opts.root),
        next_steps: if matches!(opts.output, OutputFormat::Json)
            && crate::report::suggestions::suggestions_enabled()
        {
            report_probes::NextStepsProbes::Full
        } else {
            report_probes::NextStepsProbes::None
        },
        head: opts.flags.contains(CombinedFlags::RUN_CHECK)
            && opts.flags.contains(CombinedFlags::RUN_HEALTH)
            && impact::is_whole_project_run(opts, duplication_off),
        snapshot_impact: false,
    }
}

/// Only the health command can produce a badge.
fn refuse_badge_for_combined_run(opts: &CombinedOptions<'_>) -> Option<ExitCode> {
    matches!(opts.output, OutputFormat::Badge).then(|| {
        crate::error::emit_error_with_hint(
            "badge format is only supported for the health command",
            "run `fallow health --format badge`",
            crate::exit_codes::INVALID_INPUT,
            opts.output,
        )
    })
}

/// The unrendered results of the analyses a combined run selected.
pub type CombinedResults =
    fallow_engine::programmatic::CombinedResults<CheckResult, DuplicationResult, HealthResult>;

/// Run the selected analyses as `run_combined` does, but print nothing and
/// return the results. `fallow config baselines prune` reads them.
/// `dead_code_filters` are the rule filters of the dead-code analysis.
pub fn collect_combined_results(
    opts: &CombinedOptions<'_>,
    dead_code_filters: &FindingFilters,
) -> Result<CombinedResults, ExitCode> {
    execute_sections(opts, dead_code_filters, false)
}

fn execute_sections(
    opts: &CombinedOptions<'_>,
    dead_code_filters: &FindingFilters,
    report: bool,
) -> Result<CombinedResults, ExitCode> {
    opts.run
        .validate_type_aware_selection(
            opts.flags.contains(CombinedFlags::RUN_CHECK),
            opts.flags.contains(CombinedFlags::RUN_HEALTH),
        )
        .map_err(|message| crate::error::emit_input_error(&message, opts.output))?;
    let filters = FindingFilters {
        architecture_selection: opts.architecture,
        ..dead_code_filters.clone()
    };
    let trace_opts = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: report && opts.flags.contains(CombinedFlags::PERFORMANCE),
    };
    let plan = combined_plan(opts);
    let worker = crate::run_facts::Worker::capture();
    let check = |walked_files: &WalkedFilesSlot,
                 duplication: Option<&CombinedDuplicationOnParse<'_>>| {
        let options =
            build_combined_check_options(opts, &filters, &trace_opts, walked_files, duplication);
        worker.collect(|| {
            options
                .as_ref()
                .map(crate::check::execute_check)
                .transpose()
        })
    };
    let shared = plan.shared_walk(opts.run).map(|(walked, duplication)| {
        let adapter =
            CombinedDuplicationOnParse::new(build_combined_duplication_options(opts, duplication));
        adapter.set_walk(Some((walked.files().to_vec(), walked.symlinks().clone())));
        (WalkedFilesSlot::new(Some(walked)), adapter)
    });
    let shared_pass = shared.as_ref().map(|(files, duplication)| {
        move || {
            let check = check(files, Some(duplication))?;
            Ok((check, Some(duplication.finish()?)))
        }
    });
    // Both passes can fail, and each pass reports its error. The limit ends
    // before health, which runs only when both passes succeed.
    let single_error = std::cell::Cell::new(
        plan.contains(CombinedPlan::CHECK.with(CombinedPlan::DUPLICATION))
            .then(crate::error::SingleError::start),
    );
    fallow_engine::programmatic::run_combined(fallow_engine::programmatic::CombinedPasses {
        plan,
        shared: shared_pass.as_ref().map(|pass| pass as &_),
        check: &|| check(&WalkedFilesSlot::new(None), None),
        duplication: &|_| worker.collect(|| run_combined_duplication(opts)),
        finish: &|results| {
            drop(single_error.take());
            if report {
                record_combined_cache_state(opts, results.check.as_ref());
                print_combined_deferred_performance(
                    opts,
                    &mut results.check,
                    results.duplication.as_ref(),
                );
            }
            run_combined_health(
                opts,
                &mut results.check,
                &mut results.duplication,
                &mut results.health,
            )
        },
    })
}

fn build_combined_check_options<'a>(
    opts: &'a CombinedOptions<'a>,
    filters: &'a FindingFilters,
    trace_opts: &'a TraceOptions,
    walked_files: &'a WalkedFilesSlot,
    duplication_on_parse: Option<&'a CombinedDuplicationOnParse<'a>>,
) -> Option<CheckOptions<'a>> {
    if !opts.flags.contains(CombinedFlags::RUN_CHECK) {
        return None;
    }
    let run = runnable(opts, PlannedAnalysis::DeadCode)?;
    Some(CheckOptions {
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        json_style: opts.json_style,
        flags: fallow_types::flag_set!(CheckFlags {
            QUIET: opts.flags.contains(CombinedFlags::QUIET),
            FAIL_ON_FINDINGS: opts.flags.contains(CombinedFlags::FAIL_ON_FINDINGS),
            NO_PACKAGE_BASELINES: opts.flags.contains(CombinedFlags::NO_PACKAGE_BASELINES),
            USE_SHARED_DIFF_INDEX: true,
            FAIL_ON_STALE_BASELINE: opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
            EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
            INCLUDE_ENTRY_EXPORTS: opts.flags.contains(CombinedFlags::INCLUDE_ENTRY_EXPORTS),
            SHOW_CASCADE: opts.flags.contains(CombinedFlags::SHOW_CASCADE),
            FAIL_ON_PARSE_ERROR: opts.flags.contains(CombinedFlags::FAIL_ON_PARSE_ERROR),
            SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
            RETAIN_MODULES_FOR_HEALTH: opts.flags.contains(CombinedFlags::RUN_HEALTH),
            DEFER_PERFORMANCE: true,
            EXPLAIN_SKIPPED: opts.flags.contains(CombinedFlags::EXPLAIN_SKIPPED),
        }),
        filters,
        changed_since: opts.changed_since,
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        diff_index: None,
        baseline: opts.baseline,
        save_baseline: opts.save_baseline,
        // Combined mode writes the multi-run SARIF file once every selected analysis finishes.
        sarif_file: None,
        run,
        handover: crate::check::RunHandover {
            walked_files: Some(walked_files),
            duplication_on_parse: duplication_on_parse
                .map(|duplication| duplication as &dyn crate::check::DuplicationOnSharedParse),
            delta_base: None,
        },
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        group_by: opts.group_by,
        type_aware: opts.type_aware,
        type_aware_config_override: None,
        type_aware_projects: opts.type_aware_projects,
        type_aware_require: opts.type_aware_require,
        trace_opts,
        top: None,
        file: &[],
        scope: opts.scope.clone(),
        finding_ids: None,
        regression_opts: opts.regression_opts,
        analysis_snapshot: fallow_config::AnalysisSnapshot::Current,
        surface: crate::check::CheckSurface::DeadCode,
    })
}

fn combined_plan(opts: &CombinedOptions<'_>) -> CombinedPlan {
    CombinedPlan::new(
        production_modes(opts),
        opts.flags.contains(CombinedFlags::RUN_CHECK),
        opts.flags.contains(CombinedFlags::RUN_DUPLICATION),
        opts.flags.contains(CombinedFlags::RUN_HEALTH),
    )
}

fn check_duplication_schedule(opts: &CombinedOptions<'_>) -> CheckDuplicationSchedule {
    combined_plan(opts).schedule()
}

fn print_combined_deferred_performance(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
    duplication_result: Option<&DuplicationResult>,
) {
    if opts.flags.contains(CombinedFlags::PERFORMANCE)
        && let Some(check) = check_result
        && let Some(ref mut timings) = check.timings
    {
        timings.duplication_ms =
            duplication_result.map(|duplication| duplication.elapsed.as_secs_f64() * 1000.0);
        // Combined mode does not clock its report output, so no process spans.
        // In both schedules, the duplication pass runs beside dead-code stages.
        // Only when no helper thread can start does it run after them.
        report::print_performance(timings, None, true, opts.output, opts.json_style);
    }
}

fn finish_combined_run(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    duplication_result: Option<&DuplicationResult>,
    health_result: Option<&HealthResult>,
    total_elapsed: std::time::Duration,
) -> ExitCode {
    let gates = match print_combined_report(
        opts,
        check_result,
        duplication_result,
        health_result,
        total_elapsed,
    ) {
        Ok(gates) => gates,
        Err(code) => return code,
    };
    crate::gates::print_unresolved_types_note(
        gates.as_ref(),
        opts.flags.contains(CombinedFlags::QUIET),
    );
    let failed = gates.as_ref().filter(|gates| gates.fails_run());
    if let Some(outcome) = failed
        .and_then(|gates| gates.get(&fallow_output::GateName::ParseError))
        .filter(|outcome| outcome.fails_run())
    {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
    handle_regression_and_summary(
        failed.is_some(),
        opts,
        check_result,
        duplication_result,
        health_result,
    );
    if let Some(gates) = failed {
        print_combined_exit_reason(opts, check_result, gates);
    }
    let _ = record_combined_impact(opts, check_result, duplication_result, health_result);

    if failed.is_some() {
        crate::exit_codes::exit_gate_failed()
    } else {
        ExitCode::SUCCESS
    }
}

fn run_combined_health(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
    duplication_result: &mut Option<DuplicationResult>,
    health_result: &mut Option<HealthResult>,
) -> Result<(), ExitCode> {
    if !opts.flags.contains(CombinedFlags::RUN_HEALTH) {
        return Ok(());
    }
    let Some(health) = runnable(opts, PlannedAnalysis::Health) else {
        return Ok(());
    };

    let mut health_opts = build_health_opts(opts);
    if check_result.is_none() {
        let (config, config_ms) = crate::health::load_health_config_in(&health_opts, health)?;
        let resolved = crate::health::resolve_type_aware_health_options(
            &crate::health::TypeAwareHealthOptions {
                enabled: opts.type_aware,
                requested: false,
                unfiltered: true,
                projects: opts.type_aware_projects,
                require: opts.type_aware_require,
            },
            health,
            &config,
        )
        .map_err(|message| crate::error::emit_input_error(&message, opts.output))?;
        let mut degraded_meta = None;
        let semantic = if resolved.enabled {
            match fallow_type_aware::analyze_type_coupling(opts.root, &config, &resolved.projects) {
                Ok(outcome) => Some(outcome),
                Err(error) => {
                    degraded_meta = Some(crate::type_aware_degrade::degrade_or_fail(
                        &crate::type_aware_degrade::DegradeContext {
                            root: opts.root,
                            error: &error.to_string(),
                            failure_label: "Type-aware coupling failed",
                            require: resolved.require,
                            quiet: opts.flags.contains(CombinedFlags::QUIET),
                            output: opts.output,
                            refinable_lowered: false,
                        },
                    )?);
                    None
                }
            }
        } else {
            None
        };
        if let Some(identity) = semantic
            .as_ref()
            .and_then(|outcome| outcome.type_aware.meta.identity.clone())
        {
            health_opts.analysis_identity = identity;
        }
        let mut result =
            crate::health::execute_health_with_config(&health_opts, config, config_ms, health)?;
        result.type_aware_meta = semantic
            .map(|outcome| {
                let mut meta = outcome.type_aware.meta;
                meta.required_completeness = Some(resolved.require.into());
                meta
            })
            .or(degraded_meta);
        *health_result = Some(result);
        return Ok(());
    }
    let coupling_meta = resolve_combined_type_coupling(opts, check_result)?;
    if let Some(identity) = coupling_meta
        .as_ref()
        .and_then(|meta| meta.identity.clone())
    {
        health_opts.analysis_identity = identity;
    }
    let shared =
        if combined_plan(opts).contains(fallow_engine::programmatic::CombinedPlan::SHARE_HEALTH) {
            check_result.as_mut().and_then(|r| r.shared_parse.take())
        } else {
            None
        };
    let mut result = if let Some(shared_data) = shared {
        let pre_computed_duplication = health_can_reuse_duplication_report(opts)
            .then(|| {
                duplication_result.as_mut().map(|duplication| {
                    duplication
                        .unfiltered_report
                        .take()
                        .unwrap_or_else(|| std::sync::Arc::clone(&duplication.report))
                })
            })
            .flatten();
        crate::health::execute_health_with_shared_parse_in(
            &health_opts,
            shared_data,
            pre_computed_duplication,
            health,
        )?
    } else {
        crate::health::execute_health_in(&health_opts, health)?
    };
    if let Some(meta) = coupling_meta {
        result.type_aware_meta = Some(meta);
    }
    *health_result = Some(result);

    Ok(())
}

fn resolve_combined_type_coupling(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
) -> Result<Option<fallow_types::envelope::TypeAwareMeta>, ExitCode> {
    let Some(check) = check_result.as_mut() else {
        return Ok(None);
    };
    if !check.config.type_aware.enabled {
        return Ok(None);
    }
    if let Some(meta) = check.type_coupling_meta.take() {
        return Ok(Some(meta));
    }
    let projects = check
        .config
        .type_aware
        .projects
        .iter()
        .map(std::path::PathBuf::from)
        .collect::<Vec<_>>();
    let coupling_meta =
        match fallow_type_aware::analyze_type_coupling(opts.root, &check.config, &projects) {
            Ok(outcome) => {
                let mut meta = outcome.type_aware.meta;
                meta.required_completeness = Some(check.config.type_aware.require.into());
                meta
            }
            Err(error) => crate::type_aware_degrade::degrade_or_fail(
                &crate::type_aware_degrade::DegradeContext {
                    root: opts.root,
                    error: &error.to_string(),
                    failure_label: "Type-aware coupling failed",
                    require: check.config.type_aware.require,
                    quiet: opts.flags.contains(CombinedFlags::QUIET),
                    output: opts.output,
                    refinable_lowered: false,
                },
            )?,
        };
    Ok(Some(coupling_meta))
}

fn run_combined_duplication(
    opts: &CombinedOptions<'_>,
) -> Result<Option<DuplicationResult>, ExitCode> {
    let Some(duplication) = runnable(opts, PlannedAnalysis::Duplication) else {
        return Ok(None);
    };
    let duplication_opts = build_combined_duplication_options(opts, duplication);

    crate::duplication::execute_duplication(&duplication_opts).map(Some)
}

fn build_combined_duplication_options<'a>(
    opts: &'a CombinedOptions<'a>,
    duplication: fallow_engine::resolved_run::Runnable<'a>,
) -> DuplicationOptions<'a> {
    DuplicationOptions {
        root: opts.root,
        output: opts.output,
        json_style: opts.json_style,
        flags: fallow_types::flag_set!(DuplicationFlags {
            NO_CACHE: opts.flags.contains(CombinedFlags::NO_CACHE),
            QUIET: opts.flags.contains(CombinedFlags::QUIET),
            FAIL_ON_STALE_BASELINE: opts.flags.contains(CombinedFlags::FAIL_ON_STALE_BASELINE),
            FAIL_ON_FINDINGS: opts.flags.contains(CombinedFlags::FAIL_ON_FINDINGS),
            FAIL_ON_PARSE_ERROR: opts.flags.contains(CombinedFlags::FAIL_ON_PARSE_ERROR),
            USE_SHARED_DIFF_INDEX: true,
            NO_PACKAGE_BASELINES: opts.flags.contains(CombinedFlags::NO_PACKAGE_BASELINES),
            EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
            EXPLAIN_SKIPPED: opts.flags.contains(CombinedFlags::EXPLAIN_SKIPPED),
            SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
            INCLUDE_FRAGMENTS: true,
            RETAIN_UNFILTERED_REPORT: health_can_reuse_duplication_report(opts),
        }),
        overrides: DuplicationOverrides::default(),
        top: None,
        baseline_path: opts.duplication_baseline,
        save_baseline_path: None,
        run: duplication,
        trace: None,
        changed_since: opts.changed_since,
        diff_index: None,
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        group_by: opts.group_by,
        scope: opts.scope.clone(),
    }
}

/// Whether health can use the duplication report of the combined run in
/// place of its own duplicate detection. This mirrors the gate of the
/// programmatic combined runner (`should_precompute_duplication_for_combined_health`).
///
/// The report must cover the same files with the same duplication config:
/// - dead code, duplication and health share one file walk (all production
///   modes match, and the dead-code pass runs);
/// - no `--changed-since`, because duplication then runs a focused detection;
/// - no workspace scope, because health then detects over the scoped files.
fn health_can_reuse_duplication_report(opts: &CombinedOptions<'_>) -> bool {
    check_duplication_schedule(opts) == CheckDuplicationSchedule::DuplicationOnCheckParse
        && opts.changed_since.is_none()
        && opts.workspace.is_none()
        && opts.changed_workspaces.is_none()
}

/// The analysis of the resolved run of the combined run, when the run
/// executes it.
fn runnable<'a>(
    opts: &CombinedOptions<'a>,
    analysis: PlannedAnalysis,
) -> Option<fallow_engine::resolved_run::Runnable<'a>> {
    crate::cli_production::runnable(opts.run, analysis)
}

/// The production mode of each analysis of the combined run.
fn production_modes(opts: &CombinedOptions<'_>) -> crate::cli_production::ProductionModes {
    opts.run.production_modes()
}

fn build_health_opts<'a>(opts: &'a CombinedOptions<'a>) -> HealthOptions<'a> {
    HealthOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        flags: fallow_types::flag_set!(fallow_engine::health::HealthExecutionFlags {
            NO_CACHE: opts.flags.contains(CombinedFlags::NO_CACHE),
            QUIET: opts.flags.contains(CombinedFlags::QUIET),
            PRODUCTION: production_modes(opts).for_analysis(ProductionAnalysis::Health),
            ALLOW_REMOTE_EXTENDS: opts.flags.contains(CombinedFlags::ALLOW_REMOTE_EXTENDS),
            USE_SHARED_DIFF_INDEX: true,
            BASELINE_MODE_EXPLICIT: opts
                .flags
                .contains(CombinedFlags::HEALTH_BASELINE_MODE_EXPLICIT),
            COMPLEXITY: true,
            FILE_SCORES: true,
            // Bare `fallow` includes health, so an enabled `coverage-gap` rule
            // reports and gates here exactly as it does on `fallow health`.
            CONFIG_ACTIVATES_COVERAGE_GAPS: true,
            HOTSPOTS: true,
            TARGETS: true,
            ENFORCE_COVERAGE_GAP_GATE: true,
            EXPLAIN: opts.flags.contains(CombinedFlags::EXPLAIN),
            SUMMARY: opts.flags.contains(CombinedFlags::SUMMARY),
            PERFORMANCE: opts.flags.contains(CombinedFlags::PERFORMANCE),
        }),
        threads: opts.threads,
        thresholds: fallow_engine::health::HealthThresholdOverrides::default(),
        top: None,
        sort: fallow_engine::health::HealthSort::Cyclomatic,
        production_override: opts.production_health,
        changed_since: opts.changed_since,
        changed_files: None,
        diff_index: None,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        baseline: opts.health_baseline,
        save_baseline: None,
        baseline_mode: opts.health_baseline_mode,
        ownership_emails: None,
        effort: None,
        // The flag reaches the health config here; the combined run applies
        // the parse-error gate itself, so the health print never does.
        gates: fallow_engine::health::HealthGateOptions {
            flags: HealthGateFlags::empty()
                .with_value(
                    HealthGateFlags::FAIL_ON_PARSE_ERROR,
                    opts.flags.contains(CombinedFlags::FAIL_ON_PARSE_ERROR),
                )
                .with_value(
                    HealthGateFlags::FAIL_ON_FINDINGS,
                    opts.flags.contains(CombinedFlags::FAIL_ON_FINDINGS),
                ),
            ..fallow_engine::health::HealthGateOptions::default()
        },
        since: None,
        min_commits: None,
        save_snapshot: None,
        coverage_inputs: fallow_engine::health::HealthCoverageInputs {
            coverage: opts.coverage,
            coverage_root: opts.coverage_root,
            coverage_relocated: false,
            crap_coverage: fallow_engine::health::CrapCoverageChoice::Config,
        },
        runtime_coverage: None,
        churn_file: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        group_by: opts.group_by.map(Into::into),
        group_filter: None,
        trend_from: None,
        scope: opts.scope.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::CombinedFlags;
    use std::path::{Path, PathBuf};

    use fallow_config::OutputFormat;

    use crate::AnalysisKind;
    use crate::combined::CombinedOptions;
    use crate::regression::{RegressionOpts, SaveRegressionTarget, Tolerance};

    use super::orientation::is_non_production_path;
    use super::resolve_analyses;
    use super::{CheckDuplicationSchedule, check_duplication_schedule};

    static TEST_CONFIG_PATH: Option<PathBuf> = None;

    #[test]
    fn architecture_value_runs_the_dead_code_analysis() {
        use super::resolve_architecture_selection;
        use crate::check::ArchitectureSelection;

        assert_eq!(
            resolve_analyses(&[AnalysisKind::Architecture], &[]),
            (true, false, false)
        );
        assert_eq!(
            resolve_analyses(&[], &[AnalysisKind::Architecture]),
            (true, true, true)
        );
        let select = resolve_architecture_selection;
        assert_eq!(select(&[], &[]), ArchitectureSelection::All);
        assert_eq!(
            select(&[AnalysisKind::DeadCode], &[]),
            ArchitectureSelection::Exclude
        );
        assert_eq!(
            select(&[AnalysisKind::Architecture], &[]),
            ArchitectureSelection::Only
        );
        assert_eq!(
            select(&[AnalysisKind::Architecture, AnalysisKind::DeadCode], &[]),
            ArchitectureSelection::All
        );
        assert_eq!(
            select(&[], &[AnalysisKind::Architecture]),
            ArchitectureSelection::Exclude
        );
        assert_eq!(
            select(&[], &[AnalysisKind::Architecture, AnalysisKind::DeadCode]),
            ArchitectureSelection::All
        );
    }

    /// Every valid `--only-analyses` and `--skip-analyses` list, with the analyses it requests:
    /// `(dead code, duplication, health)`. `architecture` in `--only-analyses` runs the
    /// dead-code analysis. `architecture` in `--skip-analyses` keeps it.
    #[test]
    fn resolve_analyses_table_for_every_only_and_skip_list() {
        use AnalysisKind::{Architecture as A, DeadCode as D, Duplication as U, Health as H};
        type Row = (
            &'static [AnalysisKind],
            &'static [AnalysisKind],
            (bool, bool, bool),
        );
        let rows: [Row; 31] = [
            (&[], &[], (true, true, true)),
            (&[D], &[], (true, false, false)),
            (&[U], &[], (false, true, false)),
            (&[H], &[], (false, false, true)),
            (&[A], &[], (true, false, false)),
            (&[D, U], &[], (true, true, false)),
            (&[D, H], &[], (true, false, true)),
            (&[D, A], &[], (true, false, false)),
            (&[U, H], &[], (false, true, true)),
            (&[U, A], &[], (true, true, false)),
            (&[H, A], &[], (true, false, true)),
            (&[D, U, H], &[], (true, true, true)),
            (&[D, U, A], &[], (true, true, false)),
            (&[D, H, A], &[], (true, false, true)),
            (&[U, H, A], &[], (true, true, true)),
            (&[D, U, H, A], &[], (true, true, true)),
            (&[], &[D], (true, true, true)),
            (&[], &[U], (true, false, true)),
            (&[], &[H], (true, true, false)),
            (&[], &[A], (true, true, true)),
            (&[], &[D, U], (true, false, true)),
            (&[], &[D, H], (true, true, false)),
            (&[], &[D, A], (false, true, true)),
            (&[], &[U, H], (true, false, false)),
            (&[], &[U, A], (true, false, true)),
            (&[], &[H, A], (true, true, false)),
            (&[], &[D, U, H], (true, false, false)),
            (&[], &[D, U, A], (false, false, true)),
            (&[], &[D, H, A], (false, true, false)),
            (&[], &[U, H, A], (true, false, false)),
            (&[], &[D, U, H, A], (false, false, false)),
        ];
        for (row, (only, skip, expected)) in rows.into_iter().enumerate() {
            assert_eq!(resolve_analyses(only, skip), expected, "row {row}");
        }
    }

    #[test]
    fn test_path_verdicts_over_shared_corpus() {
        let corpus = include_str!("../../../engine/tests/fixtures/test-path-corpus.txt");
        let rendered = corpus
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|path| {
                let verdict = if is_non_production_path(Path::new(path), Path::new("/project")) {
                    "test"
                } else {
                    "-   "
                };
                format!("{verdict} {path}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn non_production_filter_ignores_ascii_case() {
        for path in [
            "Tests/button.ts",
            "src/Button.Test.ts",
            "Examples/basic-usage.ts",
            "src/Button.Stories.tsx",
            "Benchmarks/run-suite.ts",
        ] {
            assert!(
                is_non_production_path(Path::new(path), Path::new("/project")),
                "{path} should be test-like"
            );
        }
    }

    #[test]
    fn non_production_filter_ignores_directories_above_the_root() {
        let root = Path::new("/home/ci/examples/tests/app");
        assert!(!is_non_production_path(
            &root.join("src/components/button.ts"),
            root
        ));
        assert!(is_non_production_path(
            &root.join("src/components/button.test.ts"),
            root
        ));
    }

    #[test]
    fn test_path_filter_recognizes_directories_and_filename_markers() {
        for path in [
            "src/__tests__/button.ts",
            "src/fixtures/data.ts",
            "apps/web/e2e/login.ts",
            "src/components/button.test.ts",
            "src/components/button.stories.tsx",
            "src/components/button.fixture.ts",
            "src/a12.ts",
        ] {
            assert!(
                is_non_production_path(Path::new(path), Path::new("/project")),
                "{path} should be test-like"
            );
        }

        for path in [
            "src/components/button.ts",
            "src/routes/story.ts",
            "src/api/version.ts",
        ] {
            assert!(
                !is_non_production_path(Path::new(path), Path::new("/project")),
                "{path} should be production-like"
            );
        }
    }

    pub(super) fn test_combined_options() -> CombinedOptions<'static> {
        CombinedOptions {
            root: Path::new("."),
            config_path: &TEST_CONFIG_PATH,
            output: OutputFormat::Json,
            json_style: crate::json_style::JsonStyle::Compact,
            flags: fallow_types::flag_set!(CombinedFlags {
                QUIET: true,
                RUN_CHECK: true,
                RUN_DUPLICATION: true,
                RUN_HEALTH: true,
            }),
            threads: 1,
            sarif_file: None,
            changed_since: None,
            baseline: None,
            save_baseline: None,
            duplication_baseline: None,
            health_baseline: None,
            health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
            production_dead_code: None,
            production_health: None,
            production_duplication: None,
            run: combined_run(&[]),
            workspace: None,
            changed_workspaces: None,
            group_by: None,
            type_aware: None,
            type_aware_projects: &[],
            type_aware_require: None,
            architecture: crate::check::ArchitectureSelection::All,
            coverage: None,
            coverage_root: None,
            scope: None,
            regression_opts: RegressionOpts {
                fail_on_regression: false,
                tolerance: Tolerance::Absolute(0),
                args: crate::regression::RegressionArgs::default(),
                regression_baseline_file: None,
                save_target: SaveRegressionTarget::None,
                scoped: false,
                quiet: true,
                output: OutputFormat::Json,
            },
        }
    }

    #[test]
    fn duplication_run_on_the_check_parse_only_when_health_shares_the_parse() {
        let mut opts = test_combined_options();
        let on_check_parse = CheckDuplicationSchedule::DuplicationOnCheckParse;

        assert_eq!(check_duplication_schedule(&opts), on_check_parse);

        opts.flags = opts.flags.without(CombinedFlags::RUN_HEALTH);
        assert_eq!(
            check_duplication_schedule(&opts),
            CheckDuplicationSchedule::Concurrent
        );

        opts.flags = opts.flags.with(CombinedFlags::RUN_HEALTH);
        opts.run = combined_run(&[(Some(fallow_config::PlannedAnalysis::Duplication), true)]);
        assert_eq!(
            check_duplication_schedule(&opts),
            CheckDuplicationSchedule::Concurrent
        );

        opts.run = combined_run(&[
            (None, true),
            (Some(fallow_config::PlannedAnalysis::DeadCode), false),
            (Some(fallow_config::PlannedAnalysis::Health), false),
            (Some(fallow_config::PlannedAnalysis::Duplication), false),
        ]);
        assert_eq!(check_duplication_schedule(&opts), on_check_parse);
    }

    /// A combined run with every analysis and the given production modes: of
    /// one analysis, or of every analysis for `None`. The run is leaked, so
    /// the options can borrow it.
    fn combined_run(
        production: &[(Option<fallow_config::PlannedAnalysis>, bool)],
    ) -> &'static fallow_engine::resolved_run::ResolvedRun {
        let builder = production.iter().fold(
            fallow_engine::resolved_run::testing::ResolvedRunBuilder::new(
                crate::cli_production::crate_dir(),
            ),
            |builder, &(analysis, on)| builder.production(analysis, on),
        );
        Box::leak(Box::new(builder.build()))
    }
}
