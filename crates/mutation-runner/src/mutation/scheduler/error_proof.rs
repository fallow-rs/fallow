//! The proof of `error` kills (issue #7324).
//!
//! A test that throws outside an assertion can throw because of the mutant,
//! or because the host has no free network port. The run result is the same.
//! So each kill by such an error stays open until its test passes in a later
//! control run, with no active mutant and after the same tests of its file as
//! in the dry run. One control run proves each open kill of its test file.
//!
//! A worker does this control run when an open kill of the file is older than
//! [`CHECK_INTERVAL`] and one more `error` kill comes in, and when it has no
//! more jobs. The kills of a test that fails in the control run are no
//! evidence. An open kill is not in the journal and not in the result cache.
//!
//! A lost resource can come back for a moment. In a run that
//! [`super::unreliable`] reports, a control run is thus no proof for a kill
//! inside [`DOUBT_WINDOW`] of a control run that contradicts the dry run. The
//! journal gets a kill only after this window, so no later control run can
//! show that a line of the journal is wrong.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fallow_output::{MutantFailureKind, MutantStatus, UNPROVEN_KILL_CODE};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::protocol::{RunResult, TestStatus};
use super::control::{ControlMemo, ControlOutcome};
use super::error_kill::{ErrorKillCheck, RECENT_LOAD_WINDOW};
use super::stored::CachedResult;
use super::window::{loop_budget_ms, scaled_ms, timeout_ms};
use super::{
    Attempt, AttemptFlags, Capabilities, DryRunFacts, EnsureError, Job, JobFlags, MutantOutcome,
    MutantOutcomeFlags, Phase, ScheduleConfig, ScheduleError, ScheduleFinding, ScheduleOutcome,
    SchedulePlan, Worker, reserve,
};

/// The age of an open kill at which the next `error` kill of its test file
/// starts a control run.
const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// A control run between the mutant runs starts only when its estimate keeps
/// these control runs below this part of the worker time, as a divisor. The
/// control runs at the end of a phase have no such limit: they run each test
/// file at most one time for each worker.
const CHECK_TIME_DIVISOR: u32 = 20;

/// The time before and after a contradiction of the dry run in which a
/// passing control run is no proof.
const DOUBT_WINDOW: Duration = RECENT_LOAD_WINDOW;

/// What the control runs show about one kill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Proof {
    /// No later control run gave a result for the test.
    Open,
    /// The test passed in a later control run.
    Proven,
    /// The test failed in a later control run.
    Failed,
}

/// What ended a run in an error.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Killer {
    Test(String),
    /// An error of this test file outside its tests.
    File(String),
}

impl Killer {
    fn test(&self) -> Option<&String> {
        match self {
            Self::Test(test) => Some(test),
            Self::File(_) => None,
        }
    }
}

/// The kills of one attempt: each killer that threw an error, with its test
/// file, and the killers with another failure.
#[derive(Debug, Default)]
pub(super) struct AttemptKills {
    pub(super) errors: Vec<(Killer, String)>,
    pub(super) others: Vec<String>,
}

/// The errors of one mutant run, before the checks of the attempt.
#[derive(Debug, Default)]
pub(super) struct RunErrors {
    /// The tests that failed with an error that is no assertion failure.
    tests: FxHashSet<String>,
    /// The test file of the first error outside the tests.
    file: Option<String>,
}

impl RunErrors {
    pub(super) fn of(result: &RunResult) -> Self {
        Self {
            tests: result
                .tests
                .iter()
                .filter(|test| {
                    test.status == TestStatus::Fail
                        && test
                            .failure_kind
                            .as_deref()
                            .and_then(MutantFailureKind::from_wire)
                            == Some(MutantFailureKind::Error)
                })
                .map(|test| test.test_id.clone())
                .collect(),
            file: result
                .unhandled_errors
                .iter()
                .find_map(|error| error.file.clone()),
        }
    }

