//! The mutant scheduler (`protocol.md` sections 4, 8, 9 and 10).
//!
//! The scheduler owns every decision: the dry run, the mutant-to-test map,
//! the test order, bail, timeouts, retries and the final status. It talks to
//! companions only through [`CompanionLink`], so tests drive it with a fake
//! transport.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fallow_output::{MutantAttempt, MutantFailureKind, MutantStatus, MutantTimeoutCause};
use rustc_hash::{FxHashMap, FxHashSet};

use super::manifest::RunnerRange;
use super::protocol::{
    Capabilities, DryRunResult, DryTest, InitRequest, LinkFault, Ready, ReloadMethod, Request,
    Response, RunRequest, RunResult, RunStatus, SharedPass, TestStatus,
};
use super::setup_timeout::{self_check_help, setup_timeout_hint};
use super::transport::{CompanionLink, CompanionSpawner, SpawnFailure};
use super::{DryRunScope, MutationProgress, MutationProgressSink, RetryScope};
use reserve::{CompanionStart, PhaseDeadline, Retry};

mod adopt;
mod attempt;
mod check_parts;
mod classification;
pub mod clock;
pub(super) mod control;
mod dry_facts;
mod dry_phase;
mod dry_store;
mod error_kill;
mod error_proof;
mod evidence;
mod findings;
mod isolated_kill;
mod jobs;
mod kill_order;
mod loop_rest;
mod overlay;
mod partial_kill;
mod primary;
pub use overlay::{OverlayOutcome, ScheduledOverlay};
mod time_cap;
mod timeout_check;
mod timeout_confirm;
pub use time_cap::CappedMutant;
use time_cap::JobStart;
mod reach_select;
mod repeat_dry;
pub use reach_select::{
    KeptBy, ReachConfig, ReachLookup, ReachOutcome, ReachSelection, ShareProbes, is_probe,
};
pub mod modes;
mod retry_set;
mod split;
pub mod targets;
mod unreliable;
mod verdict;
mod window;
mod worker_checks;
use adopt::{Proven, TestIndex};
use classification::attempt_record;
use dry_facts::{DryRunFacts, covering_tests, read_dry_run, record_dry_run, reported_duplicates};
use dry_phase::{WarmLink, checked_jobs, holds, no_coverage_for_all, read_dry_phase, shutdown_all};
pub use dry_store::StoredTest;
use dry_store::joined_dry_phase;
pub use dry_store::{DryRunEntry, DryRunLookup, StoredDryRun};
use findings::{no_covering_test_message, undiscovered_finding};
use jobs::build_jobs;
pub use primary::with_listed_test_files;
use primary::{Primary, start_primary};
use targets::{TargetFiles, check_targets, config_targets, retries_unique_kill};
pub use unreliable::LostCoverage;
use window::{loop_budget_ms, round_ms, scaled_ms, timeout_ms};
mod stored;

use stored::journal_first_run;
pub use stored::overlay_entry_id;
pub use stored::{CachedResult, OutcomeJournal, ResultLookup};

use control::{
    CONFIRMATION_RUN_FAILURE, CONTROL_RUN_FAILURE, ControlCheck, ControlMemo, ControlOutcome,
    ControlVerdict, FailedTest, RESTARTED_DRY_RUN_FAILURE, control_fault, control_outcome,
    first_line, note_control_failures, note_restarted_baseline_failure, parallel_state_hint,
    sorted_tests,
};

/// The extra wait of the watchdog after `timeout_ms` (section 8).
const WATCHDOG_GRACE_MS: u64 = 2000;

/// One planned mutant, in rank order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledMutant {
    pub id: String,
    /// The root-relative source file.
    pub file: String,
    /// The first line of the enclosing function. `None` for code outside
    /// each function. The test order of a run uses it (issue #5500).
    pub function: Option<u32>,
    /// True when the mutant span overlaps an added line of the diff.
    pub in_diff: bool,
    pub policy: fallow_engine::mutation::MutantPolicy,
    /// Priority tier for execution dispatch. Lower tiers run first, and equal
    /// tiers run cheapest-test-first.
    pub priority_tier: fallow_engine::mutation::OperatorTier,
}

/// What the scheduler runs.
#[derive(Debug, Clone)]
pub struct SchedulePlan {
    /// The planned mutants in rank order.
    pub mutants: Vec<ScheduledMutant>,
    /// The mutants that the static map marks `no_coverage`, in plan order.
    /// A dry-run hit on one is a static map miss: the scheduler runs it like
    /// a planned mutant and reports the miss (architecture section 11).
    pub unreached: Vec<ScheduledMutant>,
    /// The mutants after the `--max-mutants` limit, in rank order. A pending
    /// mutant that no passing dry-run test hits gets `no_coverage`, so the
    /// coverage does not depend on the limit. If a mutant that counts toward
    /// the limit has no covering test, the next covered pending mutant runs
    /// in its place.
    pub pending: Vec<ScheduledMutant>,
    /// The mutants that the `--mutants-per-line` limit left out. The
    /// scheduler never runs them. A mutant that no passing dry-run test
    /// covers gets `no_coverage`, so the coverage does not depend on the
    /// limit.
    pub sampled_out: Vec<ScheduledMutant>,
    /// Each mutant id of the plan. A hit outside this set stops the run.
    pub known_ids: FxHashSet<String>,
    /// The static test files of the plan.
    pub test_files: Vec<String>,
    /// The static test files of each source file.
    pub file_test_files: BTreeMap<String, Vec<String>>,
    /// The test files that reach each source file of the plan through static
    /// imports, also through a module that `vi.mock` replaces. A superset of
    /// `file_test_files`, used for the dry-run facts that the store keeps.
    pub reaching_test_files: BTreeMap<String, Vec<String>>,
    /// The authored edits without a switch host, in entry `id` order.
    pub overlays: Vec<ScheduledOverlay>,
    /// Static test files reaching each overlay source file, kept separate from
    /// `file_test_files` and `test_files` so overlay-only files never alter the
    /// switch baseline.
    pub overlay_file_test_files: BTreeMap<String, Vec<String>>,
}

impl SchedulePlan {
    /// A reach audit can find tests even if the static map is empty.
    fn has_switch_work(&self, scope: DryRunScope) -> bool {
        (scope == DryRunScope::AllListed || !self.test_files.is_empty())
            && (!self.mutants.is_empty() || !self.unreached.is_empty())
    }

    /// A target run skips overlays. Other runs need a test for an overlay.
    pub fn needs_runner(&self, scope: DryRunScope, targeted: bool) -> bool {
        !self.mutants.is_empty()
            || self.has_switch_work(scope)
            || (!targeted
                && !self.overlays.is_empty()
                && self
                    .overlay_file_test_files
                    .values()
                    .any(|files| !files.is_empty()))
    }

    /// The number of planned mutants inside the `--max-mutants` limit.
    fn limited_count(&self) -> usize {
        self.mutants
            .iter()
            .filter(|mutant| mutant.policy == fallow_engine::mutation::MutantPolicy::Standard)
            .count()
    }
}

fallow_types::flag_set! {
    /// Flags for [`ScheduleConfig`].
    pub(crate) struct ScheduleConfigFlags {
        /// Collect exact test-to-mutant kill evidence without bail.
        KILL_MATRIX,
        /// In target mode, run the other covering tests also after a target
        /// survivor, and retry each survivor. Without it, a mutant that no
        /// target kills is `not_killed_by_target`, and only a unique target kill
        /// gets a retry.
        TARGET_FULL,
        /// Dry-run the test files a second time and make each test that does
        /// not repeat its result or its hits a baseline failure (issue #5994).
        REPEAT_DRY_RUN,
        /// Skip covered static mutants without running tests, marking them
        /// `pruned` with `prune_reason` `ignored-static`.
        IGNORE_STATIC,
    }
}

/// How the scheduler runs.
#[derive(Debug, Clone)]
pub struct ScheduleConfig {
    /// The `init` request of each companion.
    pub init: InitRequest,
    /// The supported runner versions.
    pub runner: RunnerRange,
    /// The number of companions that run mutants.
    pub concurrency: usize,
    pub(crate) flags: ScheduleConfigFlags,
    /// The `--kill-matrix-for` targets: test files or runner test ids. Empty
    /// outside target mode. In target mode, a mutant runs its covering target
    /// tests without bail, then its other covering tests with bail.
    pub targets: Vec<String>,
    /// The timeout of `init` and the first `dry_run`. It is also the minimum
    /// dry-run timeout of a respawned companion.
    pub runner_timeout: Duration,
    /// The end of the time budget.
    pub deadline: Option<Instant>,
    /// The clock that the time budget reads.
    pub clock: Arc<dyn clock::Clock>,
    /// The result cache. `None` runs each covered mutant.
    pub cache: Option<Arc<dyn ResultLookup>>,
    /// Which test files to dry-run.
    pub dry_run_scope: DryRunScope,
    /// The stored dry-run facts of each test file. `None` dry-runs each file.
    pub dry_runs: Option<Arc<dyn DryRunLookup>>,
    /// The reach selection of the dry-run files, when the run selects by reach.
    pub reach: Option<ReachConfig>,
    /// The outcome journal. It receives each final result when it is final,
    /// and gives the results of an interrupted earlier run on `--resume`.
    pub journal: Option<Arc<dyn OutcomeJournal>>,
    /// The tests of the retry that confirms a survivor.
    pub retry_scope: RetryScope,
    /// The cap of the estimated test time of one mutant (issue #5501).
    pub mutant_time_cap: Option<Duration>,
}

