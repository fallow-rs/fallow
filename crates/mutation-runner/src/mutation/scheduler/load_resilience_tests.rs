//! Load-resilience rules for the mutation scheduler (issue #6127):
//! 1. An unsettled first-pass timeout whose doubled-timeout retry passes all
//!    covering tests runs a confirmation pass instead of becoming `flaky`.
//! 2. Under recent load or timeouts (or on a slow run), a non-assertion error
//!    kill runs a control check on the failing test and repeats under the
//!    mutant before being accepted and cached.

use crate::mutation::scheduler::MutantOutcomeFlags;
use std::sync::atomic::AtomicUsize;

use super::*;

/// A `RunResult` where `killer` fails with `failure_kind: "error"`.
pub(super) fn error_kill(run: &RunRequest, killer: &str, duration_ms: f64) -> Response {
    let tests = run
        .test_ids
        .iter()
        .map(|id| RunTest {
            test_id: id.clone(),
            status: if id == killer {
                TestStatus::Fail
            } else {
                TestStatus::Pass
            },
            failure_kind: (id == killer).then(|| "error".to_owned()),
            message: (id == killer).then(|| "SQLITE_BUSY: database is locked".to_owned()),
        })
        .collect();
    Response::Run(RunResult {
        switch_visit: None,
        mutant_id: run.mutant_id.clone(),
        status: RunStatus::Killed,
        killed_by: Some(killer.to_owned()),
        duration_ms: Some(duration_ms),
        tests_executed: run.test_ids.len(),
        tests,
        unhandled_errors: Vec::new(),
        loop_timeout: false,
        worker_mode: None,
        worker_runs: Vec::new(),
        isolated_after_pass: false,
        shared_process: false,
    })
}

/// Dry run where m1 is covered only by t1 (in a.test.ts) and m2 is covered only
/// by t2 (in b.test.ts), so neither has extra confirmation tests.
fn isolated_dry() -> DryRunResult {
    DryRunResult {
        tests: vec![
            DryTest {
                index: None,
                test_id: "test/a.test.ts::t1".to_owned(),
                file: "test/a.test.ts".to_owned(),
                duration_ms: Some(2.0),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
            },
            DryTest {
                index: None,
                test_id: "test/b.test.ts::t2".to_owned(),
                file: "test/b.test.ts".to_owned(),
                duration_ms: Some(4.0),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
            },
        ],
        hits: BTreeMap::from([
            ("test/a.test.ts::t1".to_owned(), vec!["m1".to_owned()]),
            ("test/b.test.ts::t2".to_owned(), vec!["m2".to_owned()]),
        ]),
        static_hits: Vec::new(),
        file_hits: None,
        unhandled_errors: Vec::new(),
        unloaded_paths: Vec::new(),
        file_setup_ms: BTreeMap::new(),
        duplicate_test_ids: Vec::new(),
        incomplete_files: Vec::new(),
    }
}

/// Control runs with `bail == false`.
fn non_bail_controls(spawner: &FakeSpawner) -> Vec<(usize, RunRequest)> {
    spawner
        .controls()
        .into_iter()
        .filter(|(_, run)| !run.bail)
        .collect()
}

#[test]
fn an_unsettled_timeout_whose_doubled_retry_survives_confirms_as_survived() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    let result = &outcome.results["m1"];
    assert_eq!(result.status(), MutantStatus::Survived);
    assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
    let statuses: Vec<MutantStatus> = result.attempts.iter().map(|a| a.status).collect();
    assert_eq!(
        statuses,
        [
            MutantStatus::Timeout,
            MutantStatus::Survived,
            MutantStatus::Survived,
        ]
    );
    assert!(outcome.cache_keys.contains_key("m1"));
    assert_eq!(journal.ids(), vec!["m1".to_owned()]);
    let runs = spawner.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].0, 1, "the retry uses a new companion");
    assert_eq!(runs[1].1.timeout_ms, 2 * runs[0].1.timeout_ms);
    assert_eq!(
        runs[1].1.loop_budget_ms.map(|ms| ms / 2),
        runs[0].1.loop_budget_ms
    );
    // m1 is covered by t1, and test/a.test.ts also has t2: confirmation widens
    // to [t1, t2] with doubled timeout.
    assert_eq!(runs[2].1.test_ids, vec![tid("t1"), tid("t2")]);
    assert!(runs[2].1.timeout_ms >= runs[1].1.timeout_ms);
}

