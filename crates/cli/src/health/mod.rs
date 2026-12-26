//! `fallow health` complexity / health command.
//!
//! The command-neutral analysis pipeline (scoring, hotspots, targets, grouping,
//! coverage gaps, vital signs, report assembly) lives in
//! `fallow_engine::health` API. This module owns the CLI orchestration that the
//! engine intentionally does not: command option validation, workspace /
//! changed-file / shared-diff scope resolution, CODEOWNERS-backed
//! grouping-resolver construction, the runtime coverage sidecar seam,
//! telemetry recording, exit-code gating, and human / machine rendering.

use crate::report::ReportContextFlags;
use fallow_config::ResolvedConfigFlags;
use fallow_engine::health::HealthExecutionFlags;
use fallow_engine::health::HealthGateFlags;
pub mod mutation_report;
mod stale_threshold_override;

/// Lowest per-call cost on the cognitive basis. A function with cognitive
/// complexity 0 still does work on each call, as a straight-line function
/// gives `inner_iterations_per_call` 1.0 on the measured basis.
pub const MIN_COGNITIVE_COST: u16 = 1;

/// Health scoring helpers, re-exported from the engine for CLI consumers that
/// still address them through `crate::health::scoring`.
pub use fallow_engine::health::scoring;

use std::process::ExitCode;
use std::time::Instant;

use fallow_config::OutputFormat;
use fallow_engine::health::{
    HealthDeltaMode, HealthError, HealthExecutionOptions, HealthGateOptions, HealthPipelineInputs,
    HealthScopeInputs, HealthSeams, HealthSharedParseData, HealthSort, validate_health_churn_file,
};
use fallow_engine::resolved_run::Runnable;

use crate::check::resolve_workspace_scope;
use crate::error::{emit_error, emit_input_error};
use crate::exit_codes::ErrorExitCode;
use crate::report;
use crate::report::OwnershipResolver;

/// Sort criteria for complexity output.
#[derive(Clone, clap::ValueEnum)]
pub enum SortBy {
    Severity,
    Cyclomatic,
    Cognitive,
    Lines,
}

impl From<SortBy> for HealthSort {
    fn from(sort: SortBy) -> Self {
        match sort {
            SortBy::Severity => Self::Severity,
            SortBy::Cyclomatic => Self::Cyclomatic,
            SortBy::Cognitive => Self::Cognitive,
            SortBy::Lines => Self::Lines,
        }
    }
}

pub type HealthOptions<'a> = HealthExecutionOptions<'a>;

/// CLI-only semantic overlay options for `health --type-coupling`.
pub struct TypeAwareHealthOptions<'a> {
    /// CLI override: `Some(true)` for `--type-aware`, `Some(false)` for
    /// `--no-type-aware`, `None` when neither flag was passed.
    pub enabled: Option<bool>,
    pub requested: bool,
    pub unfiltered: bool,
    pub projects: &'a [std::path::PathBuf],
    pub require: Option<fallow_config::TypeAwareRequire>,
}

/// Resolve the diff index for a health run: an explicit `--diff-file` index
/// wins, otherwise the process-shared diff cache when the caller opted in.
fn health_diff_index<'a>(opts: &HealthOptions<'a>) -> Option<&'a fallow_output::DiffIndex> {
    match opts.diff_index {
        Some(index) => Some(index),
        None if opts
            .flags
            .contains(HealthExecutionFlags::USE_SHARED_DIFF_INDEX) =>
        {
            crate::report::ci::diff_filter::shared_diff_index()
        }
        None => None,
    }
}

/// Build the CODEOWNERS / package-backed grouping resolver for `--group-by`.
fn build_health_group_resolver(
    opts: &HealthOptions<'_>,
    config: &fallow_config::ResolvedConfig,
) -> Result<Option<OwnershipResolver>, ExitCode> {
    crate::runtime_support::build_ownership_resolver_for_mode(
        opts.group_by,
        opts.root,
        crate::codeowners::CodeOwnersPath::of(config),
        &config.workspace_patterns,
        &config.ignore_workspaces,
        opts.output,
    )
}

/// Record health telemetry from the finished report. Mirrors the per-analysis
/// telemetry the other commands record; lives in the CLI because the telemetry
/// sinks are process-global CLI state.
fn record_health_telemetry(report: &fallow_output::HealthReport, coverage_gaps_has_findings: bool) {
    let count = report.findings.len() + report.threshold_findings.len();
    if coverage_gaps_has_findings && count == 0 {
        crate::run_facts::observe(|facts| facts.note_findings_present(true));
    } else {
        crate::run_facts::observe(|facts| facts.note_result_count(count));
    }
    crate::run_facts::observe(|facts| {
        facts.note_analysis_scale(
            Some(report.summary.files_analyzed),
            Some(report.summary.functions_analyzed),
        );
    });
}

/// Build the engine seam callbacks: the runtime coverage sidecar adapter and
/// the graph-structure telemetry hook.
fn health_seams<'a>() -> HealthSeams<'a> {
    HealthSeams {
        runtime_coverage_provider: Some(&crate::ext_dispatch::ExtensionCoverageProvider),
        note_graph_structure: &|module_count, edge_count| {
            crate::run_facts::observe(|facts| {
                facts.note_graph_structure_counts(module_count, edge_count);
            });
        },
    }
}

/// Resolve the command-neutral scope inputs the engine needs: changed files,
/// the diff index, workspace roots, and the grouping resolver.
///
/// `files` is the analyzed set, which sizes the scope an applied
/// `--changed-since` leaves.
fn build_health_scope_inputs<'a>(
    opts: &HealthOptions<'a>,
    config: &fallow_config::ResolvedConfig,
    files: &[fallow_types::discover::DiscoveredFile],
) -> Result<HealthScopeInputs<'a, OwnershipResolver>, ExitCode> {
    let changed_files = match (opts.changed_since, opts.changed_files) {
        (Some(git_ref), Some(files)) => {
            crate::requests::record_changed_since_applied(git_ref, files);
            Some(files.clone())
        }
        (Some(git_ref), None) => crate::requests::resolve_changed_since(opts.root, git_ref),
        (None, Some(files)) => Some(files.clone()),
        (None, None) => None,
    };
    crate::requests::measure_changed_since_scope(files);
    let diff_index = health_diff_index(opts);
    let ws_roots = resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        &config.workspace_patterns,
        &config.ignore_workspaces,
        opts.output,
    )?;
    let ws_roots =
        fallow_engine::workspace_scope::WorkspaceScope::with_root(ws_roots, opts.scope.as_ref());
    let group_resolver = build_health_group_resolver(opts, config)?;
    Ok(HealthScopeInputs {
        changed_files,
        diff_index,
        ws_roots,
        group_resolver,
    })
}

