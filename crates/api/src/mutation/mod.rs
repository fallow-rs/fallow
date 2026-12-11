//! The dynamic half of mutation testing: the runner protocol, the embedded
//! companion, the transport, the scheduler and the result model.
//!
//! The static half (selection, the test map, pruning, ranking and the
//! instrumented code) is `fallow_engine::mutation`. The entry points are
//! [`crate::run_mutation`] and [`crate::plan_mutation`].

pub(crate) mod authored;
pub(crate) mod authored_run_dir;
pub(crate) mod claims;
pub(crate) mod companion;
pub(crate) mod companion_temp;
pub(crate) mod discovery;
pub(crate) mod dry_run_cache;
pub(crate) mod journal;
pub(crate) mod kill_matrix;
pub(crate) mod last_report;
pub(crate) mod laws;
pub(crate) mod manifest;
pub(crate) mod node_args;
pub(crate) mod overlay_file;
pub(crate) mod protocol;
pub(crate) mod recorded_args;
pub(crate) mod replay;
pub(crate) mod report;
pub(crate) mod result_cache;
pub(crate) mod run_dir;
pub(crate) mod runner_select;
pub(crate) mod runner_version;
pub(crate) mod scheduler;
pub(crate) mod setup_timeout;
pub(crate) mod transport;
pub(crate) mod typecheck;
pub(crate) mod verdicts;
pub(crate) mod verify_tests;
pub(crate) mod worktree;

/// The model runs link `node_modules` with a Unix symlink.
#[cfg(all(test, unix))]
mod cache_model;
#[cfg(all(test, unix))]
mod e2e_authored_tests;
#[cfg(all(test, unix))]
mod e2e_claims_tests;
#[cfg(all(test, unix))]
mod e2e_laws_tests;
#[cfg(all(test, unix))]
mod e2e_reach_default_tests;
#[cfg(all(test, unix))]
mod e2e_revert_tests;
#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod e2e_tests;
#[cfg(all(test, unix))]
mod e2e_verify_tests_tests;
#[cfg(all(test, unix))]
mod ignore_file_tests;

use std::path::{Path, PathBuf};

use fallow_types::path_guard::CacheTarget;
use std::time::Duration;

pub use authored::{
    AuthoredMutantSpec, MAX_AUTHORED_INPUT_BYTES, authored_patch_sha256, authored_region,
    parse_authored_mutants, validate_authored_mutants,
};
pub use claims::MAX_CLAIMS_INPUT_BYTES;
pub use fallow_engine::mutation::Operator;
pub use last_report::{
    MutationWitnessStore, last_mutation_report_path, mutation_witness_store,
    remove_finished_mutation_journal, save_last_mutation_report,
};
pub use laws::MAX_LAWS_INPUT_BYTES;
pub use report::baseline_blocked_run_error;
pub use scheduler::control::split_control_run_failure;
pub use verdicts::{MAX_VERDICT_INPUT_BYTES, apply_mutation_verdicts, validate_mutation_verdicts};

use crate::AnalysisOptions;

/// The environment variable that gives a test run of the project the plan
/// file of `fallow mutation test-run`. The Vitest entry `fallow/vitest` reads
/// it.
pub const TEST_RUN_PLAN_ENV: &str = "FALLOW_MUTATION_TEST_RUN";

