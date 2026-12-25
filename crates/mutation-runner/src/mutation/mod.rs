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
mod companion_temp;
pub(crate) mod discovery;
pub(crate) mod dry_run_cache;
pub mod id_epoch;
pub(crate) mod journal;
pub(crate) mod kill_matrix;
pub(crate) mod last_report;
pub(crate) mod laws;
pub(crate) mod manifest;
pub(crate) mod node_args;
mod overlay_file;
pub(crate) mod protocol;
pub(crate) mod recorded_args;
pub(crate) mod replay;
pub(crate) mod report;
pub(crate) mod result_cache;
pub(crate) mod run_dir;
pub mod runner_select;
pub mod runner_version;
pub(crate) mod scheduler;
pub(crate) mod setup_timeout;
pub(crate) mod transport;
pub(crate) mod typecheck;
pub(crate) mod typecheck_precheck;
pub(crate) mod verdicts;
pub(crate) mod verify_tests;
pub(crate) mod worktree;

/// The model runs link `node_modules` with a Unix symlink.
#[cfg(all(test, unix))]
mod cache_model;
#[cfg(all(test, unix))]
mod e2e_authored_tests;
#[cfg(all(test, unix))]
mod e2e_cache_key_tests;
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

use fallow_io::path_guard::CacheTarget;
use std::time::Duration;

pub use authored::{
    AuthoredMutantSpec, MAX_AUTHORED_INPUT_BYTES, authored_patch_sha256, parse_authored_mutants,
};
pub(crate) use authored::{authored_region, validate_authored_mutants};
pub use claims::MAX_CLAIMS_INPUT_BYTES;
pub use fallow_engine::mutation::Operator;
pub(crate) use last_report::mutation_witness_store;
pub use last_report::{
    last_mutation_report_path, remove_finished_mutation_journal, save_last_mutation_report,
};
pub use laws::MAX_LAWS_INPUT_BYTES;
pub use report::{
    baseline_blocked_run_error, complete_file_digests, gate_measurements, unreliable_gate_error,
};
pub use scheduler::control::split_control_run_failure;
pub use verdicts::{MAX_VERDICT_INPUT_BYTES, apply_mutation_verdicts, validate_mutation_verdicts};

use crate::AnalysisOptions;

pub use fallow_engine::programmatic::mutation::TEST_RUN_PLAN_ENV;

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

pub use fallow_engine::programmatic::mutation::{
    DEFAULT_MUTANT_TIME_CAP, DEFAULT_REACH_SELECTION, DryRunScope, MutantTimeCap, MutationRunScope,
    ReachSelectionMode, ReachSelectionSource, RecordArgsMode, RetryScope,
};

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
    /// The type check of the mutants before their tests starts
    /// (`--typecheck=all`).
    Precheck {
        /// The mutants that the check reads.
        mutants: usize,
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
pub type MutationRunOptions = fallow_engine::programmatic::mutation::RunOptions<
    Option<Vec<Operator>>,
    Vec<AuthoredMutantSpec>,
>;