/// Translate an engine [`HealthError`] into a CLI exit code at the command
/// boundary. `Message` is rendered here (the engine no longer prints fatal
/// errors); `Printed` was already emitted by a lower layer (the runtime-coverage
/// seam), so its exit code is honored without a second error document.
fn health_err_to_exit(error: HealthError, output: OutputFormat) -> ExitCode {
    match error {
        HealthError::Message {
            message,
            exit_code,
            code,
        } => {
            if let Some(code) = code {
                crate::error::emit_coded_error_with_style(
                    &message,
                    Some(&code),
                    ErrorExitCode::passthrough(exit_code),
                    output,
                    crate::json_style::JsonStyle::default(),
                )
            } else {
                emit_error(&message, ErrorExitCode::passthrough(exit_code), output)
            }
        }
        HealthError::Printed(code) => ExitCode::from(code),
    }
}

/// The config of a health run and the time to get it: the config of the
/// health analysis of the resolved run. The coverage-root and churn-file
/// inputs and the baseline destination are checked first, and a malformed
/// input exits 2.
pub fn load_health_config_in(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
) -> Result<(fallow_config::ResolvedConfig, f64), ExitCode> {
    if let Some(code) = crate::baseline_gate::refuse_save_before_analysis(
        opts.root,
        opts.save_baseline,
        fallow_engine::baseline::BaselineKind::Health,
        opts.output,
    ) {
        return Err(code);
    }
    fallow_engine::health::validate_coverage_root_absolute(opts.coverage_inputs.coverage_root)
        .map_err(|e| emit_input_error(&e, opts.output))?;
    validate_health_churn_file(opts).map_err(|e| health_err_to_exit(e, opts.output))?;
    let t = Instant::now();
    let mut config = run.config().clone();
    if opts
        .gates
        .flags
        .contains(HealthGateFlags::FAIL_ON_PARSE_ERROR)
    {
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::FAIL_ON_PARSE_ERROR);
    }
    if opts
        .flags
        .contains(HealthExecutionFlags::SHALLOW_DIRECTORIES)
    {
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::CALL_FACTS_REQUESTED);
    }
    let config_ms = t.elapsed().as_secs_f64() * 1000.0;
    Ok((config, config_ms))
}

/// Run health analysis using pre-parsed modules from the dead-code pipeline.
///
/// Skips file discovery and parsing (saves ~1.9s on 21K-file projects).
/// `pre_computed_duplication` is a duplication report over the project files
/// with the duplication config. Health uses it in place of its own duplicate
/// detection when the health scope holds every file, and runs the scoped
/// detection otherwise. `run` is the health analysis of a resolved run.
pub fn execute_health_with_shared_parse_in(
    opts: &HealthOptions<'_>,
    shared: HealthSharedParseData,
    pre_computed_duplication: Option<std::sync::Arc<fallow_engine::duplication::DuplicationReport>>,
    run: Runnable<'_>,
) -> Result<HealthResult, ExitCode> {
    let (config, config_ms) = load_health_config_in(opts, run)?;
    execute_health_with_shared_parse_and_config(
        opts,
        shared,
        pre_computed_duplication,
        config,
        config_ms,
    )
}

/// Run health analysis using pre-parsed modules and an optional in-memory delta
/// mode for `fallow audit`.
pub fn execute_health_with_shared_parse_and_delta_in<'a>(
    opts: &HealthOptions<'a>,
    shared: HealthSharedParseData,
    pre_computed_duplication: Option<std::sync::Arc<fallow_engine::duplication::DuplicationReport>>,
    run: Runnable<'_>,
    delta_mode: Option<HealthDeltaMode<'a>>,
) -> Result<HealthResult, ExitCode> {
    let (config, config_ms) = load_health_config_in(opts, run)?;
    execute_health_with_shared_parse_and_config_with_delta(
        opts,
        shared,
        pre_computed_duplication,
        config,
        config_ms,
        delta_mode,
    )
}

/// [`execute_health_with_shared_parse_in`] with a config that the caller loaded
/// through [`load_health_config_in`]. `config_ms` is the time of that load.
pub fn execute_health_with_shared_parse_and_config(
    opts: &HealthOptions<'_>,
    shared: HealthSharedParseData,
    pre_computed_duplication: Option<std::sync::Arc<fallow_engine::duplication::DuplicationReport>>,
    config: fallow_config::ResolvedConfig,
    config_ms: f64,
) -> Result<HealthResult, ExitCode> {
    execute_health_with_shared_parse_and_config_with_delta(
        opts,
        shared,
        pre_computed_duplication,
        config,
        config_ms,
        None,
    )
}

fn execute_health_with_shared_parse_and_config_with_delta<'a>(
    opts: &HealthOptions<'a>,
    shared: HealthSharedParseData,
    pre_computed_duplication: Option<std::sync::Arc<fallow_engine::duplication::DuplicationReport>>,
    config: fallow_config::ResolvedConfig,
    config_ms: f64,
    delta_mode: Option<HealthDeltaMode<'a>>,
) -> Result<HealthResult, ExitCode> {
    let scope_inputs = build_health_scope_inputs(opts, &config, &shared.files)?;
    let workspace_diagnostics = fallow_config::workspace_diagnostics_for(&config);
    let workspaces = shared.workspaces;
    let seams = health_seams();
    // The health pass holds the last other reference to the parsed modules.
    // This reference makes the helper thread, not the report thread, free them.
    let modules = std::sync::Arc::clone(&shared.modules);
    let is_capture = matches!(delta_mode, Some(HealthDeltaMode::Capture { .. }));
    let is_replay = matches!(delta_mode, Some(HealthDeltaMode::Replay { .. }));
    let pipeline_input = HealthPipelineInputs {
        config,
        files: shared.files,
        modules: shared.modules,
        config_ms,
        discover_ms: 0.0,
        parse_ms: 0.0,
        parse_cpu_ms: 0.0,
        shared_parse: true,
        pre_computed_analysis: shared.analysis_output,
        dead_code_results: shared.dead_code_results,
        styling_artifacts: None,
        pre_computed_duplication,
        workspaces,
        workspace_diagnostics,
    };
    let result = fallow_engine::programmatic::execute_health_pipeline(
        opts,
        pipeline_input,
        scope_inputs,
        &seams,
        delta_mode,
    );
    // Release HEAD's `Arc<[ModuleInfo]>` synchronously when capturing delta so
    // `AuditDeadCodeDeltaState` gets exclusive ownership for zero-copy in-place
    // base module patching.
    if is_capture {
        drop(modules);
    } else {
        crate::check::drop_in_background(modules);
    }
    let (analysis, saved_baseline_mode) = result.map_err(|e| health_err_to_exit(e, opts.output))?;
    if !is_replay {
        record_health_telemetry(&analysis.report, analysis.coverage_gaps_has_findings);
    }
    Ok(HealthResult {
        analysis,
        saved_baseline_mode,
    })
}

/// Run the health analysis with the health analysis of a resolved run.
pub fn execute_health_in(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
) -> Result<HealthResult, ExitCode> {
    let (config, config_ms) = load_health_config_in(opts, run)?;
    execute_health_with_config(opts, config, config_ms, run)
}