    /// The killers of `attempt`, a run of `tests`.
    fn kills(&self, attempt: &Attempt, tests: &[String], facts: &DryRunFacts) -> AttemptKills {
        let mut kills = AttemptKills::default();
        if attempt.status != MutantStatus::Killed {
            return kills;
        }
        let file_of = |test: &String| facts.passing.get(test).map(|(file, _)| file.clone());
        let threw = attempt.failure_kind == Some(MutantFailureKind::Error);
        let Some(first) = &attempt.killed_by else {
            let named = self
                .file
                .clone()
                .filter(|file| facts.file_order.contains_key(file));
            // An error with no known file can come from each file of the run.
            let files: BTreeSet<String> = match named {
                Some(file) => BTreeSet::from([file]),
                None => tests.iter().filter_map(file_of).collect(),
            };
            kills.errors.extend(
                files
                    .into_iter()
                    .filter(|_| threw)
                    .map(|file| (Killer::File(file.clone()), file)),
            );
            return kills;
        };
        let more = attempt.killing_tests.iter().filter(|test| *test != first);
        for test in std::iter::once(first).chain(more) {
            let is_error = self.tests.contains(test) || (threw && test == first);
            match file_of(test).filter(|_| is_error) {
                Some(file) => kills.errors.push((Killer::Test(test.clone()), file)),
                None => kills.others.push(test.clone()),
            }
        }
        kills
    }
}

/// One kill by an error.
#[derive(Debug, Clone, Copy)]
struct Kill {
    /// The number of the kill in the order of the kills and the checks.
    order: u64,
    at: Instant,
    proof: Proof,
}

/// The open kills of one test file.
#[derive(Debug, Default)]
struct FileKills {
    /// Each open kill by its order, with its mutant and its killer.
    open: BTreeMap<u64, (String, Killer)>,
    /// The start of the last check, and its order.
    checked: Option<(Instant, u64)>,
    /// The dry-run time of the tests that a check needs, in milliseconds.
    check_ms: u64,
}

/// A control run of one test file that the caller must do now.
#[derive(Debug)]
pub(super) struct FileCheck {
    pub(super) file: String,
    order: u64,
    started: Instant,
    pub(super) killers: BTreeSet<String>,
    /// True when an open kill has no killing test.
    pub(super) load_error: bool,
    /// The estimate of a check between the mutant runs. `None` at the end of a
    /// phase.
    reserved: Option<Duration>,
}

#[derive(Debug, Default)]
struct KillState {
    order: u64,
    /// The kills of each mutant or edit, by killer.
    kills: FxHashMap<String, BTreeMap<Killer, Kill>>,
    files: BTreeMap<String, FileKills>,
    /// The final results that wait for the proof of their kill, with the
    /// cache key of each.
    held: FxHashMap<String, (String, CachedResult)>,
    /// The time of the first kill, and the time of the checks between the
    /// mutant runs since then. A check that runs counts with its estimate.
    since: Option<Instant>,
    spent: Duration,
}

impl KillState {
    fn next_order(&mut self) -> u64 {
        self.order += 1;
        self.order
    }

    /// Starts a check of `file`.
    fn check(
        &mut self,
        file: String,
        now: Instant,
        reserved: Option<Duration>,
    ) -> Option<FileCheck> {
        let order = self.next_order();
        let kills = self.files.get_mut(&file)?;
        kills.checked = Some((now, order));
        Some(FileCheck {
            order,
            started: now,
            reserved,
            killers: kills
                .open
                .values()
                .filter_map(|(_, killer)| killer.test().cloned())
                .collect(),
            load_error: kills
                .open
                .values()
                .any(|(_, killer)| killer.test().is_none()),
            file,
        })
    }

