//! The proof of `error` kills on a host with no sign of load (issue #7324).

use std::sync::atomic::AtomicBool;

use super::load_resilience_tests::error_kill;
use super::unreliable_tests::{
    TESTS, all_fail, control_fails_after_the_self_check, each_test_also_covers_p1,
    each_test_covers, one_test_for_each_mutant, plan_of_all, plan_with_p1_first,
    unreliable_message,
};
use super::*;
use crate::mutation::protocol::ErrorOrigin;
use crate::mutation::scheduler::error_proof::{AttemptKills, ErrorKills, Killer, Proof};
use crate::mutation::scheduler::{MutantOutcomeFlags, ScheduledOverlay};

/// [`all_fail`] in a fast run, which is no sign of host load.
fn fast_errors(run: &RunRequest) -> Response {
    let Response::Run(result) = all_fail(run) else {
        unreachable!("all_fail gives a run result")
    };
    Response::Run(RunResult {
        duration_ms: Some(5.0),
        ..result
    })
}

/// [`fast_errors`], and each test of `passing` passes. The first test that
/// fails is the killer.
fn errors_except(run: &RunRequest, passing: &[&str]) -> Response {
    let Response::Run(mut result) = fast_errors(run) else {
        unreachable!("fast_errors gives a run result")
    };
    for test in &mut result.tests {
        if passing.iter().any(|name| test.test_id == tid(name)) {
            test.status = TestStatus::Pass;
            test.failure_kind = None;
            test.message = None;
        }
    }
    result.killed_by = result
        .tests
        .iter()
        .find(|test| test.status == TestStatus::Fail)
        .map(|test| test.test_id.clone());
    Response::Run(result)
}

/// A plan of `ids` that knows each mutant of [`plan_of_all`].
fn plan_of(ids: &[&str]) -> SchedulePlan {
    SchedulePlan {
        known_ids: plan_of_all().known_ids,
        ..plan(ids)
    }
}

/// The control runs of the whole test file.
fn proofs(spawner: &FakeSpawner) -> usize {
    let whole = |run: &RunRequest| run.test_ids.len() == TESTS;
    spawner
        .controls()
        .iter()
        .filter(|(_, run)| whole(run))
        .count()
}

fn journaled(journal: &Arc<FakeJournal>) -> ScheduleConfig {
    ScheduleConfig {
        journal: Some(Arc::clone(journal) as Arc<dyn OutcomeJournal>),
        ..config(1)
    }
}

/// The kills come after the last sample, so only the control run at the end
/// of the phase sees that the tests fail with no active mutant.
#[test]
fn kills_by_an_error_are_no_kills_when_their_tests_fail_at_the_end_of_the_run() {
    let journal = Arc::new(FakeJournal::default());
    let during = Mutex::new(Vec::new());
    let spawner = FakeSpawner::new(script(
        |_| each_test_also_covers_p1(),
        |_, run| Ok(fast_errors(run)),
    ))
    .with_control(control_fails_after_the_self_check(TESTS));
    let outcome = run_schedule_with_progress(
        &spawner,
        &plan_with_p1_first(),
        &journaled(&journal),
        &|event| {
            if let MutationProgress::Mutants { done: TESTS, .. } = event {
                during.lock().expect("ids").extend(journal.ids());
            }
        },
    )
    .expect("run");

    assert!(unreliable_message(&outcome).is_some());
    assert!(
        outcome.findings.iter().all(|it| it.mutant_id.is_none()),
        "an unreliable run has one finding for all its kills"
    );
    for n in 1..=TESTS {
        let id = format!("p{n}");
        assert_eq!(status(&outcome, &id), MutantStatus::RuntimeError, "{id}");
    }
    assert!(outcome.cache_keys.is_empty());
    assert_eq!(
        during.into_inner().expect("ids"),
        Vec::<String>::new(),
        "a crash must not leave a kill that a later control run can disprove"
    );
    assert_eq!(journal.ids(), Vec::<String>::new());
}

#[test]
fn one_passing_control_run_proves_the_open_kills_of_a_test_file() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        |_, run| Ok(fast_errors(run)),
    ));
    let outcome = run_schedule(&spawner, &plan_of_all(), &journaled(&journal)).expect("run");

    assert_eq!(proofs(&spawner), 1);
    assert_eq!(spawner.runs().len(), TESTS, "no mutant runs again");
    for n in 1..=TESTS {
        assert_eq!(status(&outcome, &format!("p{n}")), MutantStatus::Killed);
    }
    assert_eq!(journal.ids().len(), TESTS);
    assert_eq!(outcome.cache_keys.len(), TESTS);
}

