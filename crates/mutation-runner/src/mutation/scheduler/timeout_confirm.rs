//! Retry phase and confirmation pass for unsettled first-pass timeouts whose
//! doubled-timeout retry ended in `survived` or an unconfirmed non-assertion
//! `error` kill (issue #6127).

use crate::mutation::scheduler::AttemptFlags;
use crate::mutation::scheduler::JobFlags;
use crate::mutation::scheduler::MutantOutcomeFlags;
use fallow_output::{MutantAttempt, MutantStatus};
use rustc_hash::FxHashMap;

use super::control::note_control_failures;
use super::reserve::PhaseDeadline;
use super::retry_set::{
    WideTime, retried_status, retry_order, retry_status, timeout_confirmation_status,
};
use super::stored::{FirstRun, FirstRuns, journal_retry, journal_timeout_confirmation};
use super::targets::{confirm_kill_evidence, confirmed_kill};
use super::{
    Attempt, DryRunFacts, Job, MutationProgress, PhaseRunner, ScheduleError, ScheduleOutcome,
    record, run_phase,
};

/// What a follow-up confirmation pass after a timeout retry is verifying.
pub(super) enum ConfirmKind {
    /// Unsettled first-pass `timeout` whose doubled-timeout retry returned
    /// `survived` on all covering tests. Runs confirmation tests (widened to
    /// whole files when available) with at least doubled timeout.
    TimeoutSurvivor,
    /// Unsettled first-pass `timeout` whose doubled-timeout retry returned a
    /// load-era `error` kill that passed its control check and needs a repeat
    /// under the mutant.
    TimeoutErrorKill {
        killed_by: Option<String>,
        killing_tests: Vec<String>,
        kill_matrix_complete: bool,
    },
}

/// Evidence from the first run and doubled-timeout retry of a mutant awaiting
/// its confirmation pass.
pub(super) struct PendingConfirm {
    pub(super) kind: ConfirmKind,
    pub(super) first_duration: Option<u64>,
    pub(super) retry_duration: Option<u64>,
    pub(super) attempts: Vec<MutantAttempt>,
}

pub(super) type PendingConfirms = FxHashMap<String, PendingConfirm>;

/// Collects unsettled timeout retries that need a confirmation pass instead of
/// finalizing immediately.
#[derive(Default)]
struct TimeoutConfirmQueue {
    jobs: Vec<Job>,
    pending: PendingConfirms,
}

impl TimeoutConfirmQueue {
    /// Queues `job` for confirmation when its first run was an unsettled
    /// timeout and its doubled-timeout retry returned `survived` (on all
    /// covering tests, with no dropped tests) or an unconfirmed `error` kill.
    /// Returns the intermediate status and duration to record in `outcome`
    /// before the confirmation pass runs, or `None` when no confirmation pass
    /// is needed.
    fn try_queue(
        &mut self,
        first_status: MutantStatus,
        first_duration: Option<u64>,
        job: &Job,
        attempt: &Attempt,
        attempts: Vec<MutantAttempt>,
    ) -> Option<(MutantStatus, Option<u64>)> {
        if first_status != MutantStatus::Timeout {
            return None;
        }
        let (kind, next_job, status) = if attempt.status == MutantStatus::Survived
            && !job.flags.contains(JobFlags::PARTIAL_STAGES)
            && attempt.dropped_tests.is_empty()
        {
            (
                ConfirmKind::TimeoutSurvivor,
                job.clone().for_timeout_confirmation(),
                MutantStatus::Survived,
            )
        } else if attempt.status == MutantStatus::Killed
            && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED)
        {
            (
                ConfirmKind::TimeoutErrorKill {
                    killed_by: attempt.killed_by.clone(),
                    killing_tests: attempt.killing_tests.clone(),
                    kill_matrix_complete: attempt
                        .flags
                        .contains(AttemptFlags::KILL_MATRIX_COMPLETE),
                },
                Job {
                    flags: job
                        .flags
                        .with(JobFlags::ERROR_KILL_RETRY)
                        .without(JobFlags::WATCHDOG_RETRY),
                    ..job.clone()
                },
                MutantStatus::Killed,
            )
        } else {
            return None;
        };
        self.pending.insert(
            job.id.clone(),
            PendingConfirm {
                kind,
                first_duration,
                retry_duration: attempt.duration_ms,
                attempts,
            },
        );
        self.jobs.push(next_job);
        Some((status, attempt.duration_ms))
    }

    /// Runs the queued confirmation jobs, if any.
    pub(super) fn run(
        self,
        runner: PhaseRunner<'_>,
        facts: &DryRunFacts,
        wide: &WideTime,
        outcome: &mut ScheduleOutcome,
    ) -> Result<(), ScheduleError> {
        confirm_timeout_retries(runner, facts, wide, self.jobs, self.pending, outcome)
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

fn first_runs_of(suspects: &[Job], outcome: &ScheduleOutcome) -> FirstRuns {
    suspects
        .iter()
        .filter_map(|job| {
            let first = outcome.results.get(&job.id)?;
            Some((
                job.id.clone(),
                FirstRun {
                    status: first.status,
                    duration_ms: first.duration_ms,
                    killed_by: first.killed_by.clone(),
                    killing_tests: first.killing_tests.clone(),
                    kill_matrix_complete: first
                        .flags
                        .contains(MutantOutcomeFlags::KILL_MATRIX_COMPLETE),
                },
            ))
        })
        .collect()
}

/// Runs each suspect of `retry_of` again in a new companion (section 10),
/// see `retry_set::retried_status`. Host load alone can make a test time out,
/// so a single timeout is not proof of detection. Unsettled timeouts whose
/// doubled-timeout retry returns `survived` (on all covering tests) or an
/// unconfirmed `error` kill run a follow-up confirmation pass instead of
/// finalizing immediately. The retry stays inside the time budget: a mutant
/// that gets no retry before the deadline keeps its first status and is listed
/// in [`ScheduleOutcome::unretried`].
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
            .is_some_and(|first| first.status == MutantStatus::Timeout)
    });
    let retry_files = phase_test_files(facts, &suspects);
    let firsts = first_runs_of(&suspects, outcome);
    let wide = WideTime::default();
    let finished = |job: &Job, attempt: &Attempt| {
        wide.add(job, attempt);
        journal_retry(runner.config, &firsts, job, attempt);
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
    for (job, attempt) in retries {
        if attempt.status == MutantStatus::Pending {
            outcome.unretried.push(job.id);
            continue;
        }
        let first = outcome.results.get(&job.id);
        let first_status = first.map_or(MutantStatus::Survived, |first| first.status);
        let first_duration = first.and_then(|first| first.duration_ms);
        let id = job.id.clone();
        let mut attempts = first_runs.remove(&id).unwrap_or_default();
        attempts.extend(attempt.records());
        let queued = confirm.try_queue(
            first_status,
            first_duration,
            &job,
            &attempt,
            attempts.clone(),
        );
        let (status, attempt, duration_ms, finalized) = if let Some((status, duration_ms)) = queued
        {
            (status, attempt, duration_ms, false)
        } else {
            let status = retry_status(first_status, &job, &attempt);
            let (status, attempt) = match first {
                Some(first) if first_status == MutantStatus::Killed => {
                    confirmed_kill(first, status, attempt)
                }
                _ => (status, attempt),
            };
            // A kill reports the run that killed the mutant. Each other status
            // keeps the first run, so a retry never shortens a timeout.
            let duration_ms = if status == MutantStatus::Killed {
                attempt.duration_ms
            } else {
                first_duration
            };
            (status, attempt, duration_ms, true)
        };
        record(
            workers,
            outcome,
            facts,
            runner.memo,
            job,
            Attempt {
                status,
                duration_ms,
                ..attempt
            },
        );
        // Keep `retried` false until a queued confirmation finishes, so a
        // budget-interrupted confirmation emits `unretried` without `retried`.
        if finalized && let Some(result) = outcome.results.get_mut(&id) {
            result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
            result.attempts = attempts;
        }
    }
    confirm.run(runner, facts, &wide, outcome)?;
    outcome.timings.retry_wide_worker = wide.total();
    Ok(())
}

