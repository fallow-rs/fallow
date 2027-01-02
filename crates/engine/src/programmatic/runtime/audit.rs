use crate::duplication::EngineCloneMetadata;
use crate::programmatic::ComplexityFlags;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::change_scope::{ChangeScope, ChangeScopeOwner};
use crate::{
    dead_code::DeadCodeAnalysisArtifacts,
    project_analysis::ProjectAnalysisArtifactOptions,
    repo_refs::{self, ResolvedAuditBase, TemporaryBaseWorktree},
    session::AnalysisSession,
};
use fallow_config::{PlannedAnalysis, ResolvedConfig, WorkspaceDiagnostic};
use fallow_output::build_audit_next_steps;
use fallow_types::{envelope::AuditIntroduced, output::NextStep, results::AnalysisResults};
use rustc_hash::FxHashSet;

use crate::audit::audit_run::{
    AuditAnalyses, AuditAnalysesView, AuditBackend, AuditManifestDeltas, AuditRun, AuditRunInput,
    BaseReuseOptions, DeadCodeView, DuplicationView, HealthView,
};
use crate::programmatic::AnalysisOptions;
use crate::programmatic::analysis_context::{
    ComparedDeadCode, ProgrammaticAnalysisContext, changed_files_for_run,
    resolve_programmatic_analysis_context,
};
use crate::programmatic::run::{
    self, AnalysisSlot, ProgrammaticEntry, ResolvedRun, RouteSettings, resolve_route_run,
};
use crate::programmatic::{AuditOptions, ComplexityOptions, DeadCodeOptions, DuplicationOptions};
use fallow_output::ProgrammaticError;
use fallow_output::audit_output::{AuditAttribution, AuditSummary, AuditVerdict};
use fallow_output::runtime_output::AuditProgrammaticOutput;
use fallow_types::finding_filter_set::Selection;

use super::audit_base_ref::resolve_audit_base_ref;
use super::{
    HealthInputs, ProgrammaticResult, dead_code::run_dead_code_for_audit_in_context,
    duplication::run_duplication_in_context, health_may_consume_dead_code_artifacts,
    health_may_consume_duplication_report, run_health_in_run, run_health_with_session_artifacts,
    type_aware_config,
};

/// Run changed-code audit through typed programmatic runners.
///
/// The audit itself is [`crate::audit::audit_run::run`], the same implementation as
/// `fallow audit`. This function supplies the typed runners and builds the
/// programmatic output.
///
/// The head pass applies the files in the `baselines` config section.
/// `AnalysisOptions::no_baseline` turns them off. The base pass applies none.
///
/// # Errors
///
/// Returns a structured error for invalid options, base-ref discovery failures,
/// unsupported CLI-only audit surfaces, a baseline file that a config key
/// names and that does not exist (see [`super::CONFIG_BASELINE_MISSING`]), or
/// analysis failures. When the environment, `audit.typeAware` or
/// `typeAware.enabled` turns on type-aware analysis that the options leave
/// off, it returns [`crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED`].
pub fn run_audit<R: AuditRequest>(request: R) -> R::Output {
    request.execute()
}

/// The result depends on whether the caller needs a report or reusable artifacts.
pub trait AuditRequest {
    /// The report or artifacts requested by the caller.
    type Output;
    /// Run the analysis with the supplied inputs.
    fn execute(self) -> Self::Output;
}

impl AuditRequest for &AuditOptions {
    type Output = ProgrammaticResult<AuditProgrammaticOutput<EngineCloneMetadata>>;

    fn execute(self) -> Self::Output {
        run_typed_audit(self)
    }
}

#[path = "audit_backend.rs"]
mod backend;
pub use backend::{
    AuditFiles, AuditHost, AuditPass, PreparedAudit, compares_markdown_css, has_stylesheet,
};

/// Comparison and revision identifiers for host rendering.
pub struct AuditComparisonRun<A> {
    /// No comparison is necessary for an empty change set.
    pub comparison: Option<AuditRun<A>>,
    /// Short commit IDs when Git can resolve them.
    pub head_sha: Option<String>,
    /// Merge base of the requested ref and HEAD.
    pub base_sha: Option<String>,
}

/// A typed audit with the facts that the brief needs again.
pub(super) struct TypedAudit {
    pub(super) output: AuditProgrammaticOutput<EngineCloneMetadata>,
    /// The resolved base, with its inherited commits. The output holds only
    /// the ref.
    pub(super) base: ResolvedAuditBase,
    /// The dependency and workspace changes of the changed manifests.
    pub(super) manifests: AuditManifestDeltas,
}

fn run_typed_audit(
    options: &AuditOptions,
) -> ProgrammaticResult<AuditProgrammaticOutput<EngineCloneMetadata>> {
    run_typed_audit_for_brief(options).map(|audit| audit.output)
}

pub(super) fn run_typed_audit_for_brief(options: &AuditOptions) -> ProgrammaticResult<TypedAudit> {
    validate_audit_api_options(options)?;
    let start = Instant::now();
    let resolved_base = resolve_audit_base_ref(options)?;
    let base = resolved_base.clone();
    let mut analysis = analysis_options_for_audit(options, &resolved_base.git_ref);
    let resolved = audit_section_context(&analysis)?;
    // A global worker can start another audit while it waits for a join.
    // Two nested head passes and a base pass exhausted 1 MiB in a debug
    // build (#6519). Keep all joins on this call's 16 MiB workers.
    let (output, manifests) = resolved
        .install(|| audit_in_context(options, &mut analysis, &resolved, resolved_base, start))?;
    Ok(TypedAudit {
        output,
        base,
        manifests,
    })
}

