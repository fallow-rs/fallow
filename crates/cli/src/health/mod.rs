//! `fallow health` complexity / health command.
//!
//! The command-neutral analysis pipeline (scoring, hotspots, targets, grouping,
//! coverage gaps, vital signs, report assembly) lives in
//! `fallow_engine::health` API. This module owns the CLI orchestration that the
//! engine intentionally does not: command option validation, workspace /
//! changed-file / shared-diff scope resolution, CODEOWNERS-backed
//! grouping-resolver construction, the runtime coverage sidecar seam,
//! telemetry recording, exit-code gating, and human / machine rendering.

#[cfg(feature = "coverage")]
pub mod coverage;
#[cfg(feature = "coverage")]
mod coverage_callers;
#[cfg(feature = "coverage")]
mod coverage_inputs;
#[cfg(feature = "coverage")]
mod coverage_license;
#[cfg(feature = "coverage")]
mod coverage_rows;
#[cfg(feature = "coverage")]
mod coverage_sidecar;
pub mod mutation_report;
#[cfg(feature = "coverage")]
pub mod optimization_target;
#[cfg(feature = "coverage")]
mod runtime_static_signals;
mod stale_threshold_override;

/// Lowest per-call cost on the cognitive basis. A function with cognitive
/// complexity 0 still does work on each call, as a straight-line function
/// gives `inner_iterations_per_call` 1.0 on the measured basis.
pub const MIN_COGNITIVE_COST: u16 = 1;

#[cfg(not(feature = "coverage"))]
pub mod coverage {
    pub fn prepare_options(
        _: &std::path::Path,
        _: u64,
        _: Option<u32>,
        _: Option<f64>,
        output: fallow_config::OutputFormat,
    ) -> Result<fallow_engine::health::RuntimeCoverageOptions, std::process::ExitCode> {
        Err(crate::error::coverage_required(output))
    }
}

#[cfg(not(feature = "coverage"))]
fn runtime_coverage_seam(
    _: &fallow_engine::health::RuntimeCoverageOptions,
    _: RuntimeCoverageSeamInput<'_>,
) -> Result<fallow_output::RuntimeCoverageReport, u8> {
    Err(crate::exit_codes::INVALID_INPUT.get())
}

/// Health scoring helpers, re-exported from the engine for CLI consumers that
/// still address them through `crate::health::scoring`.
pub use fallow_engine::health::scoring;

use std::process::ExitCode;
use std::time::Instant;

use crate::report::colorize::Colorize;
use fallow_config::OutputFormat;
use fallow_engine::health::{
    HealthDeltaMode, HealthError, HealthExecutionOptions, HealthGateOptions, HealthGroupResolver,
    HealthPipelineInputs, HealthScopeInputs, HealthSeams, HealthSharedParseData, HealthSort,
    PathGroup, RuntimeCoverageSeamInput, execute_health_inner_with_baseline,
    execute_health_inner_with_delta, validate_health_churn_file,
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

impl HealthGroupResolver for OwnershipResolver {
    fn mode_label(&self) -> &'static str {
        OwnershipResolver::mode_label(self)
    }

    fn group_of<'a>(&'a self, rel_path: &'a std::path::Path) -> PathGroup<'a> {
        OwnershipResolver::group_of(self, rel_path)
    }
}

/// Resolve the diff index for a health run: an explicit `--diff-file` index
/// wins, otherwise the process-shared diff cache when the caller opted in.
fn health_diff_index<'a>(opts: &HealthOptions<'a>) -> Option<&'a fallow_output::DiffIndex> {
    match opts.diff_index {
        Some(index) => Some(index),
        None if opts.use_shared_diff_index => crate::report::ci::diff_filter::shared_diff_index(),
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
        config.codeowners.as_deref(),
        &config.workspace_patterns,
        &config.ignore_workspaces,
        opts.output,
    )
}

/// Record health telemetry from the finished report. Mirrors the per-analysis
/// telemetry the other commands record; lives in the CLI because the telemetry
/// sinks are process-global CLI state.
fn record_health_telemetry(report: &fallow_output::HealthReport, coverage_gaps_has_findings: bool) {
    if coverage_gaps_has_findings && report.findings.is_empty() {
        crate::telemetry::note_findings_present(true);
    } else {
        crate::telemetry::note_result_count(report.findings.len());
    }
    crate::telemetry::note_analysis_scale(
        Some(report.summary.files_analyzed),
        Some(report.summary.functions_analyzed),
    );
}