fallow_types::flag_set! {
    /// Flags for [`MutantOutcome`].
    pub(crate) struct MutantOutcomeFlags {
        /// Both watchdogs stopped the mutant and the control did not pass.
        CLOCK_UNCONFIRMED,
        /// True only for exact requested membership with terminal pass or fail results.
        KILL_MATRIX_COMPLETE,
        STATIC_MUTANT,
        /// True when the status comes from a first run and a retry.
        RETRIED,
        /// True when the result comes from the result cache. The mutant did not
        /// run.
        CACHED,
        /// True when the result comes from the journal of an interrupted run.
        /// The mutant did not run.
        RESUMED,
    }
}

/// The result of one mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutantOutcome {
    pub(crate) flags: MutantOutcomeFlags,
    pub status: MutantStatus,
    /// The `prune_reason` when `status` is `Pruned` (`no-target-coverage` or
    /// `ignored-static`). `None` for other statuses.
    pub prune_reason: Option<&'static str>,
    pub killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count.
    pub killing_tests: Vec<String>,
    pub covering_tests: Vec<String>,
    pub duration_ms: Option<u64>,
    /// The first run and the retry of a `retried` mutant. Empty otherwise.
    pub attempts: Vec<MutantAttempt>,
    /// What stopped the run that gave a `timeout` status. Confirmed timeouts
    /// keep their cause in the result cache; the journal stores no timeout.
    pub timeout_cause: Option<MutantTimeoutCause>,
    /// How the deciding run of a `killed` mutant detected it. `None` for
    /// each other status, for a stored result, and when the runner did not
    /// state the kind.
    pub failure_kind: Option<MutantFailureKind>,
}

impl MutantOutcome {
    fn no_coverage() -> Self {
        Self {
            flags: MutantOutcomeFlags::empty(),
            status: MutantStatus::NoCoverage,
            prune_reason: None,
            killed_by: None,
            killing_tests: Vec::new(),
            covering_tests: Vec::new(),
            duration_ms: None,
            attempts: Vec::new(),
            timeout_cause: None,
            failure_kind: None,
        }
    }
}

/// A test or test file that failed with no active mutant.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BaselineFailure {
    pub file: Option<String>,
    pub test_id: Option<String>,
    pub message: Option<String>,
    /// The mutants that ran without this test, because it did not pass in
    /// the dry run of a restarted companion or in a control run during the
    /// mutant runs. Sorted. Empty for a failure of the first dry run and of
    /// the self-check.
    pub mutant_ids: Vec<String>,
}

/// An error that did not stop the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFinding {
    pub code: &'static str,
    pub message: String,
    pub mutant_id: Option<String>,
    pub stderr_tail: Option<String>,
}

/// The wall time of each scheduler phase.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScheduleTimings {
    pub setup: Duration,
    pub dry_run: Duration,
    pub mutants: Duration,
    pub retry: Duration,
    /// The summed worker time of the survivor retries that ran each test
    /// of their test files.
    pub retry_wide_worker: Duration,
    /// The wall time of the whole-file overlay pass.
    pub overlay: Duration,
}

/// The result of a schedule.
#[derive(Debug, Clone)]
pub struct ScheduleOutcome {
    pub ready: Option<Ready>,
    pub results: FxHashMap<String, MutantOutcome>,
    /// Results of whole-file overlay edits, keyed by document entry `id`.
    pub overlay_results: FxHashMap<String, OverlayOutcome>,
    /// Current baseline test files, keyed by opaque runner test id.
    pub test_files: FxHashMap<String, String>,
    /// The test ids that the dry run reports more than one time, sorted.
    pub duplicate_test_ids: Vec<String>,
    pub baseline_failures: Vec<BaselineFailure>,
    /// The mutants that ran without one of their covering tests. Empty after
    /// the schedule ends.
    pub lost_coverage: LostCoverage,
    pub unloaded_paths: Vec<String>,
    /// The static test files that the runner does not list, in plan order. Their
    /// tests never ran, so the result of their mutants is not conclusive.
    pub undiscovered_test_files: Vec<String>,
    pub findings: Vec<ScheduleFinding>,
    /// The mutants whose retries the time budget cut short, sorted: a survivor
    /// or a timeout that keeps its first status, and a `flaky` mutant whose
    /// two `error` kills got no deciding run.
    pub unretried: Vec<String>,
    /// The mutants that `--mutant-time-cap` left `pending` (issue #5501).
    pub capped: BTreeMap<String, CappedMutant>,
    pub timings: ScheduleTimings,
    pub workers: usize,
    /// The cache key of each mutant that ran or that the journal resumed.
    /// Empty without a cache and without a journal.
    pub cache_keys: FxHashMap<String, String>,
    /// The pending mutants that took the place of an uncovered planned
    /// mutant inside the `--max-mutants` limit, in rank order.
    pub promoted: Vec<String>,
    /// Each `--kill-matrix-for` target with the dry-run tests that it
    /// selects, in the given order. Empty outside target mode.
    pub targets: Vec<targets::ResolvedTarget>,
    /// The mutant runs and their time in each worker mode. `None` when no
    /// run stated a mode.
    pub worker_modes: Option<modes::WorkerModeCounts>,
    /// The test files whose dry-run facts came from the store.
    pub dry_run_reused: usize,
    /// The test files that the first dry run ran, because the store had no
    /// valid facts for them. Zero without a store.
    pub dry_run_missed: usize,
    /// The count of missed test files for each reason, see `dry_store`.
    pub dry_run_miss_reasons: BTreeMap<&'static str, usize>,
    /// The new dry-run facts of each test file, for the store.
    pub dry_run_entries: Vec<DryRunEntry>,
    /// The reach selection and the probe ids of the dry run.
    pub reach: Option<ReachOutcome>,
    /// The test files and observed paths of an audit.
    pub reach_audit: Option<fallow_output::MutationReachAudit>,
    /// A signal stopped the mutant runs. Each mutant whose run did not end
    /// before the signal is `pending`.
    pub interrupted: bool,
}

impl ScheduleOutcome {
    /// An outcome with no result.
    fn empty() -> Self {
        Self {
            ready: None,
            results: FxHashMap::default(),
            overlay_results: FxHashMap::default(),
            test_files: FxHashMap::default(),
            duplicate_test_ids: Vec::new(),
            baseline_failures: Vec::new(),
            lost_coverage: LostCoverage::default(),
            unloaded_paths: Vec::new(),
            undiscovered_test_files: Vec::new(),
            findings: Vec::new(),
            unretried: Vec::new(),
            capped: BTreeMap::new(),
            timings: ScheduleTimings::default(),
            workers: 0,
            cache_keys: FxHashMap::default(),
            promoted: Vec::new(),
            targets: Vec::new(),
            worker_modes: None,
            dry_run_reused: 0,
            dry_run_missed: 0,
            dry_run_miss_reasons: BTreeMap::new(),
            dry_run_entries: Vec::new(),
            reach: None,
            reach_audit: None,
            interrupted: false,
        }
    }
}

/// Why the run stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleError {
    /// A companion file changed after install (fail-closed rule 1).
    Integrity(String),
    /// The first companion did not start, load the runner, or dry-run.
    Setup {
        message: String,
        stderr_tail: Option<String>,
        /// The watchdog fired before the companion answered.
        timed_out: bool,
    },
    /// The runner version is outside the manifest range.
    RunnerVersion(String),
    /// A hit names a mutant outside the plan (fail-closed rule 9).
    UnknownHit(String),
    /// An error outside each test file failed the dry run.
    Baseline(Vec<String>),
    /// The control run of the self-check, with no active mutant, did not pass
    /// through the run path of a mutant run.
    RunPath { message: String, help: String },
    /// No `--kill-matrix-for` target selects a test of the dry run. Each
    /// target has the reason.
    UnmatchedTargets(Vec<targets::ResolvedTarget>),
    /// The runner cannot run a subset of the tests of a file, so the target
    /// tests cannot run apart from the other tests.
    TargetsNeedTestFilter,
    /// A `--kill-matrix-for` target selects a test with a duplicate test id.
    DuplicateTargetTestIds(Vec<String>),
}

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integrity(message)
            | Self::RunnerVersion(message)
            | Self::Setup { message, .. }
            | Self::RunPath { message, .. } => f.write_str(message),
            Self::UnknownHit(id) => write!(
                f,
                "the runner reported a hit for mutant `{id}`, which is not in the plan; the instrumented files do not match the plan"
            ),
            Self::Baseline(messages) => write!(
                f,
                "the test suite fails with no active mutant: {}",
                messages.join("; ")
            ),
            Self::UnmatchedTargets(targets) => f.write_str(&targets::unmatched_message(targets)),
            Self::TargetsNeedTestFilter => f.write_str(
                "the runner cannot run single tests, so --kill-matrix-for cannot run the target tests apart from the other tests",
            ),
            Self::DuplicateTargetTestIds(ids) => f.write_str(&targets::duplicate_message(ids)),
        }
    }
}

