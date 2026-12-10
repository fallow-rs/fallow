use std::path::Path;
use std::time::Instant;

use fallow_config::{PlannedAnalysis, ResolvedConfig};
use fallow_engine::{
    change_scope::ChangeScope, dead_code::DeadCodeAnalysisArtifacts, session::AnalysisSession,
};
use fallow_output::{
    CheckEnvelope, CheckOutputInput, DeadCodeNextStepsInput, architecture_meta, build_check_output,
    build_dead_code_next_steps, check_meta,
};
use fallow_types::path_util::is_absolute_path_any_platform;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use crate::{
    AnalysisOptions, ArchitectureOptions, ArchitectureProgrammaticOutput,
    BoundaryViolationsProgrammaticOutput, CircularDependenciesProgrammaticOutput, DeadCodeFilters,
    DeadCodeOptions, DeadCodeProgrammaticOutput, ProgrammaticError,
    analysis_context::{
        ProgrammaticAnalysisContext, changed_files_for_run, resolve_programmatic_analysis_context,
        workspace_roots_for_session,
    },
    next_steps::{
        audit_changed_applicable, default_workspace_ref_for_workspaces, setup_pointer_applicable,
        suggestions_enabled,
    },
    run::{ProgrammaticEntry, ResolvedRun, RouteSettings, resolve_route_run},
};

use super::ProgrammaticResult;
use super::dead_code_baseline::{
    LoadedDeadCodeBaseline, apply_run_dead_code_baseline, reports_baseline_category,
};

pub(super) struct DeadCodeProgrammaticRunWithArtifacts {
    pub output: DeadCodeProgrammaticOutput,
    pub artifacts: DeadCodeAnalysisArtifacts,
    pub unscoped_keys: Option<crate::audit_run::UnscopedKeys>,
}

/// Shared execution inputs for session-backed dead-code runs.
#[derive(Clone, Copy)]
pub(super) struct SessionDeadCodeRun<'a> {
    pub changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
    pub capture_unscoped_keys: bool,
    pub start: Instant,
}

/// Run dead-code analysis and return typed API output before serialization.
///
/// # Errors
///
/// Returns a structured programmatic error for unsupported options, invalid
/// options, config load failures, analysis failures, or git changed-file
/// failures. When the environment or `typeAware.enabled` turns on type-aware
/// analysis that the options leave off, it returns
/// [`super::TYPE_AWARE_CONFIG_UNSUPPORTED`].
pub fn run_dead_code(options: &DeadCodeOptions) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    run_dead_code_with_baseline(options, None)
}

/// Run dead-code analysis and hide the findings of a saved dead-code baseline.
///
/// The baseline is the file that `fallow dead-code --save-baseline` writes. It
/// is applied by the same engine function as `fallow dead-code --baseline`, so
/// both hide the same findings. A file that another command saved suppresses
/// nothing, as on the CLI.
///
/// # Errors
///
/// Returns the errors of [`run_dead_code`], and a structured error when the
/// baseline cannot be read, is not valid, or was saved with an incompatible
/// analysis identity.
pub fn run_dead_code_with_baseline(
    options: &DeadCodeOptions,
    baseline: Option<&Path>,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let run = resolve_dead_code_run_refusing_type_aware(options, &resolved)?;
        load_dead_code_baseline(&resolved, &run, baseline)?;
        run_dead_code_in_context(options, &resolved, &run)
    })
}

/// Record the dead-code baseline of a dead-code run: `baseline` when the
/// caller passed one, else the `baselines.deadCode` key, as `fallow
/// dead-code` and `fallow architecture` read it.
fn load_dead_code_baseline(
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    baseline: Option<&Path>,
) -> ProgrammaticResult<()> {
    super::config_baselines::load_run_baselines(
        resolved,
        run.config(),
        super::config_baselines::BaselineLoad {
            readers: super::config_baselines::BaselineReaders {
                dead_code: true,
                health: false,
                dupes: false,
            },
            explicit_dead_code: baseline,
            audit_keys: false,
        },
    )
}

/// The run of a dead-code route, with the `include_entry_exports` option of
/// `options`.
pub(super) fn resolve_dead_code_run(
    options: &DeadCodeOptions,
    entry: &ProgrammaticEntry,
) -> ProgrammaticResult<ResolvedRun> {
    resolve_route_run(
        &options.analysis,
        entry,
        RouteSettings {
            include_entry_exports: options.include_entry_exports,
            audit_base: None,
        },
    )
}

/// The run of a dead-code route. `fallow dead-code` turns type-aware analysis
/// on from the environment and `typeAware.enabled`. The typed route runs it
/// only on request, see [`super::TYPE_AWARE_CONFIG_UNSUPPORTED`].
fn resolve_dead_code_run_refusing_type_aware(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
) -> ProgrammaticResult<ResolvedRun> {
    super::type_aware_config::resolve_run_refusing_type_aware(
        &options.analysis,
        super::type_aware_config::TypeAwareCommand::Analysis,
        super::type_aware_config::ConfigLocation::of(resolved),
        || resolve_dead_code_run(options, &ProgrammaticEntry::DeadCode),
    )
}

/// Run dead-code analysis for an audit side in a context and run that the
/// caller resolved, preserving `changed_files` and capturing pre-scope keys
/// when `capture_unscoped_keys` is set.
pub(super) fn run_dead_code_for_audit_in_context(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    changed_files: Option<&FxHashSet<std::path::PathBuf>>,
    capture_unscoped_keys: bool,
) -> ProgrammaticResult<(
    DeadCodeProgrammaticOutput,
    Option<crate::audit_run::UnscopedKeys>,
)> {
    resolved.install(|| {
        let start = Instant::now();
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let session = load_dead_code_session(options, resolved, run)?;
        resolve_package_map_before_analysis(resolved, &session)?;
        run_dead_code_with_session_unscoped(
            options,
            resolved,
            &session,
            changed_files,
            capture_unscoped_keys,
            start,
        )
    })
}