impl Job {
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

/// Runs the confirmation pass for timeout retries that returned `survived` or
/// an unconfirmed `error` kill.
fn confirm_timeout_retries(
    runner: PhaseRunner<'_>,
    facts: &DryRunFacts,
    wide: &WideTime,
    confirmations: Vec<Job>,
    mut pending: PendingConfirms,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    if confirmations.is_empty() {
        return Ok(());
    }
    let confirm_files = phase_test_files(facts, &confirmations);
    let finished = |job: &Job, attempt: &Attempt| {
        wide.add(job, attempt);
        journal_timeout_confirmation(runner.config, &pending, job, attempt);
    };
    let (confirmed, workers) = run_phase(
        runner,
        &confirm_files,
        confirmations,
        PhaseDeadline::retries(runner.config),
        (Vec::new(), &finished, facts, None),
        |done, total| MutationProgress::Retries { done, total },
    )?;
    note_control_failures(outcome, facts, runner.memo);
    for (job, attempt) in confirmed {
        if attempt.status == MutantStatus::Pending {
            outcome.unretried.push(job.id);
            continue;
        }
        let Some(mut entry) = pending.remove(&job.id) else {
            continue;
        };
        let (status, attempt, duration_ms) = match entry.kind {
            ConfirmKind::TimeoutSurvivor => {
                let status = timeout_confirmation_status(&job, &attempt);
                let duration_ms = match status {
                    MutantStatus::Killed => attempt.duration_ms,
                    MutantStatus::Survived => entry.retry_duration.or(attempt.duration_ms),
                    _ => entry.first_duration,
                };
                (status, attempt, duration_ms)
            }
            ConfirmKind::TimeoutErrorKill {
                killed_by,
                killing_tests,
                kill_matrix_complete,
            } => {
                let status = retried_status(MutantStatus::Killed, attempt.status);
                let (status, attempt) = confirm_kill_evidence(
                    killed_by.as_deref(),
                    &killing_tests,
                    kill_matrix_complete,
                    status,
                    attempt,
                );
                let duration_ms = if status == MutantStatus::Killed {
                    attempt.duration_ms
                } else {
                    entry.first_duration
                };
                (status, attempt, duration_ms)
            }
        };
        let id = job.id.clone();
        entry.attempts.extend(attempt.records());
        record(
            workers,
            outcome,
            facts,
            runner.memo,
            job,
            Attempt {
                status,
                duration_ms,
                ..attempt
            },
        );
        if let Some(result) = outcome.results.get_mut(&id) {
            result.flags = result.flags.with(MutantOutcomeFlags::RETRIED);
            result.attempts = entry.attempts;
        }
    }
    Ok(())
}