fallow_types::flag_set! {
    /// Flags for [`Job`].
    struct JobFlags {
        STATIC_MUTANT,
        /// False when a covering-test duration comes from a test run of the
        /// project. That run can be much faster than a companion (file
        /// parallelism, its own pool), so a loop budget from its durations can
        /// be too short, and a loop timeout gets the doubled retry.
        LOOP_SETTLES,
        /// The job is the retry of a timeout that the watchdog ended before the
        /// runner gave a result. A control run then measures the host before
        /// the retry, see [`Worker::widen_for_load`] (issue #5561).
        WATCHDOG_RETRY,
        /// The job is the confirmation retry of a load-era non-assertion error
        /// kill (issue #6127).
        ERROR_KILL_RETRY,
        /// Each `error` kill of the job needs a passing control run, also on a
        /// quiet host (issue #7301).
        CONTROLS_ERROR_KILL,
        /// The job is the retry of a kill by a test that then failed with no
        /// active mutant. The first run is no evidence, so this retry alone
        /// decides the status (issue #7324).
        REPLACES_VOID_KILL,
        /// True when `--mutant-time-cap` stopped this job before all covering
        /// tests ran, so its `tests` are a strict subset of its covering tests.
        PARTIAL_STAGES,
        /// The run asks the companion to run each test file alone when a
        /// process of more than one file passes (issue #6280). Set for the retry
        /// of a survivor and for the target run of the target-first mode. A
        /// static survivor gets no retry, so it keeps the result of its batches:
        /// the runs of each file alone cost as much as its first run again.
        ISOLATE_PASSING_BATCHES,
        /// The companion can run the test files of the job in one process
        /// that does not isolate them. Set by [`Job::for_first_pass`].
        SHARE_PROCESS,
        /// The job is the retry of a survivor whose first run used such a
        /// process. The first run had the state of the earlier files, so this
        /// retry alone decides the status.
        CONFIRMS_SHARED_PASS,
    }
}

/// One mutant to run.
#[derive(Debug, Clone)]
struct Job {
    id: String,
    /// The covering tests, fastest first.
    tests: Vec<String>,
    /// The covering `--kill-matrix-for` target tests, fastest first. Empty
    /// outside target mode.
    targets: Vec<String>,
    timeout_ms: u64,
    /// The test CPU time after which the companion ends a test that still
    /// evaluates instrumented code: `1.5 *` the covering-test time plus
    /// [`window::LOOP_BUDGET_BASE_MS`].
    loop_budget_ms: u64,
    /// `1.5 *` the setup time of the covering test files, rounded up. Only
    /// the watchdog waits for it (section 8).
    setup_ms: u64,
    flags: JobFlags,
    /// The sorted test files of `tests`.
    test_files: Vec<String>,
    /// The result cache key. `None` without a cache and without a journal.
    cache_key: Option<String>,
    /// The tests and the timeout of the retry of a survivor, when the retry
    /// runs more tests than the first run. A test can read a value that an
    /// earlier test of its file cached, so the dry run attributes no hit to
    /// it (issue #3670). `None` for a static mutant and for a run of whole
    /// files.
    confirmation: Option<(Vec<String>, u64)>,
    /// The tests of the first run, for the retry of a survivor with a
    /// confirmation set. A kill by a test outside this set is no
    /// disagreement with the first run. Empty for each other job.
    first_tests: Vec<String>,
    /// The dry-run time that the retry tests of a survivor add to `tests`.
    /// The time reserve of a budgeted first pass uses it (issue #3665).
    retry_extra_ms: u64,
    /// `1.5 *` the dry-run time of `tests` and the setup time of their
    /// files, rounded up. The split of a wide job compares it with the
    /// queue (issue #5422).
    estimate_ms: u64,
    /// The split job that this job is a part of. `None` for a whole job.
    part: Option<split::Part>,
    /// `(timeout_ms, setup_ms)` before [`Worker::widen_for_load`] expanded the
    /// window, so a follow-up confirmation pass can re-clamp to the remaining
    /// time budget at dispatch.
    load_widened_from: Option<(u64, u64)>,
}

impl Job {
    /// The test files that a companion must dry-run for this job. `None`
    /// means each file of the phase.
    ///
    /// A companion that runs a static mutant without fresh modules is
    /// discarded after the job when its reload restarts it, so a dry run of
    /// the other test files has no use (issue #3650).
    fn dry_scope(&self, caps: Capabilities, restarts_on_reload: bool) -> Option<&[String]> {
        let discarded = self.flags.contains(JobFlags::STATIC_MUTANT)
            && !caps.fresh_modules_per_run
            && restarts_on_reload;
        (discarded && !self.test_files.is_empty()).then_some(self.test_files.as_slice())
    }

    /// The watchdog wait: `timeout_ms`, the file setup time and the grace.
    /// A run with `isolate_passing_batches` can run its tests twice: once in
    /// a process of more files and once with each file alone, so it gets the
    /// test and setup time twice.
    fn watchdog_ms(&self) -> u64 {
        (self.timeout_ms + self.setup_ms).saturating_mul(self.run_passes()) + WATCHDOG_GRACE_MS
    }

    /// How many times one run can run the tests of the job.
    const fn run_passes(&self) -> u64 {
        if self.flags.contains(JobFlags::ISOLATE_PASSING_BATCHES) {
            2
        } else {
            1
        }
    }

    /// The job for the retry of a timeout, with twice the test and setup
    /// time. Host load that slowed the first run often lasts into the retry,
    /// and a real infinite loop still times out.
    fn with_doubled_timeout(mut self) -> Self {
        self.timeout_ms = self.timeout_ms.saturating_mul(2);
        self.loop_budget_ms = self.loop_budget_ms.saturating_mul(2);
        self.setup_ms = self.setup_ms.saturating_mul(2);
        self
    }

    /// The job for the first pass. Its run can use a process that does not
    /// isolate the test files only when a retry with each file alone follows
    /// a survivor. A static survivor gets no such retry. A target job reports
    /// each killing target, and such a process can hide one.
    fn for_first_pass(mut self) -> Self {
        let confirmed = !self.flags.contains(JobFlags::STATIC_MUTANT) && self.targets.is_empty();
        self.flags = self.flags.with_value(JobFlags::SHARE_PROCESS, confirmed);
        self
    }

    /// The job for the retry of a survivor of a process that does not isolate
    /// the test files. The first run then proves nothing, so the retry gets
    /// the limits of the second run of a timeout.
    fn confirming_shared_pass(self) -> Self {
        let mut job = self.with_doubled_timeout();
        job.flags = job.flags.with(JobFlags::CONFIRMS_SHARED_PASS);
        job
    }

    /// The job for the retry of a survivor: each test of the confirmation
    /// set, when the job has one. The test files and the cache key stay the
    /// same, because the set has only tests of the same files.
    fn for_confirmation(mut self) -> Self {
        self.flags = self.flags.with(JobFlags::ISOLATE_PASSING_BATCHES);
        if let Some((tests, timeout_ms)) = self.confirmation.take() {
            self.first_tests = std::mem::replace(&mut self.tests, tests);
            let extra = self.retry_extra_ms.saturating_mul(3).div_ceil(2);
            self.estimate_ms = self.estimate_ms.saturating_add(extra);
            self.loop_budget_ms = loop_budget_ms(timeout_ms);
            self.timeout_ms = timeout_ms;
        }
        self
    }

    /// True when `killed_by` is a test that the confirmation set added: the
    /// first run did not execute it.
    fn is_new_killer(&self, killed_by: Option<&String>) -> bool {
        !self.first_tests.is_empty()
            && killed_by.is_some_and(|test| !self.first_tests.contains(test))
    }
}

fallow_types::flag_set! {
    /// Flags for [`Attempt`].
    struct AttemptFlags {
        /// True only for exact requested membership with terminal pass or fail results.
        KILL_MATRIX_COMPLETE,
        /// A failed control run or a loop timeout of a short job decided the
        /// status, so a retry in a new companion cannot change it.
        SETTLED,
        /// The watchdog ended the run before it gave a result. Only the doubled
        /// retry can then tell host load from a hang, so no load check settles
        /// the timeout (issue #5528).
        NO_RESULT,
        /// True when a load-era non-assertion error kill passed its control check
        /// and must repeat under the mutant before being accepted (issue #6127).
        ERROR_KILL_UNCONFIRMED,
        /// True when the killing test passed in a new control run after the
        /// kill (issue #7324).
        ERROR_KILL_PROVEN,
        /// True when `confirm_new_killer` converted a new-killer failure whose
        /// control check failed or timed out into a fallback `survived` attempt.
        SYNTHETIC_SURVIVOR,
        /// True when the runs of each test file alone decided the status after a
        /// process of more than one file passed (issue #6280).
        ISOLATED_AFTER_PASS,
        /// True when a pass of the attempt comes from a process that
        /// [`JobFlags::SHARE_PROCESS`] allowed. A survivor is then unproven.
        SHARED_PASS,
        /// True when the attempt ended in a timeout without running each covering
        /// test of the job (for example when the time budget skipped the post-loop
        /// follow-up). Such a timeout is not cached under the full key.
        UNCHECKED_TESTS,
    }
}

/// The decision of one attempt.
#[derive(Debug, Clone)]
struct Attempt {
    status: MutantStatus,
    killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count.
    killing_tests: Vec<String>,
    flags: AttemptFlags,
    duration_ms: Option<u64>,
    /// How the run detected the mutant, when the runner states it.
    failure_kind: Option<MutantFailureKind>,
    finding: Option<Box<ScheduleFinding>>,
    /// The covering tests that the companion left out, because they did not
    /// pass in its dry run or in a control run.
    dropped_tests: Vec<String>,
    /// The failed worker run before an isolated retry.
    host_retry: Option<Box<MutantAttempt>>,
    /// What stopped a `timeout` run. `None` for each other status.
    timeout_cause: Option<MutantTimeoutCause>,
    /// The cap facts when `--mutant-time-cap` left the mutant `pending`.
    capped: Option<Box<CappedMutant>>,
}