/// Build the engine seam callbacks: the runtime coverage sidecar adapter and
/// the graph-structure telemetry hook.
fn health_seams<'a>() -> HealthSeams<'a> {
    HealthSeams {
        runtime_coverage_analyzer: &runtime_coverage_seam,
        note_graph_structure: &|module_count, edge_count| {
            crate::telemetry::note_graph_structure_counts(module_count, edge_count);
        },
    }
}

#[cfg(feature = "coverage")]
/// Adapt the engine's runtime coverage seam input to the CLI coverage module,
/// which owns the closed-source sidecar (license verification, subprocess
/// spawning, signal handling).
#[expect(
    clippy::needless_pass_by_value,
    reason = "by-value input matches the engine RuntimeCoverageAnalyzer seam signature"
)]
fn runtime_coverage_seam(
    options: &fallow_engine::health::RuntimeCoverageOptions,
    input: RuntimeCoverageSeamInput<'_>,
) -> Result<fallow_output::RuntimeCoverageReport, u8> {
    coverage::analyze(
        options,
        &coverage::RuntimeCoverageAnalysisInput {
            root: input.root,
            modules: input.modules,
            analysis_output: input.analysis_output,
            istanbul_coverage: input.istanbul_coverage,
            file_paths: input.file_paths,
            ignore_set: input.ignore_set,
            changed_files: input.changed_files,
            ws_roots: input.ws_roots,
            top: input.top,
            codeowners_path: input.codeowners_path,
            quiet: input.quiet,
            output: input.output,
            test_reach: input.test_reach,
        },
    )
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
        HealthError::Message { message, exit_code } => {
            emit_error(&message, ErrorExitCode::passthrough(exit_code), output)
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
    if opts.gates.fail_on_parse_error {
        config.fail_on_parse_error = true;
    }
    if opts.shallow_directories {
        config.call_facts_requested = true;
    }
    let config_ms = t.elapsed().as_secs_f64() * 1000.0;
    Ok((config, config_ms))
}

/// Run health analysis using pre-parsed modules from the dead-code pipeline.
///
/// Skips file discovery and parsing (saves ~1.9s on 21K-file projects).
/// `pre_computed_duplication` is a duplication report over the project files
/// with the duplicates config. Health uses it in place of its own duplicate
/// detection when the health scope holds every file, and runs the scoped
/// detection otherwise. `run` is the health analysis of a resolved run.
pub fn execute_health_with_shared_parse_in(
    opts: &HealthOptions<'_>,
    shared: HealthSharedParseData,
    pre_computed_duplication: Option<fallow_engine::duplicates::DuplicationReport>,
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
    pre_computed_duplication: Option<fallow_engine::duplicates::DuplicationReport>,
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
    pre_computed_duplication: Option<fallow_engine::duplicates::DuplicationReport>,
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
    pre_computed_duplication: Option<fallow_engine::duplicates::DuplicationReport>,
    config: fallow_config::ResolvedConfig,
    config_ms: f64,
    delta_mode: Option<HealthDeltaMode<'a>>,
) -> Result<HealthResult, ExitCode> {
    let scope_inputs = build_health_scope_inputs(opts, &config, &shared.files)?;
    let workspace_diagnostics = fallow_config::workspace_diagnostics_for(&config.root);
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
    let result = if let Some(mode) = delta_mode {
        execute_health_inner_with_delta(opts, pipeline_input, scope_inputs, &seams, Some(mode))
    } else {
        execute_health_inner_with_baseline(opts, pipeline_input, scope_inputs, &seams)
    };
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
    let t = Instant::now();
    let adjustments = fallow_engine::resolved_run::SessionAdjustments {
        fail_on_parse_error: config.fail_on_parse_error,
        call_facts_requested: config.call_facts_requested,
        ..Default::default()
    };
    drop(config);
    let session = run.open_session_adjusted(adjustments);
    let discover_ms = t.elapsed().as_secs_f64() * 1000.0;
    let parts = session.parsed_parts_uncached(true);
    let pre_computed_analysis =
        fallow_engine::health::should_precompute_dead_code_analysis(opts, session.config())
            .then(|| session.analyze_dead_code_with_parsed_modules(&parts.modules))
            .transpose()
            .map_err(|e| emit_input_error(&format!("analysis failed: {e}"), opts.output))?;
    let config = parts.config;
    let files = parts.files;
    let modules = parts.modules;
    let workspaces = parts.workspaces;
    let mut workspace_diagnostics = if pre_computed_analysis.is_some() {
        session.current_workspace_diagnostics()
    } else {
        parts.workspace_diagnostics
    };
    workspace_diagnostics.extend(fallow_engine::ignore_list_notes::health_ignore_diagnostics(
        &config, &files,
    ));
    let parse_ms = parts.parse_ms;
    let parse_cpu_ms = parts.parse_cpu_ms;

    let scope_inputs = build_health_scope_inputs(opts, &config, &files)?;
    execute_health_inner_with_baseline(
        opts,
        HealthPipelineInputs {
            config,
            files,
            modules: modules.into(),
            config_ms,
            discover_ms,
            parse_ms,
            parse_cpu_ms,
            shared_parse: false,
            dead_code_results: None,
            styling_artifacts: None,
            pre_computed_analysis,
            pre_computed_duplication: None,
            workspaces,
            workspace_diagnostics,
        },
        scope_inputs,
        seams,
    )
    .map(|(analysis, saved_baseline_mode)| HealthResult {
        analysis,
        saved_baseline_mode,
    })
    .map_err(|e| health_err_to_exit(e, opts.output))
}

#[cfg(feature = "coverage")]
pub fn benchmark_execute_health_with_response(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
    response_bytes: &[u8],
    request_len: &std::cell::Cell<usize>,
) -> Result<fallow_engine::health::HealthAnalysisResult<OwnershipResolver>, ExitCode> {
    let analyzer = |options: &fallow_engine::health::RuntimeCoverageOptions,
                    input: RuntimeCoverageSeamInput<'_>| {
        coverage::analyze_with_transport(
            options,
            &coverage::RuntimeCoverageAnalysisInput {
                root: input.root,
                modules: input.modules,
                analysis_output: input.analysis_output,
                istanbul_coverage: input.istanbul_coverage,
                file_paths: input.file_paths,
                ignore_set: input.ignore_set,
                changed_files: input.changed_files,
                ws_roots: input.ws_roots,
                top: input.top,
                codeowners_path: input.codeowners_path,
                quiet: input.quiet,
                output: input.output,
                test_reach: input.test_reach,
            },
            |request, _quiet, output| {
                let (response, len) =
                    coverage::in_process_response_transport(request, response_bytes, output)?;
                request_len.set(len);
                Ok(response)
            },
        )
    };
    let seams = HealthSeams {
        runtime_coverage_analyzer: &analyzer,
        note_graph_structure: &|_module_count, _edge_count| {},
    };
    let (config, config_ms) = load_health_config_in(opts, run)?;
    execute_health_with_config_and_seams(opts, config, run, config_ms, &seams)
        .map(|result| result.analysis)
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
        match fallow_api::analyze_type_coupling(opts.root, &config, &projects) {
            Ok(outcome) => Some(outcome),
            Err(error) => {
                match crate::type_aware_degrade::degrade_or_fail(
                    &crate::type_aware_degrade::DegradeContext {
                        root: opts.root,
                        error: &error.to_string(),
                        failure_label: "Type-aware coupling failed",
                        require,
                        quiet: opts.quiet,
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
    execution_opts.gates.fail_on_unmatched_coverage |= config.health.fail_on_unmatched_coverage;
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
        crate::requests::record_group_filter(grouping, opts.quiet);
    }
    let gates = standalone_gate_options(opts, &result);
    print_health_result(
        &result,
        HealthPrintOptions {
            quiet: opts.quiet,
            explain: opts.explain,
            gates,
            baseline_path: opts.baseline,
            summary: opts.summary,
            summary_heading: true,
            show_explain_tip: true,
            type_aware_scope: None,
            skip_score_and_trend: false,
            css_requested: opts.css,
            json_style,
            exit_reason: true,
        },
    )
}

/// The gate options of a standalone run, with the config keys resolved.
///
/// The standalone run owns the parse-error gate and the
/// stale-threshold-override gate, and it arms the unmatched-coverage gate
/// from `health.failOnUnmatchedCoverage`. The config already holds the
/// `--fail-on-parse-error` flag and the `failOnParseError` key. The
/// stale-threshold-override flags win over the
/// `health.failOnStaleThresholdOverride` key.
fn standalone_gate_options(
    opts: &HealthOptions<'_>,
    result: &HealthResult,
) -> fallow_engine::health::HealthGateOptions {
    fallow_engine::health::HealthGateOptions {
        fail_on_parse_error: result.config.fail_on_parse_error,
        stale_threshold_override: opts
            .gates
            .stale_threshold_override
            .or(result.config.health.fail_on_stale_threshold_override),
        fail_on_unmatched_coverage: opts.gates.fail_on_unmatched_coverage
            || result.config.health.fail_on_unmatched_coverage,
        ..opts.gates
    }
}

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
            issue_filters_active: false,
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
    /// Count the blocking findings again from the listed findings.
    ///
    /// The audit lowers the gate severity of some findings after the analysis
    /// (test files, estimated CRAP under `new-only`), and its runs list every
    /// finding. Without the new count, the status line of its complexity
    /// section shows a failure for findings that cannot fail the verdict.
    #[must_use]
    pub fn with_listed_findings_gate(mut self) -> Self {
        self.analysis.findings_gate = fallow_engine::health::HealthFindingsGate::from_findings(
            self.analysis
                .report
                .findings
                .iter()
                .map(|finding| &finding.violation),
        );
        self
    }

    /// The view of this result that the audit attribution reads.
    pub fn audit_view(&self) -> fallow_api::audit_run::HealthView<'_> {
        fallow_api::audit_run::HealthView {
            report: &self.report,
            root: &self.config.root,
            config: &self.config,
            branching: Some(&self.branching_by_file),
            split_facts: Some(&self.split_facts_by_file),
        }
    }
}

/// Print health results and return appropriate exit code.
///
/// When called from combined mode (`fallow --score` / `fallow --trend`),
/// `skip_score_and_trend` MUST be `true`: the orientation header already
/// renders both blocks and rendering them a second time here would duplicate
/// the lines. Standalone `fallow health` invocations pass `false`.
///
/// Exit-code gating (when `report_only` is `false`): the score gate
/// (`--min-score`), the findings gate (`--min-severity`, or the default gate
/// of `default_findings_gate_count` when no gate flag is set), the
/// runtime-coverage gate, the opt-in stale-baseline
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
    pub quiet: bool,
    pub explain: bool,
    pub gates: HealthGateOptions,
    /// Loaded `--baseline` path, so the stale-baseline gate can name the file
    /// to re-save. `None` when no baseline was loaded, which makes the gate
    /// inert.
    pub baseline_path: Option<&'a std::path::Path>,
    pub summary: bool,
    pub summary_heading: bool,
    pub show_explain_tip: bool,
    pub type_aware_scope: Option<&'static str>,
    pub skip_score_and_trend: bool,
    /// Whether `--css` was requested. Forwarded to the human renderer so an empty
    /// CSS result (no import-reachable stylesheet) is explained rather than
    /// silently omitted. Defaults `false` for callers that do not request CSS.
    pub css_requested: bool,
    pub json_style: crate::json_style::JsonStyle,
    /// Print the stderr line that names the gates behind a non-zero exit. False
    /// when the caller owns the exit code, as `audit` does, or prints one line
    /// for all its sections, as the bare run does.
    pub exit_reason: bool,
}

