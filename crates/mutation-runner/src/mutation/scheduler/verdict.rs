//! Pure retry decisions shared by the report and the streaming journal.

use std::collections::BTreeSet;

use fallow_output::{MutantAttempt, MutantFailureKind, MutantStatus};

use super::kill::{KillState, Killers};
use super::retry_set::{retried_status, retry_status, timeout_confirmation_status};
use super::{Attempt, AttemptFlags, Job, JobFlags};

/// What a follow-up confirmation pass after a timeout retry is verifying.
pub(super) enum ConfirmKind {
    /// Unsettled first-pass `timeout` whose doubled-timeout retry returned
    /// `survived` on all covering tests. Runs confirmation tests (widened to
    /// whole files when available) with at least doubled timeout.
    TimeoutSurvivor,
    /// Retry that returned a load-era `error` kill after a first run that did
    /// not kill the mutant. The kill passed its control check and needs a
    /// repeat under the mutant.
    ErrorKill(Killers),
    /// Two runs that each ended in an `error` kill, but by different tests.
    /// One more run of only these two tests decides: a kill by one of them
    /// repeats an earlier kill (#7301).
    EitherKiller([String; 2]),
}

/// Evidence from the first run and doubled-timeout retry of a mutant awaiting
/// its confirmation pass.
pub(super) struct PendingConfirm {
    pub(super) kind: ConfirmKind,
    pub(super) first_duration: Option<u64>,
    pub(super) retry_duration: Option<u64>,
    pub(super) attempts: Vec<MutantAttempt>,
}

/// Evidence that must survive until the retry returns.
pub(super) struct FirstRun {
    pub(super) status: MutantStatus,
    pub(super) duration_ms: Option<u64>,
    pub(super) kill: Killers,
}

pub(super) enum RetryDecision {
    Confirm(ConfirmKind),
    Final(Verdict),
}

/// The fields that a retry can change relative to the last attempt.
#[derive(Clone, Copy)]
pub(super) struct Verdict {
    pub(super) status: MutantStatus,
    pub(super) duration_ms: Option<u64>,
    pub(super) kill_matrix_complete: bool,
}

impl FirstRun {
    pub(super) fn retry(&self, job: &Job, attempt: &Attempt) -> RetryDecision {
        if let Some(status) = status_without_test(self.status, attempt) {
            return RetryDecision::Final(Verdict::new(status, self.duration_ms, attempt));
        }
        if job.flags.contains(JobFlags::REPLACES_VOID_KILL) {
            return replaced_kill(attempt);
        }
        if self.status == MutantStatus::Timeout
            && attempt.status == MutantStatus::Survived
            && !job.flags.contains(JobFlags::PARTIAL_STAGES)
            && attempt.dropped_tests.is_empty()
        {
            return RetryDecision::Confirm(ConfirmKind::TimeoutSurvivor);
        }
        let status = retry_status(self.status, job, attempt);
        if self.status != MutantStatus::Killed
            && let Some(kind) = unconfirmed_kill(status, attempt)
        {
            return RetryDecision::Confirm(kind);
        }
        if self.status == MutantStatus::Killed {
            return self.kill.confirm(status, self.duration_ms, job, attempt);
        }
        RetryDecision::Final(Verdict::new(status, self.duration_ms, attempt))
    }
}

/// The final status after a run with no covering test left. `earlier` is the
/// status that the runs before it observed. A survivor ran each test, so it
/// stays. A kill by a test that does not pass any more is no evidence. `None`
/// for a run with a test.
fn status_without_test(earlier: MutantStatus, attempt: &Attempt) -> Option<MutantStatus> {
    (attempt.kill == KillState::NoTest).then_some(match earlier {
        MutantStatus::Killed => MutantStatus::RuntimeError,
        MutantStatus::Survived => MutantStatus::Survived,
        _ => attempt.status,
    })
}

/// The decision of the retry of a kill that is no evidence. A timeout needs a
/// repeat, and this one has none.
fn replaced_kill(attempt: &Attempt) -> RetryDecision {
    if let Some(kind) = unconfirmed_kill(attempt.status, attempt) {
        return RetryDecision::Confirm(kind);
    }
    let status = match attempt.status {
        MutantStatus::Timeout if !attempt.flags.contains(AttemptFlags::SETTLED) => {
            MutantStatus::Flaky
        }
        status => status,
    };
    RetryDecision::Final(Verdict::new(status, attempt.duration_ms, attempt))
}

/// The confirmation that `attempt` needs when `status` counts its load-era
/// `error` kill as a detection.
fn unconfirmed_kill(status: MutantStatus, attempt: &Attempt) -> Option<ConfirmKind> {
    (status == MutantStatus::Killed && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED))
        .then(|| ConfirmKind::ErrorKill(attempt.killers()))
}

/// True when `job` repeats an `error` kill outside the target mode.
fn is_error_repeat(job: &Job) -> bool {
    job.flags.contains(JobFlags::ERROR_KILL_RETRY) && job.targets.is_empty()
}

