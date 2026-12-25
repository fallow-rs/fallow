//! Retry phase of the unsettled mutants, and the confirmation pass for two
//! results of a retry: a timeout that ends in `survived`, and a timeout or a
//! survivor that ends in an unconfirmed non-assertion `error` kill (issue #6127).

use crate::mutation::scheduler::JobFlags;
use crate::mutation::scheduler::MutantOutcomeFlags;
use fallow_output::{MutantAttempt, MutantStatus};
use rustc_hash::FxHashMap;

use super::control::{ControlMemo, note_control_failures};
use super::reserve::PhaseDeadline;
use super::retry_set::{WideTime, retry_order, whole_files};
use super::split::{estimate_ms_of, files_of};
use super::stored::journal_verdict;
use super::verdict::{ConfirmKind, FirstRun, PendingConfirm, RetryDecision};
use super::window::{TIMEOUT_BASE_MS, loop_budget_ms};
use super::{
    Attempt, Capabilities, DryRunFacts, Job, MutationProgress, PhaseRunner, ScheduleError,
    ScheduleOutcome, record, run_phase,
};

type PendingConfirms = FxHashMap<String, PendingConfirm>;

/// Collects unsettled timeout retries that need a confirmation pass instead of
/// finalizing immediately.
#[derive(Default)]
struct TimeoutConfirmQueue {
    jobs: Vec<Job>,
    pending: PendingConfirms,
}

impl TimeoutConfirmQueue {
    fn queue(&mut self, facts: &DryRunFacts, caps: Capabilities, job: &Job, entry: PendingConfirm) {
        let next = match &entry.kind {
            ConfirmKind::TimeoutSurvivor => job.clone().for_timeout_confirmation(),
            ConfirmKind::ErrorKill(_) => Job {
                flags: job
                    .flags
                    .with(JobFlags::ERROR_KILL_RETRY)
                    .without(JobFlags::WATCHDOG_RETRY),
                ..job.clone()
            },
            ConfirmKind::EitherKiller(killers) => job.clone().for_killers(facts, caps, killers),
        };
        self.pending.insert(job.id.clone(), entry);
        self.jobs.push(next);
    }

    /// Runs the queued confirmation jobs, and the confirmations that these
    /// jobs ask for.
    pub(super) fn run(
        mut self,
        runner: PhaseRunner<'_>,
        facts: &DryRunFacts,
        wide: &WideTime,
        outcome: &mut ScheduleOutcome,
    ) -> Result<(), ScheduleError> {
        while !self.jobs.is_empty() {
            self = confirm_retries(runner, facts, wide, self, outcome)?;
        }
        Ok(())
    }
}

/// Records an attempt that needs a confirmation. The recorded result stays when
/// the budget ends before the confirmation. A survivor of a timeout is a
/// result. An unconfirmed `error` kill is not, so the earlier result stays.
/// Two `error` kills by different tests are `flaky`, with both runs in the
/// report.
fn record_provisional(
    entry: &PendingConfirm,
    workers: usize,
    outcome: &mut ScheduleOutcome,
    (facts, memo): (&DryRunFacts, &ControlMemo),
    job: Job,
    attempt: Attempt,
) {
    let id = job.id.clone();
    match &entry.kind {
        ConfirmKind::TimeoutSurvivor => record(workers, outcome, facts, memo, job, attempt),
        ConfirmKind::ErrorKill(_) => {
            let earlier = outcome.results.get(&id).cloned();
            record(workers, outcome, facts, memo, job, attempt);
            if let Some(earlier) = earlier {
                outcome.results.insert(id.clone(), earlier);
                outcome.cache_keys.remove(&id);
            }
        }
        ConfirmKind::EitherKiller(_) => {
            let flaky = Attempt {
                status: MutantStatus::Flaky,
                duration_ms: entry.first_duration,
                ..attempt
            };
            record(workers, outcome, facts, memo, job, flaky);
            if let Some(result) = outcome.results.get_mut(&id) {
                result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
                result.attempts.clone_from(&entry.attempts);
            }
        }
    }
}

fn phase_test_files(facts: &DryRunFacts, jobs: &[Job]) -> Vec<String> {
    let mut files: Vec<String> = jobs
        .iter()
        .flat_map(|job| &job.tests)
        .filter_map(|test| facts.passing.get(test).map(|(file, _)| file.clone()))
        .collect();
    files.sort();
    files.dedup();
    files
}

fn first_runs_of(suspects: &[Job], outcome: &ScheduleOutcome) -> FxHashMap<String, FirstRun> {
    suspects
        .iter()
        .filter_map(|job| {
            let first = outcome.results.get(&job.id)?;
            let (status, killers) = first.verdict.observed_run();
            Some((
                job.id.clone(),
                FirstRun {
                    status,
                    duration_ms: first.duration_ms,
                    kill: killers.clone(),
                },
            ))
        })
        .collect()
}