pub fn print_health_result(result: &HealthResult, options: HealthPrintOptions<'_>) -> ExitCode {
    let mut ctx = health_report_context(result, options);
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

    // `--report-only` keeps every gate advisory except type-aware completeness,
    // which the envelope always states as enforced.
    let type_aware_code = crate::exit_codes::gate_failed_exit_code(
        fallow_output::GateName::TypeAwareRequire,
        type_aware_completeness_incomplete(result),
    );
    let code = if options.gates.report_only {
        note_stale_baseline_gate_stood_down(result, options);
        type_aware_code
    } else {
        health_exit_code(result, options).max(type_aware_code)
    };
    if code == 0 {
        if !options.gates.report_only {
            maybe_print_score_gate_note(result, options);
        }
    } else if options.exit_reason {
        crate::gates::print_exit_reason(&crate::gates::ExitReason {
            gates: health_gate_outcomes(result, options).as_ref(),
            code,
            fail_on_issues: options.gates.fail_on_issues,
            quiet: options.quiet,
            output: result.config.output,
            own_lines: &[],
        });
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
        quiet: options.quiet,
        explain: options.explain,
        type_aware: result.type_aware_meta.as_ref(),
        type_aware_scope: options.type_aware_scope,
        group_by: None,
        top: None,
        summary: options.summary,
        summary_heading: options.summary_heading,
        show_explain_tip: options.show_explain_tip,
        baseline_matched: None,
        baseline_staleness: None,
        finding_id_query: None,
        gate_outcomes: health_gate_outcomes(result, options),
        config_fixable: false,
        failed_parse_files: 0,
        skip_score_and_trend: options.skip_score_and_trend,
        css_requested: options.css_requested,
        json_style: options.json_style,
        include_fragments: true,
        architecture_layout: report::ArchitectureLayout::Embedded,
    }
}

