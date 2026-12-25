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
use crate::mutation::scheduler::ScheduledOverlay;
use crate::mutation::scheduler::error_proof::{AttemptKills, ErrorKills};
use crate::mutation::scheduler::kill::{KillClaim, KillRecord, Killer, Proof};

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
    assert_eq!(
        unproven_kills(&outcome).len(),
        TESTS,
        "each refuted kill gets one unproven-kill finding"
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

/// After the time budget, no control run can prove a kill. The mutant is
/// `pending`, and a later run does it again.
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
    assert_eq!(status(&outcome, "p1"), MutantStatus::Pending);
    assert_eq!(
        outcome.results["p1"].verdict.pending_cause(),
        Some(PendingCause::UncheckedKill)
    );
    assert!(outcome.cache_keys.is_empty());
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
    assert_eq!(result.status(), MutantStatus::Killed, "`t2` detects it");
    assert_eq!(result.killed_by().cloned(), Some(tid("t2")));
    assert_eq!(result.killing_tests(), [tid("t2")]);
    for id in ["p1", "p3"] {
        assert!(!outcome.results[id].is_matrix_complete(), "{id}");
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
            assert_eq!(edit.killed_by().cloned(), killer.map(tid), "{label}");
            let expected = killer.map_or(MutantStatus::RuntimeError, |_| MutantStatus::Killed);
            assert_eq!(edit.status(), expected, "{label}");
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
/// Such a kill has a proof only when each test of the file passes.
#[test]
fn a_duplicate_test_id_needs_each_test_of_its_file_to_prove_the_kill_of_an_edit() {
    for (failing, expected) in [(0, MutantStatus::Killed), (1, MutantStatus::RuntimeError)] {
        let (outcome, journal) = run_edit(&["m1"], failing, true);

        let edit = &outcome.overlay_results["edit"];
        let is_proven = expected == MutantStatus::Killed;
        assert_eq!(edit.status(), expected, "{failing}");
        assert_eq!(edit.cache_key.is_some(), is_proven, "{failing}");
        assert_eq!(journal.ids().len(), usize::from(is_proven), "{failing}");
    }
}

/// Runs one edit that fails `t1` and `t2`. After the baseline, the first
/// `failing` tests also fail with no edit. With `duplicate`, a later dry run
/// gives the ids of `t1` and `t2` to more than one test.
fn run_edit(
    mutants: &[&str],
    failing: usize,
    duplicate: bool,
) -> (ScheduleOutcome, Arc<FakeJournal>) {
    run_edit_with(mutants, move |dry, run| {
        let failed = match run {
            EditDryRun::Edited => 2,
            EditDryRun::Unedited(0) => 0,
            EditDryRun::Unedited(_) => {
                if duplicate {
                    dry.duplicate_test_ids.extend([tid("t1"), tid("t2")]);
                }
                failing
            }
        };
        for test in &mut dry.tests[..failed] {
            fail(test, "error");
        }
    })
}

fn fail(test: &mut DryTest, kind: &str) {
    test.status = TestStatus::Fail;
    test.failure_kind = Some(kind.into());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditDryRun {
    Edited,
    /// The number of the dry run with no edit. The first is the baseline.
    Unedited(usize),
}

/// Runs one edit. `change` sets the result of each dry run, in which each test
/// passes before.
fn run_edit_with(
    mutants: &[&str],
    change: impl Fn(&mut DryRunResult, EditDryRun) + Send + Sync + 'static,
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
                let run = if edits.lock().expect("edits")[&companion] {
                    EditDryRun::Edited
                } else {
                    EditDryRun::Unedited(baselines.fetch_add(1, Ordering::SeqCst))
                };
                change(&mut dry, run);
                Response::DryRun(dry)
            }
            other => unreachable!("{other:?}"),
        })
    });
    let outcome = run_schedule(&spawner, &plan, &cfg).expect("run");
    (outcome, journal)
}

/// `t1` throws with and without the edit, and `t2` fails an assertion only
/// with the edit. So `t2` is the killer.
#[test]
fn the_killer_of_an_edit_is_the_test_with_an_assertion_failure() {
    let (outcome, _) = run_edit_with(&[], |dry, run| {
        if run != EditDryRun::Unedited(0) {
            fail(&mut dry.tests[0], "error");
        }
        if run == EditDryRun::Edited {
            fail(&mut dry.tests[1], "assertion");
        }
    });

    let edit = &outcome.overlay_results["edit"];
    assert_eq!(edit.status(), MutantStatus::Killed);
    assert_eq!(edit.killed_by().cloned(), Some(tid("t2")));
}

