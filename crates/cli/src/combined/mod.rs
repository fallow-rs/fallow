use std::process::ExitCode;
use std::time::Instant;

use fallow_config::{
    ConfigKey, OutputFormat, PlannedAnalysis, ProductionAnalysis, RunCommand, RunRequest,
};

use crate::AnalysisKind;
use crate::check::{
    ArchitectureSelection, CheckOptions, CheckResult, IssueFilters, TraceOptions, WalkedFilesSlot,
};
use crate::dupes::{DupesMode, DupesOptions, DupesOverrides, DupesResult};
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
pub use shared_parse::CombinedDupesOnParse;

pub struct CombinedOptions<'a> {
    pub root: &'a std::path::Path,
    pub config_path: &'a Option<std::path::PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub no_cache: bool,
    pub threads: usize,
    pub quiet: bool,
    pub allow_remote_extends: bool,
    pub fail_on_issues: bool,
    pub sarif_file: Option<&'a std::path::Path>,
    pub changed_since: Option<&'a str>,
    /// `--no-package-baselines`: ignore `workspaces.changedSince` for this run.
    pub no_package_baselines: bool,
    /// Import churn from a `fallow-churn/v1` file (`--churn-file`) for the
    /// health hotspots / ownership pass instead of `git log`. Resolved relative
    /// to `root` inside the health pipeline.
    pub churn_file: Option<&'a std::path::Path>,
    /// The dead-code baseline (`--baseline`).
    pub baseline: Option<&'a std::path::Path>,
    pub save_baseline: Option<&'a std::path::Path>,
    /// The duplication baseline (`--dupes-baseline`), applied as standalone
    /// `dupes --baseline` applies it.
    pub dupes_baseline: Option<&'a std::path::Path>,
    /// The health baseline (`--health-baseline`), applied as standalone
    /// `health --baseline` applies it.
    pub health_baseline: Option<&'a std::path::Path>,
    pub health_baseline_mode: fallow_engine::baseline::HealthBaselineMode,
    pub health_baseline_mode_explicit: bool,
    /// Fail the run when a loaded baseline of any sub-pass has entries that
    /// match nothing.
    pub fail_on_stale_baseline: bool,
    pub production: bool,
    pub production_dead_code: Option<bool>,
    pub production_health: Option<bool>,
    pub production_dupes: Option<bool>,
    /// The resolved run of the bare `fallow` command. Each analysis reads its
    /// config and production mode from it.
    pub run: &'a fallow_engine::resolved_run::ResolvedRun,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    pub group_by: Option<crate::GroupBy>,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [std::path::PathBuf],
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    pub explain: bool,
    pub explain_skipped: bool,
    pub performance: bool,
    pub summary: bool,
    pub run_check: bool,
    pub run_dupes: bool,
    pub run_health: bool,
    /// Which dead-code findings the run reports (`--only architecture`,
    /// `--skip architecture`).
    pub architecture: ArchitectureSelection,
    /// Global `--dupes-*` overrides of the `duplicates` config.
    pub dupes: DupesOverrides,
    pub score: bool,
    pub trend: bool,
    /// `--trend-from`: explicit snapshot file for the trend baseline.
    pub trend_from: Option<&'a std::path::Path>,
    pub save_snapshot: Option<&'a Option<String>>,
    pub coverage: Option<&'a std::path::Path>,
    pub coverage_root: Option<&'a std::path::Path>,
    pub include_entry_exports: bool,
    /// Keep the export and member findings of unused files (`--show-cascade`).
    pub show_cascade: bool,
    /// `--fail-on-parse-error`. The combined run applies the `parse-error`
    /// gate once over the dead-code and health sections, in every format.
    pub fail_on_parse_error: bool,
    /// Positional `[PATH]` scope from bare `fallow [PATH]`: root-joined
    /// absolute file or directory inside the root, threaded into the
    /// check/dupes/health sub-pipelines. `None` means whole-project scope.
    pub scope: Option<std::path::PathBuf>,
    pub regression_opts: regression::RegressionOpts<'a>,
}

/// Resolve which analyses to run based on --only/--skip flags.
/// Precondition: only and skip must not both be non-empty (validated in main.rs).
///
/// `architecture` reports a part of the dead-code analysis, so `--only
/// architecture` runs that analysis. See [`resolve_architecture_selection`].
pub fn resolve_analyses(only: &[AnalysisKind], skip: &[AnalysisKind]) -> (bool, bool, bool) {
    let (only, skip) = planned_lists(only, skip);
    let request = RunRequest::from_lists(RunCommand::Combined, &only, &skip);
    (
        request.requested(PlannedAnalysis::DeadCode),
        request.requested(PlannedAnalysis::Duplication),
        request.requested(PlannedAnalysis::Health),
    )
}

