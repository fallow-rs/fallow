//! Programmatic runtime entry points that avoid depending on `fallow-cli`.

use crate::health::{HealthExecutionFlags, HealthGateFlags};
use crate::programmatic::ComplexityFlags;
use std::path::{Path, PathBuf};

use crate::{
    dead_code::DeadCodeAnalysisArtifacts,
    duplication::DuplicationReport,
    project_config::{self, ConfigFileOptions, ConfigLoadError},
    session::AnalysisSession,
};
use fallow_config::{FallowConfig, HealthConfig, PlannedAnalysis};
use fallow_output::{HealthGrouping, HealthReport};
use fallow_types::output_format::OutputFormat;
use fallow_types::workspace::WorkspaceDiagnostic;
use rustc_hash::FxHashSet;

mod audit;
mod audit_base_ref;
#[cfg(test)]
mod audit_cleared_complexity_tests;
mod combined;
mod config_baselines;
pub mod config_seed;
mod dead_code;
mod dead_code_baseline;
mod decision_surface;
mod duplication;
mod feature_flags;
/// Whether a diagnostic reports a detector that the project did not
/// configure. The flag scan runs the dead-code pass to match flags with
/// unused exports, and that pass records these kinds. `fallow flags` runs no
/// boundary or policy check, so they do not describe this command.
pub const fn is_unconfigured_detector_kind(kind: &fallow_config::WorkspaceDiagnosticKind) -> bool {
    matches!(
        kind,
        fallow_config::WorkspaceDiagnosticKind::BoundariesNotConfigured
            | fallow_config::WorkspaceDiagnosticKind::RulePacksNotConfigured
    )
}

pub mod fix;
pub mod gates;
pub mod guard;
pub mod inspect;
pub mod query;
pub mod security;
pub mod suppressions;
mod trace;
mod type_aware_config;

pub(in crate::programmatic) use audit::brief_exit_code;
pub use audit::run_audit;
pub use audit::{
    AuditComparisonRun, AuditFiles, AuditHost, AuditPass, AuditRequest, PreparedAudit,
    compares_markdown_css, has_stylesheet,
};
#[cfg(any(test, feature = "testing"))]
pub(crate) use audit::{analysis_options_for_audit, resolve_audit_run};
pub use combined::{
    CheckDuplicationSchedule, CombinedPasses, CombinedPlan, CombinedRequest, CombinedResults,
    SessionProject,
};
pub use combined::{run_combined, skipped_analyses};
pub use config_baselines::CONFIG_BASELINE_MISSING;
pub(crate) use config_baselines::RunBaselines;
pub use dead_code::{
    DeadCodeEvidence, DeadCodeHost, DeadCodePipeline, DeadCodeRequest, DeadCodeRetention,
    DuplicationOnSharedParse, SessionDeadCode,
};
pub use dead_code::{
    run_architecture, run_boundary_violations, run_circular_dependencies, run_dead_code,
    run_dead_code_with_baseline,
};
pub use decision_surface::run_audit_brief;
pub use decision_surface::run_decision_surface;
pub use duplication::run_duplication;
pub use duplication::{
    CrossReferenceDuplication, DuplicationRequest, DuplicationSource, PreparedDuplication,
};
use fallow_output::runtime_output::HealthProgrammaticOutput;

pub use feature_flags::run_feature_flags;
pub use trace::{
    TraceCloneBenchmarkResult, benchmark_trace_clone_compact_json,
    benchmark_trace_graph_family_compact_json, run_trace_clone, run_trace_dependency,
    run_trace_error, run_trace_export, run_trace_file, run_trace_import_path,
    run_trace_symbol_chain,
};
pub use type_aware_config::layers_turn_on_type_aware;

use crate::programmatic::analysis_context::{
    ProgrammaticAnalysisContext, resolve_programmatic_analysis_context, workspace_roots_for_session,
};
use crate::programmatic::next_steps::{
    audit_changed_applicable, setup_pointer_applicable, suggestions_enabled,
};
use crate::programmatic::run::{self, ProgrammaticEntry, ResolvedRun, resolve_programmatic_run};
use crate::programmatic::{ComplexityOptions, derive_complexity_options};
use fallow_output::ProgrammaticError;

