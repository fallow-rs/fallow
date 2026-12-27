use crate::duplication::EngineCloneMetadata;
use crate::programmatic::{ArchitectureSelection, CombinedFlags};
use fallow_output::CombinedNextStepsInputFlags;
use std::{path::PathBuf, time::Instant};

use crate::{
    dead_code::DeadCodeAnalysisArtifacts,
    project_analysis::{ProjectAnalysisArtifactOptions, ProjectAnalysisArtifacts},
    session::AnalysisSession,
};
use fallow_config::{PlannedAnalysis, WorkspaceInfo};
use fallow_output::{
    CombinedNextStepsInput, SkipReasonName, SkippedAnalysis, SkippedAnalysisName,
    build_combined_next_steps,
};
use rustc_hash::FxHashSet;

use crate::programmatic::AnalysisOptions;
use crate::programmatic::analysis_context::{
    changed_files_for_run, resolve_programmatic_analysis_context,
};
use crate::programmatic::next_steps::{
    audit_changed_applicable, default_workspace_ref, default_workspace_ref_for_workspaces,
    setup_pointer_applicable, suggestions_enabled,
};
use crate::programmatic::run::{
    self, AnalysisSlot, ProgrammaticEntry, ResolveError, ResolvedRun, RouteSettings,
    resolve_route_run_raw,
};
use crate::programmatic::{
    CombinedOptions, ComplexityOptions, DeadCodeOptions, DuplicationOptions,
};
use fallow_output::ProgrammaticError;
use fallow_output::runtime_output::CombinedProgrammaticOutput;
use fallow_types::finding_filter_set::Selection;

use super::{
    HealthInputs, ProgrammaticResult, health_may_consume_dead_code_artifacts,
    health_may_consume_duplication_report, run_health_in_run, run_health_with_session_artifacts,
};
use crate::project_config::ProductionModes;

struct PreparedCombinedOptions {
    dead_code: DeadCodeOptions,
    duplication: DuplicationOptions,
    health: ComplexityOptions,
}

struct CombinedSectionRun {
    dead_code: Option<fallow_output::runtime_output::DeadCodeProgrammaticOutput>,
    duplication:
        Option<fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>>,
    health: Option<fallow_output::runtime_output::HealthProgrammaticOutput>,
    root: PathBuf,
    workspaces: Option<Vec<WorkspaceInfo>>,
}

/// Run bare combined analysis through one programmatic analysis session.
///
/// # Errors
///
/// Returns a structured programmatic error for invalid options, config load
/// failures, or analysis failures. When the dead-code or health section runs
/// and the environment or `typeAware.enabled` turns on type-aware analysis
/// that the options leave off, it returns
/// [`crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED`].
pub fn run_combined<R: CombinedRequest>(request: R) -> R::Output {
    request.execute()
}

/// The result depends on whether the caller needs a report or reusable artifacts.
pub trait CombinedRequest {
    /// The report or artifacts requested by the caller.
    type Output;
    /// Run the analysis with the supplied inputs.
    fn execute(self) -> Self::Output;
}

impl CombinedRequest for &CombinedOptions {
    type Output = ProgrammaticResult<CombinedProgrammaticOutput<EngineCloneMetadata>>;

    fn execute(self) -> Self::Output {
        run_typed_combined(self)
    }
}

/// A reusable project session, with optional duplicate detection.
pub struct SessionProject<'a> {
    /// The caller retains the session for subsequent requests.
    pub session: &'a AnalysisSession,
    /// Omit this to run only the dead-code analysis.
    pub duplication: Option<&'a fallow_config::DuplicationConfig>,
    /// Retained artifacts and the changed-file focus for duplicate detection.
    pub artifacts: ProjectAnalysisArtifactOptions,
}

impl CombinedRequest for SessionProject<'_> {
    type Output = crate::EngineResult<ProjectAnalysisArtifacts>;

    fn execute(self) -> Self::Output {
        if let Some(config) = self.duplication {
            return self
                .session
                .analyze_project_with_artifacts(config, self.artifacts);
        }
        Ok(ProjectAnalysisArtifacts {
            dead_code: self.session.project_dead_code(&self.artifacts)?,
            duplication: crate::duplication::DuplicationReport::default(),
            ignored_clone_groups: Vec::new(),
            default_ignore_skips: crate::duplication::DefaultIgnoreSkips::default(),
            changed_files: self.artifacts.changed_files,
            source_fingerprints: self
                .artifacts
                .collect_source_fingerprints
                .then(|| self.session.source_fingerprints()),
        })
    }
}