/// The host loses its ports for some time and gets them back before the end.
/// Kills of that time must not get their proof from the last control run.
#[test]
fn a_control_run_between_the_mutant_runs_finds_a_loss_that_ends_before_the_run() {
    let clock = FakeClock::new();
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        clock: Arc::clone(&clock) as Arc<dyn Clock>,
        ..journaled(&journal)
    };
    let lost = Arc::new(AtomicBool::new(false));
    let lost_in_control = Arc::clone(&lost);
    // Each mutant runs the whole test file, so only a sample checks its kill.
    let plan = plan_of_all();
    let ids: Vec<String> = plan
        .mutants
        .iter()
        .map(|mutant| mutant.id.clone())
        .collect();
    let spawner = FakeSpawner::new(script(
        move |_| each_test_covers(&ids.iter().map(String::as_str).collect::<Vec<_>>()),
        move |_, run| {
            // `p1` ends long before the loss. `p2` to `p7` run during it.
            let id = run.mutant_id.as_deref();
            let seconds = match id {
                Some("p1") => 0,
                Some("p2") => 100,
                Some("p8") => 30,
                _ => 11,
            };
            clock.advance(Duration::from_secs(seconds));
            lost.store(!matches!(id, Some("p1" | "p8")), Ordering::SeqCst);
            Ok(match id {
                Some("p1") => fast_errors(run),
                Some("p8") => run_result(run, RunStatus::Killed, Some(&tid("t8"))),
                _ => errors_except(run, &["t1"]),
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if lost_in_control.load(Ordering::SeqCst) {
            errors_except(run, &["t1"])
        } else {
            default_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan, &cfg).expect("run");

    for n in 2..TESTS {
        let id = format!("p{n}");
        assert_ne!(status(&outcome, &id), MutantStatus::Killed, "{id}");
    }
    assert!(unreliable_message(&outcome).is_some());
    assert_eq!(status(&outcome, "p1"), MutantStatus::Killed);
}

/// A control run can pass by chance while the host has almost no ports. In an
/// unreliable run, it is no proof for a kill near a control run that failed.
#[test]
fn a_proof_near_a_contradiction_of_an_unreliable_run_does_not_count() {
    for (seconds_before_the_loss, expected) in [
        (30, MutantStatus::RuntimeError),
        (100, MutantStatus::Killed),
    ] {
        let clock = FakeClock::new();
        let journal = Arc::new(FakeJournal::default());
        let cfg = ScheduleConfig {
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
            ..journaled(&journal)
        };
        let lost = Arc::new(AtomicBool::new(false));
        let lost_in_control = Arc::clone(&lost);
        let spawner = FakeSpawner::new(script(
            |_| each_test_also_covers_p1(),
            move |_, run| {
                let seconds = match run.mutant_id.as_deref() {
                    Some("p2") => 11,
                    Some("p3") => {
                        lost.store(true, Ordering::SeqCst);
                        seconds_before_the_loss
                    }
                    _ => 0,
                };
                clock.advance(Duration::from_secs(seconds));
                Ok(fast_errors(run))
            },
        ))
        .with_control(move |_, run| {
            Ok(if lost_in_control.load(Ordering::SeqCst) {
                fast_errors(run)
            } else {
                default_control(run)
            })
        });
        let outcome = run_schedule(&spawner, &plan_with_p1_first(), &cfg).expect("run");

        assert!(unreliable_message(&outcome).is_some());
        assert_eq!(status(&outcome, "p1"), expected);
        assert_eq!(status(&outcome, "p3"), MutantStatus::RuntimeError);
        let kept: &[&str] = match expected {
            MutantStatus::Killed => &["p1", "p2"],
            _ => &[],
        };
        assert_eq!(journal.ids(), kept, "a wrong kill leaves the journal");
        assert_eq!(outcome.cache_keys.len(), kept.len());
    }
}

/// One flaky test is no unreliable run. Its kills are still no evidence, so
/// their mutants run again without it.
#[test]
fn the_kill_of_a_test_that_fails_without_the_mutant_is_void() {
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = one_test_for_each_mutant();
            dry.hits.insert(tid("t3"), vec!["p1".into(), "p3".into()]);
            dry
        },
        |_, run| {
            Ok(
                if run.test_ids.contains(&tid("t2")) || run.test_ids.contains(&tid("t1")) {
                    errors_except(run, &["t3"])
                } else {
                    passing_control(run)
                },
            )
        },
    ))
    .with_control({
        let calls = AtomicUsize::new(0);
        move |_, run| {
            Ok(match calls.fetch_add(1, Ordering::SeqCst) {
                0 => default_control(run),
                _ => errors_except(run, &["t2", "t3"]),
            })
        }
    });
    let outcome = run_schedule(&spawner, &plan_of(&["p1", "p2"]), &config(1)).expect("run");

    assert_eq!(unreliable_message(&outcome), None);
    assert_eq!(status(&outcome, "p2"), MutantStatus::Killed);
    assert_eq!(status(&outcome, "p1"), MutantStatus::Survived);
    let attempts: Vec<_> = outcome.results["p1"]
        .attempts
        .iter()
        .map(|attempt| attempt.status)
        .collect();
    assert_eq!(attempts, [MutantStatus::Killed, MutantStatus::Survived]);
    assert!(!outcome.cache_keys.contains_key("p1"), "`t1` did not run");
    assert_eq!(outcome.baseline_failures[0].test_id, Some(tid("t1")));
}

/// After the time budget, no control run can prove a kill. The mutant stays
/// `killed`, and a later run does it again.
#[test]
fn a_kill_with_no_control_run_is_not_stored() {
    let clock = FakeClock::new();
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        journal: Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>),
        ..budgeted_config(&clock, Duration::from_secs(60))
    };
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        move |_, run| {
            clock.advance(Duration::from_secs(61));
            Ok(fast_errors(run))
        },
    ));
    let outcome = run_schedule(&spawner, &plan_of(&["p1"]), &cfg).expect("run");

    assert_eq!(spawner.controls().len(), 1, "the self-check");
    assert_eq!(status(&outcome, "p1"), MutantStatus::Killed);
    assert_eq!(outcome.unretried, ["p1"]);
    assert_eq!(journal.ids(), Vec::<String>::new());
}