fn audit_in_context(
    options: &AuditOptions,
    analysis: &mut AnalysisOptions,
    resolved: &ProgrammaticAnalysisContext,
    resolved_base: ResolvedAuditBase,
    start: Instant,
) -> ProgrammaticResult<(
    AuditProgrammaticOutput<EngineCloneMetadata>,
    AuditManifestDeltas,
)> {
    let run = resolve_audit_run(options, analysis)?;
    if type_aware_config::reads_refinement(analysis, &run)? {
        type_aware_config::resolved_options(&run)?;
    }
    let options =
        &options_with_audit_config(options, &run.config().audit, &run.config().duplication);
    analysis.gates.architecture = options.analysis.gates.architecture;
    let changed_files = changed_files_for_run(resolved)?.unwrap_or_default();
    let changed_files_count = changed_files.len();

    reject_empty_selection(options)?;
    let config = head_config(&run)?;
    // `fallow audit` checks the baseline keys before it looks at the
    // changeset, so a key that names a missing file fails an empty changeset
    // too.
    load_audit_baselines(resolved, &run, options)?;
    let facts = AuditRunFacts {
        changed_files_count,
        stale_gate: StaleBaselineGate::of_audit(options, resolved, &run),
        skipped: super::skipped_analyses(&run, analysis.gates.architecture),
    };
    let empty_output = |base, facts| {
        let output = empty_audit_output(options, base, resolved.root(), start, facts);
        Ok((output, AuditManifestDeltas::default()))
    };

    if changed_files.is_empty() {
        return empty_output(resolved_base, facts);
    }

    if !type_aware_config::resolves_refinement(analysis) {
        type_aware_config::reject_config_type_aware(
            &options.analysis.type_aware,
            &run,
            type_aware_config::TypeAwareCommand::Audit,
        )?;
    }
    let host = ReportHost {
        options,
        analysis,
        resolved,
        run: &run,
        config,
    };
    let compare_commit = resolved_base.compare_commit(resolved.root());
    let base_reuse = host.base_reuse(&changed_files);
    let audit = run_audit(PreparedAudit {
        options,
        head: &run,
        host: &host,
        root: resolved.root(),
        cache_dir: &config.cache_dir,
        base_ref: &compare_commit,
        inherited_base_refs: &resolved_base.inherited_refs,
        changed_files,
        unscoped_changed_files: None,
        include_base_sha: false,
        retain_modules: false,
        base_reuse,
    })?;
    let Some(AuditRun {
        analyses, outcome, ..
    }) = audit.comparison
    else {
        return empty_output(resolved_base, facts);
    };

    let mut head = analyses.subanalyses;
    let base = outcome
        .base_snapshot
        .is_some()
        .then_some(&outcome.comparison);
    annotate_audit_duplication(head.duplication.as_mut(), base, config);
    recount_dead_code(&mut head, options, &host)?;
    let next_steps = audit_next_steps(head.dead_code.as_ref(), head.complexity.as_ref());
    let base_snapshot = crate::audit::audit_run::programmatic_base_snapshot(&outcome);
    let cleared_complexity = head.complexity.as_ref().and_then(|health| {
        let base = outcome.base_snapshot.as_ref();
        crate::audit::audit_run::cleared_complexity(base, &health.split_facts, &health.root)
    });

    let output = AuditProgrammaticOutput {
        gate_outcomes: None,
        exit_code: 0,
        verdict: outcome.verdict,
        summary: outcome.summary,
        attribution: outcome.attribution,
        changed_files_count,
        base_ref: resolved_base.git_ref,
        base_description: resolved_base.description,
        head_sha: audit.head_sha,
        elapsed: start.elapsed(),
        base_snapshot_skipped: None,
        base_snapshot,
        dead_code: head.dead_code,
        duplication: head.duplication,
        complexity: head.complexity,
        diff_risk: outcome.diff_risk,
        cleared_complexity,
        workspace_changes: outcome.manifests.workspace_changes(),
        next_steps,
        skipped: facts.skipped,
        telemetry_analysis_run_id: None,
    };
    let output = finish_audit(options, output, facts.stale_gate, AuditBase::Compared);
    Ok((output, outcome.manifests))
}

/// Bring the dead-code section in line with its findings after the comparison
/// removed the old findings outside the changed files.
fn recount_dead_code(
    head: &mut AuditSubanalyses,
    options: &AuditOptions,
    host: &ReportHost<'_>,
) -> ProgrammaticResult<()> {
    let Some(dead_code) = head
        .dead_code
        .as_mut()
        .filter(|run| run.output.total_findings != run.output.results.total_findings())
    else {
        return Ok(());
    };
    let mut section = audit_subanalysis_options(options, host.analysis, false).dead_code;
    type_aware_config::resolve_for_host(&mut section.analysis, host.run)?;
    super::dead_code::recount_narrowed_findings(&section, host.config, dead_code);
    dead_code.output.next_steps = audit_next_steps(Some(&*dead_code), None);
    Ok(())
}

impl ReportHost<'_> {
    /// The changes that block the reuse of the head run as the base.
    fn base_reuse(&self, changed_files: &FxHashSet<PathBuf>) -> BaseReuseOptions {
        let css = self.options.health != Some(false) && self.options.css.unwrap_or(true);
        BaseReuseOptions {
            compare_line_counts: compares_line_counts(self.config, self.resolved),
            compare_markdown_css: compares_markdown_css(css, changed_files),
        }
    }
}

