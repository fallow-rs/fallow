//! The opt-in second dry run of `--repeat-dry-run` (issue #5994).

use super::repeat_dry::{NONDETERMINISTIC_HITS, NONDETERMINISTIC_RESULT};
use super::*;

fn repeat_config() -> ScheduleConfig {
    ScheduleConfig {
        repeat_dry_run: true,
        ..config(1)
    }
}

fn baseline_message(outcome: &ScheduleOutcome, test: &str) -> Option<String> {
    outcome
        .baseline_failures
        .iter()
        .find(|failure| failure.test_id.as_deref() == Some(test))
        .and_then(|failure| failure.message.clone())
}

fn killed_by_first_test(run: &RunRequest) -> Response {
    let killer = run.test_ids.first().cloned();
    run_result(run, RunStatus::Killed, killer.as_deref())
}

#[test]
fn a_test_that_fails_in_the_second_dry_run_decides_no_mutant() {
    let spawner = FakeSpawner::new(script(
        |index| {
            if index == 1 {
                DryRunResult {
                    tests: vec![
                        test("t1", 2.0, TestStatus::Fail),
                        test("t2", 100.0, TestStatus::Pass),
                    ],
                    ..standard_dry()
                }
            } else {
                standard_dry()
            }
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &repeat_config()).expect("run");
    assert_eq!(
        baseline_message(&outcome, &tid("t1")).as_deref(),
        Some(NONDETERMINISTIC_RESULT)
    );
    assert_eq!(
        status(&outcome, "m1"),
        MutantStatus::NoCoverage,
        "only t1 reached m1"
    );
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(
        outcome.results["m2"].killed_by.as_deref(),
        Some(tid("t2").as_str())
    );
}

#[test]
fn a_test_that_reaches_other_mutants_in_the_second_dry_run_decides_no_mutant() {
    let spawner = FakeSpawner::new(script(
        |index| {
            let mut dry = standard_dry();
            if index == 1 {
                dry.hits
                    .insert(tid("t2"), vec!["m1".to_owned(), "m2".to_owned()]);
            }
            dry
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &repeat_config()).expect("run");
    assert_eq!(
        baseline_message(&outcome, &tid("t2")).as_deref(),
        Some(NONDETERMINISTIC_HITS)
    );
    assert_eq!(baseline_message(&outcome, &tid("t1")), None);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(
        outcome.results["m2"].killed_by.as_deref(),
        Some(tid("t1").as_str())
    );
}

#[test]
fn without_the_flag_no_second_dry_run_starts() {
    let spawner = FakeSpawner::new(script(
        |index| {
            assert_eq!(index, 0, "only the first companion dry-runs");
            standard_dry()
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert!(outcome.baseline_failures.is_empty());
}
