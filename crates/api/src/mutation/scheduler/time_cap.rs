//! The cap of test time of one mutant (issue #5501).
//!
//! A mutant with thousands of covering tests costs minutes when it survives,
//! because a survivor runs each covering test. The cap compares the estimate
//! of a job, 1.5 times the dry-run time of its covering tests and the setup
//! time of their files, with `--mutant-time-cap`. A wider job runs only the
//! first tests of its run order whose estimate fits in the cap. A kill by
//! one of them decides `killed`. With no kill the mutant is `pending` with
//! the reason `mutant-time-cap`: it did not run each covering test, so it is
//! no survivor, and the result cache does not store it.

use std::sync::Mutex;
use std::time::Duration;

use fallow_output::MutantStatus;
use rustc_hash::{FxHashMap, FxHashSet};

use super::kill_order::KillOrder;
use super::window::{loop_budget_ms, scaled_ms, timeout_ms};
use super::{Attempt, DryRunFacts, Job, ScheduleConfig, ScheduleOutcome, SchedulePlan, split};

/// What the cap left out of the run of one mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CappedMutant {
    /// The covering tests of the mutant.
    pub covering_tests: usize,
    /// The tests that the capped run ran.
    pub tests_run: usize,
    /// The estimate of each covering test: 1.5 times their dry-run time and
    /// the setup time of their files, in milliseconds.
    pub estimated_test_ms: u64,
}

/// The cap of the first pass and the mutants that it cut.
#[derive(Debug)]
pub(super) struct TimeCap {
    cap_ms: u64,
    /// The facts and the covering tests of each cut job.
    capped: Mutex<FxHashMap<String, (CappedMutant, Vec<String>)>>,
}

impl TimeCap {
    /// Runs the first tests of `job` whose estimate fits in the cap, at
    /// least one. A runner without a test filter runs whole test files, so
    /// with `whole_files` the kept tests grow to each test of their files.
    /// A job that fits keeps each test. A capped job gets the timeouts of
    /// its own tests and no confirmation set.
    fn cut(&self, facts: &DryRunFacts, job: &mut Job, whole_files: bool) {
        if job.estimate_ms <= self.cap_ms || job.part.is_some() || !job.targets.is_empty() {
            return;
        }
        let count = kept_count(facts, &job.tests, self.cap_ms);
        let kept: Vec<String> = if whole_files {
            let file_of = |test: &String| facts.passing.get(test).map(|(file, _)| file.clone());
            let files: FxHashSet<String> = job.tests[..count].iter().filter_map(file_of).collect();
            job.tests
                .iter()
                .filter(|test| file_of(test).is_some_and(|file| files.contains(&file)))
                .cloned()
                .collect()
        } else {
            job.tests[..count].to_vec()
        };
        if kept.len() == job.tests.len() {
            return;
        }
        let tests_ms: f64 = kept
            .iter()
            .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
            .sum();
        let setup_ms = facts.setup_of(&kept);
        if let Ok(mut capped) = self.capped.lock() {
            let facts = CappedMutant {
                covering_tests: job.tests.len(),
                tests_run: kept.len(),
                estimated_test_ms: job.estimate_ms,
            };
            capped.insert(job.id.clone(), (facts, job.tests.clone()));
        }
        job.tests = kept;
        job.test_files = split::files_of(facts, &job.tests);
        job.timeout_ms = timeout_ms(tests_ms);
        job.loop_budget_ms = loop_budget_ms(job.timeout_ms);
        job.setup_ms = scaled_ms(setup_ms);
        job.estimate_ms = scaled_ms(tests_ms + setup_ms);
        job.confirmation = None;
        job.retry_extra_ms = 0;
    }

    /// True when the first pass cut `id`.
    fn cut_job(&self, id: &str) -> bool {
        self.capped
            .lock()
            .is_ok_and(|capped| capped.contains_key(id))
    }

    /// Gives each capped job with no detection the status `pending` and
    /// lists it in `outcome`: a survivor, and a job whose kept tests all
    /// failed in a control run (`no_coverage`), because the tests after the
    /// cap did not run. A capped kill keeps its status, but its kill matrix
    /// is not complete.
    fn settle(&self, attempts: &mut [(Job, Attempt)], outcome: &mut ScheduleOutcome) {
        let Ok(capped) = self.capped.lock() else {
            return;
        };
        for (job, attempt) in attempts {
            let Some((facts, _)) = capped.get(&job.id) else {
                continue;
            };
            attempt.kill_matrix_complete = false;
            if matches!(
                attempt.status,
                MutantStatus::Survived | MutantStatus::NoCoverage
            ) {
                attempt.status = MutantStatus::Pending;
                attempt.dropped_tests.clear();
                outcome.capped.insert(job.id.clone(), *facts);
            }
        }
    }