#[test]
fn a_watchdog_timeout_whose_retry_survives_widens_confirmation_and_can_kill_with_new_test() {
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            dry.tests.push(DryTest {
                test_id: tid("t2_extra"),
                file: "test/a.test.ts".to_owned(),
                status: TestStatus::Pass,
                duration_ms: Some(4.0),
                failure_kind: None,
                message: None,
                index: None,
            });
            dry
        },
        |index, run| {
            if index == 0 {
                Err(LinkFault::Timeout)
            } else if index == 1 {
                Ok(run_result(run, RunStatus::Survived, None))
            } else {
                Ok(run_result(run, RunStatus::Killed, Some(&tid("t2_extra"))))
            }
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    let result = &outcome.results["m1"];
    assert_eq!(result.status(), MutantStatus::Killed);
    assert_eq!(
        result.killed_by().map(String::as_str),
        Some(tid("t2_extra").as_str())
    );
    assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
    let runs = spawner.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].1.test_ids, vec![tid("t1")]);
    assert!(runs[2].1.test_ids.contains(&tid("t2_extra")));
    assert!(
        runs[2].1.timeout_ms >= runs[1].1.timeout_ms,
        "confirmation timeout stays at least as wide as the doubled retry"
    );
}

#[test]
fn an_unsettled_timeout_whose_confirmation_fails_to_survive_becomes_flaky() {
    for third in [RunStatus::Timeout, RunStatus::Killed] {
        let journal = Arc::new(FakeJournal::default());
        let spawner = FakeSpawner::new(script(
            |_| standard_dry(),
            move |index, run| {
                Ok(match index {
                    0 => run_result(run, RunStatus::Timeout, None),
                    1 => run_result(run, RunStatus::Survived, None),
                    _ => run_result(
                        run,
                        third,
                        (third == RunStatus::Killed).then(|| tid("t1")).as_deref(),
                    ),
                })
            },
        ));
        let mut cfg = config(1);
        cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

        assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky, "{third:?}");
        assert!(journal.ids().is_empty(), "{third:?}");
    }
}

#[test]
fn a_timeout_then_survived_whose_confirmation_hits_time_budget_stays_survived_and_uncached() {
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| isolated_dry(),
        move |index, run| {
            if index == 0 {
                Ok(run_result(run, RunStatus::Timeout, None))
            } else {
                // Advance past the time budget right after the doubled-timeout
                // retry returns Survived, so the confirmation pass sees Pending.
                run_clock.advance(Duration::from_secs(120));
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ));
    let mut cfg = budgeted_config(&clock, Duration::from_secs(60));
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert!(outcome.unretried.contains(&"m1".to_owned()));
    assert!(
        journal.ids().is_empty(),
        "unconfirmed survivor must not be journaled"
    );
}

#[test]
fn a_partial_staged_timeout_whose_retry_survives_stays_flaky() {
    // m2 is covered by t1 (2ms) and t2 (100ms), in two files. With a 10ms
    // cap, stage 1 runs only t1 and times out before t2 ever runs; the retry
    // of t1 survives, which must not claim m2 survived t2.
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            let t2 = "test/b.test.ts::t2".to_owned();
            dry.tests[1].test_id.clone_from(&t2);
            dry.tests[1].file = "test/b.test.ts".to_owned();
            let hits = dry.hits.remove(&tid("t2")).unwrap_or_default();
            dry.hits.insert(t2, hits);
            dry
        },
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ));
    let mut cfg = config(1);
    cfg.mutant_time_cap = Some(Duration::from_millis(10));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert_eq!(spawner.runs().len(), 2);
}