type ProgrammaticResult<T> = Result<T, ProgrammaticError>;

/// Load the `health` section of the project config for adapters that layer
/// config-sourced coverage inputs before building options (the MCP typed
/// route; see [`crate::programmatic::coverage`]). The root and config path resolve exactly
/// as they do for the analysis itself. Returns `None` when the project has no
/// config file. The function parses the config file and does not validate
/// the rest of the config, so the health analysis reports such errors.
///
/// # Errors
///
/// Returns the analysis-context errors for an invalid root or config path,
/// and `FALLOW_CONFIG_LOAD_FAILED` when the config cannot be loaded.
pub fn load_health_config(
    options: &crate::programmatic::AnalysisOptions,
) -> ProgrammaticResult<Option<HealthConfig>> {
    let root = crate::programmatic::context::resolve_analysis_root(options.root.as_deref())?;
    crate::programmatic::context::validate_analysis_config_path(options.config_path.as_deref())?;
    let (code_config, env) = resolve_programmatic_code_config(options)?;
    let loaded = load_config_file(
        &root,
        options.config_path.as_deref(),
        options.allow_remote_extends,
        code_config,
        &env,
    )?;
    Ok(loaded.map(|config| config.health))
}

/// Resolves code config trust for programmatic helper loads, honoring
/// `FALLOW_CODE_CONFIG` on surfaces where the environment policy enables it
/// (for example MCP and CLI).
pub(super) fn resolve_programmatic_code_config(
    options: &crate::programmatic::AnalysisOptions,
) -> ProgrammaticResult<(fallow_config::CodeConfigTrust, fallow_config::EnvSnapshot)> {
    let (surface, env) = match &options.host {
        Some(host) => (host.surface, host.env.clone()),
        None => (
            fallow_config::Surface::Api,
            fallow_config::EnvSnapshot::capture(),
        ),
    };
    let trust = crate::resolved_run::resolve_code_config_trust_for_surface(
        surface,
        options.code_config,
        &env,
    )
    .map_err(|err| ProgrammaticError::new(err.message(), 2).with_code("FALLOW_INVALID_ARGUMENT"))?;
    Ok((trust, env))
}

/// The config file of the project, or `None` when the project has no config
/// file.
fn load_config_file(
    root: &Path,
    config_path: Option<&Path>,
    allow_remote_extends: bool,
    code_config: fallow_config::CodeConfigTrust,
    env: &fallow_config::EnvSnapshot,
) -> ProgrammaticResult<Option<FallowConfig>> {
    let file = project_config::load_config_file(
        root,
        config_path,
        ConfigFileOptions::new(allow_remote_extends, code_config, env),
    )
    .map_err(|err| config_load_error(&err))?;
    Ok(file.path.map(|_| file.config))
}

fn config_load_error(err: &ConfigLoadError) -> ProgrammaticError {
    if let ConfigLoadError::Code { error, .. } = err {
        let mut message = error.message.clone();
        if let Some(loc) = &error.location {
            use std::fmt::Write as _;
            let _ = write!(
                message,
                " ({}:{}:{})",
                loc.path.display(),
                loc.line,
                loc.col
            );
        }
        let mut out = ProgrammaticError::new(message, 2)
            .with_code(error.kind.error_code())
            .with_context("analysis.configPath");
        if let Some(hint) = &error.hint {
            out = out.with_help(hint.clone());
        }
        return out;
    }
    ProgrammaticError::new(format!("failed to load config: {}", err.chain()), 2)
        .with_code("FALLOW_CONFIG_LOAD_FAILED")
        .with_context("analysis.configPath")
}

