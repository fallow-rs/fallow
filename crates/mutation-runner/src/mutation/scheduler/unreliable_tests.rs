//! A run that loses a resource of the host, for example its free network
//! ports, while the mutants run (issue #7302).

use fallow_output::UNRELIABLE_BASELINE_CODE;

use super::load_resilience_tests::error_kill;
use super::*;
use crate::mutation::protocol::Adopted;
use crate::mutation::scheduler::dry_store::StoredTest;

pub(super) const TESTS: usize = 8;

/// The duration of a run that is slow for each job of these tests, so its
/// `error` kill gets a control run.
const SLOW_MS: f64 = 60_000.0;

/// Eight tests in one file. Mutant `pN` is covered by test `tN` only.
pub(super) fn one_test_for_each_mutant() -> DryRunResult {
    let ids = 1..=TESTS;
    DryRunResult {
        tests: ids
            .clone()
            .map(|n| test(&format!("t{n}"), n as f64, TestStatus::Pass))
            .collect(),
        hits: ids
            .map(|n| (tid(&format!("t{n}")), vec![format!("p{n}")]))
            .collect(),
        ..standard_dry()
    }
}

/// The same tests, and each of them covers `mutants`.
pub(super) fn each_test_covers(mutants: &[&str]) -> DryRunResult {
    let mut dry = one_test_for_each_mutant();
    for ids in dry.hits.values_mut() {
        *ids = mutants.iter().map(|&id| id.to_owned()).collect();
    }
    dry
}

pub(super) fn plan_of_all() -> SchedulePlan {
    let ids: Vec<String> = (1..=TESTS).map(|n| format!("p{n}")).collect();
    plan(&ids.iter().map(String::as_str).collect::<Vec<_>>())
}

/// [`one_test_for_each_mutant`], and each test also covers `p1`. With
/// [`plan_with_p1_first`], the self-check then runs each test.
pub(super) fn each_test_also_covers_p1() -> DryRunResult {
    let mut dry = one_test_for_each_mutant();
    for ids in dry.hits.values_mut() {
        ids.push("p1".into());
        ids.dedup();
    }
    dry
}

pub(super) fn plan_with_p1_first() -> SchedulePlan {
    let mut plan = plan_of_all();
    plan.mutants[0].in_diff = true;
    plan
}

fn all_tests() -> Vec<String> {
    (1..=TESTS).map(|n| tid(&format!("t{n}"))).collect()
}

/// Fails each test of `run` with the error of a server that got no port.
pub(super) fn all_fail(run: &RunRequest) -> Response {
    let Response::Run(mut result) = error_kill(run, &run.test_ids[0], SLOW_MS) else {
        unreachable!("error_kill gives a run result")
    };
    for test in &mut result.tests {
        test.status = TestStatus::Fail;
        test.failure_kind = Some("error".to_owned());
        test.message = Some("TypeError: Cannot read properties of null (reading 'port')".into());
    }
    Response::Run(result)
}

/// Fails the first `count` tests of `run`, and passes the others.
fn first_tests_fail(run: &RunRequest, count: usize) -> Response {
    let Response::Run(mut result) = all_fail(run) else {
        unreachable!("all_fail gives a run result")
    };
    for test in result.tests.iter_mut().skip(count) {
        test.status = TestStatus::Pass;
        test.failure_kind = None;
        test.message = None;
    }
    Response::Run(result)
}

/// The dry run of a restarted companion: only `t1` passes.
fn only_the_first_test_passes(mut dry: DryRunResult) -> DryRunResult {
    for test in &mut dry.tests[1..] {
        test.status = TestStatus::Fail;
    }
    dry
}

/// The first control run is the self-check. It passes each test, so each of
/// these tests can pass a second time. Each later control run fails `t1` to
/// `t<count>`.
pub(super) fn control_fails_after_the_self_check(
    count: usize,
) -> impl Fn(usize, &RunRequest) -> Result<Response, LinkFault> + Send + Sync + 'static {
    let calls = AtomicUsize::new(0);
    move |_, run| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(default_control(run));
        }
        let failed = &all_tests()[..count];
        let lost = run.test_ids.iter().filter(|test| failed.contains(test));
        Ok(first_tests_fail(run, lost.count()))
    }
}

