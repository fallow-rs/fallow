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
//! At the end of the run, a mutant whose only kill failed its check is
//! `runtime_error` with the error `unproven-kill`, and the score gate counts it
//! as a survivor. A kill that the time budget left without a check is
//! `pending`.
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
use super::error_kill::RECENT_LOAD_WINDOW;
use super::kill::{
    KillBasis, KillClaim, KillId, KillRecord, KillState, Killer, MutantVerdict, Proof, UnprovenKill,
};
use super::stored::{CachedResult, FinalRun, OutcomeJournal};
use super::window::{loop_budget_ms, scaled_ms, timeout_ms};
use super::{
    Attempt, AttemptFlags, Capabilities, DryRunFacts, EnsureError, Job, JobFlags, Phase,
    ScheduleConfig, ScheduleError, ScheduleFinding, ScheduleOutcome, SchedulePlan, Worker, reserve,
};

/// The age of an open kill at which the next `error` kill of its test file
/// starts a control run.
const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// A control run between the mutant runs starts only when its estimate keeps
/// these control runs below this part of the worker time, as a divisor. The
/// control runs at the end of a phase have no such limit: they run each test
/// file at most one time for each worker.
const CHECK_TIME_DIVISOR: u32 = 20;

/// The number of control runs of a kill that can end without a result, for
/// example because the companion stopped. The kill then has no proof.
const MAX_CHECKS: u8 = 2;

/// The time before and after a contradiction of the dry run in which a
/// passing control run is no proof.
const DOUBT_WINDOW: Duration = RECENT_LOAD_WINDOW;

/// The kills of one attempt: each killer that threw an error, with its test
/// file, and the killers with another failure.
#[derive(Debug, Default)]
pub(super) struct AttemptKills {
    pub(super) errors: Vec<(Killer, String)>,
    pub(super) others: Vec<Killer>,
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
            if threw {
                kills.errors.extend(
                    files
                        .into_iter()
                        .map(|file| (Killer::File(file.clone()), file)),
                );
            } else {
                kills.others.push(Killer::Run);
            }
            return kills;
        };
        let more = attempt.killing_tests.iter().filter(|test| *test != first);
        for test in std::iter::once(first).chain(more) {
            let is_error = self.tests.contains(test) || (threw && test == first);
            let killer = Killer::Test(test.clone());
            if !is_error {
                kills.others.push(killer);
            } else if let Some(file) = file_of(test) {
                kills.errors.push((killer, file));
            }
            // An error of a test with no known file can have no control run. The
            // record leaves it out, so the kill stays without a proof.
        }
        kills
    }
}

/// One kill by an error.
#[derive(Debug, Clone, Copy)]
struct Kill {
    at: Instant,
    proof: Proof,
    /// The control runs that gave no result about the kill.
    checks: u8,
}

/// The open kills of one test file.
#[derive(Debug, Default)]
struct FileKills {
    /// The killer of each open kill.
    open: BTreeMap<KillId, Killer>,
    /// The start of the last check, and its number.
    checked: Option<(Instant, KillId)>,
    /// True when the last check gave no result about an open kill that can
    /// have one more check.
    again: bool,
    /// The dry-run time of the tests that a check needs, in milliseconds.
    check_ms: u64,
}

/// A control run of one test file that the caller must do now.
#[derive(Debug)]
pub(super) struct FileCheck {
    pub(super) file: String,
    id: KillId,
    started: Instant,
    pub(super) killers: BTreeSet<String>,
    /// True when an open kill has no killing test.
    load_error: bool,
    /// The estimate of a check between the mutant runs. `None` at the end of a
    /// phase.
    reserved: Option<Duration>,
}

/// The final result of a mutant whose kill has no proof yet.
#[derive(Debug)]
struct HeldKill {
    key: String,
    claim: KillClaim,
    run: FinalRun,
}

#[derive(Debug, Default)]
struct Ledger {
    /// The number of the last kill or check.
    last: u64,
    kills: FxHashMap<KillId, Kill>,
    files: BTreeMap<String, FileKills>,
    /// The results that wait for the proof of their kill, by mutant or edit.
    held: FxHashMap<String, HeldKill>,
    /// The time of the first kill, and the time of the checks between the
    /// mutant runs since then. A check that runs counts with its estimate.
    since: Option<Instant>,
    spent: Duration,
}

