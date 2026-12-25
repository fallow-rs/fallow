//! The opt-in second dry run of `--repeat-dry-run` (issue #5994).

use super::repeat_dry::{
    NONDETERMINISTIC_DUPLICATE, NONDETERMINISTIC_HITS, NONDETERMINISTIC_RESULT,
};
use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;

fn repeat_config() -> ScheduleConfig {
    {
        let base = config(1);
        ScheduleConfig {
            flags: base
                .flags
                .with(crate::mutation::scheduler::ScheduleConfigFlags::REPEAT_DRY_RUN),
            ..base
        }
    }
}

fn baseline_of<'a>(outcome: &'a ScheduleOutcome, test: &str) -> Option<&'a BaselineFailure> {
    outcome
        .baseline_failures
        .iter()
        .find(|failure| failure.test_id.as_deref() == Some(test))
}

fn baseline_message(outcome: &ScheduleOutcome, test: &str) -> Option<String> {
    baseline_of(outcome, test).and_then(|failure| failure.message.clone())
}

fn killed_by_first_test(run: &RunRequest) -> Response {
    let killer = run.test_ids.first().cloned();
    run_result(run, RunStatus::Killed, killer.as_deref())
}

/// A run in which the second dry run (companion 1) gives `second` and each
/// mutant run kills the mutant with its first test.
fn repeat_run(second: impl Fn() -> DryRunResult + Send + Sync + 'static) -> ScheduleOutcome {
    let spawner = FakeSpawner::new(script(
        move |index| {
            if index == 1 { second() } else { standard_dry() }
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    run_schedule(&spawner, &plan(&["m1", "m2"]), &repeat_config()).expect("run")
}

#[test]
fn a_test_that_fails_in_the_second_dry_run_decides_no_mutant() {
    let outcome = repeat_run(|| DryRunResult {
        tests: vec![
            test("t1", 2.0, TestStatus::Fail),
            test("t2", 100.0, TestStatus::Pass),
        ],
        ..standard_dry()
    });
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
        outcome.results["m2"].killed_by().map(String::as_str),
        Some(tid("t2").as_str())
    );
}

#[test]
fn a_test_that_loses_a_mutant_in_the_second_dry_run_decides_no_mutant() {
    let outcome = repeat_run(|| {
        let mut dry = standard_dry();
        dry.hits.insert(tid("t1"), vec!["m2".to_owned()]);
        dry
    });
    assert_eq!(
        baseline_message(&outcome, &tid("t1")).as_deref(),
        Some(NONDETERMINISTIC_HITS)
    );
    assert_eq!(status(&outcome, "m1"), MutantStatus::NoCoverage);
    assert_eq!(
        outcome.results["m2"].killed_by().map(String::as_str),
        Some(tid("t2").as_str())
    );
}

#[test]
fn the_whole_file_retry_of_a_survivor_leaves_out_a_dropped_test() {
    let dry = || DryRunResult {
        tests: vec![
            test("t1", 2.0, TestStatus::Pass),
            test("t2", 100.0, TestStatus::Pass),
            test("t3", 5.0, TestStatus::Pass),
        ],
        ..standard_dry()
    };
    let spawner = FakeSpawner::new(script(
        move |index| {
            let mut result = dry();
            if index == 1 {
                result.hits.insert(tid("t1"), vec!["m2".to_owned()]);
            }
            result
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &repeat_config()).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Survived);
    let runs: Vec<Vec<String>> = spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some("m2"))
        .map(|(_, run)| run.test_ids)
        .collect();
    assert!(
        runs.iter().any(|tests| tests.contains(&tid("t3"))),
        "the retry widens to the file: {runs:?}"
    );
    assert!(
        runs.iter().all(|tests| !tests.contains(&tid("t1"))),
        "no run of m2 gives the dropped t1 back: {runs:?}"
    );
}

#[test]
fn a_test_that_gains_a_mutant_in_the_second_dry_run_decides_no_mutant() {
    let outcome = repeat_run(|| {
        let mut dry = standard_dry();
        dry.hits
            .insert(tid("t2"), vec!["m1".to_owned(), "m2".to_owned()]);
        dry
    });
    assert_eq!(
        baseline_message(&outcome, &tid("t2")).as_deref(),
        Some(NONDETERMINISTIC_HITS)
    );
    assert_eq!(baseline_of(&outcome, &tid("t1")), None);
}

#[test]
fn a_static_mutant_of_one_dry_run_only_is_not_static() {
    let spawner = FakeSpawner::new(script(
        |index| DryRunResult {
            static_hits: if index == 1 {
                Vec::new()
            } else {
                vec!["m3".to_owned()]
            },
            ..standard_dry()
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m3"]), &repeat_config()).expect("run");
    assert_eq!(status(&outcome, "m3"), MutantStatus::NoCoverage);
    assert!(
        !outcome.results["m3"]
            .flags
            .contains(MutantOutcomeFlags::STATIC_MUTANT)
    );
}

#[test]
fn an_error_of_its_file_in_the_second_dry_run_changes_the_result_of_a_test() {
    let outcome = repeat_run(|| DryRunResult {
        unhandled_errors: vec![UnhandledError {
            origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
            message: "afterAll failed".to_owned(),
            file: Some("test/a.test.ts".to_owned()),
        }],
        ..standard_dry()
    });
    assert_eq!(
        baseline_message(&outcome, &tid("t1")).as_deref(),
        Some(NONDETERMINISTIC_RESULT)
    );
    assert_eq!(
        baseline_message(&outcome, &tid("t2")).as_deref(),
        Some(NONDETERMINISTIC_RESULT)
    );
}

#[test]
fn a_global_error_in_the_second_dry_run_stops_the_run() {
    let spawner = FakeSpawner::new(script(
        |index| DryRunResult {
            unhandled_errors: (index == 1)
                .then(|| UnhandledError {
                    origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                    message: "setup failed".to_owned(),
                    file: None,
                })
                .into_iter()
                .collect(),
            ..standard_dry()
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let error = run_schedule(&spawner, &plan(&["m1"]), &repeat_config()).expect_err("a stop");
    assert!(matches!(error, ScheduleError::Baseline(_)), "{error:?}");
}

#[test]
fn a_file_that_a_dry_run_marks_incomplete_keeps_its_hits() {
    let outcome = repeat_run(|| DryRunResult {
        hits: BTreeMap::from([(tid("t2"), vec!["m2".to_owned()])]),
        incomplete_files: vec!["test/a.test.ts".to_owned()],
        ..standard_dry()
    });
    assert!(outcome.baseline_failures.is_empty());
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
}

#[test]
fn a_duplicate_id_in_the_second_dry_run_changes_the_result_of_a_test() {
    let outcome = repeat_run(|| DryRunResult {
        duplicate_test_ids: vec![tid("t2")],
        ..standard_dry()
    });
    assert_eq!(
        baseline_message(&outcome, &tid("t2")).as_deref(),
        Some(NONDETERMINISTIC_DUPLICATE)
    );
}

#[test]
fn a_duplicate_id_of_an_excluded_file_is_no_change() {
    let outcome = repeat_run(|| DryRunResult {
        duplicate_test_ids: vec![tid("t2")],
        unhandled_errors: vec![UnhandledError {
            origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
            message: "after hook failed".to_owned(),
            file: Some("test/a.test.ts".to_owned()),
        }],
        ..standard_dry()
    });
    assert_eq!(
        baseline_message(&outcome, &tid("t2")).as_deref(),
        Some(NONDETERMINISTIC_RESULT),
        "the file error decides, not the duplicate"
    );
}

#[test]
fn a_file_target_with_no_test_left_selects_no_test() {
    let spawner = FakeSpawner::new(script(
        |index| DryRunResult {
            duplicate_test_ids: if index == 1 {
                vec![tid("t1"), tid("t2")]
            } else {
                Vec::new()
            },
            ..standard_dry()
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let config = ScheduleConfig {
        targets: vec!["test/a.test.ts".to_owned()],
        ..repeat_config()
    };
    let error = run_schedule(&spawner, &plan(&["m2"]), &config).expect_err("a stop");
    let ScheduleError::UnmatchedTargets(targets) = &error else {
        panic!("{error:?}");
    };
    assert!(targets[0].test_ids.is_empty());
    assert_eq!(targets[0].unmatched, Some(targets::Unmatched::NoTest));
}

#[test]
fn a_duplicate_id_of_both_dry_runs_is_no_change() {
    let both = || DryRunResult {
        duplicate_test_ids: vec![tid("t2")],
        ..standard_dry()
    };
    let spawner = FakeSpawner::new(script(
        move |_| both(),
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &repeat_config()).expect("run");
    assert_eq!(baseline_of(&outcome, &tid("t2")), None);
}

#[test]
fn a_target_that_only_the_second_dry_run_duplicates_stops_the_run() {
    let spawner = FakeSpawner::new(script(
        |index| DryRunResult {
            duplicate_test_ids: if index == 1 {
                vec![tid("t2")]
            } else {
                Vec::new()
            },
            ..standard_dry()
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let config = ScheduleConfig {
        targets: vec![tid("t2")],
        ..repeat_config()
    };
    let error = run_schedule(&spawner, &plan(&["m2"]), &config).expect_err("a stop");
    assert!(
        matches!(&error, ScheduleError::DuplicateTargetTestIds(ids) if ids == &[tid("t2")]),
        "{error:?}"
    );
}

#[test]
fn a_cached_kill_by_a_dropped_test_runs_again() {
    let spawner = FakeSpawner::new(script(
        |index| {
            if index == 1 {
                DryRunResult {
                    tests: vec![
                        test("t1", 2.0, TestStatus::Pass),
                        test("t2", 100.0, TestStatus::Fail),
                    ],
                    ..standard_dry()
                }
            } else {
                standard_dry()
            }
        },
        |_, run| Ok(killed_by_first_test(run)),
    ));
    let config = ScheduleConfig {
        cache: Some(Arc::new(CachedNewKiller) as Arc<dyn ResultLookup>),
        ..repeat_config()
    };
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
    let m1 = &outcome.results["m1"];
    assert!(
        !m1.flags.contains(MutantOutcomeFlags::CACHED),
        "t2 no longer passes, so its kill is no evidence"
    );
    assert_eq!(m1.killed_by().cloned(), Some(tid("t1")));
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