#[test]
fn an_error_kill_under_load_whose_control_reproduces_failure_is_not_killed() {
    let journal = Arc::new(FakeJournal::default());
    let t2 = "test/b.test.ts::t2".to_owned();
    let t2_run = t2.clone();
    let t2_ctrl = t2.clone();
    let spawner = FakeSpawner::new(script(
        |_| isolated_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            Ok(error_kill(run, &t2_run, 12.0))
        },
    ))
    .with_control(move |_, run| {
        if !run.bail && run.test_ids == vec![t2_ctrl.clone()] {
            return Ok(error_kill(run, &t2_ctrl, 12.0));
        }
        Ok(default_control(run))
    });
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::RuntimeError);
    assert!(
        outcome
            .baseline_failures
            .iter()
            .any(|f| f.test_id.as_deref() == Some(t2.as_str())),
        "failing test is recorded as a baseline failure: {:?}",
        outcome.baseline_failures
    );
    assert!(
        !journal.ids().contains(&"m2".to_owned()),
        "reproduced control failure must not be journaled"
    );
}

#[test]
fn an_error_kill_under_load_with_other_covering_tests_drops_failing_test_and_reruns() {
    let journal = Arc::new(FakeJournal::default());
    // In standard_dry, m2 is covered by [t1, t2]. t2 throws a load error that
    // also fails in control; m2 drops t2, reruns [t1], and survives (partial,
    // uncached).
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            if run.test_ids.contains(&tid("t2")) {
                Ok(error_kill(run, &tid("t2"), 12.0))
            } else {
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ))
    .with_control(|_, run| {
        if !run.bail && run.test_ids == vec![tid("t1"), tid("t2")] {
            return Ok(error_kill(run, &tid("t2"), 12.0));
        }
        Ok(default_control(run))
    });
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Survived);
    assert!(
        !outcome.cache_keys.contains_key("m2"),
        "partial survivor with dropped test must not be cached"
    );
    assert!(
        !journal.ids().contains(&"m2".to_owned()),
        "partial survivor with dropped test must not be journaled"
    );
    assert!(
        outcome
            .baseline_failures
            .iter()
            .any(|f| f.test_id.as_deref() == Some(tid("t2").as_str()))
    );
}

#[test]
fn an_error_kill_under_load_that_does_not_repeat_under_mutant_is_flaky_and_uncached() {
    let journal = Arc::new(FakeJournal::default());
    let m2_runs = Arc::new(AtomicUsize::new(0));
    let m2_runs_script = Arc::clone(&m2_runs);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            let n = m2_runs_script.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Ok(error_kill(run, &tid("t2"), 12.0))
            } else {
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert!(
        outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(m2_runs.load(Ordering::SeqCst), 2);
    assert!(
        !journal.ids().contains(&"m2".to_owned()),
        "non-repeating error kill must not be journaled"
    );
    assert!(
        non_bail_controls(&spawner)
            .iter()
            .any(|(_, run)| run.test_ids == vec![tid("t1"), tid("t2")]),
        "control check replayed the run context up to the failing test"
    );
}

#[test]
fn an_error_kill_under_load_that_repeats_under_mutant_after_passing_control_is_killed() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            Ok(error_kill(run, &tid("t2"), 12.0))
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert!(
        outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(journal.ids().contains(&"m2".to_owned()));
}

#[test]
fn a_timeout_retry_with_unconfirmed_error_kill_confirms_before_accepting() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| isolated_dry(),
        |index, run| match index {
            0 => Err(LinkFault::Timeout),
            1 => Ok(error_kill(run, "test/a.test.ts::t1", 12.0)),
            _ => Ok(run_result(run, RunStatus::Survived, None)),
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky);
    assert!(journal.ids().is_empty());
    assert_eq!(spawner.runs().len(), 3);
}