/// A companion that has sent `ready`, with a dry run or a taken test index.
struct Worker<'a> {
    workers: usize,
    spawner: &'a dyn CompanionSpawner,
    config: &'a ScheduleConfig,
    dry_files: &'a [String],
    link: Option<Box<dyn CompanionLink>>,
    known_tests: FxHashSet<String>,
    /// The test files of the dry run of `link`. `None` means `dry_files`.
    loaded_files: Option<Vec<String>>,
    /// A reload of a companion of this worker gave `restart_required`.
    restarts_on_reload: bool,
    memo: &'a ControlMemo,
    /// The test index of the first dry run, when the runner can take it.
    index: Option<&'a TestIndex>,
    /// The facts of the dry run.
    facts: Option<&'a DryRunFacts>,
    /// The taken tests that did not yet pass in this companion, with the
    /// test file of each.
    unproven: FxHashMap<String, String>,
    /// The taken tests that failed in a control run of a companion of this
    /// worker. A new companion of the worker does not take them again.
    dropped: FxHashSet<String>,
}

enum EnsureError {
    Fatal(ScheduleError),
    Fault(String, Option<String>),
}

impl<'a> Worker<'a> {
    fn new(
        spawner: &'a dyn CompanionSpawner,
        config: &'a ScheduleConfig,
        dry_files: &'a [String],
        memo: &'a ControlMemo,
    ) -> Self {
        Self {
            workers: 1,
            spawner,
            config,
            dry_files,
            link: None,
            known_tests: FxHashSet::default(),
            loaded_files: None,
            restarts_on_reload: false,
            memo,
            index: None,
            facts: None,
            unproven: FxHashMap::default(),
            dropped: FxHashSet::default(),
        }
    }

    fn reset(&mut self) {
        if let Some(mut link) = self.link.take() {
            link.shutdown();
        }
        self.known_tests.clear();
        self.unproven.clear();
        self.loaded_files = None;
    }

    /// True when the companion of this worker dry-ran each of `files`.
    fn holds(&self, files: &[String]) -> bool {
        self.link.is_some() && holds(self.loaded_files.as_deref(), files)
    }

    /// [`Self::ensure`] for the test files of `job`.
    fn ensure_for(
        &mut self,
        job: &Job,
        caps: Capabilities,
    ) -> Result<&mut Box<dyn CompanionLink>, EnsureError> {
        let scope = job.dry_scope(caps, self.restarts_on_reload);
        self.ensure(scope, &job.test_files)
    }

    /// Runs `job` one time. `Err` stops the run. A job with target tests
    /// runs in two phases, see [`Self::attempt_targets`].
    fn attempt(&mut self, job: &Job, caps: Capabilities) -> Result<Attempt, ScheduleError> {
        if job.targets.is_empty() {
            return self.attempt_tests(
                job,
                caps,
                !self.config.flags.contains(ScheduleConfigFlags::KILL_MATRIX),
            );
        }
        self.attempt_targets(job, caps)
    }

    /// Runs the tests of `job` one time. Without `bail`, the attempt keeps
    /// each killing test. `Err` stops the run.
    fn attempt_tests(
        &mut self,
        job: &Job,
        caps: Capabilities,
        bail: bool,
    ) -> Result<Attempt, ScheduleError> {
        let mut allow_check = true;
        loop {
            let needs_reload = !caps.hot_switch
                || (job.flags.contains(JobFlags::STATIC_MUTANT) && !caps.fresh_modules_per_run);
            if needs_reload && self.link.is_some() {
                self.reload();
            }
            match self.ensure_for(job, caps) {
                Ok(_) => {}
                Err(EnsureError::Fatal(error)) => return Err(error),
                Err(EnsureError::Fault(message, tail)) => {
                    self.reset();
                    return Ok(Attempt::runtime_error(job, message, tail));
                }
            }
            let (tests, dropped_tests): (Vec<String>, Vec<String>) =
                job.tests.iter().cloned().partition(|test| {
                    self.known_tests.contains(test) && !self.memo.is_failed(test)
                });
            if tests.is_empty() {
                return Ok(self.no_tests_left(job, dropped_tests));
            }
            let exact_files = job.part.is_none() && dropped_tests.is_empty();
            let run_mode = match self.worker_mode_for(job, &tests, caps, allow_check, exact_files) {
                worker_checks::ModeStep::Mode(mode) => mode,
                worker_checks::ModeStep::Restart => continue,
                worker_checks::ModeStep::RestartWithoutCheck => {
                    allow_check = false;
                    continue;
                }
            };
            let taken = self.taken_of(&tests);
            let evidence::Dispatch {
                mut attempt,
                load_kill,
                mut has_error_killer,
                loop_rest,
                errors,
            } = self.dispatch_run(job, &tests, bail, run_mode, caps)?;
            attempt.record_dropped_tests(dropped_tests);
            let attempt = self.complete_isolated_pass(job, attempt);
            let attempt =
                self.check_unrun_after_loop((job, caps), &loop_rest, run_mode.mode, attempt);
            has_error_killer |= attempt.failure_kind == Some(MutantFailureKind::Error);
            if job.flags.contains(JobFlags::STATIC_MUTANT)
                && !caps.fresh_modules_per_run
                && self.link.is_some()
            {
                self.reload();
            }
            if attempt.needs_exact_control(job) {
                return Ok(attempt);
            }
            let attempt = match self.prove_taken(job, &tests, caps, attempt, &taken)? {
                Proven::Kept(attempt) => attempt,
                Proven::Rerun => continue,
                Proven::Fault(fault) => return Ok(fault),
            };
            let check = match self.confirm_kill(
                (job, caps),
                &tests,
                attempt,
                (bail, load_kill, has_error_killer),
                &taken,
            )? {
                error_kill::ErrorKillCheck::Kept(attempt) => {
                    self.prove_error_kill((job, caps), &tests, attempt, &errors)?
                }
                error_kill::ErrorKillCheck::Rerun => error_kill::ErrorKillCheck::Rerun,
            };
            match check {
                error_kill::ErrorKillCheck::Kept(attempt) => return Ok(attempt),
                error_kill::ErrorKillCheck::Rerun => {
                    if reserve::expired(self.config) {
                        return Ok(Attempt::decided(MutantStatus::Pending, None, None));
                    }
                }
            }
        }
    }

    /// The attempt of a job with no covering test left in the companion:
    /// `no_coverage` when each test failed in a control run, otherwise a
    /// `runtime_error`.
    fn no_tests_left(&self, job: &Job, dropped_tests: Vec<String>) -> Attempt {
        if dropped_tests.iter().all(|test| self.memo.is_failed(test)) {
            return Attempt::uncovered(dropped_tests);
        }
        let mut attempt = Attempt::runtime_error(
            job,
            format!(
                "{}{}",
                no_covering_test_message(&dropped_tests),
                parallel_state_hint(self.workers)
            ),
            None,
        );
        attempt.dropped_tests = dropped_tests;
        attempt
    }

    /// Keeps a kill with no executed test only when `tests` pass in a control
    /// run with no active mutant: then the mutant broke the module load.
    /// Otherwise the run path executes no test, and the mutant is
    /// `runtime_error`. The memo gives each test set at most one control
    /// run. After the time budget, a control that did not run leaves the
    /// mutant `pending`.
    fn confirm_load_kill(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
        attempt: Attempt,
    ) -> Result<Attempt, ScheduleError> {
        // Another worker can mark a test as failed after this mutant ran. The
        // memo key is the set that the control run can still run.
        let tests: Vec<String> = tests
            .iter()
            .filter(|test| !self.memo.is_failed(test))
            .cloned()
            .collect();
        // A test can depend on an earlier test of its file that the run left
        // out, so the control runs each test after its earlier tests.
        let tests = self.with_left_out(tests);
        if tests.is_empty() {
            let mut dropped = attempt.dropped_tests;
            dropped.extend(
                job.tests
                    .iter()
                    .filter(|test| self.memo.is_failed(test))
                    .cloned(),
            );
            dropped.sort();
            dropped.dedup();
            return Ok(Attempt::uncovered(dropped));
        }
        let dropped_tests = attempt.dropped_tests.clone();
        let failed = |detail: &str, settled: bool| {
            let mut failed = Attempt::runtime_error(
                job,
                format!(
                    "the run executed no tests and reported an error, and the same tests do not pass in a control run with no active mutant: {detail}"
                ),
                None,
            );
            failed.dropped_tests.clone_from(&dropped_tests);
            failed.flags = failed.flags.with_value(AttemptFlags::SETTLED, settled);
            failed
        };
        Ok(match self.check_control(&tests, job, caps)? {
            ControlCheck::Passed => attempt,
            ControlCheck::Failed { detail, settled } => failed(&detail, settled),
            ControlCheck::NoTime => Attempt::decided(MutantStatus::Pending, None, None),
        })
    }

