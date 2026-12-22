//! Pure retry decisions shared by the report and the streaming journal.

use std::collections::BTreeSet;

use fallow_output::{MutantAttempt, MutantStatus};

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
    ErrorKill(KillEvidence),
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
    pub(super) kill: KillEvidence,
}

pub(super) struct KillEvidence {
    pub(super) killed_by: Option<String>,
    pub(super) killing_tests: Vec<String>,
    pub(super) kill_matrix_complete: bool,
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
        let verdict = if self.status == MutantStatus::Killed {
            self.kill.confirm(status, self.duration_ms, attempt)
        } else {
            Verdict::new(status, self.duration_ms, attempt)
        };
        RetryDecision::Final(verdict)
    }
}

/// The confirmation that `attempt` needs when `status` counts its load-era
/// `error` kill as a detection.
fn unconfirmed_kill(status: MutantStatus, attempt: &Attempt) -> Option<ConfirmKind> {
    (status == MutantStatus::Killed && attempt.flags.contains(AttemptFlags::ERROR_KILL_UNCONFIRMED))
        .then(|| {
            ConfirmKind::ErrorKill(KillEvidence {
                killed_by: attempt.killed_by.clone(),
                killing_tests: attempt.killing_tests.clone(),
                kill_matrix_complete: attempt.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
            })
        })
}

impl PendingConfirm {
    /// A timeout survivor can get a new `error` kill here, and that kill needs
    /// one more confirmation. The confirmation of an `error` kill is final.
    pub(super) fn confirm(&self, job: &Job, attempt: &Attempt) -> RetryDecision {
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
                kill.confirm(status, self.first_duration, attempt)
            }
        };
        RetryDecision::Final(verdict)
    }
}

impl KillEvidence {
    /// A target kill or an error kill needs the same killers in both runs.
    fn confirm(&self, status: MutantStatus, earlier_ms: Option<u64>, attempt: &Attempt) -> Verdict {
        let status = if status == MutantStatus::Killed && !self.matches(attempt) {
            MutantStatus::Flaky
        } else {
            status
        };
        let mut verdict = Verdict::new(status, earlier_ms, attempt);
        verdict.kill_matrix_complete &= self.kill_matrix_complete && status == MutantStatus::Killed;
        verdict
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