/// True when the repeat of an `error` kill is a kill by an assertion failure.
fn is_assertion_repeat(job: &Job, attempt: &Attempt) -> bool {
    is_error_repeat(job) && attempt.failure_kind == Some(MutantFailureKind::Assertion)
}

/// True when `attempt` is a kill by one of `killers`, or by an assertion
/// failure.
fn repeats_one_of(killers: &[String; 2], attempt: &Attempt) -> bool {
    attempt.failure_kind == Some(MutantFailureKind::Assertion)
        || attempt
            .killed_by
            .as_ref()
            .is_some_and(|killer| killers.contains(killer))
}

impl PendingConfirm {
    /// A timeout survivor can get a new `error` kill here, and that kill needs
    /// one more confirmation. So does an `error` kill that repeats by another
    /// test. The run of the two killers is final.
    pub(super) fn confirm(&self, job: &Job, attempt: &Attempt) -> RetryDecision {
        let earlier = match self.kind {
            ConfirmKind::TimeoutSurvivor => MutantStatus::Survived,
            ConfirmKind::ErrorKill(_) | ConfirmKind::EitherKiller(_) => MutantStatus::Killed,
        };
        if let Some(status) = status_without_test(earlier, attempt) {
            return RetryDecision::Final(Verdict::new(status, self.first_duration, attempt));
        }
        let verdict = match &self.kind {
            ConfirmKind::TimeoutSurvivor => {
                let status = timeout_confirmation_status(job, attempt);
                if let Some(kind) = unconfirmed_kill(status, attempt) {
                    return RetryDecision::Confirm(kind);
                }
                let duration = if status == MutantStatus::Survived {
                    self.retry_duration.or(attempt.duration_ms)
                } else {
                    self.first_duration
                };
                Verdict::new(status, duration, attempt)
            }
            ConfirmKind::ErrorKill(kill) => {
                let status = retried_status(MutantStatus::Killed, attempt.status);
                return kill.confirm(status, self.first_duration, job, attempt);
            }
            ConfirmKind::EitherKiller(killers) => {
                let status = match attempt.status {
                    MutantStatus::Killed if repeats_one_of(killers, attempt) => {
                        MutantStatus::Killed
                    }
                    MutantStatus::RuntimeError => MutantStatus::RuntimeError,
                    _ => MutantStatus::Flaky,
                };
                Verdict::new(status, self.first_duration, attempt)
            }
        };
        RetryDecision::Final(verdict)
    }
}

impl Killers {
    /// A target kill or an error kill needs the same killers in both runs. An
    /// assertion failure of another test also confirms an error kill, because
    /// an assertion kill needs no repeat (#7301).
    fn confirm(
        &self,
        status: MutantStatus,
        earlier_ms: Option<u64>,
        job: &Job,
        attempt: &Attempt,
    ) -> RetryDecision {
        let same_killers = self.matches(attempt);
        if status == MutantStatus::Killed
            && let Some(killers) = self.other_error_killer(job, attempt)
        {
            return RetryDecision::Confirm(ConfirmKind::EitherKiller(killers));
        }
        let status = if status == MutantStatus::Killed
            && !same_killers
            && !is_assertion_repeat(job, attempt)
        {
            MutantStatus::Flaky
        } else {
            status
        };
        let mut verdict = Verdict::new(status, earlier_ms, attempt);
        verdict.kill_matrix_complete &=
            self.is_matrix_complete && same_killers && status == MutantStatus::Killed;
        RetryDecision::Final(verdict)
    }

    /// The first killer of each run, when a run that stops at the first
    /// failure repeats an `error` kill by the error of another test. A matrix
    /// or target run compares its killer sets instead.
    pub(super) fn other_error_killer(&self, job: &Job, retry: &Attempt) -> Option<[String; 2]> {
        let first_failure_only = self.killing_tests.is_empty() && retry.killing_tests.is_empty();
        if !first_failure_only
            || !is_error_repeat(job)
            || retry.failure_kind != Some(MutantFailureKind::Error)
        {
            return None;
        }
        let killers = [self.killed_by.clone()?, retry.killed_by.clone()?];
        (killers[0] != killers[1]).then_some(killers)
    }

    /// Matrix and target runs compare sets. Bail runs name only the first killer.
    fn matches(&self, retry: &Attempt) -> bool {
        if self.killing_tests.is_empty() && retry.killing_tests.is_empty() {
            return self.killed_by == retry.killed_by;
        }
        let first: BTreeSet<_> = self.killing_tests.iter().collect();
        first == retry.killing_tests.iter().collect()
    }
}

impl Verdict {
    fn new(status: MutantStatus, earlier_ms: Option<u64>, attempt: &Attempt) -> Self {
        Self {
            status,
            duration_ms: if status == MutantStatus::Killed {
                attempt.duration_ms
            } else {
                earlier_ms
            },
            kill_matrix_complete: attempt.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
        }
    }

    pub(super) fn apply(self, attempt: Attempt) -> Attempt {
        Attempt {
            status: self.status,
            duration_ms: self.duration_ms,
            flags: attempt.flags.with_value(
                AttemptFlags::KILL_MATRIX_COMPLETE,
                self.kill_matrix_complete,
            ),
            ..attempt
        }
    }
}
