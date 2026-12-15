//! The cause of a `timeout` status: the loop check of the mutant switch or a
//! clock (issue #5994).

use crate::mutation::scheduler::MutantOutcomeFlags;
use fallow_output::MutantTimeoutCause;

use super::*;

fn cause(outcome: &ScheduleOutcome, id: &str) -> Option<MutantTimeoutCause> {
    outcome.results[id].timeout_cause
}

#[test]
fn a_settled_loop_timeout_has_the_loop_check_cause() {
    let spawner = FakeSpawner::new(script(|_| standard_dry(), |_, run| Ok(loop_timeout(run))));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Timeout);
    assert_eq!(cause(&outcome, "m2"), Some(MutantTimeoutCause::LoopCheck));
}

#[test]
fn a_runner_timeout_and_its_retry_have_the_clock_cause() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert!(
        outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(cause(&outcome, "m1"), Some(MutantTimeoutCause::Clock));
}

#[test]
fn a_watchdog_timeout_has_the_clock_cause() {
    let spawner = FakeSpawner::new(script(|_| standard_dry(), |_, _| Err(LinkFault::Timeout)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert_eq!(cause(&outcome, "m1"), Some(MutantTimeoutCause::Clock));
}

#[test]
fn a_retried_timeout_takes_the_cause_of_the_retry() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            tests: vec![
                test("t1", 2.0, TestStatus::Pass),
                test("t2", 400.0, TestStatus::Pass),
            ],
            ..standard_dry()
        },
        |index, run| {
            Ok(if index == 0 {
                loop_timeout(run)
            } else {
                run_result(run, RunStatus::Timeout, None)
            })
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Timeout);
    assert!(
        outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(cause(&outcome, "m2"), Some(MutantTimeoutCause::Clock));
}

#[test]
fn a_status_other_than_timeout_has_no_cause() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Killed, Some(&tid("t1")))
            })
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert_eq!(cause(&outcome, "m1"), None);
}

pub(super) fn open_real_cache(
    dir: &std::path::Path,
) -> Arc<crate::mutation::result_cache::ResultCache> {
    Arc::new(crate::mutation::result_cache::ResultCache::open(
        &dir.join(".fallow/mutation"),
        dir,
        "vitest",
        crate::mutation::result_cache::KeyFiles::default(),
    ))
}

#[test]
fn confirmed_timeouts_from_all_three_paths_hit_cache_and_preserve_cause() {
    // 1) Settled loop timeout (measured test budget).
    // 2) First-pass timeout settled by a fast control run.
    // 3) Doubled-timeout retry confirmed as timeout.
    for (name, mutant, expected_cause, expected_retried, spawner_fn) in [
        (
            "loop_budget",
            "m2",
            MutantTimeoutCause::LoopCheck,
            false,
            (|| FakeSpawner::new(script(|_| standard_dry(), |_, run| Ok(loop_timeout(run)))))
                as fn() -> FakeSpawner,
        ),
        (
            "fast_control",
            "m1",
            MutantTimeoutCause::Clock,
            false,
            (|| {
                FakeSpawner::new(script(
                    |_| standard_dry(),
                    |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
                ))
                .with_control(|_, run| Ok(passing_control(run)))
            }) as fn() -> FakeSpawner,
        ),
        (
            "doubled_retry",
            "m1",
            MutantTimeoutCause::Clock,
            true,
            (|| {
                FakeSpawner::new(script(
                    |_| standard_dry(),
                    |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
                ))
            }) as fn() -> FakeSpawner,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let cache = open_real_cache(dir.path());
        let first_spawner = spawner_fn();
        let first_config = ScheduleConfig {
            cache: Some(Arc::clone(&cache) as Arc<dyn ResultLookup>),
            ..config(1)
        };
        let first = run_schedule(&first_spawner, &plan(&[mutant]), &first_config).expect(name);
        assert_eq!(status(&first, mutant), MutantStatus::Timeout, "{name}");
        assert_eq!(
            first.results[mutant]
                .flags
                .contains(MutantOutcomeFlags::RETRIED),
            expected_retried,
            "{name}"
        );
        assert_eq!(cause(&first, mutant), Some(expected_cause), "{name}");
        assert_eq!(cache.record(&first).stored, 1, "{name}");
        cache.save().unwrap();

        let reopened = open_real_cache(dir.path());
        let repeat_spawner = spawner_fn();
        let repeat_config = ScheduleConfig {
            cache: Some(Arc::clone(&reopened) as Arc<dyn ResultLookup>),
            ..config(1)
        };
        let repeat = run_schedule(&repeat_spawner, &plan(&[mutant]), &repeat_config).expect(name);
        assert_eq!(status(&repeat, mutant), MutantStatus::Timeout, "{name}");
        assert!(
            repeat.results[mutant]
                .flags
                .contains(MutantOutcomeFlags::CACHED),
            "{name}"
        );
        assert_eq!(
            repeat.results[mutant]
                .flags
                .contains(MutantOutcomeFlags::RETRIED),
            expected_retried,
            "{name}"
        );
        assert_eq!(cause(&repeat, mutant), Some(expected_cause), "{name}");
        assert!(
            repeat_spawner
                .runs()
                .iter()
                .all(|(_, run)| run.mutant_id.is_none()),
            "{name}: repeat run must not re-execute the cached timeout mutant"
        );
    }
}

#[test]
fn unretried_timeout_is_not_cached_and_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open_real_cache(dir.path());
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let first_spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            run_clock.advance(Duration::from_millis(300));
            Ok(run_result(run, RunStatus::Timeout, None))
        },
    ));
    let mut first_config = budgeted_config(&clock, Duration::from_millis(150));
    first_config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    let first = run_schedule(&first_spawner, &plan(&["m1"]), &first_config).expect("first");
    assert_eq!(status(&first, "m1"), MutantStatus::Timeout);
    assert_eq!(first.unretried, vec!["m1".to_owned()]);
    assert_eq!(cache.record(&first).stored, 0);
    cache.save().unwrap();

    let reopened = open_real_cache(dir.path());
    let repeat_spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let repeat_config = ScheduleConfig {
        cache: Some(Arc::clone(&reopened) as Arc<dyn ResultLookup>),
        ..config(1)
    };
    let repeat = run_schedule(&repeat_spawner, &plan(&["m1"]), &repeat_config).expect("repeat");
    assert!(
        !repeat.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::CACHED)
    );
    assert_eq!(status(&repeat, "m1"), MutantStatus::Killed);
}