/// Run the health analysis with `config`. With `run`, the session opens from
/// the health analysis of the run, and `config` must keep its decided fields.
pub fn execute_health_with_config(
    opts: &HealthOptions<'_>,
    config: fallow_config::ResolvedConfig,
    config_ms: f64,
    run: Runnable<'_>,
) -> Result<HealthResult, ExitCode> {
    let seams = health_seams();
    let result = execute_health_with_config_and_seams(opts, config, run, config_ms, &seams)?;
    record_health_telemetry(&result.report, result.coverage_gaps_has_findings);
    Ok(result)
}

fn execute_health_with_config_and_seams(
    opts: &HealthOptions<'_>,
    config: fallow_config::ResolvedConfig,
    run: Runnable<'_>,
    config_ms: f64,
    seams: &HealthSeams<'_>,
) -> Result<HealthResult, ExitCode> {
    let input = fallow_engine::programmatic::prepare_health_pipeline(opts, config, run, config_ms)
        .map_err(|e| emit_input_error(&format!("analysis failed: {e}"), opts.output))?;
    let scope_inputs = build_health_scope_inputs(opts, &input.config, &input.files)?;
    fallow_engine::programmatic::execute_health_pipeline(opts, input, scope_inputs, seams, None)
        .map(|(analysis, saved_baseline_mode)| HealthResult {
            analysis,
            saved_baseline_mode,
        })
        .map_err(|e| health_err_to_exit(e, opts.output))
}

/// Run `fallow health` and print the report. `run` is the health analysis
/// of the resolved run.
pub fn run_health(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
    json_style: crate::json_style::JsonStyle,
    type_aware: &TypeAwareHealthOptions<'_>,
    mutation_report: Option<&std::path::Path>,
) -> ExitCode {
    let mutation_evidence = match mutation_report.map(mutation_report::read_mutation_evidence) {
        Some(Err(error)) => {
            return crate::error::emit_programmatic_error(&error, opts.output, json_style);
        }
        evidence => evidence.and_then(Result::ok),
    };
    let (config, config_ms) = match load_health_config_in(opts, run) {
        Ok(config) => config,
        Err(code) => return code,
    };
    let resolved_type_aware = match resolve_type_aware_health_options(type_aware, run, &config) {
        Ok(options) => options,
        Err(message) => return emit_input_error(&message, opts.output),
    };
    let requested = type_aware.requested || (type_aware.unfiltered && resolved_type_aware.enabled);
    let mut degraded_meta = None;
    let semantic = if requested {
        let enabled = resolved_type_aware.enabled;
        if !enabled {
            return emit_input_error(
                "--type-coupling requires --type-aware or typeAware.enabled in config",
                opts.output,
            );
        }
        let projects = resolved_type_aware.projects;
        let require = resolved_type_aware.require;
        match fallow_type_aware::analyze_type_coupling(opts.root, &config, &projects) {
            Ok(outcome) => Some(outcome),
            Err(error) => {
                match crate::type_aware_degrade::degrade_or_fail(
                    &crate::type_aware_degrade::DegradeContext {
                        root: opts.root,
                        error: &error.to_string(),
                        failure_label: "Type-aware coupling failed",
                        require,
                        quiet: opts.flags.contains(HealthExecutionFlags::QUIET),
                        output: opts.output,
                        refinable_lowered: false,
                    },
                ) {
                    Ok(meta) => degraded_meta = Some(meta),
                    Err(code) => return code,
                }
                None
            }
        }
    } else {
        None
    };
    let mut execution_opts = opts.clone();
    // The standalone run owns the unmatched-coverage gate, so the config key
    // arms it here and not in `audit` or the combined run.
    if config.health.fail_on_unmatched_coverage {
        execution_opts
            .gates
            .flags
            .insert(HealthGateFlags::FAIL_ON_UNMATCHED_COVERAGE);
    }
    if let Some(identity) = semantic
        .as_ref()
        .and_then(|outcome| outcome.type_aware.meta.identity.clone())
    {
        execution_opts.analysis_identity = identity;
    }
    let mut result = match execute_health_with_config(&execution_opts, config, config_ms, run) {
        Ok(result) => result,
        Err(code) => return code,
    };
    // The policy this run resolved from the flag, the environment or the
    // config. The config alone misses `--type-aware-require`.
    let required_completeness = resolved_type_aware.require.into();
    result.type_aware_meta = semantic
        .map(|outcome| {
            let mut meta = outcome.type_aware.meta;
            meta.required_completeness = Some(required_completeness);
            meta
        })
        .or(degraded_meta);
    if let Some(evidence) = mutation_evidence.as_ref() {
        mutation_report::attach_to_result(&mut result, evidence);
    }
    print_run_notes(&result, opts, json_style);
    report_loaded_baseline(&mut result, opts.baseline);
    if let Some(grouping) = result.grouping.as_ref() {
        crate::requests::record_group_filter(
            grouping,
            opts.flags.contains(HealthExecutionFlags::QUIET),
        );
    }
    let gates = fallow_engine::programmatic::gates::health::standalone_gate_options(
        &opts.gates,
        &result.analysis,
    );
    print_health_result(
        &result,
        HealthPrintOptions {
            flags: standalone_print_flags(opts),
            gates,
            baseline_path: opts.baseline,
            type_aware_scope: None,
            json_style,
        },
    )
}

fn standalone_print_flags(opts: &HealthOptions<'_>) -> HealthPrintFlags {
    fallow_types::flag_set!(HealthPrintFlags {
        QUIET: opts.flags.contains(HealthExecutionFlags::QUIET),
        EXPLAIN: opts.flags.contains(HealthExecutionFlags::EXPLAIN),
        SUMMARY: opts.flags.contains(HealthExecutionFlags::SUMMARY),
        SUMMARY_HEADING: true,
        SHOW_EXPLAIN_TIP: true,
        CSS_REQUESTED: opts.flags.contains(HealthExecutionFlags::CSS),
        EXIT_REASON: true,
    })
}

/// The gate options of a standalone run, with the config keys resolved.
///
/// The standalone run owns the parse-error gate and the
/// stale-threshold-override gate, and it arms the unmatched-coverage gate
/// from `health.failOnUnmatchedCoverage`. The config already holds the
/// `--fail-on-parse-error` flag and the `failOnParseError` key. The
/// stale-threshold-override flags win over the
/// `health.failOnStaleThresholdOverride` key.
pub struct ResolvedTypeAwareHealthOptions {
    pub enabled: bool,
    pub projects: Vec<std::path::PathBuf>,
    pub require: fallow_config::TypeAwareRequire,
}

/// The type-aware settings of a health run: the flags of `options` over the
/// environment of `run` and the config.
///
/// # Errors
///
/// Returns the message of a `FALLOW_TYPE_AWARE` or
/// `FALLOW_TYPE_AWARE_REQUIRE` value that the run cannot use.
pub fn resolve_type_aware_health_options(
    options: &TypeAwareHealthOptions<'_>,
    run: Runnable<'_>,
    config: &fallow_config::ResolvedConfig,
) -> Result<ResolvedTypeAwareHealthOptions, String> {
    let values = crate::check::type_aware_values(
        Some(run.run()),
        &crate::check::TypeAwareRequest {
            enabled: options.enabled,
            config_override: None,
            projects: options.projects,
            require: options.require,
            finding_filters_active: false,
        },
        &config.type_aware,
        &config.root,
    )?;
    Ok(ResolvedTypeAwareHealthOptions {
        enabled: values.enabled,
        projects: values.projects,
        require: values.require,
    })
}