/// The gates a health run armed, for the envelope's `gate_outcomes`. The
/// verdicts read the same values as the exit path.
fn health_gate_outcomes(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<fallow_output::GateOutcomes> {
    crate::gates::health_gate_outcomes(&crate::gates::HealthGateInputs {
        report_only: options.gates.report_only,
        min_score: options.gates.min_score.map(|threshold| {
            (
                threshold,
                result.report.health_score.as_ref().map(|score| score.score),
            )
        }),
        min_severity: options
            .gates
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
        fail_on_stale_baseline: options.gates.fail_on_stale_baseline,
        blocking_findings: default_findings_gate_count(result, options),
        type_aware_meta: result.type_aware_meta.as_ref(),
        parse_error: health_parse_error_outcome(result, options),
        stale_threshold_override: health_stale_threshold_override_outcome(result, options),
        unmatched_coverage: unmatched_coverage_outcome(result, options),
    })
}

/// The `stale-threshold-override` gate of a health run, `None` unless the
/// gate is armed. Built with `enforced: true`; the gate builder clamps it
/// under `--report-only`.
fn health_stale_threshold_override_outcome(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<fallow_output::GateOutcome> {
    let level = stale_threshold_override_level(options);
    let verdict = level.and_then(|level| stale_threshold_override::result_verdict(result, level));
    stale_threshold_override::outcome(level, verdict.as_ref(), true)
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
        eprintln!(
            "Note: the stale-threshold-override gate did not run: the run analyzed only part \
             of the project, so an entry can match nothing only because its file was not \
             analyzed."
        );
        return false;
    };
    stale_threshold_override::print_verdict(&verdict, &result.config.health.threshold_overrides);
    !verdict.offenders.is_empty()
}

/// The unmatched-coverage gate of a health run, `None` unless it is armed.
/// Built with `enforced: true`; the gate builder clamps it under
/// `--report-only`. Without a coverage map, the gate fails and compares no
/// number.
fn unmatched_coverage_outcome(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<fallow_output::GateOutcome> {
    use fallow_output::{GateOutcome, GateStatus};

    if !options.gates.fail_on_unmatched_coverage {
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
        crate::gates::status_of(unmatched > 0),
        true,
        observed,
        0.0,
    ))
}

/// Whether the unmatched-coverage gate fails the run. Prints the reason to
/// stderr in the human format.
fn unmatched_coverage_gate_failed(result: &HealthResult, options: HealthPrintOptions<'_>) -> bool {
    let failed = unmatched_coverage_outcome(result, options)
        .as_ref()
        .is_some_and(fallow_output::GateOutcome::fails_run);
    if failed
        && !options.quiet
        && matches!(result.config.output, fallow_config::OutputFormat::Human)
    {
        let reason = if result.report.crap_unmatched.is_none() {
            "no coverage map was loaded".to_owned()
        } else {
            let count = gated_unmatched_functions(&result.report).count();
            let noun = if count == 1 { "function" } else { "functions" };
            format!("the coverage map does not match {count} {noun} at the CRAP threshold")
        };
        eprintln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Failure,
                format_args!("Unmatched-coverage gate failed: {reason}.")
            )
        );
    }
    failed
}

