//! The cap of test time of one mutant and the cheapest-first order (issue
//! #5501).

use std::sync::atomic::AtomicBool;

use super::load_resilience_tests::error_kill;
use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;

/// The id of t3, the test of the second file of `wide_dry`.
fn t3() -> String {
    "test/b.test.ts::t3".to_owned()
}

/// t1 (2 ms), t2 (50 ms) and t3 (100 ms) hit m1. Only t1 hits m2. t3 is in
/// a second file, because a stage holds whole test files.
fn wide_dry() -> DryRunResult {
    DryRunResult {
        tests: vec![
            test("t1", 2.0, TestStatus::Pass),
            test("t2", 50.0, TestStatus::Pass),
            DryTest {
                test_id: t3(),
                file: "test/b.test.ts".to_owned(),
                ..test("t3", 100.0, TestStatus::Pass)
            },
        ],
        hits: BTreeMap::from([
            (tid("t1"), vec!["m1".to_owned(), "m2".to_owned()]),
            (tid("t2"), vec!["m1".to_owned()]),
            (t3(), vec!["m1".to_owned()]),
        ]),
        ..standard_dry()
    }
}

/// A cap of 100 ms. The estimate of m1 is 1.5 * 152 ms = 228 ms, so m1 runs
/// t1 and t2 (1.5 * 52 ms = 78 ms) and not t3.
fn capped_config() -> ScheduleConfig {
    ScheduleConfig {
        mutant_time_cap: Some(Duration::from_millis(100)),
        ..config(1)
    }
}

/// The tests of each run of `id`.
fn runs_of(spawner: &FakeSpawner, id: &str) -> Vec<Vec<String>> {
    spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some(id))
        .map(|(_, run)| run.test_ids)
        .collect()
}

/// A run result of `run` that took `ms` milliseconds.
fn timed_result(run: &RunRequest, status: RunStatus, ms: f64) -> Response {
    match run_result(run, status, None) {
        Response::Run(result) => Response::Run(RunResult {
            duration_ms: Some(ms),
            ..result
        }),
        other => other,
    }
}

/// `wide_dry` with each dry-run duration times `factor`, as a dry run on a
/// busy host or with more workers measures it.
fn scaled_dry(factor: f64) -> DryRunResult {
    let mut dry = wide_dry();
    for test in &mut dry.tests {
        test.duration_ms = test.duration_ms.map(|ms| ms * factor);
    }
    dry
}

