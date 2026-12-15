//! The opt-in second dry run of `--repeat-dry-run` (issue #5994).
//!
//! A test that gives another result or reaches other mutants in a second dry
//! run with no active mutant is nondeterministic: its result in a mutant run
//! can change from run to run, so a status that it decides does not repeat.
//! Such a test becomes a baseline failure, so no run path selects it: not the
//! covering tests, not the whole-file retry of a survivor, and not the tests
//! of a static mutant. The comparison reads the facts of both dry runs, the
//! same facts that decide the jobs, so excluded files, file-level hits and
//! hits that a runner pools for a file count as in a normal run.

use super::dry_phase::{DryPhase, drop_tests, dry_phase, shutdown_all};
use super::*;

/// The reason of a test that passed in the dry run and did not pass in the
/// second dry run.
pub(super) const NONDETERMINISTIC_RESULT: &str = "nondeterministic: the test passed in the dry run, but not in a second dry run with no active mutant";

/// The reason of a test that got a duplicate id in the second dry run only.
pub(super) const NONDETERMINISTIC_DUPLICATE: &str =
    "nondeterministic: the test got a duplicate id in a second dry run with no active mutant";

/// The reason of a test that reached other mutants in the second dry run.
pub(super) const NONDETERMINISTIC_HITS: &str =
    "nondeterministic: the test reached other mutants in a second dry run with no active mutant";

/// What the second dry run changed in the facts of the first.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    /// The tests that did not repeat their result or their hits, with the
    /// reason.
    pub(super) tests: Vec<(String, &'static str)>,
    /// The static mutants of the first dry run that the second dry run did
    /// not reach while a module loaded.
    pub(super) statics: Vec<String>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.tests.is_empty() && self.statics.is_empty()
    }
}

/// The mutants that `facts` gives to `test`.
fn reached<'a>(facts: &'a DryRunFacts, test: &str) -> BTreeSet<&'a str> {
    facts
        .covering
        .iter()
        .filter(|(_, tests)| tests.contains(test))
        .map(|(id, _)| id.as_str())
        .collect()
}

/// The test ids that `second` duplicates and `first` does not. Both sides
/// leave out the ids of a file that an unhandled error excludes, as a normal
/// run does. An id that the first dry run already duplicates keeps the rules
/// of a normal run.
fn new_duplicates(first: &DryRunResult, second: &DryRunResult) -> FxHashSet<String> {
    let known: FxHashSet<String> = reported_duplicates(first).into_iter().collect();
    reported_duplicates(second)
        .into_iter()
        .filter(|test| !known.contains(test))
        .collect()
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
    let duplicated = new_duplicates(first_raw, second_raw);
    let tests = first
        .passing
        .iter()
        .filter_map(|(test, (file, _))| {
            if !second.passing.contains_key(test) {
                Some((test.clone(), NONDETERMINISTIC_RESULT))
            } else if duplicated.contains(test) {
                Some((test.clone(), NONDETERMINISTIC_DUPLICATE))
            } else if !incomplete.contains(file.as_str())
                && reached(first, test) != reached(second, test)
            {
                Some((test.clone(), NONDETERMINISTIC_HITS))
            } else {
                None
            }
        })
        .collect();
    let mut statics: Vec<String> = first
        .static_ids
        .iter()
        .filter(|id| !second.static_ids.contains(*id))
        .cloned()
        .collect();
    statics.sort_unstable();
    Changes { tests, statics }
}

/// Applies `changes` to `facts`: each changed test becomes a baseline
/// failure, and each changed static mutant is no longer static. Gives the
/// dropped tests.
pub(super) fn apply(facts: &mut DryRunFacts, changes: Changes) -> FxHashSet<String> {
    for id in &changes.statics {
        facts.static_ids.remove(id);
    }
    let dropped = changes.tests.iter().map(|(test, _)| test.clone()).collect();
    drop_tests(
        facts,
        changes
            .tests
            .into_iter()
            .map(|(test, reason)| (test, reason.to_owned())),
    );
    dropped
}

/// Removes the `dropped` tests from the `--kill-matrix-for` targets, as the
/// first dry run removes a test with a duplicate id. A target with no test
/// left selects no test, and the run stops when no target selects a test.
fn retarget(
    dropped: &FxHashSet<String>,
    target_ids: &mut TargetIds,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    let Some(ids) = target_ids else {
        return Ok(());
    };
    ids.retain(|id| !dropped.contains(id));
    for target in &mut outcome.targets {
        let selected = !target.test_ids.is_empty();
        target.test_ids.retain(|id| !dropped.contains(id));
        if selected && target.test_ids.is_empty() {
            target.unmatched = Some(targets::Unmatched::NoTest);
        }
    }
    if ids.is_empty() {
        return Err(ScheduleError::UnmatchedTargets(outcome.targets.clone()));
    }
    Ok(())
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
    (dry_files, first): (&[String], &DryRunResult),
    (facts, target_ids): (&mut DryRunFacts, &mut TargetIds),
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    if !config
        .flags
        .contains(crate::mutation::scheduler::ScheduleConfigFlags::REPEAT_DRY_RUN)
        || reserve::expired(config)
    {
        return Ok(());
    }
    let (primary, _) = start_link(spawner, config)?;
    let DryPhase { result, links, .. } = dry_phase(spawner, primary, dry_files, config, false)?;
    shutdown_all(links);
    let second = read_dry_run(plan, caps, &result)?;
    // A `--kill-matrix-for` target that names a duplicate id stops the run
    // when the first dry run shows it, so it does in the second too.
    let duplicated = new_duplicates(first, &result);
    let named: Vec<String> = outcome
        .targets
        .iter()
        .filter(|target| duplicated.contains(&target.target))
        .map(|target| target.target.clone())
        .collect();
    if !named.is_empty() {
        return Err(ScheduleError::DuplicateTargetTestIds(named));
    }
    let changes = compare(facts, &second, (first, &result));
    if changes.is_empty() {
        return Ok(());
    }
    outcome.dry_run_entries.clear();
    if let Some(reach) = &mut outcome.reach {
        reach.shares.clear();
    }
    let dropped = apply(facts, changes);
    retarget(&dropped, target_ids, outcome)
}