/// Runs each suspect of `retry_of` again in a new companion (section 10),
/// see `retry_set::retried_status`. Host load alone can make a test time out,
/// so a single timeout is not proof of detection. Unsettled timeouts whose
/// doubled-timeout retry returns `survived` (on all covering tests) run a
/// follow-up confirmation pass instead of finalizing immediately. So does a
/// retry that turns a timeout or a survivor into an unconfirmed `error` kill.
/// The retry stays inside the time budget: a mutant that gets no retry before
/// the deadline keeps its first status and is listed
/// in [`ScheduleOutcome::unretried`]. A survivor of a shared process has no
/// first status to keep, so it stays `pending`.
pub(super) fn retry_suspects(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    mut suspects: Vec<Job>,
    mut first_runs: FxHashMap<String, Vec<MutantAttempt>>,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    retry_order(&mut suspects, runner.config.deadline.is_some(), |job| {
        outcome
            .results
            .get(&job.id)
            .is_some_and(|first| first.status() == MutantStatus::Timeout)
    });
    let retry_files = phase_test_files(facts, &suspects);
    let firsts = first_runs_of(&suspects, outcome);
    let wide = WideTime::default();
    let finished = |job: &Job, attempt: &Attempt| {
        wide.add(job, attempt);
        if runner.config.journal.is_some()
            && let Some(first) = firsts.get(&job.id)
            && let RetryDecision::Final(verdict) = first.retry(job, attempt)
            && !runner.holds_kill(
                matches!(first.status, MutantStatus::Survived | MutantStatus::Pending),
                job,
                attempt,
            )
        {
            journal_verdict((runner.config, runner.memo), job, attempt, verdict);
        }
    };
    let (retries, workers) = run_phase(
        runner,
        &retry_files,
        suspects,
        PhaseDeadline::retries(runner.config),
        (Vec::new(), &finished, facts, None),
        |done, total| MutationProgress::Retries { done, total },
    )?;
    note_control_failures(outcome, facts, runner.memo);
    let mut confirm = TimeoutConfirmQueue::default();
    for (job, mut attempt) in retries {
        let keep_for_either_killer = firsts.get(&job.id).is_some_and(|first| {
            first.status == MutantStatus::Killed
                && first.kill.other_error_killer(&job, &attempt).is_some()
        });
        attempt.settle_retry_kill(&job, runner.memo, keep_for_either_killer);
        if attempt.status == MutantStatus::Pending
            && !attempt.is_not_run()
            && attempt.kill != super::kill::KillState::Unchecked
        {
            if !job.flags.contains(JobFlags::CONFIRMS_SHARED_PASS) {
                outcome.unretried.push(job.id);
            }
            continue;
        }
        let Some(first) = firsts.get(&job.id) else {
            continue;
        };
        outcome.lost_coverage.note_run(&job, &attempt);
        let id = job.id.clone();
        let mut attempts = first_runs.remove(&id).unwrap_or_default();
        attempts.extend(attempt.records());
        if attempt.kill == super::kill::KillState::Unchecked {
            record(workers, outcome, facts, runner.memo, job, attempt);
            if let Some(result) = outcome.results.get_mut(&id) {
                result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
                result.attempts = attempts;
            }
            continue;
        }
        let verdict = match first.retry(&job, &attempt) {
            RetryDecision::Confirm(kind) => {
                let memo = (facts, runner.memo);
                let entry = PendingConfirm {
                    kind,
                    first_duration: first.duration_ms,
                    retry_duration: attempt.duration_ms,
                    attempts,
                };
                record_provisional(&entry, workers, outcome, memo, job.clone(), attempt);
                confirm.queue(facts, runner.caps, &job, entry);
                continue;
            }
            RetryDecision::Final(verdict) => verdict,
        };
        record(
            workers,
            outcome,
            facts,
            runner.memo,
            job,
            verdict.apply(attempt),
        );
        if let Some(result) = outcome.results.get_mut(&id) {
            result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
            result.attempts = attempts;
        }
    }
    confirm.run(runner, facts, &wide, outcome)?;
    outcome.timings.retry_wide_worker = wide.total();
    Ok(())
}

impl Job {
    /// Builds the run that decides between two tests that each ended one run in
    /// an `error` kill. A test can need an earlier test of its file, so the run
    /// has each test of these files up to the last killer. A runner without a
    /// test filter runs the whole files. The second killer had no control run
    /// yet, so the job is no [`JobFlags::ERROR_KILL_RETRY`], and each new
    /// `error` kill gets a control run.
    fn for_killers(self, facts: &DryRunFacts, caps: Capabilities, killers: &[String; 2]) -> Self {
        let tests = if caps.test_filter {
            facts.through_killers(killers)
        } else {
            whole_files(facts, &killers.iter().cloned().collect())
                .into_iter()
                .collect()
        };
        let estimate_ms = estimate_ms_of(facts, &tests);
        let timeout_ms = self.timeout_ms.max(estimate_ms + TIMEOUT_BASE_MS);
        Self {
            test_files: files_of(facts, &tests),
            tests,
            timeout_ms,
            loop_budget_ms: self.loop_budget_ms.max(loop_budget_ms(timeout_ms)),
            estimate_ms,
            confirmation: None,
            first_tests: Vec::new(),
            flags: self
                .flags
                .with(JobFlags::CONTROLS_ERROR_KILL)
                .without(JobFlags::ERROR_KILL_RETRY)
                .without(JobFlags::WATCHDOG_RETRY),
            ..self
        }
    }

