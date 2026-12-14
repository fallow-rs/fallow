//! The window of the retry of a watchdog timeout (issue #5561).
//!
//! The watchdog stops a run that gives no result in `timeout_ms`, the setup
//! time and a grace. Under very high host load, a run that a test kills on a
//! quiet host can need more than that, also in the doubled retry. The
//! watchdog stops the companion, so no control run measures the host at that
//! moment.
//!
//! Before the retry of such a timeout, the worker runs the same tests with
//! no active mutant on the retry companion. That control run has a wide
//! watchdog: [`LOAD_FACTOR_CAP`] times the doubled window, clipped to the
//! time budget. A control run cannot hang, because each of its tests passed
//! in the dry run. Its time measures the host at the moment of the retry.
//! The retry then gets twice the window of that measured time when that is
//! wider than the doubled window. The watchdog of the retry stays inside the
//! time budget that is left after the control run, so the overrun limit of
//! a timeout retry does not change.
//!
//! A real hang on a quiet host costs one more control run. A real hang on a
//! loaded host costs a retry window that grows with the load, at most
//! [`LOAD_FACTOR_CAP`] times the doubled window.

use std::time::Duration;

use super::{
    Capabilities, EnsureError, Job, ScheduleError, WATCHDOG_GRACE_MS, Worker, reserve, timeout_ms,
};

/// The widest window of the control run and of the retry, as a factor on
/// the doubled watchdog wait.
const LOAD_FACTOR_CAP: u64 = 8;

impl Job {
    /// The job with the watchdog wait `limit_ms`: `timeout_ms` gets the
    /// part of `limit_ms` that the setup time and the grace leave. The
    /// callers give a `limit_ms` of at least [`Job::watchdog_ms`], so the
    /// timeout does not get shorter.
    fn within(&self, limit_ms: u64) -> Self {
        let per_pass = limit_ms.saturating_sub(WATCHDOG_GRACE_MS) / self.run_passes();
        Self {
            timeout_ms: per_pass.saturating_sub(self.setup_ms),
            ..self.clone()
        }
    }

    /// Recomputes a load-expanded confirmation window against the remaining
    /// time budget `budget_left_ms` right before dispatch. When the window no
    /// longer fits: clamps down to `budget_left_ms` if the base doubled window
    /// still fits, or returns `None` so the confirmation stays unretried
    /// instead of overrunning the deadline with a stale expanded window.
    pub(super) fn clamp_load_window(&self, budget_left_ms: Option<u64>) -> Option<Self> {
        let Some((base_timeout, base_setup)) = self.load_widened_from else {
            return Some(self.clone());
        };
        let Some(left) = budget_left_ms else {
            return Some(self.clone());
        };
        if self.watchdog_ms() <= left {
            return Some(self.clone());
        }
        // The window below is for one pass of the tests.
        let left = left.saturating_sub(WATCHDOG_GRACE_MS) / self.run_passes() + WATCHDOG_GRACE_MS;
        let base_watchdog = base_timeout
            .saturating_add(base_setup)
            .saturating_add(WATCHDOG_GRACE_MS);
        if left < base_watchdog {
            return None;
        }
        let setup_ms = if self.setup_ms.saturating_add(WATCHDOG_GRACE_MS) <= left {
            let max_setup = left.saturating_sub(base_timeout.saturating_add(WATCHDOG_GRACE_MS));
            self.setup_ms.min(max_setup).max(base_setup)
        } else {
            base_setup
        };
        let timeout_ms = left
            .saturating_sub(setup_ms.saturating_add(WATCHDOG_GRACE_MS))
            .max(base_timeout);
        Some(Self {
            timeout_ms,
            setup_ms,
            ..self.clone()
        })
    }
}