    /// Keeps the kill of a survivor retry by a test that the first run did
    /// not execute only when the retry tests pass in a control run with no
    /// active mutant. A test can fail in a run of part of its file because
    /// it depends on the order of the tests. When the control run does not
    /// pass, the first run decides: the mutant stays `survived`, and the
    /// tests that failed in the control run are baseline failures.
    fn confirm_new_killer(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
        attempt: Attempt,
    ) -> Result<Attempt, ScheduleError> {
        let survived = |worker: &Self, attempt: Attempt| {
            let mut survived = Attempt::decided(MutantStatus::Survived, None, attempt.duration_ms);
            survived.dropped_tests = attempt.dropped_tests;
            survived.dropped_tests.extend(
                job.tests
                    .iter()
                    .filter(|test| worker.memo.is_failed(test))
                    .cloned(),
            );
            survived.dropped_tests.sort();
            survived.dropped_tests.dedup();
            survived.flags = survived.flags.with(AttemptFlags::SETTLED);
            survived.flags = survived.flags.with(AttemptFlags::SYNTHETIC_SURVIVOR);
            survived
        };
        // Another worker can mark the killer as failed after this mutant
        // ran. A test that fails with no active mutant decides nothing.
        if attempt
            .killed_by
            .as_ref()
            .is_some_and(|killer| self.memo.is_failed(killer))
        {
            return Ok(survived(self, attempt));
        }
        let tests: Vec<String> = tests
            .iter()
            .filter(|test| !self.memo.is_failed(test))
            .cloned()
            .collect();
        Ok(match self.check_control(&tests, job, caps)? {
            ControlCheck::Passed => attempt,
            ControlCheck::Failed { settled: true, .. } => survived(self, attempt),
            ControlCheck::Failed {
                detail,
                settled: false,
            } => {
                let mut fault = Attempt::runtime_error(
                    job,
                    format!(
                        "the run killed the mutant in a context that the first run did not have, and the control run of the same tests gave no result: {detail}"
                    ),
                    None,
                );
                fault.dropped_tests = attempt.dropped_tests;
                fault
            }
            ControlCheck::NoTime => Attempt::decided(MutantStatus::Pending, None, None),
        })
    }

    /// The control evidence about `tests`. The memo gives each test set at
    /// most one control run. After the time budget, a test set with no
    /// stored result gives [`ControlCheck::NoTime`].
    fn check_control(
        &mut self,
        tests: &[String],
        job: &Job,
        caps: Capabilities,
    ) -> Result<ControlCheck, ScheduleError> {
        let memo = self.memo;
        let cell = memo.cell(tests);
        let Ok(mut known) = cell.lock() else {
            return Ok(ControlCheck::Passed);
        };
        let settled = |detail: String| ControlCheck::Failed {
            detail,
            settled: true,
        };
        match &*known {
            Some(ControlVerdict::Passed) => return Ok(ControlCheck::Passed),
            Some(ControlVerdict::Failed) => {
                return Ok(settled(
                    "an earlier control run of these tests failed".to_owned(),
                ));
            }
            Some(ControlVerdict::TimedOut(reason)) => return Ok(settled(reason.clone())),
            None => {}
        }
        if reserve::expired(self.config) {
            return Ok(ControlCheck::NoTime);
        }
        let (outcome, ran) = self.control_run(tests, job, caps)?;
        // The result belongs to the set that ran. When the control run left
        // out a test that another worker marked meanwhile, the cell of this
        // set stays open.
        let mut remember = |verdict: ControlVerdict| {
            if sorted_tests(&ran) == sorted_tests(tests) {
                *known = Some(verdict);
            } else if !ran.is_empty() {
                memo.store(&ran, verdict);
            }
        };
        Ok(match outcome {
            ControlOutcome::Passed => {
                remember(ControlVerdict::Passed);
                ControlCheck::Passed
            }
            ControlOutcome::Failed(fault) => {
                remember(ControlVerdict::Failed);
                settled(fault.detail)
            }
            // A timeout is stored and settles the mutant: a retry or a later
            // mutant with the same tests would wait as long again.
            ControlOutcome::TimedOut(detail) => {
                let reason = format!("the control run timed out ({detail})");
                remember(ControlVerdict::TimedOut(reason.clone()));
                settled(reason)
            }
            // A fault of the companion decides nothing, so the retry stays.
            ControlOutcome::Fault(message) => ControlCheck::Failed {
                detail: message,
                settled: false,
            },
        })
    }

    /// Runs `tests` with no active mutant through the run path of a mutant
    /// run. The result is never a mutant result, so the cache never stores
    /// it. Gives the outcome and the tests that the run requested.
    ///
    /// The timeout is the timeout of `job`, and at least the setup timeout:
    /// a control run decides about each later mutant, so host load must not
    /// end it early.
    fn control_run(
        &mut self,
        tests: &[String],
        job: &Job,
        caps: Capabilities,
    ) -> Result<(ControlOutcome, Vec<String>), ScheduleError> {
        self.control_run_in(tests, job, caps, true)
    }

    /// [`Self::control_run`]. With `mark_failed`, each test that fails in
    /// the run becomes a baseline failure of the run, and each later mutant
    /// run leaves it out. Without it, the failure stays a fact about this
    /// test set only.
    fn control_run_in(
        &mut self,
        tests: &[String],
        job: &Job,
        caps: Capabilities,
        mark_failed: bool,
    ) -> Result<(ControlOutcome, Vec<String>), ScheduleError> {
        if !caps.hot_switch && self.link.is_some() {
            self.reload();
        }
        // The control tests are a subset of the tests of `job`.
        match self.ensure_for(job, caps) {
            Ok(_) => {}
            Err(EnsureError::Fatal(error)) => return Err(error),
            Err(EnsureError::Fault(message, _)) => {
                self.reset();
                return Ok((ControlOutcome::Fault(message), Vec::new()));
            }
        }
        let tests: Vec<String> = tests
            .iter()
            .filter(|test| self.known_tests.contains(*test) && !self.memo.is_failed(test))
            .cloned()
            .collect();
        if tests.is_empty() {
            return Ok((
                ControlOutcome::Fault(
                    "no covering test passed in the dry run of the companion".to_owned(),
                ),
                tests,
            ));
        }
        let setup_ms = u64::try_from(self.config.runner_timeout.as_millis()).unwrap_or(u64::MAX);
        let timeout_ms = job.timeout_ms.max(setup_ms);
        // No bail: the run must name each covering test that fails without a
        // mutant, so that each later mutant run leaves it out.
        let request = Request::Run(RunRequest {
            mutant_id: None,
            test_ids: tests.clone(),
            timeout_ms,
            loop_budget_ms: None,
            bail: false,
            worker_mode: None,
            confirm_reused_kills: false,
            shared_pass: SharedPass::Unconfirmed,
        });
        let watchdog = Duration::from_millis(timeout_ms + job.setup_ms + WATCHDOG_GRACE_MS);
        let Some(link) = self.link.as_mut() else {
            return Ok((
                ControlOutcome::Fault("the companion is gone".to_owned()),
                tests,
            ));
        };
        let outcome = match link.request(&request, watchdog) {
            Ok(Response::Run(result)) => {
                let outcome = control_outcome(&tests, &result, timeout_ms);
                if let ControlOutcome::Failed(_) = outcome {
                    self.note_control_contradictions(CONTROL_RUN_FAILURE, &result);
                }
                outcome
            }
            Ok(_) => ControlOutcome::Fault("run gave no run_result".to_owned()),
            Err(LinkFault::Timeout) => ControlOutcome::TimedOut(format!(
                "the companion gave no result within {} ms",
                watchdog.as_millis()
            )),
            Err(fault) => ControlOutcome::Fault(fault.to_string()),
        };
        match &outcome {
            ControlOutcome::Passed => {
                for test in &tests {
                    self.unproven.remove(test);
                }
            }
            // Failed tests are a fact about the tests. The companion stays.
            ControlOutcome::Failed(fault) if !fault.failed_tests.is_empty() => {
                if !mark_failed {
                    return Ok((outcome, tests));
                }
                let message = if job.first_tests.is_empty() {
                    CONTROL_RUN_FAILURE
                } else {
                    CONFIRMATION_RUN_FAILURE
                };
                self.memo.mark_failed(&fault.failed_tests, message);
            }
            ControlOutcome::Failed(_) | ControlOutcome::Fault(_) | ControlOutcome::TimedOut(_) => {
                self.reset();
            }
        }
        Ok((outcome, tests))
    }

    /// Sends `reload`. A restart request or a fault replaces the companion.
    fn reload(&mut self) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        match link.request(&Request::Reload, self.config.runner_timeout) {
            Ok(Response::Reloaded(reloaded))
                if reloaded.method != ReloadMethod::RestartRequired => {}
            Ok(Response::Reloaded(_)) => {
                self.restarts_on_reload = true;
                self.reset();
            }
            _ => self.reset(),
        }
    }

    /// Runs `job`, with one retry in a new companion after a runtime error
    /// (section 10).
    fn run_with_retry(&mut self, job: &Job, caps: Capabilities) -> Result<Attempt, ScheduleError> {
        let first = self.attempt(job, caps)?;
        if first.status != MutantStatus::RuntimeError || first.flags.contains(AttemptFlags::SETTLED)
        {
            return Ok(first);
        }
        self.reset();
        let second = self.attempt(job, caps)?;
        Ok(second)
    }
}

fn version_error(range: &RunnerRange, version: &str) -> ScheduleError {
    ScheduleError::RunnerVersion(format!(
        "{} {version} is not supported; the supported range is >={} <{}",
        range.package, range.min_version, range.max_version_exclusive
    ))
}

/// The facts of the first companion that the jobs read.
struct JobContext<'a> {
    dry_files: &'a [String],
    kill_matrix: bool,
    /// True for the full mode of `--kill-matrix-for` (`--kill-matrix-full`).
    target_full: bool,
    /// The dry-run test ids that the `--kill-matrix-for` targets select.
    /// `None` outside target mode.
    targets: Option<&'a FxHashSet<String>>,
    ready: &'a Ready,
    cache: Option<&'a dyn ResultLookup>,
    journal: Option<&'a dyn OutcomeJournal>,
    retry_scope: RetryScope,
    ignore_static: bool,
}