    /// Lists each covering test of a cut job in the report, also after the
    /// retry of a timeout, which runs the kept tests only.
    fn restore_covering(&self, outcome: &mut ScheduleOutcome) {
        let Ok(capped) = self.capped.lock() else {
            return;
        };
        for (id, (_, covering)) in capped.iter() {
            if let Some(result) = outcome.results.get_mut(id) {
                result.covering_tests.clone_from(covering);
                result.covering_tests.sort_unstable();
            }
        }
    }
}

/// The count of the first `tests` whose estimate fits in `cap_ms`, at least
/// one.
fn kept_count(facts: &DryRunFacts, tests: &[String], cap_ms: u64) -> usize {
    let mut files: FxHashSet<&str> = FxHashSet::default();
    let (mut tests_ms, mut setup_ms) = (0.0_f64, 0.0_f64);
    let mut kept = 0;
    for test in tests {
        let (file, duration) = facts
            .passing
            .get(test)
            .map_or(("", 0.0), |(file, duration)| (file.as_str(), *duration));
        let file_setup = if files.contains(file) {
            0.0
        } else {
            facts.file_setup.get(file).copied().unwrap_or(0.0)
        };
        if kept > 0 && scaled_ms(tests_ms + duration + setup_ms + file_setup) > cap_ms {
            break;
        }
        files.insert(file);
        tests_ms += duration;
        setup_ms += file_setup;
        kept += 1;
    }
    kept
}

/// The rules that a worker applies when it starts a job of the first pass:
/// the kill order of #5500 and the cap of #5501.
#[derive(Debug)]
pub(super) struct JobStart {
    pub(super) order: Option<KillOrder>,
    cap: Option<TimeCap>,
}

impl JobStart {
    /// The rules of a run. A `--kill-matrix-for` run has no cap: its target
    /// tests run first and decide the status.
    pub(super) fn for_run(
        plan: &SchedulePlan,
        config: &ScheduleConfig,
        outcome: &ScheduleOutcome,
    ) -> Self {
        let cap = config
            .mutant_time_cap
            .filter(|_| config.targets.is_empty())
            .map(|cap| TimeCap {
                cap_ms: duration_ms(cap),
                capped: Mutex::default(),
            });
        Self {
            order: KillOrder::for_run(plan, config, outcome),
            cap,
        }
    }

    /// Orders the tests of `job` and applies the cap. Gives the count of
    /// tests that the kills moved to the front and that stay in the job.
    pub(super) fn prepare(&self, facts: &DryRunFacts, job: &mut Job, whole_files: bool) -> usize {
        let promoted = self.order.as_ref().map_or(0, |order| order.reorder(job));
        if let Some(cap) = &self.cap {
            cap.cut(facts, job, whole_files);
        }
        promoted.min(job.tests.len())
    }

    /// The attempt that the journal records for `job`: a capped kill has no
    /// complete kill matrix, the same as after [`Self::settle`].
    pub(super) fn journaled(&self, job: &Job, attempt: &Attempt) -> Attempt {
        let cut = self.cap.as_ref().is_some_and(|cap| cap.cut_job(&job.id));
        Attempt {
            kill_matrix_complete: attempt.kill_matrix_complete && !cut,
            ..attempt.clone()
        }
    }

    /// Lists each covering test of a cut job, see
    /// [`TimeCap::restore_covering`].
    pub(super) fn restore_covering(&self, outcome: &mut ScheduleOutcome) {
        if let Some(cap) = &self.cap {
            cap.restore_covering(outcome);
        }
    }

    /// Settles the capped jobs of the first pass, see [`TimeCap::settle`].
    pub(super) fn settle(&self, attempts: &mut [(Job, Attempt)], outcome: &mut ScheduleOutcome) {
        if let Some(cap) = &self.cap {
            cap.settle(attempts, outcome);
        }
    }
}

/// `duration` in whole milliseconds, saturated.
fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
