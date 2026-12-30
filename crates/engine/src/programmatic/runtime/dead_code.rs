#[path = "dead_code_pipeline.rs"]
mod pipeline;
pub use pipeline::{DeadCodeEvidence, DeadCodeHost, DeadCodePipeline};

use crate::resolved_run::SessionAdjustmentsFlags;
use fallow_output::DeadCodeNextStepsInputFlags;
use std::path::Path;
use std::time::Instant;

use crate::{dead_code::DeadCodeAnalysisArtifacts, session::AnalysisSession};
use fallow_config::PlannedAnalysis;
use fallow_output::{
    CheckEnvelope, CheckOutputInput, DeadCodeNextStepsInput, architecture_meta, build_check_output,
    build_dead_code_next_steps, check_meta,
};
use fallow_types::path_util::is_absolute_path_any_platform;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use crate::programmatic::AnalysisOptions;
use crate::programmatic::analysis_context::{
    ComparedDeadCode, ProgrammaticAnalysisContext, changed_files_for_run,
    resolve_programmatic_analysis_context, workspace_roots_for_session,
};
use crate::programmatic::next_steps::{
    audit_changed_applicable, default_workspace_ref_for_workspaces, setup_pointer_applicable,
    suggestions_enabled,
};
use crate::programmatic::run::{
    self, ProgrammaticEntry, ResolvedRun, RouteSettings, resolve_route_run,
};
use crate::programmatic::{ArchitectureOptions, DeadCodeOptions};
use fallow_output::ProgrammaticError;
use fallow_output::runtime_output::{
    ArchitectureProgrammaticOutput, BoundaryViolationsProgrammaticOutput,
    CircularDependenciesProgrammaticOutput, DeadCodeProgrammaticOutput,
};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{Rule, RuleSet};

use super::ProgrammaticResult;
use super::dead_code_baseline::{
    LoadedDeadCodeBaseline, apply_run_dead_code_baseline, reports_baseline_category,
};

pub(super) struct DeadCodeProgrammaticRunWithArtifacts {
    pub output: DeadCodeProgrammaticOutput,
    pub artifacts: DeadCodeAnalysisArtifacts,
}

/// Shared execution inputs for session-backed dead-code runs.
#[derive(Clone, Copy)]
pub(super) struct SessionDeadCodeRun<'a> {
    pub changed_files: Option<&'a FxHashSet<std::path::PathBuf>>,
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
/// [`crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED`].
pub fn run_dead_code<R: DeadCodeRequest>(request: R) -> R::Output {
    request.execute()
}

/// The result depends on whether the caller needs a report or reusable artifacts.
pub trait DeadCodeRequest {
    /// The report or artifacts requested by the caller.
    type Output;
    /// Run the analysis with the supplied inputs.
    fn execute(self) -> Self::Output;
}

impl DeadCodeRequest for &DeadCodeOptions {
    type Output = ProgrammaticResult<DeadCodeProgrammaticOutput>;

    fn execute(self) -> Self::Output {
        run_typed_dead_code(self)
    }
}

/// A duplication pass that uses the parse of the dead-code pass.
pub trait DuplicationOnSharedParse: Sync {
    /// The store that the parse gives the duplication tokens to.
    fn tokens(&self) -> &crate::duplication::SharedParseTokens;
    /// Run the duplication pass. The dead-code pass calls this at most once,
    /// after its parse, on a helper thread beside its module graph and its
    /// detectors.
    fn run(&self);
}

/// Artifacts needed after a session pass.
pub enum DeadCodeRetention<'a> {
    /// Keep findings only.
    Findings,
    /// Retain the graph without trace data for source edits.
    Graph,
    /// Keep the graph and trace evidence.
    Trace,
    /// Keep the discovery for a subsequent duplication pass.
    Files {
        /// Also retain the graph and trace evidence.
        trace: bool,
    },
    /// Share parsed modules with health and optional duplication or audit passes.
    Health {
        /// Collect duplication tokens during parsing.
        duplication: Option<&'a dyn DuplicationOnSharedParse>,
        /// Capture reusable state for the base pass.
        delta: Option<&'a crate::audit_delta::AuditDeadCodeDeltaSlot>,
    },
}

impl DeadCodeRetention<'_> {
    /// Keep the graph only if the caller needs trace evidence.
    #[must_use]
    pub const fn findings(trace: bool) -> Self {
        if trace { Self::Trace } else { Self::Findings }
    }
}