impl<'a> JobContext<'a> {
    fn new(
        config: &'a ScheduleConfig,
        ready: &'a Ready,
        dry_files: &'a [String],
        targets: Option<&'a FxHashSet<String>>,
    ) -> Self {
        Self {
            dry_files,
            kill_matrix: config.flags.contains(ScheduleConfigFlags::KILL_MATRIX),
            target_full: config.flags.contains(ScheduleConfigFlags::TARGET_FULL),
            targets,
            ready,
            cache: config.cache.as_deref(),
            journal: config.journal.as_deref(),
            retry_scope: config.retry_scope,
            ignore_static: config.flags.contains(ScheduleConfigFlags::IGNORE_STATIC),
        }
    }

    /// True when the run keeps the killing tests of each mutant.
    const fn collects_evidence(&self) -> bool {
        self.kill_matrix || self.targets.is_some()
    }
}

/// Shared state of the worker threads of one phase.
struct Phase<'a> {
    workers: usize,
    jobs: Mutex<VecDeque<Job>>,
    /// The test files of the companion of each worker, while it holds a
    /// share of the dry run. `None` for each other worker.
    held: Mutex<Vec<Option<Vec<String>>>>,
    /// The probe parts that hold back the other parts of their job.
    probes: split::ProbeWait,
    attempts: Mutex<Vec<(Job, Attempt)>>,
    fatal: Mutex<Option<ScheduleError>>,
    stop: AtomicBool,
    deadline: Option<PhaseDeadline>,
    caps: Capabilities,
    spawner: &'a dyn CompanionSpawner,
    config: &'a ScheduleConfig,
    dry_files: &'a [String],
    memo: &'a ControlMemo,
    index: Option<&'a TestIndex>,
    /// The dry-run facts that divide a wide job into parts.
    facts: &'a DryRunFacts,
    /// Receives the count of finished jobs after each job.
    report: &'a (dyn Fn(usize) + Sync),
    /// Receives each finished job before the phase records it.
    finished: Finished<'a>,
    /// The kill order and the cap of the first pass. `None` in the retry phase.
    start: Option<&'a JobStart>,
}

/// Receives each finished job of a phase, on the worker thread.
type Finished<'a> = &'a (dyn Fn(&Job, &Attempt) + Sync);
/// The warm companions, the finish callback, the facts and the job start.
type PhaseInputs<'a> = (
    Vec<WarmLink>,
    Finished<'a>,
    &'a DryRunFacts,
    Option<&'a JobStart>,
);

impl Phase<'_> {
    /// Adds a finished job and reports the new count of finished jobs.
    fn push(&self, job: Job, attempt: Attempt) {
        (self.finished)(&job, &attempt);
        let done = self.attempts.lock().ok().map(|mut attempts| {
            attempts.push((job, attempt));
            attempts.len()
        });
        if let Some(done) = done {
            (self.report)(done);
        }
    }

    /// Removes the next job of the worker in `slot` from `jobs`, see
    /// [`Self::next_job`]: first a job whose test files its companion
    /// dry-ran, then a job that the share of no other worker holds, then
    /// from the back a job of another share that holds more than one queued
    /// job. A job for another companion needs a new dry run, or the index
    /// entries of its files and a control run before a kill counts, so the
    /// worker leaves the last queued job of a share to its holder.
    fn pick(&self, slot: usize, worker: &Worker<'_>, jobs: &mut VecDeque<Job>) -> Option<Job> {
        let others: Vec<Vec<String>> = {
            let mut held = self.held.lock().ok()?;
            held[slot] = worker
                .loaded_files
                .clone()
                .filter(|_| worker.link.is_some());
            held.iter()
                .enumerate()
                .filter(|(index, _)| *index != slot)
                .filter_map(|(_, loaded)| loaded.clone())
                .collect()
        };
        if let Some(index) = jobs.iter().position(|job| worker.holds(&job.test_files)) {
            return jobs.remove(index);
        }
        let holder = |job: &Job| {
            others
                .iter()
                .position(|loaded| holds(Some(loaded), &job.test_files))
        };
        if let Some(index) = jobs.iter().position(|job| holder(job).is_none()) {
            return jobs.remove(index);
        }
        let mut queued = vec![0_usize; others.len()];
        for share in jobs.iter().filter_map(holder) {
            queued[share] += 1;
        }
        let index = jobs
            .iter()
            .rposition(|job| holder(job).is_some_and(|share| queued[share] > 1))?;
        jobs.remove(index)
    }

    /// True when the companion of another busy worker holds `file`.
    fn is_held(&self, slot: usize, file: &str) -> bool {
        let file = [file.to_owned()];
        self.held.lock().is_ok_and(|held| {
            held.iter().enumerate().any(|(other, loaded)| {
                other != slot && loaded.is_some() && holds(loaded.as_deref(), &file)
            })
        })
    }

    /// Ends the claim of the worker in `slot` on the jobs of its share.
    fn release(&self, slot: usize) {
        if let Ok(mut held) = self.held.lock() {
            held[slot] = None;
        }
    }

    /// True when a new job must stay `pending`: the time budget ended, or a
    /// signal stopped the run.
    fn halted(&self) -> bool {
        let workers = u32::try_from(self.workers.max(1)).unwrap_or(u32::MAX);
        self.deadline
            .as_ref()
            .is_some_and(|deadline| deadline.passed(self.memo.error_kills.open_time() / workers))
            || fallow_process::stop_requested()
    }

    /// Stops the phase with its first fatal error.
    fn fail(&self, error: ScheduleError) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut fatal) = self.fatal.lock() {
            fatal.get_or_insert(error);
        }
    }

    fn work(&self, slot: usize, primary: Option<WarmLink>) {
        let mut worker = Worker::new(self.spawner, self.config, self.dry_files, self.memo);
        worker.workers = self.workers;
        worker.index = self.index;
        worker.facts = Some(self.facts);
        if let Some(warm) = primary {
            worker.link = Some(warm.link);
            worker.known_tests = warm.known;
            worker.loaded_files = warm.loaded;
            worker.unproven = warm.unproven;
        }
        loop {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let Some(job) = self.next_job(slot, &worker) else {
                break;
            };
            if let Some(part) = job.part.clone() {
                if let Err(error) = self.run_part(&mut worker, &job, &part) {
                    self.fail(error);
                    break;
                }
                continue;
            }
            if self.halted() {
                self.push(job, Attempt::decided(MutantStatus::Pending, None, None));
                continue;
            }
            let mut ran = None;
            match PhaseDeadline::timed(self.deadline.as_ref(), &job, || {
                let (job, attempt) = self.run_job(&mut worker, &job)?;
                ran = job;
                Ok(attempt)
            }) {
                Ok(attempt) => {
                    let job = ran.unwrap_or(job);
                    self.note_kill(&job, &attempt);
                    self.push(job, attempt);
                }
                Err(error) => {
                    self.fail(error);
                    break;
                }
            }
        }
        if !self.stop.load(Ordering::SeqCst)
            && let Err(error) = self.check_open_kills(slot, &mut worker)
        {
            self.fail(error);
        }
        self.release(slot);
        worker.reset();
    }
}

/// The companion source and runner facts that each phase shares.
#[derive(Clone, Copy)]
struct PhaseRunner<'a> {
    spawner: &'a dyn CompanionSpawner,
    config: &'a ScheduleConfig,
    caps: Capabilities,
    /// The time of one dry run of each file: the sum of the dry-run times
    /// of the shares.
    first_dry_run: Duration,
    /// The control results of the run.
    memo: &'a ControlMemo,
    /// The test index of the first dry run, when the runner can take it.
    index: Option<&'a TestIndex>,
    /// Receives the phase events of the run.
    progress: MutationProgressSink<'a>,
}

/// Runs `jobs` on up to `concurrency` workers. Each worker takes one of
/// `primaries`, the companions that already did their dry run, and prefers
/// the jobs whose test files its companion dry-ran. `event` makes the
/// progress event of the phase from the finished and the total jobs.
/// `finished` receives each finished job on its worker thread. `facts`
/// divide a wide job into parts.
fn run_phase(
    runner: PhaseRunner<'_>,
    dry_files: &[String],
    jobs: Vec<Job>,
    deadline: Option<PhaseDeadline>,
    (primaries, finished, facts, start): PhaseInputs<'_>,
    event: fn(usize, usize) -> MutationProgress,
) -> Result<(Vec<(Job, Attempt)>, usize), ScheduleError> {
    let workers = runner
        .config
        .concurrency
        .max(1)
        .min(split::capacity(&jobs, runner.index.is_some(), runner.caps).max(1));
    let total = jobs.len();
    let jobs: VecDeque<Job> = jobs.into();
    runner.memo.checks.count_jobs(&jobs, facts);
    let mut primaries = primaries;
    shutdown_all(primaries.split_off(workers.min(primaries.len())));
    let mut held: Vec<Option<Vec<String>>> =
        primaries.iter().map(|warm| warm.loaded.clone()).collect();
    held.resize(workers, None);
    let report = |done: usize| (runner.progress)(event(done, total));
    report(0);
    let phase = Phase {
        workers,
        jobs: Mutex::new(jobs),
        held: Mutex::new(held),
        probes: split::ProbeWait::default(),
        attempts: Mutex::new(Vec::new()),
        fatal: Mutex::new(None),
        stop: AtomicBool::new(false),
        deadline,
        caps: runner.caps,
        spawner: runner.spawner,
        config: runner.config,
        dry_files,
        memo: runner.memo,
        index: runner.index,
        facts,
        report: &report,
        finished,
        start,
    };
    let mut primaries = primaries.into_iter();
    std::thread::scope(|scope| {
        for slot in 0..workers {
            let warm = primaries.next();
            let phase = &phase;
            scope.spawn(move || phase.work(slot, warm));
        }
    });
    if let Some(error) = phase.fatal.into_inner().ok().flatten() {
        return Err(error);
    }
    Ok((phase.attempts.into_inner().unwrap_or_default(), workers))
}