pub(super) fn health_may_consume_dead_code_artifacts(
    options: &ComplexityOptions,
    config: &fallow_config::ResolvedConfig,
) -> bool {
    let sections = derive_complexity_options(options);
    let max_crap = options.max_crap.unwrap_or(config.health.max_crap);
    sections.contains(crate::programmatic::DerivedComplexityOptions::FILE_SCORES)
        || sections.contains(crate::programmatic::DerivedComplexityOptions::COVERAGE_GAPS)
        || sections.contains(crate::programmatic::DerivedComplexityOptions::HOTSPOTS)
        || sections.contains(crate::programmatic::DerivedComplexityOptions::TARGETS)
        || sections.contains(crate::programmatic::DerivedComplexityOptions::FORCE_FULL)
        || max_crap > 0.0
}

pub(super) fn health_may_consume_duplication_report(options: &ComplexityOptions) -> bool {
    let sections = derive_complexity_options(options);
    sections.contains(crate::programmatic::DerivedComplexityOptions::SCORE)
        || sections.contains(crate::programmatic::DerivedComplexityOptions::TARGETS)
}

/// Runtime probes used by programmatic health output assembly.
///
/// Concrete runners supply environment and project facts while the stable
/// command strings and output ordering remain owned by `fallow-output`.
pub struct ProgrammaticHealthNextStepFacts {
    /// False when `FALLOW_SUGGESTIONS=off`; suppresses all steps.
    pub suggestions_enabled: bool,
    /// Offer the guided-setup pointer because no fallow config exists yet.
    pub offer_setup: bool,
    /// Local impact digest counters, when a digest is available.
    pub impact_digest: Option<fallow_output::ImpactDigestCounts>,
    /// Offer `fallow audit` because the working tree has changed files.
    pub audit_changed: bool,
}

/// API-owned health analysis payload returned by programmatic runners.
///
/// The engine owns execution, but this type is the public runner contract so
/// embedders do not have to construct or depend on engine result structs.
pub struct ProgrammaticHealthAnalysis {
    /// Verdicts for the selected health sections.
    pub gate_outcomes: Option<fallow_output::GateOutcomes>,
    /// Semantic evidence of the health run.
    pub type_aware: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Typed health report produced by the engine.
    pub report: HealthReport,
    /// Grouped findings when a grouping mode was requested.
    pub grouping: Option<HealthGrouping>,
    /// Resolved analysis root the report paths are relative to.
    pub root: PathBuf,
    /// Analysis wall time.
    pub elapsed: std::time::Duration,
    /// Split facts per absolute file path, for the audit comparison of a
    /// cleared complexity finding.
    pub split_facts: rustc_hash::FxHashMap<PathBuf, fallow_types::extract::FileSplitFacts>,
}

impl ProgrammaticHealthAnalysis {
    fn from_engine<GroupResolver>(
        analysis: crate::health::HealthAnalysisResult<GroupResolver>,
        gate_outcomes: Option<fallow_output::GateOutcomes>,
    ) -> Self {
        Self {
            gate_outcomes,
            type_aware: analysis.type_aware_meta,
            root: analysis.config.root,
            report: analysis.report,
            grouping: analysis.grouping,
            elapsed: analysis.elapsed,
            split_facts: analysis.split_facts_by_file,
        }
    }
}

/// Health runner output shared by API, NAPI, and alternate runners.
///
/// Runtime-only presentation probes stay explicit so the API boundary, not the
/// concrete runner, owns the final programmatic report assembly.
pub struct ProgrammaticHealthRun {
    /// Engine analysis payload.
    pub analysis: ProgrammaticHealthAnalysis,
    /// Non-fatal per-file diagnostics collected during the workspace walk.
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Environment and project facts that drive next-step suggestions.
    pub next_step_facts: ProgrammaticHealthNextStepFacts,
    /// Analysis run id stamped into telemetry metadata when present.
    pub telemetry_analysis_run_id: Option<String>,
    /// What became of the narrowing requests the run received.
    pub request_outcomes: Option<fallow_output::RequestOutcomes>,
}