/// A dead-code request on a resolved session.
pub struct SessionDeadCode<'a> {
    /// The caller owns discovery and cancellation.
    pub session: &'a AnalysisSession,
    /// Select only the artifacts the caller consumes.
    pub retention: DeadCodeRetention<'a>,
}

impl<'a> SessionDeadCode<'a> {
    /// Run only the detectors.
    #[must_use]
    pub const fn findings(session: &'a AnalysisSession) -> Self {
        Self {
            session,
            retention: DeadCodeRetention::Findings,
        }
    }

    /// Retain the graph and modules for health or coverage.
    #[must_use]
    pub const fn health(session: &'a AnalysisSession) -> Self {
        Self {
            session,
            retention: DeadCodeRetention::Health {
                duplication: None,
                delta: None,
            },
        }
    }
}

impl DeadCodeRequest for SessionDeadCode<'_> {
    type Output = crate::EngineResult<crate::dead_code::SharedDeadCodeAnalysisArtifacts>;

    fn execute(self) -> Self::Output {
        let session = self.session;
        match self.retention {
            DeadCodeRetention::Findings => {
                session.analyze_dead_code_with_shared_artifacts(false, false)
            }
            DeadCodeRetention::Graph => session.analyze_dead_code_with_reuse_artifacts(
                false,
                crate::session_graph::GraphChoice::GraphOnly,
                false,
            ),
            DeadCodeRetention::Trace => {
                session.analyze_dead_code_with_shared_artifacts(false, true)
            }
            DeadCodeRetention::Files { trace } => {
                session.analyze_dead_code_with_reuse_artifacts(false, trace, true)
            }
            DeadCodeRetention::Health { duplication, delta } => {
                let result = match (duplication, delta) {
                    (Some(duplication), Some(slot)) => session
                        .analyze_dead_code_sharing_parse_capturing_delta(
                            true,
                            true,
                            duplication.tokens(),
                            slot,
                            &|| duplication.run(),
                        ),
                    (Some(duplication), None) => session.analyze_dead_code_sharing_parse(
                        true,
                        true,
                        duplication.tokens(),
                        &|| {
                            duplication.run();
                        },
                    ),
                    (None, Some(slot)) => session
                        .analyze_dead_code_with_shared_artifacts_capturing_delta(true, true, slot),
                    (None, None) => session.analyze_dead_code_with_shared_artifacts(true, true),
                };
                if delta.is_some() {
                    session.clear_parsed_cache();
                }
                result
            }
        }
    }
}

fn run_typed_dead_code(
    options: &DeadCodeOptions,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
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
        let (run, effective) = resolve_check(options, &resolved)?;
        let options = effective.as_ref();
        load_dead_code_baseline(&resolved, &run, baseline)?;
        let mut output = run_dead_code_in_context(options, &resolved, &run)?;
        super::gates::grouping::group_check(
            &mut output,
            options.analysis.gates.group_by,
            run::runnable(&run, PlannedAnalysis::DeadCode)?.config(),
        )?;
        Ok(output)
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
                duplication: false,
            },
            explicit_dead_code: baseline,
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

fn resolve_check<'a>(
    options: &'a DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
) -> ProgrammaticResult<(ResolvedRun, std::borrow::Cow<'a, DeadCodeOptions>)> {
    if super::type_aware_config::resolves_refinement(&options.analysis) {
        let run = resolve_dead_code_run(options, &ProgrammaticEntry::DeadCode)?;
        let mut effective = options.clone();
        super::type_aware_config::resolve_for_host(&mut effective.analysis, &run)?;
        return Ok((run, std::borrow::Cow::Owned(effective)));
    }
    let run = super::type_aware_config::resolve_run_refusing_type_aware(
        &options.analysis,
        super::type_aware_config::TypeAwareCommand::Analysis,
        super::type_aware_config::ConfigLocation::of(resolved),
        || resolve_dead_code_run(options, &ProgrammaticEntry::DeadCode),
    )?;
    Ok((run, std::borrow::Cow::Borrowed(options)))
}

