//! The constructors of an [`Attempt`].

use fallow_output::{MutantFailureKind, MutantStatus, MutantTimeoutCause};

use super::super::protocol::RunResult;
use super::classification::{kill_kind, matrix_evidence};
use super::window::{round_ms, settles_loop_timeout};
use super::{Attempt, Job, ScheduleIssue};

impl Attempt {
    pub(super) fn runtime_error(job: &Job, message: String, stderr_tail: Option<String>) -> Self {
        Self {
            status: MutantStatus::RuntimeError,
            killed_by: None,
            killing_tests: Vec::new(),
            kill_matrix_complete: false,
            duration_ms: None,
            failure_kind: None,
            issue: Some(ScheduleIssue {
                code: "runtime-error",
                message,
                mutant_id: Some(job.id.clone()),
                stderr_tail,
            }),
            dropped_tests: Vec::new(),
            settled: false,
            no_result: false,
            timeout_cause: None,
            error_kill_unconfirmed: false,
            synthetic_survivor: false,
            capped: None,
            unchecked_tests: false,
            isolated_after_pass: false,
        }
    }

    /// Each covering test failed in a control run, so no test covers the
    /// mutant. The same rule as a self-check drop: `no_coverage`, no retry.
    pub(super) const fn uncovered(dropped_tests: Vec<String>) -> Self {
        Self {
            status: MutantStatus::NoCoverage,
            killed_by: None,
            killing_tests: Vec::new(),
            kill_matrix_complete: false,
            duration_ms: None,
            failure_kind: None,
            issue: None,
            dropped_tests,
            settled: true,
            no_result: false,
            timeout_cause: None,
            error_kill_unconfirmed: false,
            synthetic_survivor: false,
            capped: None,
            unchecked_tests: false,
            isolated_after_pass: false,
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
            kill_matrix_complete: false,
            duration_ms,
            failure_kind,
            issue: None,
            dropped_tests: Vec::new(),
            settled: false,
            no_result: false,
            timeout_cause,
            error_kill_unconfirmed: false,
            synthetic_survivor: false,
            capped: None,
            unchecked_tests: false,
            isolated_after_pass: false,
        }
    }

    /// The attempt of a run of `tests` that the companion classified as
    /// `status` with `killed_by`. Without `bail`, the attempt keeps each
    /// killing test. A loop timeout of a short job is settled.
    pub(super) fn of_run(
        job: &Job,
        tests: &[String],
        result: &RunResult,
        (status, killed_by): (MutantStatus, Option<String>),
        bail: bool,
    ) -> Self {
        let kind = kill_kind(result, status, killed_by.as_deref());
        let decided = Self::decided(status, killed_by, round_ms(result.duration_ms));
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
            kill_matrix_complete: kill_matrix_complete && !job.partial_stages,
            failure_kind: kind.or(decided.failure_kind),
            // A runtime with no thread CPU clock checks the loop budget on
            // the wall clock and sends no `loop_timeout`.
            timeout_cause: decided.timeout_cause.map(|cause| {
                if result.loop_timeout {
                    MutantTimeoutCause::LoopCheck
                } else {
                    cause
                }
            }),
            isolated_after_pass: result.isolated_after_pass,
            settled: status == MutantStatus::Timeout
                && result.loop_timeout
                && job.loop_settles
                && settles_loop_timeout(job.loop_budget_ms),
            ..decided
        }
    }
}