/// Writes `*` to `<cache>/.gitignore` when the cache has no ignore file, so
/// that the run directory and the saved report never show in `git status`.
/// An existing entry stays as it is. The file is created with `create_new`,
/// which does not follow a symlink, so a link at `.gitignore` (also one whose
/// target does not exist) is never written through.
pub(crate) fn ignore_cache_dir(cache_dir: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::create_dir_all(cache_dir)?;
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(cache_dir.join(".gitignore"));
    match created {
        Ok(mut file) => file.write_all(b"*\n"),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Fails when a write to the mutation run directories or to the companion
/// would follow a symlink that leaves the directory that cache writes must
/// stay in, or that resolves into Git metadata or `node_modules`. This is the
/// check of the analysis caches, through [`CacheTarget`]. A symlink at
/// `mutation`, `mutation/runs` or `mutation/companion` also fails, also when
/// its target stays in the project, because a run writes and removes
/// directories there.
///
/// # Errors
///
/// Returns the error of [`CacheTarget::check`], or an error for a symlink at
/// one of these paths.
pub(crate) fn check_cache_links(root: &Path, cache_dir: &Path) -> std::io::Result<()> {
    let target = CacheTarget::new(root, cache_dir);
    let mutation = cache_dir.join("mutation");
    let runs = mutation.join("runs");
    let companion = mutation.join("companion");
    target.check(&runs)?;
    target.check(&companion)?;
    for path in [&mutation, &runs, &companion] {
        refuse_symlink(path)?;
    }
    Ok(())
}

/// Fails when `path` is a symlink. A path that does not exist passes.
fn refuse_symlink(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(std::io::Error::other(format!(
            "{} is a symlink, so fallow does not write the mutation cache through it. Remove the link",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// The code that a mutation run mutates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationRunScope {
    /// The added lines against a base ref. `None` detects the base ref the
    /// same way as `audit`. An explicit `analysis.diff_file` wins over the
    /// base ref.
    Changed {
        /// The base ref.
        base: Option<String>,
    },
    /// Each source file of the project.
    All,
    /// The files at these paths, or below these directories. A relative
    /// path is relative to the project root.
    Paths(Vec<PathBuf>),
}

impl Default for MutationRunScope {
    fn default() -> Self {
        Self::Changed { base: None }
    }
}

/// How a run records the arguments of the changed exported functions in its
/// dry run. The values stay in the gitignored cache directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordArgsMode {
    /// No recording.
    #[default]
    Off,
    /// Keep the types of the arguments only.
    Shapes,
    /// Keep the argument values, after the redaction of secrets, so that a
    /// replay can use them.
    Values,
}

/// The selection of the dry-run test files by recorded function reach. A run
/// with reach selection probes each file that a dry-run test file reaches,
/// keeps the functions that each test file entered in the dry-run cache, and
/// leaves a test file out of a later dry run when its record proves that it
/// cannot run a mutant of that run. It needs the cache, so `--no-cache` turns
/// it off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachSelectionMode {
    /// No probes and no selection.
    #[default]
    Off,
    /// Record the reach and leave out the test files that the record drops.
    On,
    /// Record the reach and dry-run each test file. The report gives each
    /// test file that the record drops and that covers a mutant.
    Check,
}

/// Where the reach selection mode of a run comes from. The report gives it
/// as `cache.reach_selection.source`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachSelectionSource {
    /// The caller set the mode, for example with `--reach-selection`. A
    /// programmatic caller that sets [`MutationRunOptions::reach_selection`]
    /// counts as this source.
    #[default]
    Flag,
    /// The `mutation.reachSelection` config key.
    Config,
    /// Neither the caller nor the config set the mode. The mode is then
    /// [`DEFAULT_REACH_SELECTION`]. A mode other than `off` from this source
    /// applies only to the Vitest runner, because the soundness evidence of
    /// the selection exists for Vitest only. With another runner, the run
    /// adds no probes and builds the run of an `off` mode.
    Default,
}

/// The reach selection mode of a run when neither the caller nor the config
/// sets one (issue #5533).
pub const DEFAULT_REACH_SELECTION: ReachSelectionMode = ReachSelectionMode::On;

/// The cap of the measured test time of one mutant (issues #5501 and
/// #5538). A mutant whose estimate is over the cap runs its covering tests
/// in stages. When the measured time reaches the cap before each covering
/// test ran and no test killed it, it is `pending` with the reason
/// `mutant-time-cap`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MutantTimeCap {
    /// [`DEFAULT_MUTANT_TIME_CAP`], and no cap in a `--kill-matrix` run: a
    /// capped mutant gives no complete kill evidence.
    #[default]
    Default,
    /// No cap.
    Off,
    /// The given cap.
    Limit(Duration),
}

/// The default cap of the estimated test time of one mutant: 1.5 times the
/// dry-run time of its covering tests and the setup time of their files.
pub const DEFAULT_MUTANT_TIME_CAP: Duration = Duration::from_secs(180);

impl MutantTimeCap {
    /// The cap of a run, `None` for no cap.
    #[must_use]
    pub const fn resolve(self, kill_matrix: bool) -> Option<Duration> {
        match self {
            Self::Default if kill_matrix => None,
            Self::Default => Some(DEFAULT_MUTANT_TIME_CAP),
            Self::Off => None,
            Self::Limit(cap) => Some(cap),
        }
    }
}

/// The tests of the retry that confirms a survivor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryScope {
    /// Each passing test of the test files of the covering tests. A test
    /// can read a value that an earlier test of its file cached, so the dry
    /// run attributes no hit to it (issue #3670). The wide set finds that
    /// test.
    #[default]
    File,
    /// Only the tests of the first run, again in a fresh companion. The
    /// retry costs about as much as the first run, but it does not find the
    /// test of a cached value, so a survivor is weaker evidence.
    Covering,
}

