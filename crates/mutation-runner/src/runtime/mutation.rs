//! Orchestration entry points of mutation testing for CLI, MCP and NAPI.
//!
//! [`plan_mutation`] runs only the static half and never executes user code.
//! [`run_mutation`] plans through the engine, then runs the tests of the
//! project against each planned mutant through the embedded companion.

use crate::mutation::report::CompletionFactsFlags;
use crate::mutation::scheduler::ScheduleConfigFlags;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fallow_engine::mutation::{
    MutationPlan, MutationPlanRequest, PlanChoice, plan_mutations_for_session_with,
};
use fallow_engine::session::AnalysisSession;
use fallow_output::{
    MutationCacheOutput, MutationPlanOutput, MutationPlanSchemaVersion, MutationReport,
    MutationResumeOutput, MutationRunnerOutput, MutationRuntimeOutput, MutationSchemaVersion,
    MutationScopeKind, MutationScopeOutput, MutationTimings, MutationUnmatchedPath,
    MutationWorkerChecks, MutationWorkerModeUse, MutationWorkerModes, MutationWorktreeCheck,
};
use fallow_types::envelope::ElapsedMs;
use rustc_hash::FxHashSet;

use super::mutation_after_run::{reverted_section, scored_results};
pub(super) use super::mutation_authored::schedule_plan;
use super::mutation_authored::{guard_mutant_ids, has_unretried, validated_authored, write_run};
use super::mutation_cache::{dry_run_cache, key_files, open_result_cache, store_results};
use super::mutation_observe::{ObservePass, observe_pass};
use super::mutation_record::record_and_search;
use super::mutation_runner_options::{runner_config, runner_projects};
use super::mutation_test_run_facts::TestRunFacts;
use super::mutation_witness::WitnessSearch;
use crate::ProgrammaticError;
use crate::analysis_context::{AnalysisContext, resolve_context};
use crate::mutation::DryRunScope;
use crate::mutation::authored_run_dir::{AuthoredRunDir, sweep_authored};
use crate::mutation::companion::{COMPANION_FILES, install};
use crate::mutation::discovery::{JsRuntime, discover_runtime};
use crate::mutation::ignore_cache_dir;
use crate::mutation::journal::{JOURNAL_FORMAT, Journal, JournalHeader, JournalMismatch};
use crate::mutation::manifest::{Manifest, RunnerRange, manifest};
use crate::mutation::node_args::node_test_args;
use crate::mutation::protocol::{InitOptions, InitRequest};
use crate::mutation::recorded_args::RecordPass;
use crate::mutation::report::{
    CompletionFacts, baseline_failures, completion, function_results, issues, kebab, plan_counts,
    plan_files, plan_mutants, skipped_files, skipped_tests_issue, tool_version, unmatched_paths,
};
use crate::mutation::result_cache::ResultCache;
use crate::mutation::run_dir::{RunDir, RunFile};
use crate::mutation::runner_select::{Runner, select_runner};
use crate::mutation::runner_version::{plan_runner, runner_version_help};
use crate::mutation::scheduler::clock::SystemClock;
use crate::mutation::scheduler::modes::ModeUse;
use crate::mutation::scheduler::{
    OutcomeJournal, ScheduleConfig, ScheduleError, ScheduleIssue, ScheduleOutcome,
    run_schedule_with_progress, with_listed_test_files,
};
use crate::mutation::setup_timeout::longer_setup_timeout;
use crate::mutation::transport::ProcessSpawner;
use crate::mutation::worktree::{Exclusions, WorktreeSnapshot, canonical_path, snapshot};
use crate::mutation::{
    MutationProgress, MutationProgressSink, MutationRunOptions, MutationRunScope,
};

pub(super) type ProgrammaticResult<T> = Result<T, ProgrammaticError>;

/// The default timeout of `init` and the dry run (`protocol.md` section 8).
pub(super) const DEFAULT_RUNNER_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) fn mutation_error(code: &str, message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2).with_code(code)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a run lasts far less than 2^64 milliseconds"
)]
pub(super) const fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

fn validate(options: &MutationRunOptions) -> ProgrammaticResult<()> {
    if options.concurrency == Some(0) {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "the mutation concurrency must be at least 1",
        )
        .with_context("mutation.concurrency"));
    }
    if options.max_mutants == Some(0) {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "the mutant limit must be at least 1",
        )
        .with_context("mutation.maxMutants"));
    }
    if options.mutants_per_line == Some(0) {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "the mutants per line limit must be at least 1",
        )
        .with_context("mutation.mutantsPerLine"));
    }
    if options.kill_matrix && !options.kill_matrix_targets.is_empty() {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "the full kill matrix and the kill matrix for targets are exclusive; pass only one of them",
        ));
    }
    if options.kill_matrix_full && options.kill_matrix_targets.is_empty() {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "--kill-matrix-full needs at least one --kill-matrix-for target",
        ));
    }
    if options
        .kill_matrix_targets
        .iter()
        .any(|target| target.trim().is_empty())
    {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "a kill matrix target must name a test file or a test id",
        ));
    }
    if options.time_budget.is_some_and(|budget| budget.is_zero())
        || options
            .runner_timeout
            .is_some_and(|timeout| timeout.is_zero())
    {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "a mutation time limit must be more than zero",
        ));
    }
    if options
        .time_budget
        .is_some_and(|budget| Instant::now().checked_add(budget).is_none())
        || options
            .runner_timeout
            .is_some_and(|timeout| Instant::now().checked_add(timeout).is_none())
    {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "a mutation time limit is too large for the system clock",
        ));
    }
    super::mutation_divergence::validate_divergences(options)
}

/// The separator between the file and the name in a runner test id.
const TEST_ID_SEPARATOR: &str = "::";

/// A `--kill-matrix-for` target in the form of the runner test ids: the file
/// part is root-relative, with forward slashes and no leading `./`. The name
/// after the first `::` stays as given.
fn normalize_target(root: &Path, target: &str) -> String {
    let (file, name) = target
        .split_once(TEST_ID_SEPARATOR)
        .map_or((target, None), |(file, name)| (file, Some(name)));
    let file = file.trim();
    let path = Path::new(file);
    let relative = if path.is_absolute() {
        let canonical_root = root.canonicalize().ok();
        path.strip_prefix(root)
            .ok()
            .or_else(|| {
                canonical_root
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
            })
            .map_or_else(|| file.to_owned(), |rel| rel.to_string_lossy().into_owned())
    } else {
        file.to_owned()
    };
    let relative = relative.replace('\\', "/");
    let mut trimmed = relative.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    let relative = trimmed.to_owned();
    match name {
        Some(name) => format!("{relative}{TEST_ID_SEPARATOR}{name}"),
        None => relative,
    }
}

/// `options` with each `--kill-matrix-for` target normalized and without
/// duplicates. `None` outside target mode. A target whose file part is empty
/// after normalization, for example `./`, is an error.
fn with_normalized_targets(
    options: &MutationRunOptions,
    root: &Path,
) -> ProgrammaticResult<Option<MutationRunOptions>> {
    if options.kill_matrix_targets.is_empty() {
        return Ok(None);
    }
    let mut targets: Vec<String> = Vec::new();
    for raw in &options.kill_matrix_targets {
        let target = normalize_target(root, raw);
        if target.is_empty() || target.starts_with(TEST_ID_SEPARATOR) {
            return Err(mutation_error(
                "FALLOW_INVALID_MUTATION_OPTIONS",
                format!("the kill matrix target `{raw}` names no test file"),
            ));
        }
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    Ok(Some(MutationRunOptions {
        kill_matrix_targets: targets,
        ..options.clone()
    }))
}

/// The targets in sorted order, so that the order of the flags does not make
/// a resume mismatch.
fn sorted_targets(targets: &[String]) -> Vec<String> {
    let mut sorted = targets.to_vec();
    sorted.sort();
    sorted
}

/// The kill matrix mode of the report.
fn kill_matrix_mode<'a>(
    options: &'a MutationRunOptions,
    outcome: Option<&'a ScheduleOutcome>,
) -> crate::mutation::kill_matrix::Mode<'a> {
    use crate::mutation::kill_matrix::Mode;
    if !options.kill_matrix_targets.is_empty() {
        return Mode::Targets {
            requested: &options.kill_matrix_targets,
            resolved: outcome.map_or(&[], |outcome| outcome.targets.as_slice()),
            full: options.kill_matrix_full,
        };
    }
    if options.kill_matrix {
        Mode::Full {
            duplicate_ids: outcome.map_or(&[], |outcome| outcome.duplicate_test_ids.as_slice()),
        }
    } else {
        Mode::Disabled
    }
}