fn record(
    workers: usize,
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    memo: &ControlMemo,
    job: Job,
    attempt: Attempt,
) {
    let can_store = attempt.can_store(&job);
    let attempts = if attempt.host_retry.is_some() {
        attempt.records().collect()
    } else {
        Vec::new()
    };
    if let Some(finding) = attempt.finding {
        outcome.findings.push(*finding);
    }
    if let Some(facts) = attempt.capped {
        outcome.capped.insert(job.id.clone(), *facts);
    }
    // The key covers each covering test. A survivor without a dropped test, or
    // a timeout without a dropped or unchecked test, is not proof for the full
    // test set, so it is not stored.
    let partial_result = match attempt.status {
        MutantStatus::Survived => !attempt.dropped_tests.is_empty(),
        MutantStatus::Timeout => {
            !attempt.dropped_tests.is_empty()
                || attempt.flags.contains(AttemptFlags::UNCHECKED_TESTS)
        }
        _ => false,
    };
    for test in attempt.dropped_tests {
        note_restarted_baseline_failure(workers, outcome, facts, memo, test, &job.id);
    }
    // `job.tests` is in measured fastest-first order. The report must not
    // depend on durations, so it lists the covering tests by id. A survivor
    // retry runs more tests than the dry run attributes to the mutant, and
    // `covering_tests` stays the dry-run hits of the first run.
    let mut covering_tests = if attempt.status == MutantStatus::NoCoverage {
        Vec::new()
    } else if job.first_tests.is_empty() {
        job.tests
    } else {
        job.first_tests
    };
    covering_tests.sort_unstable();
    match job.cache_key {
        Some(key) if !partial_result && can_store => {
            outcome.cache_keys.insert(job.id.clone(), key);
        }
        _ => {
            outcome.cache_keys.remove(&job.id);
        }
    }
    outcome.results.insert(
        job.id,
        MutantOutcome {
            flags: fallow_types::flag_set!(MutantOutcomeFlags {
                CLOCK_UNCONFIRMED: attempt.status == MutantStatus::Pending
                    && attempt.flags.contains(AttemptFlags::NO_RESULT),
                KILL_MATRIX_COMPLETE: attempt.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
                STATIC_MUTANT: job.flags.contains(JobFlags::STATIC_MUTANT),
                RETRIED: !attempts.is_empty(),
            }),
            failure_kind: attempt
                .failure_kind
                .filter(|_| attempt.status == MutantStatus::Killed),
            status: attempt.status,
            prune_reason: None,
            killing_tests: attempt.killing_tests,
            killed_by: attempt.killed_by,
            covering_tests,
            duration_ms: attempt.duration_ms,
            attempts,
            timeout_cause: attempt
                .timeout_cause
                .filter(|_| attempt.status == MutantStatus::Timeout),
        },
    );
}

/// The companion error code for a runner version outside the manifest range.
pub const RUNNER_VERSION_CODE: &str = "runner-version";

/// Maps a setup fault to its schedule error. A `runner-version` error of the
/// companion is a [`ScheduleError::RunnerVersion`], the same error as a
/// version that the scheduler refuses after `ready`.
fn setup_error(stage: &str, fault: &LinkFault) -> ScheduleError {
    if let LinkFault::Remote(error) = fault
        && error.code == RUNNER_VERSION_CODE
    {
        return ScheduleError::RunnerVersion(error.message.clone());
    }
    ScheduleError::Setup {
        message: format!("the mutation companion {stage} failed: {fault}"),
        stderr_tail: fault.stderr_tail().map(str::to_owned),
        timed_out: matches!(fault, LinkFault::Timeout),
    }
}

/// Sends one setup request on the first companion. A failure shuts it down.
fn setup_request(
    link: &mut Box<dyn CompanionLink>,
    request: &Request,
    timeout: Duration,
) -> Result<Response, ScheduleError> {
    let stage = request.type_name();
    match link.request(request, timeout) {
        Ok(response) => Ok(response),
        Err(fault) => {
            link.shutdown();
            Err(setup_error(stage, &fault))
        }
    }
}

/// Starts a companion for the dry run, sends `init`, and checks the runner
/// version.
fn start_link(
    spawner: &dyn CompanionSpawner,
    config: &ScheduleConfig,
) -> Result<(Box<dyn CompanionLink>, Ready), ScheduleError> {
    let mut link = spawner.spawn().map_err(|failure| match failure {
        SpawnFailure::Integrity(message) => ScheduleError::Integrity(message),
        SpawnFailure::Fault(fault) => setup_error("start", &fault),
    })?;
    let request = Request::Init(config.init.clone());
    let Response::Ready(ready) = setup_request(&mut link, &request, config.runner_timeout)? else {
        link.shutdown();
        return Err(setup_error(
            "init",
            &LinkFault::Protocol("no ready".to_owned()),
        ));
    };
    if !config.runner.contains(&ready.runner_version) {
        link.shutdown();
        return Err(version_error(&config.runner, &ready.runner_version));
    }
    Ok((link, ready))
}

/// Applies unrun rules (`no_coverage`, `no-target-coverage`, and
/// `ignored-static`) to each pending mutant past `--max-mutants`, and marks
/// uncovered `sampled_out` mutants `no_coverage`. Using the same rule order as
/// planned mutants keeps `summary.coverage` independent of `--max-mutants` and
/// avoids leaving a run `partial (mutant-limit)` for pruned mutants alone.
fn mark_unreached_pending(
    plan: &SchedulePlan,
    facts: &DryRunFacts,
    context: &JobContext<'_>,
    caps: Capabilities,
    outcome: &mut ScheduleOutcome,
) {
    for mutant in &plan.pending {
        if outcome.results.contains_key(&mutant.id) {
            continue;
        }
        let static_mutant = facts.static_ids.contains(&mutant.id);
        let mut tests =
            covering_tests(plan, facts, context.dry_files, mutant, static_mutant, false);
        if !caps.test_filter {
            tests = retry_set::whole_files(facts, &tests);
        }
        let flags = jobs::UnrunFlags {
            static_mutant,
            map_miss: false,
        };
        let _ = jobs::record_unrun(context, mutant, &tests, flags, outcome);
    }
    for mutant in &plan.sampled_out {
        let static_mutant = facts.static_ids.contains(&mutant.id);
        if covering_tests(plan, facts, context.dry_files, mutant, static_mutant, false).is_empty() {
            outcome.results.insert(mutant.id.clone(), {
                let base = MutantOutcome::no_coverage();
                MutantOutcome {
                    flags: base
                        .flags
                        .with_value(MutantOutcomeFlags::STATIC_MUTANT, static_mutant),
                    ..base
                }
            });
        }
    }
}

/// Records the first run of each mutant. Gives the survivors and the
/// timeouts to run again, and the evidence of their first run. A survivor of
/// a shared process stays `pending` until its retry decides.
fn record_first_runs(
    config: &ScheduleConfig,
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    memo: &ControlMemo,
    attempts: Vec<(Job, Attempt)>,
) -> (Vec<Job>, FxHashMap<String, Vec<MutantAttempt>>) {
    let mut suspects = Vec::new();
    let mut first_runs = FxHashMap::default();
    for (job, mut attempt) in attempts {
        outcome.lost_coverage.note_run(&job, &attempt);
        let first_kill = attempt.settle_first_kill(&job, memo);
        if !matches!(first_kill, error_proof::FirstKill::Kept) {
            attempt.flags = attempt.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
        }
        let is_void = matches!(first_kill, error_proof::FirstKill::Void);
        let mut suspect = match retry_of(
            config.flags.contains(ScheduleConfigFlags::TARGET_FULL),
            &job,
            &attempt,
        ) {
            Retry::Confirmation if attempt.is_unproven_survivor() => {
                Some(job.clone().for_confirmation().confirming_shared_pass())
            }
            Retry::Confirmation => Some(job.clone().for_confirmation()),
            Retry::DoubledTimeout => Some({
                let base = job.clone().with_doubled_timeout();
                Job {
                    flags: base.flags.with_value(
                        JobFlags::WATCHDOG_RETRY,
                        attempt.flags.contains(AttemptFlags::NO_RESULT),
                    ),
                    ..base
                }
            }),
            Retry::Same => Some(Job {
                flags: job
                    .flags
                    .with_value(
                        JobFlags::ERROR_KILL_RETRY,
                        !is_void && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED),
                    )
                    .with_value(JobFlags::REPLACES_VOID_KILL, is_void),
                ..job.clone()
            }),
            Retry::None => None,
        };
        if let Some(suspect) = &mut suspect {
            suspect.flags = suspect.flags.without(JobFlags::SHARE_PROCESS);
            if is_void && job.flags.contains(JobFlags::PARTIAL_STAGES) {
                // The key covers the tests of the stages that did not run.
                suspect.cache_key = None;
            }
        }
        if let Some(suspect) = &mut suspect
            && matches!(
                attempt.status,
                MutantStatus::Timeout | MutantStatus::Survived
            )
            && (!attempt.dropped_tests.is_empty()
                || attempt.flags.contains(AttemptFlags::UNCHECKED_TESTS))
        {
            // The first pass ran without every covering test, so a timed-out
            // retry does not confirm the full test set for the cache or the
            // journal.
            suspect.cache_key = None;
        }
        if let Some(suspect) = suspect {
            first_runs.insert(job.id.clone(), attempt.records().collect());
            suspects.push(suspect);
        }
        if attempt.is_unproven_survivor() {
            attempt.status = MutantStatus::Pending;
        }
        record(outcome.workers, outcome, facts, memo, job, attempt);
    }
    (suspects, first_runs)
}