#[test]
fn a_mutant_whose_first_stage_reaches_the_cap_is_pending_and_gets_no_retry() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(timed_result(run, RunStatus::Survived, 100.0)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(runs_of(&spawner, "m1"), [vec![tid("t1"), tid("t2")]]);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert!(
        !outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(
        outcome.capped.get("m1"),
        Some(&CappedMutant {
            covering_tests: 3,
            tests_run: 2,
            estimated_test_ms: 228,
            cap_ms: 100,
        })
    );
    assert_eq!(outcome.results["m1"].duration_ms, Some(100));
    assert_eq!(
        outcome.results["m1"].covering_tests,
        [tid("t1"), tid("t2"), t3()],
        "the report lists each covering test"
    );
}

#[test]
fn a_wide_mutant_whose_stages_end_inside_the_cap_survives() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(timed_result(run, RunStatus::Survived, 10.0)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    let runs = runs_of(&spawner, "m1");
    assert_eq!(
        runs[..2],
        [vec![tid("t1"), tid("t2")], vec![t3()]],
        "the first stage fits the estimate in the cap, the second gets the rest"
    );
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert!(outcome.capped.is_empty());
    assert_eq!(
        runs[2..],
        [vec![tid("t1"), tid("t2"), t3()]],
        "the survivor retry runs each covering test"
    );
}

#[test]
fn a_pass_in_a_shared_process_of_one_stage_needs_a_retry_of_each_file_alone() {
    // The last stage runs t3 alone. In the second case the runner fails
    // outside a test first, and the scheduler runs t3 again.
    for host_failure in [false, true] {
        let failed = AtomicBool::new(!host_failure);
        let spawner = FakeSpawner::new(script(
            |_| wide_dry(),
            move |_, run| {
                Ok(if run.shared_pass == SharedPass::IsolatedNow {
                    run_result(run, RunStatus::Timeout, None)
                } else if run.test_ids != [t3()] {
                    isolate_batch_tests::shared_pass(run)
                } else if failed.swap(true, Ordering::SeqCst) {
                    run_result(run, RunStatus::Survived, None)
                } else {
                    run_result(run, RunStatus::HostFailure, None)
                })
            },
        ));
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
        let runs = runs_of(&spawner, "m1");
        assert_eq!(runs.last(), Some(&vec![tid("t1"), tid("t2"), t3()]));
        assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    }
}

#[test]
fn the_cap_decision_does_not_change_with_the_dry_run_durations() {
    // A cap of 400 ms. With the dry-run durations times 1.5 the estimate of
    // m1 is 342 ms, with times 3 it is 684 ms. Each mutant run takes 20 ms.
    let config = ScheduleConfig {
        mutant_time_cap: Some(Duration::from_millis(400)),
        ..config(1)
    };
    let decide = |factor: f64| {
        let spawner = FakeSpawner::new(script(
            move |_| scaled_dry(factor),
            |_, run| Ok(timed_result(run, RunStatus::Survived, 20.0)),
        ));
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
        (status(&outcome, "m1"), outcome.capped.len())
    };
    assert_eq!(decide(1.5), (MutantStatus::Survived, 0));
    assert_eq!(decide(3.0), (MutantStatus::Survived, 0));
}

#[test]
fn a_kill_in_a_later_stage_is_a_kill() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| {
            if run.test_ids.contains(&t3()) {
                Ok(run_result(run, RunStatus::Killed, Some(&t3())))
            } else {
                Ok(timed_result(run, RunStatus::Survived, 10.0))
            }
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert!(outcome.capped.is_empty());
}

#[test]
fn a_kill_inside_the_cap_is_a_kill() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t2")))),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert!(outcome.capped.is_empty());
}

#[test]
fn a_mutant_inside_the_cap_runs_each_covering_test() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &capped_config()).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Survived);
    assert!(outcome.capped.is_empty());
}

#[test]
fn without_a_cap_a_wide_mutant_runs_each_covering_test() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert_eq!(runs_of(&spawner, "m1")[0].len(), 3);
}

#[test]
fn the_cheapest_mutant_runs_first_also_without_a_time_budget() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");
    let first_pass: Vec<String> = spawner
        .runs()
        .into_iter()
        .filter_map(|(_, run)| run.mutant_id)
        .take(2)
        .collect();
    assert_eq!(first_pass, ["m2", "m1"], "m2 has one fast test");
}

#[test]
fn the_default_cap_is_off_in_a_kill_matrix_run() {
    use crate::mutation::{DEFAULT_MUTANT_TIME_CAP, MutantTimeCap};
    assert_eq!(
        MutantTimeCap::Default.resolve(false),
        Some(DEFAULT_MUTANT_TIME_CAP)
    );
    assert_eq!(MutantTimeCap::Default.resolve(true), None);
    let explicit = Duration::from_secs(30);
    assert_eq!(MutantTimeCap::Limit(explicit).resolve(true), Some(explicit));
    assert_eq!(MutantTimeCap::Off.resolve(false), None);
}

#[test]
fn a_capped_timeout_lists_each_covering_test_and_retries_its_kept_tests() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(crate::mutation::result_cache::ResultCache::open(
        &dir.path().join(".fallow/mutation"),
        dir.path(),
        "vitest",
        crate::mutation::result_cache::KeyFiles::default(),
    ));
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
    ));
    let mut run_config = capped_config();
    run_config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &run_config).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert_eq!(
        runs_of(&spawner, "m1"),
        [vec![tid("t1"), tid("t2")], vec![tid("t1"), tid("t2")]],
        "the retry with a doubled timeout runs the kept tests"
    );
    assert_eq!(
        outcome.results["m1"].covering_tests,
        [tid("t1"), tid("t2"), t3()]
    );
    assert!(outcome.capped.is_empty(), "a timeout is no cap pending");
    assert!(
        !outcome.cache_keys.contains_key("m1"),
        "a timeout that left later stages unrun must not cache under the full key"
    );
    assert_eq!(cache.record(&outcome).stored, 0);
}