/// The base needs its line counts for the file-size check and for a health
/// baseline.
fn compares_line_counts(config: &ResolvedConfig, resolved: &ProgrammaticAnalysisContext) -> bool {
    config.health.file_lines_check_enabled()
        || resolved
            .baseline(crate::baseline::BaselineKind::Health)
            .is_some()
}

/// Whether `--fail-on-stale-baseline` can decide in an audit. An audit reads
/// only the changed files, so it cannot judge a whole-project baseline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StaleBaselineGate {
    /// The gate is off, or no analysis of the audit reads a baseline.
    NotNeeded,
    /// The gate is on and the audit loaded a baseline.
    CannotJudge,
}

impl StaleBaselineGate {
    fn of_audit(
        options: &AuditOptions,
        resolved: &ProgrammaticAnalysisContext,
        run: &ResolvedRun,
    ) -> Self {
        use crate::baseline::BaselineKind;
        let reads_baseline = [
            (PlannedAnalysis::DeadCode, BaselineKind::DeadCode),
            (PlannedAnalysis::Health, BaselineKind::Health),
            (PlannedAnalysis::Duplication, BaselineKind::Duplication),
        ]
        .into_iter()
        .any(|(analysis, kind)| {
            matches!(run.analysis(analysis), AnalysisSlot::Runs(_))
                && resolved.baseline(kind).is_some()
        });
        if options.analysis.gates.fail_on_stale_baseline && reads_baseline {
            Self::CannotJudge
        } else {
            Self::NotNeeded
        }
    }
}

/// The base side of an audit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AuditBase {
    /// The audit has a base, also when no file changed.
    Compared,
    /// A shallow clone gave no base, so the audit judged nothing.
    Missing,
}

fn finish_audit(
    options: &AuditOptions,
    mut output: AuditProgrammaticOutput<EngineCloneMetadata>,
    stale_gate: StaleBaselineGate,
    base: AuditBase,
) -> AuditProgrammaticOutput<EngineCloneMetadata> {
    output.gate_outcomes =
        super::gates::aggregate::audit_gates(&options.analysis.gates, &output, base);
    output.exit_code = if stale_gate == StaleBaselineGate::CannotJudge || base == AuditBase::Missing
    {
        fallow_output::exit_code::EXIT_INVALID_INPUT
    } else {
        super::gates::exit_code(output.gate_outcomes.as_ref())
    };
    output
}

fn gate(
    output: &AuditProgrammaticOutput<EngineCloneMetadata>,
    name: fallow_output::GateName,
) -> Option<&fallow_output::GateOutcome> {
    output.gate_outcomes.as_ref()?.get(&name)
}

/// The exit code of the advisory brief. A failed audit verdict does not fail
/// it. An incomplete required comparison or type-aware analysis does.
pub(in crate::programmatic) fn brief_exit_code(
    output: &AuditProgrammaticOutput<EngineCloneMetadata>,
) -> u8 {
    use fallow_output::{GateName, exit_code::EXIT_INVALID_INPUT};
    if output.exit_code == EXIT_INVALID_INPUT {
        return EXIT_INVALID_INPUT;
    }
    if gate(output, GateName::TypeAwareRequire).is_some_and(fallow_output::GateOutcome::fails_run) {
        return GateName::TypeAwareRequire.failure_code();
    }
    fallow_output::exit_code::EXIT_OK
}

/// The typed runners of the programmatic audit.
struct ReportHost<'a> {
    options: &'a AuditOptions,
    analysis: &'a AnalysisOptions,
    resolved: &'a ProgrammaticAnalysisContext,
    /// The run of the head side.
    run: &'a ResolvedRun,
    config: &'a ResolvedConfig,
}

impl<'a> AuditHost for ReportHost<'a> {
    type Analyses = ProgrammaticAuditAnalyses<'a>;
    type Checkout = TemporaryBaseWorktree;
    type CacheKey = ();
    type Error = ProgrammaticError;

    fn base_side(&self, root: &Path) -> crate::resolved_run::BaseSide {
        crate::resolved_run::BaseSide::base(
            fallow_types::sourced::Given {
                value: root.to_path_buf(),
                origin: fallow_types::sourced::Origin::ApiOption("audit.base"),
            },
            crate::resolved_run::BaseConfig::HeadOnly,
            None,
        )
    }

    fn resolve_error(&self, error: &crate::resolved_run::ResolveError) -> ProgrammaticError {
        run::programmatic_error(error)
    }

    fn create_base_checkout(
        &self,
        base_ref: &str,
        _base_sha: Option<&str>,
    ) -> ProgrammaticResult<TemporaryBaseWorktree> {
        TemporaryBaseWorktree::create(
            self.resolved.root(),
            base_ref,
            &self.config.workspace_patterns,
        )
        .map_err(|err| {
            ProgrammaticError::new(err.to_string(), 2)
                .with_code("FALLOW_AUDIT_BASE_WORKTREE_FAILED")
                .with_context("audit.base")
        })
    }

