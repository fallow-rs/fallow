//! Control runs: runs of covering tests with no active mutant. A kill with
//! no executed test, and a kill in a survivor retry by a test that the first
//! run did not execute, need a control run of their tests. The module also
//! records the baseline failures of control runs and of the dry runs of
//! restarted companions.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::protocol::{
    Capabilities, Request, Response, RunRequest, RunResult, RunStatus, SharedPass, TestStatus,
};
use super::dry_facts::bounded_test_error;
use super::{
    BaselineFailure, DryRunFacts, EnsureError, Job, LinkFault, ScheduleError, ScheduleOutcome,
    WATCHDOG_GRACE_MS, Worker,
};

/// Why a control run did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ControlFault {
    /// The run executed no test: the run path is broken.
    pub(super) no_tests: bool,
    /// The requested tests that ran and failed. A failed test is a baseline
    /// failure of the run, not a fault of the run path.
    pub(super) failed_tests: Vec<FailedTest>,
    /// The tests that passed in the run.
    pub(super) passed_tests: Vec<String>,
    /// The test file of each error outside a test. `None` when the companion
    /// names no file.
    pub(super) error_files: Vec<Option<String>>,
    pub(super) detail: String,
}

/// A test that failed in a control run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FailedTest {
    pub(super) test_id: String,
    /// The error of the test from the companion. An older companion sends
    /// none.
    pub(super) error: Option<String>,
}

impl FailedTest {
    /// The message of the baseline failure of this test: `reason`, then the
    /// error of the test. The first line then has the reason and the first
    /// line of the error, and the stack follows. With no error, the message
    /// is `reason`.
    pub(super) fn message(&self, reason: &str) -> String {
        self.error
            .as_deref()
            .and_then(bounded_test_error)
            .map_or_else(|| reason.to_owned(), |error| format!("{reason}: {error}"))
    }
}

impl ControlFault {
    fn untrusted(detail: String) -> Self {
        Self {
            no_tests: false,
            failed_tests: Vec::new(),
            passed_tests: Vec::new(),
            error_files: Vec::new(),
            detail,
        }
    }

    /// Adds what `result` shows about each test and each test file.
    fn with_evidence(self, result: &RunResult) -> Self {
        if result.mutant_id.is_some() {
            return self;
        }
        Self {
            passed_tests: result
                .tests
                .iter()
                .filter(|test| test.status == TestStatus::Pass)
                .map(|test| test.test_id.clone())
                .collect(),
            error_files: result
                .unhandled_errors
                .iter()
                .map(|error| error.file.clone())
                .collect(),
            ..self
        }
    }
}

/// Checks the result of a control run of `tests` with no active mutant. Each
/// requested test must run and pass, with no error.
pub(super) fn control_fault(tests: &[String], result: &RunResult) -> Option<ControlFault> {
    let first_error = result
        .unhandled_errors
        .first()
        .map(|error| format!("; first error: {}", first_line(&error.message)));
    if result.tests_executed == 0 {
        return Some(ControlFault {
            no_tests: true,
            ..ControlFault::untrusted(format!(
                "0 of {} requested tests ran{}",
                tests.len(),
                first_error.unwrap_or_default()
            ))
        });
    }
    if let Some(id) = &result.mutant_id {
        return Some(ControlFault::untrusted(format!(
            "the run result names mutant `{id}`, expected none"
        )));
    }
    let requested: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
    let failed_tests: Vec<FailedTest> = result
        .tests
        .iter()
        .filter(|test| test.status == TestStatus::Fail && requested.contains(test.test_id.as_str()))
        .map(|test| FailedTest {
            test_id: test.test_id.clone(),
            error: test.message.clone(),
        })
        .collect();
    if let Some(first) = failed_tests.first() {
        let detail = format!("the test `{}` failed", first.test_id);
        return Some(ControlFault {
            failed_tests,
            ..ControlFault::untrusted(detail)
        });
    }
    if let Some(first_error) = first_error {
        return Some(ControlFault::untrusted(format!(
            "the run reported an error{first_error}"
        )));
    }
    let passed: FxHashSet<&str> = result
        .tests
        .iter()
        .filter(|test| test.status == TestStatus::Pass)
        .map(|test| test.test_id.as_str())
        .collect();
    if result.status != RunStatus::Survived
        || result.tests_executed != tests.len()
        || tests.iter().any(|test| !passed.contains(test.as_str()))
    {
        return Some(ControlFault::untrusted(format!(
            "{} of {} requested tests ran and passed",
            passed.len(),
            tests.len()
        )));
    }
    None
}