/// Only the edited run has a second test with the title of `t1`, and the test
/// that throws has the id `t1`. That id can name the other test, so the result
/// names no test, and each test of the file must pass with no edit.
#[test]
fn an_id_that_is_ambiguous_only_with_the_edit_names_no_killer() {
    for failing in [None, Some(4)] {
        let (outcome, journal) = run_edit_with(&[], move |dry, run| {
            if run == EditDryRun::Edited {
                fail(&mut dry.tests[0], "error");
                dry.duplicate_test_ids.extend([tid("t1"), tid("t1 (2)")]);
                dry.tests.push(test("t1 (2)", 1.0, TestStatus::Pass));
            } else if run != EditDryRun::Unedited(0)
                && let Some(failing) = failing
            {
                fail(&mut dry.tests[failing], "error");
            }
        });

        let edit = &outcome.overlay_results["edit"];
        assert_eq!(edit.killed_by(), None, "{failing:?}");
        let expected = failing.map_or(MutantStatus::Killed, |_| MutantStatus::RuntimeError);
        assert_eq!(edit.status(), expected, "{failing:?}");
        assert_eq!(edit.cache_key.is_some(), failing.is_none(), "{failing:?}");
        assert_eq!(
            journal.ids().len(),
            usize::from(failing.is_none()),
            "{failing:?}"
        );
    }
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

/// The first control run is the confirmation of the first kill, the next two
/// are the checks of the kills. They give no result, so both mutants run again
/// and `m1` survives. The check of the second kill of `m2` passes. It is also
/// after the first kill of `m1`, which is no longer the result.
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
        Ok(match checks.fetch_add(1, Ordering::SeqCst) {
            1 | 2 => run_result(run, RunStatus::HostFailure, None),
            _ => passing_control(run),
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &journaled(&journal)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Flaky);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(journal.ids(), ["m2"]);
}

/// The companion dies in the run of `m3`, and the next companion does not list
/// `t2`. The control run of the file then passes without `t2`, so it proves
/// nothing about the kill of `m2` by `t2`.
#[test]
fn a_control_run_without_the_killing_test_does_not_prove_the_kill() {
    let journal = Arc::new(FakeJournal::default());
    let spawner = FakeSpawner::new(script(
        |index| {
            let mut dry = standard_dry();
            dry.tests.push(test("t3", 200.0, TestStatus::Pass));
            dry.hits = BTreeMap::from([
                (tid("t1"), vec!["m2".to_owned(), "m3".to_owned()]),
                (tid("t2"), vec!["m2".to_owned()]),
                (tid("t3"), vec!["m3".to_owned()]),
            ]);
            if index > 0 {
                dry.tests.retain(|test| test.test_id != tid("t2"));
                dry.hits.remove(&tid("t2"));
            }
            dry
        },
        |index, run| match run.mutant_id.as_deref() {
            Some("m2") if run.test_ids.contains(&tid("t2")) => Ok(error_kill(run, &tid("t2"), 5.0)),
            Some("m3") if index == 0 => Err(LinkFault::Protocol("the companion died".to_owned())),
            _ => Ok(passing_control(run)),
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2", "m3"]), &journaled(&journal)).expect("run");

    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert!(!journal.ids().contains(&"m2".to_owned()));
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
    assert_eq!(mutant.status(), MutantStatus::Killed);
    assert_eq!(mutant.killing_tests(), [tid("t3")]);
    assert!(!mutant.is_matrix_complete());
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
    let killer = Killer::Test("t1".to_owned());
    let note = || {
        let errors = vec![(killer.clone(), "a.test.ts".to_owned())];
        let others = Vec::new();
        kills.note(AttemptKills { errors, others }, (start, false), |_, _| 5)
    };
    let proof = |record: KillRecord| {
        let killers = Killers {
            killed_by: Some("t1".to_owned()),
            ..Killers::default()
        };
        KillClaim::new(killers, record).judge(|kill| kills.proof(kill))
    };
    let first = note();
    let check = kills.next_open(start, |_| true).expect("an open kill");
    let second = note();
    kills.end(&check, (start, true), |_| Proof::Proven);

    assert_eq!(proof(first).status(), MutantStatus::Killed);
    assert!(proof(second).claim().is_some(), "still open");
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
    kills.note(AttemptKills { errors, others }, (start, false), |_, _| {
        1_000
    });

    assert!(kills.due(file, at(19), 1).is_none(), "1 of 19 seconds");
    let check = kills.due(file, at(20), 1).expect("1 of 20 seconds");
    assert!(kills.due(file, at(39), 1).is_none(), "a check runs");
    kills.end(&check, (at(25), true), |_| Proof::Open);
    assert!(
        kills.due(file, at(119), 1).is_none(),
        "5 and 1 of 119 seconds"
    );
    assert!(
        kills.due(file, at(120), 1).is_some(),
        "5 and 1 of 120 seconds"
    );
}

/// The only test of `p1` throws with and without the mutant. The lost kill
/// must stay visible for the gate, so the mutant is not `no_coverage`.
#[test]
fn a_kill_whose_only_test_fails_without_the_mutant_has_one_finding() {
    let calls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        |_, run| {
            Ok(if run.mutant_id.as_deref() == Some("p1") {
                fast_errors(run)
            } else {
                run_result(run, RunStatus::Killed, Some(&tid("t2")))
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            errors_except(run, &["t2"])
        })
    });
    let outcome = run_schedule(&spawner, &plan_of(&["p1", "p2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "p1"), MutantStatus::RuntimeError);
    assert_eq!(status(&outcome, "p2"), MutantStatus::Killed);
    assert_eq!(unproven_kills(&outcome), ["p1"]);
    assert_eq!(
        outcome.results["p1"].covering_tests,
        [tid("t1")],
        "the mutant stays covered"
    );
}

fn unproven_kills(outcome: &ScheduleOutcome) -> Vec<&str> {
    outcome
        .findings
        .iter()
        .filter(|finding| finding.code == fallow_output::UNPROVEN_KILL_CODE)
        .filter_map(|finding| finding.mutant_id.as_deref())
        .collect()
}

/// A control run without a result says nothing about the test, so the check of
/// a kill repeats one time. After two such checks the mutant runs again. A
/// second kill with two such checks has no proof.
#[test]
fn a_kill_whose_control_runs_give_no_result_is_unproven() {
    for (without_result, expected) in [
        (1, MutantStatus::Killed),
        (3, MutantStatus::Killed),
        (4, MutantStatus::RuntimeError),
    ] {
        let calls = AtomicUsize::new(0);
        let spawner = FakeSpawner::new(script(
            |_| one_test_for_each_mutant(),
            |_, run| Ok(fast_errors(run)),
        ))
        .with_control(move |_, run| {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            Ok(if (1..=without_result).contains(&call) {
                run_result(run, RunStatus::HostFailure, None)
            } else {
                passing_control(run)
            })
        });
        let cfg = journaled(&Arc::new(FakeJournal::default()));
        let outcome = run_schedule(&spawner, &plan_of(&["p1"]), &cfg).expect("run");

        assert_eq!(status(&outcome, "p1"), expected, "{without_result}");
        let is_unproven = expected != MutantStatus::Killed;
        assert_eq!(
            unproven_kills(&outcome).len(),
            usize::from(is_unproven),
            "{without_result}"
        );
        assert_eq!(outcome.cache_keys.is_empty(), is_unproven);
    }
}

/// The run of `t2` alone fails an assertion. The run after its earlier test
/// `t1` has another result: `t1` fails an assertion and `t2` throws. So `t2`
/// needs a control run, and it fails there.
#[test]
fn a_wider_run_gives_each_killer_its_own_failure_kind() {
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        flags: ScheduleConfigFlags::KILL_MATRIX,
        ..journaled(&journal)
    };
    let controls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        |_, run| {
            let Response::Run(mut result) = fast_errors(run) else {
                unreachable!("fast_errors gives a run result")
            };
            result.tests[0].failure_kind = Some("assertion".into());
            Ok(Response::Run(result))
        },
    ))
    .with_control(move |_, run| {
        Ok(match controls.fetch_add(1, Ordering::SeqCst) {
            0 | 2 => passing_control(run),
            _ => errors_except(run, &["t1"]),
        })
    });
    let outcome = run_schedule(&spawner, &plan_of(&["p2"]), &cfg).expect("run");

    let mutant = &outcome.results["p2"];
    assert_eq!(mutant.status(), MutantStatus::Killed);
    assert_eq!(mutant.killing_tests(), [tid("t1")]);
    assert!(!mutant.is_matrix_complete());
    assert_eq!(journal.ids(), Vec::<String>::new());
}

/// The time of a contradiction comes from the end of the read of the failed
/// tests. The journal reads the times under the same lock, so it cannot write
/// a kill between that time and the note.
#[test]
fn a_contradiction_that_the_journal_does_not_see_has_a_later_time() {
    let clock = FakeClock::new();
    let dry = one_test_for_each_mutant();
    let facts = read_dry_run(&plan_of(&["p1"]), VITEST_CAPS, &dry).expect("facts");
    let memo = ControlMemo::default();
    let failed = dry.tests.iter().map(|test| {
        assert!(memo.contradictions.try_lock().is_err());
        clock.advance(Duration::from_secs(1));
        (test.test_id.as_str(), TestStatus::Fail, None)
    });
    memo.note_contradictions((&facts, clock.as_ref()), CONTROL_RUN_FAILURE, failed);

    assert_eq!(memo.contradictions().times, [clock.now()]);
}

/// `m1` survives its only test. The check of the kill of `m2` then shows that
/// this test does not pass any more, so the retry of `m1` has no test. The
/// first run still proves that no test detects `m1`, so it stays in the score.
#[test]
fn a_survivor_whose_test_fails_before_the_retry_stays_a_survivor() {
    let calls = AtomicUsize::new(0);
    let spawner = FakeSpawner::new(script(
        |_| {
            let mut dry = standard_dry();
            // The retry of a survivor runs each test of the file.
            dry.tests.truncate(1);
            dry.hits = BTreeMap::from([(tid("t1"), vec!["m1".to_owned(), "m2".to_owned()])]);
            dry
        },
        |_, run| {
            Ok(if run.mutant_id.as_deref() == Some("m1") {
                passing_control(run)
            } else {
                fast_errors(run)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            fast_errors(run)
        })
    });
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");

    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert_eq!(status(&outcome, "m2"), MutantStatus::RuntimeError);
    assert_eq!(unproven_kills(&outcome), ["m2"]);
}

#[test]
fn a_skipped_control_does_not_prove_a_kill_by_a_duplicate_test_id() {
    let (out, journal) = run_edit_with(&[], |dry, run| match run {
        EditDryRun::Edited => fail(&mut dry.tests[0], "error"),
        EditDryRun::Unedited(0) => {}
        EditDryRun::Unedited(_) => {
            dry.tests[0].status = TestStatus::Skip;
            dry.duplicate_test_ids.extend([tid("t1"), tid("t1 (2)")]);
            dry.tests.push(test("t1 (2)", 1.0, TestStatus::Skip));
        }
    });
    let edit = &out.overlay_results["edit"];
    let dir = tempfile::tempdir().unwrap();
    let cache = super::timeout_cause_tests::open_real_cache(dir.path());
    cache.record(&out);
    cache.save().unwrap();
    let saved = edit.cache_key.as_ref().and_then(|key| {
        super::timeout_cause_tests::open_real_cache(dir.path())
            .get(&overlay_entry_id(&edit.patch_sha256), key)
    });
    assert_eq!(
        edit.status(),
        MutantStatus::RuntimeError,
        "{edit:?} disk={saved:?} journal={:?}",
        journal.ids()
    );
}

#[test]
fn a_refuted_kill_fails_the_gate_when_the_budget_ends_after_its_control() {
    let clock = FakeClock::new();
    let cfg = budgeted_config(&clock, Duration::from_secs(4));
    let calls = AtomicUsize::new(0);
    let elapsed = Arc::clone(&clock);
    let s = FakeSpawner::new(script(
        |_| DryRunResult {
            hits: BTreeMap::from([(tid("t1"), vec!["p1".into(), "p2".into()])]),
            ..standard_dry()
        },
        move |_, run| {
            if run.mutant_id.as_deref() == Some("p1") {
                return Ok(run_result(run, RunStatus::Killed, Some(&tid("t1"))));
            }
            elapsed.advance(Duration::from_millis(3900));
            Ok(error_kill(run, &tid("t1"), 3900.0))
        },
    ))
    .with_control(move |_, run| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(passing_control(run));
        }
        clock.advance(Duration::from_millis(200));
        Ok(fast_errors(run))
    });
    let mut p = plan_of(&["p1", "p2"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &cfg).unwrap();
    assert_eq!(s.runs().len(), 2);
    assert_eq!(out.baseline_failures[0].test_id, Some(tid("t1")));
    crate::mutation::report::tests::assert_score_gate_fails(&out);
}

#[test]
fn an_assertion_kill_stays_when_the_other_killers_of_two_runs_differ() {
    let cfg = ScheduleConfig {
        flags: ScheduleConfigFlags::KILL_MATRIX,
        ..config(1)
    };
    let calls = AtomicUsize::new(0);
    let s = FakeSpawner::new(script(
        |_| each_test_covers(&["m1"]),
        move |_, run| {
            let which = if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                "t1"
            } else {
                "t2"
            };
            let Response::Run(mut result) = error_kill(run, &tid(which), 5000.0) else {
                unreachable!()
            };
            result.tests[2].status = TestStatus::Fail;
            result.tests[2].failure_kind = Some("assertion".into());
            Ok(Response::Run(result))
        },
    ))
    .with_control(|i, run| {
        Ok(if i == 0 {
            passing_control(run)
        } else {
            error_kill(run, &tid("t2"), 5.0)
        })
    });
    let mut p = plan(&["m1"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &cfg).unwrap();
    assert!(
        out.baseline_failures
            .iter()
            .any(|f| f.test_id == Some(tid("t2")))
    );
    let m = &out.results["m1"];
    assert_eq!(m.status(), MutantStatus::Killed, "{m:?}");
}

#[test]
fn a_survivor_with_a_refuted_retry_kill_stays_in_the_score_gate() {
    let cfg = ScheduleConfig {
        flags: ScheduleConfigFlags::KILL_MATRIX,
        ..config(1)
    };
    let calls = AtomicUsize::new(0);
    let s = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        |i, run| {
            Ok(if run.mutant_id.as_deref() == Some("p2") {
                run_result(run, RunStatus::Killed, Some(&tid("t2")))
            } else if i == 0 {
                passing_control(run)
            } else {
                error_kill(run, &tid("t1"), 5.0)
            })
        },
    ))
    .with_control(move |_, run| {
        Ok(
            if calls.fetch_add(1, Ordering::SeqCst) == 0 || !run.test_ids.contains(&tid("t1")) {
                passing_control(run)
            } else {
                error_kill(run, &tid("t1"), 5.0)
            },
        )
    });
    let mut p = plan_of(&["p1", "p2"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &cfg).unwrap();
    assert_eq!(out.baseline_failures[0].test_id, Some(tid("t1")));
    crate::mutation::report::tests::assert_score_gate_fails(&out);
}

#[test]
fn many_control_runs_without_a_result_do_not_overflow_the_check_count() {
    let ids: Vec<_> = (0..256).map(|id| format!("m{id}")).collect();
    let mut p = plan(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    p.test_files.truncate(1);
    let clock = FakeClock::new();
    let cfg = ScheduleConfig {
        clock: Arc::<FakeClock>::clone(&clock),
        ..config(1)
    };
    let controls = AtomicUsize::new(0);
    let s = FakeSpawner::new(script(
        move |_| DryRunResult {
            hits: BTreeMap::from([(tid("t1"), ids.clone())]),
            ..standard_dry()
        },
        |_, run| Ok(error_kill(run, &tid("t1"), 5.0)),
    ))
    .with_control(move |_, run| {
        Ok(if controls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            run_result(run, RunStatus::HostFailure, None)
        })
    });
    let out = run_schedule_with_progress(&s, &p, &cfg, &|event| {
        if let MutationProgress::Mutants { .. } = event {
            clock.advance(Duration::from_secs(11));
        }
    })
    .unwrap();
    assert_eq!(unproven_kills(&out).len(), 256);
}

#[test]
fn a_timeout_with_an_unchecked_retry_kill_is_no_detection() {
    let clock = FakeClock::new();
    let cfg = budgeted_config(&clock, Duration::from_secs(11));
    let s = FakeSpawner::new(script(
        |_| one_test_for_each_mutant(),
        move |i, run| {
            if i == 0 {
                clock.advance(Duration::from_millis(7002));
                return Err(LinkFault::Timeout);
            }
            clock.advance(Duration::from_millis(4100));
            Ok(error_kill(run, &tid("t1"), 4100.0))
        },
    ));
    let mut p = plan_of(&["p1"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &cfg).unwrap();
    let m = &out.results["p1"];
    assert_eq!(s.runs().len(), 2);
    crate::mutation::report::tests::assert_no_score(&out);
    assert_eq!(
        m.verdict.pending_cause(),
        Some(PendingCause::UncheckedKill),
        "{m:?} {:?} {:?}",
        s.runs(),
        s.controls()
    );
}

#[test]
fn a_mutant_whose_only_test_is_lost_before_its_run_is_pending() {
    let s = FakeSpawner::new(script(
        |_| DryRunResult {
            hits: BTreeMap::from([(tid("t1"), vec!["m1".into(), "m2".into()])]),
            ..standard_dry()
        },
        |_, run| Ok(error_kill(run, &tid("t1"), 3100.0)),
    ))
    .with_control(control_fails_after_the_self_check(1));
    let mut p = plan(&["m1", "m2"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &config(1)).unwrap();
    assert_eq!(s.runs().len(), 1);
    let m = &out.results["m2"];
    assert_eq!(
        m.verdict.pending_cause(),
        Some(PendingCause::NoTest),
        "{m:?} {:?}",
        out.findings
    );
}

#[test]
fn an_unchecked_kill_of_an_uncovered_file_makes_the_report_partial() {
    let clock = FakeClock::new();
    let cfg = budgeted_config(&clock, Duration::from_secs(4));
    let s = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            if run.mutant_id.as_deref() == Some("m1") {
                return Ok(run_result(run, RunStatus::Killed, Some(&tid("t1"))));
            }
            clock.advance(Duration::from_millis(4100));
            Ok(error_kill(run, &tid("t1"), 4100.0))
        },
    ));
    let mut p = plan(&["m1"]);
    p.test_files.truncate(1);
    p.unreached.push(ScheduledMutant {
        file: "src/lazy.ts".into(),
        ..scheduled_mutant("m2")
    });
    let out = run_schedule(&s, &p, &cfg).unwrap();
    assert_eq!(
        out.results["m2"].verdict.pending_cause(),
        Some(PendingCause::UncheckedKill)
    );
    crate::mutation::report::tests::assert_partial_for_time_budget(&out);
}

#[test]
fn the_gate_fails_at_zero_when_the_only_kill_has_no_proof() {
    let calls = AtomicUsize::new(0);
    let s = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(throws_after_the_tests(run)),
    ))
    .with_control(move |_, run| {
        Ok(if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            passing_control(run)
        } else {
            throws_after_the_tests(run)
        })
    });
    let mut p = plan(&["m1"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &config(1)).unwrap();
    assert_eq!(unproven_kills(&out), ["m1"]);
    crate::mutation::report::tests::assert_null_score_fails_gate_at_zero(&out);
}