/// Loads the analysis session of a mutation run. `operators` is the
/// operator list of the options, `None` when the options name none.
fn load_session(
    analysis: &crate::AnalysisOptions,
    operators: Option<&[fallow_engine::mutation::Operator]>,
) -> ProgrammaticResult<AnalysisSession> {
    let run =
        crate::run::resolve_programmatic_run(analysis, &crate::run::ProgrammaticEntry::Mutation)?;
    let dead_code = crate::run::runnable(&run, fallow_config::PlannedAnalysis::DeadCode)?;
    let config = dead_code.config();
    // The constant-parameter hint needs findings for negate-condition survivors.
    let negates = match operators {
        Some(operators) => operators.contains(&fallow_engine::mutation::Operator::NegateCondition),
        None => config.mutation.operators.as_ref().is_none_or(|names| {
            names.iter().any(|name| {
                name.as_str() == fallow_engine::mutation::Operator::NegateCondition.as_str()
            })
        }),
    };
    let rules =
        (negates && config.rules.constant_parameters == fallow_config::Severity::Off).then(|| {
            fallow_config::RulesConfig {
                constant_parameters: fallow_config::Severity::Warn,
                ..config.rules.clone()
            }
        });
    Ok(
        dead_code.open_session_adjusted(crate::run::SessionAdjustments {
            // The plan excludes mutants in top-level side-effect sinks.
            security_facts_requested: true,
            rules,
            ..Default::default()
        }),
    )
}

fn scope_output(options: &MutationRunOptions, base_ref: Option<String>) -> MutationScopeOutput {
    MutationScopeOutput {
        kind: match options.scope {
            MutationRunScope::Changed { .. } => MutationScopeKind::Changed,
            MutationRunScope::All => MutationScopeKind::All,
            MutationRunScope::Paths(_) => MutationScopeKind::Paths,
        },
        base_ref,
    }
}

/// The operators of the `mutation.operators` config key. The CLI and MCP
/// callers pass `None` when the user names no operator, so both apply this
/// one rule.
fn config_operators(
    session: &AnalysisSession,
) -> ProgrammaticResult<Option<Vec<fallow_engine::mutation::Operator>>> {
    let Some(names) = &session.config().mutation.operators else {
        return Ok(None);
    };
    names
        .iter()
        .map(|name| {
            fallow_engine::mutation::Operator::from_name(name.as_str()).ok_or_else(|| {
                mutation_error(
                    "FALLOW_INVALID_MUTATION_OPTIONS",
                    format!("unknown mutation operator `{}`", name.as_str()),
                )
                .with_context("mutation.operators")
            })
        })
        .collect::<ProgrammaticResult<Vec<_>>>()
        .map(Some)
}

pub(super) struct Planned {
    pub(super) resolved: AnalysisContext,
    pub(super) cache_dir: PathBuf,
    /// The test runner, selected from the config value and the first plan.
    pub(super) runner: Runner,
    pub(super) plan: MutationPlan,
    pub(super) base_ref: Option<String>,
    /// The selected runner config file, relative to the project root.
    pub(super) runner_config: Option<String>,
    /// The selected Vitest project names. Empty uses each project.
    pub(super) runner_projects: Vec<String>,
    /// The names of the selected operators. `None` uses the default set.
    pub(super) operators: Option<Vec<String>>,
    /// The `dry_run_cache::shares_modules_key` of a default mode Vitest run.
    pub(super) shares_modules_key: Option<String>,
    /// The `workspaces.patterns` of the config.
    pub(super) workspace_patterns: Vec<String>,
    /// Whether covered static mutants are skipped without running tests.
    pub(super) ignore_static: bool,
}

pub(super) fn plan_for(
    options: &MutationRunOptions,
    before_plan: impl FnOnce(&Path, &Path) -> ProgrammaticResult<()>,
) -> ProgrammaticResult<Planned> {
    plan_with_wraps(options, before_plan, PlanVariant::Run)
}

/// The instrumentation of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanVariant {
    /// The plan of the dry run and the mutant runs, with the reach probes
    /// when reach selection is on.
    Run,
    /// The plan of the record pass, with the argument recording wraps.
    Record,
    /// The plan of the observe pass of `--survivor-causes`, with the
    /// observers of the pure expression sites.
    Observe,
}

/// [`plan_for`] with the extra instrumentation of `variant`. Only the pass
/// of a variant loads its plan: a wrap changes the inferred name of a
/// function value, so the dry run and the mutant runs load the plan without
/// wraps and observers.
pub(super) fn plan_with_wraps(
    options: &MutationRunOptions,
    before_plan: impl FnOnce(&Path, &Path) -> ProgrammaticResult<()>,
    variant: PlanVariant,
) -> ProgrammaticResult<Planned> {
    validate(options)?;
    let resolved = resolve_context(&options.analysis)?;
    let session = load_session(&options.analysis, options.operators.as_deref())?;
    let cache_dir = session.config().cache_dir.clone();
    let workspace_patterns = session.config().workspace_patterns.clone();
    let configured = session.config().mutation.runner;
    before_plan(resolved.root(), &cache_dir)?;
    let (scope, base_ref) = super::mutation_scope::engine_scope(options, &resolved)?;
    let operators = match &options.operators {
        Some(operators) => Some(operators.clone()),
        None => config_operators(&session)?,
    };
    let operator_names = operators.as_deref().map(operator_names);
    let mutation_config = &session.config().mutation;
    // A run of selected mutant ids (a recheck) must run each of them, so it
    // never samples.
    let mutants_per_line = options
        .mutant_ids
        .is_empty()
        .then(|| {
            options
                .mutants_per_line
                .or(mutation_config.mutants_per_line)
        })
        .flatten();
    let mut request = MutationPlanRequest {
        scope,
        operators,
        allow_side_effects: options.allow_side_effects,
        max_mutants: options.max_mutants,
        mutants_per_line,
        function_scope: options.function_scope || mutation_config.function_scope == Some(true),
        skip_component_files: false,
        mutant_ids: (!options.mutant_ids.is_empty())
            .then(|| options.mutant_ids.iter().cloned().collect()),
        record_exports: variant == PlanVariant::Record,
        observe: variant == PlanVariant::Observe,
        dry_run_scope: options.dry_run_scope,
        probes: variant == PlanVariant::Run
            && super::mutation_reach::enabled(options, configured)
            && !super::mutation_reach::yields_to_test_run(options, &cache_dir, resolved.root()),
        base_sources: Arc::new(BTreeMap::new()),
        authored: crate::mutation::authored::requests(&options.authored),
        runner_config: runner_config(options, &session, resolved.root(), Runner::Vitest)
            .ok()
            .flatten(),
    };
    request.base_sources = Arc::new(super::mutation_scope::base_sources(
        resolved.root(),
        &request,
        base_ref.as_deref(),
    )?);
    // The runner decision reads the test files of the first plan, before its
    // probe step. A second plan without the component files keeps that
    // decision.
    let mut selected = None;
    let mut shares_modules_key = None;
    let plan = resolved
        .install(|| {
            plan_mutations_for_session_with(&session, &request, |plan| {
                let runner = select_runner(configured, resolved.root(), &plan.test_files);
                selected = Some(runner);
                let context = (&session, (&resolved, cache_dir.as_path()));
                let (probes, key) = super::mutation_reach::plan_probes(
                    request.probes,
                    options,
                    runner,
                    context,
                    plan,
                );
                shares_modules_key = key;
                PlanChoice {
                    skip_component_files: !runner.loads_component_files(),
                    probes,
                }
            })
        })
        .map_err(|error| mutation_error("FALLOW_MUTATION_PLAN_FAILED", error.to_string()))?;
    let runner =
        selected.unwrap_or_else(|| select_runner(configured, resolved.root(), &plan.test_files));
    let runner_config = runner_config(options, &session, resolved.root(), runner)?;
    let runner_projects = runner_projects(options, &session, runner)?;
    let ignore_static = options
        .ignore_static
        .or(mutation_config.ignore_static)
        .unwrap_or(false);
    Ok(Planned {
        resolved,
        cache_dir,
        runner,
        plan,
        base_ref,
        runner_config,
        runner_projects,
        operators: operator_names,
        shares_modules_key,
        workspace_patterns,
        ignore_static,
    })
}

/// Builds the static mutation plan. It runs no user code.
///
/// # Errors
///
/// Returns an error for invalid options, a base ref that does not resolve,
/// or a failed analysis.
pub fn plan_mutation(options: &MutationRunOptions) -> ProgrammaticResult<MutationPlanOutput> {
    if !options.authored.is_empty() {
        return Err(crate::mutation::authored::authored_error(
            "authored mutants need a run; a plan runs no mutant",
        ));
    }
    super::mutation_divergence::refuse_in_plan(options)?;
    let started = Instant::now();
    let planned = plan_for(options, |_, _| Ok(()))?;
    let plan = &planned.plan;
    Ok(MutationPlanOutput {
        id_epoch: plan.id_epoch,
        schema_version: MutationPlanSchemaVersion::V1,
        version: tool_version(),
        elapsed_ms: ElapsedMs(millis(started.elapsed())),
        scope: scope_output(options, planned.base_ref.clone()),
        counts: plan_counts(plan),
        mutants: plan_mutants(plan),
        files: plan_files(plan),
        test_files: plan.test_files.clone(),
        no_test_files: plan.no_test_files,
        framework_config_checked: plan.framework_config_checked,
        skipped_files: skipped_files(plan),
        unmatched_paths: unmatched_paths(plan),
        unmatched_path_reasons: unmatched_path_reasons(plan, planned.resolved.root()),
        runner: plan_runner(planned.runner, planned.resolved.root())
            .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?,
    })
}