/// Results of the selected sections, before rendering.
pub struct CombinedResults<C, D, H> {
    /// Dead-code findings.
    pub check: Option<C>,
    /// Clone groups.
    pub duplication: Option<D>,
    /// Health report.
    pub health: Option<H>,
}

/// Order of the dead-code and duplication passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckDuplicationSchedule {
    /// Detect duplicates on the tokens from the dead-code parse.
    DuplicationOnCheckParse,
    /// Run independent passes on separate walks.
    Concurrent,
}

fallow_types::flag_set! {
    /// The selected passes and their compatible file sets.
    pub struct CombinedPlan {
        /// Run the dead code analysis.
        CHECK,
        /// Run the duplication analysis.
        DUPLICATION,
        /// Health can use the dead-code parse.
        SHARE_HEALTH,
        /// Share duplication results across analyses.
        SHARE_DUPLICATION,
        /// Keep the discovered files for later analysis.
        RETAIN_FILES,
    }
}

impl CombinedPlan {
    /// Sections can share files only if they use the same production mode.
    #[must_use]
    pub fn new(modes: ProductionModes, check: bool, duplication: bool, health: bool) -> Self {
        fallow_types::flag_set!(CombinedPlan {
            CHECK: check,
            DUPLICATION: duplication,
            SHARE_HEALTH: check && health && modes.dead_code_matches_health(),
            SHARE_DUPLICATION: check && duplication && modes.dead_code_matches_duplication(),
        })
    }

    /// The head of an audit can supply its file list to a later duplication pass.
    #[must_use]
    pub fn audit_side(
        modes: ProductionModes,
        check: bool,
        duplication: bool,
        retain_modules: bool,
        snapshot: fallow_config::AnalysisSnapshot,
    ) -> Self {
        Self::new(modes, check, duplication, retain_modules).with_value(
            CombinedPlan::RETAIN_FILES,
            matches!(snapshot, fallow_config::AnalysisSnapshot::Current) && modes.all_match(),
        )
    }

    /// The dead-code pass can supply tokens while it keeps modules for health.
    #[must_use]
    pub const fn schedule(self) -> CheckDuplicationSchedule {
        if self.contains(CombinedPlan::SHARE_HEALTH)
            && self.contains(CombinedPlan::SHARE_DUPLICATION)
        {
            CheckDuplicationSchedule::DuplicationOnCheckParse
        } else {
            CheckDuplicationSchedule::Concurrent
        }
    }

    /// Give both passes one file walk when they share the parse.
    #[must_use]
    pub fn shared_walk(
        self,
        run: &ResolvedRun,
    ) -> Option<(
        crate::resolved_run::WalkedFiles,
        crate::resolved_run::Runnable<'_>,
    )> {
        if self.schedule() == CheckDuplicationSchedule::DuplicationOnCheckParse
            && let AnalysisSlot::Runs(check) = run.analysis(PlannedAnalysis::DeadCode)
            && let AnalysisSlot::Runs(duplication) = run.analysis(PlannedAnalysis::Duplication)
        {
            return Some((check.walk_files(), duplication));
        }
        None
    }
}

type DuplicationPass<'a, C, D, E> = dyn Fn(Option<&C>) -> Result<Option<D>, E> + Sync + 'a;
type SharedPass<'a, C, D, E> = dyn Fn() -> Result<(Option<C>, Option<D>), E> + 'a;
type FinishPass<'a, C, D, H, E> = dyn Fn(&mut CombinedResults<C, D, H>) -> Result<(), E> + 'a;

/// Section adapters for a resolved run.
pub struct CombinedPasses<'a, C, D, H, E> {
    /// Selection and artifact compatibility.
    pub plan: CombinedPlan,
    /// Run both passes from the same project when available.
    pub shared: Option<&'a SharedPass<'a, C, D, E>>,
    /// Independent dead-code pass.
    pub check: &'a (dyn Fn() -> Result<Option<C>, E> + Sync),
    /// Run duplication with the previous check when it retained the file list.
    pub duplication: &'a DuplicationPass<'a, C, D, E>,
    /// Consume retained findings after the first two passes succeed.
    pub finish: &'a FinishPass<'a, C, D, H, E>,
}