    /// See [`ErrorKills::note`].
    fn note(
        &mut self,
        id: &str,
        kills: AttemptKills,
        (now, is_proven): (Instant, bool),
        check_ms: impl Fn(&Killer, &str) -> u64,
    ) {
        if kills.errors.is_empty() && !self.kills.contains_key(id) {
            return;
        }
        self.since.get_or_insert(now);
        let known = self.kills.entry(id.to_owned()).or_default();
        for test in kills.others {
            known.remove(&Killer::Test(test));
        }
        for (killer, file) in kills.errors {
            let order = self.next_order();
            let kill = Kill {
                order,
                at: now,
                proof: if is_proven {
                    Proof::Proven
                } else {
                    Proof::Open
                },
            };
            self.kills
                .entry(id.to_owned())
                .or_default()
                .insert(killer.clone(), kill);
            if is_proven {
                continue;
            }
            let cost_ms = check_ms(&killer, &file);
            let of_file = self.files.entry(file).or_default();
            of_file.check_ms = of_file.check_ms.max(cost_ms);
            of_file.open.insert(order, (id.to_owned(), killer));
        }
    }

    /// See [`ErrorKills::end`].
    fn end(&mut self, check: &FileCheck, now: Instant, proof: impl Fn(&Killer) -> Proof) {
        if let Some(reserved) = check.reserved {
            self.spent =
                self.spent.saturating_sub(reserved) + now.saturating_duration_since(check.started);
        }
        let Some(of_file) = self.files.get_mut(&check.file) else {
            return;
        };
        of_file.open.retain(|order, (id, killer)| {
            let result = if *order < check.order {
                proof(killer)
            } else {
                Proof::Open
            };
            if result == Proof::Open {
                return true;
            }
            if let Some(kill) = self
                .kills
                .get_mut(id)
                .and_then(|kills| kills.get_mut(killer))
                .filter(|kill| kill.order == *order)
            {
                kill.proof = result;
            }
            false
        });
        if of_file.open.is_empty() {
            of_file.check_ms = 0;
        }
    }

    /// See [`ErrorKills::settled`].
    fn settled(
        &mut self,
        now: Option<Instant>,
        contradictions: &[Instant],
    ) -> Vec<(String, String, CachedResult)> {
        let is_settled = |kill: &Kill| {
            kill.proof == Proof::Proven
                && !is_near(kill.at, contradictions)
                && now.is_none_or(|now| now.saturating_duration_since(kill.at) > DOUBT_WINDOW)
        };
        let (settled, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(id, (_, result))| {
                self.named(id, result.killed_by.as_ref(), &result.killing_tests)
                    .all(|(_, kill)| is_settled(kill))
            });
        self.held = held.into_iter().collect();
        settled
            .into_iter()
            .map(|(id, (key, result))| (id, key, result))
            .collect()
    }

    /// The killers of a result with these tests that have a kill by an error.
    fn named<'k>(
        &'k self,
        id: &str,
        killed_by: Option<&'k String>,
        killing_tests: &'k [String],
    ) -> impl Iterator<Item = (&'k Killer, &'k Kill)> {
        self.kills
            .get(id)
            .into_iter()
            .flatten()
            .filter(move |(killer, _)| match killer {
                Killer::Test(killer) => killed_by == Some(killer) || killing_tests.contains(killer),
                Killer::File(_) => killed_by.is_none(),
            })
    }
}

/// The kills by an error of one phase kind of a run, and their proof.
#[derive(Debug, Default)]
pub(super) struct ErrorKills {
    state: Mutex<KillState>,
}

impl ErrorKills {
    fn state(&self) -> MutexGuard<'_, KillState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds the kills of one attempt of `id`. A later kill by the same test
    /// replaces the earlier one. With `is_proven`, a control run after the
    /// kill already passed. `check_ms` gives the dry-run time of the tests that
    /// a check of a killer needs.
    pub(super) fn note(
        &self,
        id: &str,
        kills: AttemptKills,
        at: (Instant, bool),
        check_ms: impl Fn(&Killer, &str) -> u64,
    ) {
        self.state().note(id, kills, at, check_ms);
    }