impl Ledger {
    /// The number of the next kill or check. The checks have numbers too, so a
    /// check knows the kills that came in after its start.
    const fn next_id(&mut self) -> KillId {
        self.last += 1;
        KillId(self.last)
    }

    /// Starts a check of `file`.
    fn check(
        &mut self,
        file: String,
        now: Instant,
        reserved: Option<Duration>,
    ) -> Option<FileCheck> {
        let id = self.next_id();
        let kills = self.files.get_mut(&file)?;
        kills.checked = Some((now, id));
        kills.again = false;
        Some(FileCheck {
            id,
            started: now,
            reserved,
            killers: kills
                .open
                .values()
                .filter_map(|killer| killer.test().cloned())
                .collect(),
            load_error: kills.open.values().any(|killer| killer.test().is_none()),
            file,
        })
    }

    /// See [`ErrorKills::note`].
    fn note(
        &mut self,
        kills: AttemptKills,
        (now, is_proven): (Instant, bool),
        check_ms: impl Fn(&Killer, &str) -> u64,
    ) -> KillRecord {
        let mut record = KillRecord::new();
        for killer in kills.others {
            record.add(killer, KillBasis::Direct);
        }
        for (killer, file) in kills.errors {
            self.since.get_or_insert(now);
            let id = self.next_id();
            record.add(killer.clone(), KillBasis::Error(id));
            let proof = if is_proven {
                Proof::Proven
            } else {
                Proof::Open
            };
            let kill = Kill {
                at: now,
                proof,
                checks: 0,
            };
            self.kills.insert(id, kill);
            if is_proven {
                continue;
            }
            let cost_ms = check_ms(&killer, &file);
            let of_file = self.files.entry(file).or_default();
            of_file.check_ms = of_file.check_ms.max(cost_ms);
            of_file.open.insert(id, killer);
        }
        record
    }

    /// See [`ErrorKills::end`].
    fn end(
        &mut self,
        check: &FileCheck,
        (now, counts): (Instant, bool),
        proof: impl Fn(&Killer) -> Proof,
    ) {
        if let Some(reserved) = check.reserved {
            self.spent =
                self.spent.saturating_sub(reserved) + now.saturating_duration_since(check.started);
        }
        let Some(of_file) = self.files.get_mut(&check.file) else {
            return;
        };
        let mut again = false;
        of_file.open.retain(|id, killer| {
            if *id > check.id {
                return true;
            }
            let result = proof(killer);
            if let Some(kill) = self.kills.get_mut(id) {
                kill.proof = result;
                if result == Proof::Open && counts {
                    kill.checks = kill.checks.saturating_add(1);
                    again |= kill.checks < MAX_CHECKS;
                }
            }
            result == Proof::Open
        });
        of_file.again |= again;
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
        let kills = &self.kills;
        let proof_of = |id: KillId| match kills.get(&id) {
            Some(kill)
                if kill.proof == Proof::Proven
                    && !is_near(kill.at, contradictions)
                    && now.is_none_or(|now| {
                        now.saturating_duration_since(kill.at) > DOUBT_WINDOW
                    }) =>
            {
                Proof::Proven
            }
            _ => Proof::Open,
        };
        let mut settled = Vec::new();
        self.held.retain(|id, held| {
            let Some(verdict) = held.claim.prove_all(proof_of) else {
                return true;
            };
            settled.push((id.clone(), held.key.clone(), held.run.stored(verdict)));
            false
        });
        settled
    }
}

/// The kills by an error of one phase kind of a run, and their proof.
#[derive(Debug, Default)]
pub(super) struct ErrorKills {
    state: Mutex<Ledger>,
}

impl ErrorKills {
    fn state(&self) -> MutexGuard<'_, Ledger> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds the kills of one attempt, and gives their record. With
    /// `is_proven`, a control run after the kill already passed. `check_ms`
    /// gives the dry-run time of the tests that a check of a killer needs.
    pub(super) fn note(
        &self,
        kills: AttemptKills,
        at: (Instant, bool),
        check_ms: impl Fn(&Killer, &str) -> u64,
    ) -> KillRecord {
        self.state().note(kills, at, check_ms)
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
        let (id, _) = kills.open.first_key_value()?;
        let oldest = state.kills.get(id)?.at;
        let is_old = |at: Instant| now.saturating_duration_since(at) >= CHECK_INTERVAL;
        if !is_old(oldest) || kills.checked.is_some_and(|(at, _)| !is_old(at)) {
            return None;
        }
        state.spent = spent;
        state.check(file.to_owned(), now, Some(estimate))
    }