#[test]
fn a_kill_matrix_keeps_only_the_proven_killers() {
    let cfg = ScheduleConfig {
        flags: ScheduleConfigFlags::KILL_MATRIX,
        ..config(1)
    };
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = each_test_also_covers_p1();
            dry.hits.insert(tid("t2"), vec!["p1".into()]);
            dry
        },
        |_, run| {
            let Response::Run(mut result) = fast_errors(run) else {
                unreachable!("fast_errors gives a run result")
            };
            for test in &mut result.tests {
                if test.test_id == tid("t2") {
                    test.failure_kind = Some("assertion".to_owned());
                }
            }
            Ok(Response::Run(result))
        },
    ))
    .with_control({
        let calls = AtomicUsize::new(0);
        move |_, run| {
            Ok(match calls.fetch_add(1, Ordering::SeqCst) {
                0 => default_control(run),
                _ => errors_except(run, &["t2"]),
            })
        }
    });
    let outcome = run_schedule(&spawner, &plan_with_p1_first(), &cfg).expect("run");

    assert!(unreliable_message(&outcome).is_some());
    let result = &outcome.results["p1"];
    assert_eq!(result.status, MutantStatus::Killed, "`t2` detects it");
    assert_eq!(result.killed_by, Some(tid("t2")));
    assert_eq!(result.killing_tests, [tid("t2")]);
    for id in ["p1", "p3"] {
        assert!(
            !outcome.results[id]
                .flags
                .contains(MutantOutcomeFlags::KILL_MATRIX_COMPLETE),
            "{id}"
        );
    }
    assert_eq!(status(&outcome, "p3"), MutantStatus::RuntimeError);
}

/// The kills of an edit follow the same rule. The dry run with no edit of the
/// test file is their control run. The edit fails `t1` and `t2`.
#[test]
fn the_error_kill_of_an_edit_needs_its_test_to_pass_with_no_edit() {
    // A run with no mutant dry-runs the test file only for the edit.
    for mutants in [&["m1"][..], &[]] {
        // The count of the tests that fail with no edit after the baseline.
        for (failing, killer) in [(0, Some("t1")), (1, Some("t2")), (2, None), (TESTS, None)] {
            let label = format!("{mutants:?} {failing}");
            let (outcome, journal) = run_edit(mutants, failing, false);

            let edit = &outcome.overlay_results["edit"];
            assert_eq!(edit.killed_by, killer.map(tid), "{label}");
            let expected = killer.map_or(MutantStatus::RuntimeError, |_| MutantStatus::Killed);
            assert_eq!(edit.status, expected, "{label}");
            assert_eq!(edit.cache_key.is_some(), killer.is_some(), "{label}");
            assert_eq!(journal.ids().len(), usize::from(failing == 0), "{label}");
            // Each dry run has its own process, so no test passes a second time
            // in one process.
            assert_eq!(unreliable_message(&outcome), None, "{label}");
            assert_eq!(
                outcome
                    .findings
                    .iter()
                    .any(|finding| finding.mutant_id.as_deref() == Some("edit")),
                killer.is_none(),
                "{label}"
            );
        }
    }
}