    /// The check of `file` between the mutant runs of `workers` workers, when
    /// it is due and when its estimate fits in the time for these checks.
    pub(super) fn due(&self, file: &str, now: Instant, workers: usize) -> Option<FileCheck> {
        let mut state = self.state();
        let elapsed = now.saturating_duration_since(state.since?);
        let workers = u32::try_from(workers).unwrap_or(u32::MAX);
        let kills = state.files.get(file)?;
        let estimate = Duration::from_millis(kills.check_ms);
        let spent = state.spent.saturating_add(estimate);
        if spent.saturating_mul(CHECK_TIME_DIVISOR) > elapsed.saturating_mul(workers) {
            return None;
        }
        let (_, (id, killer)) = kills.open.first_key_value()?;
        let oldest = state.kills.get(id)?.get(killer)?.at;
        let is_old = |at: Instant| now.saturating_duration_since(at) >= CHECK_INTERVAL;
        if !is_old(oldest) || kills.checked.is_some_and(|(at, _)| !is_old(at)) {
            return None;
        }
        state.spent = spent;
        state.check(file.to_owned(), now, Some(estimate))
    }

    /// The next check at the end of a phase: a test file that `takes` accepts
    /// and that has an open kill after its last check started.
    pub(super) fn next_open(
        &self,
        now: Instant,
        takes: impl Fn(&str) -> bool,
    ) -> Option<FileCheck> {
        let mut state = self.state();
        let file = state
            .files
            .iter()
            .find(|(file, kills)| {
                kills.open.last_key_value().is_some_and(|(newest, _)| {
                    kills.checked.is_none_or(|(_, order)| *newest > order)
                }) && takes(file)
            })
            .map(|(file, _)| file.clone())?;
        state.check(file, now, None)
    }

    /// The test files with an open kill.
    pub(super) fn open_files(&self) -> Vec<String> {
        self.state()
            .files
            .iter()
            .filter(|(_, kills)| !kills.open.is_empty())
            .map(|(file, _)| file.clone())
            .collect()
    }

    /// The time that the checks of the open kills need, on one worker.
    pub(super) fn open_time(&self) -> Duration {
        let ms = self
            .state()
            .files
            .values()
            .filter(|kills| !kills.open.is_empty())
            .fold(0_u64, |sum, kills| sum.saturating_add(kills.check_ms));
        Duration::from_millis(ms)
    }

    /// Ends `check` at `now`. `proof` gives what the control run shows about
    /// a killer.
    pub(super) fn end(&self, check: &FileCheck, now: Instant, proof: impl Fn(&Killer) -> Proof) {
        self.state().end(check, now, proof);
    }

    /// Keeps the final `result` of `id` until [`Self::settled`] gives it. False
    /// when the result has no kill by an error.
    pub(super) fn hold(&self, id: &str, key: &str, result: &CachedResult) -> bool {
        let mut state = self.state();
        let waits = result.status == MutantStatus::Killed
            && state
                .named(id, result.killed_by.as_ref(), &result.killing_tests)
                .next()
                .is_some();
        if waits {
            state
                .held
                .insert(id.to_owned(), (key.to_owned(), result.clone()));
        } else {
            state.held.remove(id);
        }
        waits
    }

    /// Forgets the held result of `id`, because the mutant runs again.
    fn release(&self, id: &str) {
        self.state().held.remove(id);
    }

    /// Takes each held result whose kills have a proof that no later control
    /// run can take away. With `now`, the kill must be older than
    /// [`DOUBT_WINDOW`]. `None` stands for the end of the run.
    fn settled(
        &self,
        now: Option<Instant>,
        contradictions: &[Instant],
    ) -> Vec<(String, String, CachedResult)> {
        self.state().settled(now, contradictions)
    }

