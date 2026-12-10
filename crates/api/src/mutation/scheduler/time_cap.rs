//! The cap of test time of one mutant (issues #5501 and #5538).
//!
//! A mutant with thousands of covering tests costs minutes when it survives,
//! because a survivor runs each covering test. When the estimate of a job,
//! 1.5 times the dry-run time of its covering tests and the setup time of
//! their files, is more than `--mutant-time-cap`, the job runs in stages.
//! Each stage runs the next tests of the run order. The cap compares the
//! measured time of the stages, not the estimate: dry-run times grow with
//! host load and with the worker count, so a decision on the estimate
//! changes between runs of the same input. A kill in a stage decides
//! `killed`. When the measured time reaches the cap before each covering
//! test ran, the mutant is `pending` with the reason `mutant-time-cap`: it
//! did not run each covering test, so it is no survivor, and the result
//! cache does not store it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use fallow_output::MutantStatus;
use rustc_hash::{FxHashMap, FxHashSet};

use super::kill_order::KillOrder;
use super::window::{loop_budget_ms, scaled_ms, timeout_ms};
use super::{
    Attempt, DryRunFacts, Job, Phase, ScheduleConfig, ScheduleError, ScheduleOutcome, SchedulePlan,
    Worker, split,
};

/// What the cap left out of the run of one mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CappedMutant {
    /// The covering tests of the mutant.
    pub covering_tests: usize,
    /// The tests that the capped run ran.
    pub tests_run: usize,
    /// The estimate of each covering test: 1.5 times their dry-run time and
    /// the setup time of their files, in milliseconds. An estimate over the
    /// cap makes the job run in stages.
    pub estimated_test_ms: u64,
    /// The cap, in milliseconds. The measured time of the stages reached it.
    pub cap_ms: u64,
}

/// The cap of the first pass and the jobs that ran in stages.
#[derive(Debug)]
pub(super) struct TimeCap {
    cap_ms: u64,
    /// The mutants that reached the cap before each covering test ran.
    capped: Mutex<FxHashMap<String, CappedMutant>>,
    /// The covering tests of each staged job that ended before its last
    /// stage. The phase records such a job with the tests that ran.
    covering: Mutex<FxHashMap<String, Vec<String>>>,
}

impl TimeCap {
    /// True when `job` runs in stages: its estimate is over the cap.
    fn stages(&self, job: &Job) -> bool {
        job.estimate_ms > self.cap_ms && job.part.is_none() && job.targets.is_empty()
    }

    /// Lists `job` as a mutant that reached the cap after `tests_run` tests.
    fn note_capped(&self, job: &Job, tests_run: usize) {
        if let Ok(mut capped) = self.capped.lock() {
            capped.insert(
                job.id.clone(),
                CappedMutant {
                    covering_tests: job.tests.len(),
                    tests_run,
                    estimated_test_ms: job.estimate_ms,
                    cap_ms: self.cap_ms,
                },
            );
        }
    }

    /// True when the cap stopped `id`.
    fn capped_job(&self, id: &str) -> bool {
        self.capped
            .lock()
            .is_ok_and(|capped| capped.contains_key(id))
    }