    /// The next check at the end of a phase: a test file that `takes` accepts
    /// and that has an open kill after its last check started, or an open kill
    /// that this check gave no result about.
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
                    kills.again || kills.checked.is_none_or(|(_, check)| *newest > check)
                }) && takes(file)
            })
            .map(|(file, _)| file.clone())?;
        state.check(file, now, None)
    }

    /// The test files with an open kill.
    fn open_files(&self) -> Vec<String> {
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
    /// a killer. A control run that the time budget or a signal ended does not
    /// count, see [`counts`].
    pub(super) fn end(
        &self,
        check: &FileCheck,
        now: (Instant, bool),
        proof: impl Fn(&Killer) -> Proof,
    ) {
        self.state().end(check, now, proof);
    }

    /// Adds the final result of the mutant or edit `id` to `journal`. A result
    /// whose kill has no proof yet waits until [`Self::settled`] gives it.
    pub(super) fn journal(
        &self,
        journal: &dyn OutcomeJournal,
        (id, key): (&str, &str),
        verdict: MutantVerdict,
        run: FinalRun,
    ) {
        let settled = match verdict {
            MutantVerdict::Settled(verdict) => Some(verdict),
            MutantVerdict::Unproven(UnprovenKill::Unchecked(claim)) => {
                let verdict = claim.prove_all(|_| Proof::Open);
                if verdict.is_none() {
                    let held = HeldKill {
                        key: key.to_owned(),
                        claim,
                        run,
                    };
                    self.state().held.insert(id.to_owned(), held);
                    return;
                }
                verdict
            }
            MutantVerdict::Unproven(UnprovenKill::Refuted) | MutantVerdict::NoTest => None,
        };
        self.release(id);
        if let Some(verdict) = settled {
            journal.append(id, key, &run.stored(verdict));
        }
    }

    /// Forgets the held result of `id`, because the mutant runs again.
    pub(super) fn release(&self, id: &str) {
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

    /// What the control runs show about the kill `id` so far.
    pub(super) fn proof(&self, id: KillId) -> Proof {
        self.state()
            .kills
            .get(&id)
            .map_or(Proof::Open, |kill| kill.proof)
    }

    /// What the control runs of the whole run show about the kill `id`. A kill
    /// whose control runs gave no result has no proof, so it counts as failed.
    /// With the times of the `contradictions` of an unreliable run, so does
    /// each kill with no proof, and each kill near one of these times.
    fn final_proof(&self, id: KillId, contradictions: Option<&[Instant]>) -> Proof {
        let Some(kill) = self.state().kills.get(&id).copied() else {
            return Proof::Open;
        };
        match (kill.proof, contradictions) {
            (Proof::Proven, None) => Proof::Proven,
            (Proof::Proven, Some(times)) if !is_near(kill.at, times) => Proof::Proven,
            (Proof::Open, None) if kill.checks == 0 => Proof::Open,
            _ => Proof::Failed,
        }
    }
}

/// False when the time budget or a signal can be the cause of a control run
/// with no result.
pub(super) fn counts(config: &ScheduleConfig) -> bool {
    !reserve::expired(config) && !fallow_process::stop_requested()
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
    /// control run of the test file when it is due. With `is_proven`, a control
    /// run after the kill already passed. `None` when a killer fails in the
    /// control run, so the job must run again.
    pub(super) fn prove_error_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        (mut attempt, is_proven): (Attempt, bool),
        errors: &RunErrors,
    ) -> Result<Option<Attempt>, ScheduleError> {
        let Some(facts) = self
            .facts
            .filter(|_| attempt.status == MutantStatus::Killed)
        else {
            return Ok(Some(attempt));
        };
        let kills = errors.kills(&attempt, tests, facts);
        let (killers, files): (Vec<Killer>, BTreeSet<String>) =
            kills.errors.iter().cloned().unzip();
        let attempt_ms = attempt.single_run_duration_ms().unwrap_or(0);
        let memo = self.memo;
        attempt.kill = KillState::Observed(memo.error_kills.note(
            kills,
            (self.config.clock.now(), is_proven),
            |killer, file| {
                facts
                    .check_ms(killer, file, caps.test_filter)
                    .max(attempt_ms)
            },
        ));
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
        let fails = killers
            .iter()
            .filter_map(Killer::test)
            .any(|killer| memo.is_failed(killer));
        Ok((!fails).then_some(attempt))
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
        let now = (now, counts(self.config));
        memo.error_kills.end(check, now, |killer| {
            control_proof(memo, &check.file, &control, killer)
        });
        Ok(())
    }

    /// Does the control run of each open kill, first of the test files that the
    /// companion holds. A file that `is_held` accepts belongs to another worker.
    /// The time budget leaves the other kills open.
    pub(super) fn check_open_kills(
        &mut self,
        (facts, caps): (&DryRunFacts, Capabilities),
        is_held: impl Fn(&str) -> bool,
    ) -> Result<(), ScheduleError> {
        let memo = self.memo;
        let kills = &memo.error_kills;
        while !reserve::expired(self.config) && !fallow_process::stop_requested() {
            let now = self.config.clock.now();
            let own = |file: &str| self.holds(&[file.to_owned()]);
            let Some(check) = kills
                .next_open(now, own)
                .or_else(|| kills.next_open(now, |file| !is_held(file)))
            else {
                break;
            };
            self.run_file_check(&check, Some(&kills.open_files()), facts, caps)?;
        }
        Ok(())
    }
}

