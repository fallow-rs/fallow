//! Confirmation of non-assertion error kills under host load (issue #6127).
//!
//! Under host load, a transient non-assertion error such as a database lock
//! or a connection timeout can fail a test while a mutant is active. Without
//! confirmation, that first-pass error becomes a cached `killed` verdict.
//!
//! When the scheduler has seen recent load or timeouts, or when the kill run
//! itself was slow, a `killed` attempt with a non-assertion `error` failure
//! runs a fresh control check in the same test context (with no active
//! mutant). If the control run reproduces the failure, the failing test is
//! marked as a baseline failure and the job reruns without it. If the control
//! run passes, the attempt is flagged for a confirmation retry in a new
//! companion so a transient error that does not repeat under the mutant
//! becomes `flaky` instead of a cached `killed` verdict. Assertion kills stay
//! on the fast path and pay no extra cost.

use crate::mutation::scheduler::AttemptFlags;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fallow_output::{MutantFailureKind, MutantStatus};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::protocol::{RunResult, TestStatus};
use super::control::ControlOutcome;
use super::error_proof::RunErrors;
use super::partial_kill::PartialCheck;
use super::window::TIMEOUT_BASE_MS;
use super::{Attempt, Capabilities, DryRunFacts, Job, ScheduleError, Worker, reserve};

/// How long an unsettled timeout or slow run keeps load pressure active for
/// error-kill confirmation.
pub(super) const RECENT_LOAD_WINDOW: Duration = Duration::from_secs(60);

/// Tracks recent host load or timeout pressure across workers of a run.
#[derive(Default)]
pub(super) struct LoadTracker {
    last_load: Mutex<Option<Instant>>,
}

impl LoadTracker {
    /// Records a host-load signal at `now`.
    pub(super) fn note(&self, now: Instant) {
        if let Ok(mut last) = self.last_load.lock()
            && last.is_none_or(|prev| now > prev)
        {
            *last = Some(now);
        }
    }

    /// True when a host-load signal occurred within [`RECENT_LOAD_WINDOW`] of
    /// `now`.
    fn is_recent(&self, now: Instant) -> bool {
        self.last_load.lock().is_ok_and(|last| {
            last.is_some_and(|at| now.saturating_duration_since(at) <= RECENT_LOAD_WINDOW)
        })
    }
}

/// True when `duration_ms` exceeds `1.5 * dry_run + TIMEOUT_BASE_MS / 2`,
/// showing that the run stalled well past its dry-run expectation.
const fn is_slow_run(job: &Job, duration_ms: u64) -> bool {
    duration_ms > job.timeout_ms.saturating_sub(TIMEOUT_BASE_MS / 2)
}

/// True when `result` includes any non-assertion `error` failure among the
/// retained killers of `attempt`. In bail mode only `attempt.failure_kind`
/// matters; in non-bail matrix mode any failing test with `failure_kind ==
/// "error"` enters `killing_tests` and requires confirmation under load.
pub(super) fn has_error_killer(result: &RunResult, attempt: &Attempt, bail: bool) -> bool {
    if attempt.status != MutantStatus::Killed {
        return false;
    }
    if attempt.failure_kind == Some(MutantFailureKind::Error) {
        return true;
    }
    !bail
        && result.tests.iter().any(|test| {
            test.status == TestStatus::Fail
                && test
                    .failure_kind
                    .as_deref()
                    .and_then(MutantFailureKind::from_wire)
                    == Some(MutantFailureKind::Error)
        })
}

/// The tests to run in the control check for a load-era error kill. Whole-file
/// runners (`!caps.test_filter`), non-bail runs, and unhandled errors use all
/// remaining tests of the run so file-level counts and order match. Filtering
/// bail runs replay the prefix of `tests` up to and including `killer`. The
/// runner runs a file in its own order, so a test of the prefix that comes
/// after the killer in its file did not run, and stays out. Each test of the
/// control run can depend on the state of the tests before it in its file, so
/// the control run also has these tests, when they are in `tests`.
fn control_context(
    tests: &[String],
    (killed_by, facts): (Option<&str>, Option<&DryRunFacts>),
    caps: Capabilities,
    bail: bool,
    is_failed: impl Fn(&str) -> bool,
) -> Vec<String> {
    let prefix = killed_by
        .filter(|_| caps.test_filter && bail)
        .and_then(|killer| {
            let last = tests.iter().position(|test| test == killer)?;
            Some((killer, &tests[..=last]))
        });
    let in_context: Option<FxHashSet<String>> = prefix.map(|(killer, prefix)| {
        let Some(facts) = facts else {
            return prefix.iter().cloned().collect();
        };
        let after_killer = |test: &String| {
            facts
                .earlier_in_file(test)
                .iter()
                .any(|earlier| earlier == killer)
        };
        let replayed: Vec<String> = prefix
            .iter()
            .filter(|test| !after_killer(test))
            .cloned()
            .collect();
        facts
            .through_killers(&replayed)
            .into_iter()
            .chain(replayed)
            .collect()
    });
    tests
        .iter()
        .filter(|test| {
            in_context
                .as_ref()
                .is_none_or(|context| context.contains(*test))
                && !is_failed(test)
        })
        .cloned()
        .collect()
}