#[test]
fn skipped_loop_rest_after_budget_expiry_is_not_cached() {
    let dir = tempfile::tempdir().unwrap();
    let cache = open_real_cache(dir.path());
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let first_spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            run_clock.advance(Duration::from_millis(300));
            Ok(loop_timeout_before_the_killer(run))
        },
    ));
    let mut first_config = budgeted_config(&clock, Duration::from_millis(150));
    first_config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    let first = run_schedule(&first_spawner, &plan(&["m2"]), &first_config).expect("first");
    assert_eq!(status(&first, "m2"), MutantStatus::Timeout);
    assert_eq!(cause(&first, "m2"), Some(MutantTimeoutCause::LoopCheck));
    assert_eq!(
        cache.record(&first).stored,
        0,
        "a settled loop timeout whose remaining tests were skipped by budget expiry is not cached"
    );
    cache.save().unwrap();

    let reopened = open_real_cache(dir.path());
    let repeat_spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(loop_timeout_before_the_killer(run)),
    ));
    let repeat_config = ScheduleConfig {
        cache: Some(Arc::clone(&reopened) as Arc<dyn ResultLookup>),
        ..config(1)
    };
    let repeat = run_schedule(&repeat_spawner, &plan(&["m2"]), &repeat_config).expect("repeat");
    assert!(
        !repeat.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::CACHED)
    );
    assert_eq!(status(&repeat, "m2"), MutantStatus::Killed);
}

#[test]
fn timeout_with_first_pass_dropped_test_is_not_cached_after_retry() {
    // Companion 0 dry-runs both t1 and t2. Companion 1 (restarted after a
    // runtime error on m3) drops t2 on its dry run, so m2's first pass runs
    // only t1 and times out. Companion 2 (the retry) rediscovers both t1 and
    // t2 and times out again. Because the first pass dropped t2, the timeout
    // is not cached under the full key.
    let dry = |index: usize| DryRunResult {
        tests: if index == 1 {
            vec![test("t1", 2.0, TestStatus::Pass)]
        } else {
            vec![
                test("t1", 2.0, TestStatus::Pass),
                test("t2", 3.0, TestStatus::Pass),
            ]
        },
        hits: BTreeMap::from([
            (tid("t1"), vec!["m3".to_owned(), "m2".to_owned()]),
            (tid("t2"), vec!["m2".to_owned()]),
        ]),
        ..standard_dry()
    };
    let spawner = FakeSpawner::new(script(dry, |index, run| {
        if run.mutant_id.as_deref() == Some("m3") && index == 0 {
            Err(LinkFault::Exited {
                stderr_tail: "crash".to_owned(),
            })
        } else if run.mutant_id.as_deref() == Some("m3") {
            Ok(run_result(run, RunStatus::Killed, Some(&tid("t1"))))
        } else {
            Ok(run_result(run, RunStatus::Timeout, None))
        }
    }));
    let dir = tempfile::tempdir().unwrap();
    let cache = open_real_cache(dir.path());
    let run_config = ScheduleConfig {
        cache: Some(Arc::clone(&cache) as Arc<dyn ResultLookup>),
        ..config(1)
    };
    let outcome = run_schedule(&spawner, &plan(&["m3", "m2"]), &run_config).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Timeout);
    assert!(
        outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(
        !outcome.cache_keys.contains_key("m2"),
        "a timeout whose first pass dropped a covering test must not keep its cache key"
    );
    // Only m3 (killed) is stored; m2 is excluded.
    assert_eq!(cache.record(&outcome).stored, 1);
}
