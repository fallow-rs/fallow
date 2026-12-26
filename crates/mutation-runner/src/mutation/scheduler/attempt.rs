//! The constructors of an [`Attempt`].

use fallow_output::{MutantFailureKind, MutantStatus, MutantTimeoutCause, UNPROVEN_KILL_CODE};

use super::super::protocol::RunResult;
use super::classification::matrix_evidence;
use super::kill::{KillState, Killers, MutantVerdict};
use super::window::{round_ms, settles_loop_timeout};
use super::{Attempt, AttemptFlags, Job, ScheduleFinding};

impl Attempt {
    pub(super) fn record_dropped_tests(&mut self, tests: Vec<String>) {
        if !tests.is_empty() {
            self.flags = self.flags.without(AttemptFlags::KILL_MATRIX_COMPLETE);
        }
        self.dropped_tests = tests;
    }

    /// The failing tests of the attempt.
    pub(super) fn killers(&self) -> Killers {
        Killers {
            killed_by: self.killed_by.clone(),
            killing_tests: self.killing_tests.clone(),
            is_matrix_complete: self.flags.contains(AttemptFlags::KILL_MATRIX_COMPLETE),
        }
    }

    /// The verdict of the attempt, before the control runs decide about a kill.
    pub(super) fn verdict(&self) -> MutantVerdict {
        MutantVerdict::observed(self.status, self.killers(), self.kill.clone())
    }

    pub(super) fn set_killers(&mut self, killers: Killers) {
        self.killed_by = killers.killed_by;
        self.killing_tests = killers.killing_tests;
        self.flags = self.flags.with_value(
            AttemptFlags::KILL_MATRIX_COMPLETE,
            killers.is_matrix_complete,
        );
    }

    pub(super) fn runtime_error(job: &Job, message: String, stderr_tail: Option<String>) -> Self {
        Self {
            status: MutantStatus::RuntimeError,
            killed_by: None,
            killing_tests: Vec::new(),
            kill: KillState::NONE,
            flags: AttemptFlags::empty(),
            duration_ms: None,
            max_run_duration_ms: None,
            failure_kind: None,
            finding: Some(Box::new(ScheduleFinding {
                code: "runtime-error",
                message,
                mutant_id: Some(job.id.clone()),
                stderr_tail,
            })),
            dropped_tests: Vec::new(),
            host_retry: None,
            timeout_cause: None,
            capped: None,
        }
    }

    /// A kill whose control run did not pass. `is_settled` is false when a new
    /// companion can give another result.
    pub(super) fn refuted_kill(
        job: &Job,
        message: String,
        dropped_tests: Vec<String>,
        is_settled: bool,
    ) -> Self {
        let mut attempt = Self::runtime_error(job, message, None);
        if let Some(finding) = &mut attempt.finding {
            finding.code = UNPROVEN_KILL_CODE;
        }
        attempt.kill = KillState::Refuted;
        attempt.dropped_tests = dropped_tests;
        attempt.flags = attempt.flags.with_value(AttemptFlags::SETTLED, is_settled);
        attempt
    }

    /// A kill that the time budget leaves without a control run.
    pub(super) fn unchecked_kill() -> Self {
        let mut attempt = Self::decided(MutantStatus::Pending, None, None);
        attempt.kill = KillState::Unchecked;
        attempt
    }

    /// No covering test passed in this companion, and not each of them failed
    /// in a control run. The mutant did not run.
    pub(super) fn not_run(dropped_tests: Vec<String>) -> Self {
        Self {
            kill: KillState::NoTest,
            dropped_tests,
            ..Self::decided(MutantStatus::Pending, None, None)
        }
    }

    pub(super) const fn is_not_run(&self) -> bool {
        matches!(
            (self.status, &self.kill),
            (MutantStatus::Pending, KillState::NoTest)
        )
    }

    /// Each covering test failed in a control run, so no test covers the
    /// mutant. The same rule as a self-check drop: `no_coverage`, no retry.
    #[cfg(test)]
    pub(super) const fn uncovered(dropped_tests: Vec<String>) -> Self {
        Self {
            status: MutantStatus::NoCoverage,
            killed_by: None,
            killing_tests: Vec::new(),
            kill: KillState::NoTest,
            flags: AttemptFlags::SETTLED,
            duration_ms: None,
            max_run_duration_ms: None,
            failure_kind: None,
            finding: None,
            dropped_tests,
            host_retry: None,
            timeout_cause: None,
            capped: None,
        }
    }

