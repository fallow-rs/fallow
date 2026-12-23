//! The load check of a timeout (issue #5527).
//!
//! A mutant that makes a test wait (a promise that never settles, a timer
//! or an event that never comes) ends at `timeout_ms`. Host load alone can
//! also make a test pass that timeout, so a timeout of the first pass gets a
//! retry with twice the timeout. The retry costs twice the first run.
//!
//! The check repeats the same tests with no active mutant on the same
//! companion, at once, with the same timeout. When this control run passes
//! in at most half of `timeout_ms`, the host runs these tests in half the
//! time that the mutant run had, so the load at that moment does not
//! explain the timeout. The timeout is then final with no retry. A slower
//! control run, a control run that does not pass and a timeout from the
//! watchdog keep the doubled retry. The retry measures the host first.
//! If both attempts give no result, a separate control must pass before
//! the scheduler counts a timeout.
//!
//! The control run measures the host, not the mutant. A mutant that makes
//! a test slower but finite, by more than `timeout_ms`, is `timeout` where
//! the doubled retry could give `killed`. Both count as detected.

use crate::mutation::scheduler::AttemptFlags;
use crate::mutation::scheduler::JobFlags;
use std::time::Duration;

use fallow_output::MutantStatus;

use super::super::protocol::{Request, Response, RunRequest, RunStatus, SharedPass};
use super::control::{CONTROL_RUN_FAILURE, ControlOutcome, control_fault, control_outcome};
use super::{
    Attempt, Capabilities, Job, Phase, ScheduleError, Worker, loop_budget_ms, reserve, round_ms,
    timeout_ms,
};

/// The control run must end within `timeout_ms / FAST_CONTROL_DIVISOR`.
const FAST_CONTROL_DIVISOR: u64 = 2;

impl Phase<'_> {
    /// Runs `job` on `worker`, in stages when its estimate is over the
    /// time cap. Gives the job that the phase records with the attempt, see
    /// [`Self::run_staged`]. A timeout of the first pass gets the load
    /// check. A second watchdog stop requires a passing control.
    ///
    /// A signal cleanup kills each companion. A result or an error that the
    /// job gets after the cleanup began can come from that kill, so the job
    /// stays `pending` and its mutant runs again in a later run.
    pub(super) fn run_job(
        &self,
        worker: &mut Worker<'_>,
        job: &Job,
    ) -> Result<(Option<Job>, Attempt), ScheduleError> {
        let ran = self.run_unstopped(worker, job);
        if fallow_process::stop_requested() {
            return Ok((None, Attempt::decided(MutantStatus::Pending, None, None)));
        }
        let (ran, mut attempt) = ran?;
        if job.flags.contains(JobFlags::WATCHDOG_RETRY)
            && attempt.flags.contains(AttemptFlags::NO_RESULT)
        {
            let retry = ran.as_ref().unwrap_or(job);
            attempt.flags = attempt.flags.with_value(
                AttemptFlags::SETTLED,
                worker.passes_control(retry, &retry.tests, self.caps)?,
            );
        }
        Ok((ran, attempt))
    }

    fn run_unstopped(
        &self,
        worker: &mut Worker<'_>,
        job: &Job,
    ) -> Result<(Option<Job>, Attempt), ScheduleError> {
        if let Some(staged) = self.run_staged(worker, job) {
            let (ran, attempt) = staged?;
            let attempt = worker.check_timeout_load(&ran, self.caps, attempt);
            return Ok((Some(ran), attempt));
        }
        if job.flags.contains(JobFlags::WATCHDOG_RETRY) && self.start.is_none() {
            let widened = worker.widen_for_load(job, self.caps)?;
            let attempt = worker.run_with_retry(&widened, self.caps)?;
            if attempt.status == MutantStatus::Timeout
                && !attempt.flags.contains(AttemptFlags::SETTLED)
            {
                worker.memo.load.note(worker.config.clock.now());
            }
            return Ok((Some(widened), attempt));
        }
        if self.start.is_none() && job.load_widened_from.is_some() {
            let Some(clamped) = job.clamp_load_window(worker.budget_left_ms()) else {
                return Ok((None, Attempt::decided(MutantStatus::Pending, None, None)));
            };
            let attempt = worker.run_with_retry(&clamped, self.caps)?;
            if attempt.status == MutantStatus::Timeout
                && !attempt.flags.contains(AttemptFlags::SETTLED)
            {
                worker.memo.load.note(worker.config.clock.now());
            }
            return Ok((Some(clamped), attempt));
        }
        let attempt = worker.run_with_retry(job, self.caps)?;
        if !job.flags.contains(JobFlags::LOOP_SETTLES) {
            return worker.recheck_foreign_window(job, self.caps, attempt);
        }
        if self.start.is_none() {
            if attempt.status == MutantStatus::Timeout
                && !attempt.flags.contains(AttemptFlags::SETTLED)
            {
                worker.memo.load.note(worker.config.clock.now());
            }
            return Ok((None, attempt));
        }
        Ok((None, worker.check_timeout_load(job, self.caps, attempt)))
    }
}