/// Run dead-code analysis in a context and a run that the caller resolved.
/// Audit uses this to hand the change scope of every section to itself.
pub(super) fn run_dead_code_in_context(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    resolved.install(|| {
        let start = Instant::now();
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let finding_ids = parse_finding_ids(options)?;
        let session = load_dead_code_session(options, resolved, run)?;
        resolve_package_map_before_analysis(resolved, &session)?;
        let (mut results, finished) =
            analyze_dead_code_results(options, resolved, &session, finding_ids)?;
        let FinishedDeadCode {
            type_aware_meta,
            finding_id_trace,
            change_reason,
            package_baselines,
            baseline,
            unscoped_keys: _,
        } = finished;
        let finding_id_query = finding_id_trace.map(|mut trace| {
            trace.end_stage(&mut results);
            trace.finish(
                &mut results,
                session.config(),
                finding_id_run_reasons(
                    options,
                    resolved,
                    &session,
                    RunScope {
                        change_reason,
                        baseline: baseline.is_some(),
                    },
                ),
            )
        });
        let mut output = build_dead_code_programmatic_output(
            options,
            resolved,
            &session,
            DeadCodeReport {
                results,
                type_aware_meta,
                package_baselines,
                baseline,
            },
            start,
            CheckEnvelope::DeadCode,
        );
        output.output.finding_id_query = finding_id_query;
        Ok(output)
    })
}

/// Validate `finding_ids`. A malformed id is an error, so a typo never reads
/// as "the finding is gone".
fn parse_finding_ids(
    options: &DeadCodeOptions,
) -> ProgrammaticResult<Option<fallow_engine::dead_code::FindingIdFilter>> {
    if options.filters.shared_state {
        reject_finding_ids(options)?;
    }
    fallow_engine::dead_code::FindingIdFilter::parse(&options.finding_ids).map_err(|message| {
        ProgrammaticError::new(message, 2)
            .with_code("FALLOW_INVALID_FINDING_ID")
            .with_context("findingIds")
    })
}

/// Refuse `finding_ids` on the analyses that narrow the result to one issue
/// family: a missing id there says nothing about the other families.
fn reject_finding_ids(options: &DeadCodeOptions) -> ProgrammaticResult<()> {
    if options.finding_ids.is_empty() {
        return Ok(());
    }
    Err(
        ProgrammaticError::new("findingIds is supported only by the dead-code analysis", 2)
            .with_code("FALLOW_UNSUPPORTED_OPTION")
            .with_context("findingIds"),
    )
}

/// The run facts that finding-id reasons read beyond the options.
#[derive(Clone, Copy)]
struct RunScope {
    /// The change channel that narrowed the run: a global ref or the package
    /// map.
    change_reason: Option<fallow_output::ScopeReason>,
    /// A saved baseline hid findings.
    baseline: bool,
}

/// The channels that narrowed this run, as `baseline_staleness.scope_reasons`
/// names them. Mirrors the CLI list, without the CLI-only `--scope` channel.
fn run_scope_reasons(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    change_reason: Option<fallow_output::ScopeReason>,
    family: ResultFamily,
) -> fallow_output::BaselineScopeReasons {
    use fallow_output::ScopeReason;

    fallow_output::BaselineScopeReasons::empty()
        .insert_if(resolved.diff.is_some(), ScopeReason::Diff)
        .insert_if(
            change_reason == Some(ScopeReason::ChangedSince)
                || options.analysis.ambient_changed_since.is_some(),
            ScopeReason::ChangedSince,
        )
        .insert_if(
            change_reason == Some(ScopeReason::PackageBaselines),
            ScopeReason::PackageBaselines,
        )
        .insert_if(resolved.workspace().is_some(), ScopeReason::Workspace)
        .insert_if(
            resolved.changed_workspaces().is_some(),
            ScopeReason::ChangedWorkspaces,
        )
        .insert_if(!options.files.is_empty(), ScopeReason::File)
        .insert_if(
            options.filters.any_active() || family.narrows(),
            ScopeReason::IssueTypeFilter,
        )
        .insert_if(session.config().production, ScopeReason::Production)
        .insert_if(
            session.config().include_entry_exports,
            ScopeReason::IncludeEntryExports,
        )
}

/// The options of this run that can hide a finding without a fix: every scope
/// channel of the baseline comparison, plus the baseline itself.
fn finding_id_run_reasons(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    run: RunScope,
) -> Vec<fallow_output::FindingIdQueryReason> {
    let mut reasons: Vec<fallow_output::FindingIdQueryReason> = run_scope_reasons(
        options,
        resolved,
        session,
        run.change_reason,
        ResultFamily::All,
    )
    .iter()
    .map(Into::into)
    .collect();
    if run.baseline {
        reasons.push(fallow_output::FindingIdQueryReason::Baseline);
    }
    reasons
}

/// Turn an engine failure into a programmatic error, keeping a cancelled run
/// distinguishable from a failed one.
///
/// The engine's cancellation message already names the pipeline boundary the
/// run stopped at, so it is carried through rather than replaced.
pub(super) fn map_engine_error(
    err: &fallow_engine::EngineError,
    failure_message: &str,
    failure_code: &'static str,
    context: &'static str,
) -> ProgrammaticError {
    if err.is_cancelled() {
        return crate::analysis_context::cancelled_error_message(err.message())
            .with_context(context);
    }
    ProgrammaticError::new(format!("{failure_message}: {err}"), 2)
        .with_code(failure_code)
        .with_context(context)
}