#[test]
fn a_runner_without_a_test_filter_keeps_whole_test_files() {
    // The runner runs whole files, and each stage holds whole files, so m1
    // runs each covering test.
    let caps = Capabilities {
        test_filter: false,
        ..VITEST_CAPS
    };
    let spawner = FakeSpawner::new(move |_, request| match request {
        Request::Init(_) => Ok(ready(caps, "5.0.4")),
        Request::DryRun { .. } => Ok(Response::DryRun(wide_dry())),
        Request::Run(run) => Ok(run_result(run, RunStatus::Survived, None)),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Noop,
        })),
        _ => Err(LinkFault::Protocol("no response".to_owned())),
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert!(outcome.capped.is_empty());
}

#[test]
fn a_capped_static_mutant_stays_out_of_the_journal_and_resumes_as_pending() {
    let static_dry = |_| DryRunResult {
        static_hits: vec!["m1".to_owned(), "m3".to_owned()],
        hits: BTreeMap::from([(tid("t1"), vec!["m2".to_owned()])]),
        ..wide_dry()
    };
    let clock = FakeClock::new();
    let clock_in_run = Arc::clone(&clock);
    let spawner = FakeSpawner::new(script(static_dry, move |_, run| {
        match run.mutant_id.as_deref() {
            Some("m2") => Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
            Some("m1") => {
                // Stop the run after m1 hits the time cap so m3 stays pending.
                clock_in_run.advance(Duration::from_secs(10));
                Ok(timed_result(run, RunStatus::Survived, 100.0))
            }
            _ => Ok(timed_result(run, RunStatus::Survived, 100.0)),
        }
    }));
    let first_journal = Arc::new(FakeJournal::default());
    let mut first_config = budgeted_config(&clock, Duration::from_secs(5));
    first_config.mutant_time_cap = Some(Duration::from_millis(100));
    first_config.journal = Some(Arc::clone(&first_journal) as Arc<dyn OutcomeJournal>);
    // The static mutants load in both test files of `wide_dry`.
    let static_plan = || {
        let mut plan = plan(&["m1", "m2", "m3"]);
        plan.test_files.push("test/b.test.ts".to_owned());
        for files in plan.file_test_files.values_mut() {
            files.push("test/b.test.ts".to_owned());
        }
        plan
    };
    let first = run_schedule(&spawner, &static_plan(), &first_config).expect("first");

    assert_eq!(status(&first, "m2"), MutantStatus::Killed);
    assert_eq!(status(&first, "m1"), MutantStatus::Pending);
    assert!(first.capped.contains_key("m1"));
    assert_eq!(status(&first, "m3"), MutantStatus::Pending);
    assert_eq!(
        first_journal.ids(),
        vec!["m2".to_owned()],
        "only the killed mutant enters the journal; a capped static mutant did not run every covering test"
    );

    let resumed_entries = first_journal
        .appended
        .lock()
        .expect("appended")
        .iter()
        .map(|(id, key, result)| (id.clone(), (key.clone(), result.clone())))
        .collect();
    let resume_journal = Arc::new(FakeJournal {
        resume: resumed_entries,
        appended: Mutex::new(Vec::new()),
    });
    let resume_spawner = FakeSpawner::new(script(static_dry, |_, run| {
        Ok(timed_result(run, RunStatus::Survived, 100.0))
    }));
    let mut resume_config = capped_config();
    resume_config.journal = Some(Arc::clone(&resume_journal) as Arc<dyn OutcomeJournal>);
    let resumed = run_schedule(&resume_spawner, &static_plan(), &resume_config).expect("resume");

    assert_eq!(status(&resumed, "m2"), MutantStatus::Killed);
    assert!(
        resumed.results["m2"]
            .flags
            .contains(MutantOutcomeFlags::RESUMED)
    );
    assert!(runs_of(&resume_spawner, "m2").is_empty());
    assert_eq!(status(&resumed, "m1"), MutantStatus::Pending);
    assert!(
        !resumed.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RESUMED)
    );
    assert!(resumed.capped.contains_key("m1"));
    assert_eq!(runs_of(&resume_spawner, "m1"), [vec![tid("t1"), tid("t2")]]);
    assert!(
        resume_journal.ids().is_empty(),
        "resuming still keeps capped static mutants out of the journal: {:?}",
        resume_journal.ids()
    );
}

