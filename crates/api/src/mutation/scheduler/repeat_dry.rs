//! The opt-in second dry run of `--repeat-dry-run` (issue #5994).
//!
//! A test that gives another result in a second dry run with no active
//! mutant is nondeterministic: its result in a mutant run can change from run
//! to run, so a status that it decides does not repeat. Such a test becomes
//! a baseline failure. A test that passes in both dry runs but reaches other
//! mutants keeps only the mutants that it reached in both. The comparison
//! reads the facts of both dry runs, the same facts that decide the jobs, so
//! excluded files, file-level hits and pooled hits count as in a normal run.

use super::dry_phase::{DryPhase, drop_tests, dry_phase, shutdown_all};
use super::*;

/// The reason of a test that passed in the dry run and did not pass, or got
/// a duplicate id, in the second dry run.
pub(super) const NONDETERMINISTIC_RESULT: &str = "nondeterministic: the test passed in the dry run, but not in a second dry run with no active mutant";

/// The reason of a test that reached other mutants in the second dry run.
/// `mutant_ids` names the mutants that it no longer covers.
pub(super) const NONDETERMINISTIC_HITS: &str = "nondeterministic: the test reached other mutants in a second dry run with no active mutant; it covers only the mutants that it reached in both dry runs";

/// What the second dry run changed in the facts of the first.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    /// The tests that did not repeat their result.
    pub(super) results: Vec<String>,
    /// The tests that repeated their result but not each mutant that they
    /// reached, with the mutants that only the first dry run gave them.
    pub(super) hits: BTreeMap<String, BTreeSet<String>>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.results.is_empty() && self.hits.is_empty()
    }
}

/// The changes from `first` to `second`. A test of a file that either raw
/// dry run marks as incomplete keeps its hits, because the adapter did not
/// see each hit of that file.
pub(super) fn compare(
    first: &DryRunFacts,
    second: &DryRunFacts,
    (first_raw, second_raw): (&DryRunResult, &DryRunResult),
) -> Changes {
    let incomplete: FxHashSet<&str> = first_raw
        .incomplete_files
        .iter()
        .chain(&second_raw.incomplete_files)
        .map(String::as_str)
        .collect();
    let duplicated: FxHashSet<&str> = second_raw
        .duplicate_test_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut changes = Changes::default();
    for (test, (file, _)) in &first.passing {
        if !second.passing.contains_key(test) || duplicated.contains(test.as_str()) {
            changes.results.push(test.clone());
        } else if !incomplete.contains(file.as_str()) {
            let lost: BTreeSet<String> = first
                .covering
                .iter()
                .filter(|(id, tests)| {
                    tests.contains(test)
                        && !second
                            .covering
                            .get(*id)
                            .is_some_and(|tests| tests.contains(test))
                })
                .map(|(id, _)| id.clone())
                .collect();
            if !lost.is_empty() {
                changes.hits.insert(test.clone(), lost);
            }
        }
    }
    changes
}

/// Applies `changes` to `facts`: each test of `results` becomes a baseline
/// failure, and each test of `hits` leaves the covering tests of its lost
/// mutants, with a baseline entry that names them.
pub(super) fn apply(facts: &mut DryRunFacts, changes: Changes) {
    drop_tests(
        facts,
        changes
            .results
            .into_iter()
            .map(|test| (test, NONDETERMINISTIC_RESULT.to_owned())),
    );
    for (test, lost) in changes.hits {
        for id in &lost {
            if let Some(tests) = facts.covering.get_mut(id) {
                tests.remove(&test);
            }
        }
        facts.baseline.push(BaselineFailure {
            file: facts.passing.get(&test).map(|(file, _)| file.clone()),
            test_id: Some(test),
            message: Some(NONDETERMINISTIC_HITS.to_owned()),
            mutant_ids: lost.into_iter().collect(),
        });
    }
    facts.covering.retain(|_, tests| !tests.is_empty());
    facts.baseline.sort();
}

/// Dry-runs `dry_files` a second time in new companions and applies the
/// changes to `facts`. When the second dry run changes a fact, the run
/// stores no dry-run entry and no reach record, because the first dry run
/// is then no proof of them. Does nothing without `--repeat-dry-run`, and
/// after the time budget.
pub(super) fn repeat_dry_run(
    (spawner, plan, config, caps): (
        &dyn CompanionSpawner,
        &SchedulePlan,
        &ScheduleConfig,
        Capabilities,
    ),
    dry_files: &[String],
    first: &DryRunResult,
    facts: &mut DryRunFacts,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    if !config.repeat_dry_run || reserve::expired(config) {
        return Ok(());
    }
    let (primary, _) = start_link(spawner, config)?;
    let DryPhase { result, links, .. } = dry_phase(spawner, primary, dry_files, config, false)?;
    shutdown_all(links);
    let second = read_dry_run(plan, caps, &result)?;
    let changes = compare(facts, &second, (first, &result));
    if changes.is_empty() {
        return Ok(());
    }
    outcome.dry_run_entries.clear();
    if let Some(reach) = &mut outcome.reach {
        reach.shares.clear();
    }
    apply(facts, changes);
    Ok(())
}
