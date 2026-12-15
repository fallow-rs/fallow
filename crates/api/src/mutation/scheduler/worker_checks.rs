//! The worker mode of each set of covering test files.
//!
//! A Vitest companion runs the test files of a mutant run in a new worker
//! for each file, unless a check proved that the tests give the same result
//! in one shared worker. The scheduler asks for that check the first time a
//! worker runs a set of test files that enough jobs share. The check runs
//! each test that a job of the set runs, so each later run of the set selects
//! only checked tests. The scheduler keeps the mode for the run, and each
//! worker sends it with each run of the set.
//!
//! The first check of a set starts only when the jobs of the set that did
//! not start yet can save more than the check costs. A check costs about two
//! runs of the tests of the set, and a run in a shared or reused worker saves
//! at most the setup time of its files, so a set with slow tests and a fast
//! setup gets no check. A part of a split job uses the mode of the set of its
//! whole job, and the parts of one job count as one job for that set.
//!
//! The scheduler keeps each result for all phases and all companions of the
//! run. The retry phase checks a set again when the retry of a survivor adds
//! tests to a set whose check passed, with no estimate: a wide retry in a new
//! worker for each file costs more than that check. A set whose check failed
//! stays isolated for the run.
//!
//! The check of a set finds the interactions between the test files of the
//! set. A run of other files in the same shared worker cannot occur, because
//! a shared worker holds the files of one run. A reused worker process holds
//! later runs of other sets too, and the companion guards that state: it
//! loads the source modules again for each run, gives a new process after a
//! test changed the global state, and runs a kill in a later file, or in the
//! first run of a set after another set, again in a new worker.

use super::super::protocol::{CheckWorkersRequest, RunWorkerMode};
use super::*;

/// The fewest jobs with the same test files that get a check. A check costs
/// about two runs of the tests, and each later run in a shared or reused
/// worker saves most of the start of one worker for each test file.
const MIN_JOBS_FOR_CHECK: usize = 3;

/// The most rounds of a check: one in a new process, then one that loads
/// each module a second time or, after a first round that failed, the plain
/// shared check.
const CHECK_ROUNDS: u64 = 2;

/// The factor on the scaled dry-run setup time in the wait of a check round:
/// with the scale of 1.5, three times the dry-run setup.
const SETUP_MARGIN: u64 = 2;

/// The jobs of one set of test files.
#[derive(Debug, Default)]
struct FileSet {
    /// The whole jobs of all phases, including jobs that split into parts.
    jobs: usize,
    /// The whole jobs of the current phase that did not yet ask for their mode.
    waiting: usize,
    /// The tests of the jobs of the set.
    tests: BTreeSet<String>,
    /// The dry-run cost of `tests`. `None` when the dry run gave no setup
    /// time for a file of the set: then only the count of jobs decides.
    cost: Option<CheckCost>,
    /// The dry-run time of `tests`, also when `cost` is `None`.
    tests_ms: f64,
    state: Option<CheckState>,
}

/// The dry-run time of the tests of a set and the setup time of its files.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CheckCost {
    tests_ms: f64,
    setup_ms: f64,
}

impl CheckCost {
    /// The cost of a set from the dry run, or `None` when a file of the set
    /// has no setup time.
    fn of(facts: &DryRunFacts, files: &[String], tests: &BTreeSet<String>) -> Option<Self> {
        let setup_ms = files
            .iter()
            .map(|file| facts.file_setup.get(file).copied())
            .sum::<Option<f64>>()?;
        Some(Self {
            tests_ms: tests_ms_of(facts, tests),
            setup_ms,
        })
    }

    /// True when `runs` runs in a shared or reused worker can save more than
    /// the check costs. Each run saves at most the setup time of the files.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a count of jobs is far below 2^52"
    )]
    fn pays_back(self, runs: usize) -> bool {
        let rounds = CHECK_ROUNDS as f64;
        runs as f64 * self.setup_ms >= rounds * (self.tests_ms + self.setup_ms)
    }
}

/// The sum of the dry-run times of `tests`. A test with no time adds 0.
fn tests_ms_of(facts: &DryRunFacts, tests: &BTreeSet<String>) -> f64 {
    tests
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(_, ms)| *ms))
        .sum()
}