impl<C: Send, D: Send, H, E: Send> CombinedRequest for CombinedPasses<'_, C, D, H, E> {
    type Output = Result<CombinedResults<C, D, H>, E>;

    fn execute(self) -> Self::Output {
        let (check, duplication) = if self.plan.contains(CombinedPlan::SHARE_DUPLICATION)
            && let Some(shared) = self.shared
        {
            shared()?
        } else if self.plan.contains(CombinedPlan::CHECK)
            && self.plan.contains(CombinedPlan::DUPLICATION)
            && !self.plan.contains(CombinedPlan::RETAIN_FILES)
        {
            let (check, duplication) = rayon::join(self.check, || (self.duplication)(None));
            (check?, duplication?)
        } else {
            let check = self
                .plan
                .contains(CombinedPlan::CHECK)
                .then(self.check)
                .transpose()?
                .flatten();
            let duplication = self
                .plan
                .contains(CombinedPlan::DUPLICATION)
                .then(|| (self.duplication)(check.as_ref()))
                .transpose()?
                .flatten();
            (check, duplication)
        };
        let mut results = CombinedResults {
            check,
            duplication,
            health: None,
        };
        (self.finish)(&mut results)?;
        Ok(results)
    }
}

fn combined_verdict(
    options: &CombinedOptions,
    sections: &CombinedSectionRun,
) -> (Option<fallow_output::GateOutcomes>, u8) {
    let gate_outcomes = super::gates::aggregate::combined_gates(
        &options.analysis.gates,
        sections.dead_code.as_ref(),
        sections.duplication.as_ref(),
        sections.health.as_ref(),
    );
    let incomplete = sections
        .dead_code
        .as_ref()
        .is_some_and(|s| s.exit_code == 2)
        || sections
            .duplication
            .as_ref()
            .is_some_and(|s| s.exit_code == 2)
        || sections.health.as_ref().is_some_and(|s| s.exit_code == 2);

    let code = if incomplete {
        2
    } else {
        super::gates::exit_code(gate_outcomes.as_ref())
    };
    (gate_outcomes, code)
}

fn validate_combined_selection(options: &CombinedOptions) -> ProgrammaticResult<()> {
    options.analysis.gates.validate_selection()?;
    if options.analysis.gates.only_analyses.is_empty()
        && options.analysis.gates.skip_analyses.is_empty()
        && !(options.flags.contains(CombinedFlags::DEAD_CODE)
            || options.flags.contains(CombinedFlags::DUPLICATION)
            || options.flags.contains(CombinedFlags::HEALTH))
    {
        return Err(ProgrammaticError::new(run::COMBINED_EMPTY_MESSAGE, 2)
            .with_code("FALLOW_COMBINED_EMPTY")
            .with_context("combined"));
    }

    Ok(())
}

fn run_typed_combined(
    options: &CombinedOptions,
) -> ProgrammaticResult<CombinedProgrammaticOutput<EngineCloneMetadata>> {
    validate_combined_selection(options)?;
    crate::programmatic::validate_duplication_threshold(options.duplication_options.threshold)?;
    let start = Instant::now();
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        resolved.ensure_not_cancelled("combined analysis")?;
        let resolve = || resolve_combined_run(options, &resolved);
        // Bare `fallow` makes dead code type-aware and adds type coupling to
        // health from config. The shared-session paths below do not pass
        // through the checks of `run_dead_code` and `run_health`, so the
        // check runs here.
        let run = if !super::type_aware_config::resolves_combined_type_aware(options)
            && (options.flags.contains(CombinedFlags::DEAD_CODE)
                || options.flags.contains(CombinedFlags::HEALTH))
        {
            super::type_aware_config::resolve_run_refusing_type_aware(
                &options.analysis,
                super::type_aware_config::TypeAwareCommand::Analysis,
                super::type_aware_config::ConfigLocation::of(&resolved),
                resolve,
            )?
        } else {
            resolve()?
        };
        let mut effective = options_with_run_plan(options, &run);
        super::type_aware_config::resolve_for_combined_host(&mut effective, &run)?;
        let options = &effective;
        super::config_baselines::load_run_baselines(
            &resolved,
            run.config(),
            super::config_baselines::BaselineLoad {
                readers: super::config_baselines::BaselineReaders {
                    dead_code: options.flags.contains(CombinedFlags::DEAD_CODE),
                    health: options.flags.contains(CombinedFlags::HEALTH),
                    duplication: options.flags.contains(CombinedFlags::DUPLICATION),
                },
                explicit_dead_code: None,
            },
        )?;
        let production_modes = run.production_modes();
        let prepared = prepare_combined_options(options, production_modes);
        let changed_files = changed_files_for_run(&resolved)?;
        let sections = run_combined_sections(
            &CombinedRun {
                options,
                resolved: &resolved,
                run: &run,
            },
            &prepared,
            changed_files.as_ref(),
            production_modes,
        )?;

        let next_steps = combined_next_steps(
            sections.dead_code.as_ref(),
            sections.duplication.as_ref(),
            sections.health.as_ref(),
            &sections.root,
            run.config().config_base(&sections.root),
            sections.workspaces.as_deref(),
        );

        let (gate_outcomes, exit_code) = combined_verdict(options, &sections);
        Ok(CombinedProgrammaticOutput {
            gate_outcomes,
            exit_code,
            dead_code: sections.dead_code,
            duplication: sections.duplication,
            health: sections.health,
            root: sections.root,
            elapsed: start.elapsed(),
            explain: options.analysis.explain,
            next_steps,
            telemetry_analysis_run_id: None,
            request_outcomes: resolved.request_outcomes(),
            skipped: skipped_analyses(&run, options.analysis.gates.architecture),
        })
    })
}