/// The analyses of the `--only` and `--skip` lists. `architecture` is a part
/// of the dead-code analysis: in `--only` it names that analysis, and in
/// `--skip` it keeps that analysis and narrows only its findings.
pub fn planned_lists(
    only: &[AnalysisKind],
    skip: &[AnalysisKind],
) -> (Vec<PlannedAnalysis>, Vec<PlannedAnalysis>) {
    let planned = |kind: &AnalysisKind, architecture: Option<PlannedAnalysis>| match kind {
        AnalysisKind::DeadCode => Some(PlannedAnalysis::DeadCode),
        AnalysisKind::Dupes => Some(PlannedAnalysis::Duplication),
        AnalysisKind::Health => Some(PlannedAnalysis::Health),
        AnalysisKind::Architecture => architecture,
    };
    (
        only.iter()
            .filter_map(|kind| planned(kind, Some(PlannedAnalysis::DeadCode)))
            .collect(),
        skip.iter().filter_map(|kind| planned(kind, None)).collect(),
    )
}

/// Record the inert-flag notice of a `--dupes-baseline` flag that reads no
/// baseline, because `duplicates.enabled: false` turned the duplication
/// analysis off. The run does not fail on the flag: it had an effect before
/// the command read that key, so a CI script that passes it must keep its
/// exit code.
pub fn note_inert_dupes_baseline(root: &std::path::Path, output: OutputFormat, quiet: bool) {
    note_inert_duplication_flag(root, "--dupes-baseline", output, quiet);
}

/// Record the inert-flag notice of a duplication flag, such as
/// `--dupes-baseline` or `--dupes-min-lines`, on a run in which
/// `duplicates.enabled: false` turned the duplication analysis off.
fn note_inert_duplication_flag(
    root: &std::path::Path,
    flag: &str,
    output: OutputFormat,
    quiet: bool,
) {
    crate::report::notices::record_inert_flag(
        root,
        flag,
        fallow_config::PlannedAnalysis::Duplication,
        crate::report::notices::InertReason::OffByConfig("duplicates.enabled"),
        output,
        quiet,
    );
}

/// Which analyses the bare `fallow` run executes.
#[derive(Clone, Copy)]
pub struct BareAnalyses {
    pub run_check: bool,
    pub run_dupes: bool,
    pub run_health: bool,
}