    /// Gives each capped job with no detection the status `pending` and
    /// lists it in `outcome`: a survivor, and a job whose run tests all
    /// failed in a control run (`no_coverage`), because the tests after the
    /// cap did not run.
    fn settle(&self, attempts: &mut [(Job, Attempt)], outcome: &mut ScheduleOutcome) {
        let Ok(capped) = self.capped.lock() else {
            return;
        };
        for (job, attempt) in attempts {
            let Some(facts) = capped.get(&job.id) else {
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

    /// Lists each covering test of a staged job that ended early in the
    /// report, also after the retry of a timeout, which runs the tests that
    /// ran.
    fn restore_covering(&self, outcome: &mut ScheduleOutcome) {
        let Ok(covering) = self.covering.lock() else {
            return;
        };
        for (id, tests) in covering.iter() {
            if let Some(result) = outcome.results.get_mut(id) {
                result.covering_tests.clone_from(tests);
                result.covering_tests.sort_unstable();
            }
        }
    }
}

/// The count of the first `tests` whose estimate fits in `budget_ms`, at
/// least one.
fn kept_count(facts: &DryRunFacts, tests: &[String], budget_ms: u64) -> usize {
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
        if kept > 0 && scaled_ms(tests_ms + duration + setup_ms + file_setup) > budget_ms {
            break;
        }
        files.insert(file);
        tests_ms += duration;
        setup_ms += file_setup;
        kept += 1;
    }
    kept
}

/// Splits `rest` into the next stage, the first tests whose estimate fits in
/// `budget_ms`, and the tests after it. A runner without a test filter runs
/// whole test files, so with `whole_files` the stage grows to each test of
/// its files.
fn next_stage(
    facts: &DryRunFacts,
    rest: Vec<String>,
    budget_ms: u64,
    whole_files: bool,
) -> (Vec<String>, Vec<String>) {
    let count = kept_count(facts, &rest, budget_ms);
    if !whole_files {
        let mut stage = rest;
        let after = stage.split_off(count);
        return (stage, after);
    }
    let file_of = |test: &String| facts.passing.get(test).map(|(file, _)| file.clone());
    let files: FxHashSet<String> = rest[..count].iter().filter_map(file_of).collect();
    let (stage, after): (Vec<String>, Vec<String>) = rest
        .iter()
        .cloned()
        .partition(|test| file_of(test).is_some_and(|file| files.contains(&file)));
    if stage.is_empty() {
        let mut stage = rest;
        let after = stage.split_off(count);
        return (stage, after);
    }
    (stage, after)
}

/// `job` with only `tests`: the timeouts of these tests and no confirmation
/// set.
fn narrowed(facts: &DryRunFacts, job: &Job, tests: Vec<String>) -> Job {
    let tests_ms: f64 = tests
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
        .sum();
    let setup_ms = facts.setup_of(&tests);
    let timeout_ms = timeout_ms(tests_ms);
    Job {
        test_files: split::files_of(facts, &tests),
        tests,
        timeout_ms,
        loop_budget_ms: loop_budget_ms(timeout_ms),
        setup_ms: scaled_ms(setup_ms),
        estimate_ms: scaled_ms(tests_ms + setup_ms),
        confirmation: None,
        first_tests: Vec::new(),
        retry_extra_ms: 0,
        ..job.clone()
    }
}

/// The estimate budget of the next stage: the cap time that is left, in the
/// estimate units of the stages that ran. `None` when the measured time
/// reached the cap.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "millisecond values far below 2^52, the result is clamped"
)]
fn stage_budget(cap_ms: u64, spent_ms: u64, ran_estimate_ms: u64) -> Option<u64> {
    if spent_ms >= cap_ms {
        return None;
    }
    if spent_ms == 0 {
        return Some(u64::MAX);
    }
    let per_ms = ran_estimate_ms.max(1) as f64 / spent_ms as f64;
    let budget = ((cap_ms - spent_ms) as f64 * per_ms).floor();
    Some(if budget >= u64::MAX as f64 {
        u64::MAX
    } else {
        budget as u64
    })
}

/// The measured time of an attempt: the run time that the companion gives,
/// else the wall time of the request, at least 1 ms. A stage that measures 0
/// ms would give the next stage an unbounded budget.
fn measured_ms(attempt: &Attempt, started: Instant) -> u64 {
    attempt
        .duration_ms
        .unwrap_or_else(|| u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
        .max(1)
}

/// The status of a stage that lets the next stage run.
const fn continues(status: MutantStatus) -> bool {
    matches!(status, MutantStatus::Survived | MutantStatus::NoCoverage)
}

impl Phase<'_> {
    /// Runs `job` in stages when its estimate is over the cap, see the
    /// module documentation. Gives the job that the phase records: `job`
    /// when each covering test ran, otherwise `job` with the tests that ran.
    /// `None` when `job` does not run in stages.
    pub(super) fn run_staged(
        &self,
        worker: &mut Worker<'_>,
        job: &Job,
    ) -> Option<Result<(Job, Attempt), ScheduleError>> {
        let cap = self.start?.cap.as_ref()?;
        if !cap.stages(job) {
            return None;
        }
        Some(self.stages(cap, worker, job))
    }

    fn stages(
        &self,
        cap: &TimeCap,
        worker: &mut Worker<'_>,
        job: &Job,
    ) -> Result<(Job, Attempt), ScheduleError> {
        let whole_files = !self.caps.test_filter;
        let (mut ran, mut rest) = (Vec::new(), job.tests.clone());
        let (mut spent_ms, mut survived) = (0_u64, false);
        let mut merged = Attempt::decided(MutantStatus::NoCoverage, None, None);
        merged.kill_matrix_complete = true;
        let mut budget_ms = cap.cap_ms;
        loop {
            let (stage, after) = next_stage(self.facts, rest, budget_ms, whole_files);
            rest = after;
            let stage_job = narrowed(self.facts, job, stage);
            let started = Instant::now();
            let attempt = worker.run_with_retry(&stage_job, self.caps)?;
            spent_ms = spent_ms.saturating_add(measured_ms(&attempt, started));
            ran.extend(stage_job.tests);
            merged = merge(merged, attempt);
            survived |= merged.status == MutantStatus::Survived;
            if !continues(merged.status) || rest.is_empty() {
                break;
            }
            let ran_estimate = narrowed(self.facts, job, ran.clone()).estimate_ms;
            match stage_budget(cap.cap_ms, spent_ms, ran_estimate) {
                Some(next) => budget_ms = next,
                None => {
                    cap.note_capped(job, ran.len());
                    break;
                }
            }
        }
        merged.duration_ms = Some(spent_ms);
        if survived && continues(merged.status) {
            merged.status = MutantStatus::Survived;
            merged.settled = false;
        }
        if rest.is_empty() {
            return Ok((job.clone(), merged));
        }
        merged.kill_matrix_complete = false;
        if let Ok(mut covering) = cap.covering.lock() {
            covering.insert(job.id.clone(), job.tests.clone());
        }
        let mut partial = narrowed(self.facts, job, ran);
        partial.partial_stages = true;
        Ok((partial, merged))
    }
}

