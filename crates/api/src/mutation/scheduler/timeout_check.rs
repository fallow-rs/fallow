//! The load check of a timeout (issue #5527).
//!
//! A mutant that makes a test wait (a promise that never settles, a timer
//! or an event that never comes) ends at `timeout_ms`. Host load alone can
//! also make a test pass that timeout, so a timeout of the first pass gets a
//! retry with twice the timeout. The retry costs twice the first run.
//!
//! The check repeats the same tests with no active mutant on the same
//! companion, at once, with the same timeout. When this control run passes
//! in at most half of `timeout_ms`, the host can run each of these tests in
//! half the time that the mutant run had, so load alone did not stop the
//! mutant run. The timeout is then final with no retry. The doubled retry
//! gives the same margin of two. A slower control run, a control run that
//! does not pass and a timeout from the watchdog keep the doubled retry.

use std::time::Duration;

use fallow_output::MutantStatus;

use super::super::protocol::{Request, Response, RunRequest, RunStatus};
use super::{Attempt, Capabilities, Job, Phase, ScheduleError, Worker, reserve, round_ms};

/// The control run must end within `timeout_ms / FAST_CONTROL_DIVISOR`.
const FAST_CONTROL_DIVISOR: u64 = 2;

impl Phase<'_> {
    /// Runs `job` on `worker`. A timeout of the first pass gets the load
    /// check. A retry is the last attempt of a mutant, so a timeout of the
    /// retry phase gets none.
    pub(super) fn run_job(
        &self,
        worker: &mut Worker<'_>,
        job: &Job,
    ) -> Result<Attempt, ScheduleError> {
        let attempt = worker.run_with_retry(job, self.caps)?;
        if self.start.is_none() {
            return Ok(attempt);
        }
        Ok(worker.check_timeout_load(job, self.caps, attempt))
    }
}

impl Worker<'_> {
    /// Marks a timeout as settled when a control run of the same tests is
    /// fast. Each other attempt stays as it is.
    fn check_timeout_load(&mut self, job: &Job, caps: Capabilities, attempt: Attempt) -> Attempt {
        if attempt.status != MutantStatus::Timeout
            || attempt.settled
            || self.link.is_none()
            || reserve::expired(self.config)
        {
            return attempt;
        }
        let settled = self
            .control_ms(job, caps)
            .is_some_and(|ms| ms <= job.timeout_ms / FAST_CONTROL_DIVISOR);
        Attempt { settled, ..attempt }
    }

    /// The duration of a passing control run of the tests of `job`. `None`
    /// when the run does not pass or gives no result.
    fn control_ms(&mut self, job: &Job, caps: Capabilities) -> Option<u64> {
        if !caps.hot_switch {
            self.reload();
        }
        let tests: Vec<String> = job
            .tests
            .iter()
            .filter(|test| self.known_tests.contains(*test) && !self.memo.is_failed(test))
            .cloned()
            .collect();
        if tests.is_empty() {
            return None;
        }
        let request = Request::Run(RunRequest {
            mutant_id: None,
            test_ids: tests,
            timeout_ms: job.timeout_ms,
            loop_budget_ms: None,
            bail: true,
            worker_mode: None,
        });
        let watchdog = Duration::from_millis(job.watchdog_ms());
        let link = self.link.as_mut()?;
        match link.request(&request, watchdog) {
            Ok(Response::Run(result)) if result.status == RunStatus::Survived => {
                round_ms(result.duration_ms)
            }
            Ok(Response::Run(_)) => None,
            Ok(_) | Err(_) => {
                self.reset();
                None
            }
        }
    }
}