/// The outcome of the checks of a kill.
pub(super) enum ErrorKillCheck {
    /// Keep this attempt (possibly flagged for a confirmation retry, or turned
    /// into a `runtime_error` / `pending` when the control run did not pass).
    /// An `error` kill of it still needs its proof.
    Kept(Attempt),
    /// The killing test passed in a new control run after the kill, so an
    /// `error` kill of this attempt has its proof (issue #7324).
    Proven(Attempt),
    /// The attempt of another run of the mutant, which had each of its checks.
    Checked(Attempt),
    /// The control run reproduced the test failure and marked the test as a
    /// baseline failure: rerun the job without it.
    Rerun,
}

impl Worker<'_> {
    /// Notes host load when `attempt` stalled well past its dry-run expectation.
    pub(super) fn note_slow_run(&self, job: &Job, attempt: &Attempt) {
        if attempt
            .single_run_duration_ms()
            .is_some_and(|ms| is_slow_run(job, ms))
        {
            self.memo.load.note(self.config.clock.now());
        }
    }

    /// Checks the kill of `attempt`, a run of `tests`. `None` when a killer
    /// fails with no active mutant, so the job must run again without it.
    pub(super) fn check_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        attempt: Attempt,
        run: (bool, bool, bool),
        (taken, errors): (&FxHashMap<String, String>, &RunErrors),
    ) -> Result<Option<Attempt>, ScheduleError> {
        let check = self.confirm_kill((job, caps), tests, attempt, run, taken)?;
        let (attempt, is_proven) = match check {
            ErrorKillCheck::Kept(attempt) => (attempt, false),
            ErrorKillCheck::Proven(attempt) => (attempt, true),
            ErrorKillCheck::Checked(attempt) => return Ok(Some(attempt)),
            ErrorKillCheck::Rerun => return Ok(None),
        };
        self.prove_error_kill((job, caps), tests, (attempt, is_proven), errors)
    }

    /// Runs the post-attempt kill confirmation checks (load kill, new
    /// confirmation killer, kill in a run of part of a test file, or
    /// load-era non-assertion error kill).
    fn confirm_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        attempt: Attempt,
        (bail, load_kill, has_error_killer): (bool, bool, bool),
        taken: &FxHashMap<String, String>,
    ) -> Result<ErrorKillCheck, ScheduleError> {
        if load_kill {
            return Ok(ErrorKillCheck::Kept(
                self.confirm_load_kill(job, tests, caps, attempt)?,
            ));
        }
        if attempt.status == MutantStatus::Killed
            && attempt.flags.contains(AttemptFlags::ISOLATED_AFTER_PASS)
        {
            let check = self.confirm_isolated_kill(job, tests, caps, attempt)?;
            return Ok(match check {
                ErrorKillCheck::Kept(attempt) => {
                    ErrorKillCheck::Kept(self.flag_error_kill(job, attempt, has_error_killer))
                }
                decided => decided,
            });
        }
        if attempt.status == MutantStatus::Killed && job.is_new_killer(attempt.killed_by.as_ref()) {
            let attempt = self.confirm_new_killer(job, tests, caps, attempt)?;
            return Ok(ErrorKillCheck::Kept(self.flag_error_kill(
                job,
                attempt,
                has_error_killer,
            )));
        }
        let attempt = match self.confirm_partial_kill((job, caps), tests, attempt, bail)? {
            PartialCheck::Kept(attempt) => attempt,
            PartialCheck::Rerun(attempt) => return Ok(ErrorKillCheck::Checked(attempt)),
            PartialCheck::Dropped => return Ok(ErrorKillCheck::Rerun),
        };
        if self.should_confirm_error_kill(job, &attempt, has_error_killer) {
            return self.confirm_error_kill((job, caps), tests, bail, attempt, taken);
        }
        Ok(ErrorKillCheck::Kept(attempt))
    }

    /// Flags a load-era error kill whose control run already passed. The
    /// control run proves that the test passes without the mutant. It does not
    /// prove that the error comes from the mutant, so the kill must repeat.
    fn flag_error_kill(&self, job: &Job, mut attempt: Attempt, has_error: bool) -> Attempt {
        if self.should_confirm_error_kill(job, &attempt, has_error) {
            attempt.flags = attempt.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
        }
        attempt
    }

    /// True when `attempt` has a non-assertion error kill that must be
    /// confirmed because the job asks for it, the run saw recent load, or this
    /// run itself was slow.
    fn should_confirm_error_kill(&self, job: &Job, attempt: &Attempt, has_error: bool) -> bool {
        attempt.status == MutantStatus::Killed
            && has_error
            && !job
                .flags
                .contains(crate::mutation::scheduler::JobFlags::ERROR_KILL_RETRY)
            && (job
                .flags
                .contains(crate::mutation::scheduler::JobFlags::CONTROLS_ERROR_KILL)
                || self.memo.load.is_recent(self.config.clock.now())
                || attempt
                    .single_run_duration_ms()
                    .is_some_and(|ms| is_slow_run(job, ms)))
    }

    /// Confirms a non-assertion error kill with a fresh control check in the
    /// same test context. When the control run passes, marks the attempt for a
    /// confirmation retry under the mutant in a new companion.
    fn confirm_error_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        bail: bool,
        mut attempt: Attempt,
        taken: &FxHashMap<String, String>,
    ) -> Result<ErrorKillCheck, ScheduleError> {
        if attempt
            .killed_by
            .as_ref()
            .is_some_and(|killer| self.memo.is_failed(killer))
        {
            return Ok(ErrorKillCheck::Rerun);
        }
        let killer = attempt.killed_by.as_deref();
        let control_tests = control_context(tests, (killer, self.facts), caps, bail, |test| {
            self.memo.is_failed(test)
        });
        if control_tests.is_empty() {
            return Ok(ErrorKillCheck::Rerun);
        }
        // `prove_taken` already ran a fresh passing control run when every
        // test in `control_tests` was an unproven taken test of this attempt.
        if control_tests.iter().all(|test| taken.contains_key(test)) {
            attempt.flags = attempt.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
            return Ok(ErrorKillCheck::Proven(attempt));
        }
        if reserve::expired(self.config) {
            return Ok(ErrorKillCheck::Kept(Attempt::unchecked_kill()));
        }
        let dropped_tests = attempt.dropped_tests.clone();
        let failed = |detail: &str, settled: bool| {
            Attempt::refuted_kill(
                job,
                format!(
                    "a non-assertion error killed the mutant under load, and the control run of the failing test did not pass: {detail}"
                ),
                dropped_tests.clone(),
                settled,
            )
        };
        let (outcome, _) = self.control_run(&control_tests, job, caps)?;
        Ok(match outcome {
            ControlOutcome::Passed => {
                attempt.flags = attempt.flags.with(AttemptFlags::ERROR_KILL_UNCONFIRMED);
                ErrorKillCheck::Proven(attempt)
            }
            ControlOutcome::Failed(fault) if !fault.failed_tests.is_empty() => {
                ErrorKillCheck::Rerun
            }
            ControlOutcome::Failed(fault) => ErrorKillCheck::Kept(failed(&fault.detail, true)),
            ControlOutcome::TimedOut(detail) => {
                self.memo.load.note(self.config.clock.now());
                ErrorKillCheck::Kept(failed(
                    &format!("the control run timed out ({detail})"),
                    true,
                ))
            }
            ControlOutcome::Fault(message) => ErrorKillCheck::Kept(failed(&message, false)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::protocol::{RunStatus, RunWorkerMode, WorkerRun};
    use crate::mutation::scheduler::{JobFlags, window};

    #[test]
    fn summed_confirmation_duration_does_not_trigger_is_slow_run() {
        // Dry-run total 6_000 ms -> timeout_ms = 1.5 * 6_000 + 5_000 = 14_000 ms,
        // slow-run threshold = 14_000 - 2_500 = 11_500 ms.
        let timeout_ms = window::timeout_ms(6_000.0);
        let job = Job {
            id: "m1".to_owned(),
            cache_key: None,
            tests: vec!["t1".to_owned()],
            test_files: vec!["a.test.ts".to_owned()],
            targets: Vec::new(),
            timeout_ms,
            setup_ms: 0,
            loop_budget_ms: timeout_ms,
            estimate_ms: 6_000,
            flags: JobFlags::empty(),
            confirmation: None,
            first_tests: Vec::new(),
            retry_extra_ms: 0,
            part: None,
            load_widened_from: None,
        };
        let result = RunResult {
            mutant_id: Some("m1".to_owned()),
            status: RunStatus::Killed,
            killed_by: Some("t1".to_owned()),
            duration_ms: Some(12_000.0),
            tests_executed: 1,
            worker_mode: Some(RunWorkerMode::Reused),
            worker_runs: vec![
                WorkerRun {
                    worker_mode: RunWorkerMode::Reused,
                    duration_ms: 6_000.0,
                },
                WorkerRun {
                    worker_mode: RunWorkerMode::Isolated,
                    duration_ms: 6_000.0,
                },
            ],
            ..RunResult::empty()
        };
        let attempt = Attempt::of_run(
            &job,
            &job.tests,
            &result,
            Attempt::decided(MutantStatus::Killed, Some("t1".to_owned()), None),
            true,
        );

        assert_eq!(attempt.duration_ms, Some(12_000));
        assert_eq!(attempt.single_run_duration_ms(), Some(6_000));
        assert!(is_slow_run(
            &job,
            attempt.duration_ms.expect("summed duration")
        ));
        assert!(!is_slow_run(
            &job,
            attempt
                .single_run_duration_ms()
                .expect("single-run duration"),
        ));
    }
}