#[test]
fn the_time_limit_of_control_runs_uses_the_observed_run_time() {
    let clock = FakeClock::new();
    let start = clock.now();
    let cfg = ScheduleConfig {
        clock: Arc::<FakeClock>::clone(&clock),
        ..config(1)
    };
    let elapsed = Arc::clone(&clock);
    let control = Arc::clone(&clock);
    let runs = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&runs);
    let s = FakeSpawner::new(script(
        |_| {
            let mut d = standard_dry();
            d.hits = BTreeMap::from([(tid("t1"), (1..=7).map(|i| format!("m{i}")).collect())]);
            d
        },
        move |_, run| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            elapsed.advance(Duration::from_secs(2));
            Ok(if n == 6 {
                run_result(run, RunStatus::Killed, Some(&tid("t1")))
            } else {
                error_kill(run, &tid("t1"), 2000.0)
            })
        },
    ))
    .with_control(move |_, run| {
        if runs.load(Ordering::SeqCst) != 0 {
            // The observed 2s run time exceeds the 5% mid-phase cap at 12s,
            // so no mid-phase control run starts at run 6; only the single
            // end-of-phase control run executes after all 7 runs finish.
            assert_eq!(runs.load(Ordering::SeqCst), 7);
            control.advance(Duration::from_secs(2));
        }
        Ok(passing_control(run))
    });
    let mut p = plan(&["m1", "m2", "m3", "m4", "m5", "m6", "m7"]);
    p.test_files.truncate(1);
    let out = run_schedule(&s, &p, &cfg).unwrap();
    assert_eq!(s.controls().len(), 2);
    assert_eq!(status(&out, "m1"), MutantStatus::Killed);
    assert_eq!(clock.now().duration_since(start), Duration::from_secs(16));
}