/// A slow run in which the last test throws. Its control run has each test.
fn last_test_throws(run: &RunRequest) -> Response {
    error_kill(run, run.test_ids.last().expect("a test"), SLOW_MS)
}

pub(super) fn unreliable_message(outcome: &ScheduleOutcome) -> Option<&str> {
    let mut messages = outcome
        .findings
        .iter()
        .filter(|finding| finding.code == UNRELIABLE_BASELINE_CODE)
        .map(|finding| finding.message.as_str());
    let message = messages.next();
    assert_eq!(messages.next(), None, "one finding for the run");
    message
}

#[test]
fn a_mutant_that_loses_its_tests_in_an_unreliable_run_is_no_missing_coverage() {
    let spawner = FakeSpawner::new(script(
        |_| each_test_also_covers_p1(),
        |_, run| {
            Ok(match run.mutant_id.as_deref() {
                Some("p1") => run_result(run, RunStatus::Killed, Some(&run.test_ids[0])),
                _ => all_fail(run),
            })
        },
    ))
    .with_control(control_fails_after_the_self_check(TESTS));
    let outcome = run_schedule(&spawner, &plan_with_p1_first(), &config(1)).expect("run");

    assert_eq!(status(&outcome, "p1"), MutantStatus::Killed);
    for n in 2..=TESTS {
        let id = format!("p{n}");
        assert_eq!(status(&outcome, &id), MutantStatus::RuntimeError, "{id}");
        assert_eq!(
            outcome.results[&id].covering_tests,
            [tid(&format!("t{n}"))],
            "{id}"
        );
    }
    let message = unreliable_message(&outcome).expect("a finding");
    assert!(
        message.contains("7 mutants have only a kill that no control run proves"),
        "{message}"
    );
    assert!(message.contains("reading 'port'"), "{message}");
}

/// Each test needs `t1`, so it fails alone and passes after the earlier tests
/// of its file. That does not contradict the dry run.
#[test]
fn tests_that_depend_on_the_test_order_do_not_make_a_run_unreliable() {
    let answer = |run: &RunRequest| {
        if run.test_ids.contains(&tid("t1")) {
            default_control(run)
        } else {
            all_fail(run)
        }
    };
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        move |_, run| Ok(answer(run)),
    ))
    .with_control(move |_, run| Ok(answer(run)));
    let outcome = run_schedule(&spawner, &plan_of_all(), &config(1)).expect("run");

    assert_eq!(unreliable_message(&outcome), None);
    for n in 1..=TESTS {
        let id = format!("p{n}");
        assert_eq!(status(&outcome, &id), MutantStatus::Survived, "{id}");
    }
}

