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

use super::{Attempt, Capabilities, DryRunFacts, Job, ScheduleError, Worker};

/// The tests of `tests` in the test file of `killer`. Only `killer` when the
/// dry run does not give its file.
pub(super) fn killer_file_tests(
    facts: Option<&DryRunFacts>,
    tests: &[String],
    killer: &str,
) -> Vec<String> {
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
    pub(super) fn confirm_isolated_kill(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
        attempt: Attempt,
    ) -> Result<Attempt, ScheduleError> {
        let Some(killer) = attempt.killed_by.clone() else {
            return Ok(attempt);
        };
        if attempt.status != MutantStatus::Killed {
            return Ok(attempt);
        }
        let file_tests = killer_file_tests(self.facts, tests, &killer);
        self.confirm_new_killer(job, &file_tests, caps, attempt)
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