/// The run of a combined call. When the health analysis runs alone, a config
/// that parses but does not validate gives the error of the health analysis,
/// as `run_health` reports it.
fn resolve_combined_run(
    options: &CombinedOptions,
    resolved: &crate::programmatic::analysis_context::ProgrammaticAnalysisContext,
) -> ProgrammaticResult<ResolvedRun> {
    resolve_route_run_raw(
        &options.analysis,
        &ProgrammaticEntry::Combined {
            dead_code: options.flags.contains(CombinedFlags::DEAD_CODE),
            duplication: options.flags.contains(CombinedFlags::DUPLICATION),
            health: options.flags.contains(CombinedFlags::HEALTH),
            production_dead_code: options.production_dead_code,
            production_health: options.production_health,
            production_duplication: options.production_duplication,
        },
        RouteSettings {
            include_entry_exports: options.flags.contains(CombinedFlags::INCLUDE_ENTRY_EXPORTS),
            audit_base: None,
        },
    )
    .map_err(|err| match err {
        ResolveError::ConfigInvalid { .. } | ResolveError::Workspace { .. }
            if health_runs_alone(options, resolved) =>
        {
            super::health_config_load_error()
        }
        _ => run::programmatic_error(&err),
    })
}

/// Whether the plan of the call runs the health analysis and no other. The
/// plan of the duplication analysis reads only the parsed config file.
fn health_runs_alone(
    options: &CombinedOptions,
    resolved: &crate::programmatic::analysis_context::ProgrammaticAnalysisContext,
) -> bool {
    if options.flags.contains(CombinedFlags::DEAD_CODE)
        || !options.flags.contains(CombinedFlags::HEALTH)
    {
        return false;
    }
    if !options.flags.contains(CombinedFlags::DUPLICATION) {
        return true;
    }
    let Ok((code_config, env)) = super::resolve_programmatic_code_config(&options.analysis) else {
        return false;
    };
    let Ok(config) = super::load_config_file(
        resolved.root(),
        resolved.config_path().as_deref(),
        resolved.allow_remote_extends(),
        code_config,
        &env,
    ) else {
        return false;
    };
    let request = fallow_config::RunRequest::from_booleans(
        fallow_config::RunCommand::Combined,
        false,
        true,
        true,
    );
    !fallow_config::plan_run(config.unwrap_or_default().plan_sections(), request)
        .duplication
        .runs()
}

/// The options with the plan of the run: the run plans each analysis with
/// [`fallow_config::plan_run`], as the bare `fallow` command does. A run that
/// selects only the duplication analysis names it. A run with another
/// analysis runs duplication by default, so `duplication.enabled: false` turns
/// it off.
fn options_with_run_plan(options: &CombinedOptions, run: &ResolvedRun) -> CombinedOptions {
    let runs = |analysis| matches!(run.analysis(analysis), AnalysisSlot::Runs(_));
    let mut analysis = options.analysis.clone();
    if let Some(lists) = analysis
        .gates
        .selection(fallow_config::CommandKind::Combined)
    {
        analysis.gates.architecture = lists.architecture;
    }
    CombinedOptions {
        analysis,
        flags: options
            .flags
            .with_value(CombinedFlags::DEAD_CODE, runs(PlannedAnalysis::DeadCode))
            .with_value(
                CombinedFlags::DUPLICATION,
                runs(PlannedAnalysis::Duplication),
            )
            .with_value(CombinedFlags::HEALTH, runs(PlannedAnalysis::Health)),
        ..options.clone()
    }
}