    /// The tests with a kill by an error of `id`.
    fn tests_of(&self, id: &str) -> Vec<String> {
        self.state()
            .kills
            .get(id)
            .into_iter()
            .flatten()
            .filter_map(|(killer, _)| killer.test().cloned())
            .collect()
    }

    /// The killers of a result with no proof, each with what its control runs
    /// show. A kill near a time of `contradictions` has no proof.
    pub(super) fn unproven(
        &self,
        id: &str,
        killed_by: Option<&String>,
        killing_tests: &[String],
        contradictions: &[Instant],
    ) -> Vec<(Killer, Proof)> {
        self.state()
            .named(id, killed_by, killing_tests)
            .filter(|(_, kill)| kill.proof != Proof::Proven || is_near(kill.at, contradictions))
            .map(|(killer, kill)| (killer.clone(), kill.proof))
            .collect()
    }
}

/// True when `at` is inside [`DOUBT_WINDOW`] of a time of `contradictions`.
fn is_near(at: Instant, contradictions: &[Instant]) -> bool {
    contradictions.iter().any(|&contradiction| {
        at.saturating_duration_since(contradiction)
            .max(contradiction.saturating_duration_since(at))
            <= DOUBT_WINDOW
    })
}

impl FileCheck {
    /// The tests of the control run: each test of the file up to the last
    /// open killer, in dry-run order. A runner without a test filter, and a
    /// kill by the load of the file, need the whole file.
    fn tests(&self, facts: &DryRunFacts, caps: Capabilities) -> Vec<String> {
        if caps.test_filter && !self.load_error {
            let killers: Vec<String> = self.killers.iter().cloned().collect();
            return facts.through_killers(&killers);
        }
        facts
            .file_order
            .get(&self.file)
            .into_iter()
            .flatten()
            .filter(|test| facts.passing.contains_key(*test))
            .cloned()
            .collect()
    }

    /// The job of the control run of `tests`. It has no mutant.
    fn job(&self, facts: &DryRunFacts, tests: Vec<String>) -> Job {
        let test_ms: f64 = tests
            .iter()
            .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
            .sum();
        let timeout_ms = timeout_ms(test_ms);
        Job {
            id: String::new(),
            targets: Vec::new(),
            timeout_ms,
            loop_budget_ms: loop_budget_ms(timeout_ms),
            setup_ms: scaled_ms(facts.setup_of(&tests)),
            flags: JobFlags::empty(),
            test_files: vec![self.file.clone()],
            cache_key: None,
            confirmation: None,
            first_tests: Vec::new(),
            retry_extra_ms: 0,
            estimate_ms: scaled_ms(test_ms),
            part: None,
            load_widened_from: None,
            tests,
        }
    }
}

impl DryRunFacts {
    /// The dry-run time of the tests that a check of `killer` in `file` needs,
    /// in milliseconds.
    pub(super) fn check_ms(&self, killer: &Killer, file: &str, test_filter: bool) -> u64 {
        let duration = |test: &String| self.passing.get(test).map(|(_, duration)| *duration);
        let test_ms: f64 = match killer {
            Killer::Test(test) if test_filter => self
                .through_killers(std::slice::from_ref(test))
                .iter()
                .filter_map(duration)
                .sum(),
            _ => self
                .file_order
                .get(file)
                .into_iter()
                .flatten()
                .filter_map(duration)
                .sum(),
        };
        scaled_ms(test_ms)
    }
}