/// Result of executing health analysis without printing.
pub struct HealthResult {
    pub analysis: fallow_engine::health::HealthAnalysisResult<OwnershipResolver>,
    pub saved_baseline_mode: fallow_output::BaselineMode,
}

impl std::ops::Deref for HealthResult {
    type Target = fallow_engine::health::HealthAnalysisResult<OwnershipResolver>;

    fn deref(&self) -> &Self::Target {
        &self.analysis
    }
}

impl std::ops::DerefMut for HealthResult {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.analysis
    }
}

impl HealthResult {
    /// Count the blocking findings from the findings this result still lists.
    ///
    /// `audit` lowers gate severities after health analysis, so it calls this
    /// to keep the findings gate aligned with its adjusted list.
    #[must_use]
    pub fn with_listed_findings_gate(mut self) -> Self {
        self.analysis.findings_gate =
            fallow_engine::health::HealthFindingsGate::from_findings(self.report.findings.iter());
        self
    }

    /// The view of this result that the audit attribution reads.
    pub fn audit_view(&self) -> fallow_engine::audit::audit_run::HealthView<'_> {
        fallow_engine::audit::audit_run::HealthView {
            report: &self.report,
            root: &self.config.root,
            config: &self.config,
            branching: Some(&self.branching_by_file),
            split_facts: Some(&self.split_facts_by_file),
        }
    }
}

fallow_types::flag_set! {
    /// Flags for [`HealthPrintOptions`].
    pub(crate) struct HealthPrintFlags {
        QUIET,
        EXPLAIN,
        SUMMARY,
        SUMMARY_HEADING,
        SHOW_EXPLAIN_TIP,
        SKIP_SCORE_AND_TREND,
        /// Whether `--css` was requested. Forwarded to the human renderer so an empty
        /// CSS result (no import-reachable stylesheet) is explained rather than
        /// silently omitted. Defaults `false` for callers that do not request CSS.
        CSS_REQUESTED,
        /// Print the stderr line that names the gates behind a non-zero exit. False
        /// when the caller owns the exit code, as `audit` does, or prints one line
        /// for all its sections, as the bare run does.
        EXIT_REASON,
    }
}

/// Print health results and return appropriate exit code.
///
/// When the combined report includes a score or trend,
/// `skip_score_and_trend` MUST be `true`: the orientation header already
/// renders both blocks and rendering them a second time here would duplicate
/// the lines. Standalone `fallow health` invocations pass `false`.
///
/// Exit-code gating (when `report_only` is `false`): the score gate
/// (`--min-score`), the findings gate (`--min-severity`, or every blocking
/// finding otherwise), the runtime-coverage gate, the opt-in stale-baseline
/// gate (`--fail-on-stale-baseline`) and the coverage-gap gate are
/// OR-combined. `report_only` short-circuits all of them to
/// `ExitCode::SUCCESS` after rendering. Combined and audit callers pass
/// `report_only: false` (they own their own gate semantics).
///
/// Callers that pass `min_score: Some(_)` must ensure
/// `result.report.health_score` is `Some` (the CLI guarantees this because
/// `--min-score` implies `--score`). If the score is missing the score gate
/// cannot evaluate, so a direct API caller that requests a score gate without
/// computing the score would get a permissive `ExitCode::SUCCESS`.
#[derive(Clone, Copy)]
pub struct HealthPrintOptions<'a> {
    /// Flags for this request.
    pub(crate) flags: HealthPrintFlags,
    pub gates: HealthGateOptions,
    /// Loaded `--baseline` path, so the stale-baseline gate can name the file
    /// to re-save. `None` when no baseline was loaded, which makes the gate
    /// inert.
    pub baseline_path: Option<&'a std::path::Path>,
    pub type_aware_scope: Option<&'static str>,
    pub json_style: crate::json_style::JsonStyle,
}

pub fn print_health_result(result: &HealthResult, options: HealthPrintOptions<'_>) -> ExitCode {
    if options.baseline_path.is_some() {
        crate::baseline_gate::record_unjudged_health(
            result,
            options
                .gates
                .flags
                .contains(HealthGateFlags::FAIL_ON_STALE_BASELINE),
        );
    }
    let mut ctx = health_report_context(result, options);
    let score_unjudged =
        fallow_engine::programmatic::gates::min_score_unjudged(ctx.gate_outcomes.as_ref());
    if score_unjudged {
        crate::requests::incomplete_comparison();
    }
    report::write_json_file(&mut ctx, |ctx| {
        report::print_health_report(
            &result.report,
            result.grouping.as_ref(),
            result.group_resolver.as_ref(),
            ctx,
            OutputFormat::Json,
        )
    });
    let report_code = report::print_health_report(
        &result.report,
        result.grouping.as_ref(),
        result.group_resolver.as_ref(),
        &ctx,
        result.config.output,
    );
    if report_code != ExitCode::SUCCESS {
        return report_code;
    }
    if score_unjudged
        && let (Some(hs), Some(threshold)) = (&result.report.health_score, options.gates.min_score)
    {
        errln!(
            "--min-score {threshold} was not checked: score is {:.1}, but the run did not read the full Git history and the hotspot penalty can subtract up to {:.1} more points. Check out full history (`fetch-depth: 0` or `GIT_DEPTH: \"0\"`), pass `--churn-file`, or remove `--hotspots`, `--targets`, `--trend`, and `--save-snapshot`.",
            hs.score,
            result.unmeasured_score_points,
        );
    }

    // The audit and the bare run print this note one time for all sections.
    if options.flags.contains(HealthPrintFlags::EXIT_REASON) {
        crate::gates::print_unresolved_types_note(
            ctx.gate_outcomes.as_ref(),
            options.flags.contains(HealthPrintFlags::QUIET),
        );
    }
    let code = fallow_engine::programmatic::gates::exit_code(ctx.gate_outcomes.as_ref());
    if options.gates.flags.contains(HealthGateFlags::REPORT_ONLY) {
        note_stale_baseline_gate_stood_down(result, options);
    } else {
        print_health_gate_notes(result, options, ctx.gate_outcomes.as_ref());
    }
    if code != 0 && options.flags.contains(HealthPrintFlags::EXIT_REASON) {
        let list_hint = unlisted_findings_list_hint(result, ctx.gate_outcomes.as_ref());
        crate::gates::print_exit_reason_with_hint(
            &crate::gates::ExitReason {
                gates: ctx.gate_outcomes.as_ref(),
                code,
                fail_on_findings: options
                    .gates
                    .flags
                    .contains(HealthGateFlags::FAIL_ON_FINDINGS),
                quiet: options.flags.contains(HealthPrintFlags::QUIET),
                output: result.config.output,
                own_lines: &[],
            },
            list_hint,
        );
    }
    crate::exit_codes::run_exit_code([code])
}