#[test]
fn an_unreliable_run_names_each_mutant_with_a_refuted_kill() {
    let spawner = FakeSpawner::new(script(
        |_| each_test_also_covers_p1(),
        |_, run| Ok(fast_errors(run)),
    ))
    .with_control(control_fails_after_the_self_check(TESTS));
    let out = run_schedule(&spawner, &plan_with_p1_first(), &config(1)).unwrap();
    assert!(unreliable_message(&out).is_some());
    assert_eq!(status(&out, "p2"), MutantStatus::RuntimeError);
    assert!(
        out.baseline_failures
            .iter()
            .any(|f| f.test_id == Some(tid("t2")))
    );
    assert_eq!(
        unproven_kills(&out)
            .iter()
            .filter(|&&id| id == "p2")
            .count(),
        1,
        "{:?}",
        out.findings
    );
}

#[test]
fn the_message_of_a_lost_kill_gives_a_count_and_the_first_test_only() {
    let many: Vec<String> = (1..=28)
        .map(|index| tid(&format!("case {index}")))
        .collect();
    assert_eq!(
        lost_kill_message(&many),
        "a test killed the mutant, and no covering test passes with no active mutant any more \
         (28 tests, first: test/a.test.ts::case 1)"
    );
    let long = vec![format!("test/a.test.ts::{}", "x".repeat(200))];
    let message = lost_kill_message(&long);
    assert!(message.starts_with("a test killed the mutant"), "{message}");
    assert!(message.ends_with("...)"), "{message}");
    assert!(message.chars().count() < 180, "{message}");
}