/// Run circular-dependency analysis and return typed API output before JSON.
///
/// # Errors
///
/// Returns the same structured errors as [`run_dead_code`].
pub fn run_circular_dependencies(
    options: &DeadCodeOptions,
) -> ProgrammaticResult<CircularDependenciesProgrammaticOutput> {
    reject_finding_ids(options)?;
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved
        .install(|| run_dead_code_inner(options, &resolved, ResultFamily::Cycles).map(Into::into))
}

/// Run the analysis of `fallow architecture` and return typed API output
/// before JSON: import cycles, boundary violations and rule-pack policy
/// violations.
///
/// The selectors keep one kind each, and no selector keeps all of them, as on
/// the CLI. The output is the dead-code envelope with the `architecture`
/// schema version, the architecture `_meta` and next steps that name
/// `fallow architecture`.
///
/// # Errors
///
/// Returns the same structured errors as [`run_dead_code`].
pub fn run_architecture(
    options: &ArchitectureOptions,
) -> ProgrammaticResult<ArchitectureProgrammaticOutput> {
    let dead_code = options.dead_code_options();
    let resolved = resolve_programmatic_analysis_context(&dead_code.analysis)?;
    resolved.install(|| {
        let start = Instant::now();
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let run = resolve_dead_code_run(&dead_code, &ProgrammaticEntry::DeadCode)?;
        load_dead_code_baseline(&resolved, &run, None)?;
        let session = load_dead_code_session(&dead_code, &resolved, &run)?;
        resolve_package_map_before_analysis(&resolved, &session)?;
        let (mut output, _) = run_dead_code_with_changed_files(
            &dead_code,
            &resolved,
            &session,
            SessionRun {
                changed_files: None,
                start,
                envelope: CheckEnvelope::Architecture,
                capture_unscoped_keys: false,
            },
            ResultFamily::All,
        )?;
        output.output.workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
            std::mem::take(&mut output.output.workspace_diagnostics),
            fallow_engine::requested_rule_off::requested_rule_off_diagnostics(
                session.config(),
                &options.requested_flags(),
                true,
            ),
        );
        Ok(output.into())
    })
}

/// Run boundary-family analysis and return typed API output before JSON.
///
/// # Errors
///
/// Returns the same structured errors as [`run_dead_code`].
pub fn run_boundary_violations(
    options: &DeadCodeOptions,
) -> ProgrammaticResult<BoundaryViolationsProgrammaticOutput> {
    reject_finding_ids(options)?;
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        run_dead_code_inner(options, &resolved, ResultFamily::Boundaries).map(Into::into)
    })
}

fn run_dead_code_inner(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    family: ResultFamily,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    let start = Instant::now();
    resolved.ensure_not_cancelled("config load and file discovery")?;
    let run = resolve_dead_code_run_refusing_type_aware(options, resolved)?;
    load_dead_code_baseline(resolved, &run, None)?;
    let session = load_dead_code_session(options, resolved, &run)?;
    resolve_package_map_before_analysis(resolved, &session)?;
    run_dead_code_with_session(options, resolved, &session, None, family, start)
}

pub(super) fn run_dead_code_with_session(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<std::path::PathBuf>>,
    family: ResultFamily,
    start: Instant,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    let (output, _) = run_dead_code_with_changed_files(
        options,
        resolved,
        session,
        SessionRun {
            changed_files,
            start,
            envelope: CheckEnvelope::DeadCode,
            capture_unscoped_keys: false,
        },
        family,
    )?;
    Ok(output)
}

pub(super) fn run_dead_code_with_session_unscoped(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<std::path::PathBuf>>,
    capture_unscoped_keys: bool,
    start: Instant,
) -> ProgrammaticResult<(
    DeadCodeProgrammaticOutput,
    Option<crate::audit_run::UnscopedKeys>,
)> {
    run_dead_code_with_changed_files(
        options,
        resolved,
        session,
        SessionRun {
            changed_files,
            start,
            envelope: CheckEnvelope::DeadCode,
            capture_unscoped_keys,
        },
        ResultFamily::All,
    )
}

/// The run facts of one session run that are not options: the changed-file
/// set, the start time, and the member of the dead-code family that writes
/// the output.
#[derive(Clone, Copy)]
struct SessionRun<'a> {
    changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
    start: Instant,
    envelope: CheckEnvelope,
    capture_unscoped_keys: bool,
}

fn run_dead_code_with_changed_files(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    run: SessionRun<'_>,
    family: ResultFamily,
) -> ProgrammaticResult<(
    DeadCodeProgrammaticOutput,
    Option<crate::audit_run::UnscopedKeys>,
)> {
    let SessionRun {
        changed_files,
        start,
        envelope,
        capture_unscoped_keys,
    } = run;
    resolved.ensure_not_cancelled("dead-code analysis")?;
    let mut results = analyze_session_dead_code(session)?;
    let unfiltered_unused_files = results.unused_files.clone();
    let mut finished = finish_dead_code_results(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files,
            unfiltered_unused_files,
            finding_ids: None,
            capture_unscoped_keys,
        },
        &mut results,
        family,
    )?;
    let unscoped_keys = finished.unscoped_keys.take();
    Ok((
        build_dead_code_programmatic_output(
            options,
            resolved,
            session,
            finished.into_report(results),
            start,
            envelope,
        ),
        unscoped_keys,
    ))
}