/// The analyses that the bare `fallow` run executes, from its resolved run.
///
/// `--only` and `--skip` select as in [`resolve_analyses`]. Without `--only`,
/// `duplicates.enabled: false` in the config also turns duplication off, so a
/// project that turned duplication detection off gets no clone groups from
/// the bare run. A duplication flag on such a run gives an inert-flag notice. `--only dupes` names the analysis and runs it. The resolver
/// fails a run that selects no analysis.
pub fn bare_analyses(
    dispatch: &crate::DispatchContext<'_>,
    run: &fallow_engine::resolved_run::ResolvedRun,
) -> BareAnalyses {
    let plan = crate::cli_production::run_plan(run);
    if plan.duplication.off_by(ConfigKey::DuplicatesEnabled) {
        // `--only` and `--skip` decide at startup. Only the config can turn
        // the analysis off here, which gives a notice and not a failure.
        let flags = [
            dispatch
                .cli
                .dupes_baseline
                .is_some()
                .then_some("--dupes-baseline"),
            dispatch.cli.dupes_overrides().first_global_flag(),
        ];
        for flag in flags.into_iter().flatten() {
            note_inert_duplication_flag(run.root().value(), flag, dispatch.output, dispatch.quiet);
        }
    }
    BareAnalyses {
        run_check: plan.dead_code.runs(),
        run_dupes: plan.duplication.runs(),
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
    let analyses = bare_analyses(dispatch, dispatch.checked_run(&pending)?);
    Ok((pending, analyses))
}

/// Resolve which dead-code findings the bare run reports from `--only` and
/// `--skip`.
///
/// `architecture` without `dead-code` narrows the dead-code section:
/// `--only architecture` keeps only the architecture findings and `--skip
/// architecture` drops them. With `dead-code` in the same list, the value has
/// no extra effect.
pub fn resolve_architecture_selection(
    only: &[AnalysisKind],
    skip: &[AnalysisKind],
) -> ArchitectureSelection {
    let list = if only.is_empty() { skip } else { only };
    if !list.contains(&AnalysisKind::Architecture) || list.contains(&AnalysisKind::DeadCode) {
        return ArchitectureSelection::All;
    }
    if only.is_empty() {
        ArchitectureSelection::Exclude
    } else {
        ArchitectureSelection::Only
    }
}

pub fn run_combined(opts: &CombinedOptions<'_>) -> ExitCode {
    if let Some(code) = refuse_badge_for_combined_run(opts) {
        return code;
    }
    // Combined saves through its dead-code sub-pass, which is the last step of a
    // full three-analysis run.
    if let Some(code) = crate::baseline_gate::refuse_save_before_analysis(
        opts.save_baseline,
        fallow_engine::baseline::BaselineKind::DeadCode,
        opts.output,
    ) {
        return code;
    }
    let start = Instant::now();
    let _probes = report_probes::begin(&report_probe_request(opts));
    let mut check_result: Option<CheckResult> = None;
    let mut dupes_result: Option<DupesResult> = None;
    let mut health_result: Option<HealthResult> = None;

    let filters = IssueFilters {
        architecture_selection: opts.architecture,
        ..IssueFilters::default()
    };
    let trace_opts = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: opts.performance,
    };
    let walked_files = WalkedFilesSlot::new(None);
    let dupes_on_parse = combined_dupes_on_parse(opts);
    let check_opts = build_combined_check_options(
        opts,
        &filters,
        &trace_opts,
        &walked_files,
        dupes_on_parse.as_ref(),
    );
    if let Err(code) = run_combined_check_and_dupes(
        opts,
        check_opts.as_ref(),
        &walked_files,
        dupes_on_parse.as_ref(),
        &mut check_result,
        &mut dupes_result,
    ) {
        return code;
    }

    record_combined_cache_state(opts, check_result.as_ref());
    print_combined_deferred_performance(opts, &mut check_result, dupes_result.as_ref());

    if let Err(code) = run_combined_health(
        opts,
        &mut check_result,
        &mut dupes_result,
        &mut health_result,
    ) {
        return code;
    }
    if let Some(result) = health_result.as_mut() {
        crate::health::annotate_loaded_health_baseline(
            result,
            opts.health_baseline,
            "--health-baseline",
        );
    }

    let total_elapsed = start.elapsed();
    finish_combined_run(
        opts,
        check_result.as_ref(),
        dupes_result.as_ref(),
        health_result.as_ref(),
        total_elapsed,
    )
}

/// The repository facts that the report of this run reads.
fn report_probe_request<'a>(opts: &'a CombinedOptions<'a>) -> report_probes::ProbeRequest<'a> {
    let duplicates_off = crate::cli_production::run_plan(opts.run)
        .duplication
        .off_by(ConfigKey::DuplicatesEnabled);
    report_probes::ProbeRequest {
        root: opts.root,
        next_steps: matches!(opts.output, OutputFormat::Json)
            && crate::report::suggestions::suggestions_enabled(),
        head: opts.run_check
            && opts.run_health
            && impact::is_whole_project_run(opts, duplicates_off),
        snapshot_impact: false,
    }
}

/// Refuse `--format badge` before the analysis when the run includes the
/// dead-code or the duplication analysis. Only the health analysis renders a
/// badge, so each other renderer would print the same error and the run
/// would exit with the code of its findings instead of the input error. A
/// health-only run without a score has no badge value, so it is also refused.
fn refuse_badge_for_combined_run(opts: &CombinedOptions<'_>) -> Option<ExitCode> {
    if !matches!(opts.output, OutputFormat::Badge) {
        return None;
    }
    if opts.run_check || opts.run_dupes {
        return Some(crate::error::emit_error_with_hint(
            "badge format is only supported for the health command",
            "run `fallow health --format badge`, or `fallow --only health --score --format badge`",
            crate::exit_codes::INVALID_INPUT,
            opts.output,
        ));
    }
    let computes_score = opts.score || opts.trend || opts.trend_from.is_some();
    if opts.run_health && !computes_score {
        return Some(crate::error::emit_error_with_hint(
            "badge format requires --score",
            "run `fallow health --format badge`, or `fallow --only health --score --format badge`",
            crate::exit_codes::INVALID_INPUT,
            opts.output,
        ));
    }
    None
}

/// The unrendered results of the analyses a combined run selected.
pub struct CombinedResults {
    pub check: Option<CheckResult>,
    pub dupes: Option<DupesResult>,
    pub health: Option<HealthResult>,
}

