//! The observe pass of `fallow mutation --survivor-causes`: a new companion
//! runs the test files once more with the observers of the observe plan,
//! after the mutant runs, and each `survived` mutant of an observed site
//! gets an advisory cause.
//!
//! The observers send their facts as hit ids (see the runtime `o`), so the
//! pass is a plain dry run and each runner supports it. The pass runs with no
//! active mutant, so each observation compares the value of the original
//! code with the value of the mutant at the same program state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use fallow_output::{
    MutantCause, MutantCauseKind, MutantCauseWanted, MutantResult, MutantStatus,
    MutationSurvivorCausesOutput,
};

use super::mutation::{PlanVariant, plan_with_wraps, run_files};
use super::mutation_authored::write_run_files;
use crate::mutation::MutationRunOptions;
use crate::mutation::protocol::{DryRunResult, InitRequest};
use crate::mutation::scheduler::{ScheduleConfig, ScheduleOutcome};
use crate::mutation::transport::ProcessSpawner;

/// The most operand pairs and infecting tests of one cause.
const CAUSE_LIST_LIMIT: usize = 3;

/// The observations of one pass: the observation ids of each test, and of
/// the module loads outside each test under the key `None`.
#[derive(Debug, Default)]
pub(super) struct Observations {
    by_test: BTreeMap<Option<String>, BTreeSet<String>>,
}

/// The result of the observe pass.
#[derive(Debug)]
pub(super) struct ObservePass {
    observations: Observations,
    error: Option<String>,
}

/// Starts a new companion and sends a dry run of each test file with the
/// observers. `None` without `--survivor-causes`, or when no companion
/// started in the run.
pub(super) fn observe_pass(
    options: &MutationRunOptions,
    outcome: &ScheduleOutcome,
    spawner: &ProcessSpawner,
    config: &ScheduleConfig,
    mutation_cache: &Path,
) -> Option<ObservePass> {
    if !options.survivor_causes || outcome.ready.is_none() {
        return None;
    }
    if !outcome
        .results
        .values()
        .any(|result| result.status == MutantStatus::Survived)
    {
        return Some(ObservePass::failed(None));
    }
    let failed = |error: &str| Some(ObservePass::failed(Some(error)));
    // The same scope with the observers gives the same mutants and files.
    let Ok(observed) = plan_with_wraps(options, |_, _| Ok(()), PlanVariant::Observe) else {
        return failed("the plan of the observe pass failed");
    };
    let files = run_files(&observed.plan);
    // The guard keeps an authored run directory until the pass ends.
    let Ok((run_dir, _authored)) =
        write_run_files(options, mutation_cache, &files, &spawner.companion)
    else {
        return failed("the run directory of the observe pass cannot be written");
    };
    let init = InitRequest {
        run_dir: run_dir.dir.to_string_lossy().into_owned(),
        path_map: run_dir.path_map,
        ..config.init.clone()
    };
    let timeout = config.deadline.map_or(config.runner_timeout, |deadline| {
        config
            .runner_timeout
            .min(deadline.saturating_duration_since(Instant::now()))
    });
    Some(observe_with(spawner, &init, timeout, config.deadline))
}

fn observe_with(
    spawner: &ProcessSpawner,
    init: &InitRequest,
    timeout: Duration,
    deadline: Option<Instant>,
) -> ObservePass {
    use crate::mutation::protocol::{LinkFault, Request, Response};
    use crate::mutation::transport::CompanionSpawner as _;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return ObservePass::failed(Some("the time budget ended before the observe pass"));
    }
    let Ok(mut link) = spawner.spawn() else {
        return ObservePass::failed(Some("the observe companion did not start"));
    };
    // The dry run gets only the time that the start of the companion left.
    let left = || {
        deadline.map_or(Some(timeout), |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            (!left.is_zero()).then(|| timeout.min(left))
        })
    };
    let pass = match link.request(&Request::Init(init.clone()), timeout) {
        Ok(Response::Ready(_)) => match left() {
            None => ObservePass::failed(Some("the time budget ended before the observe pass")),
            Some(dry_timeout) => match link.request_until(
                &Request::DryRun {
                    test_files: Vec::new(),
                },
                dry_timeout,
                deadline,
            ) {
                Ok(Response::DryRun(result)) => ObservePass {
                    observations: Observations::from_dry_run(&result),
                    error: None,
                },
                Ok(_) => ObservePass::failed(Some(
                    "the companion answered the observe pass with another response",
                )),
                Err(LinkFault::Timeout) => ObservePass::failed(Some(
                    "the observe pass did not end before the setup timeout",
                )),
                Err(_) => ObservePass::failed(Some("the observe pass failed")),
            },
        },
        _ => ObservePass::failed(Some("the observe companion did not start")),
    };
    link.shutdown();
    pass
}