#[test]
fn a_staged_timeout_retry_kill_under_kill_matrix_is_incomplete_and_uncached() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(crate::mutation::result_cache::ResultCache::open(
        &dir.path().join(".fallow/mutation"),
        dir.path(),
        "vitest",
        crate::mutation::result_cache::KeyFiles::default(),
    ));
    let journal = Arc::new(FakeJournal::default());
    let seen = Mutex::new(FxHashSet::default());
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        move |_, run| {
            let id = run.mutant_id.clone().unwrap_or_default();
            let first_run = seen.lock().unwrap().insert(id);
            if first_run {
                return Ok(run_result(run, RunStatus::Timeout, None));
            }
            // Retry kills the mutant and reports a terminal result for every
            // test in the request (`t1` fails, all other requested tests pass).
            let killer = tid("t1");
            Ok(Response::Run(RunResult {
                switch_visit: None,
                mutant_id: run.mutant_id.clone(),
                status: RunStatus::Killed,
                killed_by: Some(killer.clone()),
                duration_ms: Some(5.0),
                tests_executed: run.test_ids.len(),
                tests: run
                    .test_ids
                    .iter()
                    .map(|test_id| {
                        let failed = test_id == &killer;
                        RunTest {
                            test_id: test_id.clone(),
                            status: if failed {
                                TestStatus::Fail
                            } else {
                                TestStatus::Pass
                            },
                            failure_kind: failed.then(|| "assertion".to_owned()),
                            message: None,
                        }
                    })
                    .collect(),
                unhandled_errors: Vec::new(),
                loop_timeout: false,
                worker_mode: None,
                worker_runs: Vec::new(),
                isolated_after_pass: false,
                shared_process: false,
            }))
        },
    ));
    let mut run_config = capped_config();
    run_config.flags = run_config
        .flags
        .with(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX);
    run_config.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    run_config.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &run_config).expect("run");

    // Positive control: m2 fits inside the cap, so its retry ran every covering test.
    let m2 = &outcome.results["m2"];
    assert_eq!(m2.status(), MutantStatus::Killed);
    assert!(m2.is_matrix_complete());
    assert_eq!(
        m2.attempts
            .iter()
            .map(|attempt| attempt.kill_matrix_complete)
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert!(outcome.cache_keys.contains_key("m2"));

    // m1 timed out in stage 1 (`[t1, t2]`) before `t3` ran. Its retry only
    // ran `[t1, t2]`, so kill-matrix evidence is incomplete and must not enter
    // the journal or the result cache.
    assert_eq!(
        runs_of(&spawner, "m1"),
        [vec![tid("t1"), tid("t2")], vec![tid("t1"), tid("t2")]]
    );
    let m1 = &outcome.results["m1"];
    assert_eq!(m1.status(), MutantStatus::Killed);
    assert_eq!(m1.killing_tests(), [tid("t1")]);
    assert_eq!(m1.covering_tests, [tid("t1"), tid("t2"), t3()]);
    assert!(
        !m1.is_matrix_complete(),
        "a retry over partial stages must not mark kill_matrix_complete true"
    );
    assert_eq!(
        m1.attempts
            .iter()
            .map(|attempt| attempt.kill_matrix_complete)
            .collect::<Vec<_>>(),
        [false, false]
    );
    assert_eq!(journal.ids(), vec!["m2".to_owned()]);
    assert!(!outcome.cache_keys.contains_key("m1"));
    assert_eq!(cache.record(&outcome).stored, 1);
}