/// Adds the held results of `kills` whose proof is final to the journal.
pub(super) fn journal_settled(config: &ScheduleConfig, memo: &ControlMemo, kills: &ErrorKills) {
    let results = {
        let contradictions = memo.contradictions();
        kills.settled(Some(config.clock.now()), &contradictions.times)
    };
    write_journal(config, results);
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
    /// stays for that worker.
    pub(super) fn check_open_kills(
        &self,
        slot: usize,
        worker: &mut Worker<'_>,
    ) -> Result<(), ScheduleError> {
        worker.check_open_kills((self.facts, self.caps), |file| self.is_held(slot, file))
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
    /// Keeps only the proven killers of a first run. The kill stays when it has
    /// one.
    pub(super) fn settle_first_kill(&mut self, job: &Job, memo: &ControlMemo) -> FirstKill {
        if self.status != MutantStatus::Killed
            || self.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED)
        {
            return FirstKill::Kept;
        }
        let killers = self.killers();
        let claim = KillClaim::new(
            killers,
            match &self.kill {
                KillState::Observed(record) => record.clone(),
                _ => KillRecord::new(),
            },
        );
        let proof_of = |id| memo.error_kills.proof(id);
        if claim.prove_all(proof_of).is_some() {
            return FirstKill::Kept;
        }
        memo.error_kills.release(&job.id);
        self.dropped_tests.extend(claim.failed_tests(proof_of));
        self.dropped_tests.sort_unstable();
        self.dropped_tests.dedup();
        match claim.judge(proof_of) {
            MutantVerdict::Settled(verdict) => {
                self.set_killers(verdict.killers().clone());
                self.failure_kind = None;
                FirstKill::Kept
            }
            MutantVerdict::Unproven(UnprovenKill::Unchecked(claim)) => {
                self.set_killers(claim.killers().clone());
                FirstKill::Unproven
            }
            MutantVerdict::Unproven(UnprovenKill::Refuted) | MutantVerdict::NoTest => {
                self.flags = self.flags.without(AttemptFlags::KILL_MATRIX_COMPLETE);
                FirstKill::Void
            }
        }
    }

    /// Settles an `error` kill of a retry or confirmation attempt against the
    /// control runs of its phase before comparing it with the first run.
    pub(super) fn settle_retry_kill(
        &mut self,
        job: &Job,
        memo: &ControlMemo,
        keep_for_either_killer: bool,
    ) {
        if self.status != MutantStatus::Killed {
            return;
        }
        let killers = self.killers();
        let record = match &self.kill {
            KillState::Observed(record) => record.clone(),
            _ => return,
        };
        let claim = KillClaim::new(killers.clone(), record);
        let proof_of = |id| memo.error_kills.final_proof(id, None);
        if claim.prove_all(proof_of).is_some() {
            return;
        }
        let failed = claim.failed_tests(proof_of);
        let judged = claim.judge(proof_of);
        if keep_for_either_killer && matches!(judged, MutantVerdict::Unproven(_)) {
            return;
        }
        memo.error_kills.release(&job.id);
        self.dropped_tests.extend(failed.iter().cloned());
        self.dropped_tests.sort_unstable();
        self.dropped_tests.dedup();
        match judged {
            MutantVerdict::Settled(verdict) => {
                let remaining = verdict.killers().clone();
                if remaining != killers && self.failure_kind == Some(MutantFailureKind::Error) {
                    self.failure_kind = Some(MutantFailureKind::Assertion);
                }
                self.set_killers(remaining);
            }
            MutantVerdict::Unproven(UnprovenKill::Unchecked(_)) => {
                let mut unchecked = Attempt::unchecked_kill();
                unchecked.duration_ms = self.duration_ms;
                unchecked.dropped_tests = std::mem::take(&mut self.dropped_tests);
                *self = unchecked;
            }
            MutantVerdict::Unproven(UnprovenKill::Refuted) => {
                let mut refuted = Attempt::refuted_kill(
                    job,
                    super::findings::lost_kill_message(&failed),
                    std::mem::take(&mut self.dropped_tests),
                    true,
                );
                refuted.duration_ms = self.duration_ms;
                *self = refuted;
            }
            MutantVerdict::NoTest => {
                let mut no_test = Attempt::not_run(std::mem::take(&mut self.dropped_tests));
                no_test.duration_ms = self.duration_ms;
                *self = no_test;
            }
        }
    }
}