/// Whether the type-aware completeness gate of this health result fails.
/// The health print and the gate of the bare run both read this rule.
pub fn type_aware_completeness_incomplete(result: &HealthResult) -> bool {
    crate::report::ci::required_type_aware_incomplete(result.type_aware_meta.as_ref())
}

fn health_report_context<'a>(
    result: &'a HealthResult,
    options: HealthPrintOptions<'a>,
) -> report::ReportContext<'a> {
    report::ReportContext {
        package_baselines: &[],
        root: &result.config.root,
        rules: &result.config.rules,
        workspace_diagnostics: &result.workspace_diagnostics,
        elapsed: result.elapsed,
        flags: fallow_types::flag_set!(ReportContextFlags {
            QUIET: options.flags.contains(HealthPrintFlags::QUIET),
            EXPLAIN: options.flags.contains(HealthPrintFlags::EXPLAIN),
            SUMMARY: options.flags.contains(HealthPrintFlags::SUMMARY),
            SUMMARY_HEADING: options.flags.contains(HealthPrintFlags::SUMMARY_HEADING),
            SHOW_EXPLAIN_TIP: options.flags.contains(HealthPrintFlags::SHOW_EXPLAIN_TIP),
            SKIP_SCORE_AND_TREND: options
                .flags
                .contains(HealthPrintFlags::SKIP_SCORE_AND_TREND),
            CSS_REQUESTED: options.flags.contains(HealthPrintFlags::CSS_REQUESTED),
            INCLUDE_FRAGMENTS: true,
        }),
        type_aware: result.type_aware_meta.as_ref(),
        type_aware_scope: options.type_aware_scope,
        group_by: None,
        top: None,
        baseline_matched: None,
        baseline_staleness: None,
        finding_id_query: None,
        gate_outcomes: health_gate_outcomes(result, options),
        failed_parse_files: 0,
        json_style: options.json_style,
        architecture_layout: report::ArchitectureLayout::Embedded,
    }
}

/// The gates a health run armed, for the envelope's `gate_outcomes`. The
/// verdicts read the same values as the exit path.
fn health_gate_outcomes(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<fallow_output::GateOutcomes> {
    crate::gates::health_gate_outcomes(&fallow_engine::programmatic::gates::health::inputs(
        &result.analysis,
        &options.gates,
    ))
}

fn stale_threshold_override_level(
    options: HealthPrintOptions<'_>,
) -> Option<fallow_config::StaleThresholdOverrideLevel> {
    options
        .gates
        .stale_threshold_override
        .and_then(fallow_config::FailOnStaleThresholdOverride::level)
}

/// Whether the `stale-threshold-override` gate fails the run. Prints the
/// out-of-date entries on stderr when it does.
fn stale_threshold_override_gate_failed(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> bool {
    let Some(level) = stale_threshold_override_level(options) else {
        return false;
    };
    let Some(verdict) = stale_threshold_override::result_verdict(result, level) else {
        errln!(
            "Note: the stale-threshold-override gate did not run: the run analyzed only part \
             of the project, so an entry can match nothing only because its file was not \
             analyzed."
        );
        return false;
    };
    stale_threshold_override::print_verdict(&verdict, &result.config.health.threshold_overrides);
    !verdict.offenders.is_empty()
}

/// Whether the unmatched-coverage gate fails the run. Prints the reason to
/// stderr in the human format.
fn unmatched_coverage_gate_failed(result: &HealthResult, options: HealthPrintOptions<'_>) -> bool {
    let failed = fallow_engine::programmatic::gates::health::unmatched_coverage_outcome(
        &result.analysis,
        &options.gates,
    )
    .as_ref()
    .is_some_and(fallow_output::GateOutcome::fails_run);
    if failed
        && !options.flags.contains(HealthPrintFlags::QUIET)
        && matches!(result.config.output, fallow_config::OutputFormat::Human)
    {
        let reason = if result.report.crap_unmatched.is_none() {
            "no coverage map was loaded".to_owned()
        } else {
            let count = fallow_engine::programmatic::gates::health::gated_unmatched_functions(
                &result.report,
            )
            .count();
            let noun = if count == 1 { "function" } else { "functions" };
            format!("the coverage map does not match {count} {noun} at the CRAP threshold")
        };
        errln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Failure,
                format_args!("Unmatched-coverage gate failed: {reason}.")
            )
        );
    }
    failed
}

/// Print all applicable diagnostics, including when another gate already failed.
fn print_health_gate_notes(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
    gates: Option<&fallow_output::GateOutcomes>,
) {
    use fallow_output::GateName;
    let failed = |name| {
        gates
            .and_then(|rows| rows.get(&name))
            .filter(|row| row.fails_run())
    };
    if let Some(outcome) = failed(GateName::ParseError) {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
    if failed(GateName::HealthMinScore).is_some()
        && !options.flags.contains(HealthPrintFlags::QUIET)
        && matches!(result.config.output, OutputFormat::Human)
        && let (Some(hs), Some(threshold)) = (&result.report.health_score, options.gates.min_score)
    {
        errln!(
            "Health score {:.1} ({}) is below minimum threshold {:.0}",
            hs.score,
            hs.grade,
            threshold
        );
    }
    if !options.flags.contains(HealthPrintFlags::QUIET)
        && matches!(result.config.output, OutputFormat::Human)
        && !result
            .report
            .findings
            .iter()
            .any(|finding| finding.blocks())
    {
        if let (Some(outcome), Some(floor)) = (
            failed(GateName::HealthMinSeverity),
            options.gates.min_severity,
        ) {
            let count = result.findings_gate.blocking_at_or_above(floor);
            let noun = if count == 1 { "finding" } else { "findings" };
            let label = outcome.threshold_label.as_deref().unwrap_or("threshold");
            errln!(
                "{}",
                crate::report::human_status_line(
                    crate::report::HumanStatus::Failure,
                    format_args!(
                        "Gate health-min-severity failed ({count} blocking {noun} at or above \
                         {label} not listed). Run `fallow health --complexity` to list them, or \
                         pass `--report-only`."
                    )
                )
            );
        } else if failed(GateName::HealthFindings).is_some()
            && result.findings_gate.blocking() > 0
            && !result
                .report
                .threshold_findings
                .iter()
                .any(|row| row.blocks())
        {
            let count = result.findings_gate.blocking();
            let noun = if count == 1 { "finding" } else { "findings" };
            errln!(
                "{}",
                crate::report::human_status_line(
                    crate::report::HumanStatus::Failure,
                    format_args!(
                        "Gate health-findings failed ({count} blocking {noun} not listed). Run \
                         `fallow health --complexity` to list them, or pass `--report-only`."
                    )
                )
            );
        }
    }
    crate::baseline_gate::health_gate_failed(
        result,
        options.baseline_path,
        options
            .gates
            .flags
            .contains(HealthGateFlags::FAIL_ON_STALE_BASELINE),
    );
    stale_threshold_override_gate_failed(result, options);
    unmatched_coverage_gate_failed(result, options);
}

/// Hint for non-human or `--quiet` failing runs when health findings failed
/// a gate without any finding row being listed.
fn unlisted_findings_list_hint(
    result: &HealthResult,
    gates: Option<&fallow_output::GateOutcomes>,
) -> Option<&'static str> {
    use fallow_output::GateName;
    if (!result.report.findings.is_empty() || !result.report.threshold_findings.is_empty())
        && !matches!(result.config.output, OutputFormat::Badge)
    {
        return None;
    }
    let gates = gates?;
    let severity_failed = gates
        .get(&GateName::HealthMinSeverity)
        .is_some_and(fallow_output::GateOutcome::fails_run);
    let findings_failed = gates
        .get(&GateName::HealthFindings)
        .is_some_and(fallow_output::GateOutcome::fails_run)
        && result.findings_gate.blocking() > 0;
    (severity_failed || findings_failed)
        .then_some("Run `fallow health --complexity` to list the findings.")
}