#[test]
fn a_mutant_whose_covering_tests_all_fail_in_a_mid_run_control_is_pending_without_a_retry() {
    let spawner = FakeSpawner::new(script(
        |_| three_test_dry(),
        |_, run| Ok(m1_killed_others_fail_at_load(run)),
    ))
    .with_control(|_, run| Ok(only_t1_passes_in_control(run)));
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2", "m3"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert_eq!(status(&outcome, "m2"), MutantStatus::RuntimeError);
    assert_eq!(status(&outcome, "m3"), MutantStatus::Pending);
    assert_eq!(
        outcome.results["m3"].verdict.pending_cause(),
        Some(PendingCause::NoTest)
    );
    assert!(
        outcome
            .findings
            .iter()
            .all(|finding| finding.mutant_id.as_deref() != Some("m3")),
        "{:?}",
        outcome.findings
    );
    let ran: Vec<String> = spawner
        .runs()
        .into_iter()
        .filter_map(|(_, run)| run.mutant_id)
        .collect();
    assert_eq!(
        ran,
        vec!["m1".to_owned(), "m2".to_owned()],
        "no retry, no m3 run"
    );
    let failures: Vec<(Option<String>, Vec<String>)> = outcome
        .baseline_failures
        .iter()
        .map(|failure| (failure.test_id.clone(), failure.mutant_ids.clone()))
        .collect();
    assert_eq!(
        failures,
        vec![
            (Some(tid("t2")), vec!["m3".to_owned()]),
            (Some(tid("t3")), vec!["m3".to_owned()]),
        ]
    );
}

