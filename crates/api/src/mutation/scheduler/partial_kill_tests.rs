//! The check of a kill in a run of part of a test file (issue #6253).

use super::*;

/// t1, t2 and t3 run in this order in one file. t1 hits m0, and t2 hits m1
/// and m2. t2 fails with no active mutant when t1 did not run before it.
fn ordered_dry() -> DryRunResult {
    DryRunResult {
        tests: vec![
            test("t1", 1.0, TestStatus::Pass),
            test("t2", 2.0, TestStatus::Pass),
            test("t3", 3.0, TestStatus::Pass),
        ],
        hits: BTreeMap::from([
            (tid("t1"), vec!["m0".to_owned()]),
            (tid("t2"), vec!["m1".to_owned(), "m2".to_owned()]),
        ]),
        ..standard_dry()
    }
}

/// m0 is detected by t1. m1 is not detected: t2 fails only without t1. m2
/// is detected by t2 in each run.
fn order_dependent_run(run: &RunRequest) -> Response {
    let with_t1 = run.test_ids.contains(&tid("t1"));
    match run.mutant_id.as_deref() {
        Some("m0") => run_result(run, RunStatus::Killed, Some(&tid("t1"))),
        Some("m1") if with_t1 => run_result(run, RunStatus::Survived, None),
        _ => run_result(run, RunStatus::Killed, Some(&tid("t2"))),
    }
}

/// A control run fails t2 when t1 is not in it.
fn order_dependent_control(run: &RunRequest) -> Response {
    if run.test_ids.contains(&tid("t2")) && !run.test_ids.contains(&tid("t1")) {
        let Response::Run(result) = run_result(run, RunStatus::Killed, Some(&tid("t2"))) else {
            unreachable!("run_result gives a run response")
        };
        return Response::Run(RunResult {
            mutant_id: None,
            ..result
        });
    }
    passing_control(run)
}

#[test]
fn a_kill_by_a_test_that_fails_without_an_earlier_test_of_its_file_is_rerun_with_that_test() {
    let spawner = FakeSpawner::new(script(
        |_| ordered_dry(),
        |_, run| Ok(order_dependent_run(run)),
    ))
    .with_control(|_, run| Ok(order_dependent_control(run)));
    let outcome = run_schedule(&spawner, &plan(&["m0", "m1", "m2"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m0"), MutantStatus::Killed);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(outcome.results["m2"].killed_by, Some(tid("t2")));
    let partial_controls = spawner
        .controls()
        .into_iter()
        .filter(|(_, run)| run.test_ids == vec![tid("t2")])
        .count();
    assert_eq!(partial_controls, 1, "m1 and m2 share one control run of t2");
    assert!(
        outcome.baseline_failures.is_empty(),
        "t2 still decides the kill of m2"
    );
}

#[test]
fn a_kill_by_the_first_test_of_its_file_needs_no_control_run() {
    let spawner = FakeSpawner::new(script(
        |_| ordered_dry(),
        |_, run| Ok(order_dependent_run(run)),
    ))
    .with_control(|_, run| Ok(order_dependent_control(run)));
    let outcome = run_schedule(&spawner, &plan(&["m0"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m0"), MutantStatus::Killed);
    assert!(
        spawner
            .controls()
            .iter()
            .all(|(_, run)| run.test_ids == vec![tid("t1")]),
        "only the check of the run path runs t1 with no mutant"
    );
}

#[test]
fn a_killer_that_passed_without_the_same_earlier_tests_needs_no_control_run() {
    // m3 and m1 have the same covering test t2. m3 runs first and survives,
    // so t2 passed without t1. The kill of m1 by t2 then keeps its status
    // with no control run.
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            hits: BTreeMap::from([(tid("t2"), vec!["m3".to_owned(), "m1".to_owned()])]),
            ..ordered_dry()
        },
        |_, run| {
            Ok(if run.mutant_id.as_deref() == Some("m3") {
                run_result(run, RunStatus::Survived, None)
            } else {
                run_result(run, RunStatus::Killed, Some(&tid("t2")))
            })
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m3", "m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    let first_runs: Vec<Option<String>> = spawner
        .runs()
        .into_iter()
        .map(|(_, run)| run.mutant_id)
        .take(2)
        .collect();
    assert_eq!(
        first_runs,
        vec![Some("m3".to_owned()), Some("m1".to_owned())]
    );
    assert!(
        spawner
            .controls()
            .iter()
            .filter(|(_, run)| run.test_ids == vec![tid("t2")])
            .count()
            == 1,
        "only the check of the run path runs t2 with no mutant"
    );
}