/// The reported dead-code findings of one session run and what the reporting
/// tail learned about them.
fn analyze_dead_code_results(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    finding_ids: Option<fallow_engine::dead_code::FindingIdFilter>,
) -> ProgrammaticResult<(AnalysisResults, FinishedDeadCode)> {
    resolved.ensure_not_cancelled("dead-code analysis")?;
    let mut results = analyze_session_dead_code(session)?;
    let unfiltered_unused_files = results.unused_files.clone();

    let finished = finish_dead_code_results(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files: None,
            unfiltered_unused_files,
            finding_ids,
            capture_unscoped_keys: false,
        },
        &mut results,
        ResultFamily::All,
    )?;
    Ok((results, finished))
}

fn analyze_session_dead_code(session: &AnalysisSession) -> ProgrammaticResult<AnalysisResults> {
    session
        .analyze_dead_code()
        .map(|analysis| analysis.results)
        .map_err(|err| {
            map_engine_error(
                &err,
                "dead-code analysis failed",
                "FALLOW_DEAD_CODE_FAILED",
                "dead-code",
            )
        })
}

pub(super) fn run_dead_code_with_session_artifacts(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    family: ResultFamily,
    run: SessionDeadCodeRun<'_>,
) -> ProgrammaticResult<DeadCodeProgrammaticRunWithArtifacts> {
    resolved.ensure_not_cancelled("dead-code analysis")?;
    let mut artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .map_err(|err| {
            map_engine_error(
                &err,
                "dead-code analysis failed",
                "FALLOW_DEAD_CODE_FAILED",
                "dead-code",
            )
        })?;
    let unfiltered_unused_files = artifacts.results.unused_files.clone();

    let finished = finish_dead_code_results(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files: run.changed_files,
            unfiltered_unused_files,
            finding_ids: None,
            capture_unscoped_keys: run.capture_unscoped_keys,
        },
        &mut artifacts.results,
        family,
    )?;

    Ok(build_dead_code_run_with_artifacts(
        options, resolved, session, artifacts, finished, run.start,
    ))
}

pub(super) fn run_dead_code_from_artifacts(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    mut artifacts: DeadCodeAnalysisArtifacts,
    run: SessionDeadCodeRun<'_>,
) -> ProgrammaticResult<DeadCodeProgrammaticRunWithArtifacts> {
    let unfiltered_unused_files = artifacts.results.unused_files.clone();
    let finished = finish_dead_code_results(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files: run.changed_files,
            unfiltered_unused_files,
            finding_ids: None,
            capture_unscoped_keys: run.capture_unscoped_keys,
        },
        &mut artifacts.results,
        ResultFamily::All,
    )?;

    Ok(build_dead_code_run_with_artifacts(
        options, resolved, session, artifacts, finished, run.start,
    ))
}

/// Inputs the reporting tail needs from whichever entry point produced the
/// analysis.
struct DeadCodeReportInputs<'a> {
    options: &'a DeadCodeOptions,
    resolved: &'a ProgrammaticAnalysisContext,
    session: &'a AnalysisSession,
    changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
    /// Unused files as the engine reported them, before scope narrowing, which
    /// type-aware refinement needs to reason about the whole project.
    unfiltered_unused_files: Vec<fallow_types::output_dead_code::UnusedFileFinding>,
    /// The requested finding ids, when the caller asked for some. The trace
    /// starts on the full result set, before the scope.
    finding_ids: Option<fallow_engine::dead_code::FindingIdFilter>,
    /// Capture base identity keys whose identity omits the use-site file
    /// before change-scope filtering runs.
    capture_unscoped_keys: bool,
}

/// What the reporting tail learned about one run.
struct FinishedDeadCode {
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    finding_id_trace: Option<fallow_engine::dead_code::FindingIdTrace>,
    /// The change channel that narrowed the run.
    change_reason: Option<fallow_output::ScopeReason>,
    /// The package baselines that narrowed the run.
    package_baselines: Vec<fallow_output::PackageBaselineStatus>,
    /// The dead-code baseline that hid findings of the run.
    baseline: Option<LoadedDeadCodeBaseline>,
    /// Pre-scope keys captured for audit base passes.
    unscoped_keys: Option<crate::audit_run::UnscopedKeys>,
}

impl FinishedDeadCode {
    fn into_report(self, results: AnalysisResults) -> DeadCodeReport {
        DeadCodeReport {
            results,
            type_aware_meta: self.type_aware_meta,
            package_baselines: self.package_baselines,
            baseline: self.baseline,
        }
    }
}

/// The findings of one run and the envelope facts that travel with them.
struct DeadCodeReport {
    results: AnalysisResults,
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    package_baselines: Vec<fallow_output::PackageBaselineStatus>,
    baseline: Option<LoadedDeadCodeBaseline>,
}