/// What a control run of the tests `ran` of `file` shows about `killer`. A test
/// that passed is proven, also when another test of the file failed.
fn control_proof(
    memo: &ControlMemo,
    file: &str,
    (outcome, ran): &(ControlOutcome, Vec<String>),
    killer: &Killer,
) -> Proof {
    let is_failed = killer.test().is_some_and(|test| memo.is_failed(test));
    match (killer, outcome) {
        (Killer::Test(_), _) if is_failed => Proof::Failed,
        (Killer::Test(test), ControlOutcome::Passed) if ran.contains(test) => Proof::Proven,
        (Killer::File(_), ControlOutcome::Passed) => Proof::Proven,
        (Killer::Test(test), ControlOutcome::Failed(fault))
            if fault.passed_tests.contains(test) =>
        {
            Proof::Proven
        }
        (Killer::File(_), ControlOutcome::Failed(fault)) => {
            let throws = |of: &Option<String>| of.as_deref().is_none_or(|of| of == file);
            if fault.no_tests || fault.error_files.iter().any(throws) {
                Proof::Failed
            } else if fault.passed_tests.is_empty() && fault.failed_tests.is_empty() {
                Proof::Open
            } else {
                Proof::Proven
            }
        }
        _ => Proof::Open,
    }
}

impl Worker<'_> {
    /// Notes the kill of `attempt` when its test threw an error, and does the
    /// control run of the test file when it is due. The job runs again when a
    /// killer fails in it.
    pub(super) fn prove_error_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        attempt: Attempt,
        errors: &RunErrors,
    ) -> Result<ErrorKillCheck, ScheduleError> {
        let Some(facts) = self
            .facts
            .filter(|_| attempt.status == MutantStatus::Killed)
        else {
            return Ok(ErrorKillCheck::Kept(attempt));
        };
        let kills = errors.kills(&attempt, tests, facts);
        let (killers, files): (Vec<Killer>, BTreeSet<String>) =
            kills.errors.iter().cloned().unzip();
        let is_proven = attempt.flags.contains(AttemptFlags::ERROR_KILL_PROVEN);
        let memo = self.memo;
        memo.error_kills.note(
            &job.id,
            kills,
            (self.config.clock.now(), is_proven),
            |killer, file| facts.check_ms(killer, file, caps.test_filter),
        );
        for file in files {
            if reserve::expired(self.config) || fallow_process::stop_requested() {
                break;
            }
            let now = self.config.clock.now();
            if let Some(check) = memo.error_kills.due(&file, now, self.workers) {
                let scope = job.dry_scope(caps, self.restarts_on_reload);
                self.run_file_check(&check, scope, facts, caps)?;
            }
        }
        journal_settled(self.config, memo, &memo.error_kills);
        if killers
            .iter()
            .filter_map(Killer::test)
            .any(|killer| memo.is_failed(killer))
        {
            return Ok(ErrorKillCheck::Rerun);
        }
        Ok(ErrorKillCheck::Kept(attempt))
    }

    /// Does the control run of `check`. A new companion dry-runs `scope`, or
    /// each file of the phase for `None`.
    fn run_file_check(
        &mut self,
        check: &FileCheck,
        scope: Option<&[String]>,
        facts: &DryRunFacts,
        caps: Capabilities,
    ) -> Result<(), ScheduleError> {
        let job = check.job(facts, check.tests(facts, caps));
        let control = match self.ensure(scope, &job.test_files).map(|_| ()) {
            Ok(()) => self.control_run(&job.tests, &job, caps)?,
            Err(EnsureError::Fatal(error)) => return Err(error),
            Err(EnsureError::Fault(message, _)) => {
                self.reset();
                (ControlOutcome::Fault(message), Vec::new())
            }
        };
        let memo = self.memo;
        let now = self.config.clock.now();
        if matches!(control.0, ControlOutcome::TimedOut(_)) {
            memo.load.note(now);
        }
        memo.error_kills.end(check, now, |killer| {
            control_proof(memo, &check.file, &control, killer)
        });
        Ok(())
    }
}

/// Adds the held results of `kills` whose proof is final to the journal.
pub(super) fn journal_settled(config: &ScheduleConfig, memo: &ControlMemo, kills: &ErrorKills) {
    let now = config.clock.now();
    write_journal(
        config,
        kills.settled(Some(now), &memo.contradiction_times()),
    );
}