fn unsafe_cache_dir(message: String) -> ProgrammaticError {
    mutation_error("FALLOW_MUTATION_UNSAFE_CACHE_DIR", message)
        .with_help(
            "set FALLOW_CACHE_DIR, or cache.dir inside the project, to a directory that holds no project file, such as .fallow",
        )
        .with_context("cache.dir")
}

/// Refuses a cache directory that is the root or a directory above it. The
/// worktree check leaves the mutation cache out, and the analysis writes a
/// `.gitignore` that ignores the whole cache directory, so such a cache
/// directory hides each stray write from the check. Also refuses a symlink on
/// the way to the mutation run directories that leaves the project (see
/// [`crate::mutation::check_cache_links`]).
pub(super) fn guard_cache_dir(root: &Path, cache_dir: &Path) -> ProgrammaticResult<()> {
    if canonical_path(root).starts_with(canonical_path(cache_dir)) {
        return Err(unsafe_cache_dir(format!(
            "the cache directory `{}` is the project root or a directory above it, so the worktree check cannot see stray writes",
            cache_dir.display()
        )));
    }
    crate::mutation::check_cache_links(root, cache_dir)
        .map_err(|error| unsafe_cache_dir(error.to_string()))
}

/// Refuses a cache directory that holds a planned source or test file.
fn guard_cache_holds_no_planned_file(
    root: &Path,
    cache_dir: &Path,
    plan: &MutationPlan,
) -> ProgrammaticResult<()> {
    let root = canonical_path(root);
    let cache = canonical_path(cache_dir);
    let inside = plan
        .files
        .iter()
        .map(|file| file.path.as_str())
        .chain(plan.test_files.iter().map(String::as_str))
        .chain(plan.overlay_sources.keys().map(String::as_str))
        .chain(
            plan.overlay_file_test_files
                .values()
                .flatten()
                .map(String::as_str),
        )
        .find(|path| root.join(path).starts_with(&cache));
    let Some(path) = inside else {
        return Ok(());
    };
    Err(unsafe_cache_dir(format!(
        "the cache directory `{}` holds the project file `{path}`, so the worktree check cannot see stray writes",
        cache_dir.display()
    )))
}

pub(super) fn take_worktree_snapshot(
    root: &Path,
    cache_dir: &Path,
    output_paths: &[PathBuf],
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<Option<WorktreeSnapshot>> {
    // The caller writes a relative output path against the process
    // directory, which can be below the root.
    let cwd = std::env::current_dir().unwrap_or_else(|_| root.to_path_buf());
    let outputs = output_paths.iter().map(|path| cwd.join(path));
    // Only the mutation cache is left out of the status check. The analysis
    // caches next to it are git-ignored, and an ignored file changes only
    // in the ignored-file check, so the whole cache is left out there.
    let exclusions = Exclusions {
        paths: std::iter::once(cache_dir.join("mutation"))
            .chain(outputs)
            .collect(),
        ignored: vec![cache_dir.to_path_buf()],
    };
    snapshot(root, &exclusions, start)
        .map_err(|message| mutation_error("FALLOW_MUTATION_WORKTREE_CHECK_FAILED", message))
}

/// The worktree facts at the end of a run.
struct WorktreeEnd {
    /// The paths that changed since the start snapshot.
    changed_paths: Vec<String>,
    /// Why the end snapshot failed. Stray writes are then unknown.
    check_error: Option<String>,
}

/// Compares the worktree with `start`. A failed end snapshot is a fact of
/// the report, never a reason to drop the run result or its error.
/// The end-of-run worktree check of a run that started with `start`.
fn settle_run(
    start: Option<&WorktreeSnapshot>,
    planned: &Planned,
    output_paths: &[PathBuf],
) -> WorktreeEnd {
    settle_worktree(start, |start| {
        take_worktree_snapshot(
            planned.resolved.root(),
            &planned.cache_dir,
            output_paths,
            Some(start),
        )
    })
}

fn settle_worktree(
    start: Option<&WorktreeSnapshot>,
    take_end: impl FnOnce(&WorktreeSnapshot) -> ProgrammaticResult<Option<WorktreeSnapshot>>,
) -> WorktreeEnd {
    let Some(start) = start else {
        return WorktreeEnd {
            changed_paths: Vec::new(),
            check_error: None,
        };
    };
    match take_end(start) {
        Ok(end) => WorktreeEnd {
            changed_paths: end.map(|end| start.changed_paths(&end)).unwrap_or_default(),
            check_error: None,
        },
        Err(error) => WorktreeEnd {
            changed_paths: Vec::new(),
            check_error: Some(error.message),
        },
    }
}

/// Adds the worktree facts to the error of a failed run.
fn with_worktree_facts(mut error: ProgrammaticError, end: &WorktreeEnd) -> ProgrammaticError {
    if !end.changed_paths.is_empty() {
        error.message = format!(
            "{}; the run changed these worktree paths: {}",
            error.message,
            end.changed_paths.join(", ")
        );
    }
    if let Some(check_error) = &end.check_error {
        error.message = format!(
            "{}; the end-of-run worktree check failed: {check_error}",
            error.message
        );
    }
    error
}

const fn path_noun(count: usize) -> &'static str {
    if count == 1 { "path" } else { "paths" }
}

fn guard_worktree(allow_dirty: bool, start: Option<&WorktreeSnapshot>) -> ProgrammaticResult<()> {
    if allow_dirty {
        return Ok(());
    }
    let Some(start) = start else {
        return Err(mutation_error(
            "FALLOW_MUTATION_NOT_A_REPOSITORY",
            "mutation testing runs the tests against changed code and needs a git worktree to detect stray writes",
        )
        .with_help("run inside a git worktree, or pass --allow-dirty"));
    };
    let dirty = start.dirty_paths();
    if dirty.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = dirty.iter().take(10).map(String::as_str).collect();
    Err(mutation_error(
        "FALLOW_MUTATION_DIRTY_WORKTREE",
        format!(
            "the git worktree has {} uncommitted {}: {}",
            dirty.len(),
            path_noun(dirty.len()),
            shown.join(", ")
        ),
    )
    .with_help("commit or stash the changes, or pass --allow-dirty"))
}