/// Shared reporting tail for every programmatic dead-code entry point: scope,
/// issue-type filters, effective rule severities, the caller's family filter,
/// type-aware refinement, and the baseline of the run.
///
/// The severity pass belongs here rather than at each entry point. Spelling
/// the sequence out per entry point is what let the programmatic runtime
/// report findings for rules a project had turned off while the CLI and the
/// editor did not. The change scope is resolved here once for the same reason.
fn finish_dead_code_results(
    inputs: DeadCodeReportInputs<'_>,
    results: &mut AnalysisResults,
    family: ResultFamily,
) -> ProgrammaticResult<FinishedDeadCode> {
    let DeadCodeReportInputs {
        options,
        resolved,
        session,
        changed_files,
        unfiltered_unused_files,
        finding_ids,
        capture_unscoped_keys,
    } = inputs;
    let mut finding_id_trace =
        finding_ids.map(|filter| fallow_engine::dead_code::FindingIdTrace::start(filter, results));
    let resolved_changed_files = if changed_files.is_some() {
        None
    } else {
        changed_files_for_run(resolved)?
    };
    let global_files = changed_files.or(resolved_changed_files.as_ref());
    if global_files.is_some() {
        resolved
            .measure_changed_since_scope(session.files().iter().map(|file| file.path.as_path()));
    }
    let change_scope =
        resolved.change_scope(global_files, session.config(), session.workspaces())?;
    let unscoped_keys = if capture_unscoped_keys {
        let workspace_roots = workspace_roots_for_session(resolved, session.workspaces())?;
        if workspace_roots.is_some() {
            fallow_engine::dead_code::apply_scope(
                results,
                &fallow_engine::dead_code::DeadCodeScope {
                    workspace_roots: workspace_roots.as_ref(),
                    changes: None,
                    diff: None,
                    files: None,
                },
                session.config(),
            );
        }
        apply_dead_code_filters(&options.filters, results);
        fallow_engine::dead_code::apply_rule_severities(results, session.config());
        family.keep(results);
        let keys = crate::audit_run::UnscopedKeys::from_results(results, session.root());
        let files = file_scope(options, session.root());
        fallow_engine::dead_code::apply_scope(
            results,
            &fallow_engine::dead_code::DeadCodeScope {
                workspace_roots: None,
                changes: Some(&change_scope),
                diff: resolved.diff.as_ref().map(|diff| (diff, session.root())),
                files: files.as_ref(),
            },
            session.config(),
        );
        Some(keys)
    } else {
        apply_dead_code_scope(options, resolved, session, Some(&change_scope), results)?;
        apply_dead_code_filters(&options.filters, results);
        fallow_engine::dead_code::apply_rule_severities(results, session.config());
        family.keep(results);
        None
    };
    if let Some(trace) = finding_id_trace.as_mut() {
        trace.end_stage(results);
    }
    let type_aware_meta = refine_with_unfiltered_unused_files(
        &options.analysis.type_aware,
        &options.filters,
        session,
        results,
        unfiltered_unused_files,
    )?;
    if type_aware_meta.is_some() {
        // Refinement can add findings, such as private-type leaks, anywhere in
        // the project. The scope narrows the final result, so it runs again.
        apply_dead_code_scope(options, resolved, session, Some(&change_scope), results)?;
    }
    // The baseline stage of a finding-id query covers only the baseline, as on
    // the CLI. The caller ends the stage.
    if let Some(trace) = finding_id_trace.as_mut() {
        trace.start_stage(results);
    }
    let change_reason = change_scope.scope_reason();
    let baseline = apply_run_dead_code_baseline(
        results,
        resolved,
        session,
        |category| {
            family.reports_baseline_category(category)
                && reports_baseline_category(&options.filters, category)
        },
        run_scope_reasons(options, resolved, session, change_reason, family),
        type_aware_meta.as_ref(),
    )?;
    Ok(FinishedDeadCode {
        type_aware_meta,
        finding_id_trace,
        change_reason,
        package_baselines: change_scope.package_baselines(),
        baseline,
        unscoped_keys,
    })
}

fn refine_with_unfiltered_unused_files(
    options: &crate::TypeAwareOptions,
    filters: &DeadCodeFilters,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
    unfiltered_unused_files: Vec<fallow_types::output_dead_code::UnusedFileFinding>,
) -> ProgrammaticResult<Option<fallow_types::envelope::TypeAwareMeta>> {
    let reported_unused_files =
        std::mem::replace(&mut results.unused_files, unfiltered_unused_files);
    let outcome =
        crate::type_aware::refine_programmatic_dead_code(options, filters, session, results);
    results.unused_files = reported_unused_files;
    if options.requested() {
        // Reconciliation can add findings, so rule severities are resolved
        // again over the refined set. The pass removes findings and writes
        // each gate severity again, so repeating it is idempotent. Mirrors
        // EditorAnalysisSession.
        fallow_engine::dead_code::apply_rule_severities(results, session.config());
    }
    outcome
}

fn build_dead_code_run_with_artifacts(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    artifacts: DeadCodeAnalysisArtifacts,
    mut finished: FinishedDeadCode,
    start: Instant,
) -> DeadCodeProgrammaticRunWithArtifacts {
    let unscoped_keys = finished.unscoped_keys.take();
    let output = build_dead_code_programmatic_output(
        options,
        resolved,
        session,
        finished.into_report(artifacts.results.clone()),
        start,
        CheckEnvelope::DeadCode,
    );
    DeadCodeProgrammaticRunWithArtifacts {
        output,
        artifacts,
        unscoped_keys,
    }
}