    fn finding_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.resolved.diff_index()
    }

    fn analyze(&self, pass: AuditPass<'_>) -> ProgrammaticResult<Self::Analyses> {
        if !pass.files.snapshot().is_base() {
            let subanalyses =
                run_audit_subanalyses_in_context(self.options, self.analysis, self.resolved, pass)?;
            return Ok(ProgrammaticAuditAnalyses {
                subanalyses,
                compared: self
                    .resolved
                    .compared_dead_code
                    .get()
                    .cloned()
                    .unwrap_or_default(),
                config: self.config,
                own_config_unused_code: None,
                base_projects: Vec::new(),
            });
        }
        let base_root = pass.run.root().value().as_path();
        let focus = pass.files.focus();
        let head_root = self.resolved.root();
        let config_path = self
            .options
            .analysis
            .config_path
            .clone()
            .or_else(|| self.run.config_file().value().clone());
        let base_analysis = AnalysisOptions {
            root: Some(base_root.to_path_buf()),
            config_path,
            changed_since: None,
            // The diff has head lines, and its path can be relative to the
            // head root.
            diff_file: None,
            explain: false,
            ..self.options.analysis.clone()
        };
        let coverage = crate::audit::audit_run::base_coverage_inputs(
            head_root,
            self.options.coverage.as_deref(),
            self.options.coverage_root.as_deref(),
        );
        let base_options = AuditOptions {
            runtime_coverage: None,
            coverage: coverage.coverage,
            coverage_root: coverage.coverage_root,
            ..self.options.clone()
        };
        let resolved = audit_section_context(&base_analysis)?;
        let subanalyses =
            run_audit_subanalyses_in_context(&base_options, &base_analysis, &resolved, pass)?;
        let own_config_unused_code = subanalyses.dead_code.as_ref().and_then(|dead_code| {
            own_config::base_own_config_unused_code(&own_config::BaseOwnConfigInput {
                options: self.options,
                base_analysis: &base_analysis,
                head_run: self.run,
                base_root,
                focus,
                base_results: &dead_code.output.results,
                base_type_aware: dead_code
                    .output
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.type_aware.as_ref()),
            })
        });
        let base_projects = pass
            .run
            .type_aware()
            .ok()
            .filter(|settings| subanalyses.dead_code.is_some() && *settings.enabled.value())
            .map_or_default(|settings| settings.projects.value().clone());
        Ok(ProgrammaticAuditAnalyses {
            subanalyses,
            compared: resolved.compared_dead_code.into_inner().unwrap_or_default(),
            config: self.config,
            base_projects,
            own_config_unused_code,
        })
    }
}

/// The typed analyses of one audit side. `config` is the head config, which
/// decides severities and styling gates.
struct ProgrammaticAuditAnalyses<'a> {
    subanalyses: AuditSubanalyses,
    compared: ComparedDeadCode,
    config: &'a ResolvedConfig,
    base_projects: Vec<PathBuf>,
    /// Unused-code keys of a base side under the config of the base commit.
    own_config_unused_code: Option<crate::audit::audit_run::OwnConfigKeys>,
}

impl AuditAnalyses for ProgrammaticAuditAnalyses<'_> {
    fn view(&self) -> AuditAnalysesView<'_> {
        let AuditSubanalyses {
            dead_code,
            duplication,
            complexity,
        } = &self.subanalyses;
        AuditAnalysesView {
            dead_code: dead_code.as_ref().map(|dead_code| DeadCodeView {
                results: &dead_code.output.results,
                config: self.config,
                root: &dead_code.root,
                type_aware: dead_code
                    .output
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.type_aware.as_ref()),
                syntactic_keys: self.compared.syntactic_keys.as_ref(),
                hidden: self.compared.hidden.as_ref(),
                other_workspace_moves: self.compared.other_workspace_moves.as_ref(),
                public_api: None,
                public_api_consumers: None,
                public_api_signatures: None,
                public_api_signatures_fell_back: false,
                own_config_unused_code: self.own_config_unused_code.as_ref(),
                critical_entries: None,
            }),
            duplication: duplication.as_ref().map(|duplication| DuplicationView {
                range_marker_problems: &duplication.output.report.range_marker_problems,
                ignored_groups: &duplication.ignored_clone_groups,
                clone_groups: duplication
                    .output
                    .report
                    .clone_groups
                    .iter()
                    .map(|group| &group.group)
                    .collect(),
                root: &duplication.root,
                duplication_percentage: duplication.output.report.stats.duplication_percentage,
                threshold: duplication.threshold,
                config: self.config,
            }),
            health: complexity.as_ref().map(|complexity| HealthView {
                report: &complexity.report,
                root: &complexity.root,
                config: self.config,
                branching: None,
                split_facts: Some(&complexity.split_facts),
            }),
        }
    }

    fn dead_code_results_mut(&mut self) -> Option<&mut AnalysisResults> {
        self.subanalyses
            .dead_code
            .as_mut()
            .map(|dead_code| &mut dead_code.output.results)
    }

    fn range_marker_problems_mut(
        &mut self,
    ) -> &mut [fallow_types::duplication::RangeMarkerFinding] {
        self.subanalyses
            .duplication
            .as_mut()
            .map_or(&mut [], |d| &mut d.output.report.range_marker_problems)
    }

    fn health_report_mut(&mut self) -> Option<&mut fallow_output::HealthReport> {
        self.subanalyses
            .complexity
            .as_mut()
            .map(|complexity| &mut complexity.report)
    }

    fn base_project_paths(&self) -> Vec<PathBuf> {
        self.base_projects.clone()
    }

    fn record_type_aware_warning(&mut self, warning: &str) {
        if let Some(meta) = self
            .subanalyses
            .dead_code
            .as_mut()
            .and_then(|dead_code| dead_code.output.meta.as_mut())
            .and_then(|meta| meta.type_aware.as_mut())
        {
            meta.warnings.push(warning.to_owned());
            meta.warning_count = meta.warnings.len();
        }
    }

    fn record_dead_code_diagnostic(&mut self, diagnostic: WorkspaceDiagnostic) {
        if let Some(dead_code) = self.subanalyses.dead_code.as_mut() {
            dead_code.output.workspace_diagnostics.push(diagnostic);
        }
    }
}