impl RetryScope {
    /// The value of `--retry-scope` and `mutation.retryScope`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Covering => "covering",
        }
    }

    /// True for the default wide scope.
    #[must_use]
    pub const fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }
}

/// Options of [`crate::replay_mutation`]: one export called on the original
/// and on one mutant.
#[derive(Debug, Clone, Default)]
pub struct MutationReplayOptions {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The root-relative path of the file of the mutant, with forward
    /// slashes.
    pub file: String,
    /// The id of the mutant.
    pub mutant_id: String,
    /// The original byte span of the mutant. Two mutants can share an id
    /// in runs of other scopes, so the span selects the mutant.
    pub span: (u32, u32),
    /// The operator of the mutant, which finds the mutant faster and also
    /// for an opt-in operator. `None` tries each operator.
    pub operator: Option<Operator>,
    /// The export to call. `None` calls the export whose declaration holds
    /// the function of the mutant.
    pub export: Option<String>,
    /// The arguments of each call, in the replay encoding. `None` replays
    /// the inputs that a `--record-args values` run recorded for the
    /// export, up to the first witness.
    pub args: Option<Vec<serde_json::Value>>,
    /// The JavaScript runtime, as for a run.
    pub runtime: Option<PathBuf>,
    /// The config file of the test runner, as for a run.
    pub runner_config: Option<PathBuf>,
    /// The selected Vitest projects, as for a run.
    pub runner_projects: Vec<String>,
    /// The time limit of one call, at most 10 minutes. `None` uses 5
    /// seconds.
    pub call_timeout: Option<Duration>,
    /// The timeout of the companion `init`. `None` uses 120 seconds.
    pub runner_timeout: Option<Duration>,
}

/// A phase event of a mutation run, for a caller that shows progress.
///
/// [`crate::run_mutation_with_progress`] sends the events in run order. A
/// run with no covered mutant and no test file skips the runner phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MutationProgress {
    /// The plan is ready. The runner setup starts: the runtime, the
    /// companion install and the runner start.
    Setup {
        /// The planned mutants.
        mutants: usize,
    },
    /// The baseline run starts: the test files run with no active mutant.
    Baseline {
        /// The test files of the baseline run.
        test_files: usize,
    },
    /// The mutant runs. The first event has `done` 0, and each finished
    /// mutant sends one event.
    Mutants {
        /// The mutants that finished.
        done: usize,
        /// The mutants that this phase runs. A cached result is not in it.
        total: usize,
    },
    /// The retries of survivors and timeouts. The first event has `done` 0.
    Retries {
        /// The retries that finished.
        done: usize,
        /// The retries that this phase runs.
        total: usize,
    },
    /// The tests stopped. The worktree check, the survivor type check and
    /// the report start.
    Finalize,
}

/// Receives the [`MutationProgress`] events of a run. The scheduler sends
/// the mutant events from its worker threads.
pub type MutationProgressSink<'a> = &'a (dyn Fn(MutationProgress) + Sync);

/// Options of [`crate::validate_mutation_claims`].
#[derive(Debug, Clone, Default)]
pub struct MutationClaimsOptions {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The bytes of the claim document.
    pub document: Vec<u8>,
    /// The JavaScript runtime, as for a run.
    pub runtime: Option<PathBuf>,
    /// The config file of the test runner, as for a run.
    pub runner_config: Option<PathBuf>,
    /// The selected Vitest projects, as for a run.
    pub runner_projects: Vec<String>,
    /// The timeout of the companion `init` and of each run of a test file.
    /// `None` uses 120 seconds.
    pub runner_timeout: Option<Duration>,
}