fn write_journal(config: &ScheduleConfig, results: Vec<(String, String, CachedResult)>) {
    if let Some(journal) = &config.journal {
        for (id, key, result) in results {
            journal.append(&id, &key, &result);
        }
    }
}

impl Phase<'_> {
    /// Does the control runs of the open kills when the worker in `slot` has
    /// no more jobs. A test file that the companion of a busy worker holds
    /// stays for that worker. The time budget leaves the other kills open.
    pub(super) fn check_open_kills(
        &self,
        slot: usize,
        worker: &mut Worker<'_>,
    ) -> Result<(), ScheduleError> {
        let kills = &self.memo.error_kills;
        while !reserve::expired(self.config) && !fallow_process::stop_requested() {
            let now = self.config.clock.now();
            let own = |file: &str| worker.holds(&[file.to_owned()]);
            let Some(check) = kills
                .next_open(now, own)
                .or_else(|| kills.next_open(now, |file| !self.is_held(slot, file)))
            else {
                break;
            };
            worker.run_file_check(&check, Some(&kills.open_files()), self.facts, self.caps)?;
        }
        Ok(())
    }
}

/// What the control runs of the first pass leave of a kill.
pub(super) enum FirstKill {
    /// The kill stays as it is.
    Kept,
    /// The mutant runs again: the kill has no proof yet.
    Unproven,
    /// The killing test fails with no active mutant, so the kill is no
    /// evidence, and the next run alone decides.
    Void,
}

impl Attempt {
    /// Removes the killers of a first run that failed in a later control run.
    /// The kill stays when another test killed the mutant too.
    pub(super) fn settle_first_kill(&mut self, job: &Job, memo: &ControlMemo) -> FirstKill {
        if self.status != MutantStatus::Killed
            || self.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED)
        {
            return FirstKill::Kept;
        }
        let unproven =
            memo.error_kills
                .unproven(&job.id, self.killed_by.as_ref(), &self.killing_tests, &[]);
        if unproven.is_empty() {
            return FirstKill::Kept;
        }
        memo.error_kills.release(&job.id);
        let failed = tests_with(&unproven, |proof| proof == Proof::Failed);
        self.dropped_tests.extend(failed.iter().cloned());
        self.dropped_tests.sort_unstable();
        self.dropped_tests.dedup();
        self.flags = self.flags.without(AttemptFlags::KILL_MATRIX_COMPLETE);
        let all = tests_with(&unproven, |_| true);
        if remove_killers(&all, &mut self.killed_by, &mut self.killing_tests) {
            self.failure_kind = None;
            return FirstKill::Kept;
        }
        let is_void = !remove_killers(&failed, &mut self.killed_by, &mut self.killing_tests)
            && unproven.iter().any(|(_, proof)| *proof == Proof::Failed);
        if is_void {
            FirstKill::Void
        } else {
            FirstKill::Unproven
        }
    }
}

/// The tests of `killers` whose proof `takes` accepts.
fn tests_with(killers: &[(Killer, Proof)], takes: impl Fn(Proof) -> bool) -> Vec<String> {
    killers
        .iter()
        .filter(|(_, proof)| takes(*proof))
        .filter_map(|(killer, _)| killer.test().cloned())
        .collect()
}

/// Removes `unproven` from the killers of a result. False, with no change,
/// when no killer is left.
fn remove_killers(
    unproven: &[String],
    killed_by: &mut Option<String>,
    killing_tests: &mut Vec<String>,
) -> bool {
    let is_proven = |test: &String| !unproven.contains(test);
    let first = killed_by
        .iter()
        .chain(killing_tests.iter())
        .find(|test| is_proven(test))
        .cloned();
    if first.is_none() {
        return false;
    }
    *killed_by = first;
    killing_tests.retain(is_proven);
    true
}

