//! The tests that a loop timeout kept from their run (issue #5528).
//!
//! A run with bail ends at its first failing test. When the loop budget
//! fails a test, the tests of the run that did not run yet stay unchecked.
//! A test of another file can kill the same mutant with an assertion. The
//! runner can put that file first on one run and last on the next, for
//! example when host load changes the file durations that order the files.
//! The verdict then changes between `killed` and `timeout` from run to run.
//!
//! After a loop timeout with unrun tests, the worker runs those tests with
//! the same mutant, timeout, loop budget and worker mode. A kill of that run
//! decides the attempt. Any other result keeps the loop timeout.
//!
//! The follow-up runs only on the companion of the first run. A reload that
//! stops the companion (a static mutant without fresh modules for each run)
//! keeps the loop timeout: a new companion can take tests that a control
//! run must prove first. After the time budget, the follow-up does not run.

use crate::mutation::scheduler::AttemptFlags;
use crate::mutation::scheduler::JobFlags;
use std::time::Duration;

use fallow_output::MutantStatus;
use rustc_hash::FxHashSet;

use super::super::protocol::{Request, Response, RunRequest, RunResult, RunWorkerMode, TestStatus};
use super::classification::AttemptEvidence;
use super::{Attempt, Capabilities, Job, Worker, reserve, round_ms};

/// The tests of `requested` that did not pass or fail in `result`, in the
/// order of the request. A test that bail cancelled has no entry or a skip
/// entry. Empty unless the loop budget failed a test that `result` names:
/// with no failed test, the run did not stop at a test, so the stop gives
/// no reason to run the other tests.
pub(super) fn unrun_after_loop(requested: &[String], result: &RunResult) -> Vec<String> {
    let stopped_at_test = result
        .tests
        .iter()
        .any(|test| matches!(test.status, TestStatus::Fail));
    if !result.loop_timeout || !stopped_at_test {
        return Vec::new();
    }
    let ran: FxHashSet<&str> = result
        .tests
        .iter()
        .filter(|test| matches!(test.status, TestStatus::Pass | TestStatus::Fail))
        .map(|test| test.test_id.as_str())
        .collect();
    requested
        .iter()
        .filter(|test| !ran.contains(test.as_str()))
        .cloned()
        .collect()
}

impl Worker<'_> {
    /// Runs `rest` with the mutant of `job` in `worker_mode` after a loop
    /// timeout. Gives the kill of that run, or `attempt` when the run does
    /// not kill the mutant through a named test.
    pub(super) fn check_unrun_after_loop(
        &mut self,
        (job, caps): (&Job, Capabilities),
        rest: &[String],
        worker_mode: Option<RunWorkerMode>,
        mut attempt: Attempt,
    ) -> Attempt {
        if rest.is_empty() || attempt.status != MutantStatus::Timeout {
            return attempt;
        }
        if self.link.is_none() || reserve::expired(self.config) {
            attempt.flags = attempt.flags.with(AttemptFlags::UNCHECKED_TESTS);
            return attempt;
        }
        if !caps.hot_switch
            || (job.flags.contains(JobFlags::STATIC_MUTANT) && !caps.fresh_modules_per_run)
        {
            self.reload();
        }
        let request = Request::Run(RunRequest {
            mutant_id: Some(job.id.clone()),
            test_ids: rest.to_vec(),
            timeout_ms: job.timeout_ms,
            loop_budget_ms: Some(job.loop_budget_ms),
            bail: true,
            worker_mode,
            confirm_reused_kills: worker_mode == Some(RunWorkerMode::Reused),
            shared_pass: job.shared_pass(false),
        });
        let watchdog = Duration::from_millis(job.watchdog_ms());
        let Some(link) = self.link.as_mut() else {
            attempt.flags = attempt.flags.with(AttemptFlags::UNCHECKED_TESTS);
            return attempt;
        };
        let Ok(Response::Run(result)) = link.request(&request, watchdog) else {
            self.reset();
            attempt.flags = attempt.flags.with(AttemptFlags::UNCHECKED_TESTS);
            return attempt;
        };
        let evidence = self.memo.modes.classified(job, rest, &result);
        let AttemptEvidence::TestFailed { killer, kind } = evidence else {
            if matches!(
                evidence,
                AttemptEvidence::Fault(_) | AttemptEvidence::HostFailure
            ) {
                attempt.flags.insert(AttemptFlags::UNCHECKED_TESTS);
            }
            return attempt;
        };
        let duration_ms = attempt
            .duration_ms
            .zip(round_ms(result.duration_ms))
            .map(|(first, rest)| first.saturating_add(rest));
        let decided = Attempt::decided(MutantStatus::Killed, Some(killer), duration_ms);
        Attempt {
            failure_kind: kind,
            dropped_tests: attempt.dropped_tests,
            flags: decided.flags.with_value(
                AttemptFlags::ISOLATED_AFTER_PASS,
                result.isolated_after_pass || job.flags.contains(JobFlags::CONFIRMS_SHARED_PASS),
            ),
            ..decided
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::protocol::{RunStatus, RunTest};
    use super::*;

    fn loop_result(tests: Vec<RunTest>) -> RunResult {
        RunResult {
            switch_visit: None,
            mutant_id: Some("m1".to_owned()),
            status: RunStatus::Timeout,
            killed_by: None,
            duration_ms: Some(700.0),
            tests_executed: tests.len(),
            tests,
            unhandled_errors: Vec::new(),
            loop_timeout: true,
            worker_mode: None,
            worker_runs: Vec::new(),
            isolated_after_pass: false,
            shared_process: false,
        }
    }

    fn entry(id: &str, status: TestStatus) -> RunTest {
        RunTest {
            test_id: id.to_owned(),
            status,
            failure_kind: None,
            message: None,
        }
    }

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_tests_after_the_failed_test_did_not_run() {
        let result = loop_result(vec![
            entry("a", TestStatus::Pass),
            entry("b", TestStatus::Fail),
            entry("c", TestStatus::Skip),
        ]);
        assert_eq!(
            unrun_after_loop(&ids(&["a", "b", "c", "d"]), &result),
            ids(&["c", "d"])
        );
    }

    #[test]
    fn a_loop_timeout_with_no_failed_test_gives_no_unrun_tests() {
        let result = loop_result(Vec::new());
        assert!(unrun_after_loop(&ids(&["a", "b"]), &result).is_empty());
    }

    #[test]
    fn a_timeout_of_the_test_timeout_gives_no_unrun_tests() {
        let result = RunResult {
            loop_timeout: false,
            ..loop_result(vec![entry("a", TestStatus::Fail)])
        };
        assert!(unrun_after_loop(&ids(&["a", "b"]), &result).is_empty());
    }
}
