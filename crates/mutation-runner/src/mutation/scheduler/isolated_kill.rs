//! The check of a kill that the runs of each test file alone found after a
//! process of more test files passed (issue #6280).
//!
//! The companion runs each file of a passing process again alone, so a test
//! can fail in a context that the run did not have before. A test can also
//! fail alone with no active mutant, for example because it needs the state
//! that an earlier file of the process left. So the kill counts only when the
//! tests of the file of the killer pass in a control run with no active
//! mutant. That control has one test file, so the companion runs it alone, as
//! it ran the kill.

use fallow_output::MutantStatus;

use super::error_kill::ErrorKillCheck;
use super::{
    Attempt, AttemptFlags, Capabilities, DryRunFacts, Job, JobFlags, ScheduleError, Worker,
};

/// The tests of `tests` in the test file of `killer`. Only `killer` when the
/// dry run does not give its file.
fn killer_file_tests(facts: Option<&DryRunFacts>, tests: &[String], killer: &str) -> Vec<String> {
    let file_of = |test: &str| facts?.passing.get(test).map(|(file, _)| file.as_str());
    let Some(file) = file_of(killer) else {
        return vec![killer.to_owned()];
    };
    tests
        .iter()
        .filter(|test| file_of(test) == Some(file))
        .cloned()
        .collect()
}

impl Worker<'_> {
    /// Keeps a kill of the runs of each file alone only when the tests of
    /// the file of the killer pass alone in a control run with no active
    /// mutant. Otherwise the mutant stays `survived`, and the tests that
    /// failed in the control run are baseline failures.
    ///
    /// The retry of a pass in a shared process has no such first result to
    /// keep, and the kill stopped it before each file ran. The tests that did
    /// not fail in the control run then run again, and that run decides. When
    /// the control run names no failed test, the mutant is `runtime_error`.
    pub(super) fn confirm_isolated_kill(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
        attempt: Attempt,
    ) -> Result<ErrorKillCheck, ScheduleError> {
        let Some(killer) = attempt.killed_by.clone() else {
            return Ok(ErrorKillCheck::Kept(attempt));
        };
        if attempt.status != MutantStatus::Killed {
            return Ok(ErrorKillCheck::Kept(attempt));
        }
        let file_tests = killer_file_tests(self.facts, tests, &killer);
        let checked = self.confirm_new_killer(job, &file_tests, caps, attempt)?;
        if !job.flags.contains(JobFlags::CONFIRMS_SHARED_PASS)
            || !checked.flags.contains(AttemptFlags::SYNTHETIC_SURVIVOR)
        {
            return Ok(ErrorKillCheck::Kept(checked));
        }
        // Each rerun leaves out one more failed test, so the reruns end.
        if tests.iter().any(|test| self.memo.is_failed(test)) {
            return Ok(ErrorKillCheck::Rerun);
        }
        let mut fault = Attempt::runtime_error(
            job,
            format!(
                "{killer} killed the mutant in a run of its test file alone, and the control run of that file with no active mutant did not pass, so no run proves a kill or a survivor"
            ),
            None,
        );
        fault.dropped_tests = checked.dropped_tests;
        fault.flags = fault.flags.with(AttemptFlags::SETTLED);
        Ok(ErrorKillCheck::Kept(fault))
    }

    /// Keeps the survivor of the retry of a pass in a shared process only when
    /// the retry ran each test of the first run. A test that failed in a
    /// control run decides nothing, so the retry can leave it out. For another
    /// left-out test, the mutant is `runtime_error`, and a new companion gets
    /// one more try.
    pub(super) fn complete_isolated_pass(&self, job: &Job, attempt: Attempt) -> Attempt {
        if !job.flags.contains(JobFlags::CONFIRMS_SHARED_PASS)
            || attempt.status != MutantStatus::Survived
        {
            return attempt;
        }
        let first_tests = if job.first_tests.is_empty() {
            &job.tests
        } else {
            &job.first_tests
        };
        let Some(unproven) = attempt
            .dropped_tests
            .iter()
            .find(|test| first_tests.contains(test) && !self.memo.is_failed(test))
        else {
            return attempt;
        };
        let mut fault = Attempt::runtime_error(
            job,
            format!(
                "{unproven} passed in a process with other test files, but it did not pass in the companion that runs each file alone, so no run proves the survivor"
            ),
            None,
        );
        fault.dropped_tests = attempt.dropped_tests;
        fault
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_control_set_holds_the_tests_of_the_file_of_the_killer() {
        let mut facts = DryRunFacts::empty();
        for (test, file) in [("a::1", "a"), ("a::2", "a"), ("b::1", "b")] {
            facts
                .passing
                .insert(test.to_owned(), (file.to_owned(), 1.0));
        }
        let tests = ["a::1", "b::1", "a::2"].map(str::to_owned);
        assert_eq!(
            killer_file_tests(Some(&facts), &tests, "a::2"),
            ["a::1", "a::2"]
        );
        assert_eq!(killer_file_tests(None, &tests, "b::1"), ["b::1"]);
    }
}