/// Gives each mutant and each edit whose kill has no proof its final status,
/// and returns the count of those that are no longer `killed`.
///
/// A kill by a test that fails with no active mutant is `runtime_error`. In an
/// unreliable run, with the times of its `contradictions`, so is each kill
/// with no proof. In another run a kill with no control result stays
/// `killed`, but the result cache does not store it. A result of an earlier run
/// has no open kill, so it stays.
pub(super) fn settle_error_kills(
    (plan, config): (&SchedulePlan, &ScheduleConfig),
    outcome: &mut ScheduleOutcome,
    memo: &ControlMemo,
    contradictions: Option<&[Instant]>,
) -> usize {
    let mut withdrawn = 0;
    let times = contradictions.unwrap_or_default();
    let is_wrong = |proof: Proof| contradictions.is_some() || proof == Proof::Failed;
    let mut findings = Vec::new();
    for (id, result) in &mut outcome.results {
        if result.status != MutantStatus::Killed {
            continue;
        }
        let unproven =
            memo.error_kills
                .unproven(id, result.killed_by.as_ref(), &result.killing_tests, times);
        if unproven.is_empty() {
            continue;
        }
        outcome.cache_keys.remove(id);
        if !unproven.iter().any(|(_, proof)| is_wrong(*proof)) {
            continue;
        }
        let wrong = tests_with(&unproven, is_wrong);
        if result.withdraw_kill(&wrong) {
            withdrawn += 1;
            outcome.unretried.retain(|unretried| unretried != id);
            if contradictions.is_none() {
                findings.push(withdrawn_finding(id));
            }
        }
    }
    for overlay in &plan.overlays {
        let Some(result) = outcome.overlay_results.get_mut(&overlay.key) else {
            continue;
        };
        if result.status != MutantStatus::Killed {
            continue;
        }
        let kills = &memo.overlay_kills;
        let entry_id = super::overlay_entry_id(&overlay.patch_sha256);
        let mut tests = kills.tests_of(&entry_id);
        let unproven = kills.unproven(&entry_id, result.killed_by.as_ref(), &tests, times);
        let is_open = |test: &String| tests_with(&unproven, |_| true).contains(test);
        if unproven.is_empty() || result.killed_by.as_ref().is_some_and(|test| !is_open(test)) {
            continue;
        }
        if let Some(proven) = tests.iter().find(|test| !is_open(test)) {
            result.killed_by = Some(proven.clone());
            continue;
        }
        result.cache_key = None;
        if unproven.iter().any(|(_, proof)| is_wrong(*proof)) {
            let wrong = tests_with(&unproven, is_wrong);
            if remove_killers(&wrong, &mut result.killed_by, &mut tests) {
                continue;
            }
            withdrawn += 1;
            result.status = MutantStatus::RuntimeError;
            result.killed_by = None;
            if contradictions.is_none() {
                findings.push(withdrawn_finding(&overlay.mutant_id));
            }
        }
    }
    for kills in [&memo.error_kills, &memo.overlay_kills] {
        write_journal(config, kills.settled(None, times));
    }
    outcome.findings.extend(findings);
    withdrawn
}

impl MutantOutcome {
    /// Removes the `unproven` killers. True when no killer is left, so the
    /// mutant is `runtime_error`.
    fn withdraw_kill(&mut self, unproven: &[String]) -> bool {
        self.flags = self.flags.without(MutantOutcomeFlags::KILL_MATRIX_COMPLETE);
        self.failure_kind = None;
        if remove_killers(unproven, &mut self.killed_by, &mut self.killing_tests) {
            return false;
        }
        self.status = MutantStatus::RuntimeError;
        self.killed_by = None;
        self.killing_tests.clear();
        true
    }
}

fn withdrawn_finding(id: &str) -> ScheduleFinding {
    ScheduleFinding {
        code: UNPROVEN_KILL_CODE,
        message: "an error that is no assertion failure ended the run of the mutant, and the same error also occurs in a control run with no active mutant".to_owned(),
        mutant_id: Some(id.to_owned()),
        stderr_tail: None,
    }
}