fn build_dead_code_programmatic_output(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    report: DeadCodeReport,
    start: Instant,
    envelope: CheckEnvelope,
) -> DeadCodeProgrammaticOutput {
    let DeadCodeReport {
        results,
        type_aware_meta,
        package_baselines,
        baseline,
    } = report;
    let root = session.root();
    let next_steps = build_dead_code_next_steps(DeadCodeNextStepsInput {
        suggestions_enabled: suggestions_enabled(),
        results: &results,
        root,
        offer_setup: setup_pointer_applicable(root),
        impact_digest: None,
        workspace_ref: default_workspace_ref_for_workspaces(root, session.workspaces()).as_deref(),
        audit_changed: audit_changed_applicable(root),
        has_external_plugins: !fallow_config::discover_external_plugins(root, &[]).is_empty(),
        // The `recheck-baseline` step names a CLI command with the baseline
        // flag, which a programmatic caller does not run.
        baseline_recheck: None,
        command: envelope.command(),
    });
    let config_fixable =
        fallow_config::is_config_fixable(&resolved.root, resolved.config_path.as_ref());
    let mut meta = options.analysis.explain.then(|| match envelope {
        CheckEnvelope::DeadCode => check_meta(),
        CheckEnvelope::Architecture => architecture_meta(),
    });
    if let Some(type_aware) = type_aware_meta {
        meta.get_or_insert_with(Default::default).type_aware = Some(type_aware);
    }
    // A `files` run drops dependency findings, like a filter without the
    // dependency issue types. The CLI applies the same rule.
    let reports_dependencies =
        options.filters.reports_dependency_findings() && options.files.is_empty();
    // The filters of an architecture run hold no request: no selector sets
    // every filter. `run_architecture` adds the entries of its own selectors.
    let requested_flags = match envelope {
        CheckEnvelope::DeadCode => options.filters.requested_flags(),
        CheckEnvelope::Architecture => Vec::new(),
    };
    let (baseline_staleness, install_state) = baseline.map_or((None, None), |baseline| {
        (Some(baseline.staleness), baseline.install_state)
    });
    let mut workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
        session.current_workspace_diagnostics(),
        fallow_engine::dead_code::config_pattern_diagnostics(
            session.config(),
            reports_dependencies,
        )
        .into_iter()
        .chain(
            fallow_engine::requested_rule_off::requested_rule_off_diagnostics(
                session.config(),
                &requested_flags,
                reports_dependencies,
            ),
        )
        .collect(),
    );
    workspace_diagnostics.extend(install_state);
    let mut output = build_check_output(CheckOutputInput {
        schema_version: envelope.schema_version(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        elapsed: start.elapsed(),
        results,
        config_fixable,
        meta,
        workspace_diagnostics,
        next_steps,
    });
    output.request_outcomes = resolved.request_outcomes();
    output.package_baselines = package_baselines;
    output.baseline = baseline_staleness.map(|staleness| fallow_types::envelope::BaselineMatch {
        entries: staleness.baseline_entries,
        matched: staleness.matched_entries,
    });
    output.baseline_staleness = baseline_staleness;
    DeadCodeProgrammaticOutput {
        output,
        root: session.root().to_path_buf(),
        config_fixable,
        telemetry_analysis_run_id: None,
    }
}

/// The finding family that a dead-code entry point reports. The cycle and
/// boundary entry points keep one family of the dead-code result.
#[derive(Clone, Copy)]
pub(super) enum ResultFamily {
    /// Every dead-code finding.
    All,
    /// Circular dependencies only.
    Cycles,
    /// Boundary violations, boundary coverage and forbidden calls only.
    Boundaries,
}

impl ResultFamily {
    fn keep(self, results: &mut AnalysisResults) {
        match self {
            Self::All => {}
            Self::Cycles => keep_circular_dependencies(results),
            Self::Boundaries => keep_boundary_violations(results),
        }
    }

    /// True when the family drops findings, like an issue-type filter.
    const fn narrows(self) -> bool {
        !matches!(self, Self::All)
    }

    /// Whether the family keeps the findings of one dead-code baseline field.
    fn reports_baseline_category(self, category: &str) -> bool {
        match self {
            Self::All => true,
            Self::Cycles => category == "circular_dependencies",
            Self::Boundaries => matches!(
                category,
                "boundary_violations" | "boundary_coverage_violations" | "boundary_call_violations"
            ),
        }
    }
}

fn keep_circular_dependencies(results: &mut AnalysisResults) {
    let entry_point_summary = results.entry_point_summary.take();
    let circular_dependencies = std::mem::take(&mut results.circular_dependencies);
    *results = AnalysisResults::default();
    results.entry_point_summary = entry_point_summary;
    results.circular_dependencies = circular_dependencies;
}

fn keep_boundary_violations(results: &mut AnalysisResults) {
    let entry_point_summary = results.entry_point_summary.take();
    let boundary_violations = std::mem::take(&mut results.boundary_violations);
    let boundary_coverage_violations = std::mem::take(&mut results.boundary_coverage_violations);
    let boundary_call_violations = std::mem::take(&mut results.boundary_call_violations);
    *results = AnalysisResults::default();
    results.entry_point_summary = entry_point_summary;
    results.boundary_violations = boundary_violations;
    results.boundary_coverage_violations = boundary_coverage_violations;
    results.boundary_call_violations = boundary_call_violations;
}

/// Open the dead-code session of `run`, with the rule settings of
/// `options`.
pub(super) fn load_dead_code_session(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
) -> ProgrammaticResult<AnalysisSession> {
    let dead_code = crate::run::runnable(run, PlannedAnalysis::DeadCode)?;
    let session = crate::run::open_session_adjusted(&dead_code, |config| {
        configure_dead_code(config, options);
    })?;
    Ok(attach_cancellation(session, resolved))
}

/// Resolve the package map before the analysis starts, so a malformed map
/// fails fast. The call context keeps the result for the scope step.
///
/// Only the entry points that apply the change scope call this. Their changed
/// files come from the call's own ref, so the request here matches the one
/// the scope step makes. Trace and decision-surface sessions never read the map.
pub(super) fn resolve_package_map_before_analysis(
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
) -> ProgrammaticResult<()> {
    resolved
        .change_scope(None, session.config(), session.workspaces())
        .map(drop)
}