/// The confirmation of a timeout survivor adds tests, and the first error of an
/// added test needs its own repeat.
#[test]
fn a_new_error_kill_in_the_confirmation_of_a_timeout_survivor_must_repeat() {
    for (repeats, expected) in [(true, MutantStatus::Killed), (false, MutantStatus::Flaky)] {
        let journal = Arc::new(FakeJournal::default());
        let spawner = FakeSpawner::new(script(
            |_| standard_dry(),
            move |index, run| match index {
                0 => Err(LinkFault::Timeout),
                1 => Ok(run_result(run, RunStatus::Survived, None)),
                2 => Ok(error_kill(run, &tid("t2"), 1_000_000.0)),
                _ if repeats => Ok(error_kill(run, &tid("t2"), 1_000_000.0)),
                _ => Ok(run_result(run, RunStatus::Survived, None)),
            },
        ));
        let mut cfg = config(1);
        cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

        assert_eq!(status(&outcome, "m1"), expected);
        assert_eq!(spawner.runs().len(), 4, "{expected:?}");
        assert_eq!(outcome.results["m1"].attempts.len(), 4, "{expected:?}");
        assert_eq!(journal.ids().is_empty(), !repeats);
    }
}

#[test]
fn an_assertion_kill_under_load_pays_no_extra_cost() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            Ok(run_result(run, RunStatus::Killed, Some(&tid("t2"))))
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert!(
        !outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    let m2_runs = spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some("m2"))
        .count();
    assert_eq!(m2_runs, 1);
    assert!(
        !non_bail_controls(&spawner)
            .iter()
            .any(|(_, run)| run.test_ids == vec![tid("t2")]),
        "assertion kill must not trigger an extra control run"
    );
}

#[test]
fn a_fast_error_kill_on_a_quiet_host_pays_no_extra_cost() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(error_kill(run, &tid("t1"), 12.0)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert!(
        !outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(spawner.runs().len(), 1);
}

#[test]
fn load_pressure_expires_after_the_recent_load_window() {
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let spawner = FakeSpawner::new(script(
        |_| isolated_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            // Advance past the 60s load recency window before m2 runs.
            run_clock.advance(Duration::from_secs(61));
            Ok(error_kill(run, "test/b.test.ts::t2", 12.0))
        },
    ));
    let mut cfg = config(1);
    cfg.clock = Arc::clone(&clock) as Arc<dyn Clock>;
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert!(
        !outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED),
        "expired load pressure must not add extra retries"
    );
}

#[test]
fn a_slow_first_pass_error_kill_confirms_even_without_a_prior_timeout() {
    let m1_runs = Arc::new(AtomicUsize::new(0));
    let m1_runs_script = Arc::clone(&m1_runs);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            let n = m1_runs_script.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                Ok(error_kill(run, &tid("t1"), 3000.0))
            } else {
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky);
    assert!(
        outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(m1_runs.load(Ordering::SeqCst), 2);
}

#[test]
fn different_error_killers_in_bail_mode_do_not_confirm_each_other() {
    let journal = Arc::new(FakeJournal::default());
    let m2_runs = Arc::new(AtomicUsize::new(0));
    let m2_runs_script = Arc::clone(&m2_runs);
    // m2 is covered by [t1, t2]. First pass throws an error in t1; retry throws
    // an unrelated error in t2. The run of these two tests passes, so neither
    // error repeats -> Flaky, never cached/journaled.
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            Ok(match m2_runs_script.fetch_add(1, Ordering::SeqCst) {
                0 => error_kill(run, &tid("t1"), 12.0),
                1 => error_kill(run, &tid("t2"), 12.0),
                _ => run_result(run, RunStatus::Survived, None),
            })
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert_eq!(m2_runs.load(Ordering::SeqCst), 3);
    assert!(
        outcome.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(!journal.ids().contains(&"m2".to_owned()));
}

/// The first killing test can differ between two runs of one mutant, because
/// the test files of a run finish in a different order. An assertion failure
/// is a detection without a repeat, so it confirms the error kill (#7301).
#[test]
fn an_assertion_kill_by_another_test_confirms_an_error_kill() {
    let journal = Arc::new(FakeJournal::default());
    let m2_runs = Arc::new(AtomicUsize::new(0));
    let m2_runs_script = Arc::clone(&m2_runs);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            if m2_runs_script.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(error_kill(run, &tid("t1"), 12.0))
            } else {
                Ok(run_result(run, RunStatus::Killed, Some(&tid("t2"))))
            }
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(outcome.results["m2"].killed_by().cloned(), Some(tid("t2")));
    assert_eq!(m2_runs.load(Ordering::SeqCst), 2, "no added run");
    assert!(journal.ids().contains(&"m2".to_owned()));
}