/// Maps one control-run response to a [`ControlOutcome`]. Timeouts stay
/// `TimedOut`. A companion `runtime_error` with executed tests or an error
/// message (such as a signal-terminated test process) is a transient `Fault`
/// so it does not memoize a failed control set. A zero-test run with no error
/// stays on `control_fault` so the self-check still reports `no_tests`.
pub(super) fn control_outcome(
    tests: &[String],
    result: &RunResult,
    timeout_ms: u64,
) -> ControlOutcome {
    if result.status == RunStatus::HostFailure {
        return ControlOutcome::Fault("The test worker failed during the control run.".to_owned());
    }
    if result.status == RunStatus::Timeout {
        return ControlOutcome::TimedOut(format!("a test ran longer than {timeout_ms} ms"));
    }
    if result.status == RunStatus::RuntimeError
        && (result.tests_executed > 0 || !result.unhandled_errors.is_empty())
    {
        return ControlOutcome::Fault(super::classification::runtime_error_reason(result));
    }
    control_fault(tests, result).map_or(ControlOutcome::Passed, |fault| {
        ControlOutcome::Failed(fault.with_evidence(result))
    })
}

/// The message of a test that fails in a control run. The dry run runs the
/// whole test file, and a mutant run runs only the covering tests.
pub(super) const CONTROL_RUN_FAILURE: &str = "the test fails in a mutant run with no active mutant, but passed in the dry run of its whole file; it can depend on another test of its file";

/// The message of a test that fails in the control run of a survivor retry.
/// That run already has each passing test of the file, so a missing covering
/// test is not the cause.
pub(super) const CONFIRMATION_RUN_FAILURE: &str = "the test fails with no active mutant in a run of each test of its file that passed in the dry run, but passed in the dry run of its whole file; it can depend on a test of its file that failed or was skipped in the dry run, or it can be flaky";

/// The message of a covering test that did not pass in the dry run of a
/// restarted companion.
pub(super) const RESTARTED_DRY_RUN_FAILURE: &str =
    "the test did not pass in the dry run of a restarted companion";

/// The message of a covering test that a restarted companion took from the
/// first dry run, and that did not pass there in a control run with no
/// active mutant.
pub(super) const ADOPTED_TEST_FAILURE: &str = "the test did not pass in a control run of a restarted companion that took it from the first dry run";

const PARALLEL_STATE_HINT: &str = "; try --concurrency 1 or set mutation.concurrency to 1; parallel companions may share files or a database";

pub(super) const fn parallel_state_hint(workers: usize) -> &'static str {
    if workers > 1 { PARALLEL_STATE_HINT } else { "" }
}

/// Splits the message of a baseline failure from a control run or from the
/// dry run of a restarted companion into its fixed reason and the test error
/// after it. Gives `None` for another message or for a reason with no test
/// error.
#[must_use]
pub fn split_control_run_failure(message: &str) -> Option<(&str, &str)> {
    [
        CONTROL_RUN_FAILURE,
        CONFIRMATION_RUN_FAILURE,
        RESTARTED_DRY_RUN_FAILURE,
        ADOPTED_TEST_FAILURE,
    ]
    .into_iter()
    .find_map(|reason| {
        let rest = message.strip_prefix(reason)?;
        let rest = rest.strip_prefix(PARALLEL_STATE_HINT).unwrap_or(rest);
        let error = rest.strip_prefix(": ")?;
        Some((&message[..message.len() - rest.len()], error))
    })
}

/// The first line of `message`.
pub(super) fn first_line(message: &str) -> &str {
    message.lines().next().unwrap_or_default()
}

/// The result of a control run.
pub(super) enum ControlOutcome {
    Passed,
    Failed(ControlFault),
    /// The companion did not give a run result.
    Fault(String),
    /// A test or the companion passed the timeout of the control run.
    TimedOut(String),
}

/// `tests`, sorted.
pub(super) fn sorted_tests(tests: &[String]) -> Vec<&str> {
    let mut sorted: Vec<&str> = tests.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted
}

/// The stored control result of one test set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ControlVerdict {
    /// The tests pass with no active mutant.
    Passed,
    /// A test failed with no active mutant.
    Failed,
    /// The control run timed out, with the reason. A later control run of
    /// the same tests would wait as long again.
    TimedOut(String),
}