/// A selection without any domain is an error, as in `fallow audit`.
fn reject_empty_selection(options: &AuditOptions) -> ProgrammaticResult<()> {
    if options.dead_code == Some(false)
        && options.health == Some(false)
        && options.duplication == Some(false)
    {
        return Err(ProgrammaticError::new(run::AUDIT_NO_ANALYSIS_MESSAGE, 2)
            .with_code("FALLOW_AUDIT_NO_ANALYSIS")
            .with_context("audit"));
    }
    Ok(())
}

/// Set the audit fields of each clone group: the `introduced-clone-group`
/// severity, and with a base comparison, the introduced flag, the demotion
/// reason, the region and the instance `added` marks.
fn annotate_audit_duplication(
    duplication: Option<
        &mut fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>,
    >,
    base: Option<&crate::audit::audit_keys::AuditComparison>,
    config: &ResolvedConfig,
) {
    let Some(duplication) = duplication else {
        return;
    };
    let report = &mut duplication.output.report;
    for finding in &mut report.clone_groups {
        finding.effective_severity =
            crate::audit::audit_run::clone_group_effective_severity(config, &finding.group);
    }
    let Some(comparison) = base else {
        return;
    };
    for ((group, introduced), demoted) in report
        .clone_groups
        .iter_mut()
        .zip(comparison.duplication.introduced())
        .zip(comparison.duplication.demoted())
    {
        group.introduced = Some(AuditIntroduced(introduced));
        group.demotion_reason =
            demoted.then_some(fallow_output::duplication_output::CloneDemotionReason::NoAddedLines);
    }
    comparison.dupe_regions.annotate_payload(report);
}

/// Record the configured baseline for each analysis of the head pass.
fn load_audit_baselines(
    resolved: &ProgrammaticAnalysisContext,
    run: &ResolvedRun,
    options: &AuditOptions,
) -> ProgrammaticResult<()> {
    super::config_baselines::load_run_baselines(
        resolved,
        run.config(),
        super::config_baselines::BaselineLoad {
            readers: super::config_baselines::BaselineReaders {
                dead_code: options.dead_code != Some(false),
                health: options.health != Some(false),
                duplication: options.duplication != Some(false),
            },
            explicit_dead_code: None,
        },
    )
}

fn validate_audit_api_options(options: &AuditOptions) -> ProgrammaticResult<()> {
    options.analysis.gates.validate_selection()?;
    if let Err(err) =
        crate::health::validate_coverage_root_absolute(options.coverage_root.as_deref())
    {
        return Err(ProgrammaticError::new(err, 2)
            .with_code("FALLOW_INVALID_COVERAGE_ROOT")
            .with_context("audit.coverageRoot"));
    }
    Ok(())
}

pub fn analysis_options_for_audit(options: &AuditOptions, base_ref: &str) -> AnalysisOptions {
    let production_override = options
        .analysis
        .production_override
        .or_else(|| options.production.then_some(true));
    AnalysisOptions {
        changed_since: Some(base_ref.to_string()),
        production: production_override.unwrap_or(options.production),
        production_override,
        ..options.analysis.clone()
    }
}

/// The run of one audit side, with the selection and the production options
/// of `options`. The source of the mode names the option of the caller, not
/// the value that [`analysis_options_for_audit`] folds `production` into.
pub fn resolve_audit_run(
    options: &AuditOptions,
    analysis: &AnalysisOptions,
) -> ProgrammaticResult<ResolvedRun> {
    let mut analysis = analysis.clone();
    analysis.production_override = options.analysis.production_override;
    resolve_route_run(
        &analysis,
        &ProgrammaticEntry::Audit {
            dead_code: options.dead_code,
            duplication: options.duplication,
            health: options.health,
            production: options.production,
            production_dead_code: options.production_dead_code,
            production_health: options.production_health,
            production_duplication: options.production_duplication,
        },
        RouteSettings {
            include_entry_exports: options.include_entry_exports,
            audit_base: crate::programmatic::run::named_audit_base(options),
        },
    )
}

/// The head config, which decides severities and styling gates: the config
/// of the dead-code analysis, else of the first analysis that runs.
fn head_config(run: &ResolvedRun) -> ProgrammaticResult<&ResolvedConfig> {
    [
        PlannedAnalysis::DeadCode,
        PlannedAnalysis::Health,
        PlannedAnalysis::Duplication,
    ]
    .into_iter()
    .find_map(|analysis| match run.analysis(analysis) {
        AnalysisSlot::Runs(runnable) => Some(runnable.config()),
        AnalysisSlot::Skipped { .. } => None,
    })
    .ok_or_else(|| {
        ProgrammaticError::new(run::AUDIT_NO_ANALYSIS_MESSAGE, 2)
            .with_code("FALLOW_AUDIT_NO_ANALYSIS")
            .with_context("audit")
    })
}

/// The facts of an audit run that do not depend on its comparison.
struct AuditRunFacts {
    changed_files_count: usize,
    stale_gate: StaleBaselineGate,
    skipped: Vec<fallow_output::SkippedAnalysis>,
}