/// The test timeout of a check and the wait for one round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CheckWait {
    timeout_ms: u64,
    round_ms: u64,
}

impl CheckWait {
    /// The test timeout comes from the dry-run time of the checked tests,
    /// with the margin of a mutant run, so a test that waits forever in the
    /// shared worker ends the round early. The first failure ends a round,
    /// so a round runs each test and at most one test that waits until its
    /// timeout: the wait is two test timeouts and the setup. The setup gets
    /// [`SETUP_MARGIN`] on the scaled dry-run time, so a host three times
    /// slower than in the dry run still ends a healthy round in time.
    fn of(job: &Job, dry: CheckWindow) -> Self {
        let timeout_ms = window::timeout_ms(dry.tests_ms).max(job.timeout_ms);
        let setup_ms = dry
            .setup_ms
            .map_or(job.setup_ms, window::scaled_ms)
            .saturating_mul(SETUP_MARGIN);
        Self {
            timeout_ms,
            round_ms: timeout_ms.saturating_mul(2).saturating_add(setup_ms),
        }
    }
}

/// The dry-run time of the tests of a check and of the setup of their files.
/// `setup_ms` is `None` when a set of the check has no setup time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CheckWindow {
    pub(super) tests_ms: f64,
    pub(super) setup_ms: Option<f64>,
}

/// The result of a completed worker check. `tests` are the tests that ran in
/// the check, and `candidates` are the tests of the set when the check
/// started. A companion leaves out a test that it cannot run, so `tests` can
/// be fewer. `exact_set` is true when this set was checked on its own rather
/// than as part of a multi-set batch check.
#[derive(Debug, PartialEq, Eq)]
struct DecidedCheck {
    mode: RunWorkerMode,
    exact_set: bool,
    tests: BTreeSet<String>,
    candidates: BTreeSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum CheckState {
    /// A worker runs the check now. Holds any prior decision so a release or
    /// reopen restores it.
    Running(Option<DecidedCheck>),
    /// The mode that the check gave.
    Decided(DecidedCheck),
}

/// One set of test files in a check, with the tests that the check runs
/// for it.
pub(super) type CheckedSet = (Vec<String>, Vec<String>);

/// What a worker does before a mutant run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Claim {
    /// Send this mode with the run. `exact_set` is true when the check proved
    /// this file set on its own.
    Decided {
        mode: RunWorkerMode,
        exact_set: bool,
    },
    /// Check the tests of these sets together first. This worker owns the
    /// check.
    Check(Vec<CheckedSet>),
    /// Run with a new worker for each test file: too few jobs share the
    /// files, another worker checks them now, or the run has a test that no
    /// check ran.
    Isolated,
}

/// The jobs and the checked mode of each set of test files, for all workers
/// of a run. A key is the sorted test files of a job.
///
/// The first check of a phase runs the tests of each set that needs a check
/// together, which costs about one shared run of the covering tests of the
/// phase. When that check passes, it decides each of these sets. When it
/// fails, each set gets a check of its own, so one set with an interaction
/// keeps only its own runs isolated.
#[derive(Debug, Default)]
pub(super) struct WorkerChecks {
    sets: Mutex<FxHashMap<Vec<String>, FileSet>>,
    /// A check of more than one set failed: each later check is for one set.
    batch_failed: AtomicBool,
}

impl FileSet {
    /// True when the set needs a check: enough jobs and no check yet, or
    /// tests that a later phase added after a passed check.
    /// `runs` are the runs that can still use the result of a first check.
    fn needs_check(&self, runs: usize) -> bool {
        match &self.state {
            Some(
                CheckState::Running(_)
                | CheckState::Decided(DecidedCheck {
                    mode: RunWorkerMode::Isolated,
                    ..
                }),
            ) => false,
            Some(CheckState::Decided(DecidedCheck { candidates, .. })) => {
                !self.tests.is_subset(candidates)
            }
            None => {
                self.jobs >= MIN_JOBS_FOR_CHECK && self.cost.is_none_or(|cost| cost.pays_back(runs))
            }
        }
    }

    fn claim_check(&mut self, files: &[String]) -> CheckedSet {
        let previous = match self.state.take() {
            Some(CheckState::Decided(decided)) => Some(decided),
            Some(CheckState::Running(previous)) => previous,
            None => None,
        };
        self.state = Some(CheckState::Running(previous));
        (files.to_vec(), self.tests.iter().cloned().collect())
    }