/// The stderr notes of a standalone run: the `--performance` panel and the
/// `health.ignore` globs that match no file.
fn print_run_notes(
    result: &HealthResult,
    opts: &HealthOptions<'_>,
    json_style: crate::json_style::JsonStyle,
) {
    if let Some(ref timings) = result.timings {
        report::print_health_performance(timings, opts.output, json_style);
    }
    report::config_pattern_text::print_section_stderr_notes(
        &result.workspace_diagnostics,
        opts.output,
        opts.flags.contains(HealthExecutionFlags::QUIET),
    );
    warn_measured_crap_coverage_without_map(result, opts);
}

/// Say that `measured` CRAP coverage had no effect, because the run loaded no
/// coverage map.
fn warn_measured_crap_coverage_without_map(result: &HealthResult, opts: &HealthOptions<'_>) {
    let measured = opts
        .coverage_inputs
        .crap_coverage
        .resolve(result.config.health.crap_coverage)
        == fallow_config::CrapCoverage::Measured;
    // The engine sets `summary.crap_coverage` only when a map is loaded.
    if !measured
        || opts.flags.contains(HealthExecutionFlags::QUIET)
        || result.report.summary.crap_coverage.is_some()
    {
        return;
    }
    errln!(
        "{}",
        crate::report::human_status_line(
            crate::report::HumanStatus::Warning,
            format_args!(
                "CRAP coverage `measured` has no effect: no coverage map was loaded, so CRAP scores are static estimates. Pass `--coverage <coverage-final.json>`."
            )
        )
    );
}

/// Record the source of the loaded baseline, and record the baseline for the
/// `recheck-baseline` next step.
///
/// Both happen here rather than at the engine's load site, which cannot reach
/// CLI runtime state, and only for the standalone command: `audit` and the
/// combined run build their next steps from their own builders and would
/// otherwise offer a `health` path on an envelope that is not health's.
fn report_loaded_baseline(result: &mut HealthResult, baseline_path: Option<&std::path::Path>) {
    let Some(path) = baseline_path else {
        return;
    };
    annotate_loaded_health_baseline(result, baseline_path);
    let Some(staleness) = result.report.summary.baseline_staleness.as_ref() else {
        return;
    };
    crate::output_runtime::set_loaded_baseline(crate::output_runtime::LoadedBaselineRecheck {
        saved_mode: fallow_output::BaselineMode::default(),
        command: "health",
        path: path.display().to_string(),
        baseline_entries: staleness.baseline_entries,
        scope_reasons: staleness.scope_reasons,
    });
}

/// Write the source of the loaded health baseline into
/// `baseline_staleness.source`.
///
/// Split from [`report_loaded_baseline`] because `fallow audit` and the combined
/// run need the source and must not get the `recheck-baseline` record beside it:
/// a `fallow health` next step on their envelope would point at the wrong report.
pub fn annotate_loaded_health_baseline(
    result: &mut HealthResult,
    baseline_path: Option<&std::path::Path>,
) {
    if baseline_path.is_none() {
        return;
    }
    let Some(staleness) = result.report.summary.baseline_staleness.as_mut() else {
        return;
    };
    staleness.source =
        crate::config_baselines::recorded_source(fallow_engine::baseline::BaselineKind::Health);
}