/// Run dead-code analysis for an audit side in a context and run that the
/// caller resolved, preserving `changed_files`.
pub(super) fn run_dead_code_for_audit_in_context(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    changed_files: Option<&FxHashSet<std::path::PathBuf>>,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    resolved.install(|| {
        let start = Instant::now();
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let session = load_dead_code_session(options, resolved, run)?;
        resolve_package_map_before_analysis(resolved, &session)?;
        run_dead_code_with_session(
            options,
            resolved,
            &session,
            changed_files,
            ResultFamily::All,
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
        let architecture = if run.command() == fallow_config::CommandKind::DeadCode
            && !matches!(options.selection, Selection::Only(_))
        {
            super::gates::ArchitectureSelection::Exclude
        } else {
            super::gates::ArchitectureSelection::All
        };
        let (mut results, finished) =
            analyze_dead_code_results(options, resolved, &session, finding_ids, architecture)?;
        let FinishedDeadCode {
            type_aware_meta,
            sidecar_missing,
            finding_id_trace,
            change_reason,
            package_baselines,
            baseline,
            health_results: _,
        } = finished;
        let finding_id_query = finding_id_trace.map(|trace| {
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
                sidecar_missing,
                package_baselines,
                baseline,
            },
            start,
            CheckEnvelope::DeadCode,
        );
        output.output.finding_id_query = finding_id_query;
        if matches!(
            run.command(),
            fallow_config::CommandKind::DeadCode | fallow_config::CommandKind::Combined
        ) {
            let scope = match architecture {
                super::gates::ArchitectureSelection::All => options.analysis.gates.architecture,
                _ => architecture,
            };
            apply_run_regression(&mut output, options, resolved, &session, scope)?;
        }
        Ok(output)
    })
}

/// Compare with the effective rules of this session, including explicit opt-ins.
pub(super) fn apply_run_regression(
    output: &mut DeadCodeProgrammaticOutput,
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    architecture: super::gates::ArchitectureSelection,
) -> ProgrammaticResult<()> {
    let Some(request) = &options.analysis.gates.fail_on_regression else {
        return Ok(());
    };
    let scope = super::gates::CountScope::new(
        session.config(),
        options.selection,
        architecture,
        output.output.baseline.is_some(),
    );
    super::gates::apply_regression(
        output,
        request,
        resolved,
        &scope,
        &options.files,
        options.analysis.gates.report_only,
    )
}

/// Validate `finding_ids`. A malformed id is an error, so a typo never reads
/// as "the finding is gone".
fn parse_finding_ids(
    options: &DeadCodeOptions,
) -> ProgrammaticResult<Option<crate::dead_code::FindingIdFilter>> {
    if options.selection.explicit().contains(Rule::SharedState) {
        reject_finding_ids(options)?;
    }
    crate::dead_code::FindingIdFilter::parse(&options.finding_ids).map_err(|message| {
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
            match options.selection {
                Selection::Default => false,
                Selection::Only(_) => true,
                Selection::AllExcept(skipped) => !skipped.is_empty(),
            } || family.narrows(),
            ScopeReason::RuleFilter,
        )
        .insert_if(session.config().production(), ScopeReason::Production)
        .insert_if(
            session.config().include_entry_exports(),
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
    err: &crate::EngineError,
    failure_message: &str,
    failure_code: &'static str,
    context: &'static str,
) -> ProgrammaticError {
    if err.is_cancelled() {
        return crate::programmatic::analysis_context::cancelled_error_message(err.message())
            .with_context(context);
    }
    let code = err.code().unwrap_or(failure_code);
    ProgrammaticError::new(format!("{failure_message}: {err}"), 2)
        .with_code(code)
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
/// Only architecture rules can produce findings or rule-off diagnostics.
/// The output is the dead-code envelope with the `architecture`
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
        let mut output = run_dead_code_with_changed_files(
            &dead_code,
            &resolved,
            &session,
            SessionRun {
                changed_files: None,
                start,
                envelope: CheckEnvelope::Architecture,
            },
            ResultFamily::All,
        )?;
        apply_run_regression(
            &mut output,
            &dead_code,
            &resolved,
            &session,
            super::gates::ArchitectureSelection::Only,
        )?;
        output.output.workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
            std::mem::take(&mut output.output.workspace_diagnostics),
            crate::requested_rule_off::requested_rule_off_diagnostics(
                session.config(),
                options
                    .selection
                    .explicit()
                    .intersection(dead_code.selection.explicit()),
                fallow_types::rules::RuleSet::empty(),
                true,
            ),
        );
        super::gates::grouping::group_check(
            &mut output,
            options.analysis.gates.group_by,
            session.config(),
        )?;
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
    let (run, effective) = resolve_check(options, resolved)?;
    let options = effective.as_ref();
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
    run_dead_code_with_changed_files(
        options,
        resolved,
        session,
        SessionRun {
            changed_files,
            start,
            envelope: CheckEnvelope::DeadCode,
        },
        family,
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
}

fn run_dead_code_with_changed_files(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    run: SessionRun<'_>,
    family: ResultFamily,
) -> ProgrammaticResult<DeadCodeProgrammaticOutput> {
    let SessionRun {
        changed_files,
        start,
        envelope,
    } = run;
    resolved.ensure_not_cancelled("dead-code analysis")?;
    let (analysis, finished) = run_session_report(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files,
            architecture: super::gates::ArchitectureSelection::All,
            finding_ids: None,
            retain_for_health: false,
        },
        DeadCodeRetention::Findings,
        family,
    )?;
    Ok(build_dead_code_programmatic_output(
        options,
        resolved,
        session,
        finished.into_report(analysis.results),
        start,
        envelope,
    ))
}

/// The reported dead-code findings of one session run and what the reporting
/// tail learned about them.
fn analyze_dead_code_results(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    finding_ids: Option<crate::dead_code::FindingIdFilter>,
    architecture: super::gates::ArchitectureSelection,
) -> ProgrammaticResult<(AnalysisResults, FinishedDeadCode)> {
    resolved.ensure_not_cancelled("dead-code analysis")?;
    let inputs = DeadCodeReportInputs {
        options,
        resolved,
        session,
        changed_files: None,
        finding_ids,
        architecture,
        retain_for_health: false,
    };
    let (analysis, finished) =
        run_session_report(inputs, DeadCodeRetention::Findings, ResultFamily::All)?;
    Ok((analysis.results, finished))
}

fn run_session_report(
    inputs: DeadCodeReportInputs<'_>,
    retention: DeadCodeRetention<'_>,
    family: ResultFamily,
) -> ProgrammaticResult<(
    crate::dead_code::SharedDeadCodeAnalysisArtifacts,
    FinishedDeadCode,
)> {
    let request = SessionDeadCode {
        session: inputs.session,
        retention,
    };
    run_report(inputs, family, |pipeline, host| {
        pipeline.run_session(request, host, family)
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
    let (artifacts, finished) = run_session_report(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files: run.changed_files,
            architecture: super::gates::ArchitectureSelection::All,
            finding_ids: None,
            retain_for_health: true,
        },
        DeadCodeRetention::Health {
            duplication: None,
            delta: None,
        },
        family,
    )?;

    Ok(build_dead_code_run_with_artifacts(
        options,
        resolved,
        session,
        artifacts.into_owned(),
        finished,
        run.start,
    ))
}

pub(super) fn run_dead_code_from_artifacts(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    mut artifacts: DeadCodeAnalysisArtifacts,
    run: SessionDeadCodeRun<'_>,
) -> ProgrammaticResult<DeadCodeProgrammaticRunWithArtifacts> {
    let finished = finish_dead_code_results(
        DeadCodeReportInputs {
            options,
            resolved,
            session,
            changed_files: run.changed_files,
            architecture: super::gates::ArchitectureSelection::All,
            finding_ids: None,
            retain_for_health: true,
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
    architecture: super::gates::ArchitectureSelection,
    /// The requested finding ids, when the caller asked for some. The trace
    /// starts on the full result set, before the scope.
    finding_ids: Option<crate::dead_code::FindingIdFilter>,
    /// Keep pre-filter findings for the health section of a combined run.
    retain_for_health: bool,
}

/// What the reporting tail learned about one run.
struct FinishedDeadCode {
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    sidecar_missing: bool,
    finding_id_trace: Option<crate::dead_code::FindingIdTrace>,
    /// The change channel that narrowed the run.
    change_reason: Option<fallow_output::ScopeReason>,
    /// The package baselines that narrowed the run.
    package_baselines: Vec<fallow_output::PackageBaselineStatus>,
    /// The dead-code baseline that hid findings of the run.
    baseline: Option<LoadedDeadCodeBaseline>,
    /// Pre-filter findings for the health section.
    health_results: Option<AnalysisResults>,
}

impl FinishedDeadCode {
    fn into_report(self, results: AnalysisResults) -> DeadCodeReport {
        DeadCodeReport {
            results,
            type_aware_meta: self.type_aware_meta,
            sidecar_missing: self.sidecar_missing,
            package_baselines: self.package_baselines,
            baseline: self.baseline,
        }
    }
}

/// The findings of one run and the envelope facts that travel with them.
struct DeadCodeReport {
    results: AnalysisResults,
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    sidecar_missing: bool,
    package_baselines: Vec<fallow_output::PackageBaselineStatus>,
    baseline: Option<LoadedDeadCodeBaseline>,
}

/// A shared project pass already ran the detectors. Reuse its results.
fn finish_dead_code_results(
    inputs: DeadCodeReportInputs<'_>,
    results: &mut AnalysisResults,
    family: ResultFamily,
) -> ProgrammaticResult<FinishedDeadCode> {
    let ((), finished) = run_report(inputs, family, |pipeline, host| {
        pipeline
            .run_family(results, None, host, family)
            .map(|evidence| ((), evidence))
    })?;
    Ok(finished)
}

fn run_report<T>(
    inputs: DeadCodeReportInputs<'_>,
    family: ResultFamily,
    execute: impl FnOnce(
        DeadCodePipeline<'_>,
        &mut ReportHost<'_>,
    ) -> ProgrammaticResult<(T, DeadCodeEvidence)>,
) -> ProgrammaticResult<(T, FinishedDeadCode)> {
    let DeadCodeReportInputs {
        options,
        resolved,
        session,
        changed_files,
        finding_ids,
        architecture,
        retain_for_health,
    } = inputs;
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
    let workspace_roots = workspace_roots_for_session(resolved, session)?;
    let files = file_scope(options, session.root());
    let mut host = ReportHost {
        options,
        resolved,
        session,
        family,
        change_reason: change_scope.scope_reason(),
        type_aware_meta: None,
        sidecar_missing: false,
        baseline: None,
        compared: ComparedDeadCode::default(),
    };
    let pipeline = DeadCodePipeline {
        scope: crate::dead_code::DeadCodeScope {
            workspace_roots: workspace_roots.as_ref(),
            changes: Some(&change_scope),
            diff: resolved.diff.as_ref().map(|diff| (diff, session.root())),
            files: files.as_ref(),
        },
        selection: &options.selection,
        architecture,
        finding_ids,
        strict: options.analysis.gates.fail_on_findings,
        retain_for_health,
    };
    let (output, evidence) = execute(pipeline, &mut host)?;
    if host.compares_with_base() {
        // A health section can run a second pass, which is not the report.
        let _ = resolved.compared_dead_code.set(ComparedDeadCode {
            other_workspace_moves: evidence.other_workspace_moves,
            ..host.compared
        });
    }
    Ok((
        output,
        FinishedDeadCode {
            type_aware_meta: host.type_aware_meta,
            sidecar_missing: host.sidecar_missing,
            finding_id_trace: evidence.finding_id_trace,
            change_reason: host.change_reason,
            package_baselines: change_scope.package_baselines(),
            baseline: host.baseline,
            health_results: evidence.health_results,
        },
    ))
}

struct ReportHost<'a> {
    options: &'a DeadCodeOptions,
    resolved: &'a ProgrammaticAnalysisContext,
    session: &'a AnalysisSession,
    family: ResultFamily,
    change_reason: Option<fallow_output::ScopeReason>,
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    sidecar_missing: bool,
    baseline: Option<LoadedDeadCodeBaseline>,
    compared: ComparedDeadCode,
}

impl ReportHost<'_> {
    fn compares_with_base(&self) -> bool {
        self.resolved.change_scope_owner
            == crate::change_scope::ChangeScopeOwner::CallerComparingWithBase
    }

    fn apply_baseline(&mut self, results: &mut AnalysisResults) -> ProgrammaticResult<()> {
        self.baseline = apply_run_dead_code_baseline(
            results,
            self.resolved,
            self.session,
            |category| {
                self.family.reports_baseline_category(category)
                    && reports_baseline_category(&self.options.selection, category)
            },
            run_scope_reasons(
                self.options,
                self.resolved,
                self.session,
                self.change_reason,
                self.family,
            ),
            self.type_aware_meta.as_ref(),
        )?;
        Ok(())
    }
}

impl DeadCodeHost for ReportHost<'_> {
    type Error = ProgrammaticError;

    fn config(&self) -> &fallow_config::ResolvedConfig {
        self.session.config()
    }

    fn analysis_error(&self, error: &crate::EngineError) -> ProgrammaticError {
        map_engine_error(
            error,
            "dead-code analysis failed",
            "FALLOW_DEAD_CODE_FAILED",
            "dead-code",
        )
    }

    fn needs_refinement(&self) -> bool {
        self.options.analysis.type_aware.requested()
    }

    fn selected(&mut self, results: &AnalysisResults) {
        if self.compares_with_base() && self.needs_refinement() {
            self.compared.syntactic_keys = Some(crate::audit::audit_keys::dead_code_keys(
                results,
                self.session.root(),
            ));
        }
    }

    fn refine(
        &mut self,
        results: &mut AnalysisResults,
        _graph: Option<&crate::module_graph::RetainedModuleGraph>,
    ) -> ProgrammaticResult<bool> {
        (self.type_aware_meta, self.sidecar_missing) = refine_results(
            &self.options.analysis,
            &self.options.selection,
            self.session,
            results,
        )?;
        Ok(self.type_aware_meta.is_some())
    }

    fn baseline(&mut self, results: &mut AnalysisResults) -> ProgrammaticResult<()> {
        let applies = self
            .resolved
            .baseline(crate::baseline::BaselineKind::DeadCode)
            .is_some();
        if !applies || !self.compares_with_base() {
            return self.apply_baseline(results);
        }
        let root = self.session.root();
        let (applied, hidden) =
            crate::audit::audit_keys::hiding_compared_findings(results, root, |results| {
                self.apply_baseline(results)
            });
        self.compared.hidden = Some(hidden);
        applied
    }
}

fn refine_results(
    analysis: &AnalysisOptions,
    filters: &Selection<RuleSet>,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
) -> ProgrammaticResult<(Option<fallow_types::envelope::TypeAwareMeta>, bool)> {
    let options = &analysis.type_aware;
    let refine = analysis.semantic_refinement.ok_or_else(|| {
        ProgrammaticError::new("Type-aware analysis requires a semantic companion", 2)
            .with_code(run::TYPE_AWARE_CONFIG_UNSUPPORTED)
            .with_context("analysis.typeAware")
    })?;
    // Evaluate completeness on the retained report so callers get the findings and the verdict.
    let mut request = options.clone();
    request.require = fallow_config::TypeAwareRequire::BestEffort;
    let outcome = refine(&request, filters, session, results);
    let (meta, missing) = match outcome {
        Ok(meta) => (
            meta.map(|mut meta| {
                meta.required_completeness = Some(options.require.into());
                meta
            }),
            false,
        ),
        Err(error) => {
            let missing = error.code.as_deref() == Some(super::gates::semantic::SIDECAR_NOT_FOUND);
            let meta =
                super::gates::semantic::degrade(error, session.root(), options.require, missing)?;
            (Some(meta), missing)
        }
    };
    Ok((meta, missing))
}

fn build_dead_code_run_with_artifacts(
    options: &DeadCodeOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    mut artifacts: DeadCodeAnalysisArtifacts,
    mut finished: FinishedDeadCode,
    start: Instant,
) -> DeadCodeProgrammaticRunWithArtifacts {
    let report_results = match finished.health_results.take() {
        Some(health_results) => std::mem::replace(&mut artifacts.results, health_results),
        None => artifacts.results.clone(),
    };
    let output = build_dead_code_programmatic_output(
        options,
        resolved,
        session,
        finished.into_report(report_results),
        start,
        CheckEnvelope::DeadCode,
    );
    DeadCodeProgrammaticRunWithArtifacts { output, artifacts }
}

fn baseline_recheck<'a>(
    loaded: Option<&'a LoadedDeadCodeBaseline>,
    command: &'a str,
    ambient_diff: bool,
) -> Option<fallow_output::BaselineRecheckInput<'a>> {
    let loaded = loaded?;
    let scope_reasons = loaded.staleness.scope_reasons;
    if scope_reasons.contains(fallow_output::ScopeReason::Diff) && ambient_diff {
        return None;
    }
    Some(fallow_output::BaselineRecheckInput {
        command,
        path: &loaded.path,
        baseline_entries: loaded.staleness.baseline_entries,
        scope_reasons,
        saved_mode: loaded.saved_mode,
    })
}