/// How the retry phase runs `job` again after its first `attempt`. The time
/// reserve of the first pass and the journal use the same rule.
///
/// A static survivor that ran each covering test gets no retry (issue
/// #5607). Its retry runs the same tests again in a new companion, because
/// a static job has no confirmation set, so the retry can only give `flaky`
/// and never a new killer. Of 135 such retries in saved reports, none
/// changed the status, and on a large project each one cost as much as the
/// first run. A dropped test keeps the retry: a new companion can run it.
fn retry_of(target_full: bool, job: &Job, attempt: &Attempt) -> Retry {
    // Isolation resolves the worker failure. A timeout in that worker
    // still needs its own confirmation (#6597).
    match attempt.status {
        MutantStatus::Survived if attempt.is_unproven_survivor() => Retry::Confirmation,
        MutantStatus::Survived
            if attempt.host_retry.is_some()
                || (job.flags.contains(JobFlags::STATIC_MUTANT)
                    && attempt.dropped_tests.is_empty()) =>
        {
            Retry::None
        }
        MutantStatus::Survived => Retry::Confirmation,
        MutantStatus::Timeout if !attempt.flags.contains(AttemptFlags::SETTLED) => {
            Retry::DoubledTimeout
        }
        MutantStatus::Killed
            if retries_unique_kill(target_full, job, attempt)
                || attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED) =>
        {
            Retry::Same
        }
        _ => Retry::None,
    }
}

/// Runs the first pass of `jobs` on the companions of the dry run, inside
/// the time budget less the time reserve of the retries.
fn run_first_pass(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    (jobs, phase_files, links, job_start): (Vec<Job>, &[String], Vec<WarmLink>, &JobStart),
    outcome: &mut ScheduleOutcome,
) -> Result<Vec<(Job, Attempt)>, ScheduleError> {
    let config = runner.config;
    let finished = |job: &Job, attempt: &Attempt| {
        journal_first_run((config, runner.memo), job, attempt);
    };
    let start = CompanionStart::new(
        outcome.timings.setup,
        runner.first_dry_run,
        facts,
        runner.index.is_some(),
    );
    let (attempts, workers) = run_phase(
        runner,
        phase_files,
        jobs.into_iter().map(Job::for_first_pass).collect(),
        PhaseDeadline::first_pass(config, start),
        (links, &finished, facts, Some(job_start)),
        |done, total| MutationProgress::Mutants { done, total },
    )?;
    outcome.workers = workers;
    Ok(attempts)
}

/// The dry-run test ids that the `--kill-matrix-for` targets select. `None`
/// outside target mode.
type TargetIds = Option<FxHashSet<String>>;

/// [`run_schedule_with_progress`] with no progress events.
///
/// # Errors
///
/// Returns a [`ScheduleError`] when the run cannot give trustworthy results.
#[cfg(test)]
fn run_schedule(
    spawner: &dyn CompanionSpawner,
    plan: &SchedulePlan,
    config: &ScheduleConfig,
) -> Result<ScheduleOutcome, ScheduleError> {
    run_schedule_with_progress(spawner, plan, config, &|_| {})
}

fn has_overlay_tests(plan: &SchedulePlan, config: &ScheduleConfig) -> bool {
    !plan.overlays.is_empty()
        && config.targets.is_empty()
        && plan.overlays.iter().any(|overlay| {
            plan.overlay_file_test_files
                .get(&overlay.file)
                .or_else(|| plan.file_test_files.get(&overlay.file))
                .is_some_and(|files| !files.is_empty())
        })
}

fn finish_no_dry_run(
    mut link: Box<dyn CompanionLink>,
    runner: PhaseRunner<'_>,
    plan: &SchedulePlan,
    ready: &Ready,
    (has_overlays, memo): (bool, &ControlMemo),
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    link.shutdown();
    no_coverage_for_all(
        plan,
        !has_overlays && runner.config.targets.is_empty(),
        outcome,
    );
    if has_overlays {
        fallow_process::report_on_signal();
        let empty_facts = DryRunFacts::empty();
        overlay::run_overlay_pass(runner, plan, ready, &[], &empty_facts, outcome)?;
        unreliable::mark_unreliable_run((plan, runner.config), &empty_facts, outcome, memo);
        finish_outcome(outcome, memo);
        outcome.interrupted = fallow_process::stop_requested();
    }
    Ok(())
}

/// Runs the plan: dry run, mutant runs, and retries of survivors and
/// timeouts. `progress` receives the baseline, mutant and retry events.
///
/// # Errors
///
/// Returns a [`ScheduleError`] when the run cannot give trustworthy results.
pub fn run_schedule_with_progress(
    spawner: &dyn CompanionSpawner,
    plan: &SchedulePlan,
    config: &ScheduleConfig,
    progress: MutationProgressSink<'_>,
) -> Result<ScheduleOutcome, ScheduleError> {
    let mut outcome = ScheduleOutcome::empty();
    let has_switch = plan.has_switch_work(config.dry_run_scope);
    let has_overlays = has_overlay_tests(plan, config);
    if !has_switch && !has_overlays && config.targets.is_empty() {
        no_coverage_for_all(plan, config.targets.is_empty(), &mut outcome);
        return Ok(outcome);
    }

    let started = config.clock.now();
    let Primary {
        mut link,
        ready,
        dry_files,
        undiscovered,
    } = start_primary(spawner, plan, config)?;
    let config = &*with_listed_test_files(config, Some(&ready));
    let dry_files = primary::dry_run_files(config, &ready, dry_files, &mut outcome);
    outcome.findings.extend(undiscovered_finding(&undiscovered));
    outcome.undiscovered_test_files = undiscovered;
    let memo = ControlMemo::default();
    let mut runner = PhaseRunner {
        spawner,
        config,
        caps: ready.capabilities,
        first_dry_run: Duration::ZERO,
        memo: &memo,
        index: None,
        progress,
    };
    outcome.ready = Some(ready.clone());
    outcome.timings.setup = config.clock.now().saturating_duration_since(started);
    let dry_ran: &[String] = if has_switch { &dry_files } else { &[] };
    let files = TargetFiles::new(&ready.test_files, dry_ran);
    check_targets(config, runner.caps, files).inspect_err(|_| link.shutdown())?;
    if dry_ran.is_empty() {
        finish_no_dry_run(
            link,
            runner,
            plan,
            &ready,
            (has_overlays, &memo),
            &mut outcome,
        )?;
        return Ok(outcome);
    }
    let inputs = (plan, &ready, dry_files.as_slice());
    let phase = joined_dry_phase(spawner, link, inputs, config, (progress, &mut outcome))?;
    runner.first_dry_run = phase.serial;
    let (mut facts, mut target_ids, links) = read_dry_phase(
        plan,
        config,
        (runner.caps, files),
        &phase.result,
        &mut outcome,
        phase.links,
    )?;
    facts.foreign_durations = phase.foreign_durations;
    let repeat = (spawner, plan, config, runner.caps);
    if let Err(error) = repeat_dry::repeat_dry_run(
        repeat,
        (&dry_files, &phase.result),
        (&mut facts, &mut target_ids),
        &mut outcome,
    ) {
        shutdown_all(links);
        return Err(error);
    }
    let index = TestIndex::new(runner.caps, &phase.result);
    runner.index = index.as_ref();
    let context = JobContext::new(config, &ready, &dry_files, target_ids.as_ref());
    // From here, a signal leaves the finished mutants as evidence, so the
    // signal handler waits for the report of the run before the exit.
    fallow_process::report_on_signal();
    let mutants_started = config.clock.now();
    let (jobs, phase_files, links) =
        checked_jobs(runner, plan, &mut facts, &context, links, &mut outcome)?;
    outcome.reach_audit = (config.dry_run_scope == DryRunScope::AllListed)
        .then(|| dry_facts::reach_audit(plan, &facts, &dry_files, &phase.shares));
    let start = JobStart::for_run(plan, config, &outcome);
    let first = (jobs, phase_files.as_slice(), links, &start);
    let attempts = run_first_pass(runner, &facts, first, &mut outcome)?;
    outcome.timings.mutants = config
        .clock
        .now()
        .saturating_duration_since(mutants_started);
    note_control_failures(&mut outcome, &facts, &memo);
    let (suspects, first_runs) = record_first_runs(config, &mut outcome, &facts, &memo, attempts);
    if !suspects.is_empty() {
        let retry_started = config.clock.now();
        timeout_confirm::retry_suspects(runner, &facts, suspects, first_runs, &mut outcome)?;
        outcome.timings.retry = config.clock.now().saturating_duration_since(retry_started);
    }
    start.restore_covering(&mut outcome);
    overlay::run_overlay_pass(runner, plan, &ready, &dry_files, &facts, &mut outcome)?;
    unreliable::mark_unreliable_run((plan, config), &facts, &mut outcome, &memo);
    finish_outcome(&mut outcome, &memo);
    outcome.interrupted = fallow_process::stop_requested();
    Ok(outcome)
}

/// Sorts the lists of a finished schedule and adds the worker-mode counts.
fn finish_outcome(outcome: &mut ScheduleOutcome, memo: &ControlMemo) {
    outcome
        .findings
        .sort_by(|left, right| left.mutant_id.cmp(&right.mutant_id));
    for failure in &mut outcome.baseline_failures {
        failure.mutant_ids.sort();
        failure.mutant_ids.dedup();
    }
    outcome.baseline_failures.sort();
    outcome.unretried.sort();
    outcome.worker_modes = memo.modes.counts();
}

mod load_window;
mod reserve;
#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests;