/// The kill of m1 ends its first stage, so t3 never runs. The `error` kill of m2
/// does not repeat, so the kill of m1 by a test of the same file runs again.
#[test]
fn the_serial_repeat_of_a_capped_kill_does_not_complete_its_kill_matrix() {
    let m2_runs = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        move |_, run| {
            Ok(if run.mutant_id.as_deref() == Some("m1") {
                let Response::Run(mut kill) =
                    load_resilience_tests::error_kill(run, &tid("t1"), 1.0)
                else {
                    unreachable!("error_kill gives a run result")
                };
                for test in &mut kill.tests {
                    test.failure_kind = test.failure_kind.take().map(|_| "assertion".to_owned());
                }
                Response::Run(kill)
            } else if m2_runs.fetch_add(1, Ordering::SeqCst) == 0 {
                load_resilience_tests::error_kill(run, &tid("t1"), 1_000_000.0)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ));
    let mut cfg = ScheduleConfig {
        concurrency: 2,
        ..capped_config()
    };
    cfg.flags = cfg
        .flags
        .with(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX);
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert_eq!(runs_of(&spawner, "m1").len(), 2);
    assert!(!outcome.results["m1"].is_matrix_complete());
}

/// The kill of the first stage is no evidence, because `t1` then fails with no
/// active mutant. The test of the other stage did not run, so the mutant is
/// no survivor.
#[test]
fn a_mutant_is_pending_when_the_kill_that_ended_its_stages_is_void() {
    let controls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| {
            Ok(if run.test_ids.contains(&tid("t1")) {
                error_kill(run, &tid("t1"), 5.0)
            } else {
                passing_control(run)
            })
        },
    ))
    .with_control(move |_, run| {
        let is_first = controls.fetch_add(1, Ordering::SeqCst) == 0;
        Ok(if !is_first && run.test_ids.contains(&tid("t1")) {
            error_kill(run, &tid("t1"), 5.0)
        } else {
            passing_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert_eq!(outcome.capped["m1"].tests_run, 2);
    assert!(!outcome.cache_keys.contains_key("m1"));
}

/// Each test passes, and the file then throws an error.
fn error_after_the_tests(run: &RunRequest) -> Response {
    let Response::Run(mut result) = passing_control(run) else {
        unreachable!("passing_control gives a run response")
    };
    result.status = RunStatus::Killed;
    result.unhandled_errors.push(UnhandledError {
        origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
        message: "listen EADDRNOTAVAIL".to_owned(),
        file: Some("test/a.test.ts".to_owned()),
    });
    Response::Run(result)
}

/// The file of the first stage throws an error outside its tests, also once
/// with no active mutant. The retry passes and drops no test, but the test of the other stage did not
/// run. A journal line would give `survived` to a later `--resume`.
#[test]
fn the_retry_of_a_void_kill_in_a_stage_is_not_in_the_journal() {
    let runs = AtomicUsize::new(0);
    let controls = AtomicUsize::new(0);
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..capped_config()
    };
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        move |_, run| {
            Ok(if runs.fetch_add(1, Ordering::SeqCst) == 0 {
                error_after_the_tests(run)
            } else {
                passing_control(run)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if controls.fetch_add(1, Ordering::SeqCst) == 1 {
            error_after_the_tests(run)
        } else {
            passing_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert_eq!(journal.ids(), Vec::<String>::new());
}

/// The companion does not name the test file that did not load. Each file of
/// the run can be the cause, so each of them needs a control run.
#[test]
fn a_load_error_with_no_test_file_needs_a_control_run_of_each_file() {
    let is_lost = Arc::new(AtomicBool::new(false));
    let lost_in_control = Arc::clone(&is_lost);
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..config(1)
    };
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = wide_dry();
            for ids in dry.hits.values_mut() {
                *ids = vec!["m1".into(), "m2".into()];
            }
            dry
        },
        move |_, run| {
            is_lost.fetch_or(run.mutant_id.as_deref() == Some("m2"), Ordering::SeqCst);
            Ok(load_failure(run))
        },
    ))
    .with_control(move |_, run| {
        let is_lost = lost_in_control.load(Ordering::SeqCst);
        Ok(if is_lost && run.test_ids.contains(&t3()) {
            load_failure(run)
        } else {
            passing_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::RuntimeError);
    assert!(!outcome.cache_keys.contains_key("m2"));
    assert_eq!(journal.ids(), Vec::<String>::new());
}