/// Two `error` kills by different tests get one run of only these two tests. A
/// kill by one of them repeats, also when it is not the test that failed last
/// (#7301). The report keeps each covering test.
#[test]
fn a_repeated_error_of_one_of_two_killers_confirms_the_kill() {
    for repeated in ["t1", "t2"] {
        let journal = Arc::new(FakeJournal::default());
        let m2_runs = Arc::new(Mutex::new(Vec::new()));
        let m2_runs_script = Arc::clone(&m2_runs);
        let spawner = FakeSpawner::new(script(
            |_| {
                let mut dry = standard_dry();
                dry.tests.push(test("t3", 50.0, TestStatus::Pass));
                dry.hits.insert(tid("t3"), vec!["m2".to_owned()]);
                dry
            },
            move |index, run| {
                if run.mutant_id.as_deref() == Some("m1") {
                    return if index == 0 {
                        Err(LinkFault::Timeout)
                    } else {
                        Ok(run_result(run, RunStatus::Timeout, None))
                    };
                }
                let earlier_runs = {
                    let mut runs = m2_runs_script.lock().expect("runs");
                    runs.push(run.test_ids.clone());
                    runs.len() - 1
                };
                let killer = ["t1", "t2", repeated][earlier_runs];
                Ok(error_kill(run, &tid(killer), 12.0))
            },
        ));
        let mut cfg = config(1);
        cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
        let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

        let result = &outcome.results["m2"];
        assert_eq!(result.status(), MutantStatus::Killed, "{repeated}");
        assert_eq!(result.killed_by().cloned(), Some(tid(repeated)));
        assert_eq!(result.covering_tests, [tid("t1"), tid("t2"), tid("t3")]);
        assert_eq!(result.attempts.len(), 3);
        let last_run = m2_runs.lock().expect("runs").pop();
        assert_eq!(last_run, Some(vec![tid("t1"), tid("t2")]));
        assert!(journal.ids().contains(&"m2".to_owned()));
    }
}

