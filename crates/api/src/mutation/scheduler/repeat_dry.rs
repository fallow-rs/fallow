//! The opt-in second dry run of `--repeat-dry-run` (issue #5994).
//!
//! A test that gives another result or reaches other mutants in a second
//! dry run with no active mutant is nondeterministic. Its result in a mutant
//! run can change from run to run, so a `killed` or `survived` status that it
//! decides does not repeat. The second dry run finds such tests before the
//! mutant runs and makes each one a baseline failure, so it decides no
//! mutant status.

use super::dry_phase::{DryPhase, drop_tests, dry_phase, shutdown_all};
use super::*;

/// The reason of a test that passed in the dry run and did not pass in the
/// second dry run.
pub(super) const NONDETERMINISTIC_RESULT: &str = "nondeterministic: the test passed in the dry run, but not in a second dry run with no active mutant";

/// The reason of a test that reached other mutants in the second dry run.
pub(super) const NONDETERMINISTIC_HITS: &str =
    "nondeterministic: the test reached other mutants in a second dry run with no active mutant";

/// The mutants that `test` reached in `dry`, sorted and without duplicates.
fn hit_set<'a>(dry: &'a DryRunResult, test: &str) -> BTreeSet<&'a str> {
    dry.hits
        .get(test)
        .map(|hits| hits.iter().map(String::as_str).collect())
        .unwrap_or_default()
}

/// The tests of `passing` that `second` does not repeat, with the reason:
/// a test that did not pass in `second`, then a test that reached other
/// mutants than in `first`.
pub(super) fn changed_tests<'a>(
    passing: impl IntoIterator<Item = &'a String>,
    first: &DryRunResult,
    second: &DryRunResult,
) -> Vec<(String, &'static str)> {
    let passed: FxHashSet<&str> = second
        .tests
        .iter()
        .filter(|test| test.status == TestStatus::Pass)
        .map(|test| test.test_id.as_str())
        .collect();
    passing
        .into_iter()
        .filter_map(|test| {
            let reason = if !passed.contains(test.as_str()) {
                NONDETERMINISTIC_RESULT
            } else if hit_set(first, test) != hit_set(second, test) {
                NONDETERMINISTIC_HITS
            } else {
                return None;
            };
            Some((test.clone(), reason))
        })
        .collect()
}

/// Dry-runs `dry_files` a second time in new companions and makes each
/// passing test of `facts` that the second dry run does not repeat a
/// baseline failure. Does nothing without `--repeat-dry-run`, and after the
/// time budget.
pub(super) fn repeat_dry_run(
    spawner: &dyn CompanionSpawner,
    config: &ScheduleConfig,
    dry_files: &[String],
    first: &DryRunResult,
    facts: &mut DryRunFacts,
) -> Result<(), ScheduleError> {
    if !config.repeat_dry_run || reserve::expired(config) {
        return Ok(());
    }
    let (primary, _) = start_link(spawner, config)?;
    let DryPhase { result, links, .. } = dry_phase(spawner, primary, dry_files, config, false)?;
    shutdown_all(links);
    let changed = changed_tests(facts.passing.keys(), first, &result);
    drop_tests(
        facts,
        changed
            .into_iter()
            .map(|(test, reason)| (test, reason.to_owned())),
    );
    Ok(())
}