/// Say that `--report-only` suppressed the gate, so a job that passes both
/// flags learns its baseline was never judged instead of going green forever.
///
/// `--report-only` is an explicit request never to fail the run, so the gate
/// obeys it rather than overriding it; it just does not obey it in silence.
fn note_stale_baseline_gate_stood_down(result: &HealthResult, options: HealthPrintOptions<'_>) {
    let Some(staleness) = result.report.summary.baseline_staleness.as_ref() else {
        return;
    };
    // A baseline with no entries gives the gate nothing to judge, so no gate
    // stands down.
    if staleness.baseline_entries == 0 {
        return;
    }
    if staleness.change_scoped
        && options
            .gates
            .flags
            .contains(HealthGateFlags::FAIL_ON_STALE_BASELINE)
    {
        crate::baseline_gate::health_gate_failed(result, options.baseline_path, true);
        return;
    }
    crate::baseline_gate::note_stood_down(
        options.baseline_path,
        options
            .gates
            .flags
            .contains(HealthGateFlags::FAIL_ON_STALE_BASELINE),
        "--report-only never fails a run",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::exit_gate_failed;
    use fallow_config::{FallowConfig, OutputFormat};
    use fallow_engine::health::HealthGateFlags;
    use fallow_output::{ComplexityViolation, ExceededThreshold, FindingSeverity};
    use std::path::PathBuf;
    use std::time::Duration;

    fn make_finding(name: &str, exceeded: ExceededThreshold) -> ComplexityViolation {
        ComplexityViolation {
            path: PathBuf::from("/project/src/a.ts"),
            name: name.to_string(),
            line: 1,
            col: 0,
            cyclomatic: match exceeded {
                ExceededThreshold::Cyclomatic
                | ExceededThreshold::Both
                | ExceededThreshold::CyclomaticCrap
                | ExceededThreshold::All => 25,
                _ => 8,
            },
            standard_cyclomatic: None,
            cognitive: match exceeded {
                ExceededThreshold::Cognitive
                | ExceededThreshold::Both
                | ExceededThreshold::CognitiveCrap
                | ExceededThreshold::All => 20,
                _ => 5,
            },
            line_count: 10,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            react_hook_profile: None,
            exceeded,
            effective_severity: None,
            severity: FindingSeverity::Moderate,
            crap: exceeded.includes_crap().then_some(30.0),
            mutation: None,
            coverage_pct: None,
            coverage_tier: None,
            coverage_source: None,
            inherited_from: None,
            component_rollup: None,
            contributions: Vec::new(),
            effective_thresholds: None,
            threshold_source: None,
            override_comment_line: None,
            max_file_lines: None,
        }
    }

    fn test_resolved_config() -> fallow_config::ResolvedConfig {
        FallowConfig::default().resolve(
            PathBuf::from("/project"),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    }

    fn fx_summary(
        tracked: usize,
        hit: usize,
        unhit: usize,
        untracked: usize,
    ) -> fallow_output::RuntimeCoverageSummary {
        #[expect(
            clippy::cast_precision_loss,
            reason = "test fixture totals are tiny, f64 precision is fine"
        )]
        let coverage_percent = if tracked == 0 {
            0.0
        } else {
            (hit as f64 / tracked as f64) * 100.0
        };
        fallow_output::RuntimeCoverageSummary {
            data_source: fallow_output::RuntimeCoverageDataSource::Local,
            last_received_at: None,
            functions_tracked: Some(tracked),
            functions_hit: hit,
            functions_unhit: Some(unhit),
            functions_untracked: untracked,
            coverage_percent: Some(coverage_percent),
            trace_count: 512,
            period_days: 7,
            deployments_seen: 2,
            ..Default::default()
        }
    }

    fn fx_evidence(
        static_status: &str,
        test_coverage: &str,
        v8_tracking: &str,
    ) -> fallow_output::RuntimeCoverageEvidence {
        fallow_output::RuntimeCoverageEvidence {
            static_status: static_status.to_owned(),
            test_coverage: test_coverage.to_owned(),
            test_only_reference: None,
            v8_tracking: v8_tracking.to_owned(),
            untracked_reason: None,
            observation_days: 7,
            deployments_observed: 2,
        }
    }

    fn fx_health_score(score: f64, grade: &'static str) -> fallow_output::HealthScore {
        fallow_output::HealthScore {
            formula_version: 2,
            score,
            grade,
            penalties: fallow_output::HealthScorePenalties {
                dead_files: None,
                dead_exports: None,
                complexity: 0.0,
                p90_complexity: 0.0,
                maintainability: None,
                hotspots: None,
                unused_deps: None,
                circular_deps: None,
                unit_size: None,
                coupling: None,
                duplication: None,
                prop_drilling: None,
            },
        }
    }

    fn fx_gate_result(
        findings: Vec<fallow_output::HealthFinding>,
        score: Option<fallow_output::HealthScore>,
    ) -> HealthResult {
        let findings_gate =
            fallow_engine::health::HealthFindingsGate::from_findings(findings.iter());
        let analysis = fallow_engine::health::HealthAnalysisResult {
            branching_by_file: fallow_engine::health::BranchingByFile::default(),
            split_facts_by_file: fallow_engine::health::SplitFactsByFile::default(),
            report: fallow_output::HealthReport {
                findings,
                health_score: score,
                ..fallow_output::HealthReport::default()
            },
            grouping: None,
            group_resolver: None,
            config: test_resolved_config(),
            workspace_diagnostics: Vec::new(),
            elapsed: Duration::default(),
            timings: None,
            type_aware_meta: None,
            coverage_gaps_has_findings: false,
            coverage_gaps_has_error_findings: false,
            should_fail_on_coverage_gaps: false,
            changed_files_analyzed: None,
            judged_threshold_overrides: None,
            findings_gate,
            unmeasured_score_points: 0.0,
        };
        HealthResult {
            analysis,
            saved_baseline_mode: fallow_output::BaselineMode::default(),
        }
    }

    fn moderate_finding() -> fallow_output::HealthFinding {
        make_finding("moderate", ExceededThreshold::Cyclomatic).into()
    }

    fn critical_finding() -> fallow_output::HealthFinding {
        let mut v = make_finding("critical", ExceededThreshold::All);
        v.severity = FindingSeverity::Critical;
        v.into()
    }

    /// Helper: run the gate with the given flags, quiet, no report-only.
    fn gate_exit(
        result: &HealthResult,
        min_score: Option<f64>,
        min_severity: Option<FindingSeverity>,
        report_only: bool,
    ) -> ExitCode {
        print_health_result(
            result,
            HealthPrintOptions {
                flags: fallow_types::flag_set!(HealthPrintFlags {
                    QUIET: true,
                    SUMMARY_HEADING: true,
                    SHOW_EXPLAIN_TIP: true,
                    EXIT_REASON: true,
                }),
                gates: HealthGateOptions {
                    min_score,
                    min_severity,
                    flags: HealthGateFlags::empty()
                        .with_value(HealthGateFlags::REPORT_ONLY, report_only),
                    stale_threshold_override: None,
                },
                baseline_path: None,
                type_aware_scope: None,
                json_style: crate::json_style::JsonStyle::Compact,
            },
        )
    }

    #[test]
    fn plain_health_with_findings_fails() {
        let result = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(87.5, "A")));
        assert_eq!(gate_exit(&result, None, None, false), exit_gate_failed());
    }

    #[test]
    fn plain_health_with_no_findings_succeeds() {
        let result = fx_gate_result(vec![], Some(fx_health_score(100.0, "A")));
        assert_eq!(gate_exit(&result, None, None, false), ExitCode::SUCCESS);
    }

    #[test]
    fn min_score_zero_still_fails_on_blocking_findings() {
        let result = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(50.0, "D")));
        assert_eq!(
            gate_exit(&result, Some(0.0), None, false),
            exit_gate_failed()
        );
        let clean = fx_gate_result(vec![], Some(fx_health_score(50.0, "D")));
        assert_eq!(gate_exit(&clean, Some(0.0), None, false), ExitCode::SUCCESS);
    }

    #[test]
    fn min_score_below_threshold_fails() {
        let result = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(50.0, "D")));
        assert_eq!(
            gate_exit(&result, Some(80.0), None, false),
            exit_gate_failed()
        );
    }

    #[test]
    fn min_severity_gates_on_severity_independent_of_min_score() {
        let only_moderate =
            fx_gate_result(vec![moderate_finding()], Some(fx_health_score(87.5, "A")));
        assert_eq!(
            gate_exit(&only_moderate, None, Some(FindingSeverity::Critical), false),
            ExitCode::SUCCESS,
        );
        let with_critical = fx_gate_result(
            vec![moderate_finding(), critical_finding()],
            Some(fx_health_score(87.5, "A")),
        );
        assert_eq!(
            gate_exit(&with_critical, None, Some(FindingSeverity::Critical), false),
            exit_gate_failed(),
        );
    }

    #[test]
    fn min_score_and_min_severity_compose_as_or() {
        let pass = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(87.5, "A")));
        assert_eq!(
            gate_exit(&pass, Some(80.0), Some(FindingSeverity::Critical), false),
            ExitCode::SUCCESS,
        );
        let low_score = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(50.0, "D")));
        assert_eq!(
            gate_exit(
                &low_score,
                Some(80.0),
                Some(FindingSeverity::Critical),
                false
            ),
            exit_gate_failed(),
        );
        let critical = fx_gate_result(vec![critical_finding()], Some(fx_health_score(87.5, "A")));
        assert_eq!(
            gate_exit(
                &critical,
                Some(80.0),
                Some(FindingSeverity::Critical),
                false
            ),
            exit_gate_failed(),
        );
    }

    #[test]
    fn report_only_never_fails_on_findings_or_low_score() {
        let result = fx_gate_result(
            vec![moderate_finding(), critical_finding()],
            Some(fx_health_score(10.0, "F")),
        );
        assert_eq!(gate_exit(&result, None, None, true), ExitCode::SUCCESS);
    }

    #[test]
    fn runtime_coverage_gate_independent_of_min_score() {
        let result = fx_low_traffic_runtime_result();
        assert_eq!(
            gate_exit(&result, Some(0.0), None, false),
            exit_gate_failed()
        );
        assert_eq!(gate_exit(&result, None, None, true), ExitCode::SUCCESS);
    }

    fn fx_low_traffic_runtime_result() -> HealthResult {
        let analysis = fallow_engine::health::HealthAnalysisResult {
            branching_by_file: fallow_engine::health::BranchingByFile::default(),
            split_facts_by_file: fallow_engine::health::SplitFactsByFile::default(),
            report: fallow_output::HealthReport {
                runtime_coverage: Some(fallow_output::RuntimeCoverageReport {
                    cloud_context: None,
                    schema_version: fallow_output::RuntimeCoverageSchemaVersion::V1,
                    verdict: fallow_output::RuntimeCoverageReportVerdict::ColdCodeDetected,
                    signals: vec![fallow_output::RuntimeCoverageSignal::ColdCodeDetected],
                    summary: fx_summary(1, 0, 1, 0),
                    findings: vec![fallow_output::RuntimeCoverageFinding {
                        cloud_context: None,
                        id: "fallow:prod:lowtraffic".to_owned(),
                        stable_id: None,
                        path: PathBuf::from("/project/src/cold.ts"),
                        function: "coldPath".to_owned(),
                        line: 14,
                        verdict: fallow_output::RuntimeCoverageVerdict::LowTraffic,
                        invocations: Some(1),
                        confidence: fallow_output::RuntimeCoverageConfidence::Low,
                        evidence: fx_evidence("used", "not_covered", "tracked"),
                        actions: vec![],
                        source_hash: None,
                        discriminators: None,
                    }],
                    hot_paths: vec![],
                    blast_radius: vec![],
                    importance: vec![],
                    watermark: None,
                    warnings: vec![],
                    actionable: true,
                    actionability_reason: None,
                    actionability_verdict: None,
                    provenance: fallow_output::RuntimeCoverageProvenance::default(),
                }),
                ..fallow_output::HealthReport::default()
            },
            grouping: None,
            group_resolver: None,
            config: test_resolved_config(),
            workspace_diagnostics: Vec::new(),
            elapsed: Duration::default(),
            timings: None,
            type_aware_meta: None,
            coverage_gaps_has_findings: false,
            coverage_gaps_has_error_findings: false,
            should_fail_on_coverage_gaps: false,
            changed_files_analyzed: None,
            judged_threshold_overrides: None,
            findings_gate: fallow_engine::health::HealthFindingsGate::default(),
            unmeasured_score_points: 0.0,
        };
        HealthResult {
            analysis,
            saved_baseline_mode: fallow_output::BaselineMode::default(),
        }
    }

    #[test]
    fn print_health_result_fails_on_low_traffic_runtime_coverage() {
        let result = fx_low_traffic_runtime_result();

        assert_eq!(
            print_health_result(
                &result,
                HealthPrintOptions {
                    flags: HealthPrintFlags::QUIET
                        .with(HealthPrintFlags::SUMMARY_HEADING)
                        .with(HealthPrintFlags::SHOW_EXPLAIN_TIP)
                        .with(HealthPrintFlags::EXIT_REASON),
                    gates: HealthGateOptions::default(),
                    baseline_path: None,
                    type_aware_scope: None,
                    json_style: crate::json_style::JsonStyle::Compact,
                },
            ),
            exit_gate_failed(),
        );
    }

    /// A type-aware metadata block that asks for the `complete` policy and
    /// holds a partial query, so the completeness gate fails.
    fn incomplete_required_type_aware_meta() -> fallow_types::envelope::TypeAwareMeta {
        fallow_types::envelope::TypeAwareMeta {
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            queries: vec![fallow_types::semantic::SemanticQuerySummary {
                query_id: 0,
                capability: fallow_types::semantic::SemanticCapability::TypeCoupling,
                assertion: "type coupling".to_string(),
                status: fallow_types::semantic::SemanticCompleteness::Partial,
                reason_code: None,
                total_evidence_count: 0,
                truncated: false,
                input_gaps: Vec::new(),
                omissions: Vec::new(),
                actions: Vec::new(),
            }],
            ..Default::default()
        }
    }

    /// The type-aware completeness gate is part of the health exit path, so
    /// the exit-reason line names it when it is the only failed gate.
    #[test]
    fn a_failed_type_aware_completeness_gate_fails_the_health_print() {
        let mut result = fx_gate_result(vec![], Some(fx_health_score(100.0, "A")));
        result.type_aware_meta = Some(incomplete_required_type_aware_meta());
        assert_eq!(gate_exit(&result, None, None, false), exit_gate_failed());
        assert_eq!(gate_exit(&result, None, None, true), ExitCode::SUCCESS);

        let options = HealthPrintOptions {
            flags: fallow_types::flag_set!(HealthPrintFlags {
                QUIET: true,
                SUMMARY_HEADING: true,
                SHOW_EXPLAIN_TIP: true,
                EXIT_REASON: true,
            }),
            gates: HealthGateOptions::default(),
            baseline_path: None,
            type_aware_scope: None,
            json_style: crate::json_style::JsonStyle::Compact,
        };
        let line = crate::report::gate_outcome_text::exit_reason_line(
            health_gate_outcomes(&result, options).as_ref(),
            1,
            false,
            &[],
        );
        assert_eq!(
            line.as_deref(),
            Some("Exit code 1: gate type-aware-require failed.")
        );
    }

    #[test]
    fn the_envelope_states_a_failed_type_aware_completeness_gate() {
        let mut result = fx_gate_result(vec![], Some(fx_health_score(100.0, "A")));
        result.type_aware_meta = Some(incomplete_required_type_aware_meta());
        let options = HealthPrintOptions {
            flags: fallow_types::flag_set!(HealthPrintFlags {
                QUIET: true,
                SUMMARY_HEADING: true,
                SHOW_EXPLAIN_TIP: true,
                EXIT_REASON: true,
            }),
            gates: HealthGateOptions::default(),
            baseline_path: None,
            type_aware_scope: None,
            json_style: crate::json_style::JsonStyle::Compact,
        };
        let gates = serde_json::to_value(health_gate_outcomes(&result, options))
            .expect("gate outcomes serialize");
        assert_eq!(
            gates["type-aware-require"],
            serde_json::json!({ "status": "fail", "enforced": true }),
            "the run exits 1 on this gate, so the envelope must state it: {gates}"
        );
    }
}