/// Runs `m1` and `m2` with two workers, so the doubtful kill of `m1` gets a
/// serial repeat. `m1` survives, `t2` kills it in the retry, and `repeat` gives
/// its serial repeat. `t1` throws in the first run of `m2` and passes in each
/// later run. With `is_lost`, `t1` also fails with no mutant after the serial
/// repeat of `m1`.
fn run_with_serial_repeat(
    repeat: fn(&RunRequest) -> Response,
    is_lost: bool,
) -> (ScheduleOutcome, Arc<FakeJournal>) {
    let runs = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let seen = Arc::clone(&runs);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            let is_m1 = run.mutant_id.as_deref() == Some("m1");
            let index = seen[usize::from(!is_m1)].fetch_add(1, Ordering::SeqCst);
            Ok(match (is_m1, index) {
                (true, 1) => run_result(run, RunStatus::Killed, Some(&tid("t2"))),
                (true, 2) => repeat(run),
                (false, 0) => error_kill(run, &tid("t1"), 5.0),
                _ => passing_control(run),
            })
        },
    ))
    .with_control(move |_, run| {
        let is_repeated = runs[0].load(Ordering::SeqCst) > 2;
        Ok(
            if is_lost && is_repeated && run.test_ids.contains(&tid("t1")) {
                error_kill(run, &tid("t1"), 5.0)
            } else {
                passing_control(run)
            },
        )
    });
    let journal = Arc::new(FakeJournal::default());
    let cfg = ScheduleConfig {
        concurrency: 2,
        ..journaled(&journal)
    };
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("run");
    (outcome, journal)
}