fn empty_audit_output(
    options: &AuditOptions,
    base: ResolvedAuditBase,
    root: &Path,
    start: Instant,
    facts: AuditRunFacts,
) -> AuditProgrammaticOutput<EngineCloneMetadata> {
    let side = if base.is_head_of_shallow_clone(root) {
        AuditBase::Missing
    } else {
        AuditBase::Compared
    };
    let output = AuditProgrammaticOutput {
        gate_outcomes: None,
        exit_code: 0,
        verdict: AuditVerdict::Pass,
        summary: AuditSummary {
            dead_code_findings: 0,
            dead_code_has_errors: false,
            dead_code_skipped: options.dead_code == Some(false),
            complexity_skipped: options.health == Some(false),
            duplication_skipped: options.duplication == Some(false),
            complexity_findings: 0,
            max_cyclomatic: None,
            duplication_clone_groups: 0,
            invalid_suppression_marker_findings: 0,
            invalid_threshold_override_findings: 0,
        },
        attribution: AuditAttribution {
            gate: options.gate.unwrap_or_default(),
            worsened: options.worsened.unwrap_or_default(),
            ..AuditAttribution::default()
        },
        changed_files_count: facts.changed_files_count,
        base_ref: base.git_ref,
        base_description: base.description,
        head_sha: repo_refs::short_head_sha(root),
        elapsed: start.elapsed(),
        base_snapshot_skipped: None,
        base_snapshot: None,
        dead_code: None,
        duplication: None,
        complexity: None,
        diff_risk: fallow_output::DiffRiskReport::default(),
        cleared_complexity: None,
        workspace_changes: fallow_output::WorkspaceChangesReport::default(),
        next_steps: Vec::new(),
        skipped: facts.skipped,
        telemetry_analysis_run_id: None,
    };
    finish_audit(options, output, facts.stale_gate, side)
}

struct AuditSubanalyses {
    /// `None` when the audit skips the dead-code domain.
    dead_code: Option<fallow_output::runtime_output::DeadCodeProgrammaticOutput>,
    /// `None` when the audit skips the duplication domain.
    duplication:
        Option<fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>>,
    /// `None` when the audit skips the health domain.
    complexity: Option<fallow_output::runtime_output::HealthProgrammaticOutput>,
}

struct AuditSubanalysisOptions {
    dead_code: DeadCodeOptions,
    duplication: DuplicationOptions,
    complexity: ComplexityOptions,
}

fn audit_subanalysis_options(
    options: &AuditOptions,
    analysis: &AnalysisOptions,
    coverage_relocated: bool,
) -> AuditSubanalysisOptions {
    // Only the audit verdict counts warnings. Both sides must report the
    // configured severity so inherited and advisory findings stay advisory.
    let mut section = analysis.clone();
    section.gates.fail_on_findings = false;
    AuditSubanalysisOptions {
        dead_code: DeadCodeOptions {
            finding_ids: Vec::new(),
            analysis: section.clone(),
            selection: Selection::Default,
            files: Vec::new(),
            include_entry_exports: options.include_entry_exports,
            show_cascade: options.show_cascade,
        },
        duplication: DuplicationOptions {
            analysis: section.clone(),
            ..DuplicationOptions::default()
        },
        complexity: ComplexityOptions {
            runtime_coverage: options.runtime_coverage.clone().map(|path| {
                crate::health::RuntimeCoverageOptions {
                    path,
                    min_invocations_hot: options.min_invocations_hot,
                    min_observation_volume: None,
                    low_traffic_threshold: None,
                }
            }),
            analysis: section,
            max_crap: options.max_crap,
            flags: fallow_types::flag_set!(ComplexityFlags {
                AUDIT_NEW_ONLY: options.gate.unwrap_or_default()
                    == fallow_config::AuditGate::NewOnly,
                COMPLEXITY: true,
                CSS: options.css.unwrap_or(true),
                CSS_DEEP: options.css.unwrap_or(true) && options.css_deep.unwrap_or(true),
                COVERAGE_RELOCATED: coverage_relocated,
            }),
            coverage: options.coverage.clone(),
            coverage_root: options.coverage_root.clone(),
            ..ComplexityOptions::default()
        },
    }
}

/// Resolve the context of one audit side or section.
///
/// Audit compares head and base findings against its own changed files, so it
/// owns the change scope. No section reads `workspaces.changedSince`: the base
/// snapshot may not be a Git repository, and a package map that hid a base
/// finding would report the head finding as introduced.
fn audit_section_context(
    analysis: &AnalysisOptions,
) -> ProgrammaticResult<ProgrammaticAnalysisContext> {
    Ok(resolve_programmatic_analysis_context(analysis)?
        .with_change_scope_owner(ChangeScopeOwner::CallerComparingWithBase))
}

/// The context and the run of one audit side.
#[derive(Clone, Copy)]
struct AuditSide<'a> {
    resolved: &'a ProgrammaticAnalysisContext,
    run: &'a ResolvedRun,
    snapshot: fallow_config::AnalysisSnapshot,
}

impl AuditSide<'_> {
    const fn is_base(self) -> bool {
        self.snapshot.is_base()
    }
}