/// Each analysis that the run skips, with the reason. Dead code and
/// architecture share one pass. `architecture` tells which of the two reports
/// the run leaves out when that pass runs.
#[must_use]
pub fn skipped_analyses(
    run: &ResolvedRun,
    architecture: ArchitectureSelection,
) -> Vec<SkippedAnalysis> {
    let left_out = match architecture {
        ArchitectureSelection::All => None,
        ArchitectureSelection::Only => Some(SkippedAnalysisName::DeadCode),
        ArchitectureSelection::Exclude => Some(SkippedAnalysisName::Architecture),
    };
    [
        (PlannedAnalysis::DeadCode, SkippedAnalysisName::DeadCode),
        (PlannedAnalysis::DeadCode, SkippedAnalysisName::Architecture),
        (
            PlannedAnalysis::Duplication,
            SkippedAnalysisName::Duplication,
        ),
        (PlannedAnalysis::Health, SkippedAnalysisName::Health),
    ]
    .into_iter()
    .filter_map(|(analysis, name)| match run.analysis(analysis) {
        AnalysisSlot::Runs(_) => (left_out == Some(name)).then_some(SkippedAnalysis {
            analysis: name,
            reason: SkipReasonName::NotRequested,
            config_key: None,
        }),
        AnalysisSlot::Skipped { reason } => {
            let by_config = matches!(
                reason.value(),
                fallow_config::AnalysisSelection::Skipped(fallow_config::SkipReason::Config(_))
            );
            let config_key = match reason.source() {
                fallow_types::sourced::Source::ConfigFile { key, .. } if by_config => {
                    Some((*key).to_owned())
                }
                _ => None,
            };
            Some(SkippedAnalysis {
                analysis: name,
                reason: if by_config {
                    SkipReasonName::OffByConfig
                } else {
                    SkipReasonName::NotRequested
                },
                config_key,
            })
        }
    })
    .collect()
}

/// The inputs that each section of a combined call reads.
#[derive(Clone, Copy)]
struct CombinedRun<'a> {
    options: &'a CombinedOptions,
    resolved: &'a crate::programmatic::analysis_context::ProgrammaticAnalysisContext,
    run: &'a ResolvedRun,
}

fn prepare_combined_options(
    options: &CombinedOptions,
    production_modes: ProductionModes,
) -> PreparedCombinedOptions {
    PreparedCombinedOptions {
        dead_code: combined_dead_code_options(options, production_modes.dead_code),
        duplication: combined_duplication_options(options, production_modes.duplication),
        health: combined_health_options(options, production_modes.health),
    }
}

struct CombinedCheck {
    output: fallow_output::runtime_output::DeadCodeProgrammaticOutput,
    artifacts: Option<DeadCodeAnalysisArtifacts>,
}

struct CombinedDuplication {
    output: fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>,
    pre_computed_duplication: Option<std::sync::Arc<crate::duplication::DuplicationReport>>,
}