impl Worker<'_> {
    /// The time left before the deadline of the run, in ms. `None` without
    /// a time budget.
    pub(super) fn budget_left_ms(&self) -> Option<u64> {
        let at = self.config.deadline?;
        let left = at.saturating_duration_since(self.config.clock.now());
        Some(u64::try_from(left.as_millis()).unwrap_or(u64::MAX))
    }

    /// The widest watchdog wait of a run that starts now: `cap`, and not
    /// past the deadline of the run.
    fn limit_ms(&self, cap: u64) -> u64 {
        self.budget_left_ms().map_or(cap, |left| cap.min(left))
    }

    /// The retry `job` of a watchdog timeout with a window that a control
    /// run on this companion measured. Gives `job` unchanged when the
    /// companion cannot start, the control run does not pass, the measured
    /// window is not wider, or the time budget has no room for a wider one.
    ///
    /// A runner with no hot switch reloads before the control run. When
    /// that reload restarts the companion, the control run has no companion
    /// to measure, so such a worker skips it.
    ///
    /// # Errors
    ///
    /// Returns a [`ScheduleError`] when the companion start fails in a way
    /// that stops the run.
    pub(super) fn widen_for_load(
        &mut self,
        job: &Job,
        caps: Capabilities,
    ) -> Result<Job, ScheduleError> {
        if reserve::expired(self.config) || (!caps.hot_switch && self.restarts_on_reload) {
            return Ok(job.clone());
        }
        match self.ensure_for(job, caps) {
            Ok(_) => {}
            Err(EnsureError::Fatal(error)) => return Err(error),
            Err(EnsureError::Fault(..)) => {
                self.reset();
                return Ok(job.clone());
            }
        }
        let cap = job.watchdog_ms().saturating_mul(LOAD_FACTOR_CAP);
        let limit = self.limit_ms(cap);
        if limit <= job.watchdog_ms() {
            return Ok(job.clone());
        }
        let probe = job.within(limit);
        let started = self.config.clock.now();
        let Some(measured_ms) = self.control_ms(&probe, caps) else {
            return Ok(job.clone());
        };
        let wall = self.config.clock.now().saturating_duration_since(started);
        // Each probe test ran and passed, so a taken test needs no proof run.
        for test in &probe.tests {
            self.unproven.remove(test);
        }
        // The control run used part of the time budget. The retry gets only
        // the time that is left, and never less than the doubled window.
        let limit = self.limit_ms(limit).max(job.watchdog_ms());
        let mut wide = widened(job, measured_ms.min(limit), wall, limit);
        if wide.watchdog_ms() > job.watchdog_ms() {
            wide.load_widened_from = Some((job.timeout_ms, job.setup_ms));
            self.memo.load.note(self.config.clock.now());
        }
        Ok(wide)
    }
}

/// `job` with twice the window of a control run of `measured_ms` that took
/// `wall`, when that window is wider. The watchdog wait stays at most
/// `limit_ms`, and never below the doubled wait of `job`.
fn widened(job: &Job, measured_ms: u64, wall: Duration, limit_ms: u64) -> Job {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a test time in ms is far below 2^52"
    )]
    let timeout = timeout_ms(measured_ms as f64).saturating_mul(2);
    let wall_ms = u64::try_from(wall.as_millis()).unwrap_or(u64::MAX);
    let setup = wall_ms.saturating_sub(measured_ms).saturating_mul(2);
    let wide = Job {
        timeout_ms: job.timeout_ms.max(timeout),
        setup_ms: job.setup_ms.max(setup),
        ..job.clone()
    };
    if wide.watchdog_ms() <= job.watchdog_ms() {
        return job.clone();
    }
    if wide.watchdog_ms() <= limit_ms {
        return wide;
    }
    job.within(limit_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(timeout_ms: u64, setup_ms: u64) -> Job {
        Job {
            timeout_ms,
            setup_ms,
            id: "m1".to_owned(),
            tests: Vec::new(),
            targets: Vec::new(),
            loop_budget_ms: 1000,
            static_mutant: false,
            test_files: Vec::new(),
            cache_key: None,
            confirmation: None,
            first_tests: Vec::new(),
            retry_extra_ms: 0,
            estimate_ms: 0,
            part: None,
            loop_settles: true,
            watchdog_retry: true,
            load_widened_from: None,
            error_kill_retry: false,
            partial_stages: false,
            isolate_passing_batches: false,
        }
    }

    #[test]
    fn a_fast_control_run_keeps_the_doubled_window() {
        let retry = job(13_000, 0);
        let wide = widened(&retry, 800, Duration::from_millis(800), 96_000);
        assert_eq!(wide.timeout_ms, 13_000);
    }

    #[test]
    fn a_slow_control_run_gives_twice_its_window() {
        let retry = job(10_000, 0);
        let wide = widened(&retry, 20_000, Duration::from_secs(20), 960_000);
        assert_eq!(wide.timeout_ms, 2 * (30_000 + 5000));
    }

    #[test]
    fn the_setup_time_of_the_control_run_widens_the_setup_time() {
        let retry = job(10_000, 1000);
        let wide = widened(&retry, 20_000, Duration::from_secs(26), 960_000);
        assert_eq!(wide.setup_ms, 12_000);
    }

    #[test]
    fn the_widened_watchdog_stays_inside_the_limit() {
        let retry = job(10_000, 1000);
        let wide = widened(&retry, 60_000, Duration::from_millis(60_000), 50_000);
        assert_eq!(wide.watchdog_ms(), 50_000);
    }

    #[test]
    fn a_clipped_window_keeps_the_setup_time_of_the_doubled_retry() {
        let retry = job(10_000, 1000);
        let wide = widened(&retry, 60_000, Duration::from_secs(90), 50_000);
        assert_eq!((wide.setup_ms, wide.timeout_ms), (1000, 47_000));
    }
}
