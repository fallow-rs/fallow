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
            switch_visit: None,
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
    assert_eq!(outcome.results["m2"].killed_by().cloned(), Some(tid("t2")));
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
    let controls: Vec<Vec<String>> = spawner
        .controls()
        .into_iter()
        .map(|(_, run)| run.test_ids)
        .collect();
    assert_eq!(
        controls,
        vec![vec![tid("t1")]],
        "only the check of the run path runs a test with no mutant"
    );
}

#[test]
fn a_left_out_test_that_the_companion_does_not_know_is_not_added_again() {
    // The first companion exits during the run of m1. In the dry run of the
    // second companion t1 fails, so that companion does not know t1. The
    // kill of m1 by t2 cannot run with t1, so it stays after one run.
    let spawner = FakeSpawner::new(script(
        |index| {
            let mut dry = ordered_dry();
            if index > 0 {
                dry.tests[0].status = TestStatus::Fail;
            }
            dry
        },
        |index, run| {
            if index == 0 {
                return Err(LinkFault::Protocol("the companion exited".to_owned()));
            }
            Ok(order_dependent_run(run))
        },
    ))
    .with_control(|index, run| {
        Ok(if index == 0 {
            passing_control(run)
        } else {
            order_dependent_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    let runs = spawner
        .runs()
        .into_iter()
        .filter(|(index, _)| *index > 0)
        .count();
    assert_eq!(runs, 1, "one run of m1 in the second companion");
}

#[test]
fn a_test_that_fails_in_the_self_check_without_an_earlier_test_still_covers_its_mutants() {
    // The first job runs t2 without t1, so t2 fails in the self-check. t2
    // passed after t1 in the dry run, so it stays a covering test, and the
    // check of each kill decides the status (issue #6262).
    let spawner = FakeSpawner::new(script(
        |_| ordered_dry(),
        |_, run| Ok(order_dependent_run(run)),
    ))
    .with_control(|_, run| Ok(order_dependent_control(run)));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(outcome.results["m2"].killed_by().cloned(), Some(tid("t2")));
    assert!(outcome.baseline_failures.is_empty());
}

#[test]
fn a_killer_that_fails_also_after_its_earlier_tests_is_a_baseline_failure() {
    // t2 fails in each run after the dry run, also after t1. The self-check
    // runs t2 without t1 and keeps it, but the control run of t1 and t2
    // fails too, so the kill by t2 is no evidence.
    let spawner = FakeSpawner::new(script(
        |_| ordered_dry(),
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t2")))),
    ))
    .with_control(|_, run| {
        if !run.test_ids.contains(&tid("t2")) {
            return Ok(passing_control(run));
        }
        let Response::Run(result) = run_result(run, RunStatus::Killed, Some(&tid("t2"))) else {
            unreachable!("run_result gives a run response")
        };
        Ok(Response::Run(RunResult {
            switch_visit: None,
            mutant_id: None,
            ..result
        }))
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
    let findings: Vec<&str> = outcome
        .findings
        .iter()
        .filter(|finding| finding.mutant_id.as_deref() == Some("m1"))
        .map(|finding| finding.code)
        .collect();
    assert_eq!(findings, [fallow_output::UNPROVEN_KILL_CODE]);
    let failed: Vec<Option<String>> = outcome
        .baseline_failures
        .iter()
        .map(|failure| failure.test_id.clone())
        .collect();
    assert_eq!(failed, vec![Some(tid("t2"))]);
}