/// The `error` kill of a serial repeat has its own control run. The proven
/// `error` kill of `m2` from the first pass says nothing about it.
#[test]
fn an_error_kill_of_a_serial_repeat_needs_its_own_control_run() {
    for (is_lost, expected) in [
        (false, MutantStatus::Killed),
        (true, MutantStatus::RuntimeError),
    ] {
        let (outcome, journal) =
            run_with_serial_repeat(|run| error_kill(run, &tid("t1"), 5.0), is_lost);

        let m1 = &outcome.results["m1"];
        assert_eq!(m1.status(), expected, "{m1:?}");
        assert_eq!(m1.attempts.len(), 3);
        assert_eq!(unproven_kills(&outcome).contains(&"m1"), is_lost);
        assert_eq!(outcome.cache_keys.contains_key("m1"), !is_lost);
        assert_eq!(journal.ids().contains(&"m1".to_owned()), !is_lost);
        let is_baseline_failure = outcome
            .baseline_failures
            .iter()
            .any(|failure| failure.test_id == Some(tid("t1")));
        assert_eq!(is_baseline_failure, is_lost);
        // A test that fails with no mutant makes its other kills doubtful.
        let other = if is_lost {
            MutantStatus::Flaky
        } else {
            MutantStatus::Killed
        };
        assert_eq!(status(&outcome, "m2"), other);
    }
}