/// The control evidence about one test set, from the memo or from a new
/// control run.
pub(super) enum ControlCheck {
    /// The tests pass with no active mutant.
    Passed,
    /// The tests do not pass with no active mutant, with the reason. A
    /// `settled` check is a fact about the tests. A fault of the companion is
    /// not settled.
    Failed { detail: String, settled: bool },
    /// The time budget ended before a control run.
    NoTime,
}

/// The control result of one test set: `None` before a control run gave a
/// result.
pub(super) type ControlCell = Arc<Mutex<Option<ControlVerdict>>>;

/// The control result of each test set within one run. A mutant kill with
/// no executed test needs a control run of its tests, and each test set gets
/// at most one. A timeout is stored, so a hanging test set costs one control
/// run. A fault of the companion is not stored, so a later mutant with the
/// same tests runs the control again. The memo also keeps the tests
/// that failed in a control run, each with the message of its baseline
/// failure: each later mutant run leaves them out. It also keeps the first
/// failure of each test that did not pass in a restarted companion, with its
/// reason and its error, for the baseline failure of that test. Each worker
/// of the run reads the memo, so it also counts the worker mode of each
/// mutant run and keeps the checked worker mode of each set of tests.
#[derive(Default)]
pub(super) struct ControlMemo {
    entries: Mutex<FxHashMap<Vec<String>, ControlCell>>,
    pub(super) failed_tests: Mutex<BTreeMap<String, String>>,
    restarted_failures: Mutex<BTreeMap<String, TestFailure>>,
    /// The tests that failed in a control run although they ran after the same
    /// tests as in the dry run. See [`super::unreliable`].
    pub(super) contradictions: Mutex<super::unreliable::Contradictions>,
    /// The tests that passed in a companion that already ran them.
    pub(super) repeated: Mutex<FxHashSet<String>>,
    /// The control result of each killer of a run of part of a test file,
    /// in a run of only that killer. See [`super::partial_kill`].
    partial: Mutex<FxHashMap<String, PartialCell>>,
    /// The control result of each such killer after each test that passed
    /// before it in the dry run of its file.
    prefix: Mutex<FxHashMap<String, PartialCell>>,
    pub(super) modes: super::modes::WorkerModeTally,
    pub(super) checks: super::worker_checks::WorkerChecks,
    pub(super) load: super::error_kill::LoadTracker,
    /// Set when more than one worker ran a phase, see [`super::serial_repeat`].
    pub(super) parallel: AtomicBool,
    /// The `error` kills of the mutants, and their proof. A [`Self::repeat`]
    /// shares them, because a kill has its number only in one ledger.
    pub(super) error_kills: Arc<super::error_proof::ErrorKills>,
    /// The `error` kills of the overlay edits, and their proof.
    pub(super) overlay_kills: super::error_proof::ErrorKills,
}

/// The control result of one killer alone: `Some(true)` when the killer
/// failed with no active mutant, `None` before a result.
pub(super) type PartialCell = Arc<Mutex<Option<bool>>>;