    fn restore(&mut self) {
        if let Some(CheckState::Running(previous)) = self.state.take() {
            self.state = previous.map(CheckState::Decided);
        }
    }
}

impl WorkerChecks {
    /// Adds the jobs of a phase to the sets of their test files.
    pub(super) fn count_jobs(&self, jobs: &VecDeque<Job>, facts: &DryRunFacts) {
        let Ok(mut sets) = self.sets.lock() else {
            return;
        };
        for set in sets.values_mut() {
            set.waiting = 0;
        }
        for job in jobs {
            let set = sets.entry(job.test_files.clone()).or_default();
            set.jobs += 1;
            set.waiting += 1;
            set.tests.extend(job.tests.iter().cloned());
        }
        for (files, set) in sets.iter_mut().filter(|(_, set)| set.waiting > 0) {
            set.cost = CheckCost::of(facts, files, &set.tests);
            set.tests_ms = tests_ms_of(facts, &set.tests);
        }
    }

    /// The step before a mutant run of `tests` of `files`. Without
    /// `may_check`, for example after the time budget, no check starts.
    /// `count_as_job` is false for later parts of a split job whose first
    /// part already decremented `waiting`.
    pub(super) fn claim(
        &self,
        files: &[String],
        tests: &[String],
        may_check: bool,
        count_as_job: bool,
    ) -> Claim {
        let Ok(mut sets) = self.sets.lock() else {
            return Claim::Isolated;
        };
        let Some(set) = sets.get_mut(files) else {
            return Claim::Isolated;
        };
        if count_as_job {
            set.waiting = set.waiting.saturating_sub(1);
        }
        if let Some(CheckState::Decided(DecidedCheck {
            mode,
            exact_set,
            tests: checked,
            ..
        })) = &set.state
            && tests.iter().all(|test| checked.contains(test))
        {
            return Claim::Decided {
                mode: *mode,
                exact_set: *exact_set,
            };
        }
        // The job of this run can use the result too.
        let own = usize::from(count_as_job);
        if !may_check || !set.needs_check(set.waiting + own) {
            return Claim::Isolated;
        }
        if self.batch_failed.load(Ordering::Relaxed) {
            return Claim::Check(vec![set.claim_check(files)]);
        }
        let mut batch: Vec<CheckedSet> = sets
            .iter_mut()
            .filter(|(key, each)| {
                let own = usize::from(count_as_job && key.as_slice() == files);
                each.needs_check(each.waiting + own)
            })
            .map(|(key, each)| each.claim_check(key))
            .collect();
        batch.sort_unstable();
        Claim::Check(batch)
    }

    /// The dry-run time of the tests and the setup of the sets of `batch`.
    pub(super) fn window(&self, batch: &[CheckedSet]) -> CheckWindow {
        let Ok(sets) = self.sets.lock() else {
            return CheckWindow {
                tests_ms: 0.0,
                setup_ms: None,
            };
        };
        let found: Vec<&FileSet> = batch
            .iter()
            .filter_map(|(files, _)| sets.get(files))
            .collect();
        let setup_ms = (found.len() == batch.len())
            .then(|| {
                found
                    .iter()
                    .map(|set| set.cost.map(|cost| cost.setup_ms))
                    .sum::<Option<f64>>()
            })
            .flatten();
        CheckWindow {
            tests_ms: found.iter().map(|set| set.tests_ms).sum(),
            setup_ms,
        }
    }

    /// Keeps the mode that a check gave for each set of `batch`. `runnable`
    /// tells which tests the check could run.
    pub(super) fn decide(
        &self,
        batch: &[CheckedSet],
        runnable: impl Fn(&String) -> bool,
        mode: RunWorkerMode,
    ) {
        let Ok(mut sets) = self.sets.lock() else {
            return;
        };
        let exact_set = batch.len() == 1;
        for (files, candidates) in batch {
            sets.entry(files.clone()).or_default().state =
                Some(CheckState::Decided(DecidedCheck {
                    mode,
                    exact_set,
                    tests: candidates
                        .iter()
                        .filter(|test| runnable(test))
                        .cloned()
                        .collect(),
                    candidates: candidates.iter().cloned().collect(),
                }));
        }
    }