/// Run the selected analyses as `run_combined` does, but print nothing and
/// return the results. `fallow baselines prune` reads them.
pub fn collect_combined_results(opts: &CombinedOptions<'_>) -> Result<CombinedResults, ExitCode> {
    let filters = IssueFilters {
        architecture_selection: opts.architecture,
        ..IssueFilters::default()
    };
    let trace_opts = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: false,
    };
    let walked_files = WalkedFilesSlot::new(None);
    let dupes_on_parse = combined_dupes_on_parse(opts);
    let check_opts = build_combined_check_options(
        opts,
        &filters,
        &trace_opts,
        &walked_files,
        dupes_on_parse.as_ref(),
    );
    let mut results = CombinedResults {
        check: None,
        dupes: None,
        health: None,
    };
    run_combined_check_and_dupes(
        opts,
        check_opts.as_ref(),
        &walked_files,
        dupes_on_parse.as_ref(),
        &mut results.check,
        &mut results.dupes,
    )?;
    run_combined_health(
        opts,
        &mut results.check,
        &mut results.dupes,
        &mut results.health,
    )?;
    Ok(results)
}

fn build_combined_check_options<'a>(
    opts: &'a CombinedOptions<'a>,
    filters: &'a IssueFilters,
    trace_opts: &'a TraceOptions,
    walked_files: &'a WalkedFilesSlot,
    dupes_on_parse: Option<&'a CombinedDupesOnParse<'a>>,
) -> Option<CheckOptions<'a>> {
    if !opts.run_check {
        return None;
    }
    let run = runnable(opts, PlannedAnalysis::DeadCode)?;
    let mut regression_opts = opts.regression_opts;
    regression_opts.args.combined_health = opts.run_health;
    Some(CheckOptions {
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        json_style: opts.json_style,
        quiet: opts.quiet,
        fail_on_issues: opts.fail_on_issues,
        filters,
        changed_since: opts.changed_since,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        no_package_baselines: opts.no_package_baselines,
        diff_index: None,
        use_shared_diff_index: true,
        baseline: opts.baseline,
        baseline_flag: "--baseline",
        bare_run: true,
        save_baseline: opts.save_baseline,
        fail_on_stale_baseline: opts.fail_on_stale_baseline,
        sarif_file: opts.sarif_file,
        run,
        handover: crate::check::RunHandover {
            walked_files: Some(walked_files),
            dupes_on_parse: dupes_on_parse
                .map(|dupes| dupes as &dyn crate::check::DupesOnSharedParse),
        },
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        group_by: opts.group_by,
        include_dupes: false,
        type_aware: opts.type_aware,
        type_aware_config_override: None,
        type_aware_projects: opts.type_aware_projects,
        type_aware_require: opts.type_aware_require,
        trace_opts,
        explain: opts.explain,
        top: None,
        file: &[],
        scope: opts.scope.clone(),
        finding_ids: None,
        include_entry_exports: opts.include_entry_exports,
        show_cascade: opts.show_cascade,
        fail_on_parse_error: opts.fail_on_parse_error,
        summary: opts.summary,
        regression_opts,
        retain_modules_for_health: opts.run_health,
        defer_performance: true,
        analysis_snapshot: fallow_config::AnalysisSnapshot::Current,
        explain_skipped: opts.explain_skipped,
        surface: crate::check::CheckSurface::DeadCode,
    })
}

fn run_combined_check_and_dupes(
    opts: &CombinedOptions<'_>,
    check_opts: Option<&CheckOptions<'_>>,
    walked_files: &WalkedFilesSlot,
    dupes_on_parse: Option<&CombinedDupesOnParse<'_>>,
    check_result: &mut Option<CheckResult>,
    dupes_result: &mut Option<DupesResult>,
) -> Result<(), ExitCode> {
    match (check_opts, opts.run_dupes) {
        (Some(check_opts), true) => match check_dupes_schedule(opts) {
            CheckDupesSchedule::DupesOnCheckParse => {
                let walked = runnable(opts, PlannedAnalysis::DeadCode)
                    .map(|dead_code| dead_code.walk_files());
                let files = walked.as_ref().map(|walked| walked.files().to_vec());
                if let Ok(mut slot) = walked_files.lock() {
                    *slot = walked;
                }
                let Some(dupes) = dupes_on_parse else {
                    *check_result = Some(crate::check::execute_check(check_opts)?);
                    *dupes_result = run_combined_dupes(opts, files)?;
                    return Ok(());
                };
                dupes.set_files(files);
                // The dead-code pass runs even when the duplication pass
                // fails, so it saves its baseline, and its error wins.
                *check_result = Some(crate::check::execute_check(check_opts)?);
                *dupes_result = Some(dupes.finish()?);
            }
            CheckDupesSchedule::Concurrent => {
                let (check_res, dupes_res) = rayon::join(
                    || crate::check::execute_check(check_opts),
                    || run_combined_dupes(opts, None),
                );
                *check_result = Some(check_res?);
                *dupes_result = dupes_res?;
            }
        },
        (Some(check_opts), false) => {
            *check_result = Some(crate::check::execute_check(check_opts)?);
        }
        (None, true) => *dupes_result = run_combined_dupes(opts, None)?,
        (None, false) => {}
    }
    Ok(())
}