fn run_audit_subanalyses_in_context(
    options: &AuditOptions,
    analysis: &AnalysisOptions,
    resolved: &ProgrammaticAnalysisContext,
    pass: AuditPass<'_>,
) -> ProgrammaticResult<AuditSubanalyses> {
    use crate::programmatic::CombinedPlan;
    let side = AuditSide {
        resolved,
        run: pass.run,
        snapshot: pass.files.snapshot(),
    };
    let changed_files = pass.files.focus();
    let mut subanalysis_options = audit_subanalysis_options(options, analysis, side.is_base());
    type_aware_config::resolve_for_host(&mut subanalysis_options.dead_code.analysis, side.run)?;

    // A partial selection runs each chosen domain on its own; the shared
    // sessions below assume all three domains.
    let dead_code = pass.plan.contains(CombinedPlan::CHECK);
    let health = options.health != Some(false);
    let duplication = pass.plan.contains(CombinedPlan::DUPLICATION);
    if !(dead_code && health && duplication) {
        return Ok(AuditSubanalyses {
            dead_code: dead_code
                .then(|| {
                    run_dead_code_for_audit_in_context(
                        &subanalysis_options.dead_code,
                        side.resolved,
                        side.run,
                        changed_files,
                    )
                })
                .transpose()?,
            duplication: duplication
                .then(|| {
                    run_duplication_in_context(
                        &subanalysis_options.duplication,
                        side.resolved,
                        side.run,
                    )
                })
                .transpose()?,
            complexity: health
                .then(|| {
                    run_health_in_run(
                        &subanalysis_options.complexity,
                        side.resolved,
                        side.run,
                        None,
                    )
                })
                .transpose()?,
        });
    }

    if pass.plan.contains(CombinedPlan::SHARE_HEALTH)
        && pass.plan.contains(CombinedPlan::SHARE_DUPLICATION)
    {
        return run_shared_project_audit_subanalyses(&subanalysis_options, side, changed_files);
    }

    if pass.plan.contains(CombinedPlan::SHARE_HEALTH) {
        return run_shared_dead_code_health_audit_subanalyses(
            &subanalysis_options,
            side,
            changed_files,
        );
    }

    if pass.plan.contains(CombinedPlan::SHARE_DUPLICATION) {
        return run_shared_dead_code_duplication_audit_subanalyses(
            &subanalysis_options,
            side,
            changed_files,
        );
    }

    let dead_code = run_dead_code_for_audit_in_context(
        &subanalysis_options.dead_code,
        side.resolved,
        side.run,
        changed_files,
    )?;
    Ok(AuditSubanalyses {
        dead_code: Some(dead_code),
        duplication: Some(run_duplication_in_context(
            &subanalysis_options.duplication,
            side.resolved,
            side.run,
        )?),
        complexity: Some(run_health_in_run(
            &subanalysis_options.complexity,
            side.resolved,
            side.run,
            None,
        )?),
    })
}

fn run_shared_project_audit_subanalyses(
    options: &AuditSubanalysisOptions,
    side: AuditSide<'_>,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<AuditSubanalyses> {
    side.resolved.install(|| {
        let session =
            super::dead_code::load_dead_code_session(&options.dead_code, side.resolved, side.run)?;
        run_all_audit_subanalyses_with_project_artifacts(options, side, &session, changed_files)
    })
}

fn run_shared_dead_code_health_audit_subanalyses(
    options: &AuditSubanalysisOptions,
    side: AuditSide<'_>,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<AuditSubanalyses> {
    side.resolved.install(|| {
        let session =
            super::dead_code::load_dead_code_session(&options.dead_code, side.resolved, side.run)?;
        let (dead_code, complexity) = run_dead_code_and_health_with_session(
            &options.dead_code,
            &options.complexity,
            side.resolved,
            &session,
            changed_files,
        )?;
        Ok(AuditSubanalyses {
            dead_code: Some(dead_code),
            duplication: Some(run_duplication_in_context(
                &options.duplication,
                side.resolved,
                side.run,
            )?),
            complexity: Some(complexity),
        })
    })
}

fn run_shared_dead_code_duplication_audit_subanalyses(
    options: &AuditSubanalysisOptions,
    side: AuditSide<'_>,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<AuditSubanalyses> {
    side.resolved.install(|| {
        let session =
            super::dead_code::load_dead_code_session(&options.dead_code, side.resolved, side.run)?;
        let output =
            run_dead_code_and_duplication_with_project_artifacts(ProjectArtifactAuditInput {
                dead_code_options: &options.dead_code,
                duplication_options: &options.duplication,
                resolved: side.resolved,
                session: &session,
                changed_files,
                retain_dead_code_artifacts: false,
                retain_duplication_artifacts: false,
            })?;
        Ok(AuditSubanalyses {
            dead_code: Some(output.dead_code),
            duplication: Some(output.duplication),
            complexity: Some(run_health_in_run(
                &options.complexity,
                side.resolved,
                side.run,
                None,
            )?),
        })
    })
}

struct ProjectArtifactAuditOutput {
    dead_code: fallow_output::runtime_output::DeadCodeProgrammaticOutput,
    duplication: fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>,
    dead_code_artifacts: Option<DeadCodeAnalysisArtifacts>,
    duplication_artifacts: Option<crate::duplication::DuplicationReport>,
}