/// The `crap_unmatched` entries that the unmatched-coverage gate counts. An
/// Angular template unit can never match a coverage map, so it does not count.
fn gated_unmatched_functions(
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
fn health_parse_error_outcome(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<fallow_output::GateOutcome> {
    crate::gates::parse_error_outcome(
        options.gates.fail_on_parse_error,
        true,
        &crate::gates::parse_degraded_files(&result.config.root, &result.workspace_diagnostics),
    )
}

/// The exit code of every health exit gate, with each gate evaluated before
/// the codes are combined so that none of them can swallow another's stderr
/// line.
///
/// The baseline gate is why this is not a short-circuiting chain: the score and
/// findings gates have their condition in the human report and in the
/// exit-reason line, a stale baseline has it nowhere, so a run that already
/// fails the findings gate would exit 1 with nothing about the baseline the
/// user explicitly gated on.
fn health_exit_code(result: &HealthResult, options: HealthPrintOptions<'_>) -> u8 {
    use crate::exit_codes::gate_failed_exit_code;
    use fallow_output::GateName;

    let findings_gate = if options.gates.min_severity.is_some() {
        GateName::HealthMinSeverity
    } else {
        GateName::HealthFindings
    };
    let parse_error = health_parse_error_outcome(result, options);
    let parse_error_failed = parse_error
        .as_ref()
        .is_some_and(fallow_output::GateOutcome::fails_run);
    if let Some(outcome) = parse_error.as_ref().filter(|_| parse_error_failed) {
        crate::gates::print_parse_error_gate_failure(&outcome.files);
    }
    [
        gate_failed_exit_code(GateName::HealthMinScore, score_gate_failed(result, options)),
        gate_failed_exit_code(findings_gate, findings_gate_failed(result, options)),
        gate_failed_exit_code(
            GateName::HealthRuntimeCoverage,
            has_failing_runtime_coverage(result),
        ),
        gate_failed_exit_code(
            GateName::StaleBaseline,
            crate::baseline_gate::health_gate_failed(
                result,
                options.baseline_path,
                options.gates.fail_on_stale_baseline,
            ),
        ),
        gate_failed_exit_code(
            GateName::HealthCoverageGaps,
            result.should_fail_on_coverage_gaps && result.coverage_gaps_has_error_findings,
        ),
        gate_failed_exit_code(GateName::ParseError, parse_error_failed),
        gate_failed_exit_code(
            GateName::StaleThresholdOverride,
            stale_threshold_override_gate_failed(result, options),
        ),
        gate_failed_exit_code(
            GateName::HealthUnmatchedCoverage,
            unmatched_coverage_gate_failed(result, options),
        ),
    ]
    .into_iter()
    .max()
    .unwrap_or(0)
}

/// Say what this run made of the loaded baseline, and record it for the
/// `recheck-baseline` next step.
///
/// Both happen here rather than at the engine's load site, which cannot reach
/// CLI runtime state or print a CLI note, and only for the standalone command:
/// `audit` and the combined run build their next steps from their own builders
/// and would otherwise offer a `health` path on an envelope that is not
/// health's.
/// The note also records the writer in `baseline_staleness.saved_by`, which
/// the gate line reads, so the note, the gate line and the envelope agree.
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
        opts.quiet,
    );
    warn_measured_crap_coverage_without_map(result, opts);
}