/// The order of the dead-code pass and the duplication pass of a combined run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckDupesSchedule {
    /// The duplication pass runs inside the dead-code pass, after its parse,
    /// on a helper thread beside the module graph and the detectors. The two
    /// passes use one file walk, and the parse gives the duplication tokens,
    /// so the duplication pass does not read or parse a JavaScript or
    /// TypeScript file again.
    DupesOnCheckParse,
    /// The two passes run at the same time, each with its own file walk.
    Concurrent,
}

/// The dead-code pass keeps its parsed modules for health when health shares
/// its parse, that is, when all production modes match. The duplication pass
/// then runs on that parse.
fn check_dupes_schedule(opts: &CombinedOptions<'_>) -> CheckDupesSchedule {
    if opts.run_health && production_modes(opts).all_match() {
        CheckDupesSchedule::DupesOnCheckParse
    } else {
        CheckDupesSchedule::Concurrent
    }
}

fn print_combined_deferred_performance(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
    dupes_result: Option<&DupesResult>,
) {
    if opts.performance
        && let Some(check) = check_result
        && let Some(ref mut timings) = check.timings
    {
        timings.duplication_ms = dupes_result.map(|dupes| dupes.elapsed.as_secs_f64() * 1000.0);
        // Combined mode does not clock its report output, so no process spans.
        // In both schedules, the duplication pass runs beside dead-code stages.
        // Only when no helper thread can start does it run after them.
        report::print_performance(timings, None, true, opts.output, opts.json_style);
    }
}

fn finish_combined_run(
    opts: &CombinedOptions<'_>,
    check_result: Option<&CheckResult>,
    dupes_result: Option<&DupesResult>,
    health_result: Option<&HealthResult>,
    total_elapsed: std::time::Duration,
) -> ExitCode {
    let mut max_exit = match print_combined_report(
        opts,
        check_result,
        dupes_result,
        health_result,
        total_elapsed,
    ) {
        Ok(exit) => exit,
        Err(code) => return code,
    };

    max_exit = max_exit.max(crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::TypeAwareRequire,
        super::combined::output::combined_type_aware_gate_failed(check_result, health_result),
    ));

    let parse_error =
        super::combined::output::combined_parse_error_outcome(check_result, health_result);
    let parse_error_failed = parse_error
        .as_ref()
        .is_some_and(fallow_output::GateOutcome::fails_run);
    if let Some(outcome) = parse_error.as_ref().filter(|_| parse_error_failed) {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
    max_exit = max_exit.max(crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::ParseError,
        parse_error_failed,
    ));

    handle_regression_and_summary(
        &mut max_exit,
        opts,
        check_result,
        dupes_result,
        health_result,
    );
    print_combined_exit_reason(opts, check_result, dupes_result, health_result, max_exit);

    let _ = record_combined_impact(opts, check_result, dupes_result, health_result);

    ExitCode::from(max_exit)
}