/// Hand the caller's cancellation token to the engine session.
///
/// Without this the session runs to completion no matter what the API layer
/// checks between its own stages.
pub(super) fn attach_cancellation(
    session: AnalysisSession,
    resolved: &ProgrammaticAnalysisContext,
) -> AnalysisSession {
    match resolved.cancellation() {
        Some(cancellation) => session.with_cancellation(std::sync::Arc::clone(cancellation)),
        None => session,
    }
}

/// The dead-code options of a route that runs the dead-code analysis with
/// the shared options of `analysis` only, such as a trace.
pub(super) fn default_dead_code_options(analysis: &AnalysisOptions) -> DeadCodeOptions {
    DeadCodeOptions {
        finding_ids: Vec::new(),
        analysis: analysis.clone(),
        filters: DeadCodeFilters::default(),
        files: Vec::new(),
        include_entry_exports: false,
        show_cascade: false,
    }
}

/// The rule settings of the dead-code options. The run decides
/// `include_entry_exports` (see [`resolve_dead_code_run`]).
fn configure_dead_code(config: &mut ResolvedConfig, options: &DeadCodeOptions) {
    if options.filters.shared_state {
        config.request_shared_state();
    }
    if options.show_cascade {
        config.show_cascade = true;
    }
    activate_explicit_dead_code_opt_ins(&options.filters, &mut config.rules);
    apply_explicit_type_aware_choice(options, config);
}

/// Write an explicit `type_aware` choice into the resolved config, as the
/// `--type-aware` and `--no-type-aware` flags do. Detection reads
/// `typeAware.enabled` itself: it holds framework class-member rules back for
/// semantic verification, and a syntactic run must credit them instead.
/// A type-aware run turns the opt-in `private-type-leaks` rule on, as the CLI
/// does, unless a filter is active or the config sets the rule.
fn apply_explicit_type_aware_choice(
    options: &DeadCodeOptions,
    config: &mut fallow_config::ResolvedConfig,
) {
    let Some(enabled) = options.analysis.type_aware.enabled else {
        return;
    };
    config.type_aware.enabled = enabled;
    config.apply_type_aware_rule_defaults(options.filters.any_active());
}

fn activate_explicit_dead_code_opt_ins(
    filters: &DeadCodeFilters,
    rules: &mut fallow_config::RulesConfig,
) {
    if filters.absent_component_props
        && rules.absent_component_props == fallow_config::Severity::Off
    {
        rules.absent_component_props = fallow_config::Severity::Warn;
    }
    if filters.constant_parameters && rules.constant_parameters == fallow_config::Severity::Off {
        rules.constant_parameters = fallow_config::Severity::Warn;
    }
    if filters.private_type_leaks && rules.private_type_leaks == fallow_config::Severity::Off {
        rules.private_type_leaks = fallow_config::Severity::Warn;
    }
    if filters.deprecated_exports_in_use
        && rules.deprecated_exports_in_use == fallow_config::Severity::Off
    {
        rules.deprecated_exports_in_use = fallow_config::Severity::Warn;
    }
    if filters.unused_protected_class_members
        && rules.unused_protected_class_members == fallow_config::Severity::Off
    {
        rules.unused_protected_class_members = fallow_config::Severity::Warn;
    }
    if filters.namespace_escapes && rules.namespace_escapes == fallow_config::Severity::Off {
        rules.namespace_escapes = fallow_config::Severity::Warn;
    }
    if filters.test_only_exports && rules.test_only_exports == fallow_config::Severity::Off {
        rules.test_only_exports = fallow_config::Severity::Warn;
    }
    if filters.low_signal_tests && rules.low_signal_tests == fallow_config::Severity::Off {
        rules.low_signal_tests = fallow_config::Severity::Warn;
    }
}

fn apply_dead_code_scope(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    change_scope: Option<&ChangeScope>,
    results: &mut AnalysisResults,
) -> ProgrammaticResult<()> {
    let workspace_roots = workspace_roots_for_session(resolved, session.workspaces())?;
    let files = file_scope(options, session.root());
    fallow_engine::dead_code::apply_scope(
        results,
        &fallow_engine::dead_code::DeadCodeScope {
            workspace_roots: workspace_roots.as_ref(),
            changes: change_scope,
            diff: resolved.diff.as_ref().map(|diff| (diff, session.root())),
            files: files.as_ref(),
        },
        session.config(),
    );
    Ok(())
}

/// The `files` option resolved against the root, or `None` when it is empty.
fn file_scope(options: &DeadCodeOptions, root: &Path) -> Option<FxHashSet<std::path::PathBuf>> {
    if options.files.is_empty() {
        return None;
    }
    Some(
        options
            .files
            .iter()
            .map(|path| {
                if is_absolute_path_any_platform(path) {
                    path.clone()
                } else {
                    root.join(path)
                }
            })
            .collect(),
    )
}

fn apply_dead_code_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !dead_code_filters_active(filters) {
        return;
    }
    apply_dead_code_core_filters(filters, results);
    apply_dead_code_component_filters(filters, results);
    apply_dead_code_graph_filters(filters, results);
    apply_dead_code_policy_filters(filters, results);
    apply_dead_code_catalog_filters(filters, results);
}