    /// Opens sets of a claimed check again, restoring any prior decision so
    /// that a companion that can run their tests checks them later.
    pub(super) fn release(&self, batch: &[CheckedSet]) {
        let Ok(mut sets) = self.sets.lock() else {
            return;
        };
        for (files, _) in batch {
            if let Some(set) = sets.get_mut(files) {
                set.restore();
            }
        }
    }

    /// Opens the sets of a failed check of more than one set again, so that
    /// each gets a check of its own.
    pub(super) fn reopen(&self, batch: &[CheckedSet]) {
        self.batch_failed.store(true, Ordering::Relaxed);
        let Ok(mut sets) = self.sets.lock() else {
            return;
        };
        for (files, _) in batch {
            if let Some(set) = sets.get_mut(files) {
                set.restore();
            }
        }
    }
}

/// Splits a claimed check into the sets whose tests a companion can all
/// run, and the other sets. A companion knows only the tests of its own dry
/// run and of the tests that it took, so a check of another set would prove
/// none of its tests.
pub(super) fn split_batch(
    batch: Vec<CheckedSet>,
    runnable: impl Fn(&String) -> bool,
) -> (Vec<CheckedSet>, Vec<CheckedSet>) {
    batch
        .into_iter()
        .partition(|(_, candidates)| candidates.iter().all(&runnable))
}

/// The worker mode and confirmation flag for a mutant run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RunMode {
    pub(super) mode: Option<RunWorkerMode>,
    pub(super) confirm_reused_kills: bool,
}

impl RunMode {
    const ISOLATED: Self = Self {
        mode: None,
        confirm_reused_kills: false,
    };

    const fn decided(mode: RunWorkerMode, exact_match: bool) -> Self {
        match mode {
            RunWorkerMode::Isolated => Self::ISOLATED,
            RunWorkerMode::Shared => Self {
                mode: Some(RunWorkerMode::Shared),
                confirm_reused_kills: false,
            },
            RunWorkerMode::Reused => Self {
                mode: Some(RunWorkerMode::Reused),
                confirm_reused_kills: !exact_match,
            },
        }
    }
}

/// The mode for a mutant run, or a fault of the check that ended the
/// companion.
pub(super) enum ModeStep {
    Mode(RunMode),
    Restart,
    /// Restart the companion and skip starting another worker check on the
    /// next iteration of this attempt.
    RestartWithoutCheck,
}