/// The late kill of `m1` does not repeat, so the proven `error` kill of `m2` by
/// a test of the same file gets a serial repeat, which passes.
#[test]
fn an_error_kill_that_its_serial_repeat_removes_is_not_in_the_journal() {
    let (outcome, journal) = run_with_serial_repeat(passing_control, false);

    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Flaky);
    assert_eq!(journal.ids(), Vec::<String>::new());
}

/// An edit that survives its first run and throws in its retry is `flaky` only
/// when the test passes with no edit.
#[test]
fn the_retry_kill_of_a_surviving_edit_needs_its_test_to_pass_with_no_edit() {
    for (control, expected) in [
        (Some(TestStatus::Pass), MutantStatus::Flaky),
        (Some(TestStatus::Fail), MutantStatus::RuntimeError),
        // No control run gives a result about the test.
        (None, MutantStatus::RuntimeError),
    ] {
        let edited_runs = AtomicUsize::new(0);
        let (outcome, journal) = run_edit_with(&[], move |dry, run| match (run, control) {
            (EditDryRun::Edited, _) => {
                if edited_runs.fetch_add(1, Ordering::SeqCst) > 0 {
                    fail(&mut dry.tests[0], "error");
                }
            }
            (EditDryRun::Unedited(0), _) | (_, Some(TestStatus::Pass)) => {}
            (_, Some(_)) => fail(&mut dry.tests[0], "error"),
            (_, None) => dry.tests[0].status = TestStatus::Skip,
        });

        let edit = &outcome.overlay_results["edit"];
        assert_eq!(edit.status(), expected, "{control:?}");
        assert!(edit.retried);
        assert_eq!(edit.cache_key, None);
        assert_eq!(edit.killed_by(), None);
        assert_eq!(
            unproven_kills(&outcome).len(),
            usize::from(expected == MutantStatus::RuntimeError),
            "{control:?}"
        );
        assert!(journal.ids().is_empty());
    }
}