/// The guards that need the plan: the test-only worktree of a recheck, the
/// requested mutant ids, and the cache directory.
fn guard_planned(
    options: &MutationRunOptions,
    planned: &Planned,
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<()> {
    if options.test_changes_only && !options.allow_dirty {
        guard_test_changes_only(planned, start)?;
    }
    guard_mutant_ids(options, &planned.plan)?;
    super::mutation_divergence::guard_divergences(options, planned.operators.as_deref())?;
    guard_cache_holds_no_planned_file(planned.resolved.root(), &planned.cache_dir, &planned.plan)?;
    Ok(())
}

/// Refuses a dirty path that is not a test file, so a run with
/// [`MutationRunOptions::test_changes_only`] proves a change of the tests
/// only. A test file is a path that the test path rules match, or a test
/// file of the plan.
fn guard_test_changes_only(
    planned: &Planned,
    start: Option<&WorktreeSnapshot>,
) -> ProgrammaticResult<()> {
    let Some(start) = start else {
        return Ok(());
    };
    let root = planned.resolved.root();
    let test_files: FxHashSet<&str> = planned
        .plan
        .test_files
        .iter()
        .chain(planned.plan.overlay_file_test_files.values().flatten())
        .map(String::as_str)
        .collect();
    let changed: Vec<String> = start
        .dirty_paths()
        .into_iter()
        .filter(|path| {
            !test_files.contains(path.as_str())
                && !fallow_engine::test_paths::is_test_path_str(root, path)
        })
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = changed.iter().take(10).map(String::as_str).collect();
    Err(mutation_error(
        "FALLOW_MUTATION_NON_TEST_CHANGE",
        format!(
            "the git worktree changes {} {} that {} not a test file: {}",
            changed.len(),
            path_noun(changed.len()),
            if changed.len() == 1 { "is" } else { "are" },
            shown.join(", ")
        ),
    )
    .with_help(
        "a recheck proves a change of the tests only; commit or stash the other changes, then run `fallow mutation` again for new results",
    ))
}

/// Maps a schedule error to its public error. A setup watchdog fault names
/// `--setup-timeout`, because a slow or busy host is the usual cause. A
/// runner version error names the supported range of `runner`.
fn schedule_error(
    error: &ScheduleError,
    runner: &RunnerRange,
    setup_timeout: Duration,
) -> ProgrammaticError {
    let (code, stderr_tail) = match error {
        ScheduleError::Integrity(_) => ("FALLOW_MUTATION_COMPANION_INTEGRITY", None),
        ScheduleError::RunnerVersion(_) => ("FALLOW_MUTATION_RUNNER_UNSUPPORTED", None),
        ScheduleError::Setup { stderr_tail, .. } => {
            ("FALLOW_MUTATION_RUNNER_FAILED", stderr_tail.clone())
        }
        ScheduleError::RunPath { .. } => ("FALLOW_MUTATION_RUNNER_FAILED", None),
        ScheduleError::UnknownHit(_) => ("FALLOW_MUTATION_PLAN_MISMATCH", None),
        ScheduleError::Baseline(_) => ("FALLOW_MUTATION_BASELINE_FAILED", None),
        ScheduleError::UnmatchedTargets(_) | ScheduleError::TargetsNeedTestFilter => {
            ("FALLOW_MUTATION_TARGET_UNMATCHED", None)
        }
        ScheduleError::DuplicateTargetTestIds(_) => {
            ("FALLOW_MUTATION_TARGET_DUPLICATE_TEST_ID", None)
        }
    };
    let mut help = Vec::new();
    if matches!(error, ScheduleError::RunnerVersion(_)) {
        help.push(runner_version_help(runner));
    }
    if let ScheduleError::RunPath { help: run_path, .. } = error {
        help.push(run_path.clone());
    }
    if matches!(
        error,
        ScheduleError::Setup {
            timed_out: true,
            ..
        }
    ) {
        help.push(format!(
            "the runner setup took longer than {}s; on a slow or busy host, pass --setup-timeout with a longer duration, for example {}",
            setup_timeout.as_secs(),
            longer_setup_timeout(setup_timeout)
        ));
    }
    if let Some(tail) = stderr_tail.filter(|tail| !tail.trim().is_empty()) {
        help.push(format!("companion stderr:\n{}", tail.trim_end()));
    }
    let public = mutation_error(code, error.to_string());
    if help.is_empty() {
        public
    } else {
        public.with_help(help.join("\n"))
    }
}

pub(super) fn runtime_error(runner: Runner, message: String) -> ProgrammaticError {
    mutation_error("FALLOW_MUTATION_RUNTIME_NOT_FOUND", message)
        .with_help(runner.runtime_help())
        .with_context("mutation.runtime")
}

/// The facts of a started run that the report reads.
pub(super) struct Execution {
    pub(super) outcome: Option<ScheduleOutcome>,
    runner: Option<MutationRunnerOutput>,
    cache: Option<MutationCacheOutput>,
    resume: Option<MutationResumeOutput>,
    /// The id of the journal that the run wrote. `None` when no test ran.
    journal_run_id: Option<String>,
    setup_ms: u64,
    /// The record pass of `--record-args`. `None` without recording.
    pub(super) record: Option<RecordPass>,
    /// The companion facts of the witness search of `--record-args
    /// values`. `None` otherwise.
    pub(super) witness: Option<WitnessSearch>,
    /// The observe pass of `--survivor-causes`. `None` without the flag.
    pub(super) observe: Option<ObservePass>,
    /// The authored run directory of the run. The witness search after the
    /// execution still reads it.
    _authored_run_dir: Option<AuthoredRunDir>,
}

impl Execution {
    /// The execution of a plan with no mutant run and no dry run.
    fn without_runs(options: &MutationRunOptions, planned: &Planned) -> Self {
        Self {
            outcome: None,
            runner: None,
            cache: None,
            resume: unread_journal(options, planned),
            journal_run_id: None,
            setup_ms: 0,
            record: None,
            witness: None,
            observe: None,
            _authored_run_dir: None,
        }
    }
}

/// The instrumented files of `plan` as the run directory takes them.
pub(super) fn run_files(plan: &MutationPlan) -> Vec<RunFile<'_>> {
    super::mutation_reach::run_files(plan)
}

/// The journal path as the report shows it: relative to the root, with `/`
/// separators, when the journal is inside the root.
fn shown_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).map(Path::to_path_buf).or_else(|_| {
        canonical_path(path)
            .strip_prefix(canonical_path(root))
            .map(Path::to_path_buf)
    });
    relative.map_or_else(
        |_| path.display().to_string(),
        |relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        },
    )
}