/// Why a test did not pass with no active mutant, and its first error.
pub(super) type TestFailure = (&'static str, Option<String>);

impl ControlMemo {
    /// The memo of a serial repeat after the runs of `self`. It has its own
    /// control results. It shares the `error` kills, and it knows the
    /// contradictions of the dry run, because they can void a shared kill.
    pub(super) fn repeat(&self) -> Self {
        let memo = Self {
            error_kills: Arc::clone(&self.error_kills),
            ..Self::default()
        };
        memo.add_baseline_evidence(self);
        memo
    }

    /// The cell of `tests`. A thread that holds the lock of the cell runs
    /// the control, and each other thread with the same tests waits for it.
    pub(super) fn cell(&self, tests: &[String]) -> ControlCell {
        let mut key = tests.to_vec();
        key.sort_unstable();
        let Ok(mut entries) = self.entries.lock() else {
            return Arc::new(Mutex::new(None));
        };
        Arc::clone(entries.entry(key).or_default())
    }

    pub(super) fn store(&self, tests: &[String], verdict: ControlVerdict) {
        if let Ok(mut cell) = self.cell(tests).lock() {
            *cell = Some(verdict);
        }
    }

    /// The cell of a killer alone. A thread that holds the lock of the cell
    /// runs the control, and each other thread with the same killer waits
    /// for it.
    pub(super) fn partial_cell(&self, killer: &str) -> PartialCell {
        let Ok(mut entries) = self.partial.lock() else {
            return Arc::new(Mutex::new(None));
        };
        Arc::clone(entries.entry(killer.to_owned()).or_default())
    }

    /// The cell of a killer after each earlier test of its file.
    pub(super) fn prefix_cell(&self, killer: &str) -> PartialCell {
        let Ok(mut entries) = self.prefix.lock() else {
            return Arc::new(Mutex::new(None));
        };
        Arc::clone(entries.entry(killer.to_owned()).or_default())
    }

    /// Notes that `test` failed with no active mutant in a run without an
    /// earlier test of its file, as a failed control run of `test` alone.
    pub(super) fn note_fails_without_earlier(&self, test: &str) {
        if let Ok(mut known) = self.partial_cell(test).lock() {
            *known = Some(true);
        }
    }

    /// Marks `tests` as failed for `reason`. The first message of a test
    /// stays.
    pub(super) fn mark_failed(&self, tests: &[FailedTest], reason: &str) {
        if let Ok(mut failed) = self.failed_tests.lock() {
            for test in tests {
                failed
                    .entry(test.test_id.clone())
                    .or_insert_with(|| test.message(reason));
            }
        }
    }

    pub(super) fn is_failed(&self, test: &str) -> bool {
        self.failed_tests
            .lock()
            .is_ok_and(|failed| failed.contains_key(test))
    }

    /// Keeps why `test` did not pass in a restarted companion, with its
    /// error. The first failure of a test stays.
    pub(super) fn note_restarted_failure(
        &self,
        test: &str,
        reason: &'static str,
        error: Option<&str>,
    ) {
        if let Ok(mut failures) = self.restarted_failures.lock()
            && !failures.contains_key(test)
        {
            failures.insert(test.to_owned(), (reason, error.map(str::to_owned)));
        }
    }

    /// The first failure of `test` in a restarted companion. A test with no
    /// noted failure did not pass in the dry run of a restarted companion.
    fn restarted_failure(&self, test: &str) -> TestFailure {
        self.restarted_failures
            .lock()
            .ok()
            .and_then(|failures| failures.get(test).cloned())
            .unwrap_or((RESTARTED_DRY_RUN_FAILURE, None))
    }

    /// Each failed test with the message of its baseline failure.
    pub(super) fn failed(&self) -> BTreeMap<String, String> {
        self.failed_tests
            .lock()
            .map(|failed| failed.clone())
            .unwrap_or_default()
    }
}

impl Worker<'_> {
    /// [`Self::control_run`]. With `mark_failed`, each test that fails in
    /// the run becomes a baseline failure of the run, and each later mutant
    /// run leaves it out. Without it, the failure stays a fact about this
    /// test set only.
    pub(super) fn control_run_in(
        &mut self,
        tests: &[String],
        job: &Job,
        caps: Capabilities,
        mark_failed: bool,
    ) -> Result<(ControlOutcome, Vec<String>), ScheduleError> {
        if !caps.hot_switch && self.link.is_some() {
            self.reload();
        }
        // The control tests are a subset of the tests of `job`.
        match self.ensure_for(job, caps) {
            Ok(_) => {}
            Err(EnsureError::Fatal(error)) => return Err(error),
            Err(EnsureError::Fault(message, _)) => {
                self.reset();
                return Ok((ControlOutcome::Fault(message), Vec::new()));
            }
        }
        let tests: Vec<String> = tests
            .iter()
            .filter(|test| self.known_tests.contains(*test) && !self.memo.is_failed(test))
            .cloned()
            .collect();
        if tests.is_empty() {
            return Ok((
                ControlOutcome::Fault(
                    "no covering test passed in the dry run of the companion".to_owned(),
                ),
                tests,
            ));
        }
        let setup_ms = u64::try_from(self.config.runner_timeout.as_millis()).unwrap_or(u64::MAX);
        let timeout_ms = job.timeout_ms.max(setup_ms);
        // No bail: the run must name each covering test that fails without a
        // mutant, so that each later mutant run leaves it out.
        let request = Request::Run(RunRequest {
            mutant_id: None,
            test_ids: tests.clone(),
            timeout_ms,
            loop_budget_ms: None,
            bail: false,
            worker_mode: None,
            confirm_reused_kills: false,
            shared_pass: SharedPass::Unconfirmed,
        });
        let watchdog = Duration::from_millis(timeout_ms + job.setup_ms + WATCHDOG_GRACE_MS);
        let Some(link) = self.link.as_mut() else {
            return Ok((
                ControlOutcome::Fault("the companion is gone".to_owned()),
                tests,
            ));
        };
        let outcome = match link.request(&request, watchdog) {
            Ok(Response::Run(result)) => {
                self.note_repeated(&result);
                let outcome = control_outcome(&tests, &result, timeout_ms);
                if let ControlOutcome::Failed(_) = outcome {
                    self.note_control_contradictions(CONTROL_RUN_FAILURE, &result);
                }
                outcome
            }
            Ok(_) => ControlOutcome::Fault("run gave no run_result".to_owned()),
            Err(LinkFault::Timeout) => ControlOutcome::TimedOut(format!(
                "the companion gave no result within {} ms",
                watchdog.as_millis()
            )),
            Err(fault) => ControlOutcome::Fault(fault.to_string()),
        };
        match &outcome {
            ControlOutcome::Passed => {
                for test in &tests {
                    self.unproven.remove(test);
                }
            }
            // Failed tests are a fact about the tests. The companion stays.
            ControlOutcome::Failed(fault) if !fault.failed_tests.is_empty() => {
                if !mark_failed {
                    return Ok((outcome, tests));
                }
                let message = if job.first_tests.is_empty() {
                    CONTROL_RUN_FAILURE
                } else {
                    CONFIRMATION_RUN_FAILURE
                };
                self.memo.mark_failed(&fault.failed_tests, message);
            }
            ControlOutcome::Failed(_) | ControlOutcome::Fault(_) | ControlOutcome::TimedOut(_) => {
                self.reset();
            }
        }
        Ok((outcome, tests))
    }
}