fn run_combined_sections(
    call: &CombinedRun<'_>,
    prepared: &PreparedCombinedOptions,
    changed_files: Option<&FxHashSet<PathBuf>>,
    production_modes: ProductionModes,
) -> ProgrammaticResult<CombinedSectionRun> {
    let CombinedRun {
        options,
        resolved,
        run,
    } = *call;
    let plan = CombinedPlan::new(
        production_modes,
        options.flags.contains(CombinedFlags::DEAD_CODE),
        options.flags.contains(CombinedFlags::DUPLICATION),
        options.flags.contains(CombinedFlags::HEALTH),
    );
    let session = if plan.contains(CombinedPlan::SHARE_HEALTH)
        || plan.contains(CombinedPlan::SHARE_DUPLICATION)
    {
        resolved.ensure_not_cancelled("config load and file discovery")?;
        let session = super::dead_code::load_dead_code_session(&prepared.dead_code, resolved, run)?;
        super::dead_code::resolve_package_map_before_analysis(resolved, &session)?;
        Some(session)
    } else {
        None
    };
    let project = session.as_ref().map(|session| CombinedProjectArtifactRun {
        options,
        resolved,
        prepared,
        changed_files,
        share_health: plan.contains(CombinedPlan::SHARE_HEALTH),
        session,
    });
    let shared = project.map(|ctx| move || run_combined_with_project_artifacts(ctx));
    let mut results = run_combined(CombinedPasses {
        plan,
        shared: shared.as_ref().map(|pass| pass as &SharedPass<'_, _, _, _>),
        check: &|| {
            if let Some(ctx) = &project {
                return run_dead_code_with_optional_artifacts(ctx).map(Some);
            }
            let output =
                super::dead_code::run_dead_code_in_context(&prepared.dead_code, resolved, run)?;
            Ok(Some(CombinedCheck {
                output,
                artifacts: None,
            }))
        },
        duplication: &|_| {
            let output = super::duplication::run_duplication_in_context(
                &prepared.duplication,
                resolved,
                run,
            )?;
            Ok(Some(CombinedDuplication {
                output,
                pre_computed_duplication: None,
            }))
        },
        finish: &|results| {
            if session.is_some() {
                resolved.ensure_not_cancelled("the health section")?;
            }
            if options.flags.contains(CombinedFlags::HEALTH) {
                results.health = Some(run_combined_health(
                    call,
                    prepared,
                    changed_files,
                    session
                        .as_ref()
                        .filter(|_| plan.contains(CombinedPlan::SHARE_HEALTH)),
                    results,
                )?);
            }
            Ok(())
        },
    })?;
    if let (Some(ctx), Some(check)) = (project, &mut results.check) {
        ctx.apply_regression(check)?;
    }
    Ok(CombinedSectionRun {
        dead_code: results.check.map(|check| check.output),
        duplication: results.duplication.map(|duplication| duplication.output),
        health: results.health,
        root: session
            .as_ref()
            .map_or_else(|| resolved.root().to_path_buf(), |s| s.root().to_path_buf()),
        workspaces: session.as_ref().map(|s| s.workspaces().to_vec()),
    })
}

fn run_combined_health(
    call: &CombinedRun<'_>,
    prepared: &PreparedCombinedOptions,
    changed_files: Option<&FxHashSet<PathBuf>>,
    shared_session: Option<&AnalysisSession>,
    results: &mut CombinedResults<
        CombinedCheck,
        CombinedDuplication,
        fallow_output::runtime_output::HealthProgrammaticOutput,
    >,
) -> ProgrammaticResult<fallow_output::runtime_output::HealthProgrammaticOutput> {
    let CombinedRun {
        options,
        resolved,
        run,
    } = *call;
    let type_coupling = if options.analysis.type_aware.requested() {
        let health = super::run::runnable(run, PlannedAnalysis::Health)?;
        Some(super::gates::health::type_coupling_meta(
            options.companion,
            health.config(),
            &options.analysis.type_aware,
        )?)
    } else {
        None
    };
    if let Some(session) = shared_session {
        run_health_with_session_artifacts(
            &prepared.health,
            resolved,
            session,
            changed_files,
            HealthInputs {
                dead_code: results
                    .check
                    .as_mut()
                    .and_then(|check| check.artifacts.take()),
                duplication: results
                    .duplication
                    .as_mut()
                    .and_then(|duplication| duplication.pre_computed_duplication.take()),
                type_coupling,
            },
        )
    } else {
        run_health_in_run(&prepared.health, resolved, run, type_coupling)
    }
}

#[derive(Clone, Copy)]
struct CombinedProjectArtifactRun<'a> {
    options: &'a CombinedOptions,
    resolved: &'a crate::programmatic::analysis_context::ProgrammaticAnalysisContext,
    prepared: &'a PreparedCombinedOptions,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    share_health: bool,
    session: &'a AnalysisSession,
}

impl CombinedProjectArtifactRun<'_> {
    /// A separate pass checks its own session in `run_dead_code_in_context`.
    fn apply_regression(&self, check: &mut CombinedCheck) -> ProgrammaticResult<()> {
        super::dead_code::apply_run_regression(
            &mut check.output,
            &self.prepared.dead_code,
            self.resolved,
            self.session,
            self.options.analysis.gates.architecture,
        )
    }
}

fn run_combined_with_project_artifacts(
    run: CombinedProjectArtifactRun<'_>,
) -> ProgrammaticResult<(Option<CombinedCheck>, Option<CombinedDuplication>)> {
    let CombinedProjectArtifactRun {
        options,
        resolved,
        prepared,
        changed_files,
        share_health,
        session,
    } = run;
    let retain =
        share_health && health_may_consume_dead_code_artifacts(&prepared.health, session.config());
    let start = Instant::now();
    let project = analyze_project_artifacts_for_combined(&run, retain)?;
    let check = super::dead_code::run_dead_code_from_artifacts(
        &prepared.dead_code,
        resolved,
        session,
        project.dead_code,
        super::dead_code::SessionDeadCodeRun {
            changed_files,
            capture_unscoped_keys: false,
            start,
        },
    )?;
    let pre_computed_duplication =
        should_precompute_duplication_for_combined_health(options, prepared, share_health)
            .then(|| std::sync::Arc::new(project.duplication.clone()));
    let duplication = run_project_artifact_duplication(
        &run,
        super::duplication::DuplicationRunReport {
            command: fallow_config::CommandKind::Combined,
            report: project.duplication,
            ignored_clone_groups: project.ignored_clone_groups,
            default_ignore_skips: project.default_ignore_skips,
            focused_on_changed_files: changed_files.is_some(),
            // The dead-code section of this run states them.
            source_problems: crate::results::DuplicationSourceProblems::default(),
        },
        start,
    )?;
    Ok((
        Some(CombinedCheck {
            output: check.output,
            artifacts: retain.then_some(check.artifacts),
        }),
        duplication.map(|output| CombinedDuplication {
            output,
            pre_computed_duplication,
        }),
    ))
}