impl Job {
    /// The job with the window of `measured_ms`, the time of its tests in a
    /// control run on a companion. Its loop timeout settles as in a run
    /// with its own dry run.
    fn with_measured_window(&self, measured_ms: u64) -> Self {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a test time in ms is far below 2^52"
        )]
        let timeout = timeout_ms(measured_ms as f64);
        Self {
            timeout_ms: timeout,
            loop_budget_ms: loop_budget_ms(timeout),
            flags: self.flags.with(JobFlags::LOOP_SETTLES),
            ..self.clone()
        }
    }
}

impl Worker<'_> {
    /// Runs a timed-out job again in the window of its measured test time,
    /// when its covering-test durations come from a test run of the project
    /// (issue #5535). That run can be many times faster than a companion,
    /// so the first window can be too short for a mutant that changes
    /// nothing. A control run with no active mutant measures the tests on
    /// this companion. When that time gives a wider window, the mutant runs
    /// again in it, and that attempt decides, as the first attempt of a run
    /// with its own dry run would. An endless loop still ends in the new
    /// window.
    ///
    /// The one control run is also the load check of the timeout, so an
    /// endless loop costs one control run and one attempt in a window that
    /// is never wider than the window of a run with its own dry run, more
    /// than in such a run.
    fn recheck_foreign_window(
        &mut self,
        job: &Job,
        caps: Capabilities,
        attempt: Attempt,
    ) -> Result<(Option<Job>, Attempt), ScheduleError> {
        if !attempt.can_load_check() || self.link.is_none() || reserve::expired(self.config) {
            if attempt.status == MutantStatus::Timeout
                && !attempt.flags.contains(AttemptFlags::SETTLED)
            {
                self.memo.load.note(self.config.clock.now());
            }
            return Ok((None, attempt));
        }
        let Some(measured_ms) = self.control_ms(job, caps) else {
            self.memo.load.note(self.config.clock.now());
            return Ok((None, attempt));
        };
        let measured = job.with_measured_window(measured_ms);
        if measured.timeout_ms <= job.timeout_ms {
            let settled = measured_ms <= job.timeout_ms / FAST_CONTROL_DIVISOR;
            if !settled {
                self.memo.load.note(self.config.clock.now());
            }
            return Ok((
                None,
                Attempt {
                    flags: attempt.flags.with_value(AttemptFlags::SETTLED, settled),
                    ..attempt
                },
            ));
        }
        self.memo.load.note(self.config.clock.now());
        let second = self.run_with_retry(&measured, caps)?;
        if !second.can_load_check() {
            return Ok((Some(measured), second));
        }
        let settled = measured_ms <= measured.timeout_ms / FAST_CONTROL_DIVISOR;
        Ok((
            Some(measured),
            Attempt {
                flags: second.flags.with_value(AttemptFlags::SETTLED, settled),
                ..second
            },
        ))
    }

    /// Marks a timeout as settled when a control run of the same tests is
    /// fast. Each other attempt stays as it is.
    fn check_timeout_load(&mut self, job: &Job, caps: Capabilities, attempt: Attempt) -> Attempt {
        if !attempt.can_load_check() || self.link.is_none() || reserve::expired(self.config) {
            if attempt.status == MutantStatus::Timeout
                && !attempt.flags.contains(AttemptFlags::SETTLED)
            {
                self.memo.load.note(self.config.clock.now());
            }
            return attempt;
        }
        let settled = self
            .control_ms(job, caps)
            .is_some_and(|ms| ms <= job.timeout_ms / FAST_CONTROL_DIVISOR);
        if !settled {
            self.memo.load.note(self.config.clock.now());
        }
        Attempt {
            flags: attempt.flags.with_value(AttemptFlags::SETTLED, settled),
            ..attempt
        }
    }

    /// The duration of a passing control run of the tests of `job`. `None`
    /// when the run does not run and pass each test with no error, or gives
    /// no result.
    pub(super) fn control_ms(&mut self, job: &Job, caps: Capabilities) -> Option<u64> {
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
            test_ids: tests.clone(),
            timeout_ms: job.timeout_ms,
            loop_budget_ms: None,
            bail: true,
            worker_mode: None,
            confirm_reused_kills: false,
            shared_pass: SharedPass::Unconfirmed,
        });
        let watchdog = Duration::from_millis(job.watchdog_ms());
        let link = self.link.as_mut()?;
        match link.request(&request, watchdog) {
            Ok(Response::Run(result))
                if result.status == RunStatus::Survived
                    && result.tests_executed == tests.len()
                    && control_fault(&tests, &result).is_none() =>
            {
                round_ms(result.duration_ms)
            }
            Ok(Response::Run(result)) => {
                if let ControlOutcome::Failed(_) = control_outcome(&tests, &result, job.timeout_ms)
                {
                    self.note_control_contradictions(CONTROL_RUN_FAILURE, &result);
                }
                None
            }
            Ok(_) | Err(_) => {
                self.reset();
                None
            }
        }
    }
}

impl Attempt {
    /// True for a timeout that a control run may settle: it has a run
    /// result and is not settled yet. A watchdog timeout keeps the doubled
    /// retry, also when a new companion is ready after it (issue #5528).
    const fn can_load_check(&self) -> bool {
        matches!(self.status, MutantStatus::Timeout)
            && !self.flags.contains(AttemptFlags::SETTLED)
            && !self.flags.contains(AttemptFlags::NO_RESULT)
    }
}