/// Each test creates a file and fails when the file exists. Each run of such a
/// project gives the same result, so the failures are baseline failures only.
#[test]
fn tests_that_never_pass_a_second_time_do_not_make_a_run_unreliable() {
    let spawner = FakeSpawner::new(script(
        |_| each_test_covers(&["m1"]),
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&run.test_ids[0]))),
    ))
    .with_control(|_, run| Ok(first_tests_fail(run, TESTS - 1)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert_eq!(unreliable_message(&outcome), None);
    assert_eq!(outcome.baseline_failures.len(), TESTS - 1);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
}

/// The self-check removes its failed tests `t1` and `t2` from the facts of the
/// dry run. When the other tests make the run unreliable, the mutants still
/// lost these two tests, also the edits that run without a switch.
#[test]
fn an_unreliable_run_also_lost_the_tests_that_fail_in_the_self_check() {
    let spawner = FakeSpawner::new(script(
        |_| each_test_covers(&["m1", "m2", "m3"]),
        |_, run| {
            Ok(match run.mutant_id.as_deref() {
                Some("m1" | "m2" | "m3") => last_test_throws(run),
                _ => run_result(run, RunStatus::Survived, None),
            })
        },
    ))
    .with_control({
        let calls = AtomicUsize::new(0);
        move |_, run| {
            Ok(match calls.fetch_add(1, Ordering::SeqCst) {
                0 => first_tests_fail(run, 2),
                1 => all_fail(run),
                _ => default_control(run),
            })
        }
    });
    let mut plan = plan(&["m1", "m2", "m3"]);
    plan.unreached = plan.mutants.split_off(2);
    plan.pending = plan.mutants.split_off(1);
    plan.overlays.push(ScheduledOverlay {
        index: 0,
        key: "edit".into(),
        mutant_id: "edit".into(),
        file: "src/a.ts".into(),
        patch_sha256: "0".repeat(64),
        source: Arc::from("a"),
        region: (0, 1),
        replacement: "b".into(),
        cacheable: true,
    });
    let dir = tempfile::tempdir().expect("dir");
    let mut config = config(1);
    config.init.run_dir = dir.path().to_string_lossy().into_owned();
    let outcome = run_schedule(&spawner, &plan, &config).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
    assert_eq!(outcome.results["m1"].covering_tests, all_tests());
    assert!(
        !outcome.results.contains_key("m2"),
        "a mutant past the limit stays pending: {:?}",
        outcome.results["m2"]
    );
    assert_eq!(
        status(&outcome, "m3"),
        MutantStatus::RuntimeError,
        "the static map does not reach this mutant, and the dry run does"
    );
    let edit = &outcome.overlay_results["edit"];
    assert_eq!(edit.status(), MutantStatus::RuntimeError);
    assert_eq!(edit.covering_tests, all_tests());
}

#[test]
fn tests_that_fail_in_the_control_run_of_an_adopting_companion_make_a_run_unreliable() {
    let spawner = FakeSpawner::new(|index, request| {
        Ok(match request {
            Request::Init(_) => ready(adopt_tests::ADOPT_CAPS, "5.0.4"),
            Request::DryRun { .. } => {
                let mut dry = each_test_covers(&["m1"]);
                for test in &mut dry.tests {
                    test.index = Some(serde_json::json!({ "task": test.test_id }));
                }
                Response::DryRun(dry)
            }
            Request::Adopt(adopt) => Response::Adopted(Adopted {
                tests: adopt.tests.len(),
            }),
            Request::Run(run) if index == 0 => passing_control(run),
            Request::Run(run) => all_fail(run),
            other => unreachable!("{other:?}"),
        })
    })
    .with_control(control_fails_after_the_self_check(TESTS));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
}

#[test]
fn a_mutant_that_loses_target_tests_is_not_a_mutant_that_no_target_kills() {
    let cfg = ScheduleConfig {
        targets: vec!["test/a.test.ts".into()],
        ..config(1)
    };
    let spawner = FakeSpawner::new(script(
        |_| each_test_covers(&["m1", "m2"]),
        |_, run| {
            Ok(match run.test_ids.len() {
                TESTS => all_fail(run),
                _ => passing_control(run),
            })
        },
    ))
    .with_control({
        let calls = AtomicUsize::new(0);
        move |_, run| {
            Ok(if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                default_control(run)
            } else {
                first_tests_fail(run, 6)
            })
        }
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    for id in ["m1", "m2"] {
        assert_eq!(status(&outcome, id), MutantStatus::RuntimeError, "{id}");
    }
}

/// The first run proves each survivor: each covering test passed with the
/// mutant active. A retry that loses tests does not change that.
#[test]
fn a_survivor_of_a_complete_run_stays_a_survivor_when_its_retry_loses_tests() {
    for retry in [RunStatus::Survived, RunStatus::Timeout] {
        let spawner = FakeSpawner::new(script(
            |companion| {
                let dry = each_test_covers(&["m1"]);
                if companion == 0 {
                    dry
                } else {
                    only_the_first_test_passes(dry)
                }
            },
            move |companion, run| {
                let status = if companion == 0 {
                    RunStatus::Survived
                } else {
                    retry
                };
                Ok(run_result(run, status, None))
            },
        ));
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

        assert!(unreliable_message(&outcome).is_some(), "{retry:?}");
        assert_eq!(status(&outcome, "m1"), MutantStatus::Survived, "{retry:?}");
    }
}

/// The first run has only one of the covering tests. Its retry has each of
/// them, but it times out, so no run proves the survivor.
#[test]
fn a_timed_out_retry_does_not_prove_a_survivor_that_lost_tests() {
    use crate::mutation::result_cache::{KeyFiles, ResultCache};
    let dir = tempfile::tempdir().expect("a directory");
    let cache = Arc::new(ResultCache::open(
        &dir.path().join("cache"),
        dir.path(),
        "vitest",
        KeyFiles::default(),
    ));
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        cache: Some(Arc::clone(&cache) as Arc<dyn ResultLookup>),
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..config(1)
    };
    let spawner = FakeSpawner::new(|companion, request| {
        Ok(match request {
            Request::Init(_) => ready(
                Capabilities {
                    fresh_modules_per_run: false,
                    ..VITEST_CAPS
                },
                "5.0.4",
            ),
            Request::DryRun { .. } => {
                let mut dry = each_test_covers(&[]);
                dry.static_hits = vec!["m1".into()];
                Response::DryRun(if companion == 1 {
                    only_the_first_test_passes(dry)
                } else {
                    dry
                })
            }
            Request::Reload => Response::Reloaded(Reloaded {
                method: ReloadMethod::RestartRequired,
            }),
            Request::Run(run) if companion == 1 => passing_control(run),
            Request::Run(run) => run_result(run, RunStatus::Timeout, None),
            other => unreachable!("{other:?}"),
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    assert_eq!(spawner.runs()[0].1.test_ids, [tid("t1")]);
    assert_eq!(spawner.runs()[1].1.test_ids, all_tests());
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
    assert_eq!(cache.record(&outcome).stored, 0);
    assert_eq!(journal.ids(), Vec::<String>::new());
}

#[test]
fn five_tests_that_contradict_the_dry_run_make_a_run_unreliable() {
    for (failed, is_unreliable) in [(4, false), (5, true)] {
        let spawner = FakeSpawner::new(script(
            |_| each_test_covers(&["m1"]),
            |_, run| Ok(last_test_throws(run)),
        ))
        .with_control(control_fails_after_the_self_check(failed));
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

        assert_eq!(
            unreliable_message(&outcome).is_some(),
            is_unreliable,
            "{failed}"
        );
    }
}

/// Each case fails 5 or more tests with no active mutant, but no test fails
/// after the same tests as in the dry run.
#[test]
fn tests_that_run_after_other_tests_than_in_the_dry_run_do_not_contradict_it() {
    let first_test_did_not_run = FakeSpawner::new(script(
        |_| each_test_covers(&["m1"]),
        |_, run| Ok(passing_control(run)),
    ))
    .with_control(|_, run| {
        let Response::Run(mut result) = all_fail(run) else {
            unreachable!("all_fail gives a run result")
        };
        result.tests.remove(0);
        result.tests_executed = result.tests.len();
        Ok(Response::Run(result))
    });
    let other_order = FakeSpawner::new(script(
        |companion| {
            let mut dry = each_test_covers(&["m1"]);
            if companion > 0 {
                dry.tests.rotate_left(1);
                for test in &mut dry.tests[..TESTS - 1] {
                    test.status = TestStatus::Fail;
                }
            }
            dry
        },
        |_, run| Ok(passing_control(run)),
    ));
    let duplicate_ids = FakeSpawner::new(script(
        |companion| {
            let mut dry = each_test_covers(&["m1"]);
            dry.duplicate_test_ids = all_tests();
            if companion > 0 {
                dry = only_the_first_test_passes(dry);
            }
            dry
        },
        |_, run| Ok(passing_control(run)),
    ));
    for (name, spawner) in [
        ("a test did not run", first_test_did_not_run),
        ("another order", other_order),
        ("duplicate test ids", duplicate_ids),
    ] {
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

        assert!(outcome.baseline_failures.len() >= 5, "{name}");
        assert_eq!(unreliable_message(&outcome), None, "{name}");
    }
}

/// The check of a timeout does not remove its failed tests from later runs.
/// The report is `partial` only when these tests are baseline failures.
#[test]
fn tests_that_fail_in_the_check_of_a_timeout_make_a_run_unreliable() {
    let spawner = FakeSpawner::new(script(
        |_| each_test_also_covers_p1(),
        |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
    ))
    .with_control(|_, run| {
        Ok(if run.bail {
            all_fail(run)
        } else {
            default_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan_with_p1_first(), &config(1)).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    assert_eq!(outcome.baseline_failures.len(), TESTS);
}

/// `m2` has the target `t8` among its lost covering tests. No target covers
/// `m1`, so the loss does not change its result.
#[test]
fn a_mutant_that_no_target_covers_stays_pruned_in_an_unreliable_run() {
    let mut cfg = ScheduleConfig {
        targets: vec![tid("t8")],
        ..config(1)
    };
    cfg.flags = cfg.flags.with(ScheduleConfigFlags::TARGET_FULL);
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = each_test_covers(&["m1", "m2"]);
            dry.hits.insert(tid("t8"), vec!["m2".into()]);
            dry
        },
        |_, run| {
            Ok(if run.test_ids == [tid("t8")] {
                passing_control(run)
            } else {
                last_test_throws(run)
            })
        },
    ))
    .with_control(control_fails_after_the_self_check(TESTS));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    assert_eq!(status(&outcome, "m1"), MutantStatus::Pruned);
    assert_eq!(status(&outcome, "m2"), MutantStatus::RuntimeError);
}

/// With a stored dry run, the self-check starts a new companion, and the dry
/// run of that companion is the first real run of the tests. No test passes in
/// this run, so nothing shows that a test can pass a second time.
#[test]
fn tests_that_fail_only_after_a_stored_dry_run_do_not_make_a_run_unreliable() {
    #[derive(Debug)]
    struct Stored;
    impl DryRunLookup for Stored {
        fn key(&self, _: &Ready, file: &str) -> String {
            file.into()
        }
        fn get(&self, _: &str, _: &str) -> Option<StoredDryRun> {
            let dry = each_test_covers(&["m1"]);
            let tests = dry.tests.into_iter().map(|test| StoredTest {
                test_id: test.test_id,
                duration_ms: test.duration_ms,
                status: test.status,
                index: None,
            });
            Some(StoredDryRun {
                tests: tests.collect(),
                hits: dry.hits,
                loaded_paths: vec!["src/a.ts".into()],
                ..StoredDryRun::default()
            })
        }
    }
    let spawner = FakeSpawner::new(script(
        |_| only_the_first_test_passes(each_test_covers(&["m1"])),
        |_, run| Ok(passing_control(run)),
    ));
    let mut plan = plan(&["m1"]);
    plan.test_files.truncate(1);
    let cfg = ScheduleConfig {
        targets: vec!["test/a.test.ts".into()],
        dry_runs: Some(Arc::new(Stored)),
        ..config(1)
    };
    let outcome = run_schedule(&spawner, &plan, &cfg).expect("run");

    assert_eq!(outcome.dry_run_reused, 1);
    assert_eq!(unreliable_message(&outcome), None);
    assert_eq!(outcome.baseline_failures.len(), TESTS - 1);
}

/// The kill of `p1` by `t2` is late. The first control run passes each test, and
/// the control run of the serial repeat loses five of them.
#[test]
fn control_failures_of_the_serial_repeat_count_for_an_unreliable_run() {
    let p1_runs = Arc::new(AtomicUsize::new(0));
    let runs_so_far = Arc::clone(&p1_runs);
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        move |_, run| {
            let late = run.mutant_id.as_deref() == Some("p1")
                && p1_runs.fetch_add(1, Ordering::SeqCst) > 0;
            Ok(if late {
                run_result(run, RunStatus::Killed, Some(&tid("t2")))
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if runs_so_far.load(Ordering::SeqCst) < 3 {
            default_control(run)
        } else {
            first_tests_fail(run, 5)
        })
    });
    let outcome = run_schedule(&spawner, &plan_of_all(), &config(2)).expect("run");
    assert!(unreliable_message(&outcome).is_some());
}