/// Gives each mutant and each edit whose kill has no proof its final status,
/// and returns the count of those with a kill that is no evidence.
///
/// A kill by a test that does not pass in its control run is `runtime_error`.
/// In an unreliable run, with the times of its `contradictions`, so is each
/// kill with no proof. In another run a kill with no control run is `pending`.
/// A result of an earlier run has no open kill, so it stays.
///
/// Each kill that is no evidence has one finding. An unreliable run has one
/// finding for all of them, which its caller adds.
pub(super) fn settle_error_kills(
    (plan, config): (&SchedulePlan, &ScheduleConfig),
    outcome: &mut ScheduleOutcome,
    memo: &ControlMemo,
    contradictions: Option<&[Instant]>,
) -> usize {
    let mut refuted: BTreeSet<String> = BTreeSet::new();
    for (id, result) in &mut outcome.results {
        if let Some(claim) = result.verdict.claim() {
            let verdict = claim
                .clone()
                .judge(|kill| memo.error_kills.final_proof(kill, contradictions));
            if !matches!(&verdict, MutantVerdict::Settled(kill) if kill.killers() == claim.killers())
            {
                outcome.cache_keys.remove(id);
                result.failure_kind = None;
            }
            if verdict.status() != MutantStatus::Killed {
                outcome.unretried.retain(|unretried| unretried != id);
            }
            result.verdict = verdict;
        }
        if result.verdict == MutantVerdict::Unproven(UnprovenKill::Refuted) {
            outcome.cache_keys.remove(id);
            refuted.insert(id.clone());
        }
    }
    for overlay in &plan.overlays {
        let Some(result) = outcome.overlay_results.get_mut(&overlay.key) else {
            continue;
        };
        if let Some(claim) = result.verdict.claim() {
            result.verdict = claim
                .clone()
                .judge(|kill| memo.overlay_kills.final_proof(kill, contradictions));
            if !matches!(result.verdict, MutantVerdict::Settled(_)) {
                result.cache_key = None;
            }
        }
        if result.verdict == MutantVerdict::Unproven(UnprovenKill::Refuted) {
            refuted.insert(overlay.mutant_id.clone());
        }
    }
    let times = contradictions.unwrap_or_default();
    for kills in [memo.error_kills.as_ref(), &memo.overlay_kills] {
        write_journal(config, kills.settled(None, times));
    }
    let mut reported = FxHashSet::default();
    outcome.findings.retain(|finding| {
        finding.code != UNPROVEN_KILL_CODE
            || finding
                .mutant_id
                .as_ref()
                .is_some_and(|id| refuted.contains(id) && reported.insert(id.clone()))
    });
    let missing = refuted.iter().filter(|id| !reported.contains(*id));
    outcome
        .findings
        .extend(missing.map(|id| refuted_finding(id)));
    refuted.len()
}

fn refuted_finding(id: &str) -> ScheduleFinding {
    ScheduleFinding {
        code: UNPROVEN_KILL_CODE,
        message: "a test killed the mutant, and it did not pass in a control run with no active mutant, so no run proves the kill".to_owned(),
        mutant_id: Some(id.to_owned()),
        stderr_tail: None,
    }
}