/// Options of [`crate::verify_mutation_tests`].
#[derive(Debug, Clone, Default)]
pub struct MutationVerifyTestsOptions {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The base ref. The base code is the merge base of this ref and `HEAD`.
    /// `None` detects the base ref the same way as a run.
    pub base: Option<String>,
    /// The JavaScript runtime, as for a run.
    pub runtime: Option<PathBuf>,
    /// The config file of the test runner, as for a run.
    pub runner_config: Option<PathBuf>,
    /// The selected Vitest projects, as for a run.
    pub runner_projects: Vec<String>,
    /// The timeout of the companion `init` and of each run of a test file.
    /// `None` uses 120 seconds.
    pub runner_timeout: Option<Duration>,
}

/// Options of [`crate::validate_mutation_laws`].
#[derive(Debug, Clone, Default)]
pub struct MutationLawsOptions {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The bytes of the law document.
    pub document: Vec<u8>,
    /// The JavaScript runtime, as for a run.
    pub runtime: Option<PathBuf>,
    /// The config file of the test runner, as for a run.
    pub runner_config: Option<PathBuf>,
    /// The selected Vitest projects, as for a run.
    pub runner_projects: Vec<String>,
    /// The timeout of the companion `init`. `None` uses 120 seconds.
    pub runner_timeout: Option<Duration>,
}

