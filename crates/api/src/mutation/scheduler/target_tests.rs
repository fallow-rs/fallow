use super::*;
use fallow_output::DUPLICATE_TEST_IDS_CODE;
use targets::Unmatched;

/// The mutant runs: the tests and the bail flag of each run with an active
/// mutant. Control runs are left out.
fn mutant_runs(spawner: &FakeSpawner) -> Vec<(Option<String>, Vec<String>, bool)> {
    spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.is_some())
        .map(|(_, run)| (run.mutant_id, run.test_ids, run.bail))
        .collect()
}

/// A run in which `killers` fail. A control run, with no active mutant,
/// passes.
fn killed_by_each(run: &RunRequest, killers: &[String]) -> Response {
    if run.mutant_id.is_none() {
        return killed_by_each_always(run, &[]);
    }
    killed_by_each_always(run, killers)
}

/// A run in which `killers` fail, also with no active mutant.
fn killed_by_each_always(run: &RunRequest, killers: &[String]) -> Response {
    let tests: Vec<RunTest> = run
        .test_ids
        .iter()
        .map(|id| RunTest {
            test_id: id.clone(),
            status: if killers.contains(id) {
                TestStatus::Fail
            } else {
                TestStatus::Pass
            },
            failure_kind: killers.contains(id).then(|| "assertion".to_owned()),
            message: None,
        })
        .collect();
    let first = run.test_ids.iter().find(|id| killers.contains(id)).cloned();
    Response::Run(RunResult {
        mutant_id: run.mutant_id.clone(),
        status: if first.is_some() {
            RunStatus::Killed
        } else {
            RunStatus::Survived
        },
        killed_by: first,
        duration_ms: Some(3.0),
        tests_executed: tests.len(),
        tests,
        unhandled_errors: Vec::new(),
        loop_timeout: false,
        worker_mode: None,
    })
}

fn target_config(targets: &[String]) -> ScheduleConfig {
    let mut config = config(1);
    config.targets = targets.to_vec();
    config
}

/// m1: only t1 covers it. m2: t1 and t2 cover it.
fn run_targets(
    targets: &[String],
    killers: &'static [&'static str],
) -> (ScheduleOutcome, FakeSpawner) {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            let killers: Vec<String> = killers.iter().map(|id| tid(id)).collect();
            Ok(killed_by_each(run, &killers))
        },
    ));
    let outcome =
        run_schedule(&spawner, &plan(&["m1", "m2"]), &target_config(targets)).expect("schedule");
    (outcome, spawner)
}

#[test]
fn targets_run_without_bail_then_the_other_tests_run_with_bail() {
    let (outcome, spawner) = run_targets(&[tid("t2")], &["t2"]);
    let first = [
        (Some("m2".to_owned()), vec![tid("t2")], false),
        (Some("m2".to_owned()), vec![tid("t1")], true),
    ];
    assert_eq!(
        mutant_runs(&spawner),
        [first.clone(), first].concat(),
        "only the mutant that a target covers runs, and its unique target kill gets one retry"
    );
    assert!(outcome.results["m2"].retried);
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status, MutantStatus::Killed);
    assert_eq!(m2.killed_by, Some(tid("t2")));
    assert_eq!(m2.killing_tests, [tid("t2")]);
    assert!(m2.kill_matrix_complete);
    assert_eq!(outcome.results["m1"].status, MutantStatus::Pruned);
    assert_eq!(
        outcome.targets,
        [targets::ResolvedTarget {
            target: tid("t2"),
            test_ids: vec![tid("t2")],
            unmatched: None,
        }]
    );
}

#[test]
fn the_first_other_killer_joins_the_target_killers() {
    let (outcome, _) = run_targets(&[tid("t2")], &["t1", "t2"]);
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status, MutantStatus::Killed);
    assert_eq!(m2.killed_by, Some(tid("t2")));
    assert_eq!(m2.killing_tests, [tid("t1"), tid("t2")]);
    assert!(
        m2.kill_matrix_complete,
        "the control run of the other tests passed"
    );
}

