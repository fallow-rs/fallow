//! The check of a kill in a run of part of a test file. A mutant run executes
//! only the covering tests, so a test can run without a test that ran before
//! it in the dry run of its file. A test that depends on the state of such an
//! earlier test fails with no active mutant, and its failure is no kill
//! (issue #6253).
//!
//! A killer that passed in another mutant run without the same earlier tests
//! needs no control run. Otherwise a control run with no active mutant runs
//! the killer alone. The memo gives each killer at most one control run, so
//! the check costs at most one run of one test for each distinct killer. A
//! killer that passes alone needs no earlier test of its file. When the killer fails alone, the mutant runs
//! again with the earlier tests of the file that the run left out, and that
//! run decides. The killer stays a covering test of each other mutant.

use super::window::{loop_budget_ms, timeout_ms};
use super::*;

impl DryRunFacts {
    /// The tests that passed before `test` in the dry run of its file, and
    /// that a run of `ran` left out, in dry-run order. Empty when the test
    /// ran after the same tests as in the dry run, or when the dry run gives
    /// no order for `test`.
    pub(super) fn left_out_before(
        &self,
        ran: &FxHashSet<&str>,
        test: &str,
        is_failed: impl Fn(&str) -> bool,
    ) -> Vec<String> {
        let Some(order) = self
            .passing
            .get(test)
            .and_then(|(file, _)| self.file_order.get(file))
        else {
            return Vec::new();
        };
        let Some(position) = order.iter().position(|earlier| earlier == test) else {
            return Vec::new();
        };
        order[..position]
            .iter()
            .filter(|earlier| {
                !ran.contains(earlier.as_str())
                    && self.passing.contains_key(*earlier)
                    && !is_failed(earlier)
            })
            .cloned()
            .collect()
    }
}

/// The result of the check of a kill in a run of part of a test file.
pub(super) enum PartialCheck {
    /// The check keeps the attempt. The other kill checks still apply.
    Kept(Attempt),
    /// The attempt of the run with the left-out tests. Its own run already
    /// had each kill check.
    Rerun(Attempt),
}

impl Worker<'_> {
    /// Keeps each test that passed in the mutant run of `tests` without an
    /// earlier test of its file, with the left-out tests. A later kill by
    /// that test without the same tests then needs no control run.
    pub(super) fn note_partial_passes(&self, tests: &[String], result: &RunResult) {
        let Some(facts) = self.facts else {
            return;
        };
        let memo = self.memo;
        let ran: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
        let passes = result
            .tests
            .iter()
            .filter(|test| test.status == TestStatus::Pass)
            .filter_map(|test| {
                let missing =
                    facts.left_out_before(&ran, &test.test_id, |test| memo.is_failed(test));
                (!missing.is_empty()).then_some((test.test_id.as_str(), missing))
            });
        memo.note_passes_without(passes);
    }

    /// Checks the kill of a first run by a test that ran without an earlier
    /// test of its file. Each result other than a failed killer in the
    /// control run keeps the kill.
    pub(super) fn confirm_partial_kill(
        &mut self,
        (job, caps): (&Job, Capabilities),
        tests: &[String],
        attempt: Attempt,
        bail: bool,
    ) -> Result<PartialCheck, ScheduleError> {
        if attempt.status != MutantStatus::Killed
            || !caps.test_filter
            || !job.first_tests.is_empty()
        {
            return Ok(PartialCheck::Kept(attempt));
        }
        let (Some(facts), Some(killer)) = (self.facts, attempt.killed_by.as_deref()) else {
            return Ok(PartialCheck::Kept(attempt));
        };
        let memo = self.memo;
        let ran: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
        let missing = facts.left_out_before(&ran, killer, |test| memo.is_failed(test));
        if missing.is_empty()
            || memo.passed_without(killer, &missing)
            || !self.fails_alone(killer, job, caps)?
        {
            return Ok(PartialCheck::Kept(attempt));
        }
        let wide = widened(facts, job, missing);
        self.attempt_tests(&wide, caps, bail)
            .map(PartialCheck::Rerun)
    }

    /// True when `killer` fails in a control run of only `killer`. A fault,
    /// a timeout or a run with no result gives false, so the kill stays as
    /// before the check.
    fn fails_alone(
        &mut self,
        killer: &str,
        job: &Job,
        caps: Capabilities,
    ) -> Result<bool, ScheduleError> {
        let alone = [killer.to_owned()];
        let cell = self.memo.partial_cell(killer);
        let Ok(mut known) = cell.lock() else {
            return Ok(false);
        };
        if let Some(failed) = *known {
            return Ok(failed);
        }
        if reserve::expired(self.config) {
            return Ok(false);
        }
        let (outcome, ran) = self.control_run_in(&alone, job, caps, false)?;
        let failed = match &outcome {
            ControlOutcome::Failed(fault) => {
                fault.failed_tests.iter().any(|test| test.test_id == killer)
            }
            ControlOutcome::Passed | ControlOutcome::Fault(_) | ControlOutcome::TimedOut(_) => {
                false
            }
        };
        // A fault of the companion decides nothing, so a later mutant with
        // the same tests runs the control again.
        let decided = !matches!(outcome, ControlOutcome::Fault(_));
        if decided && ran == alone {
            *known = Some(failed);
        }
        Ok(failed)
    }
}

/// `job` with `missing` added to its tests, and a timeout and a loop budget
/// for the added dry-run time.
fn widened(facts: &DryRunFacts, job: &Job, missing: Vec<String>) -> Job {
    let added: f64 = missing
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
        .sum();
    let mut wide = job.clone();
    wide.tests.extend(missing);
    wide.timeout_ms = job.timeout_ms.saturating_add(timeout_ms(added));
    wide.loop_budget_ms = loop_budget_ms(wide.timeout_ms);
    wide.estimate_ms = job.estimate_ms.saturating_add(timeout_ms(added));
    wide
}