/// Options of [`crate::run_mutation`] and [`crate::plan_mutation`].
#[derive(Debug, Clone, Default)]
pub struct MutationRunOptions {
    /// Shared project, config and cache options.
    pub analysis: AnalysisOptions,
    /// The code to mutate.
    pub scope: MutationRunScope,
    /// The operators to use. `None` uses the default set
    /// (`Operator::DEFAULT`).
    pub operators: Option<Vec<Operator>>,
    /// Keep mutants near a file system, process, network or database sink.
    /// Only an explicit caller option can set this, never project config,
    /// because the run has no sandbox copy.
    pub allow_side_effects: bool,
    /// Execute all covering tests and retain complete killing test sets.
    pub kill_matrix: bool,
    /// The `--kill-matrix-for` targets: test files or runner test ids. Each
    /// mutant that a target test covers runs its target tests without bail.
    /// After a target kill, its other covering tests run with bail. A mutant
    /// that no target kills is `not_killed_by_target`, unless
    /// `kill_matrix_full` is set. The other mutants are `pruned`. Exclusive
    /// with `kill_matrix`.
    pub kill_matrix_targets: Vec<String>,
    /// Run the other covering tests of each target mutant also when no target
    /// kills it, and retry each survivor (`--kill-matrix-full`). Each mutant
    /// then gets a final status. Needs `kill_matrix_targets`.
    pub kill_matrix_full: bool,
    /// The maximum number of covered mutants to run, in rank order. A
    /// mutant that no dry-run test covers is `no_coverage` and does not
    /// count. The others become `pending`.
    pub max_mutants: Option<usize>,
    /// The maximum number of mutants on one source line, chosen at plan time
    /// in a fixed operator order. The others become `pending` with the reason
    /// `sampled-out`, and the run never executes them. `None` uses the
    /// `mutation.mutantsPerLine` config key, else keeps each mutant. A run of
    /// `mutant_ids` never samples.
    pub mutants_per_line: Option<usize>,
    /// Widen each changed line of the changed-code scope to the whole
    /// function that holds it. The other scopes ignore it. `false` still
    /// uses the `mutation.functionScope` config key.
    pub function_scope: bool,
    /// Run in a dirty git worktree, or outside a git worktree. The run still
    /// compares the worktree after the run.
    pub allow_dirty: bool,
    /// The JavaScript runtime. `None` uses the runtime of the runner from
    /// `PATH`: `node` for `node:test`, `bun` for `bun test`, and `node`,
    /// then `bun`, for Vitest.
    pub runtime: Option<PathBuf>,
    /// The number of companion processes. `None` uses one for each usable
    /// core up to 4 and half the cores above 4, capped by the memory.
    pub concurrency: Option<usize>,
    /// The time budget of the run. Mutants that did not start before it
    /// ends become `pending`.
    pub time_budget: Option<Duration>,
    /// The timeout of the companion `init` and the dry run. `None` uses
    /// 120 seconds.
    pub runner_timeout: Option<Duration>,
    /// The config file of the test runner, for example a separate Vitest
    /// config of the integration tests. A relative path is relative to the
    /// project root. The file must exist inside the project root. `None`
    /// uses the `mutation.runnerConfig` config key, else the default config
    /// discovery of the runner. Only the Vitest runner reads a config file.
    pub runner_config: Option<PathBuf>,
    /// The names of the Vitest projects that the run uses, as the Vitest
    /// `--project` flag selects them. Empty uses the
    /// `mutation.runnerProjects` config key, else each project. Only the
    /// Vitest runner reads it.
    pub runner_projects: Vec<String>,
    /// The files that the caller writes after the run, for example the
    /// `--output-file` report. The worktree check leaves them out, so an old
    /// report does not make the worktree dirty. A relative path is relative
    /// to the process directory, as the caller writes it.
    pub output_paths: Vec<PathBuf>,
    /// Type-check each survived mutant through the TypeScript-Go companion
    /// of `--type-aware`. A survivor whose mutated file does not type-check
    /// becomes `compile_error` and leaves the score. The run fails before
    /// the tests start when no trusted companion exists.
    pub typecheck: bool,
    /// Reuse the final results in the outcome journal of an interrupted
    /// earlier run, and run only the other mutants. A journal of other
    /// inputs stops the run with `FALLOW_MUTATION_RESUME_MISMATCH`. With no
    /// journal, the run starts from the beginning and the report says so.
    /// Without this option, the run starts a new journal.
    pub resume: bool,
    /// Run only the mutants with these ids, for example the survivors of an
    /// earlier report after new tests. Each id must be in the plan of the
    /// scope, or the run fails with `FALLOW_MUTATION_UNKNOWN_MUTANT`. Empty
    /// runs each mutant of the scope.
    pub mutant_ids: Vec<String>,
    /// Allow a dirty worktree when each dirty path is a test file: a path
    /// that the test path rules match, or a test file of the plan. Another
    /// dirty path fails the run with `FALLOW_MUTATION_NON_TEST_CHANGE`, so
    /// the run proves a change of the tests only. `allow_dirty` wins.
    pub test_changes_only: bool,
    /// Record the arguments of the changed exported functions in a record
    /// pass after the mutant runs. Off by default.
    pub record_args: RecordArgsMode,
    /// Replay each recorded input of each `reverted-change` mutant on the
    /// base body and on the head body, and report the inputs whose results
    /// differ. Needs a changed scope, the `reverted-change` operator and
    /// [`RecordArgsMode::Values`]. Off by default.
    pub divergences: bool,
    /// Run an observe pass after the mutant runs and give each `survived`
    /// mutant of a pure expression site an advisory `cause`. Off by default.
    pub survivor_causes: bool,
    /// The selection of the dry-run test files by recorded function reach.
    /// Off by default for programmatic callers; the CLI resolves unset
    /// inputs to [`DEFAULT_REACH_SELECTION`] with
    /// [`ReachSelectionSource::Default`].
    pub reach_selection: ReachSelectionMode,
    /// Where `reach_selection` comes from. With
    /// [`ReachSelectionSource::Default`], a mode other than `off` applies
    /// only to the Vitest runner.
    pub reach_selection_source: ReachSelectionSource,
    /// The tests of the retry that confirms a survivor. The default is
    /// [`RetryScope::File`].
    pub retry_scope: RetryScope,
    /// The cap of the estimated test time of one mutant.
    pub mutant_time_cap: MutantTimeCap,
    /// Dry-run the test files a second time before the mutant runs. A test
    /// that does not repeat its result or the mutants that it reaches becomes
    /// a baseline failure, so it decides no mutant status. Off by default.
    pub repeat_dry_run: bool,
    /// The authored mutants to run with the operator mutants (`--mutants`).
    /// The report holds them in its `authored` section, outside the score.
    pub authored: Vec<AuthoredMutantSpec>,
    /// Skip covered static mutants (module-level code executed during module
    /// load) without running tests, marking them `pruned` with `prune_reason`
    /// `ignored-static` and excluding them from the score. `None` defers to
    /// `mutation.ignoreStatic` (default `false`); `Some(bool)` overrides it.
    pub ignore_static: Option<bool>,
}