/// The dry run numbers tests with one title in report order, so such an id can
/// name another test in the control run.
#[test]
fn a_duplicate_test_id_does_not_prove_the_kill_of_an_edit() {
    let (outcome, journal) = run_edit(&["m1"], 0, true);

    let edit = &outcome.overlay_results["edit"];
    assert_eq!(edit.status, MutantStatus::Killed);
    assert_eq!(edit.cache_key, None);
    assert_eq!(journal.ids(), Vec::<String>::new());
}

/// Runs one edit that fails `t1` and `t2`. After the baseline, the first
/// `failing` tests also fail with no edit. With `duplicate`, a later dry run
/// gives the ids of `t1` and `t2` to more than one test.
fn run_edit(
    mutants: &[&str],
    failing: usize,
    duplicate: bool,
) -> (ScheduleOutcome, Arc<FakeJournal>) {
    let dir = tempfile::tempdir().expect("a directory");
    let journal = Arc::new(FakeJournal::default());
    let mut cfg = journaled(&journal);
    cfg.init.run_dir = dir.path().to_string_lossy().into_owned();
    let mut plan = plan(mutants);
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
    let edits = Mutex::new(FxHashMap::default());
    let baselines = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(move |companion, request| {
        Ok(match request {
            Request::Init(init) => {
                let is_edited = !init.path_map.is_empty();
                edits.lock().expect("edits").insert(companion, is_edited);
                ready(VITEST_CAPS, "5.0.4")
            }
            Request::DryRun { .. } => {
                let mut dry = each_test_covers(&[]);
                let failed = if edits.lock().expect("edits")[&companion] {
                    2
                } else if baselines.fetch_add(1, Ordering::SeqCst) == 0 {
                    0
                } else {
                    if duplicate {
                        dry.duplicate_test_ids.extend([tid("t1"), tid("t2")]);
                    }
                    failing
                };
                for test in &mut dry.tests[..failed] {
                    test.status = TestStatus::Fail;
                    test.failure_kind = Some("error".into());
                }
                Response::DryRun(dry)
            }
            other => unreachable!("{other:?}"),
        })
    });
    let outcome = run_schedule(&spawner, &plan, &cfg).expect("run");
    (outcome, journal)
}

/// A run whose tests pass and whose test file then throws outside a test.
fn throws_after_the_tests(run: &RunRequest) -> Response {
    let Response::Run(result) = passing_control(run) else {
        unreachable!("passing_control gives a run result")
    };
    Response::Run(RunResult {
        status: RunStatus::Killed,
        unhandled_errors: vec![UnhandledError {
            origin: Some(ErrorOrigin::Unhandled),
            file: Some("test/a.test.ts".into()),
            message: "no free port".into(),
        }],
        ..result
    })
}