/// The operator names of the journal fingerprint, sorted and without
/// duplicates, so the order of `--operators` does not change it.
fn operator_names(operators: &[fallow_engine::mutation::Operator]) -> Vec<String> {
    let mut names: Vec<String> = operators
        .iter()
        .map(|operator| operator.as_str().to_owned())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// A scope path of the journal fingerprint: relative to `root` when it is
/// inside the root, without `.` parts, with `/` separators.
fn scope_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .filter(|part| !matches!(part, std::path::Component::CurDir))
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// The reason for each path of a `paths` scope that selects no file, in the
/// order of `unmatched_paths`, with the path relative to the root.
fn unmatched_path_reasons(plan: &MutationPlan, root: &Path) -> Vec<MutationUnmatchedPath> {
    plan.unmatched_paths
        .iter()
        .map(|entry| MutationUnmatchedPath {
            path: scope_path(root, Path::new(&entry.path)),
            reason: kebab(&entry.reason),
        })
        .collect()
}

/// The scope of the journal fingerprint. The paths of a `paths` scope are
/// normalized, sorted and without duplicates, so `./src/a` and `src/a` give
/// one fingerprint.
fn scope_label(options: &MutationRunOptions, base_ref: Option<&str>, root: &Path) -> String {
    match &options.scope {
        MutationRunScope::All => "all".to_owned(),
        MutationRunScope::Paths(paths) => {
            let mut paths: Vec<String> = paths.iter().map(|path| scope_path(root, path)).collect();
            paths.sort_unstable();
            paths.dedup();
            format!("paths {}", paths.join(","))
        }
        MutationRunScope::Changed { .. } => base_ref.map_or_else(
            || "changed lines of a diff".to_owned(),
            |base| format!("changed against {base}"),
        ),
    }
}

fn resume_mismatch(mismatch: &JournalMismatch, journal: &str) -> ProgrammaticError {
    mutation_error(
        "FALLOW_MUTATION_RESUME_MISMATCH",
        format!(
            "the journal {journal} belongs to a run with other inputs: {}",
            mismatch.differences.join("; ")
        ),
    )
    .with_help("run without --resume to start a new run; that run replaces the journal")
    .with_context("mutation.resume")
}

/// The resume facts of a `--resume` run in which no mutant needs a test run.
/// Such a run reads no journal.
fn unread_journal(options: &MutationRunOptions, planned: &Planned) -> Option<MutationResumeOutput> {
    options.resume.then(|| MutationResumeOutput {
        journal: shown_path(
            planned.resolved.root(),
            &Journal::path(&planned.cache_dir.join("mutation")),
        ),
        reused: 0,
        rejected: 0,
        note: Some("the run read no journal, because no mutant needs a test run".to_owned()),
    })
}

/// The result cache (`None` with `--no-cache`) and the outcome journal of a
/// run. The journal uses the key of the result cache.
fn open_stores(
    options: &MutationRunOptions,
    planned: &Planned,
    mutation_cache: &Path,
    runtime: &str,
    run_dir: &RunDir,
) -> ProgrammaticResult<(Option<Arc<ResultCache>>, RunJournal)> {
    let root = planned.resolved.root();
    let name = planned.runner.name();
    let files = key_files(
        &planned.plan,
        planned.runner_config.as_deref(),
        &planned.runner_projects,
    );
    let result_cache = open_result_cache(
        planned.resolved.no_cache,
        mutation_cache,
        root,
        name,
        files.clone(),
    );
    let keys = result_cache
        .clone()
        .unwrap_or_else(|| Arc::new(ResultCache::keys_only(mutation_cache, root, name, files)));
    let header = JournalHeader {
        journal_format: JOURNAL_FORMAT,
        id_epoch: planned.plan.id_epoch,
        fallow_version: env!("CARGO_PKG_VERSION").to_owned(),
        runner: name.to_owned(),
        runtime: runtime.to_owned(),
        run_dir: run_dir.content_hash.clone(),
        runner_config: planned.runner_config.clone(),
        runner_projects: planned.runner_projects.clone(),
        scope: scope_label(options, planned.base_ref.as_deref(), root),
        operators: planned.operators.clone(),
        allow_side_effects: options.allow_side_effects,
        kill_matrix: options.kill_matrix,
        kill_matrix_targets: sorted_targets(&options.kill_matrix_targets),
        kill_matrix_full: options.kill_matrix_full,
        retry_scope: options.retry_scope,
        run_id: String::new(),
    };
    let run_journal = start_journal(options, planned, mutation_cache, &header, keys)?;
    Ok((result_cache, run_journal))
}

/// The outcome journal of a started run.
struct RunJournal {
    journal: Arc<Journal>,
    /// The journal path of the report.
    shown: String,
    /// Why a `--resume` run started from the beginning.
    note: Option<String>,
}

/// Starts the outcome journal of a run. The journal is written with and
/// without `--no-cache`. `keys` gives the result cache key of each mutant.
fn start_journal(
    options: &MutationRunOptions,
    planned: &Planned,
    mutation_cache: &Path,
    header: &JournalHeader,
    keys: Arc<ResultCache>,
) -> ProgrammaticResult<RunJournal> {
    let shown = shown_path(planned.resolved.root(), &Journal::path(mutation_cache));
    let opened = Journal::open(mutation_cache, header, keys, options.resume)
        .map_err(|mismatch| resume_mismatch(&mismatch, &shown))?;
    Ok(RunJournal {
        journal: Arc::new(opened.journal),
        shown,
        note: opened.note,
    })
}

/// The resume facts of a `--resume` run, and the issue of a journal that
/// was not written.
fn settle_journal(
    options: &MutationRunOptions,
    run_journal: RunJournal,
    outcome: &mut ScheduleOutcome,
) -> Option<MutationResumeOutput> {
    if let Some(message) = run_journal.journal.write_error() {
        outcome.issues.push(ScheduleIssue {
            code: "journal-write-failed",
            message: format!(
                "the outcome journal was not written, so an interrupted run cannot resume each result: {message}"
            ),
            mutant_id: None,
            stderr_tail: None,
        });
    }
    options.resume.then(|| MutationResumeOutput {
        journal: run_journal.shown,
        reused: outcome
            .results
            .values()
            .filter(|result| {
                result
                    .flags
                    .contains(crate::mutation::scheduler::MutantOutcomeFlags::RESUMED)
            })
            .count()
            + outcome
                .overlay_results
                .values()
                .filter(|result| result.resumed)
                .count(),
        rejected: run_journal.journal.rejected(),
        note: run_journal.note,
    })
}

/// The `init` request of each companion of a run.
pub(super) fn init_request(planned: &Planned, root: &Path, run_dir: &RunDir) -> InitRequest {
    let mut options = init_options(
        planned.runner,
        root,
        &planned.plan.test_files,
        &planned.runner_projects,
    );
    options.probe_only_files = super::mutation_reach::probe_only_files(&planned.plan);
    InitRequest {
        root: root.to_string_lossy().into_owned(),
        runner: planned.runner.name().to_owned(),
        config_path: planned.runner_config.clone(),
        run_dir: run_dir.dir.to_string_lossy().into_owned(),
        path_map: run_dir.path_map.clone(),
        options,
    }
}

/// The `init` options of the runner. The `node:test` runner gets the module
/// loading flags of the `node --test` command in the project scripts. The
/// `node:test` and `bun:test` runners get the static test files, because
/// their glob discovery does not go into dot directories. Vitest has its own
/// include configuration, and gets the selected projects.
pub(super) fn init_options(
    runner: Runner,
    root: &Path,
    static_test_files: &[String],
    projects: &[String],
) -> InitOptions {
    let node_args = match runner {
        Runner::NodeTest => node_test_args(root),
        Runner::Vitest | Runner::BunTest => Vec::new(),
    };
    let extra_test_files = match runner {
        Runner::NodeTest | Runner::BunTest => static_test_files.to_vec(),
        Runner::Vitest => Vec::new(),
    };
    InitOptions {
        extra_test_files,
        node_args,
        projects: projects.to_vec(),
        ..InitOptions::default()
    }
}

const fn mode_use(counts: ModeUse) -> MutationWorkerModeUse {
    MutationWorkerModeUse {
        runs: counts.runs,
        duration_ms: counts.duration_ms,
    }
}

/// The runner facts of the report. `None` when no companion started.
fn runner_output(
    outcome: &ScheduleOutcome,
    name: &str,
    manifest: &Manifest,
    runtime: &JsRuntime,
) -> Option<MutationRunnerOutput> {
    outcome.ready.as_ref().map(|ready| MutationRunnerOutput {
        name: name.to_owned(),
        version: ready.runner_version.clone(),
        protocol_version: manifest.wire_protocol_version,
        runtime: MutationRuntimeOutput {
            name: runtime.kind.name().to_owned(),
            version: runtime.version.clone(),
        },
        concurrency: outcome.workers,
        notes: ready
            .notes
            .iter()
            .filter(|note| manifest.ready_notes.contains(note))
            .cloned()
            .collect(),
        worker_modes: outcome.worker_modes.map(|counts| MutationWorkerModes {
            isolated: mode_use(counts.isolated),
            shared: mode_use(counts.shared),
            reused: mode_use(counts.reused),
            checks: MutationWorkerChecks {
                requests: counts.checks.runs,
                duration_ms: counts.checks.duration_ms,
                timeouts: counts.check_timeouts,
            },
        }),
    })
}

/// The public error of a schedule that stopped the run.
fn execute(
    options: &MutationRunOptions,
    planned: &Planned,
    deadline: Option<Instant>,
    progress: MutationProgressSink<'_>,
) -> ProgrammaticResult<Execution> {
    let plan = &planned.plan;
    let schedule = schedule_plan(plan, &options.authored, &options.mutant_ids);
    if !schedule.needs_runner(
        options.dry_run_scope,
        !options.kill_matrix_targets.is_empty(),
    ) {
        return Ok(Execution::without_runs(options, planned));
    }
    progress(MutationProgress::Setup {
        mutants: schedule.mutants.len(),
    });
    let setup_started = Instant::now();
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    let runner = planned.runner;
    let name = runner.name();
    let range = manifest.runner(name).ok_or_else(|| {
        mutation_error(
            "FALLOW_MUTATION_PROTOCOL_INVALID",
            format!("the protocol manifest has no `{name}` runner"),
        )
    })?;
    let runtime = discover_runtime(options.runtime.as_deref(), runner.runtimes())
        .map_err(|message| runtime_error(runner, message))?;
    let cache_error =
        |message: String| mutation_error("FALLOW_MUTATION_CACHE_WRITE_FAILED", message);
    ignore_cache_dir(&planned.cache_dir).map_err(|error| cache_error(error.to_string()))?;
    let mutation_cache = planned.cache_dir.join("mutation");
    let companion = install(&mutation_cache, COMPANION_FILES)
        .map_err(|message| mutation_error("FALLOW_MUTATION_COMPANION_INTEGRITY", message))?;
    let (run_dir, authored_run_dir) =
        write_run(options, plan, &mutation_cache, &companion).map_err(cache_error)?;
    let root = planned.resolved.root().to_path_buf();
    let runtime_label = format!("{} {}", runtime.kind.name(), runtime.version);
    let (result_cache, run_journal) =
        open_stores(options, planned, &mutation_cache, &runtime_label, &run_dir)?;
    let init = init_request(planned, &root, &run_dir);
    let dry_cache = result_cache
        .as_ref()
        .filter(|_| options.dry_run_scope == DryRunScope::StaticReach)
        .map(|keys| {
            let operators = planned.operators.as_deref();
            dry_run_cache(keys, &mutation_cache, (planned, &root), operators, &init)
        });
    let test_run = TestRunFacts::open_for(&mutation_cache, dry_cache.as_ref(), &root);
    let config = ScheduleConfig {
        init,
        runner: range.clone(),
        flags: ScheduleConfigFlags::empty()
            .with_value(ScheduleConfigFlags::KILL_MATRIX, options.kill_matrix)
            .with_value(ScheduleConfigFlags::TARGET_FULL, options.kill_matrix_full)
            .with_value(ScheduleConfigFlags::REPEAT_DRY_RUN, options.repeat_dry_run)
            .with_value(ScheduleConfigFlags::IGNORE_STATIC, planned.ignore_static),
        targets: options.kill_matrix_targets.clone(),
        concurrency: options
            .concurrency
            .unwrap_or_else(super::mutation_workers::default_concurrency),
        runner_timeout: options.runner_timeout.unwrap_or(DEFAULT_RUNNER_TIMEOUT),
        deadline,
        clock: Arc::new(SystemClock),
        cache: result_cache.clone().map(|cache| cache as _),
        dry_runs: TestRunFacts::lookup(test_run.as_ref(), dry_cache.as_ref()),
        journal: Some(Arc::clone(&run_journal.journal) as Arc<dyn OutcomeJournal>),
        reach: super::mutation_reach::schedule_config(options, plan, dry_cache.as_ref()),
        retry_scope: options.retry_scope,
        mutant_time_cap: options.mutant_time_cap.resolve(options.kill_matrix),
        dry_run_scope: options.dry_run_scope,
    };
    let spawner = ProcessSpawner {
        runtime: runtime.path.clone(),
        companion,
        root,
        wire_version: manifest.wire_protocol_version,
        session_token_env: manifest.session_token_env.clone(),
    };
    let setup_ms = millis(setup_started.elapsed());
    let mut outcome = run_schedule_with_progress(&spawner, &schedule, &config, progress)
        .map_err(|error| schedule_error(&error, &config.runner, config.runner_timeout))?;
    let runner = runner_output(&outcome, name, manifest, &runtime);
    let caches = (result_cache.as_deref(), dry_cache.as_deref());
    let cache = store_results(caches, options, &mut outcome, test_run.as_deref());
    let journal_run_id = Some(run_journal.journal.run_id().to_owned());
    let resume = settle_journal(options, run_journal, &mut outcome);
    // The observe, record, and search companions also use the test files of
    // the first companion, so they do not glob the project again.
    let config = with_listed_test_files(&config, outcome.ready.as_ref());
    let observe = observe_pass(options, &outcome, &spawner, &config, &mutation_cache);
    let (record, witness) = record_and_search(options, &outcome, spawner, &config, &mutation_cache);
    Ok(Execution {
        record,
        witness,
        observe,
        _authored_run_dir: authored_run_dir,
        outcome: Some(outcome),
        runner,
        cache,
        resume,
        journal_run_id,
        setup_ms,
    })
}

/// The errors of a finished run: the scheduler issues and the worktree facts.
fn run_issues(
    plan: &MutationPlan,
    outcome: Option<&ScheduleOutcome>,
    changed_paths: &[String],
    check_error: Option<String>,
) -> Vec<fallow_output::MutationRunIssue> {
    let mut errors = issues(outcome);
    errors.extend(skipped_tests_issue(plan));
    if !changed_paths.is_empty() {
        errors.push(fallow_output::MutationRunIssue {
            code: "worktree-changed".to_owned(),
            message: format!(
                "the run changed {} worktree {}; a mutant or a test wrote to the project",
                changed_paths.len(),
                path_noun(changed_paths.len())
            ),
            mutant_id: None,
            stderr_tail: None,
        });
    }
    if let Some(message) = check_error {
        errors.push(fallow_output::MutationRunIssue {
            code: "worktree-check-failed".to_owned(),
            message: format!(
                "the end-of-run worktree check failed, so stray writes are unknown: {message}"
            ),
            mutant_id: None,
            stderr_tail: None,
        });
    }
    errors
}

/// The wall time of each phase. A run that started no companion has only
/// the plan and the type check times.
fn run_timings(
    outcome: Option<&ScheduleOutcome>,
    setup_ms: u64,
    plan_ms: u64,
    typecheck: Duration,
) -> MutationTimings {
    let typecheck_ms = millis(typecheck);
    outcome.map_or_else(
        || MutationTimings {
            plan_ms,
            typecheck_ms,
            ..MutationTimings::default()
        },
        |outcome| MutationTimings {
            plan_ms,
            setup_ms: setup_ms + millis(outcome.timings.setup),
            dry_run_ms: millis(outcome.timings.dry_run),
            mutants_ms: millis(outcome.timings.mutants),
            retry_ms: millis(outcome.timings.retry),
            retry_wide_worker_ms: millis(outcome.timings.retry_wide_worker),
            overlay_ms: millis(outcome.timings.overlay),
            typecheck_ms,
        },
    )
}

/// Refuses a run with the survivor type check before the tests start when no
/// trusted type-aware companion exists.
fn guard_typecheck_companion(
    enabled: bool,
    root: &Path,
    checker: &dyn crate::type_aware::Typechecker,
) -> ProgrammaticResult<()> {
    if !enabled {
        return Ok(());
    }
    checker.discover(root).map_err(|message| {
        mutation_error("FALLOW_MUTATION_TYPECHECK_UNAVAILABLE", message)
            .with_help("install the fallow-type-aware companion, or run without --typecheck")
            .with_context("mutation.typecheck")
    })
}

/// Plans the mutants, runs the project tests against each planned mutant,
/// and reports the result.
///
/// The run refuses a dirty git worktree unless
/// [`MutationRunOptions::allow_dirty`] is set. After the run it compares the
/// worktree with the start state and reports each changed path.
///
/// # Errors
///
/// Returns an error for invalid options, a dirty worktree, a failed plan, a
/// missing runtime, a companion that does not start or load the runner, a
/// companion file that changed after install, or a test suite that fails
/// with no active mutant outside each test file.
pub fn run_mutation(options: &MutationRunOptions) -> ProgrammaticResult<MutationReport> {
    run_mutation_with_progress(options, &|_| {})
}

/// The worktree check of the report: the dirty paths at the start and the
/// paths that the run changed.
fn worktree_check(
    start: Option<&WorktreeSnapshot>,
    allow_dirty: bool,
    changed_paths: Vec<String>,
) -> MutationWorktreeCheck {
    MutationWorktreeCheck {
        checked: start.is_some(),
        allow_dirty,
        dirty_at_start: start.map(WorktreeSnapshot::dirty_paths).unwrap_or_default(),
        changed_paths,
    }
}

/// The report field of the retry scope: present only for the narrow scope.
fn retry_scope_output(
    scope: crate::mutation::RetryScope,
) -> Option<fallow_output::MutationRetryScopeOutput> {
    (scope == crate::mutation::RetryScope::Covering)
        .then_some(fallow_output::MutationRetryScopeOutput::Covering)
}

fn prepare_planned(
    options: &MutationRunOptions,
) -> ProgrammaticResult<(Planned, Option<WorktreeSnapshot>)> {
    let mut start_snapshot = None;
    let planned = plan_for(options, |root, cache_dir| {
        guard_cache_dir(root, cache_dir)?;
        // An authored run directory of an earlier run that ended with
        // `SIGKILL` goes first, also when this run stops at a later check.
        sweep_authored(&cache_dir.join("mutation").join("runs"));
        start_snapshot = take_worktree_snapshot(root, cache_dir, &options.output_paths, None)?;
        if options.test_changes_only && !options.allow_dirty && start_snapshot.is_some() {
            return Ok(());
        }
        guard_worktree(options.allow_dirty, start_snapshot.as_ref())
    })?;
    guard_planned(options, &planned, start_snapshot.as_ref())?;
    Ok((planned, start_snapshot))
}

/// [`run_mutation`] that sends a [`MutationProgress`] event at the start of
/// each run phase and after each finished mutant.
///
/// The events arrive on the calling thread and on the scheduler worker
/// threads. A sink must return quickly, because a worker waits for it.
///
/// # Errors
///
/// Returns the same errors as [`run_mutation`].
pub fn run_mutation_with_progress(
    options: &MutationRunOptions,
    progress: MutationProgressSink<'_>,
) -> ProgrammaticResult<MutationReport> {
    run_with_typechecker(options, progress, &crate::type_aware::Unavailable)
}

/// Run with a host-provided semantic companion for survivor diagnostics.
///
/// # Errors
///
/// Returns the same errors as [`run_mutation`].
pub fn run_with_typechecker(
    options: &MutationRunOptions,
    progress: MutationProgressSink<'_>,
    checker: &dyn crate::type_aware::Typechecker,
) -> ProgrammaticResult<MutationReport> {
    let validated = validated_authored(options)?;
    let options = validated.as_ref().unwrap_or(options);
    let started = Instant::now();
    let deadline = options
        .time_budget
        .and_then(|budget| started.checked_add(budget));
    let (planned, start_snapshot) = prepare_planned(options)?;
    guard_typecheck_companion(options.typecheck, planned.resolved.root(), checker)?;
    let normalized = with_normalized_targets(options, planned.resolved.root())?;
    let options = normalized.as_ref().unwrap_or(options);
    let plan_ms = millis(started.elapsed());
    let execution = execute(options, &planned, deadline, progress);
    progress(MutationProgress::Finalize);
    let settle = || settle_run(start_snapshot.as_ref(), &planned, &options.output_paths);
    let mut execution = execution.map_err(|error| with_worktree_facts(error, &settle()))?;
    let (scored_plan, mut results, after, authored) =
        scored_results(options, &planned, &execution, checker);
    let reach_audit = super::mutation_reach::take_audit(options, &mut execution, &mut results);
    let outcome = execution.outcome.as_ref();
    let plan = scored_plan.as_ref();
    let WorktreeEnd {
        changed_paths,
        check_error,
    } = settle();
    let baseline = baseline_failures(outcome);
    let completion = completion(&CompletionFacts {
        plan,
        results: &results,
        baseline_failures: &baseline,
        flags: CompletionFactsFlags::empty()
            .with_value(
                CompletionFactsFlags::WORKTREE_CHANGED,
                !changed_paths.is_empty(),
            )
            .with_value(
                CompletionFactsFlags::WORKTREE_UNCHECKED,
                check_error.is_some(),
            )
            .with_value(
                CompletionFactsFlags::UNRETRIED,
                outcome.is_some_and(|outcome| has_unretried(plan, outcome)),
            )
            .with_value(
                CompletionFactsFlags::INTERRUPTED,
                outcome.is_some_and(|outcome| outcome.interrupted),
            )
            .with_value(
                CompletionFactsFlags::TYPECHECK_FAILED,
                after.typecheck.issue.is_some(),
            ),
        unloaded_paths: outcome.map_or(&[], |outcome| outcome.unloaded_paths.as_slice()),
        undiscovered_test_files: outcome
            .map_or(&[], |outcome| outcome.undiscovered_test_files.as_slice()),
        promoted: outcome.map_or(&[], |outcome| outcome.promoted.as_slice()),
    });
    let mut errors = run_issues(plan, outcome, &changed_paths, check_error);
    errors.extend(after.typecheck.issue);
    errors.extend(after.overlay_typecheck.issue);
    let timings = run_timings(
        outcome,
        execution.setup_ms,
        plan_ms,
        after.typecheck.elapsed + after.overlay_typecheck.elapsed,
    );
    let mut report = MutationReport {
        id_epoch: plan.id_epoch,
        schema_version: MutationSchemaVersion::V1,
        version: tool_version(),
        elapsed_ms: ElapsedMs(millis(started.elapsed())),
        kill_matrix: crate::mutation::kill_matrix::build(
            &kill_matrix_mode(options, outcome),
            &results,
            &baseline,
            &completion,
            &plan.mutants,
            outcome.map(|outcome| &outcome.test_files),
        ),
        completion,
        scope: scope_output(options, planned.base_ref.clone()),
        runner: execution.runner,
        cache: execution.cache,
        resume: execution.resume,
        retry_scope: retry_scope_output(options.retry_scope),
        summary: fallow_output::MutationSummary::from_results(&results),
        functions: function_results(plan, &results),
        mutants: results,
        no_test_files: plan.no_test_files
            && reach_audit
                .as_ref()
                .is_none_or(|audit| audit.test_files.is_empty()),
        reach_audit,
        baseline_failures: baseline,
        skipped_files: skipped_files(plan),
        unmatched_paths: unmatched_paths(plan),
        unmatched_path_reasons: unmatched_path_reasons(plan, planned.resolved.root()),
        unloaded_paths: outcome.map_or_else(Vec::new, |outcome| outcome.unloaded_paths.clone()),
        worktree: worktree_check(start_snapshot.as_ref(), options.allow_dirty, changed_paths),
        errors,
        timings,
        files: plan_files(plan),
        verdicts: None,
        typecheck: after.typecheck.output,
        recheck: None,
        compare: None,
        gate_outcomes: None,
        recording: after.recording,
        reverted_changes: None,
        survivor_causes: after.survivor_causes,
        authored,
        journal_run_id: execution.journal_run_id,
    };
    report.reverted_changes = reverted_section(&planned, plan, &report.mutants, after.divergences);
    report.withhold_target_first_scores();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::result_cache::KeyFiles;

    fn vitest_range() -> &'static RunnerRange {
        manifest()
            .expect("manifest")
            .runner("vitest")
            .expect("vitest range")
    }

    #[test]
    fn a_runner_version_error_names_the_supported_range_as_the_install_step() {
        let error = schedule_error(
            &ScheduleError::RunnerVersion(
                "vitest 4.0.18 is not supported; the supported range is >=4.1.0 <6.0.0".to_owned(),
            ),
            vitest_range(),
            Duration::from_secs(120),
        );
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_RUNNER_UNSUPPORTED")
        );
        assert_eq!(
            error.help.as_deref(),
            Some(
                "install vitest 4.1.0 or a later version below 6.0.0; a vitest 4.x release from 4.1.0 is in the range"
            )
        );

        let help: Vec<String> = manifest()
            .expect("manifest")
            .runners
            .iter()
            .map(runner_version_help)
            .collect();
        assert_eq!(
            help,
            [
                "install vitest 4.1.0 or a later version below 6.0.0; a vitest 4.x release from 4.1.0 is in the range",
                "install node 22.23.0 or a later version below 27.0.0; a node 22.x release from 22.23.0 is in the range",
                "install bun 1.4.0 or a later version below 2.0.0; a bun 1.x release from 1.4.0 is in the range",
            ]
        );

        let major_start = RunnerRange {
            name: "vitest".to_owned(),
            package: "vitest".to_owned(),
            min_version: "5.0.0".to_owned(),
            max_version_exclusive: "6.0.0".to_owned(),
        };
        assert_eq!(
            runner_version_help(&major_start),
            "install vitest 5.0.0 or a later version below 6.0.0"
        );
    }

    #[test]
    fn a_setup_watchdog_error_names_the_setup_timeout_flag() {
        let error = schedule_error(
            &ScheduleError::Setup {
                message: "the mutation companion dry_run failed".to_owned(),
                stderr_tail: Some("vitest started\n".to_owned()),
                timed_out: true,
            },
            vitest_range(),
            Duration::from_secs(120),
        );
        let help = error.help.as_deref().unwrap_or_default();
        assert!(help.contains("longer than 120s"), "{help}");
        assert!(help.contains("--setup-timeout"), "{help}");
        assert!(help.contains("companion stderr:\nvitest started"), "{help}");
        assert!(help.contains("for example 5m"), "{help}");

        let other = schedule_error(
            &ScheduleError::Setup {
                message: "the mutation companion init failed".to_owned(),
                stderr_tail: None,
                timed_out: false,
            },
            vitest_range(),
            Duration::from_secs(120),
        );
        assert_eq!(other.help, None);
    }

    #[test]
    fn a_duplicate_target_test_id_exits_2_and_names_the_id() {
        let error = schedule_error(
            &ScheduleError::DuplicateTargetTestIds(vec!["test/a.test.ts::adds".to_owned()]),
            vitest_range(),
            Duration::from_secs(120),
        );
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_TARGET_DUPLICATE_TEST_ID")
        );
        assert_eq!(error.exit_code, 2);
        assert!(
            error.message.contains("test/a.test.ts::adds"),
            "{}",
            error.message
        );
        assert!(error.message.contains("not reliable"), "{}", error.message);
    }

    #[test]
    fn a_failed_self_check_is_a_runner_failure_with_its_own_help() {
        let error = schedule_error(
            &ScheduleError::RunPath {
                message: "vitest 5.0.4 executes no tests in a mutant run".to_owned(),
                help: "report this with the runner name and version (vitest 5.0.4)".to_owned(),
            },
            vitest_range(),
            Duration::from_secs(120),
        );
        assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_RUNNER_FAILED"));
        assert_eq!(error.exit_code, 2);
        assert_eq!(
            error.message,
            "vitest 5.0.4 executes no tests in a mutant run"
        );
        assert_eq!(
            error.help.as_deref(),
            Some("report this with the runner name and version (vitest 5.0.4)")
        );
    }

    #[test]
    fn a_failed_end_check_keeps_the_execute_error_and_reports_the_check_error() {
        let start = WorktreeSnapshot::default();
        let end = settle_worktree(Some(&start), |_| {
            Err(mutation_error(
                "FALLOW_MUTATION_WORKTREE_CHECK_FAILED",
                "git status failed",
            ))
        });
        assert!(end.changed_paths.is_empty());
        assert_eq!(end.check_error.as_deref(), Some("git status failed"));

        let error = with_worktree_facts(
            mutation_error(
                "FALLOW_MUTATION_SETUP_FAILED",
                "the companion did not start",
            ),
            &end,
        );
        assert_eq!(error.code.as_deref(), Some("FALLOW_MUTATION_SETUP_FAILED"));
        assert!(
            error.message.starts_with("the companion did not start"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("git status failed"),
            "{}",
            error.message
        );
    }

    #[test]
    fn every_config_operator_name_maps_to_an_engine_operator() {
        for operator in fallow_engine::mutation::Operator::ALL {
            let name: fallow_config::MutationOperatorName =
                serde_json::from_value(serde_json::json!(operator.as_str()))
                    .expect("a config operator name");
            assert_eq!(
                fallow_engine::mutation::Operator::from_name(name.as_str()),
                Some(operator)
            );
        }
    }

    #[test]
    fn no_cache_opens_no_result_cache() {
        let dir = tempfile::tempdir().expect("dir");
        let plan = MutationPlan {
            id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
            files: Vec::new(),
            mutants: Vec::new(),
            test_files: Vec::new(),
            reach_files: Vec::new(),
            test_file_reach: std::collections::BTreeMap::new(),
            support_files: Vec::new(),
            counts: fallow_engine::mutation::MutationPlanCounts::default(),
            no_test_files: false,
            framework_config_checked: false,
            probes: None,
            config_support_files: Vec::new(),
            setup_support_files: Vec::new(),
            imports_root_manifest: false,
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            reverts_skipped: Vec::new(),
            skipped_tests: Vec::new(),
            changed_test_files: Vec::new(),
            authored: Vec::new(),
            overlay_sources: std::collections::BTreeMap::new(),
            overlay_file_test_files: std::collections::BTreeMap::new(),
        };
        assert!(
            open_result_cache(
                true,
                dir.path(),
                dir.path(),
                "vitest",
                KeyFiles::from_plan(&plan)
            )
            .is_none()
        );
        assert!(
            open_result_cache(
                false,
                dir.path(),
                dir.path(),
                "vitest",
                KeyFiles::from_plan(&plan)
            )
            .is_some()
        );
    }

    fn empty_plan() -> MutationPlan {
        MutationPlan {
            id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
            files: Vec::new(),
            mutants: Vec::new(),
            test_files: Vec::new(),
            reach_files: Vec::new(),
            test_file_reach: std::collections::BTreeMap::new(),
            support_files: Vec::new(),
            counts: fallow_engine::mutation::MutationPlanCounts::default(),
            no_test_files: false,
            framework_config_checked: false,
            probes: None,
            config_support_files: Vec::new(),
            setup_support_files: Vec::new(),
            imports_root_manifest: false,
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            reverts_skipped: Vec::new(),
            skipped_tests: Vec::new(),
            changed_test_files: Vec::new(),
            authored: Vec::new(),
            overlay_sources: std::collections::BTreeMap::new(),
            overlay_file_test_files: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn an_unmatched_path_reason_is_root_relative_at_the_index_of_its_path() {
        use fallow_engine::mutation::{UnmatchedPath, UnmatchedReason};
        let root = Path::new("/project");
        let mut plan = empty_plan();
        plan.unmatched_paths = vec![
            UnmatchedPath {
                path: "/project/pkg".to_owned(),
                reason: UnmatchedReason::Ignored,
            },
            UnmatchedPath {
                path: "scripts/tool.ts".to_owned(),
                reason: UnmatchedReason::MutationIgnored,
            },
            UnmatchedPath {
                path: "./src/missing.ts".to_owned(),
                reason: UnmatchedReason::NotFound,
            },
        ];
        let paths = unmatched_paths(&plan);
        let reasons = unmatched_path_reasons(&plan, root);
        assert_eq!(
            paths,
            vec!["/project/pkg", "scripts/tool.ts", "./src/missing.ts"]
        );
        assert_eq!(
            reasons,
            vec![
                MutationUnmatchedPath {
                    path: "pkg".to_owned(),
                    reason: "ignored".to_owned(),
                },
                MutationUnmatchedPath {
                    path: "scripts/tool.ts".to_owned(),
                    reason: "mutation-ignored".to_owned(),
                },
                MutationUnmatchedPath {
                    path: "src/missing.ts".to_owned(),
                    reason: "not-found".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn a_cache_dir_at_or_above_the_root_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("src")).expect("dir");
        for cache in [root.clone(), root.join("."), dir.path().to_path_buf()] {
            let error = guard_cache_dir(&root, &cache).expect_err("refused");
            assert_eq!(
                error.code.as_deref(),
                Some("FALLOW_MUTATION_UNSAFE_CACHE_DIR")
            );
            assert_eq!(error.exit_code, 2);
            assert_eq!(error.context.as_deref(), Some("cache.dir"));
        }
        assert!(guard_cache_dir(&root, &root.join(".fallow")).is_ok());
        assert!(guard_cache_dir(&root, &root.join("src")).is_ok());
    }

    #[test]
    fn a_cache_dir_that_holds_a_planned_file_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        let mut plan = empty_plan();
        plan.files.push(fallow_engine::mutation::PlannedFile {
            path: "src/a.ts".to_owned(),
            source_sha256: String::new(),
            instrumented_code: String::new(),
            static_test_files: Vec::new(),
        });
        plan.test_files.push("test/a.test.ts".to_owned());

        let error = guard_cache_holds_no_planned_file(root, &root.join("src"), &plan)
            .expect_err("the cache holds a planned source file");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNSAFE_CACHE_DIR")
        );
        assert!(error.message.contains("src/a.ts"), "{}", error.message);
        let error = guard_cache_holds_no_planned_file(root, &root.join("test"), &plan)
            .expect_err("the cache holds a planned test file");
        assert!(
            error.message.contains("test/a.test.ts"),
            "{}",
            error.message
        );
        assert!(guard_cache_holds_no_planned_file(root, &root.join(".fallow"), &plan).is_ok());
    }

    #[test]
    fn kill_matrix_targets_take_the_form_of_runner_test_ids() {
        let root = Path::new("/project");
        assert_eq!(normalize_target(root, "./test/a.test.ts"), "test/a.test.ts");
        assert_eq!(
            normalize_target(root, "test\\a.test.ts::adds > two"),
            "test/a.test.ts::adds > two"
        );
        if cfg!(unix) {
            assert_eq!(
                normalize_target(root, "/project/test/a.test.ts::a::b"),
                "test/a.test.ts::a::b"
            );
            assert_eq!(
                normalize_target(root, "/other/a.test.ts"),
                "/other/a.test.ts"
            );
        }
    }

    #[test]
    fn a_target_that_normalizes_to_no_file_is_refused_and_order_does_not_matter() {
        let root = Path::new("/project");
        for raw in ["./", "././", "::name"] {
            let options = MutationRunOptions {
                kill_matrix_targets: vec![raw.to_owned()],
                ..MutationRunOptions::default()
            };
            let error = with_normalized_targets(&options, root).expect_err(raw);
            assert!(error.message.contains("names no test file"), "{raw}");
        }
        let options = MutationRunOptions {
            kill_matrix_targets: vec!["./b.test.ts".to_owned(), "b.test.ts".to_owned()],
            ..MutationRunOptions::default()
        };
        let normalized = with_normalized_targets(&options, root)
            .expect("valid")
            .expect("target mode");
        assert_eq!(normalized.kill_matrix_targets, ["b.test.ts"]);
        assert_eq!(
            sorted_targets(&["b".to_owned(), "a".to_owned()]),
            sorted_targets(&["a".to_owned(), "b".to_owned()])
        );
    }

    #[test]
    fn the_full_and_the_target_kill_matrix_are_exclusive() {
        let both = MutationRunOptions {
            kill_matrix: true,
            kill_matrix_targets: vec!["test/a.test.ts".to_owned()],
            ..MutationRunOptions::default()
        };
        assert!(validate(&both).is_err());
        let blank = MutationRunOptions {
            kill_matrix_targets: vec![" ".to_owned()],
            ..MutationRunOptions::default()
        };
        assert!(validate(&blank).is_err());
    }

    #[test]
    fn no_start_snapshot_needs_no_end_check() {
        let end = settle_worktree(None, |_| panic!("no end check without a start snapshot"));
        assert!(end.changed_paths.is_empty());
        assert!(end.check_error.is_none());
    }

    #[test]
    fn the_glob_runners_get_the_static_test_files_and_vitest_does_not() {
        let dir = tempfile::tempdir().expect("dir");
        let files = vec![".github/tests/math.test.mjs".to_owned()];
        for runner in [Runner::NodeTest, Runner::BunTest] {
            let options = init_options(runner, dir.path(), &files, &[]);
            assert_eq!(options.extra_test_files, files, "{runner:?}");
            assert!(options.test_files.is_empty(), "{runner:?}");
        }
        let vitest = init_options(Runner::Vitest, dir.path(), &files, &[]);
        assert!(vitest.extra_test_files.is_empty());
    }

    #[test]
    fn vitest_gets_the_selected_projects() {
        let dir = tempfile::tempdir().expect("dir");
        let projects = vec!["unit".to_owned(), "api-*".to_owned()];
        let vitest = init_options(Runner::Vitest, dir.path(), &[], &projects);
        assert_eq!(vitest.projects, projects);
        let wire = serde_json::to_value(&vitest).expect("serialize");
        assert_eq!(wire["projects"], serde_json::json!(["unit", "api-*"]));
        let none = serde_json::to_value(init_options(Runner::Vitest, dir.path(), &[], &[]))
            .expect("serialize");
        assert!(none.get("projects").is_none(), "{none}");
    }

    #[test]
    fn equal_scopes_and_operators_give_one_fingerprint() {
        let root = Path::new("/project");
        let paths = |paths: &[&str]| MutationRunOptions {
            scope: MutationRunScope::Paths(paths.iter().map(PathBuf::from).collect()),
            ..MutationRunOptions::default()
        };
        let label = scope_label(&paths(&["src/a", "lib"]), None, root);
        for same in [
            paths(&["./src/a", "lib"]),
            paths(&["lib/", "src/a"]),
            paths(&["/project/src/a", "lib", "./lib"]),
        ] {
            assert_eq!(scope_label(&same, None, root), label, "{:?}", same.scope);
        }
        assert_ne!(scope_label(&paths(&["src/b"]), None, root), label);

        use fallow_engine::mutation::Operator;
        let names = operator_names(&[
            Operator::RelationalOperator,
            Operator::ArithmeticOperator,
            Operator::RelationalOperator,
        ]);
        assert_eq!(
            names,
            operator_names(&[Operator::ArithmeticOperator, Operator::RelationalOperator,])
        );
    }
}