    /// Builds the confirmation job after an unsettled `timeout` whose
    /// doubled-timeout retry returned `survived`. When the job has whole-file
    /// confirmation tests, widens to them and keeps the timeout and loop
    /// budget at least doubled (and at least as wide as the succeeded retry).
    fn for_timeout_confirmation(self) -> Self {
        let widened = self.confirmation.is_some();
        let prev_timeout = self.timeout_ms;
        let prev_loop_budget = self.loop_budget_ms;
        let mut confirm = self.for_confirmation();
        confirm.flags = confirm.flags.without(JobFlags::WATCHDOG_RETRY);
        if widened {
            let doubled_confirm = confirm.timeout_ms.saturating_mul(2);
            confirm.timeout_ms = doubled_confirm.max(prev_timeout);
            confirm.loop_budget_ms = confirm
                .loop_budget_ms
                .saturating_mul(2)
                .max(prev_loop_budget);
            if let Some((base_timeout, base_setup)) = confirm.load_widened_from {
                confirm.load_widened_from = Some((base_timeout.max(doubled_confirm), base_setup));
            }
        }
        confirm
    }
}

/// Runs one confirmation pass, and gives the mutants that need one more.
fn confirm_retries(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    wide: &WideTime,
    TimeoutConfirmQueue { jobs, mut pending }: TimeoutConfirmQueue,
    outcome: &mut ScheduleOutcome,
) -> Result<TimeoutConfirmQueue, ScheduleError> {
    let confirm_files = phase_test_files(facts, &jobs);
    let finished = |job: &Job, attempt: &Attempt| {
        wide.add(job, attempt);
        if runner.config.journal.is_some()
            && let Some(entry) = pending.get(&job.id)
            && let RetryDecision::Final(verdict) = entry.confirm(job, attempt)
            && !runner.holds_kill(
                entry
                    .attempts
                    .iter()
                    .any(|earlier| earlier.status == MutantStatus::Survived),
                job,
                attempt,
            )
        {
            journal_verdict((runner.config, runner.memo), job, attempt, verdict);
        }
    };
    let (confirmed, workers) = run_phase(
        runner,
        &confirm_files,
        jobs,
        PhaseDeadline::retries(runner.config),
        (Vec::new(), &finished, facts, None),
        |done, total| MutationProgress::Retries { done, total },
    )?;
    note_control_failures(outcome, facts, runner.memo);
    let mut next = TimeoutConfirmQueue::default();
    for (job, mut attempt) in confirmed {
        attempt.settle_retry_kill(&job, runner.memo, false);
        if attempt.status == MutantStatus::Pending
            && !attempt.is_not_run()
            && attempt.kill != super::kill::KillState::Unchecked
        {
            if has_result(outcome, &job.id) {
                outcome.unretried.push(job.id);
            }
            continue;
        }
        let Some(mut entry) = pending.remove(&job.id) else {
            continue;
        };
        outcome.lost_coverage.note_run(&job, &attempt);
        if attempt.kill == super::kill::KillState::Unchecked {
            let id = job.id.clone();
            entry.attempts.extend(attempt.records());
            record(workers, outcome, facts, runner.memo, job, attempt);
            if let Some(result) = outcome.results.get_mut(&id) {
                result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
                result.attempts = entry.attempts;
            }
            continue;
        }
        let decision = entry.confirm(&job, &attempt);
        let id = job.id.clone();
        entry.attempts.extend(attempt.records());
        let verdict = match decision {
            RetryDecision::Confirm(kind) => {
                let memo = (facts, runner.memo);
                let entry = PendingConfirm { kind, ..entry };
                record_provisional(&entry, workers, outcome, memo, job.clone(), attempt);
                next.queue(facts, runner.caps, &job, entry);
                continue;
            }
            RetryDecision::Final(verdict) => verdict,
        };
        // The run of the two killers is no list of the covering tests.
        let covering_tests = match entry.kind {
            ConfirmKind::EitherKiller(_) => outcome.results.remove(&id),
            ConfirmKind::TimeoutSurvivor | ConfirmKind::ErrorKill(_) => None,
        }
        .map(|provisional| provisional.covering_tests);
        record(
            workers,
            outcome,
            facts,
            runner.memo,
            job,
            verdict.apply(attempt),
        );
        if let Some(result) = outcome.results.get_mut(&id) {
            result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
            result.attempts = entry.attempts;
            if let Some(covering_tests) = covering_tests {
                result.covering_tests = covering_tests;
            }
        }
    }
    Ok(next)
}

/// False for the survivor of a shared process: its first run decides nothing,
/// so it stays `pending` and is not an unretried result.
fn has_result(outcome: &ScheduleOutcome, id: &str) -> bool {
    outcome
        .results
        .get(id)
        .is_some_and(|result| result.verdict.observed_run().0 != MutantStatus::Pending)
}