/// Records `test` as a baseline failure of a restarted companion that
/// affected `mutant_id`. The mutant ran with its other covering tests. The
/// message keeps the reason and the first error of the first failure of the
/// test in a restarted companion, when the companion sent one.
pub(super) fn note_restarted_baseline_failure(
    workers: usize,
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    memo: &ControlMemo,
    test: String,
    mutant_id: &str,
) {
    if let Some(failure) = outcome
        .baseline_failures
        .iter_mut()
        .find(|failure| failure.test_id.as_deref() == Some(test.as_str()))
    {
        failure.mutant_ids.push(mutant_id.to_owned());
        return;
    }
    let (reason, error) = memo.restarted_failure(&test);
    outcome.baseline_failures.push(BaselineFailure {
        file: facts.passing.get(&test).map(|(file, _)| file.clone()),
        message: Some(
            FailedTest {
                error,
                test_id: test.clone(),
            }
            .message(&format!("{reason}{}", parallel_state_hint(workers))),
        ),
        test_id: Some(test),
        mutant_ids: vec![mutant_id.to_owned()],
    });
}

/// Adds each test that failed in a control run during the mutant runs as a
/// baseline failure. [`super::record`] then adds the mutants that ran without it.
pub(super) fn note_control_failures(
    outcome: &mut ScheduleOutcome,
    facts: &DryRunFacts,
    memo: &ControlMemo,
) {
    for (test, message) in memo.failed() {
        if outcome
            .baseline_failures
            .iter()
            .any(|failure| failure.test_id.as_deref() == Some(test.as_str()))
        {
            continue;
        }
        outcome.baseline_failures.push(BaselineFailure {
            file: facts.passing.get(&test).map(|(file, _)| file.clone()),
            test_id: Some(test),
            message: Some(message),
            mutant_ids: Vec::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_run_failure_message_splits_into_its_reason_and_the_test_error() {
        let error = "AssertionError: expected 1 to be 2\n    at test/a.test.ts:3:5";
        let test = FailedTest {
            test_id: "test/a.test.ts::adds".to_owned(),
            error: Some(error.to_owned()),
        };
        for reason in [
            CONTROL_RUN_FAILURE,
            CONFIRMATION_RUN_FAILURE,
            RESTARTED_DRY_RUN_FAILURE,
            ADOPTED_TEST_FAILURE,
        ] {
            let message = test.message(reason);
            assert_eq!(split_control_run_failure(&message), Some((reason, error)));
        }
        let no_error = FailedTest {
            error: None,
            ..test
        };
        assert_eq!(
            split_control_run_failure(&no_error.message(CONTROL_RUN_FAILURE)),
            None
        );
        assert_eq!(
            split_control_run_failure("Cannot find module './setup'"),
            None
        );
    }
}