impl Worker<'_> {
    /// The worker mode to send with the next mutant run of `tests` of `job`.
    /// `None` sends no mode: a new worker for each test file. `exact_files` is
    /// true when `tests` cover the full whole-job file set with no dropped
    /// tests.
    pub(super) fn worker_mode_for(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
        allow_check: bool,
        exact_files: bool,
    ) -> ModeStep {
        if !caps.worker_check {
            return ModeStep::Mode(RunMode::ISOLATED);
        }
        let (files, count_as_job) = match &job.part {
            Some(part) => (part.whole_files(), part.claim_once()),
            None => (job.test_files.as_slice(), true),
        };
        let may_check = allow_check && !reserve::expired(self.config);
        let batch = match self
            .memo
            .checks
            .claim(files, tests, may_check, count_as_job)
        {
            Claim::Decided {
                mode: RunWorkerMode::Isolated,
                ..
            }
            | Claim::Isolated => {
                return ModeStep::Mode(RunMode::ISOLATED);
            }
            Claim::Decided { mode, exact_set } => {
                return ModeStep::Mode(RunMode::decided(mode, exact_set && exact_files));
            }
            Claim::Check(batch) => batch,
        };
        let own_wait = CheckWait::of(
            job,
            self.memo.checks.window(&[(files.to_vec(), Vec::new())]),
        );
        if !self.fits_before_deadline(own_wait) {
            self.memo.checks.release(&batch);
            return ModeStep::Mode(RunMode::ISOLATED);
        }
        if !self.adopt_for_check(job, files) {
            self.memo.checks.release(&batch);
            self.reset();
            return ModeStep::RestartWithoutCheck;
        }
        // A test that failed in a control run leaves each mutant run, so it
        // needs no check.
        let (batch, foreign) = split_batch(batch, |test| {
            self.known_tests.contains(test) || self.memo.is_failed(test)
        });
        self.memo.checks.release(&foreign);
        if batch.is_empty() {
            return ModeStep::Mode(RunMode::ISOLATED);
        }
        let checked: Vec<String> = batch
            .iter()
            .flat_map(|(_, candidates)| candidates.iter())
            .filter(|test| self.known_tests.contains(*test) && !self.memo.is_failed(test))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let answer = if checked.is_empty() {
            Some(RunWorkerMode::Isolated)
        } else {
            let wait = CheckWait::of(job, self.memo.checks.window(&batch));
            if !self.fits_before_deadline(wait) {
                self.memo.checks.release(&batch);
                return ModeStep::Mode(RunMode::ISOLATED);
            }
            self.check_workers(&checked, wait)
        };
        let passed = matches!(answer, Some(RunWorkerMode::Shared | RunWorkerMode::Reused));
        if batch.len() > 1 && !passed {
            self.memo.checks.reopen(&batch);
        } else {
            let checked_set: FxHashSet<&String> = checked.iter().collect();
            self.memo.checks.decide(
                &batch,
                |test| checked_set.contains(test),
                answer.unwrap_or(RunWorkerMode::Isolated),
            );
        }
        match answer {
            Some(mode @ (RunWorkerMode::Shared | RunWorkerMode::Reused))
                if tests.iter().all(|test| checked.contains(test)) =>
            {
                ModeStep::Mode(RunMode::decided(mode, batch.len() == 1 && exact_files))
            }
            Some(_) => ModeStep::Mode(RunMode::ISOLATED),
            None => ModeStep::Restart,
        }
    }

    /// Adopts the remaining files of a split job before running a worker check
    /// for its whole set, because `ensure_for` only adopted the part's files.
    fn adopt_for_check(&mut self, job: &Job, files: &[String]) -> bool {
        if job.part.is_none() || self.index.is_none() || self.holds(files) {
            return true;
        }
        self.adopt(files).is_ok()
    }

    /// True when one round of a check ends before the time budget. A check
    /// that the deadline would stop in its first round costs a new companion
    /// and proves nothing, so the set runs isolated and stays open.
    fn fits_before_deadline(&self, wait: CheckWait) -> bool {
        self.config.deadline.is_none_or(|at| {
            at.saturating_duration_since(self.config.clock.now())
                >= Duration::from_millis(wait.round_ms)
        })
    }

    /// Asks the companion for the worker mode of `tests`. `None` when the
    /// check gave no answer: the companion is then reset. The wait ends at
    /// the time budget, so a check with no answer cannot keep the run past
    /// its deadline.
    fn check_workers(&mut self, tests: &[String], wait: CheckWait) -> Option<RunWorkerMode> {
        let request = Request::CheckWorkers(CheckWorkersRequest {
            test_ids: tests.to_vec(),
            timeout_ms: wait.timeout_ms,
        });
        let mut watchdog = Duration::from_millis(
            wait.round_ms
                .saturating_mul(CHECK_ROUNDS)
                .saturating_add(WATCHDOG_GRACE_MS),
        );
        let started = self.config.clock.now();
        if let Some(deadline) = self.config.deadline {
            watchdog = watchdog.min(deadline.saturating_duration_since(started));
        }
        let link = self.link.as_mut()?;
        let answer = link.request(&request, watchdog);
        let took = self.config.clock.now().saturating_duration_since(started);
        let timed_out = matches!(answer, Err(LinkFault::Timeout));
        self.memo.modes.record_check(took, timed_out);
        if let Ok(Response::WorkersChecked(checked)) = answer {
            return Some(checked.worker_mode);
        }
        self.reset();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(tests: &[&str]) -> Vec<String> {
        tests.iter().map(|test| (*test).to_owned()).collect()
    }

    fn set_of(jobs: usize, tests: &[&str]) -> FileSet {
        FileSet {
            jobs,
            waiting: jobs,
            tests: ids(tests).into_iter().collect(),
            cost: None,
            tests_ms: 0.0,
            state: None,
        }
    }

    fn checks_with(entries: &[(&[&str], FileSet)]) -> WorkerChecks {
        let checks = WorkerChecks::default();
        let mut sets = checks.sets.lock().expect("lock");
        for (files, set) in entries {
            sets.insert(
                ids(files),
                FileSet {
                    jobs: set.jobs,
                    waiting: set.waiting,
                    tests: set.tests.clone(),
                    cost: set.cost,
                    tests_ms: set.tests_ms,
                    state: None,
                },
            );
        }
        drop(sets);
        checks
    }

    const ALL: fn(&String) -> bool = |_| true;

    #[test]
    fn the_first_check_holds_each_set_that_needs_one() {
        let checks = checks_with(&[
            (
                &["a", "b"],
                set_of(MIN_JOBS_FOR_CHECK, &["a::1", "a::2", "b::1"]),
            ),
            (&["c"], set_of(MIN_JOBS_FOR_CHECK, &["c::1"])),
            (&["d"], set_of(MIN_JOBS_FOR_CHECK - 1, &["d::1"])),
        ]);
        let Claim::Check(batch) = checks.claim(&ids(&["c"]), &ids(&["c::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        assert_eq!(
            batch,
            vec![
                (ids(&["a", "b"]), ids(&["a::1", "a::2", "b::1"])),
                (ids(&["c"]), ids(&["c::1"])),
            ],
            "a rare set is not in the check"
        );
        assert_eq!(
            checks.claim(&ids(&["a", "b"]), &ids(&["a::2"]), true, true),
            Claim::Isolated,
            "a set in a running check runs isolated"
        );
        checks.decide(&batch, ALL, RunWorkerMode::Reused);
        assert_eq!(
            checks.claim(&ids(&["a", "b"]), &ids(&["a::2", "b::1"]), true, true),
            Claim::Decided {
                mode: RunWorkerMode::Reused,
                exact_set: false,
            }
        );
        assert_eq!(
            checks.claim(&ids(&["d"]), &ids(&["d::1"]), true, true),
            Claim::Isolated
        );
    }

    #[test]
    fn a_failed_check_of_more_sets_gives_each_set_its_own_check() {
        let checks = checks_with(&[
            (&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1"])),
            (&["c"], set_of(MIN_JOBS_FOR_CHECK, &["c::1"])),
        ]);
        let Claim::Check(batch) = checks.claim(&ids(&["a"]), &ids(&["a::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        assert_eq!(batch.len(), 2);
        checks.reopen(&batch);
        assert_eq!(
            checks.claim(&ids(&["c"]), &ids(&["c::1"]), true, true),
            Claim::Check(vec![(ids(&["c"]), ids(&["c::1"]))])
        );
        assert_eq!(
            checks.claim(&ids(&["a"]), &ids(&["a::1"]), true, true),
            Claim::Check(vec![(ids(&["a"]), ids(&["a::1"]))])
        );
    }

    #[test]
    fn tests_that_a_later_phase_adds_get_a_new_check() {
        let checks = checks_with(&[(&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1"]))]);
        let files = ids(&["a"]);
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        checks.decide(&batch, ALL, RunWorkerMode::Shared);
        assert_eq!(
            checks.claim(&files, &ids(&["a::2"]), true, true),
            Claim::Isolated,
            "a test that no phase registered gets no check"
        );

        let retry: VecDeque<Job> = [retry_job("m9", &files, &["a::1", "a::2"])].into();
        checks.count_jobs(&retry, &no_facts());
        assert_eq!(
            checks.claim(&files, &ids(&["a::1", "a::2"]), true, true),
            Claim::Check(vec![(files.clone(), ids(&["a::1", "a::2"]))])
        );
    }

    fn retry_job(id: &str, files: &[String], tests: &[&str]) -> Job {
        Job {
            id: id.to_owned(),
            tests: ids(tests),
            targets: Vec::new(),
            timeout_ms: 1,
            loop_budget_ms: 1,
            setup_ms: 0,
            static_mutant: false,
            test_files: files.to_vec(),
            cache_key: None,
            confirmation: None,
            first_tests: Vec::new(),
            retry_extra_ms: 0,
            estimate_ms: 0,
            part: None,
            loop_settles: true,
            watchdog_retry: false,
            load_widened_from: None,
            error_kill_retry: false,
            partial_stages: false,
            isolate_passing_batches: false,
        }
    }

    #[test]
    fn a_set_whose_check_failed_gets_no_check_for_new_tests() {
        let checks = checks_with(&[(&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1"]))]);
        let files = ids(&["a"]);
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        checks.decide(&batch, ALL, RunWorkerMode::Isolated);

        let retry: VecDeque<Job> = (0..MIN_JOBS_FOR_CHECK)
            .map(|index| retry_job(&format!("m{index}"), &files, &["a::1", "a::2"]))
            .collect();
        checks.count_jobs(&retry, &no_facts());
        assert_eq!(
            checks.claim(&files, &ids(&["a::1", "a::2"]), true, true),
            Claim::Isolated
        );
    }

    #[test]
    fn extra_parts_of_a_split_job_do_not_double_decrement_waiting() {
        let files = ids(&["a", "b"]);
        let mut set = set_of(4, &["a::1", "b::1"]);
        set.cost = Some(CheckCost {
            tests_ms: 10.0,
            setup_ms: 100.0,
        });
        let checks = checks_with(&[(&["a", "b"], set)]);
        // First part of job 1 claims and is released (for example, deadline or foreign companion).
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1"]), true, true) else {
            panic!("first part starts check");
        };
        checks.release(&batch);
        // Second part of job 1 does not decrement `waiting`, so 3 jobs still wait and pay back.
        let Claim::Check(batch) = checks.claim(&files, &ids(&["b::1"]), true, false) else {
            panic!("remaining whole jobs still pay back a check");
        };
        checks.decide(&batch, ALL, RunWorkerMode::Reused);
        assert_eq!(
            checks.claim(&files, &ids(&["a::1"]), true, false),
            Claim::Decided {
                mode: RunWorkerMode::Reused,
                exact_set: true,
            }
        );
    }

    #[test]
    fn release_restores_a_prior_passed_decision_for_retry_recheck() {
        let files = ids(&["a"]);
        let mut set = set_of(MIN_JOBS_FOR_CHECK, &["a::1"]);
        set.cost = Some(CheckCost {
            tests_ms: 0.0,
            setup_ms: 1.0,
        });
        let checks = checks_with(&[(&["a"], set)]);
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1"]), true, true) else {
            panic!("initial check");
        };
        checks.decide(&batch, ALL, RunWorkerMode::Reused);

        let slow_facts = DryRunFacts {
            passing: BTreeMap::from([("a::2".to_owned(), ("a".to_owned(), 60_000.0))]),
            file_setup: BTreeMap::from([("a".to_owned(), 1.0)]),
            ..no_facts()
        };
        let retry: VecDeque<Job> = [retry_job("m9", &files, &["a::1", "a::2"])].into();
        checks.count_jobs(&retry, &slow_facts);
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1", "a::2"]), true, true) else {
            panic!("retry re-check");
        };
        checks.release(&batch);
        assert_eq!(
            checks.claim(&files, &ids(&["a::1"]), true, false),
            Claim::Decided {
                mode: RunWorkerMode::Reused,
                exact_set: true,
            },
            "already-checked subset still reuses the prior mode"
        );
        assert_eq!(
            checks.claim(&files, &ids(&["a::1", "a::2"]), true, false),
            Claim::Check(vec![(files.clone(), ids(&["a::1", "a::2"]))]),
            "another companion can still run the retry re-check without payback estimate"
        );
    }

    fn no_facts() -> DryRunFacts {
        DryRunFacts {
            passing: BTreeMap::new(),
            covering: FxHashMap::default(),
            static_ids: FxHashSet::default(),
            baseline: Vec::new(),
            file_setup: BTreeMap::new(),
            foreign_durations: FxHashSet::default(),
            file_order: FxHashMap::default(),
        }
    }

    #[test]
    fn a_first_check_that_cannot_pay_back_does_not_start() {
        let mut slow = set_of(MIN_JOBS_FOR_CHECK + 2, &["a::1"]);
        // Two rounds of 60 ms against at most 20 ms for each run.
        slow.cost = Some(CheckCost {
            tests_ms: 40.0,
            setup_ms: 20.0,
        });
        let checks = checks_with(&[(&["a"], slow)]);
        let files = ids(&["a"]);
        assert_eq!(
            checks.claim(&files, &ids(&["a::1"]), true, true),
            Claim::Isolated,
            "5 runs save at most 100 ms"
        );
        let mut fast = set_of(MIN_JOBS_FOR_CHECK + 3, &["a::1"]);
        fast.cost = Some(CheckCost {
            tests_ms: 40.0,
            setup_ms: 20.0,
        });
        let checks = checks_with(&[(&["a"], fast)]);
        assert!(matches!(
            checks.claim(&files, &ids(&["a::1"]), true, true),
            Claim::Check(_)
        ));
    }

    #[test]
    fn a_passed_set_gets_a_new_check_for_new_tests_with_no_estimate() {
        let mut set = set_of(MIN_JOBS_FOR_CHECK, &["a::1"]);
        set.cost = Some(CheckCost {
            tests_ms: 0.0,
            setup_ms: 1.0,
        });
        let checks = checks_with(&[(&["a"], set)]);
        let files = ids(&["a"]);
        let Claim::Check(batch) = checks.claim(&files, &ids(&["a::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        checks.decide(&batch, ALL, RunWorkerMode::Reused);
        let slow_facts = DryRunFacts {
            passing: BTreeMap::from([("a::2".to_owned(), ("a".to_owned(), 60_000.0))]),
            file_setup: BTreeMap::from([("a".to_owned(), 1.0)]),
            ..no_facts()
        };
        let retry: VecDeque<Job> = [retry_job("m9", &files, &["a::1", "a::2"])].into();
        checks.count_jobs(&retry, &slow_facts);
        assert_eq!(
            checks.claim(&files, &ids(&["a::1", "a::2"]), true, true),
            Claim::Check(vec![(files.clone(), ids(&["a::1", "a::2"]))]),
            "one wide retry gets the check"
        );
    }

    #[test]
    fn a_companion_that_checked_fewer_tests_starts_no_second_check() {
        let checks = checks_with(&[(&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1", "a::2"]))]);
        let files = ids(&["a"]);
        let all = ids(&["a::1", "a::2"]);
        let Claim::Check(batch) = checks.claim(&files, &all, true, true) else {
            panic!("the first claim starts a check");
        };
        checks.decide(&batch, |test| test == "a::1", RunWorkerMode::Reused);
        assert_eq!(checks.claim(&files, &all, true, true), Claim::Isolated);
        assert_eq!(
            checks.claim(&files, &ids(&["a::1"]), true, true),
            Claim::Decided {
                mode: RunWorkerMode::Reused,
                exact_set: true,
            }
        );
    }

    #[test]
    fn a_set_whose_tests_the_companion_cannot_run_stays_open_for_another_check() {
        let checks = checks_with(&[
            (&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1"])),
            (&["c"], set_of(MIN_JOBS_FOR_CHECK, &["c::1"])),
        ]);
        let Claim::Check(batch) = checks.claim(&ids(&["a"]), &ids(&["a::1"]), true, true) else {
            panic!("the first claim starts a check");
        };
        let (covered, foreign) = split_batch(batch, |test| test == "a::1");
        assert_eq!(covered, vec![(ids(&["a"]), ids(&["a::1"]))]);
        checks.release(&foreign);
        checks.decide(&covered, ALL, RunWorkerMode::Reused);

        assert_eq!(
            checks.claim(&ids(&["a"]), &ids(&["a::1"]), true, true),
            Claim::Decided {
                mode: RunWorkerMode::Reused,
                exact_set: true,
            }
        );
        assert_eq!(
            checks.claim(&ids(&["c"]), &ids(&["c::1"]), true, true),
            Claim::Check(vec![(ids(&["c"]), ids(&["c::1"]))]),
            "the companion that knows the tests of c checks them"
        );
    }

    #[test]
    fn no_check_starts_after_the_time_budget() {
        let checks = checks_with(&[(&["a"], set_of(MIN_JOBS_FOR_CHECK, &["a::1"]))]);
        let files = ids(&["a"]);
        let one = ids(&["a::1"]);
        assert_eq!(checks.claim(&files, &one, false, true), Claim::Isolated);
        assert_eq!(
            checks.claim(&files, &one, true, true),
            Claim::Check(vec![(files.clone(), one.clone())]),
            "a refused claim leaves the set open"
        );
    }
}