fn dead_code_filters_active(filters: &DeadCodeFilters) -> bool {
    filters.shared_state
        || filters.unused_files
        || filters.unused_exports
        || filters.unused_deps
        || filters.unused_types
        || filters.private_type_leaks
        || filters.deprecated_exports_in_use
        || filters.unused_enum_members
        || filters.unused_class_members
        || filters.unused_namespace_members
        || filters.unused_protected_class_members
        || filters.namespace_escapes
        || filters.test_only_exports
        || filters.low_signal_tests
        || filters.unused_store_members
        || filters.unprovided_injects
        || filters.unrendered_components
        || filters.unused_component_props
        || filters.absent_component_props
        || filters.constant_parameters
        || filters.unused_component_emits
        || filters.unused_component_inputs
        || filters.unused_component_outputs
        || filters.unused_svelte_events
        || filters.unused_effect_layers
        || filters.unused_tagged_errors
        || filters.unproduced_catch_tags
        || filters.unused_server_actions
        || filters.unused_load_data_keys
        || filters.unresolved_imports
        || filters.unlisted_deps
        || filters.unlisted_binaries
        || filters.duplicate_exports
        || filters.duplicate_export_aliases
        || filters.circular_deps
        || filters.re_export_cycles
        || filters.package_cycles
        || filters.boundary_violations
        || filters.policy_violations
        || filters.stale_suppressions
        || filters.unused_catalog_entries
        || filters.empty_catalog_groups
        || filters.unresolved_catalog_references
        || filters.unused_dependency_overrides
        || filters.misconfigured_dependency_overrides
}

fn apply_dead_code_core_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !filters.unused_files {
        results.unused_files.clear();
        results.cascade.suppressed_unused_files.clear();
    }
    if !filters.unused_exports {
        results.unused_exports.clear();
    }
    if !filters.unused_types {
        results.unused_types.clear();
    }
    if !filters.private_type_leaks {
        results.private_type_leaks.clear();
    }
    if !filters.deprecated_exports_in_use {
        results.deprecated_exports_in_use.clear();
    }
    if !filters.unused_deps {
        clear_dead_code_dependency_findings(results);
    }
    if !filters.unused_enum_members {
        results.unused_enum_members.clear();
    }
    if !filters.unused_class_members {
        results.unused_class_members.clear();
    }
    if !filters.unused_store_members {
        results.unused_store_members.clear();
    }
    if !filters.unused_namespace_members {
        results.unused_namespace_members.clear();
    }
    if !filters.unused_protected_class_members {
        results.unused_protected_class_members.clear();
    }
    if !filters.namespace_escapes {
        results.namespace_escapes.clear();
    }
    if !filters.test_only_exports {
        results.test_only_exports.clear();
    }
    if !filters.low_signal_tests {
        results.low_signal_tests.clear();
    }
    if !filters.unlisted_deps {
        results.unlisted_dependencies.clear();
    }
    if !filters.unlisted_binaries {
        results.unlisted_binaries.clear();
    }
}

fn clear_dead_code_dependency_findings(results: &mut AnalysisResults) {
    results.unused_dependencies.clear();
    results.unused_dev_dependencies.clear();
    results.unused_optional_dependencies.clear();
    results.type_only_dependencies.clear();
    results.test_only_dependencies.clear();
    results.dev_dependencies_in_production.clear();
}

fn apply_dead_code_component_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !filters.unprovided_injects {
        results.unprovided_injects.clear();
    }
    if !filters.unrendered_components {
        results.unrendered_components.clear();
    }
    if !filters.absent_component_props {
        results.absent_component_props.clear();
    }
    if !filters.constant_parameters {
        results.constant_parameters.clear();
    }
    if !filters.unused_component_props {
        results.unused_component_props.clear();
    }
    if !filters.unused_component_emits {
        results.unused_component_emits.clear();
    }
    if !filters.unused_component_inputs {
        results.unused_component_inputs.clear();
    }
    if !filters.unused_component_outputs {
        results.unused_component_outputs.clear();
    }
    if !filters.unused_svelte_events {
        results.unused_svelte_events.clear();
    }
    if !filters.unused_effect_layers {
        results.unused_effect_layers.clear();
    }
    if !filters.unused_tagged_errors {
        results.unused_tagged_errors.clear();
    }
    if !filters.unproduced_catch_tags {
        results.unproduced_catch_tags.clear();
    }
    if !filters.unused_server_actions {
        results.unused_server_actions.clear();
    }
    if !filters.unused_load_data_keys {
        results.unused_load_data_keys.clear();
    }
    if !filters.unresolved_imports {
        results.unresolved_imports.clear();
    }
}

fn apply_dead_code_graph_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !filters.duplicate_exports {
        results.duplicate_exports.clear();
    }
    if !filters.duplicate_export_aliases {
        results.duplicate_export_aliases.clear();
    }
    if !filters.circular_deps {
        results.circular_dependencies.clear();
    }
    if !filters.re_export_cycles {
        results.re_export_cycles.clear();
    }
    if !filters.package_cycles {
        results.package_cycles.clear();
    }
    if !filters.boundary_violations {
        results.boundary_violations.clear();
        results.boundary_coverage_violations.clear();
        results.boundary_call_violations.clear();
    }
}

fn apply_dead_code_policy_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !filters.policy_violations {
        results.policy_violations.clear();
    }
    if !filters.stale_suppressions {
        results.stale_suppressions.clear();
        results.suppressed_semantic_groups.clear();
    }
}

fn apply_dead_code_catalog_filters(filters: &DeadCodeFilters, results: &mut AnalysisResults) {
    if !filters.unused_catalog_entries {
        results.unused_catalog_entries.clear();
    }
    if !filters.empty_catalog_groups {
        results.empty_catalog_groups.clear();
    }
    if !filters.unresolved_catalog_references {
        results.unresolved_catalog_references.clear();
    }
    if !filters.unused_dependency_overrides {
        results.unused_dependency_overrides.clear();
    }
    if !filters.misconfigured_dependency_overrides {
        results.misconfigured_dependency_overrides.clear();
    }
}
