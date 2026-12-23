//! The check of a kill in a run of part of a test file. A mutant run executes
//! only the covering tests, so a test can run without a test that ran before
//! it in the dry run of its file. A test that depends on the state of such an
//! earlier test fails with no active mutant, and its failure is no kill
//! (issue #6253).
//!
//! A control run with no active mutant runs the killer alone. The memo gives
//! each killer at most one control run, so the check costs at most one run
//! of one test for each distinct killer. A killer that passes alone needs no
//! earlier test of its file. When the killer fails alone, the mutant runs
//! again with the earlier tests of the file that the run left out, and that
//! run decides. The killer stays a covering test of each other mutant.
//!
//! The check does not see a killer that passes alone but fails after only
//! some of its earlier tests, or a file whose tests run concurrently, so the
//! report order is not the run order. Such a kill stays.

use super::split::files_of;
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
        self.earlier_in_file(test)
            .iter()
            .filter(|earlier| {
                !ran.contains(earlier.as_str())
                    && self.passing.contains_key(*earlier)
                    && !is_failed(earlier)
            })
            .cloned()
            .collect()
    }

    /// The tests that passed before `test` in the dry run of its file, in
    /// dry-run order. Empty when the dry run gives no order for `test`.
    pub(super) fn earlier_in_file(&self, test: &str) -> &[String] {
        self.passing
            .get(test)
            .and_then(|(file, _)| self.file_order.get(file))
            .and_then(|order| {
                let position = order.iter().position(|earlier| earlier == test)?;
                order.get(..position)
            })
            .unwrap_or_default()
    }

    /// The passing tests of the files of `killers`, from the first test of each
    /// file to its last killer, in dry-run order. Each killer then runs after
    /// the same tests as in the dry run. A file with no dry-run order gives
    /// only its killers.
    pub(super) fn through_killers(&self, killers: &[String]) -> Vec<String> {
        let mut tests = Vec::new();
        for file in files_of(self, killers) {
            let order = self.file_order.get(&file);
            let last =
                order.and_then(|order| order.iter().rposition(|test| killers.contains(test)));
            match (order, last) {
                (Some(order), Some(last)) => tests.extend(
                    order[..=last]
                        .iter()
                        .filter(|test| self.passing.contains_key(*test))
                        .cloned(),
                ),
                _ => tests.extend(
                    killers
                        .iter()
                        .filter(|test| self.passing.get(*test).is_some_and(|(of, _)| *of == file))
                        .cloned(),
                ),
            }
        }
        tests
    }
}

/// The result of the check of a kill in a run of part of a test file.
pub(super) enum PartialCheck {
    /// The check keeps the attempt. The other kill checks still apply.
    Kept(Attempt),
    /// The attempt of the run with the left-out tests. Its own run already
    /// had each kill check.
    Rerun(Attempt),
    /// The killer fails with no active mutant also after each earlier test
    /// of its file. It is a baseline failure now, and the mutant runs again
    /// without it.
    Dropped,
}

impl Worker<'_> {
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
            || !job.targets.is_empty()
        {
            return Ok(PartialCheck::Kept(attempt));
        }
        let (Some(facts), Some(killer)) = (self.facts, attempt.killed_by.as_deref()) else {
            return Ok(PartialCheck::Kept(attempt));
        };
        let memo = self.memo;
        let ran: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
        // The rerun can add only the tests that this companion knows and
        // that the job does not have yet, so each rerun grows the job.
        let missing: Vec<String> = facts
            .left_out_before(&ran, killer, |test| memo.is_failed(test))
            .into_iter()
            .filter(|test| self.known_tests.contains(test) && !job.tests.contains(test))
            .collect();
        if missing.is_empty() || !self.fails_alone(killer, job, caps)? {
            return Ok(PartialCheck::Kept(attempt));
        }
        if self.fails_after_earlier(facts, killer, job, caps)? {
            return Ok(PartialCheck::Dropped);
        }
        if reserve::expired(self.config) {
            return Ok(PartialCheck::Rerun(Attempt::decided(
                MutantStatus::Pending,
                None,
                None,
            )));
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

    /// True when `killer` fails in a control run of the tests that passed
    /// before it in the dry run of its file, and `killer`. The killer is
    /// then a baseline failure: it does not pass with no active mutant in
    /// the order of the dry run. The memo gives each killer at most one such
    /// control run. A fault, a timeout or a run with no result gives false.
    fn fails_after_earlier(
        &mut self,
        facts: &DryRunFacts,
        killer: &str,
        job: &Job,
        caps: Capabilities,
    ) -> Result<bool, ScheduleError> {
        let memo = self.memo;
        let mut prefix: Vec<String> = facts
            .left_out_before(&FxHashSet::default(), killer, |test| memo.is_failed(test))
            .into_iter()
            .filter(|test| self.known_tests.contains(test))
            .collect();
        prefix.push(killer.to_owned());
        let cell = memo.prefix_cell(killer);
        let Ok(mut known) = cell.lock() else {
            return Ok(false);
        };
        if let Some(failed) = *known {
            return Ok(failed);
        }
        if reserve::expired(self.config) {
            return Ok(false);
        }
        let (outcome, ran) = self.control_run_in(&prefix, job, caps, false)?;
        let failure = match &outcome {
            ControlOutcome::Failed(fault) => fault
                .failed_tests
                .iter()
                .find(|test| test.test_id == killer)
                .cloned(),
            ControlOutcome::Passed | ControlOutcome::Fault(_) | ControlOutcome::TimedOut(_) => None,
        };
        let decided = !matches!(outcome, ControlOutcome::Fault(_));
        if decided && ran == prefix {
            *known = Some(failure.is_some());
        }
        let failed = failure.is_some();
        if let Some(failure) = failure {
            memo.mark_failed(&[failure], CONTROL_RUN_FAILURE);
        }
        Ok(failed)
    }

    /// `tests` with the tests that passed before each of them in the dry run
    /// of its file, that this companion knows, and that `tests` left out.
    /// The added tests come first. A control run of the result runs each
    /// test after the same tests as in the dry run.
    pub(super) fn with_left_out(&self, tests: Vec<String>) -> Vec<String> {
        let Some(facts) = self.facts else {
            return tests;
        };
        let memo = self.memo;
        let ran: FxHashSet<&str> = tests.iter().map(String::as_str).collect();
        let mut added: Vec<String> = Vec::new();
        for test in &tests {
            for earlier in facts.left_out_before(&ran, test, |test| memo.is_failed(test)) {
                if self.known_tests.contains(&earlier) && !added.contains(&earlier) {
                    added.push(earlier);
                }
            }
        }
        added.extend(tests);
        added
    }
}

/// `job` with `missing` added before its tests, and a timeout and a loop
/// budget for the added dry-run time. The added tests come first, so a
/// control run of a prefix of the tests keeps them.
fn widened(facts: &DryRunFacts, job: &Job, missing: Vec<String>) -> Job {
    let added: f64 = missing
        .iter()
        .filter_map(|test| facts.passing.get(test).map(|(_, duration)| *duration))
        .sum();
    let mut wide = job.clone();
    wide.tests = missing
        .into_iter()
        .chain(job.tests.iter().cloned())
        .collect();
    wide.timeout_ms = job.timeout_ms.saturating_add(timeout_ms(added));
    wide.loop_budget_ms = loop_budget_ms(wide.timeout_ms);
    wide.estimate_ms = job.estimate_ms.saturating_add(timeout_ms(added));
    wide
}