/// The retry of an `error` kill runs no control. Thus the run of the two
/// killers checks each `error` kill, also when the load is no longer recent.
#[test]
fn a_second_killer_that_fails_without_the_mutant_does_not_confirm_the_kill() {
    let clock = FakeClock::new();
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        clock: Arc::clone(&clock) as Arc<dyn Clock>,
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..config(1)
    };
    let spawner = FakeSpawner::new(script(
        move |index| {
            if index == 2 {
                clock.advance(Duration::from_secs(61));
            }
            standard_dry()
        },
        |index, run| {
            Ok(if index == 0 {
                error_kill(run, &tid("t1"), 3000.0)
            } else if run.test_ids.contains(&tid("t2")) {
                error_kill(run, &tid("t2"), 15.0)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ))
    .with_control(|index, run| {
        Ok(if index > 0 && run.test_ids.contains(&tid("t2")) {
            error_kill(run, &tid("t2"), 15.0)
        } else {
            default_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert_eq!(outcome.results["m2"].attempts.len(), 3);
    let failed: Vec<_> = outcome
        .baseline_failures
        .iter()
        .map(|failure| failure.test_id.clone())
        .collect();
    assert_eq!(failed, [Some(tid("t2"))]);
    assert!(journal.ids().is_empty());
}

/// A killer can need an earlier test of its file, and a runner without a test
/// filter runs whole files. The run of the two killers then has more tests.
#[test]
fn the_run_of_two_killers_keeps_the_tests_that_they_need() {
    for (test_filter, expected) in [
        (true, vec![tid("setup"), tid("t1"), tid("t2")]),
        (
            false,
            vec![tid("after"), tid("setup"), tid("t1"), tid("t2")],
        ),
    ] {
        let spawner = FakeSpawner::new(move |index, request| match request {
            Request::Init(_) => Ok(ready(
                Capabilities {
                    test_filter,
                    ..VITEST_CAPS
                },
                "5.0.4",
            )),
            Request::DryRun { .. } => {
                let mut dry = standard_dry();
                dry.tests.insert(0, test("setup", 1.0, TestStatus::Pass));
                dry.tests.push(test("after", 1.0, TestStatus::Pass));
                Ok(Response::DryRun(dry))
            }
            Request::Run(run) => Ok(match index {
                0 => error_kill(run, &tid("t2"), 3000.0),
                1 => error_kill(run, &tid("t1"), 15.0),
                _ => error_kill(run, &tid("t2"), 20.0),
            }),
            _ => Err(LinkFault::Protocol("unexpected request".to_owned())),
        });
        let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");

        assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
        let runs = spawner.runs();
        let mut last = runs.last().expect("a run").1.test_ids.clone();
        if !test_filter {
            last.sort();
        }
        assert_eq!(last, expected, "test filter: {test_filter}");
    }
}

/// The budget can end before the run of the two killers. The mutant is then
/// `flaky`, the report keeps both runs, and the run is not complete.
#[test]
fn two_error_killers_without_a_deciding_run_keep_both_runs() {
    let clock = FakeClock::new();
    let cfg = budgeted_config(&clock, Duration::from_millis(3015));
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            let (killer, ms) = if index == 0 { ("t1", 3000) } else { ("t2", 15) };
            clock.advance(Duration::from_millis(ms));
            Ok(error_kill(run, &tid(killer), ms as f64))
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &cfg).expect("run");

    let result = &outcome.results["m2"];
    assert_eq!(result.status(), MutantStatus::Flaky);
    assert_eq!(result.duration_ms, Some(3000));
    assert_eq!(result.attempts.len(), 2);
    assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
    assert_eq!(outcome.unretried, ["m2"]);
}

#[test]
fn incomplete_first_matrix_error_kill_is_not_journaled_as_complete_on_retry() {
    let journal = Arc::new(FakeJournal::default());
    let m2_runs = Arc::new(AtomicUsize::new(0));
    let m2_runs_script = Arc::clone(&m2_runs);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            let n = m2_runs_script.fetch_add(1, Ordering::SeqCst);
            let Response::Run(mut result) = error_kill(run, &tid("t1"), 12.0) else {
                unreachable!()
            };
            if n == 0 {
                // First run omits t2 -> incomplete matrix evidence.
                result.tests.retain(|t| t.test_id == tid("t1"));
                result.tests_executed = 1;
            }
            Ok(Response::Run(result))
        },
    ));
    let mut cfg = config(1);
    cfg.flags = cfg
        .flags
        .with(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert!(!outcome.results["m2"].is_matrix_complete());
    assert!(
        !journal.ids().contains(&"m2".to_owned()),
        "incomplete first matrix run must not be journaled as complete"
    );
}

#[test]
fn whole_file_runner_sends_full_file_in_error_kill_control_run() {
    let caps = Capabilities {
        test_filter: false,
        ..VITEST_CAPS
    };
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(_) => Ok(ready(caps, "5.0.4")),
        Request::DryRun { .. } => Ok(Response::DryRun(standard_dry())),
        Request::Run(run) => {
            if run.mutant_id.as_deref() == Some("m1") {
                return if index == 0 {
                    Err(LinkFault::Timeout)
                } else {
                    Ok(run_result(run, RunStatus::Timeout, None))
                };
            }
            Ok(error_kill(run, &tid("t1"), 12.0))
        }
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Invalidate,
        })),
        Request::Shutdown
        | Request::Replay(_)
        | Request::Record { .. }
        | Request::Adopt(_)
        | Request::CheckWorkers(_)
        | Request::ListUnselected { .. } => Err(LinkFault::Protocol("no response".to_owned())),
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert!(
        non_bail_controls(&spawner)
            .iter()
            .any(|(_, run)| run.test_ids == vec![tid("t1"), tid("t2")]),
        "whole-file runner must receive the whole file in control runs"
    );
}