/// Runner boundary for programmatic health.
///
/// This keeps embedders on the typed API contract while still allowing tests
/// and host integrations to provide a custom health runner.
pub trait ProgrammaticHealthRunner {
    /// Run health analysis for public programmatic options.
    ///
    /// # Errors
    ///
    /// Returns a structured programmatic error when the concrete runner cannot
    /// resolve options or complete health analysis.
    fn run_programmatic_health(
        &self,
        options: &ComplexityOptions,
    ) -> Result<ProgrammaticHealthRun, ProgrammaticError>;

    /// Whether [`Self::run_programmatic_health`] refuses config-sourced
    /// type-aware analysis itself, from the config that it loads. With the
    /// default `false`, [`run_health_with_runner`] reads the config for the
    /// check before the runner starts.
    fn refuses_config_type_aware(&self) -> bool {
        false
    }
}

/// Default health runner backed directly by `fallow-engine`.
///
/// This runs the command-neutral health pipeline through the engine health
/// runner without touching the CLI crate: the programmatic
/// path never groups (`--group-by`), never drives the runtime coverage sidecar,
/// and never records CLI telemetry, so the runner hooks are inert. This is
/// the default runner for NAPI and Rust embedders.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineHealthRunner;

impl ProgrammaticHealthRunner for EngineHealthRunner {
    fn run_programmatic_health(
        &self,
        options: &ComplexityOptions,
    ) -> Result<ProgrammaticHealthRun, ProgrammaticError> {
        let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
        resolved.install(|| {
            // The health runner reports a config that does not load with its
            // own error, as `fallow health` does.
            let resolve = || {
                resolve_programmatic_run(&options.analysis, &ProgrammaticEntry::Health)
                    .map_err(|_| health_config_load_error())
            };
            let run = if health_reads_config_type_aware(options) {
                type_aware_config::resolve_run_refusing_type_aware(
                    &options.analysis,
                    type_aware_config::TypeAwareCommand::Analysis,
                    type_aware_config::ConfigLocation::of(&resolved),
                    resolve,
                )?
            } else {
                resolve()?
            };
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
            let mut health = derive_programmatic_health_execution_options(&resolved, options);
            health.flags = health.flags.with(HealthExecutionFlags::STANDALONE);
            run_programmatic_health_on_engine(&resolved, options, &health, &run, None)
        })
    }

    fn refuses_config_type_aware(&self) -> bool {
        true
    }
}

/// The error of a health analysis whose config does not load, as
/// `fallow health` reports it.
pub(super) fn health_config_load_error() -> ProgrammaticError {
    programmatic_health_error(
        "health",
        crate::health::HealthError::Message {
            message: "failed to load health project config".to_owned(),
            exit_code: 2,
            code: None,
        },
    )
}

/// Run health on its own session. The output also states each `health.ignore`
/// glob that matches no project file, because an audit or a combined run can
/// have no dead-code section that states them (issue #7028).
fn run_programmatic_health_on_engine(
    resolved: &ProgrammaticAnalysisContext,
    options: &ComplexityOptions,
    health_options: &crate::health::HealthExecutionOptions<'_>,
    run: &ResolvedRun,
    type_coupling: Option<fallow_types::envelope::TypeAwareMeta>,
) -> ProgrammaticResult<ProgrammaticHealthRun> {
    let health = run::runnable(run, PlannedAnalysis::Health)?;
    let loaded = crate::health::UngroupedHealthSession::load(health_options, &health)
        .map_err(|error| programmatic_health_error("health", error))?;
    let workspace_roots = crate::programmatic::analysis_context::workspace_roots_for_workspaces(
        resolved,
        loaded.workspaces(),
        &health.config().ignore_workspaces,
    )?;
    let host_provider = options.analysis.runtime_coverage_provider.map(|analyze| {
        crate::programmatic::extensions::HostCoverageProvider {
            analyze,
            cancellation: options.analysis.cancellation.as_deref(),
        }
    });
    let provider: &dyn crate::health::RuntimeCoverageProvider = match host_provider.as_ref() {
        Some(provider) => provider,
        None => &crate::programmatic::extensions::ExtensionCoverageProvider,
    };
    let mut result = loaded
        .run_with_scope_and_provider(health_options, workspace_roots, provider)
        .map_err(|error| programmatic_health_error("health", error))?;
    let stale = crate::ignore_list_notes::health_ignore_diagnostics(&result.config, loaded.files());
    result.workspace_diagnostics.extend(stale);
    resolved.record_changed_since_from_runner(result.changed_files_analyzed.as_deref());
    result.type_aware_meta = type_coupling;

    Ok(programmatic_health_run_from_engine_result(
        result,
        resolved,
        &health_options.gates,
    ))
}