fn run_project_artifact_duplication(
    run: &CombinedProjectArtifactRun<'_>,
    duplication: super::duplication::DuplicationRunReport,
    section_start: Instant,
) -> ProgrammaticResult<
    Option<fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>>,
> {
    let CombinedProjectArtifactRun {
        options,
        resolved,
        prepared,
        changed_files,
        session,
        ..
    } = *run;
    options
        .flags
        .contains(CombinedFlags::DUPLICATION)
        .then(|| {
            let change_scope =
                resolved.change_scope(changed_files, session.config(), session.workspaces())?;
            super::duplication::run_duplication_report_with_session(
                &prepared.duplication,
                resolved,
                session,
                duplication,
                &change_scope,
                section_start,
            )
        })
        .transpose()
}

fn should_precompute_duplication_for_combined_health(
    options: &CombinedOptions,
    prepared: &PreparedCombinedOptions,
    share_health: bool,
) -> bool {
    options.flags.contains(CombinedFlags::HEALTH)
        && share_health
        && health_may_consume_duplication_report(&prepared.health)
        && duplication_options_preserve_health_config(&prepared.duplication)
}

fn analyze_project_artifacts_for_combined(
    run: &CombinedProjectArtifactRun<'_>,
    retain_dead_code_artifacts: bool,
) -> ProgrammaticResult<ProjectAnalysisArtifacts> {
    let duplication_config = super::duplication::build_duplication_config(
        &run.prepared.duplication,
        &run.session.config().duplication,
    )?;
    run_combined(SessionProject {
        session: run.session,
        duplication: Some(&duplication_config),
        artifacts: ProjectAnalysisArtifactOptions {
            retain_complexity_artifacts: retain_dead_code_artifacts,
            retain_graph: retain_dead_code_artifacts,
            changed_files: run.changed_files.cloned(),
            collect_source_fingerprints: false,
            source_hashes: crate::project_analysis::SourceHashes::WithGraph,
        },
    })
    .map_err(|err| {
        super::dead_code::map_engine_error(
            &err,
            "combined analysis failed",
            "FALLOW_COMBINED_FAILED",
            "combined",
        )
    })
}

fn run_dead_code_with_optional_artifacts(
    ctx: &CombinedProjectArtifactRun<'_>,
) -> ProgrammaticResult<CombinedCheck> {
    let retain_artifacts = ctx.share_health
        && health_may_consume_dead_code_artifacts(&ctx.prepared.health, ctx.session.config());
    if retain_artifacts {
        let dead_code = super::dead_code::run_dead_code_with_session_artifacts(
            &ctx.prepared.dead_code,
            ctx.resolved,
            ctx.session,
            super::dead_code::ResultFamily::All,
            super::dead_code::SessionDeadCodeRun {
                changed_files: ctx.changed_files,
                capture_unscoped_keys: false,
                start: Instant::now(),
            },
        )?;
        return Ok(CombinedCheck {
            output: dead_code.output,
            artifacts: Some(dead_code.artifacts),
        });
    }
    let dead_code = super::dead_code::run_dead_code_with_session(
        &ctx.prepared.dead_code,
        ctx.resolved,
        ctx.session,
        ctx.changed_files,
        super::dead_code::ResultFamily::All,
        Instant::now(),
    )?;
    Ok(CombinedCheck {
        output: dead_code,
        artifacts: None,
    })
}

fn combined_dead_code_options(options: &CombinedOptions, production: bool) -> DeadCodeOptions {
    DeadCodeOptions {
        finding_ids: Vec::new(),
        analysis: analysis_with_effective_production(&options.analysis, production),
        selection: Selection::Default,
        files: Vec::new(),
        include_entry_exports: options.flags.contains(CombinedFlags::INCLUDE_ENTRY_EXPORTS),
        show_cascade: options.flags.contains(CombinedFlags::SHOW_CASCADE),
    }
}

fn combined_duplication_options(options: &CombinedOptions, production: bool) -> DuplicationOptions {
    let mut duplication = options.duplication_options.clone();
    duplication.analysis = analysis_with_effective_production(&options.analysis, production);
    duplication
}