/// The attempt of the stages so far, `merged`, and the next stage. The
/// status and the killer come from the last stage, the issue from the last
/// stage that has one.
fn merge(merged: Attempt, stage: Attempt) -> Attempt {
    let mut killing_tests = merged.killing_tests;
    killing_tests.extend(stage.killing_tests);
    killing_tests.sort_unstable();
    killing_tests.dedup();
    let mut dropped_tests = merged.dropped_tests;
    dropped_tests.extend(stage.dropped_tests);
    Attempt {
        killing_tests,
        dropped_tests,
        kill_matrix_complete: merged.kill_matrix_complete && stage.kill_matrix_complete,
        issue: stage.issue.or(merged.issue),
        ..stage
    }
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
                covering: Mutex::default(),
            });
        Self {
            order: KillOrder::for_run(plan, config, outcome),
            cap,
        }
    }

    /// Orders the tests of `job`. Gives the count of tests that the kills
    /// moved to the front.
    pub(super) fn prepare(&self, job: &mut Job) -> usize {
        let promoted = self.order.as_ref().map_or(0, |order| order.reorder(job));
        promoted.min(job.tests.len())
    }

    /// True when `job` runs in stages on one worker, so it does not split.
    pub(super) fn stages(&self, job: &Job) -> bool {
        self.cap.as_ref().is_some_and(|cap| cap.stages(job))
    }

    /// The attempt that the journal records for `job`: a capped job has no
    /// complete kill matrix, the same as after [`Self::settle`].
    pub(super) fn journaled(&self, job: &Job, attempt: &Attempt) -> Attempt {
        let cut = self.cap.as_ref().is_some_and(|cap| cap.capped_job(&job.id));
        Attempt {
            kill_matrix_complete: attempt.kill_matrix_complete && !cut,
            ..attempt.clone()
        }
    }

    /// Lists each covering test of a staged job that ended early, see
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn facts(tests: &[(&str, &str, f64)]) -> DryRunFacts {
        DryRunFacts {
            passing: tests
                .iter()
                .map(|(test, file, ms)| ((*test).to_owned(), ((*file).to_owned(), *ms)))
                .collect(),
            covering: FxHashMap::default(),
            static_ids: FxHashSet::default(),
            baseline: Vec::new(),
            file_setup: BTreeMap::new(),
            foreign_durations: FxHashSet::default(),
        }
    }

    fn ids(tests: &[&str]) -> Vec<String> {
        tests.iter().map(|test| (*test).to_owned()).collect()
    }

    #[test]
    fn a_stage_of_whole_files_with_an_unknown_first_test_still_makes_progress() {
        let facts = facts(&[("b", "f.test.ts", 10.0)]);
        let (stage, rest) = next_stage(&facts, ids(&["unknown", "b"]), 1, true);
        assert_eq!(stage, ids(&["unknown"]));
        assert_eq!(rest, ids(&["b"]));
    }

    #[test]
    fn a_stage_of_whole_files_keeps_each_test_of_its_files() {
        let facts = facts(&[
            ("a", "f.test.ts", 10.0),
            ("b", "g.test.ts", 10.0),
            ("c", "f.test.ts", 10.0),
        ]);
        let (stage, rest) = next_stage(&facts, ids(&["a", "b", "c"]), 1, true);
        assert_eq!(stage, ids(&["a", "c"]));
        assert_eq!(rest, ids(&["b"]));
    }

    #[test]
    fn the_next_stage_gets_the_cap_time_left_in_estimate_units() {
        assert_eq!(stage_budget(100, 100, 50), None);
        assert_eq!(stage_budget(100, 150, 50), None);
        assert_eq!(stage_budget(100, 20, 80), Some(320));
        assert_eq!(stage_budget(100, 1, 0), Some(99));
    }

    #[test]
    fn a_stage_that_measures_zero_counts_one_millisecond() {
        let attempt = Attempt::decided(MutantStatus::Survived, None, Some(0));
        assert_eq!(measured_ms(&attempt, Instant::now()), 1);
    }

    #[test]
    fn a_merged_stage_keeps_the_issue_of_an_earlier_stage() {
        let mut first = Attempt::decided(MutantStatus::Survived, None, Some(5));
        first.issue = Some(super::super::ScheduleIssue {
            code: "runtime-error",
            message: "first".to_owned(),
            mutant_id: None,
            stderr_tail: None,
        });
        let second = Attempt::uncovered(ids(&["t9"]));
        let merged = merge(first, second);
        assert_eq!(merged.status, MutantStatus::NoCoverage);
        assert_eq!(merged.dropped_tests, ids(&["t9"]));
        assert_eq!(
            merged.issue.map(|issue| issue.message),
            Some("first".to_owned())
        );
    }
}