#[test]
fn a_partial_timeout_retry_with_dropped_tests_does_not_confirm_as_survived() {
    let journal = Arc::new(FakeJournal::default());
    // Companion 1 (retry) drops t2 in its dry run and passes only t1. Even if
    // companion 2 would pass both, retry did not pass all covering tests -> Flaky.
    let spawner = FakeSpawner::new(script(
        |index| {
            let mut dry = standard_dry();
            if index == 1 {
                dry.tests[1].status = TestStatus::Fail;
            }
            dry
        },
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ));
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert!(journal.ids().is_empty());
    assert_eq!(spawner.runs().len(), 2);
}

#[test]
fn a_widened_timeout_confirmation_with_timed_out_new_killer_control_becomes_flaky() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| match index {
            0 => Ok(run_result(run, RunStatus::Timeout, None)),
            1 => Ok(run_result(run, RunStatus::Survived, None)),
            // Confirmation widens m1 to [t1, t2]; new test t2 kills m1.
            _ => Ok(run_result(run, RunStatus::Killed, Some(&tid("t2")))),
        },
    ))
    .with_control(|index, run| {
        if index >= 2 && !run.bail {
            return Ok(run_result(run, RunStatus::Timeout, None));
        }
        Ok(default_control(run))
    });
    let mut cfg = config(1);
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky);
    assert!(journal.ids().is_empty());
}