impl ObservePass {
    fn failed(error: Option<&str>) -> Self {
        Self {
            observations: Observations::default(),
            error: error.map(str::to_owned),
        }
    }
}

impl Observations {
    /// Keeps the observation ids of a dry run. The test results of the
    /// pass decide no status, but only a passing test can show that no
    /// assertion saw a change, so the hits of each other test count for
    /// nothing. A runner that gives concurrent tests the union of their hits
    /// can still name a concurrent test of the same file.
    fn from_dry_run(result: &DryRunResult) -> Self {
        use crate::mutation::protocol::TestStatus;
        let passed: BTreeSet<&str> = result
            .tests
            .iter()
            .filter(|test| test.status == TestStatus::Pass)
            .map(|test| test.test_id.as_str())
            .collect();
        let observed = |ids: &[String]| -> BTreeSet<String> {
            ids.iter()
                .filter(|id| id.starts_with('o'))
                .cloned()
                .collect()
        };
        let mut by_test = BTreeMap::new();
        for (test, ids) in result
            .hits
            .iter()
            .filter(|(test, _)| passed.contains(test.as_str()))
        {
            let ids = observed(ids);
            if !ids.is_empty() {
                by_test.insert(Some(test.clone()), ids);
            }
        }
        let mut outside = observed(&result.static_hits);
        for ids in result.file_hits.iter().flat_map(BTreeMap::values) {
            outside.extend(observed(ids));
        }
        if !outside.is_empty() {
            by_test.insert(None, outside);
        }
        Self { by_test }
    }

    /// The cause of a survivor with this id, or `None` when no observation
    /// names the mutant. `change_to` is `true` or `false` for a mutant that
    /// replaces a boolean expression with that constant.
    pub(super) fn cause(&self, id: &str, change_to: Option<&str>) -> Option<MutantCause> {
        let prefix = format!("o{id}:");
        let fact = |code: &str| format!("{prefix}{code}");
        let (equal, differ, is_true, is_false) = (fact("e"), fact("d"), fact("t"), fact("f"));
        let pair_prefix = fact("p:");
        let mut seen_equal = false;
        let mut infected_by = Vec::new();
        let mut infected_outside = false;
        let (mut saw_true, mut saw_false) = (false, false);
        let mut operands = BTreeSet::new();
        for (test, ids) in &self.by_test {
            if ids.contains(&differ) {
                match test {
                    Some(test) => infected_by.push(test.clone()),
                    None => infected_outside = true,
                }
            }
            seen_equal |= ids.contains(&equal);
            saw_true |= ids.contains(&is_true);
            saw_false |= ids.contains(&is_false);
            for id in ids.range(pair_prefix.clone()..) {
                let Some(pair) = id.strip_prefix(&pair_prefix) else {
                    break;
                };
                if let Some((left, right)) = pair.split_once('|') {
                    operands.insert([left.to_owned(), right.to_owned()]);
                }
            }
        }
        if !infected_by.is_empty() || infected_outside {
            infected_by.truncate(CAUSE_LIST_LIMIT);
            return Some(MutantCause {
                kind: MutantCauseKind::NotObserved,
                wanted: MutantCauseWanted::Assertion,
                operands: Vec::new(),
                infected_by,
            });
        }
        if !seen_equal {
            return None;
        }
        // A constant that replaces a condition agrees with the condition at
        // each evaluation only when the condition never took the other value.
        let branch = match change_to {
            Some("true") if saw_true && !saw_false => Some(MutantCauseWanted::FalseCondition),
            Some("false") if saw_false && !saw_true => Some(MutantCauseWanted::TrueCondition),
            _ => None,
        };
        Some(match branch {
            Some(wanted) => MutantCause {
                kind: MutantCauseKind::BranchNeverTaken,
                wanted,
                operands: Vec::new(),
                infected_by: Vec::new(),
            },
            None => MutantCause {
                kind: MutantCauseKind::NotInfected,
                wanted: MutantCauseWanted::DifferentValue,
                operands: operands.into_iter().take(CAUSE_LIST_LIMIT).collect(),
                infected_by: Vec::new(),
            },
        })
    }
}