fn programmatic_health_run_from_engine_result<GroupResolver>(
    mut result: crate::health::HealthAnalysisResult<GroupResolver>,
    resolved: &ProgrammaticAnalysisContext,
    options: &crate::health::HealthGateOptions,
) -> ProgrammaticHealthRun {
    annotate_health_baseline(resolved, &mut result.report);
    let effective = gates::health::standalone_gate_options(options, &result);
    let inputs = gates::health::inputs(&result, &effective);
    let gate_outcomes = gates::health_gate_outcomes(&inputs, None, inputs.report_only);
    let mut request_outcomes = resolved.request_outcomes();
    if let Some(grouping) = result.grouping.as_ref()
        && let Some(patterns) = &grouping.filter
    {
        use fallow_output::{RequestName, RequestOutcome};
        request_outcomes
            .get_or_insert_with(Default::default)
            .insert(
                RequestName::GroupFilter,
                RequestOutcome::applied_with_scope_size(
                    RequestName::GroupFilter,
                    patterns.join(","),
                    grouping.groups.len() as u64,
                ),
            );
    }
    let root = result.config.root.clone();
    let next_step_facts = ProgrammaticHealthNextStepFacts {
        suggestions_enabled: suggestions_enabled(),
        offer_setup: setup_pointer_applicable(&root),
        impact_digest: None,
        audit_changed: audit_changed_applicable(&root),
    };
    ProgrammaticHealthRun {
        workspace_diagnostics: result.workspace_diagnostics.clone(),
        analysis: ProgrammaticHealthAnalysis::from_engine(
            result.without_group_resolver(),
            gate_outcomes,
        ),
        next_step_facts,
        telemetry_analysis_run_id: None,
        request_outcomes,
    }
}

/// Optional pre-computed artifacts and semantic metadata passed into a
/// shared-session health run.
#[derive(Default)]
pub(super) struct HealthInputs {
    pub(super) dead_code: Option<DeadCodeAnalysisArtifacts>,
    pub(super) duplication: Option<std::sync::Arc<DuplicationReport>>,
    pub(super) type_coupling: Option<fallow_types::envelope::TypeAwareMeta>,
}

#[cfg(test)]
pub(super) fn run_health_with_session(
    options: &ComplexityOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    run_health_with_session_artifacts(
        options,
        resolved,
        session,
        changed_files,
        HealthInputs::default(),
    )
}

pub(super) fn run_health_with_session_artifacts(
    options: &ComplexityOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<PathBuf>>,
    inputs: HealthInputs,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    crate::programmatic::validate_complexity_options(options)?;
    let mut health_options = derive_programmatic_health_execution_options(resolved, options);
    if let Some(meta) = inputs.type_coupling.as_ref() {
        health_options.analysis_identity = meta.identity.clone().unwrap_or_default();
    }
    let workspace_roots = workspace_roots_for_session(resolved, session)?;
    let host_provider = options.analysis.runtime_coverage_provider.map(|analyze| {
        crate::programmatic::extensions::HostCoverageProvider {
            analyze,
            cancellation: options.analysis.cancellation.as_deref(),
        }
    });
    let provider: &dyn crate::health::RuntimeCoverageProvider = match host_provider.as_ref() {
        Some(provider) => provider,
        None => &crate::programmatic::extensions::ExtensionCoverageProvider,
    };
    let mut result = crate::health::run_ungrouped_health_with_session_artifacts_and_provider(
        crate::health::SessionHealthInputs {
            options: &health_options,
            ws_roots: workspace_roots,
            session,
            changed_files: changed_files.map(|files| files.iter().cloned().collect()),
            pre_computed_analysis: inputs.dead_code,
            pre_computed_duplication: inputs.duplication,
            provider,
        },
    )
    .map_err(|error| programmatic_health_error("health", error))?;
    resolved.record_changed_since_from_runner(result.changed_files_analyzed.as_deref());
    result.type_aware_meta = inputs.type_coupling;

    Ok(assemble_health_programmatic_output(
        options,
        programmatic_health_run_from_engine_result(result, resolved, &health_options.gates),
    ))
}