/// Say that `measured` CRAP coverage had no effect, because the run loaded no
/// coverage map.
fn warn_measured_crap_coverage_without_map(result: &HealthResult, opts: &HealthOptions<'_>) {
    let measured = opts
        .coverage_inputs
        .crap_coverage
        .unwrap_or(result.config.health.crap_coverage)
        == fallow_config::CrapCoverage::Measured;
    // The engine sets `summary.crap_coverage` only when a map is loaded.
    if !measured || opts.quiet || result.report.summary.crap_coverage.is_some() {
        return;
    }
    eprintln!(
        "{}",
        crate::report::human_status_line(
            crate::report::HumanStatus::Warning,
            format_args!(
                "CRAP coverage `measured` has no effect: no coverage map was loaded, so CRAP scores are static estimates. Pass `--coverage <coverage-final.json>`."
            )
        )
    );
}

fn report_loaded_baseline(result: &mut HealthResult, baseline_path: Option<&std::path::Path>) {
    let Some(path) = baseline_path else {
        return;
    };
    annotate_loaded_health_baseline(result, baseline_path, "--baseline");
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
/// `baseline_staleness.source`, and say when the file is not a health
/// baseline.
///
/// Split from [`report_loaded_baseline`] because `fallow audit` needs the note
/// and must not get the `recheck-baseline` record beside it: the audit envelope
/// is not health's, so a `fallow health` next step on it would point at the
/// wrong report. `dupes` and `dead-code` reach their notes through their own
/// load sites, which audit shares.
///
/// `flag` is the argument that carried the path: `--health-baseline` on an audit
/// and `--baseline` on the standalone command.
///
/// The engine classifies the file as a health baseline only, and the bytes are
/// gone when the CLI prints. So this function reads the file one time, finds
/// the known command that saved it, and writes that command into
/// `baseline_staleness.saved_by`. The note, the gate line and the envelope all
/// read that one value.
pub fn annotate_loaded_health_baseline(
    result: &mut HealthResult,
    baseline_path: Option<&std::path::Path>,
    flag: &str,
) {
    let Some(path) = baseline_path else {
        return;
    };
    let Some(staleness) = result.report.summary.baseline_staleness.as_mut() else {
        return;
    };
    staleness.source =
        crate::config_baselines::recorded_source(fallow_engine::baseline::BaselineKind::Health);
    if !staleness.unrecognised_format {
        return;
    }
    let saved_by = saved_by_another_command(path);
    staleness.saved_by = saved_by.map(fallow_engine::baseline::BaselineKind::as_str);
    crate::baseline_gate::note_unrecognised_baseline(
        Some(path),
        true,
        saved_by,
        fallow_engine::baseline::BaselineKind::Health,
        flag,
    );
}

/// The known command that saved a baseline file, when it is not `health`.
/// `None` for a file that names no known writer, which includes every baseline
/// saved before `kind` existed, and for a file that can no longer be read.
fn saved_by_another_command(
    path: &std::path::Path,
) -> Option<fallow_engine::baseline::BaselineKind> {
    let content = std::fs::read_to_string(path).ok()?;
    fallow_engine::baseline::classify_baseline_file(
        &content,
        fallow_engine::baseline::BaselineKind::Health,
    )
    .saved_by()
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
    // stands down. A file this command cannot read as its own carries the same
    // zero, and there the gate rule holds. `--report-only` then suppresses a real
    // verdict, and it must say so.
    if staleness.baseline_entries == 0 && !staleness.unrecognised_format {
        return;
    }
    crate::baseline_gate::note_stood_down(
        options.baseline_path,
        options.gates.fail_on_stale_baseline,
        "--report-only never fails a run",
    );
}

fn score_gate_failed(result: &HealthResult, options: HealthPrintOptions<'_>) -> bool {
    let Some(threshold) = options.gates.min_score else {
        return false;
    };
    let Some(ref hs) = result.report.health_score else {
        return false;
    };
    if hs.score >= threshold {
        return false;
    }

    // The exit-reason line states this gate under `--quiet` and in the machine
    // formats, so this line is for the human report only.
    if !options.quiet && matches!(result.config.output, fallow_config::OutputFormat::Human) {
        eprintln!(
            "Health score {:.1} ({}) is below minimum threshold {:.0}",
            hs.score, hs.grade, threshold
        );
    }
    true
}

fn findings_gate_failed(result: &HealthResult, options: HealthPrintOptions<'_>) -> bool {
    if let Some(min_sev) = options.gates.min_severity {
        result.findings_gate.blocking_at_or_above(min_sev) > 0
    } else if options.gates.min_score.is_none() {
        default_findings_gate_count(result, options).is_some_and(|blocking| blocking > 0)
    } else {
        false
    }
}

/// The count that the default `health-findings` gate judges on a standalone
/// run, or `None` when the run does not arm the gate.
///
/// `--fail-on-issues` and `--ci` arm the gate for every complexity finding,
/// whatever the run lists. Without them, the gate judges what the run lists:
/// the complexity findings when the `complexity` section is in the report,
/// and the styling findings when the `css` section is. A run that lists
/// neither, for example `--score`, `--hotspots` or `--format badge`, asked
/// for a view and not for a verdict on the findings, so it exits 0 and its
/// gate entry is `skipped`.
///
/// `--top` never changes the count: an armed gate reads the engine count,
/// which covers the findings that the cut removed.
fn default_findings_gate_count(
    result: &HealthResult,
    options: HealthPrintOptions<'_>,
) -> Option<usize> {
    use fallow_output::HealthSection;

    // A report without `sections` comes from a caller that built it without
    // a section selection, so it lists every finding it holds.
    let lists = |section| {
        result
            .report
            .sections
            .as_ref()
            .is_none_or(|sections| sections.contains(&section))
    };
    let judges_complexity = options.gates.fail_on_issues || lists(HealthSection::Complexity);
    if !judges_complexity && !lists(HealthSection::Css) {
        return None;
    }
    let complexity = if judges_complexity {
        result.findings_gate.blocking()
    } else {
        0
    };
    Some(complexity + blocking_styling_findings(result))
}

fn blocking_styling_findings(result: &HealthResult) -> usize {
    result
        .report
        .styling_findings
        .iter()
        .filter(|finding| finding.blocks())
        .count()
}

/// Total blocking findings for the `health-findings` gate: complexity findings
/// whose `complexity-*` rule resolves to `error`, plus styling findings whose
/// `css-*` rule resolves to `error`.
///
/// The complexity count is `findings_gate` of the engine result, which covers
/// every finding of the run. `report.findings` holds only the listed rows:
/// `--top` cuts it, and a run that does not show the complexity section
/// leaves it empty.
pub fn blocking_findings_count(result: &HealthResult) -> usize {
    result.findings_gate.blocking() + blocking_styling_findings(result)
}

fn has_failing_runtime_coverage(result: &HealthResult) -> bool {
    result
        .report
        .runtime_coverage
        .as_ref()
        .is_some_and(|report| report.findings.iter().any(is_failing_runtime_coverage))
}

fn is_failing_runtime_coverage(finding: &fallow_output::RuntimeCoverageFinding) -> bool {
    matches!(
        finding.verdict,
        fallow_output::RuntimeCoverageVerdict::SafeToDelete
            | fallow_output::RuntimeCoverageVerdict::ReviewRequired
            | fallow_output::RuntimeCoverageVerdict::LowTraffic
    )
}

fn maybe_print_score_gate_note(result: &HealthResult, options: HealthPrintOptions<'_>) {
    if options.gates.min_score.is_none()
        || options.gates.min_severity.is_some()
        || options.quiet
        || (result.report.findings.is_empty() && result.report.styling_findings.is_empty())
        || !matches!(result.config.output, OutputFormat::Human)
    {
        return;
    }

    {
        eprintln!(
            "{}",
            "Findings above are informational: --min-score gates on the score, not on findings."
                .dimmed()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::exit_gate_failed;
    use fallow_config::{FallowConfig, OutputFormat};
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
        let findings_gate = fallow_engine::health::HealthFindingsGate::from_findings(
            findings.iter().map(|finding| &finding.violation),
        );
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
                quiet: true,
                explain: false,
                gates: HealthGateOptions {
                    min_score,
                    min_severity,
                    report_only,
                    fail_on_stale_baseline: false,
                    fail_on_parse_error: false,
                    stale_threshold_override: None,
                    fail_on_issues: false,
                    fail_on_unmatched_coverage: false,
                },
                baseline_path: None,
                summary: false,
                summary_heading: true,
                show_explain_tip: true,
                type_aware_scope: None,
                skip_score_and_trend: false,
                css_requested: false,
                json_style: crate::json_style::JsonStyle::Compact,
                exit_reason: true,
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
    fn min_score_zero_never_fails_even_with_findings() {
        let result = fx_gate_result(vec![moderate_finding()], Some(fx_health_score(50.0, "D")));
        assert_eq!(
            gate_exit(&result, Some(0.0), None, false),
            ExitCode::SUCCESS
        );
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
                    signals: Vec::new(),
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
                    quiet: true,
                    explain: false,
                    gates: HealthGateOptions::default(),
                    baseline_path: None,
                    summary: false,
                    summary_heading: true,
                    show_explain_tip: true,
                    type_aware_scope: None,
                    skip_score_and_trend: false,
                    css_requested: false,
                    json_style: crate::json_style::JsonStyle::Compact,
                    exit_reason: true,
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
                omissions: Vec::new(),
                actions: Vec::new(),
            }],
            ..Default::default()
        }
    }

    /// The type-aware completeness gate is part of the health exit path, so
    /// the exit-reason line names it when it is the only failed gate. It also
    /// fails a `--report-only` run, which keeps every other gate advisory.
    #[test]
    fn a_failed_type_aware_completeness_gate_fails_the_health_print() {
        let mut result = fx_gate_result(vec![], Some(fx_health_score(100.0, "A")));
        result.type_aware_meta = Some(incomplete_required_type_aware_meta());
        assert_eq!(gate_exit(&result, None, None, false), exit_gate_failed());
        assert_eq!(gate_exit(&result, None, None, true), exit_gate_failed());

        let options = HealthPrintOptions {
            quiet: true,
            explain: false,
            gates: HealthGateOptions::default(),
            baseline_path: None,
            summary: false,
            summary_heading: true,
            show_explain_tip: true,
            type_aware_scope: None,
            skip_score_and_trend: false,
            css_requested: false,
            json_style: crate::json_style::JsonStyle::Compact,
            exit_reason: true,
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
            quiet: true,
            explain: false,
            gates: HealthGateOptions::default(),
            baseline_path: None,
            summary: false,
            summary_heading: true,
            show_explain_tip: true,
            type_aware_scope: None,
            skip_score_and_trend: false,
            css_requested: false,
            json_style: crate::json_style::JsonStyle::Compact,
            exit_reason: true,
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