fn duplication_options_preserve_health_config(options: &DuplicationOptions) -> bool {
    options.mode.is_none()
        && options.min_tokens.is_none()
        && options.min_lines.is_none()
        && options.min_occurrences.is_none()
        && options.threshold.is_none()
        && options.skip_local.is_none()
        && options.ignore_symlinks.is_none()
        && options.cross_language.is_none()
        && options.ignore_imports.is_none()
}

fn combined_health_options(options: &CombinedOptions, production: bool) -> ComplexityOptions {
    let mut health = options.health_options.clone();
    health.analysis = analysis_with_effective_production(&options.analysis, production);
    health.flags = health
        .flags
        .with(crate::programmatic::ComplexityFlags::CONFIG_ACTIVATES_COVERAGE_GAPS);
    health
}

fn analysis_with_effective_production(
    analysis: &AnalysisOptions,
    production: bool,
) -> AnalysisOptions {
    AnalysisOptions {
        production,
        production_override: Some(production),
        ..analysis.clone()
    }
}

fn combined_next_steps(
    dead_code: Option<&fallow_output::runtime_output::DeadCodeProgrammaticOutput>,
    duplication: Option<
        &fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>,
    >,
    health: Option<&fallow_output::runtime_output::HealthProgrammaticOutput>,
    root: &std::path::Path,
    plugin_base: &std::path::Path,
    workspaces: Option<&[WorkspaceInfo]>,
) -> Vec<fallow_types::output::NextStep> {
    let clone_fingerprints = duplication
        .map(|duplication| {
            duplication
                .output
                .report
                .clone_groups
                .iter()
                .map(|group| group.fingerprint.as_str())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let audit_changed = audit_changed_applicable(root);
    let workspace_ref = audit_changed
        .then(|| {
            workspaces.map_or_else(
                || default_workspace_ref(root),
                |workspaces| default_workspace_ref_for_workspaces(root, workspaces),
            )
        })
        .flatten();
    build_combined_next_steps(&CombinedNextStepsInput {
        flags: fallow_types::flag_set!(CombinedNextStepsInputFlags {
            SUGGESTIONS_ENABLED: suggestions_enabled(),
            HAS_DEAD_CODE_FINDINGS: dead_code.is_some_and(|dead_code| dead_code
                .output
                .results
                .total_findings()
                > 0),
            HAS_COMPLEXITY_FINDINGS: health
                .is_some_and(|health| !health.report.findings.is_empty()),
            OFFER_SETUP: setup_pointer_applicable(root),
            AUDIT_CHANGED: audit_changed,
            HAS_EXTERNAL_PLUGINS: !fallow_config::discover_external_plugins(plugin_base, &[])
                .is_empty(),
            HAS_UNUSED_FILES: dead_code.is_some_and(|dead_code| !dead_code
                .output
                .results
                .unused_files
                .is_empty()),
        }),
        trace_unused_export: dead_code.and_then(|dead_code| {
            fallow_output::trace_unused_export_input(&dead_code.output.results, root)
        }),
        workspace_ref: workspace_ref.as_deref(),
        clone_fingerprints: &clone_fingerprints,
        impact_digest: None,
        // The programmatic runtime has no process-wide record of a loaded
        // baseline to read, and its caller passes the paths itself, so there is
        // nothing to point a re-check at here.
        baseline_recheck: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::DetectionMode as DuplicationMode;

    #[test]
    fn combined_passes_the_same_semantic_settings_to_dead_code_and_health() {
        let options = CombinedOptions {
            analysis: AnalysisOptions {
                type_aware: crate::programmatic::TypeAwareOptions {
                    enabled: Some(true),
                    projects: vec!["app.json".into()],
                    require: fallow_config::TypeAwareRequire::Complete,
                },
                ..AnalysisOptions::default()
            },
            ..CombinedOptions::default()
        };
        let prepared = prepare_combined_options(&options, ProductionModes::default());
        for analysis in [&prepared.dead_code.analysis, &prepared.health.analysis] {
            assert_eq!(analysis.type_aware, options.analysis.type_aware);
        }
    }

    #[test]
    fn health_reuses_combined_duplication_only_without_detector_overrides() {
        assert!(duplication_options_preserve_health_config(
            &DuplicationOptions::default()
        ));
        assert!(!duplication_options_preserve_health_config(
            &DuplicationOptions {
                min_tokens: Some(1),
                ..DuplicationOptions::default()
            }
        ));
        assert!(!duplication_options_preserve_health_config(
            &DuplicationOptions {
                mode: Some(DuplicationMode::Loose),
                ..DuplicationOptions::default()
            }
        ));
    }
}