/// Gives each `survived` result its cause, and the totals of the pass.
pub(super) fn apply_causes(
    pass: Option<&ObservePass>,
    results: &mut [MutantResult],
) -> Option<MutationSurvivorCausesOutput> {
    let pass = pass?;
    for result in results
        .iter_mut()
        .filter(|result| result.status == MutantStatus::Survived)
    {
        let change_to = result
            .location
            .change
            .as_ref()
            .map(|change| change.to.as_str())
            .filter(|to| matches!(*to, "true" | "false"));
        result.cause = pass
            .observations
            .cause(&result.location.mutant_id, change_to);
    }
    Some(MutationSurvivorCausesOutput::count(
        results,
        pass.error.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observations(entries: &[(Option<&str>, &[&str])]) -> Observations {
        Observations {
            by_test: entries
                .iter()
                .map(|(test, ids)| {
                    (
                        test.map(str::to_owned),
                        ids.iter().map(|id| (*id).to_owned()).collect(),
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn a_changed_value_in_a_passing_test_is_not_observed() {
        let facts = observations(&[
            (Some("b.test.ts::two"), &["om1:d", "om1:e"]),
            (Some("a.test.ts::one"), &["om1:e"]),
            (None, &["om1:d"]),
        ]);
        let cause = facts.cause("m1", None).expect("a cause");
        assert_eq!(cause.kind, MutantCauseKind::NotObserved);
        assert_eq!(cause.wanted, MutantCauseWanted::Assertion);
        assert_eq!(cause.infected_by, ["b.test.ts::two"]);
    }

    #[test]
    fn a_constant_that_matches_each_condition_value_names_the_other_branch() {
        let facts = observations(&[(Some("t"), &["om1:e", "om1:t"])]);
        let cause = facts.cause("m1", Some("true")).expect("a cause");
        assert_eq!(cause.kind, MutantCauseKind::BranchNeverTaken);
        assert_eq!(cause.wanted, MutantCauseWanted::FalseCondition);
    }

    #[test]
    fn an_equal_value_gives_not_infected_with_sorted_operands() {
        let ids = [
            "om1:e",
            "om1:t",
            "om1:p:9|1",
            "om1:p:2|1",
            "om1:p:3|1",
            "om1:p:4|1",
            "om12:p:0|0",
        ];
        let facts = observations(&[(Some("t"), &ids)]);
        let cause = facts.cause("m1", None).expect("a cause");
        assert_eq!(cause.kind, MutantCauseKind::NotInfected);
        assert_eq!(cause.wanted, MutantCauseWanted::DifferentValue);
        assert_eq!(
            cause.operands,
            [["2", "1"], ["3", "1"], ["4", "1"]].map(|pair| pair.map(str::to_owned))
        );
    }

    #[test]
    fn a_mutant_with_no_observation_gets_no_cause() {
        let facts = observations(&[(Some("t"), &["om2:e"])]);
        assert_eq!(facts.cause("m1", None), None);
        assert_eq!(facts.cause("m", None), None, "an id prefix is no match");
    }

    #[test]
    fn a_failed_test_of_the_pass_gives_no_fact() {
        let result: DryRunResult = serde_json::from_value(serde_json::json!({
            "tests": [
                {"test_id": "t1", "file": "a.test.js", "status": "pass"},
                {"test_id": "t2", "file": "a.test.js", "status": "fail"},
            ],
            "hits": {"t1": ["abc", "om1:e", "r1"], "t2": ["om1:d"]},
            "static_hits": ["r2", "om2:d"],
        }))
        .expect("a dry run result");
        let facts = Observations::from_dry_run(&result);
        assert_eq!(
            facts.cause("m1", None).expect("a cause").kind,
            MutantCauseKind::NotInfected,
            "only the failed test `t2` saw another value"
        );
        assert_eq!(
            facts.by_test[&Some("t1".to_owned())],
            BTreeSet::from(["om1:e".to_owned()])
        );
        let load = facts.cause("m2", None).expect("a cause");
        assert_eq!(load.kind, MutantCauseKind::NotObserved);
        assert!(load.infected_by.is_empty(), "the module load names no test");
    }
}