/// Write the source of the loaded health baseline into
/// `baseline_staleness.source`, as `fallow health` does.
fn annotate_health_baseline(
    resolved: &ProgrammaticAnalysisContext,
    report: &mut fallow_output::HealthReport,
) {
    use crate::baseline::BaselineKind;

    let Some(baseline) = resolved.baseline(BaselineKind::Health) else {
        return;
    };
    let Some(staleness) = report.summary.baseline_staleness.as_mut() else {
        return;
    };
    staleness.source = Some(baseline.source);
}

fn programmatic_health_error(
    command: &str,
    error: crate::health::HealthError,
) -> ProgrammaticError {
    let (message, exit_code, error_code) = match error {
        crate::health::HealthError::Message {
            message,
            exit_code,
            code,
        } => (message, exit_code, code),
        crate::health::HealthError::Printed(exit_code) => {
            (format!("{command} failed"), exit_code, None)
        }
    };
    let code = error_code.unwrap_or_else(|| {
        format!(
            "FALLOW_{}_FAILED",
            command.replace('-', "_").to_ascii_uppercase()
        )
    });
    ProgrammaticError::new(message, exit_code)
        .with_code(code)
        .with_context(format!("fallow {command}"))
        .with_help(format!(
            "Re-run `fallow {command} --format json --quiet` in the target project for CLI diagnostics"
        ))
}

/// Run programmatic health / complexity through the engine-backed runner.
///
/// # Errors
///
/// Returns a structured programmatic error for invalid options or analysis
/// failures.
pub fn run_health(
    options: &impl gates::health::HealthRequest,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    options.execute_health()
}

#[must_use]
fn derive_programmatic_health_execution_options<'a>(
    resolved: &'a ProgrammaticAnalysisContext,
    options: &'a ComplexityOptions,
) -> crate::health::HealthExecutionOptions<'a> {
    health_execution_options(
        resolved,
        options,
        &crate::programmatic::derive_complexity_run_options(options),
    )
}