#[test]
fn an_other_killer_that_fails_without_the_mutant_leaves_incomplete_evidence() {
    // t1 passes with t2 in the dry run, but fails in a run without t2, also
    // with no active mutant: it depends on the order of the tests.
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(killed_by_each(run, &[tid("t1"), tid("t2")])),
    ))
    .with_control(|_, run| {
        if run.test_ids == [tid("t1")] {
            Ok(killed_by_each_always(run, &[tid("t1")]))
        } else {
            Ok(passing_control(run))
        }
    });
    let outcome =
        run_schedule(&spawner, &plan(&["m2"]), &target_config(&[tid("t2")])).expect("schedule");
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status, MutantStatus::Killed);
    assert_eq!(m2.killed_by, Some(tid("t2")));
    assert!(
        !m2.kill_matrix_complete,
        "an unconfirmed other killer must not remove the uniqueness of a target kill"
    );
    assert!(
        spawner
            .controls()
            .iter()
            .any(|(_, run)| run.test_ids == [tid("t1")]),
        "the other tests get a control run"
    );
}

#[test]
fn a_target_survivor_gets_its_status_from_the_other_tests_in_the_full_mode() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(killed_by_each(run, &[tid("t1")])),
    ));
    let mut config = target_config(&[tid("t2")]);
    config.target_full = true;
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &config).expect("schedule");
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status, MutantStatus::Killed);
    assert_eq!(m2.killed_by, Some(tid("t1")));
    assert_eq!(m2.killing_tests, [tid("t1")]);
    assert!(m2.kill_matrix_complete);
}

#[test]
fn a_file_target_selects_each_test_of_the_file_and_needs_no_other_run() {
    let (outcome, spawner) = run_targets(&["test/a.test.ts".to_owned()], &["t1", "t2"]);
    assert_eq!(
        mutant_runs(&spawner),
        [
            (Some("m1".to_owned()), vec![tid("t1")], false),
            (Some("m2".to_owned()), vec![tid("t1"), tid("t2")], false),
            (Some("m1".to_owned()), vec![tid("t1")], false),
        ],
        "only the unique kill of m1 gets a retry"
    );
    assert_eq!(outcome.results["m2"].killing_tests, [tid("t1"), tid("t2")]);
    assert!(outcome.results["m2"].kill_matrix_complete);
    assert_eq!(outcome.targets[0].test_ids, [tid("t1"), tid("t2")]);
}

#[test]
fn a_single_target_that_selects_no_dry_run_test_stops_the_run() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let error = run_schedule(&spawner, &plan(&["m1"]), &target_config(&[tid("gone")]))
        .expect_err("no target selects a test");
    assert_eq!(
        error,
        ScheduleError::UnmatchedTargets(vec![unmatched(&tid("gone"), Unmatched::NoTest)])
    );
    assert_eq!(dry_runs_of(&spawner).len(), 1, "the file of the target ran");
    let message = error.to_string();
    assert!(
        message.contains("no test of the dry run has this id"),
        "{message}"
    );
}

fn unmatched(target: &str, reason: Unmatched) -> targets::ResolvedTarget {
    targets::ResolvedTarget {
        target: target.to_owned(),
        test_ids: Vec::new(),
        unmatched: Some(reason),
    }
}

#[test]
fn a_pruned_mutant_leaves_its_place_inside_the_limit() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(killed_by_each(run, &[tid("t2")])),
    ));
    let mut plan = plan(&["m1"]);
    plan.pending = vec![ScheduledMutant {
        id: "m2".to_owned(),
        file: "src/a.ts".to_owned(),
        function: None,
    }];
    let outcome = run_schedule(&spawner, &plan, &target_config(&[tid("t2")])).expect("schedule");
    assert_eq!(outcome.results["m1"].status, MutantStatus::Pruned);
    assert_eq!(outcome.results["m2"].status, MutantStatus::Killed);
    assert_eq!(outcome.promoted, ["m2"]);
}

#[test]
fn a_target_timeout_skips_the_other_tests_and_leaves_incomplete_evidence() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| {
            if run.test_ids == [tid("t2")] {
                Ok(run_result(run, RunStatus::Timeout, None))
            } else {
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ));
    let outcome =
        run_schedule(&spawner, &plan(&["m2"]), &target_config(&[tid("t2")])).expect("schedule");
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status, MutantStatus::Timeout);
    assert!(!m2.kill_matrix_complete);
    assert!(
        mutant_runs(&spawner)
            .iter()
            .all(|(_, tests, _)| *tests == [tid("t2")]),
        "a timeout of the targets runs no other test"
    );
}