#[test]
fn a_load_widened_confirmation_respects_remaining_budget_and_emits_mutually_exclusive_flags() {
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let spawner = FakeSpawner::new(script(
        |_| isolated_dry(),
        move |index, run| {
            if index == 0 {
                Err(LinkFault::Timeout)
            } else {
                // Retry consumes almost the entire 40s budget, leaving 50ms.
                run_clock.advance(Duration::from_millis(39_950));
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ))
    .with_control(|index, run| {
        if index > 0 && run.bail {
            let Response::Run(result) = passing_control(run) else {
                unreachable!()
            };
            return Ok(Response::Run(RunResult {
                duration_ms: Some(15_000.0),
                ..result
            }));
        }
        Ok(default_control(run))
    });
    let cfg = budgeted_config(&clock, Duration::from_secs(40));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    // Confirmation skipped because remaining 50ms cannot fit the base doubled window.
    assert_eq!(spawner.runs().len(), 2);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert!(outcome.unretried.contains(&"m1".to_owned()));
    assert!(
        !outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED),
        "unretried and retried must stay mutually exclusive"
    );
    assert!(outcome.results["m1"].attempts.is_empty());
}

#[test]
fn result_cache_stores_confirmed_timeout_survivor_and_skips_budget_interrupted_one() {
    use crate::mutation::result_cache::{KeyFiles, ResultCache};
    use tempfile::TempDir;

    let open_cache = |dir: &std::path::Path| {
        ResultCache::open(
            &dir.join(".fallow/mutation"),
            dir,
            "vitest",
            KeyFiles::default(),
        )
    };

    // 1. Interrupted confirmation: ResultCache must NOT store the unconfirmed survivor.
    let tmp_cut = TempDir::new().expect("tempdir");
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let spawner_cut = FakeSpawner::new(script(
        |_| isolated_dry(),
        move |index, run| {
            if index == 0 {
                Ok(run_result(run, RunStatus::Timeout, None))
            } else {
                run_clock.advance(Duration::from_secs(120));
                Ok(run_result(run, RunStatus::Survived, None))
            }
        },
    ));
    let mut cfg_cut = budgeted_config(&clock, Duration::from_secs(60));
    let cache_cut = Arc::new(open_cache(tmp_cut.path()));
    cfg_cut.cache = Some(Arc::clone(&cache_cut) as Arc<dyn ResultLookup>);
    let outcome_cut = run_schedule(&spawner_cut, &plan(&["m1"]), &cfg_cut).expect("run");
    assert!(
        !outcome_cut.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(outcome_cut.unretried.contains(&"m1".to_owned()));
    let counts_cut = cache_cut.record(&outcome_cut);
    assert_eq!(counts_cut.stored, 0);
    cache_cut.save().expect("save");
    let reloaded_cut = open_cache(tmp_cut.path());
    assert!(
        reloaded_cut
            .get("m1", &outcome_cut.cache_keys["m1"])
            .is_none()
    );

    // 2. Completed confirmation: ResultCache stores the confirmed survivor and reads it back.
    let tmp_ok = TempDir::new().expect("tempdir");
    let spawner_ok = FakeSpawner::new(script(
        |_| isolated_dry(),
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ));
    let mut cfg_ok = config(1);
    let cache_ok = Arc::new(open_cache(tmp_ok.path()));
    cfg_ok.cache = Some(Arc::clone(&cache_ok) as Arc<dyn ResultLookup>);
    let outcome_ok = run_schedule(&spawner_ok, &plan(&["m1"]), &cfg_ok).expect("run");
    assert!(
        outcome_ok.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(outcome_ok.unretried.is_empty());
    let counts_ok = cache_ok.record(&outcome_ok);
    assert_eq!(counts_ok.stored, 1);
    cache_ok.save().expect("save");
    let reloaded_ok = open_cache(tmp_ok.path());
    let key = &outcome_ok.cache_keys["m1"];
    let cached = reloaded_ok.get("m1", key).expect("cached survivor");
    assert_eq!(cached.status(), MutantStatus::Survived);
}

/// A request lists the fast test `t2` before the slow test `t1`, and the runner
/// runs the file in its own order. The control run of a kill by `t2` thus needs
/// `t1`, which gives `t2` its state.
#[test]
fn the_control_run_of_an_error_kill_has_the_earlier_tests_of_its_file() {
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            dry.tests[0].duration_ms = Some(11_000.0);
            dry
        },
        |_, run| Ok(error_kill(run, &tid("t2"), 120_000.0)),
    ))
    .with_control(|_, run| {
        Ok(if run.test_ids.contains(&tid("t1")) {
            default_control(run)
        } else {
            error_kill(run, &tid("t2"), 5.0)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(outcome.baseline_failures, []);
}

/// The request is `t3`, `t2`, `t1` and the file order is `t1`, `t2`, `t3`. The
/// killer `t2` ends the run, so `t3` did not run. A control run with `t3` can
/// fail it for another reason, and Fallow then drops a valid test.
#[test]
fn the_control_run_of_an_error_kill_has_no_later_test_of_its_file() {
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            dry.tests = [("t1", 11_000.0), ("t2", 2.0), ("t3", 1.0)]
                .map(|(name, ms)| test(name, ms, TestStatus::Pass))
                .to_vec();
            dry.hits = dry
                .tests
                .iter()
                .map(|test| (test.test_id.clone(), vec!["m1".to_owned()]))
                .collect();
            dry
        },
        |_, run| Ok(error_kill(run, &tid("t2"), 120_000.0)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert_eq!(spawner.runs()[0].1.test_ids, ["t3", "t2", "t1"].map(tid));
    let controls = spawner.controls();
    let (_, control) = controls.get(1).expect("a control run after the self-check");
    assert_eq!(control.test_ids, ["t2", "t1"].map(tid));
}