#[test]
fn an_error_outside_the_tests_that_repeats_without_the_mutant_is_no_kill() {
    let controls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(throws_after_the_tests(run)),
    ))
    .with_control(move |_, run| {
        Ok(if controls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            throws_after_the_tests(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
}

/// `t2` needs the state that `t1` sets before `t1` fails. A second control run
/// without `t1` would lose this state and drop `t2`.
#[test]
fn a_killer_that_passes_after_a_failed_test_is_proven() {
    let controls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| {
            Ok(if run.test_ids.contains(&tid("t2")) {
                error_kill(run, &tid("t2"), 5.0)
            } else {
                passing_control(run)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if controls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else if run.test_ids.contains(&tid("t1")) {
            error_kill(run, &tid("t1"), 5.0)
        } else {
            error_kill(run, &tid("t2"), 5.0)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
}

/// The first control run is the confirmation of the first kill, the second is
/// the check of the kills. The check gives no result, so both mutants run
/// again and `m1` survives. The check of the second kill of `m2` passes. It
/// also covers the first kill of `m1`, which is no longer the result.
#[test]
fn a_kill_that_does_not_repeat_is_not_in_the_journal() {
    let m1_runs = AtomicUsize::new(0);
    let checks = AtomicUsize::new(0);
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            let survives = run.mutant_id.as_deref() == Some("m1")
                && m1_runs.fetch_add(1, Ordering::SeqCst) > 0;
            Ok(if survives {
                passing_control(run)
            } else {
                error_kill(run, &tid("t1"), 5.0)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if checks.fetch_add(1, Ordering::SeqCst) == 1 {
            run_result(run, RunStatus::HostFailure, None)
        } else {
            passing_control(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &journaled(&journal)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(journal.ids(), ["m2"]);
}

/// The control run gives no result for the error of `t1`. The assertion
/// failure of `t3` still detects the mutant, so it does not run again.
#[test]
fn a_kill_matrix_with_an_assertion_failure_needs_no_proof_of_its_errors() {
    let controls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| each_test_covers(&["m1"]),
        |_, run| {
            let Response::Run(mut result) = error_kill(run, &tid("t1"), 5.0) else {
                unreachable!("error_kill gives a run result")
            };
            for test in &mut result.tests {
                if test.test_id == tid("t3") {
                    test.status = TestStatus::Fail;
                    test.failure_kind = Some("assertion".into());
                }
            }
            Ok(Response::Run(result))
        },
    ))
    .with_control(move |_, run| {
        Ok(if controls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            run_result(run, RunStatus::HostFailure, None)
        })
    });
    let cfg = ScheduleConfig {
        flags: ScheduleConfigFlags::KILL_MATRIX,
        ..config(1)
    };
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &cfg).expect("run");

    let mutant = &outcome.results["m1"];
    assert_eq!(mutant.status, MutantStatus::Killed);
    assert_eq!(mutant.killing_tests, [tid("t3")]);
    assert!(
        !mutant
            .flags
            .contains(MutantOutcomeFlags::KILL_MATRIX_COMPLETE)
    );
    assert_eq!(spawner.runs().len(), 1);
}

/// The time for the control runs has only the tests up to the killer. The slow
/// test after it does not run, so it must not keep `m2` from its run.
#[test]
fn the_reserve_of_a_control_run_leaves_out_the_tests_after_the_killer() {
    let clock = FakeClock::new();
    let dry_clock = Arc::clone(&clock);
    let spawner = FakeSpawner::new(script(
        move |_| {
            dry_clock.advance(Duration::from_secs(50));
            let mut dry = standard_dry();
            dry.tests.push(test("slow", 50_000.0, TestStatus::Pass));
            dry.hits.remove(&tid("t2"));
            dry
        },
        |_, run| Ok(error_kill(run, &tid("t1"), 5.0)),
    ));
    let cfg = budgeted_config(&clock, Duration::from_secs(60));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
}

/// A control run says nothing about a kill that comes in while it runs.
#[test]
fn a_control_run_proves_only_the_earlier_kills() {
    let kills = ErrorKills::default();
    let start = Instant::now();
    let t1 = "t1".to_owned();
    let killer = Killer::Test(t1.clone());
    let note = |id: &str| {
        let errors = vec![(killer.clone(), "a.test.ts".to_owned())];
        let others = Vec::new();
        kills.note(
            id,
            AttemptKills { errors, others },
            (start, false),
            |_, _| 5,
        );
    };
    let proof = |id: &str| kills.unproven(id, Some(&t1), &[], &[]);
    note("m1");
    let check = kills.next_open(start, |_| true).expect("an open kill");
    note("m2");
    kills.end(&check, start, |_| Proof::Proven);

    assert_eq!(proof("m1"), []);
    assert_eq!(proof("m2"), [(killer.clone(), Proof::Open)]);
    assert!(kills.next_open(start, |_| true).is_some());
}

#[test]
fn a_control_run_between_the_mutant_runs_starts_only_when_it_fits_in_its_part_of_the_time() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let kills = ErrorKills::default();
    let file = "a.test.ts";
    let errors = vec![(Killer::Test("t1".into()), file.to_owned())];
    let others = Vec::new();
    kills.note(
        "m1",
        AttemptKills { errors, others },
        (start, false),
        |_, _| 1_000,
    );

    assert!(kills.due(file, at(19), 1).is_none(), "1 of 19 seconds");
    let check = kills.due(file, at(20), 1).expect("1 of 20 seconds");
    assert!(kills.due(file, at(39), 1).is_none(), "a check runs");
    kills.end(&check, at(25), |_| Proof::Open);
    assert!(
        kills.due(file, at(119), 1).is_none(),
        "5 and 1 of 119 seconds"
    );
    assert!(
        kills.due(file, at(120), 1).is_some(),
        "5 and 1 of 120 seconds"
    );
}