#[test]
fn a_target_killer_that_fails_without_the_other_tests_leaves_incomplete_evidence() {
    // t2 passes with t1 in the dry run, but fails in a run without t1, also
    // with no active mutant: it depends on the order of the tests. Its kill
    // is no evidence, so it must not count as a unique or a shared kill.
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(killed_by_each(run, &[tid("t2")])),
    ))
    .with_control(|_, run| {
        if run.test_ids == [tid("t2")] {
            Ok(killed_by_each_always(run, &[tid("t2")]))
        } else {
            Ok(passing_control(run))
        }
    });
    let outcome =
        run_schedule(&spawner, &plan(&["m2"]), &target_config(&[tid("t2")])).expect("schedule");
    assert!(
        !outcome.results["m2"].kill_matrix_complete,
        "an unconfirmed target killer must not give complete evidence"
    );
    assert!(
        spawner
            .controls()
            .iter()
            .any(|(_, run)| run.test_ids == [tid("t2")]),
        "the target tests get a control run when the other tests are left out"
    );
}

/// A dry run in which t2 shares its title with another test.
fn dry_with_duplicate_t2() -> DryRunResult {
    DryRunResult {
        duplicate_test_ids: vec![tid("t2")],
        ..standard_dry()
    }
}

#[test]
fn a_duplicate_test_id_is_reported_and_the_run_goes_on() {
    let spawner = FakeSpawner::new(script(
        |_| dry_with_duplicate_t2(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("schedule");
    let issue = outcome
        .issues
        .iter()
        .find(|issue| issue.code == DUPLICATE_TEST_IDS_CODE)
        .expect("a duplicate test id is reported");
    assert!(issue.message.contains(&tid("t2")), "{}", issue.message);
    assert_eq!(outcome.results["m1"].status, MutantStatus::Survived);
    assert_eq!(outcome.duplicate_test_ids, [tid("t2")]);
}

#[test]
fn a_dry_run_without_duplicate_test_ids_reports_no_duplicate_issue() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("schedule");
    assert!(
        outcome
            .issues
            .iter()
            .all(|issue| issue.code != DUPLICATE_TEST_IDS_CODE)
    );
}

#[test]
fn a_target_that_names_a_duplicate_test_id_stops_the_run() {
    let spawner = FakeSpawner::new(script(
        |_| dry_with_duplicate_t2(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let error = run_schedule(&spawner, &plan(&["m1"]), &target_config(&[tid("t2")]))
        .expect_err("a duplicate target id is an error");
    assert_eq!(
        error,
        ScheduleError::DuplicateTargetTestIds(vec![tid("t2")])
    );
    let message = error.to_string();
    assert!(message.contains(&tid("t2")), "{message}");
    assert!(message.contains("not reliable"), "{message}");
}

#[test]
fn a_file_target_drops_the_duplicate_test_ids_and_keeps_the_other_tests() {
    let spawner = FakeSpawner::new(script(
        |_| dry_with_duplicate_t2(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let file = test("t2", 1.0, TestStatus::Pass).file;
    let outcome =
        run_schedule(&spawner, &plan(&["m1"]), &target_config(&[file])).expect("schedule");
    assert_eq!(outcome.targets[0].test_ids, [tid("t1")]);
    assert!(
        outcome
            .issues
            .iter()
            .any(|issue| issue.code == DUPLICATE_TEST_IDS_CODE),
        "the warning names the dropped id"
    );
}

#[test]
fn a_file_target_with_only_duplicate_test_ids_is_unmatched() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            duplicate_test_ids: vec![tid("t1"), tid("t2")],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let file = test("t1", 1.0, TestStatus::Pass).file;
    let error = run_schedule(
        &spawner,
        &plan(&["m1"]),
        &target_config(std::slice::from_ref(&file)),
    )
    .expect_err("no test is left");
    assert_eq!(
        error,
        ScheduleError::UnmatchedTargets(vec![unmatched(&file, Unmatched::NoTest)])
    );
}

#[test]
fn duplicate_test_ids_of_a_file_with_an_unhandled_error_are_not_reported() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            unhandled_errors: vec![UnhandledError {
                message: "boom".to_owned(),
                file: Some("test/a.test.ts".to_owned()),
            }],
            ..dry_with_duplicate_t2()
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("schedule");
    assert!(
        outcome
            .issues
            .iter()
            .all(|issue| issue.code != DUPLICATE_TEST_IDS_CODE)
    );
}

#[test]
fn a_target_that_avoids_the_duplicate_test_id_runs() {
    let spawner = FakeSpawner::new(script(
        |_| dry_with_duplicate_t2(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome =
        run_schedule(&spawner, &plan(&["m1"]), &target_config(&[tid("t1")])).expect("schedule");
    assert_eq!(outcome.targets[0].test_ids, [tid("t1")]);
}

#[test]
fn a_target_that_reaches_no_planned_code_is_reported_and_the_other_targets_run() {
    // The runner lists test/b.test.ts, but no planned code reaches it, so
    // the dry run does not run it.
    let (outcome, spawner) = run_targets_result(&[tid("t2"), "test/b.test.ts".to_owned()], &["t2"])
        .expect("one matched target is enough");
    assert_eq!(outcome.results["m2"].killing_tests, [tid("t2")]);
    assert!(!mutant_runs(&spawner).is_empty());
    assert_eq!(outcome.targets.len(), 2);
    assert_eq!(
        outcome.targets[1],
        unmatched("test/b.test.ts", Unmatched::NoPlannedCode)
    );
}

#[test]
fn a_target_outside_the_test_files_of_the_runner_is_reported_and_the_other_targets_run() {
    let (outcome, _) = run_targets_result(&[tid("t1"), "test/missing.test.ts".to_owned()], &["t1"])
        .expect("one matched target is enough");
    assert_eq!(outcome.results["m1"].killing_tests, [tid("t1")]);
    assert_eq!(
        outcome.targets[1],
        unmatched("test/missing.test.ts", Unmatched::NotATestFile)
    );
}

#[test]
fn targets_that_match_no_dry_run_file_stop_the_run_before_the_dry_run() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let error = run_schedule(
        &spawner,
        &plan(&["m1"]),
        &target_config(&[
            "test/missing.test.ts".to_owned(),
            "test/b.test.ts".to_owned(),
        ]),
    )
    .expect_err("no target matches");
    assert_eq!(
        error,
        ScheduleError::UnmatchedTargets(vec![
            unmatched("test/missing.test.ts", Unmatched::NotATestFile),
            unmatched("test/b.test.ts", Unmatched::NoPlannedCode),
        ])
    );
    assert!(dry_runs_of(&spawner).is_empty(), "no dry run happens");
    let message = error.to_string();
    assert!(message.contains("does not list the file"), "{message}");
    assert!(message.contains("reaches no planned code"), "{message}");
}

fn run_targets_result(
    targets: &[String],
    killers: &'static [&'static str],
) -> Result<(ScheduleOutcome, FakeSpawner), ScheduleError> {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            let killers: Vec<String> = killers.iter().map(|id| tid(id)).collect();
            Ok(killed_by_each(run, &killers))
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &target_config(targets))?;
    Ok((outcome, spawner))
}

#[test]
fn targets_without_a_test_file_of_the_plan_stop_the_run() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let mut plan = plan(&["m1"]);
    plan.test_files.clear();
    let error = run_schedule(
        &spawner,
        &plan,
        &target_config(&["test/a.test.ts".to_owned(), "src/a.ts".to_owned()]),
    )
    .expect_err("no test file reaches the planned code");
    assert_eq!(
        error,
        ScheduleError::UnmatchedTargets(vec![
            unmatched("test/a.test.ts", Unmatched::NoPlannedCode),
            unmatched("src/a.ts", Unmatched::NotATestFile),
        ])
    );
    assert!(dry_runs_of(&spawner).is_empty(), "no dry run happens");
}

#[test]
fn targets_without_a_test_file_of_the_runner_in_the_plan_stop_the_run() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let mut plan = plan(&["m1"]);
    plan.test_files = vec!["test/types.test-d.ts".to_owned()];
    let error = run_schedule(
        &spawner,
        &plan,
        &target_config(&["test/a.test.ts".to_owned()]),
    )
    .expect_err("the dry run runs no file");
    assert_eq!(
        error,
        ScheduleError::UnmatchedTargets(vec![unmatched(
            "test/a.test.ts",
            Unmatched::NoPlannedCode
        )])
    );
    assert!(dry_runs_of(&spawner).is_empty(), "no dry run happens");
}