fn report_meta(
    explain: bool,
    envelope: CheckEnvelope,
    type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
) -> Option<fallow_types::envelope::Meta> {
    let mut meta = explain.then(|| match envelope {
        CheckEnvelope::DeadCode => check_meta(),
        CheckEnvelope::Architecture => architecture_meta(),
    });
    if let Some(type_aware) = type_aware_meta {
        if let Some(meta) = meta.as_mut() {
            fallow_output::add_type_aware_explanations(meta);
        }
        meta.get_or_insert_with(Default::default).type_aware = Some(type_aware);
    }
    meta
}

/// The requested rules that the config turned off for every analyzed file.
fn dead_code_rule_off_diagnostics(
    session: &AnalysisSession,
    requested: RuleSet,
    reports_dependencies: bool,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    use crate::requested_rule_off as notes;
    let config = session.config();
    let run_by_overrides = notes::requested_rules_run_by_overrides(
        config,
        session.files(),
        requested,
        fallow_types::rules::RuleSurface::DeadCode,
    );
    notes::requested_rule_off_diagnostics(config, requested, run_by_overrides, reports_dependencies)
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
        mut results,
        type_aware_meta,
        sidecar_missing,
        package_baselines,
        baseline,
    } = report;
    options.analysis.gates.architecture.apply(&mut results);
    let mut config = std::borrow::Cow::Borrowed(session.config());
    if sidecar_missing {
        config.to_mut().cap_semantic_refinable_rules();
        crate::dead_code::apply_rule_severities(&mut results, &config);
    }
    let root = session.root();
    let next_steps = build_dead_code_next_steps(DeadCodeNextStepsInput {
        flags: fallow_types::flag_set!(DeadCodeNextStepsInputFlags {
            SUGGESTIONS_ENABLED: suggestions_enabled(),
            OFFER_SETUP: setup_pointer_applicable(root),
            AUDIT_CHANGED: audit_changed_applicable(root),
            HAS_EXTERNAL_PLUGINS: !fallow_config::discover_external_plugins(
                config.config_base(),
                &[]
            )
            .is_empty(),
        }),
        results: &results,
        root,
        impact_digest: None,
        workspace_ref: default_workspace_ref_for_workspaces(root, session.workspaces()).as_deref(),
        baseline_recheck: baseline_recheck(
            baseline.as_ref(),
            envelope.command(),
            options.analysis.ambient_diff_file.is_some(),
        ),
        command: envelope.command(),
    });
    let config_fixable =
        fallow_config::is_config_fixable(&resolved.root, resolved.config_path.as_ref());
    let meta = report_meta(options.analysis.explain, envelope, type_aware_meta);
    // A `files` run drops dependency findings, like a filter without the
    // dependency rules. The CLI applies the same rule.
    let reports_dependencies =
        options.selection.selected().reports_dependency_findings() && options.files.is_empty();
    // The filters of an architecture run hold no request: no selector sets
    // every filter. `run_architecture` adds the entries of its own selectors.
    let requested_rules = match envelope {
        CheckEnvelope::DeadCode => options.selection.explicit(),
        CheckEnvelope::Architecture => RuleSet::empty(),
    };
    let less_complete = baseline.as_ref().is_some_and(|loaded| loaded.less_complete);
    let (baseline_staleness, install_state) = baseline.map_or((None, None), |baseline| {
        (Some(baseline.staleness), baseline.install_state)
    });
    let mut workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
        session.current_workspace_diagnostics(),
        crate::dead_code::config_pattern_diagnostics(session.config(), reports_dependencies)
            .into_iter()
            .chain(dead_code_rule_off_diagnostics(
                session,
                requested_rules,
                reports_dependencies,
            ))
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
    output.gate_outcomes = check_gates(options, &config, &output, baseline_staleness.as_ref());
    output.production = config.production();
    output.request_outcomes = resolved.request_outcomes();
    output.package_baselines = package_baselines;
    output.baseline = baseline_staleness.map(|staleness| fallow_types::envelope::BaselineMatch {
        entries: staleness.baseline_entries,
        matched: staleness.matched_entries,
    });
    output.baseline_staleness = baseline_staleness;
    let enforce = options.analysis.gates.fail_on_stale_baseline;
    let exit_code = if enforce && less_complete {
        2
    } else {
        super::gates::status_with_baseline(
            output.gate_outcomes.as_ref(),
            baseline_staleness.as_ref(),
            enforce,
        )
    };
    DeadCodeProgrammaticOutput {
        grouping: None,
        exit_code,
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

    /// True when the family drops findings, like a rule filter.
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
    let dead_code = run::runnable(run, PlannedAnalysis::DeadCode)?;
    let config = dead_code.config();
    let mut rules = config.rules.clone();
    rules.activate_explicit_opt_ins(options.selection.explicit());
    // Only an explicit choice changes how detection credits framework members.
    let type_aware =
        options
            .analysis
            .type_aware
            .enabled
            .map(|enabled| fallow_config::TypeAwareConfig {
                enabled,
                ..config.type_aware.clone()
            });
    let session = dead_code.open_session_adjusted(run::SessionAdjustments {
        rules: Some(rules),
        flags: fallow_types::flag_set!(SessionAdjustmentsFlags {
            SHARED_STATE: options.selection.explicit().contains(Rule::SharedState),
            SHOW_CASCADE: options.show_cascade,
            APPLY_TYPE_AWARE_DEFAULTS: !matches!(options.selection, Selection::Only(_)),
        }),
        type_aware,
        ..Default::default()
    });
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
        selection: Selection::Default,
        files: Vec::new(),
        include_entry_exports: false,
        show_cascade: false,
    }
}