fn health_execution_options<'a>(
    resolved: &'a ProgrammaticAnalysisContext,
    options: &'a ComplexityOptions,
    run: &crate::programmatic::ComplexityRunOptions<'a>,
) -> crate::health::HealthExecutionOptions<'a> {
    crate::health::HealthExecutionOptions {
        selection: options.selection,
        root: resolved.root(),
        config_path: resolved.config_path(),
        output: OutputFormat::Human,
        flags: fallow_types::flag_set!(HealthExecutionFlags {
            AUDIT_NEW_ONLY: options.flags.contains(ComplexityFlags::AUDIT_NEW_ONLY),
            NO_CACHE: resolved.no_cache(),
            QUIET: true,
            SHALLOW_DIRECTORIES: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::SHALLOW_DIRECTORIES),
            COMPLEXITY_BREAKDOWN: run.complexity_breakdown,
            PRODUCTION: resolved.production_override().unwrap_or(false),
            ALLOW_REMOTE_EXTENDS: resolved.allow_remote_extends(),
            SECTION_SELECTED: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::ANY_SECTION),
            COMPLEXITY: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::COMPLEXITY),
            FILE_SCORES: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::FILE_SCORES),
            COVERAGE_GAPS: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::COVERAGE_GAPS),
            CONFIG_ACTIVATES_COVERAGE_GAPS: options
                .flags
                .contains(ComplexityFlags::CONFIG_ACTIVATES_COVERAGE_GAPS)
                || !run
                    .sections
                    .contains(crate::programmatic::DerivedComplexityOptions::ANY_SECTION),
            HOTSPOTS: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::HOTSPOTS),
            OWNERSHIP: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::OWNERSHIP),
            TARGETS: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::TARGETS),
            CSS: run.css,
            CSS_DEEP: run.css_deep,
            FORCE_FULL: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::FORCE_FULL),
            SCORE_ONLY_OUTPUT: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::SCORE_ONLY_OUTPUT),
            ENFORCE_COVERAGE_GAP_GATE: true,
            SCORE: run
                .sections
                .contains(crate::programmatic::DerivedComplexityOptions::SCORE),
            EXPLAIN: resolved.explain_enabled(),
        }),
        threads: resolved.threads(),
        thresholds: crate::programmatic::thresholds_to_engine(run.thresholds),
        top: run.top,
        sort: crate::programmatic::complexity_sort_to_engine(run.sort),
        production_override: resolved.production_override(),
        changed_since: resolved.changed_since(),
        changed_files: None,
        diff_index: resolved.diff_index(),
        workspace: resolved.workspace(),
        changed_workspaces: resolved.changed_workspaces(),
        baseline: resolved
            .baseline(crate::baseline::BaselineKind::Health)
            .map(|baseline| baseline.path.as_path()),
        save_baseline: None,
        baseline_mode: crate::baseline::HealthBaselineMode::Identity,
        effort: run.effort.map(crate::programmatic::target_effort_to_output),
        gates: crate::health::HealthGateOptions {
            flags: fallow_types::flag_set!(HealthGateFlags {
                FAIL_ON_STALE_BASELINE: options.analysis.gates.fail_on_stale_baseline,
                FAIL_ON_FINDINGS: options.analysis.gates.fail_on_findings,
                REPORT_ONLY: options.analysis.gates.report_only,
            }),
            ..Default::default()
        },
        since: run.since,
        min_commits: run.min_commits,
        save_snapshot: None,
        coverage_inputs: crate::programmatic::coverage_inputs_to_engine(run.coverage_inputs),
        runtime_coverage: options.runtime_coverage.clone(),
        churn_file: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        group_by: None,
        group_filter: None,
        trend_from: None,
        scope: None,
        ownership_emails: run
            .ownership_emails
            .map(crate::programmatic::ownership_email_mode_to_config),
    }
}

/// Run programmatic health / complexity and return typed API output.
///
/// The runner is a seam for tests and hosts. [`EngineHealthRunner`] is the
/// default. The runner supplies typed analysis and runtime facts. This API
/// crate owns the final programmatic report assembly.
///
/// # Errors
///
/// Returns a structured programmatic error for invalid options or runner
/// failures. When no section is selected and the environment or
/// `typeAware.enabled` turns on type-aware analysis that the options leave
/// off, it returns [`crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED`].
pub fn run_complexity_with_runner(
    options: &ComplexityOptions,
    runner: &impl ProgrammaticHealthRunner,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    crate::programmatic::validate_complexity_options(options)?;
    if !runner.refuses_config_type_aware() {
        reject_health_config_type_aware(options)?;
    }
    run_validated_complexity(options, runner)
}

/// The health section of a combined or audit run that the caller resolved.
/// The caller checks the type-aware layers with its own precedence, so the
/// `fallow health` check does not apply.
pub(super) fn run_health_in_run(
    options: &ComplexityOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    type_coupling: Option<fallow_types::envelope::TypeAwareMeta>,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    crate::programmatic::validate_complexity_options(options)?;
    crate::programmatic::analysis_context::ensure_options_not_cancelled(
        &options.analysis,
        "health analysis",
    )?;
    let mut health_options = derive_programmatic_health_execution_options(resolved, options);
    if let Some(meta) = type_coupling.as_ref() {
        health_options.analysis_identity = meta.identity.clone().unwrap_or_default();
    }
    let health = resolved.install(|| {
        run_programmatic_health_on_engine(resolved, options, &health_options, run, type_coupling)
    })?;
    Ok(assemble_health_programmatic_output(options, health))
}