fn run_combined_health(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
    dupes_result: &mut Option<DupesResult>,
    health_result: &mut Option<HealthResult>,
) -> Result<(), ExitCode> {
    if !opts.run_health {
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
            match fallow_api::analyze_type_coupling(opts.root, &config, &resolved.projects) {
                Ok(outcome) => Some(outcome),
                Err(error) => {
                    degraded_meta = Some(crate::type_aware_degrade::degrade_or_fail(
                        &crate::type_aware_degrade::DegradeContext {
                            root: opts.root,
                            error: &error.to_string(),
                            failure_label: "Type-aware coupling failed",
                            require: resolved.require,
                            quiet: opts.quiet,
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
    if let Some(identity) = check_result
        .as_ref()
        .and_then(|check| check.type_aware_meta.as_ref())
        .and_then(|meta| meta.identity.clone())
    {
        health_opts.analysis_identity = identity;
    }
    let shared = if production_modes(opts).dead_code_matches_health() {
        check_result.as_mut().and_then(|r| r.shared_parse.take())
    } else {
        None
    };
    let mut result = if let Some(shared_data) = shared {
        let pre_computed_duplication = dupes_result
            .as_mut()
            .and_then(|dupes| dupes.unfiltered_report.take());
        crate::health::execute_health_with_shared_parse_in(
            &health_opts,
            shared_data,
            pre_computed_duplication,
            health,
        )?
    } else {
        crate::health::execute_health_in(&health_opts, health)?
    };
    attach_combined_type_coupling(opts, check_result, &mut result)?;
    *health_result = Some(result);

    Ok(())
}

fn attach_combined_type_coupling(
    opts: &CombinedOptions<'_>,
    check_result: &mut Option<CheckResult>,
    health_result: &mut HealthResult,
) -> Result<(), ExitCode> {
    let Some(check) = check_result.as_mut() else {
        return Ok(());
    };
    if !check.config.type_aware.enabled {
        return Ok(());
    }
    if let Some(report) = check.type_coupling.take() {
        let mut meta = check.type_aware_meta.clone().unwrap_or_default();
        meta.identity = Some(report.identity.clone());
        meta.queries.retain(|query| {
            query.capability == fallow_types::semantic::SemanticCapability::TypeCoupling
        });
        meta.candidate_decisions.clear();
        meta.symbol_traces.clear();
        meta.api_surface = None;
        meta.symbol_impacts.clear();
        meta.type_coupling = Some(report);
        meta.candidate_count = 0;
        meta.confirmed_used_count = 0;
        meta.contract_preserved_count = 0;
        meta.no_static_references_count = 0;
        meta.fix_eligible_count = 0;
        meta.unresolved_count = 0;
        meta.abstained_count = 0;
        meta.abstention_reasons = fallow_types::envelope::TypeAwareAbstentionCounts::default();
        for project in &mut meta.projects {
            project.candidate_count = 0;
            project.confirmed_used_count = 0;
            project.contract_preserved_count = 0;
            project.no_static_references_count = 0;
            project.fix_eligible_count = 0;
            project.unresolved_count = 0;
            project.abstained_count = 0;
            project.abstain_reason = None;
        }
        meta.warning_count = 0;
        meta.warnings.clear();
        health_result.type_aware_meta = Some(meta);
        return Ok(());
    }
    let projects = check
        .config
        .type_aware
        .projects
        .iter()
        .map(std::path::PathBuf::from)
        .collect::<Vec<_>>();
    let coupling_meta = match fallow_api::analyze_type_coupling(opts.root, &check.config, &projects)
    {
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
                quiet: opts.quiet,
                output: opts.output,
                refinable_lowered: false,
            },
        )?,
    };
    health_result.type_aware_meta = Some(coupling_meta.clone());
    match check.type_aware_meta.as_mut() {
        Some(meta) => fallow_api::merge_type_aware_meta(meta, coupling_meta),
        None => check.type_aware_meta = Some(coupling_meta),
    }
    Ok(())
}

/// Run the duplication pass of a combined run. `files` is the file list of a
/// walk that the dead-code pass takes over; `None` walks the files.
/// The duplication pass that runs on the parse of the dead-code pass, when
/// the run uses [`CheckDupesSchedule::DupesOnCheckParse`].
fn combined_dupes_on_parse<'a>(opts: &'a CombinedOptions<'a>) -> Option<CombinedDupesOnParse<'a>> {
    let shares_parse = opts.run_check
        && opts.run_dupes
        && check_dupes_schedule(opts) == CheckDupesSchedule::DupesOnCheckParse;
    if !shares_parse {
        return None;
    }
    let dupes = runnable(opts, PlannedAnalysis::Duplication)?;
    Some(CombinedDupesOnParse::new(build_combined_dupes_options(
        opts, dupes,
    )))
}

fn run_combined_dupes(
    opts: &CombinedOptions<'_>,
    files: Option<Vec<fallow_engine::discover::DiscoveredFile>>,
) -> Result<Option<DupesResult>, ExitCode> {
    let Some(dupes) = runnable(opts, PlannedAnalysis::Duplication) else {
        return Ok(None);
    };
    let dupes_opts = build_combined_dupes_options(opts, dupes);

    let dupes_run = if let Some(files) = files {
        crate::dupes::execute_dupes_with_files(&dupes_opts, files)
    } else {
        crate::dupes::execute_dupes(&dupes_opts)
    };
    dupes_run.map(Some)
}

fn build_combined_dupes_options<'a>(
    opts: &'a CombinedOptions<'a>,
    dupes: fallow_engine::resolved_run::Runnable<'a>,
) -> DupesOptions<'a> {
    let merged = dupes.config().duplicates.merged(&opts.dupes.inputs());
    DupesOptions {
        root: opts.root,
        output: opts.output,
        json_style: opts.json_style,
        no_cache: opts.no_cache,
        quiet: opts.quiet,
        overrides: DupesOverrides {
            mode: Some(DupesMode::from(merged.mode)),
            near: merged.near,
            min_tokens: Some(merged.min_tokens),
            min_lines: Some(merged.min_lines),
            min_occurrences: Some(merged.min_occurrences),
            threshold: Some(merged.threshold),
            skip_local: merged.skip_local,
            ignore_symlinks: opts.dupes.ignore_symlinks,
            cross_language: merged.cross_language,
            // `None` defers to config inside `build_dupes_config`; an explicit
            // `--dupes-no-ignore-imports` (`Some(false)`) overrides config.
            ignore_imports: opts.dupes.ignore_imports,
        },
        top: None,
        baseline_path: opts.dupes_baseline,
        baseline_flag: "--dupes-baseline",
        save_baseline_path: None,
        fail_on_stale_baseline: opts.fail_on_stale_baseline,
        fail_on_issues: opts.fail_on_issues,
        run: dupes,
        trace: None,
        changed_since: opts.changed_since,
        diff_index: None,
        use_shared_diff_index: true,
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        no_package_baselines: opts.no_package_baselines,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        explain: opts.explain,
        explain_skipped: opts.explain_skipped,
        summary: opts.summary,
        group_by: opts.group_by,
        performance: false,
        include_fragments: true,
        scope: opts.scope.clone(),
        retain_unfiltered_report: health_can_reuse_dupes_report(opts),
    }
}

/// Whether health can use the duplication report of the combined run in
/// place of its own duplicate detection. This mirrors the gate of the
/// programmatic combined runner (`should_precompute_duplication_for_combined_health`).
///
/// The report must cover the same files with the same duplicates config:
/// - dead code, duplication and health share one file walk (all production
///   modes match, and the dead-code pass runs);
/// - no `--dupes-*` flag overrides the duplicates config;
/// - no `--changed-since`, because duplication then runs a focused detection;
/// - no workspace scope, because health then detects over the scoped files.
fn health_can_reuse_dupes_report(opts: &CombinedOptions<'_>) -> bool {
    opts.run_check
        && opts.run_dupes
        && opts.run_health
        && production_modes(opts).all_match()
        && opts.changed_since.is_none()
        && opts.workspace.is_none()
        && opts.changed_workspaces.is_none()
        && opts.dupes.is_empty()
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
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        no_cache: opts.no_cache,
        threads: opts.threads,
        quiet: opts.quiet,
        thresholds: fallow_engine::health::HealthThresholdOverrides::default(),
        top: None,
        sort: fallow_engine::health::HealthSort::Cyclomatic,
        production: production_modes(opts).for_analysis(ProductionAnalysis::Health),
        production_override: opts.production_health,
        allow_remote_extends: opts.allow_remote_extends,
        changed_since: opts.changed_since,
        diff_index: None,
        use_shared_diff_index: true,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        baseline: opts.health_baseline,
        save_baseline: None,
        baseline_mode: opts.health_baseline_mode,
        baseline_mode_explicit: opts.health_baseline_mode_explicit,
        complexity: true,
        file_scores: true,
        coverage_gaps: false,
        shallow_directories: false,
        // Bare `fallow` includes health, so an enabled `coverage-gaps` rule
        // reports and gates here exactly as it does on `fallow health`.
        config_activates_coverage_gaps: true,
        hotspots: true,
        ownership: false,
        ownership_emails: None,
        targets: true,
        css: false,
        css_deep: false,
        force_full: false,
        score_only_output: false,
        enforce_coverage_gap_gate: true,
        effort: None,
        score: opts.score || opts.trend || opts.trend_from.is_some(),
        // The flag reaches the health config here; the combined run applies
        // the parse-error gate itself, so the health print never does.
        gates: fallow_engine::health::HealthGateOptions {
            fail_on_parse_error: opts.fail_on_parse_error,
            fail_on_issues: opts.fail_on_issues,
            ..fallow_engine::health::HealthGateOptions::default()
        },
        since: None,
        min_commits: None,
        explain: opts.explain,
        summary: opts.summary,
        save_snapshot: opts
            .save_snapshot
            .map(|opt| std::path::PathBuf::from(opt.as_deref().unwrap_or_default())),
        trend: opts.trend,
        coverage_inputs: fallow_engine::health::HealthCoverageInputs {
            coverage: opts.coverage,
            coverage_root: opts.coverage_root,
            coverage_relocated: false,
        },
        performance: opts.performance,
        runtime_coverage: None,
        churn_file: opts.churn_file,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        complexity_breakdown: false,
        group_by: opts.group_by.map(Into::into),
        group_filter: None,
        trend_from: opts.trend_from,
        scope: opts.scope.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use fallow_config::OutputFormat;

    use crate::AnalysisKind;
    use crate::combined::CombinedOptions;
    use crate::dupes::DupesOverrides;
    use crate::regression::{RegressionOpts, SaveRegressionTarget, Tolerance};

    use super::orientation::is_non_production_path;
    use super::resolve_analyses;
    use super::{CheckDupesSchedule, check_dupes_schedule};

    static TEST_CONFIG_PATH: Option<PathBuf> = None;

    #[test]
    fn resolve_analyses_defaults_to_all_and_honors_only() {
        assert_eq!(resolve_analyses(&[], &[]), (true, true, true));
        assert_eq!(
            resolve_analyses(&[AnalysisKind::DeadCode, AnalysisKind::Health], &[]),
            (true, false, true)
        );
        assert_eq!(
            resolve_analyses(&[AnalysisKind::Dupes], &[]),
            (false, true, false)
        );
    }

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
            ArchitectureSelection::All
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

    #[test]
    fn resolve_analyses_honors_skip_when_only_is_empty() {
        assert_eq!(
            resolve_analyses(&[], &[AnalysisKind::Dupes]),
            (true, false, true)
        );
        assert_eq!(
            resolve_analyses(&[], &[AnalysisKind::DeadCode, AnalysisKind::Health]),
            (false, true, false)
        );
    }

    /// Every valid `--only` and `--skip` list, with the analyses it requests:
    /// `(dead code, duplication, health)`. `architecture` in `--only` runs the
    /// dead-code analysis. `architecture` in `--skip` keeps it.
    #[test]
    fn resolve_analyses_table_for_every_only_and_skip_list() {
        use AnalysisKind::{Architecture as A, DeadCode as D, Dupes as U, Health as H};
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
            (&[], &[D], (false, true, true)),
            (&[], &[U], (true, false, true)),
            (&[], &[H], (true, true, false)),
            (&[], &[A], (true, true, true)),
            (&[], &[D, U], (false, false, true)),
            (&[], &[D, H], (false, true, false)),
            (&[], &[D, A], (false, true, true)),
            (&[], &[U, H], (true, false, false)),
            (&[], &[U, A], (true, false, true)),
            (&[], &[H, A], (true, true, false)),
            (&[], &[D, U, H], (false, false, false)),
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

    fn test_combined_options() -> CombinedOptions<'static> {
        CombinedOptions {
            root: Path::new("."),
            config_path: &TEST_CONFIG_PATH,
            output: OutputFormat::Json,
            json_style: crate::json_style::JsonStyle::Compact,
            no_cache: false,
            threads: 1,
            no_package_baselines: false,
            quiet: true,
            allow_remote_extends: false,
            fail_on_issues: false,
            sarif_file: None,
            changed_since: None,
            churn_file: None,
            baseline: None,
            save_baseline: None,
            dupes_baseline: None,
            health_baseline: None,
            health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
            health_baseline_mode_explicit: false,
            fail_on_stale_baseline: false,
            production: false,
            production_dead_code: None,
            production_health: None,
            production_dupes: None,
            run: combined_run(&[]),
            workspace: None,
            changed_workspaces: None,
            group_by: None,
            type_aware: None,
            type_aware_projects: &[],
            type_aware_require: None,
            explain: false,
            explain_skipped: false,
            performance: false,
            summary: false,
            run_check: true,
            run_dupes: true,
            run_health: true,
            architecture: crate::check::ArchitectureSelection::All,
            dupes: DupesOverrides::default(),
            score: false,
            trend: false,
            trend_from: None,
            save_snapshot: None,
            coverage: None,
            coverage_root: None,
            include_entry_exports: false,
            show_cascade: false,
            fail_on_parse_error: false,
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
    fn dupes_run_on_the_check_parse_only_when_health_shares_the_parse() {
        let mut opts = test_combined_options();
        let on_check_parse = CheckDupesSchedule::DupesOnCheckParse;

        assert_eq!(check_dupes_schedule(&opts), on_check_parse);

        opts.run_health = false;
        assert_eq!(check_dupes_schedule(&opts), CheckDupesSchedule::Concurrent);

        opts.run_health = true;
        opts.run = combined_run(&[(Some(fallow_config::PlannedAnalysis::Duplication), true)]);
        assert_eq!(check_dupes_schedule(&opts), CheckDupesSchedule::Concurrent);

        opts.run = combined_run(&[
            (None, true),
            (Some(fallow_config::PlannedAnalysis::DeadCode), false),
            (Some(fallow_config::PlannedAnalysis::Health), false),
            (Some(fallow_config::PlannedAnalysis::Duplication), false),
        ]);
        assert_eq!(check_dupes_schedule(&opts), on_check_parse);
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