/// The files named by the caller, resolved against the project root.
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

/// Bring the totals, the gates and the exit code of a finished run in line
/// with its findings, after an audit removed findings from it. `options` are
/// the options of that run. The next steps are for the caller to set.
pub(super) fn recount_narrowed_findings(
    options: &DeadCodeOptions,
    config: &fallow_config::ResolvedConfig,
    run: &mut DeadCodeProgrammaticOutput,
) {
    let output = &mut run.output;
    output.total_findings = output.results.total_findings();
    output.summary = fallow_output::build_check_summary(&output.results);
    if let Some(meta) = output.meta.as_mut() {
        fallow_output::retain_reported_rules(meta, [&output.results]);
    }
    output.gate_outcomes = check_gates(options, config, output, output.baseline_staleness.as_ref());
    let enforce = options.analysis.gates.fail_on_stale_baseline;
    // Status 2 of an enforced baseline does not depend on the findings.
    if !(enforce && run.exit_code == 2) {
        run.exit_code = super::gates::status_with_baseline(
            output.gate_outcomes.as_ref(),
            output.baseline_staleness.as_ref(),
            enforce,
        );
    }
}

fn check_gates(
    options: &DeadCodeOptions,
    config: &fallow_config::ResolvedConfig,
    output: &fallow_output::CheckOutput,
    baseline_staleness: Option<&fallow_output::BaselineStaleness>,
) -> Option<fallow_output::GateOutcomes> {
    let root = &config.root;
    let settings = &options.analysis.gates;
    let strict = settings
        .fail_on_findings
        .then(|| crate::error_severity::strict_rules(config));
    let errors = crate::error_severity::count_error_severity_findings(
        &output.results,
        strict.as_ref().unwrap_or(&config.rules),
        Some(config),
        settings.fail_on_findings,
    );
    let meta = output
        .meta
        .as_ref()
        .and_then(|meta| meta.type_aware.as_ref());
    let parse_error = config.fail_on_parse_error().then(|| {
        let files = super::gates::parse_degraded_files(root, &output.workspace_diagnostics);
        fallow_output::GateOutcome::with_files(
            fallow_output::exit_code::status_of(!files.is_empty()),
            true,
            files,
        )
    });
    super::gates::check_gate_outcomes(
        &super::gates::CheckGateInputs {
            error_findings: errors,
            regression: None,
            baseline_staleness,
            fail_on_stale_baseline: settings.fail_on_stale_baseline,
            type_aware_require: options.analysis.type_aware.require,
            type_aware_meta: meta,
            type_aware_sidecar_missing: config
                .runtime
                .contains(fallow_config::ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED),
            parse_error,
        },
        None,
        settings.report_only,
    )
    .map(|gates| super::gates::apply_findings_gate(gates, settings.findings_gate))
}
