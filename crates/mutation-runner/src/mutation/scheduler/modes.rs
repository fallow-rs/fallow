//! The mutant runs and their time in each worker mode of the companion, and
//! the worker checks that decided the modes.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::super::protocol::{RunResult, RunWorkerMode};
use super::Job;
use super::classification::{AttemptEvidence, classify};

/// The runner executions of one worker mode and the sum of their run times.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeUse {
    pub runs: usize,
    pub duration_ms: u64,
}

/// The use of each worker mode, for the report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkerModeCounts {
    pub isolated: ModeUse,
    pub shared: ModeUse,
    pub reused: ModeUse,
    /// The `check_workers` requests (`runs`) and their time.
    pub checks: ModeUse,
    /// The `check_workers` requests that gave no answer before their
    /// watchdog or the time budget ended.
    pub check_timeouts: usize,
}

#[derive(Debug, Default)]
struct ModeTally {
    runs: AtomicUsize,
    duration_ms: AtomicU64,
}

impl ModeTally {
    fn read(&self) -> ModeUse {
        ModeUse {
            runs: self.runs.load(Ordering::Relaxed),
            duration_ms: self.duration_ms.load(Ordering::Relaxed),
        }
    }
}

/// Counts the worker mode of each mutant run over all workers of a run.
#[derive(Debug, Default)]
pub(super) struct WorkerModeTally {
    isolated: ModeTally,
    shared: ModeTally,
    reused: ModeTally,
    checks: ModeTally,
    check_timeouts: AtomicUsize,
}

impl WorkerModeTally {
    /// Counts one `check_workers` request with its time, also a request
    /// with no answer. `timed_out` marks a request that the watchdog or the
    /// time budget stopped.
    pub(super) fn record_check(&self, duration: std::time::Duration, timed_out: bool) {
        self.checks.runs.fetch_add(1, Ordering::Relaxed);
        if timed_out {
            self.check_timeouts.fetch_add(1, Ordering::Relaxed);
        }
        let ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        self.checks.duration_ms.fetch_add(ms, Ordering::Relaxed);
    }

    /// Counts one mutant run with its run time. A run with no mode adds
    /// nothing.
    pub(super) fn record(&self, mode: Option<RunWorkerMode>, duration_ms: Option<f64>) {
        let tally = match mode {
            Some(RunWorkerMode::Isolated) => &self.isolated,
            Some(RunWorkerMode::Shared) => &self.shared,
            Some(RunWorkerMode::Reused) => &self.reused,
            None => return,
        };
        tally.runs.fetch_add(1, Ordering::Relaxed);
        tally
            .duration_ms
            .fetch_add(whole_ms(duration_ms), Ordering::Relaxed);
    }

    /// Adds the counts of `other`.
    pub(super) fn add(&self, other: &Self) {
        for (own, more) in [
            (&self.isolated, &other.isolated),
            (&self.shared, &other.shared),
            (&self.reused, &other.reused),
            (&self.checks, &other.checks),
        ] {
            let more = more.read();
            own.runs.fetch_add(more.runs, Ordering::Relaxed);
            own.duration_ms
                .fetch_add(more.duration_ms, Ordering::Relaxed);
        }
        self.check_timeouts.fetch_add(
            other.check_timeouts.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
    }

    /// Counts the worker mode of each execution in `result`.
    fn record_result(&self, result: &RunResult) {
        if result.worker_runs.is_empty() {
            self.record(result.worker_mode, result.duration_ms);
        } else {
            for run in &result.worker_runs {
                self.record(Some(run.worker_mode), Some(run.duration_ms));
            }
        }
    }

    /// Counts the worker mode of a mutant run, also when the scheduler then
    /// rejects its result, and classifies the result.
    pub(super) fn classified(
        &self,
        job: &Job,
        tests: &[String],
        result: &RunResult,
    ) -> AttemptEvidence {
        self.record_result(result);
        classify(job, tests, result)
    }

    /// The use of each mode, or `None` when no mutant run stated a mode and
    /// no check ran.
    pub(super) fn counts(&self) -> Option<WorkerModeCounts> {
        let counts = WorkerModeCounts {
            isolated: self.isolated.read(),
            shared: self.shared.read(),
            reused: self.reused.read(),
            checks: self.checks.read(),
            check_timeouts: self.check_timeouts.load(Ordering::Relaxed),
        };
        let runs = counts.isolated.runs + counts.shared.runs + counts.reused.runs;
        (runs + counts.checks.runs > 0).then_some(counts)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a finite, non-negative run time in ms fits in u64"
)]
fn whole_ms(duration_ms: Option<f64>) -> u64 {
    duration_ms
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .map_or(0, |ms| ms.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_runs_and_time_of_each_mode() {
        let tally = WorkerModeTally::default();
        assert_eq!(tally.counts(), None);
        tally.record(None, Some(5.0));
        assert_eq!(tally.counts(), None);
        tally.record(Some(RunWorkerMode::Reused), Some(10.4));
        tally.record(Some(RunWorkerMode::Reused), None);
        tally.record(Some(RunWorkerMode::Isolated), Some(150.6));
        assert_eq!(
            tally.counts(),
            Some(WorkerModeCounts {
                isolated: ModeUse {
                    runs: 1,
                    duration_ms: 151,
                },
                shared: ModeUse::default(),
                reused: ModeUse {
                    runs: 2,
                    duration_ms: 10,
                },
                checks: ModeUse::default(),
                check_timeouts: 0,
            })
        );
    }

    #[test]
    fn counts_the_checks_and_their_time() {
        let tally = WorkerModeTally::default();
        tally.record_check(std::time::Duration::from_millis(1_500), false);
        tally.record_check(std::time::Duration::from_millis(500), true);
        let counts = tally.counts().expect("a check counts");
        assert_eq!(
            counts.checks,
            ModeUse {
                runs: 2,
                duration_ms: 2_000,
            }
        );
        assert_eq!(counts.check_timeouts, 1);
        assert_eq!(counts.isolated, ModeUse::default());
    }

    #[test]
    fn counts_each_sub_run_when_worker_runs_is_present() {
        use super::super::super::protocol::{RunStatus, WorkerRun};
        let tally = WorkerModeTally::default();
        let result = RunResult {
            switch_visit: None,
            mutant_id: Some("m1".to_owned()),
            status: RunStatus::Killed,
            killed_by: Some("t1".to_owned()),
            duration_ms: Some(250.0),
            tests_executed: 1,
            tests: Vec::new(),
            unhandled_errors: Vec::new(),
            loop_timeout: false,
            worker_mode: Some(RunWorkerMode::Reused),
            worker_runs: vec![
                WorkerRun {
                    worker_mode: RunWorkerMode::Reused,
                    duration_ms: 70.0,
                },
                WorkerRun {
                    worker_mode: RunWorkerMode::Isolated,
                    duration_ms: 180.0,
                },
            ],
            isolated_after_pass: false,
            shared_process: false,
        };
        tally.record_result(&result);
        let counts = tally.counts().expect("worker_runs counts");
        assert_eq!(
            counts.reused,
            ModeUse {
                runs: 1,
                duration_ms: 70,
            }
        );
        assert_eq!(
            counts.isolated,
            ModeUse {
                runs: 1,
                duration_ms: 180,
            }
        );
    }
}