fn run_dead_code_and_duplication_with_project_artifacts(
    input: ProjectArtifactAuditInput<'_>,
) -> ProgrammaticResult<ProjectArtifactAuditOutput> {
    let duplication_config = super::duplication::build_duplication_config(
        input.duplication_options,
        &input.session.config().duplication,
    )?;
    let section_start = Instant::now();
    let project = input
        .session
        .analyze_project_with_artifacts(
            &duplication_config,
            ProjectAnalysisArtifactOptions {
                retain_complexity_artifacts: input.retain_dead_code_artifacts,
                retain_graph: input.retain_dead_code_artifacts,
                changed_files: input.changed_files.cloned(),
                collect_source_fingerprints: false,
                source_hashes: crate::project_analysis::SourceHashes::WithGraph,
            },
        )
        .map_err(|err| {
            super::dead_code::map_engine_error(
                &err,
                "audit analysis failed",
                "FALLOW_AUDIT_FAILED",
                "audit",
            )
        })?;
    let duplication_artifacts = input
        .retain_duplication_artifacts
        .then(|| project.duplication.clone());
    let dead_code = super::dead_code::run_dead_code_from_artifacts(
        input.dead_code_options,
        input.resolved,
        input.session,
        project.dead_code,
        super::dead_code::SessionDeadCodeRun {
            changed_files: input.changed_files,
            start: section_start,
        },
    )?;
    let duplication = super::duplication::run_duplication_report_with_session(
        input.duplication_options,
        input.resolved,
        input.session,
        super::duplication::DuplicationRunReport {
            command: fallow_config::CommandKind::Audit,
            report: project.duplication,
            ignored_clone_groups: project.ignored_clone_groups,
            default_ignore_skips: project.default_ignore_skips,
            focused_on_changed_files: input.changed_files.is_some(),
            // The dead-code section of this run states them.
            source_problems: None,
        },
        // Audit attributes clone groups against its own changed files.
        &ChangeScope::default(),
        section_start,
    )?;
    let super::dead_code::DeadCodeProgrammaticRunWithArtifacts {
        output: dead_code,
        artifacts,
    } = dead_code;
    let dead_code_artifacts = input.retain_dead_code_artifacts.then_some(artifacts);
    Ok(ProjectArtifactAuditOutput {
        dead_code,
        duplication,
        dead_code_artifacts,
        duplication_artifacts,
    })
}

#[derive(Clone, Copy)]
struct ProjectArtifactAuditInput<'a> {
    dead_code_options: &'a DeadCodeOptions,
    duplication_options: &'a DuplicationOptions,
    resolved: &'a ProgrammaticAnalysisContext,
    session: &'a AnalysisSession,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    retain_dead_code_artifacts: bool,
    retain_duplication_artifacts: bool,
}

fn run_all_audit_subanalyses_with_project_artifacts(
    options: &AuditSubanalysisOptions,
    side: AuditSide<'_>,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<AuditSubanalyses> {
    let retain_dead_code_artifacts =
        health_may_consume_dead_code_artifacts(&options.complexity, session.config());
    let retain_duplication_artifacts = health_may_consume_duplication_report(&options.complexity);
    let output = run_dead_code_and_duplication_with_project_artifacts(ProjectArtifactAuditInput {
        dead_code_options: &options.dead_code,
        duplication_options: &options.duplication,
        resolved: side.resolved,
        session,
        changed_files,
        retain_dead_code_artifacts,
        retain_duplication_artifacts,
    })?;
    let complexity = run_health_with_session_artifacts(
        &options.complexity,
        side.resolved,
        session,
        changed_files,
        HealthInputs {
            dead_code: output.dead_code_artifacts,
            duplication: output.duplication_artifacts.map(std::sync::Arc::new),
            type_coupling: None,
        },
    )?;
    Ok(AuditSubanalyses {
        dead_code: Some(output.dead_code),
        duplication: Some(output.duplication),
        complexity: Some(complexity),
    })
}

fn run_dead_code_and_health_with_session(
    dead_code_options: &DeadCodeOptions,
    complexity_options: &ComplexityOptions,
    resolved: &ProgrammaticAnalysisContext,
    session: &AnalysisSession,
    changed_files: Option<&FxHashSet<PathBuf>>,
) -> ProgrammaticResult<(
    fallow_output::runtime_output::DeadCodeProgrammaticOutput,
    fallow_output::runtime_output::HealthProgrammaticOutput,
)> {
    let reuse_dead_code_artifacts =
        health_may_consume_dead_code_artifacts(complexity_options, session.config());
    let (dead_code, dead_code_artifacts) = if reuse_dead_code_artifacts {
        let dead_code = super::dead_code::run_dead_code_with_session_artifacts(
            dead_code_options,
            resolved,
            session,
            super::dead_code::ResultFamily::All,
            super::dead_code::SessionDeadCodeRun {
                changed_files,
                start: Instant::now(),
            },
        )?;
        (dead_code.output, Some(dead_code.artifacts))
    } else {
        let output = super::dead_code::run_dead_code_with_session(
            dead_code_options,
            resolved,
            session,
            changed_files,
            super::dead_code::ResultFamily::All,
            Instant::now(),
        )?;
        (output, None)
    };
    let complexity = run_health_with_session_artifacts(
        complexity_options,
        resolved,
        session,
        changed_files,
        HealthInputs {
            dead_code: dead_code_artifacts,
            duplication: None,
            type_coupling: None,
        },
    )?;
    Ok((dead_code, complexity))
}

fn audit_next_steps(
    dead_code: Option<&fallow_output::runtime_output::DeadCodeProgrammaticOutput>,
    complexity: Option<&fallow_output::runtime_output::HealthProgrammaticOutput>,
) -> Vec<NextStep> {
    let input = fallow_output::build_audit_next_steps_input(
        dead_code.map(|dead_code| (&dead_code.output.results, dead_code.root.as_path())),
        complexity.map(|complexity| &complexity.report),
        crate::programmatic::next_steps::suggestions_enabled(),
    );
    build_audit_next_steps(&input)
}

#[path = "audit_config_options.rs"]
mod config_options;
use config_options::options_with_audit_config;

#[path = "audit_own_config.rs"]
mod own_config;

#[cfg(test)]
pub(super) fn run_fixture_audit(
    options: &AuditOptions,
) -> ProgrammaticResult<AuditProgrammaticOutput<EngineCloneMetadata>> {
    crate::thread_pool::in_audit_pool(|| run_audit(options))
}

#[cfg(test)]
#[path = "audit_orphaned_tests.rs"]
mod orphaned_tests;

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