/// `fallow health` runs type coupling from config only when no section is
/// selected (`health_type_coupling_is_default_section` in the CLI).
fn health_reads_config_type_aware(options: &ComplexityOptions) -> bool {
    !options.flags.contains(ComplexityFlags::CSS)
        && !crate::programmatic::derive_complexity_options(options)
            .contains(crate::programmatic::DerivedComplexityOptions::ANY_SECTION)
}

/// The type-aware check of [`health_reads_config_type_aware`] for a runner
/// that does not refuse config-sourced type-aware analysis itself.
fn reject_health_config_type_aware(options: &ComplexityOptions) -> ProgrammaticResult<()> {
    if !health_reads_config_type_aware(options) {
        return Ok(());
    }
    let root =
        crate::programmatic::context::resolve_analysis_root(options.analysis.root.as_deref())?;
    crate::programmatic::context::validate_analysis_config_path(
        options.analysis.config_path.as_deref(),
    )?;
    type_aware_config::reject_config_type_aware_at(
        &options.analysis,
        type_aware_config::ConfigLocation {
            root: &root,
            config_path: options.analysis.config_path.as_deref(),
            allow_remote_extends: options.analysis.allow_remote_extends,
        },
        type_aware_config::TypeAwareCommand::Analysis,
    )
}

fn run_validated_complexity(
    options: &ComplexityOptions,
    runner: &impl ProgrammaticHealthRunner,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    crate::programmatic::analysis_context::ensure_options_not_cancelled(
        &options.analysis,
        "health analysis",
    )?;
    Ok(assemble_health_programmatic_output(
        options,
        runner.run_programmatic_health(options)?,
    ))
}

fn assemble_health_programmatic_output(
    options: &ComplexityOptions,
    run: ProgrammaticHealthRun,
) -> HealthProgrammaticOutput {
    let ProgrammaticHealthRun {
        analysis,
        workspace_diagnostics,
        next_step_facts,
        telemetry_analysis_run_id,
        request_outcomes,
    } = run;
    let gate_outcomes = analysis
        .gate_outcomes
        .map(|gates| gates::apply_findings_gate(gates, options.analysis.gates.findings_gate));
    let root = analysis.root.clone();
    let next_steps =
        fallow_output::build_health_next_steps(fallow_output::build_health_next_steps_input(
            &analysis.report,
            next_step_facts.suggestions_enabled,
            next_step_facts.offer_setup,
            next_step_facts.impact_digest,
            next_step_facts.audit_changed,
            None,
        ));
    let exit_code = if gates::min_score_unjudged(gate_outcomes.as_ref()) {
        2
    } else {
        gates::status_with_baseline(
            gate_outcomes.as_ref(),
            analysis.report.summary.baseline_staleness.as_ref(),
            options.analysis.gates.fail_on_stale_baseline,
        )
    };
    HealthProgrammaticOutput {
        exit_code,
        gate_outcomes,
        type_aware: analysis.type_aware,
        report: analysis.report,
        grouping: analysis.grouping,
        root,
        elapsed: analysis.elapsed,
        split_facts: analysis.split_facts,
        explain: options.analysis.explain,
        workspace_diagnostics,
        next_steps,
        telemetry_analysis_run_id,
        request_outcomes,
    }
}

/// Alias for [`run_complexity_with_runner`] with a product-oriented name.
///
/// # Errors
///
/// Returns the same structured errors as [`run_complexity_with_runner`].
pub fn run_health_with_runner(
    options: &ComplexityOptions,
    runner: &impl ProgrammaticHealthRunner,
) -> ProgrammaticResult<HealthProgrammaticOutput> {
    run_complexity_with_runner(options, runner)
}

#[cfg(test)]
mod cancellation_tests;
#[cfg(test)]
mod tests;