    pub(super) const fn decided(
        status: MutantStatus,
        killed_by: Option<String>,
        duration_ms: Option<u64>,
    ) -> Self {
        let (failure_kind, timeout_cause) = match status {
            MutantStatus::Timeout => (
                Some(MutantFailureKind::Timeout),
                Some(MutantTimeoutCause::Clock),
            ),
            _ => (None, None),
        };
        Self {
            status,
            killed_by,
            killing_tests: Vec::new(),
            kill: KillState::NONE,
            flags: AttemptFlags::empty(),
            duration_ms,
            max_run_duration_ms: None,
            failure_kind,
            finding: None,
            dropped_tests: Vec::new(),
            host_retry: None,
            timeout_cause,
            capped: None,
        }
    }

    /// True for a survivor whose tests passed in a process that does not
    /// isolate the test files. Only a retry with each file alone proves it.
    pub(super) fn is_unproven_survivor(&self) -> bool {
        self.status == MutantStatus::Survived && self.flags.contains(AttemptFlags::SHARED_PASS)
    }

    /// The control for these results must use the exact test set of the attempt.
    pub(super) fn needs_exact_control(&self, job: &Job) -> bool {
        (job.flags
            .contains(crate::mutation::scheduler::JobFlags::WATCHDOG_RETRY)
            && self.flags.contains(AttemptFlags::NO_RESULT))
            || self.failure_kind == Some(MutantFailureKind::Crash)
    }

    pub(super) fn records(&self) -> impl Iterator<Item = fallow_output::MutantAttempt> {
        self.host_retry
            .as_deref()
            .cloned()
            .into_iter()
            .chain(std::iter::once(super::attempt_record(self)))
    }

    /// The isolated retry only ran the original request. A wider confirmation
    /// set would need a separate run before the survivor can enter the cache.
    pub(super) fn can_store(&self, job: &Job) -> bool {
        self.failure_kind != Some(MutantFailureKind::Crash)
            && !(self.status == MutantStatus::Survived
                && self.host_retry.is_some()
                && job.confirmation.is_some())
    }

    /// The longest single-execution duration of this attempt, falling back to
    /// `duration_ms` when the request ran once.
    pub(super) fn single_run_duration_ms(&self) -> Option<u64> {
        self.max_run_duration_ms.or(self.duration_ms)
    }

    /// Add timing and matrix evidence from the companion to the decision.
    pub(super) fn of_run(
        job: &Job,
        tests: &[String],
        result: &RunResult,
        mut decided: Self,
        bail: bool,
    ) -> Self {
        decided.duration_ms = round_ms(result.duration_ms);
        decided.max_run_duration_ms = result.max_worker_run_ms().and_then(|ms| round_ms(Some(ms)));
        let (killing_tests, kill_matrix_complete) = if bail {
            (Vec::new(), false)
        } else {
            matrix_evidence(tests, result)
        };
        Self {
            killing_tests,
            // A job narrowed by `--mutant-time-cap` leaves later covering
            // tests unrun, so results for its subset never complete the kill
            // matrix (#6147).
            flags: decided
                .flags
                .with_value(
                    AttemptFlags::KILL_MATRIX_COMPLETE,
                    kill_matrix_complete
                        && !job
                            .flags
                            .contains(crate::mutation::scheduler::JobFlags::PARTIAL_STAGES),
                )
                .with_value(
                    AttemptFlags::ISOLATED_AFTER_PASS,
                    result.isolated_after_pass
                        || decided.status == MutantStatus::Killed
                            && job.flags.contains(
                                crate::mutation::scheduler::JobFlags::CONFIRMS_SHARED_PASS,
                            ),
                )
                .with_value(
                    AttemptFlags::SHARED_PASS,
                    decided.status == MutantStatus::Survived && result.shared_process,
                )
                .with_value(
                    AttemptFlags::SETTLED,
                    decided.flags.contains(AttemptFlags::SETTLED)
                        || decided.status == MutantStatus::Timeout
                            && result.loop_timeout
                            && job
                                .flags
                                .contains(crate::mutation::scheduler::JobFlags::LOOP_SETTLES)
                            && settles_loop_timeout(job.loop_budget_ms),
                ),
            // A runtime with no thread CPU clock checks the loop budget on
            // the wall clock and sends no `loop_timeout`.
            timeout_cause: decided.timeout_cause.map(|cause| {
                if result.loop_timeout {
                    MutantTimeoutCause::LoopCheck
                } else {
                    cause
                }
            }),
            ..decided
        }
    }
}
