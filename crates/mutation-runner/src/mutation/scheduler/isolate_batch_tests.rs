//! The runs that ask the companion to run each test file alone after a
//! process of more files passed (issue #6280).

use super::*;

/// Whether each run of `id` asks for runs of each file alone, in run order.
fn isolate_flags(spawner: &FakeSpawner, id: &str) -> Vec<bool> {
    spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some(id))
        .map(|(_, run)| run.shared_pass == SharedPass::IsolatedNow)
        .collect()
}

#[test]
fn only_the_retry_of_a_survivor_asks_for_runs_of_each_file_alone() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Survived);
    assert_eq!(isolate_flags(&spawner, "m1"), [false, true]);
}

#[test]
fn a_static_survivor_runs_once_without_runs_of_each_file_alone() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m1".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Survived);
    // The runs of each file alone of a static survivor cost as much as its
    // first run again, and the static survivor gets no retry (issue #5607).
    assert_eq!(isolate_flags(&spawner, "m1"), [false]);
}

const B_TEST: &str = "test/b.test.ts::b1";

/// m1 has a covering test in each of two test files: t1 in `a` and b1 in
/// `b`. t2 in `a` does not hit m1.
fn two_file_dry() -> DryRunResult {
    let mut dry = standard_dry();
    dry.tests.push(DryTest {
        test_id: B_TEST.to_owned(),
        file: "test/b.test.ts".to_owned(),
        ..test("b1", 3.0, TestStatus::Pass)
    });
    dry.hits = BTreeMap::from([
        (tid("t1"), vec!["m1".to_owned()]),
        (B_TEST.to_owned(), vec!["m1".to_owned()]),
    ]);
    dry
}

/// A run result that kills with `killer` in the runs of each file alone.
fn isolated_kill(run: &RunRequest, killer: &str) -> Response {
    let Response::Run(result) = run_result(run, RunStatus::Killed, Some(killer)) else {
        unreachable!("run_result gives a run result")
    };
    Response::Run(RunResult {
        isolated_after_pass: true,
        shared_process: false,
        ..result
    })
}

/// The schedule of m1 when the first run survives and the retry kills with
/// b1 in the runs of each file alone. `control` answers each control run.
fn survivor_then_isolated_kill(
    control: impl Fn(usize, &RunRequest) -> Result<Response, LinkFault> + Send + Sync + 'static,
) -> (FakeSpawner, MutantOutcome) {
    let spawner = FakeSpawner::new(script(
        |_| two_file_dry(),
        |index, run| {
            if index == 0 {
                Ok(run_result(run, RunStatus::Survived, None))
            } else {
                Ok(isolated_kill(run, B_TEST))
            }
        },
    ))
    .with_control(control);
    let mut plan = plan(&["m1"]);
    plan.test_files.push("test/b.test.ts".to_owned());
    let outcome = run_schedule(&spawner, &plan, &config(1)).expect("run");
    let result = outcome.results["m1"].clone();
    (spawner, result)
}

#[test]
fn a_retry_kill_in_runs_of_each_file_alone_is_a_kill_after_a_control_of_its_file() {
    let (spawner, result) = survivor_then_isolated_kill(|_, run| Ok(default_control(run)));
    assert_eq!(result.status(), MutantStatus::Killed);
    assert!(
        result
            .flags
            .contains(crate::mutation::scheduler::MutantOutcomeFlags::RETRIED)
    );
    let controls: Vec<Vec<String>> = spawner
        .controls()
        .into_iter()
        .map(|(_, run)| run.test_ids)
        .collect();
    assert!(controls.contains(&vec![B_TEST.to_owned()]), "{controls:?}");
}

#[test]
fn a_kill_in_runs_of_each_file_alone_that_its_file_control_repeats_is_no_kill() {
    let (_, result) = survivor_then_isolated_kill(|_, run| {
        if run.test_ids == [B_TEST] {
            Ok(run_result(run, RunStatus::Killed, Some(B_TEST)))
        } else {
            Ok(default_control(run))
        }
    });
    assert_eq!(result.status(), MutantStatus::Survived);
}

#[test]
fn a_run_with_isolation_gets_the_watchdog_wait_of_two_passes() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    let runs = spawner.runs();
    let waits = spawner.waits.lock().expect("waits").clone();
    assert_eq!(runs.len(), waits.len(), "one watchdog wait for each run");
    let (index, retry) = runs
        .iter()
        .map(|(_, run)| run)
        .enumerate()
        .find(|(_, run)| run.shared_pass == SharedPass::IsolatedNow)
        .expect("the retry of the survivor");
    assert!(
        waits[index].as_millis() > 2 * u128::from(retry.timeout_ms),
        "{waits:?} for a timeout of {} ms",
        retry.timeout_ms
    );
}

/// The schedule of m1 in the plan of [`two_file_dry`] when each run that
/// allows a shared process survives in one, and `retry` answers each other
/// run. `dry` answers the dry run of each companion.
fn shared_survivor_with(
    config: &ScheduleConfig,
    dry: impl Fn(usize) -> DryRunResult + Send + Sync + 'static,
    control: impl Fn(usize, &RunRequest) -> Result<Response, LinkFault> + Send + Sync + 'static,
    retry: impl Fn(&RunRequest) -> Response + Send + Sync + 'static,
) -> (Vec<RunRequest>, ScheduleOutcome) {
    let spawner = FakeSpawner::new(script(dry, move |_, run| {
        Ok(if run.shared_pass == SharedPass::IsolatedInRetry {
            shared_pass(run)
        } else {
            retry(run)
        })
    }))
    .with_control(control);
    let mut plan = plan(&["m1"]);
    plan.test_files.push("test/b.test.ts".to_owned());
    let outcome = run_schedule(&spawner, &plan, config).expect("run");
    let runs = spawner.runs().into_iter().map(|(_, run)| run).collect();
    (runs, outcome)
}

/// A run result that survives in a process that `share_process` allowed.
pub(super) fn shared_pass(run: &RunRequest) -> Response {
    let Response::Run(result) = run_result(run, RunStatus::Survived, None) else {
        unreachable!("run_result gives a run result")
    };
    Response::Run(RunResult {
        shared_process: true,
        ..result
    })
}

/// [`shared_survivor_with`] with companions that pass each dry run and each
/// control run.
fn shared_survivor(
    config: &ScheduleConfig,
    retry: impl Fn(&RunRequest) -> Response + Send + Sync + 'static,
) -> (Vec<RunRequest>, MutantOutcome) {
    let (runs, outcome) = shared_survivor_with(
        config,
        |_| two_file_dry(),
        |_, run| Ok(default_control(run)),
        retry,
    );
    (runs, outcome.results["m1"].clone())
}

#[test]
fn a_pass_in_a_shared_process_never_decides_a_mutant() {
    // The retry is the first run with each file alone, so its kill is no
    // disagreement, and its timeout is no survivor.
    for (status, killer, expected) in [
        (RunStatus::Survived, None, MutantStatus::Survived),
        (RunStatus::Killed, Some(B_TEST), MutantStatus::Killed),
        (RunStatus::Timeout, None, MutantStatus::Timeout),
    ] {
        let (runs, result) =
            shared_survivor(&config(1), move |run| run_result(run, status, killer));
        assert_eq!(result.status(), expected);
        assert_eq!(runs.len(), 2, "{expected:?}");
        assert_eq!(runs[0].shared_pass, SharedPass::IsolatedInRetry);
        assert_eq!(runs[1].shared_pass, SharedPass::IsolatedNow);
        assert!(runs[1].timeout_ms >= 2 * runs[0].timeout_ms);
    }
}

/// A transient error, such as a port that is not free, can fail one test of
/// the retry on a loaded host. The control run then passes, so only a repeat
/// with the mutant shows that the mutant causes the error.
#[test]
fn a_slow_error_kill_after_a_shared_pass_must_repeat() {
    for (repeats, expected) in [(true, MutantStatus::Killed), (false, MutantStatus::Flaky)] {
        let retries = AtomicUsize::new(0);
        let (runs, result) = shared_survivor(&config(1), move |run| {
            if repeats || retries.fetch_add(1, Ordering::SeqCst) == 0 {
                super::load_resilience_tests::error_kill(run, B_TEST, 1_000_000.0)
            } else {
                run_result(run, RunStatus::Survived, None)
            }
        });
        assert_eq!(result.status(), expected);
        assert_eq!(runs.len(), 3, "{expected:?}");
    }
}

#[test]
fn an_error_kill_that_the_budget_leaves_unconfirmed_decides_no_mutant() {
    let clock = FakeClock::new();
    let config = budgeted_config(&clock, Duration::from_secs(60));
    let (runs, outcome) = shared_survivor_with(
        &config,
        |_| two_file_dry(),
        move |_, run| {
            if run.mutant_id.is_none() && run.test_ids == [B_TEST] {
                clock.advance(Duration::from_secs(120));
            }
            Ok(default_control(run))
        },
        |run| super::load_resilience_tests::error_kill(run, B_TEST, 1_000_000.0),
    );
    assert_eq!(runs.len(), 2, "the budget leaves no confirmation");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert!(outcome.unretried.is_empty(), "{:?}", outcome.unretried);
}

#[test]
fn a_run_with_no_retry_of_its_survivor_does_not_allow_a_shared_process() {
    let static_run = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m1".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    run_schedule(&static_run, &plan(&["m1"]), &config(1)).expect("run");
    let mut matrix = config(1);
    matrix.flags = matrix.flags.with(ScheduleConfigFlags::KILL_MATRIX);
    let (matrix_runs, _) =
        shared_survivor(&matrix, |run| run_result(run, RunStatus::Survived, None));
    let runs = static_run.runs().into_iter().map(|(_, run)| run);
    for run in runs.chain(matrix_runs) {
        assert_ne!(run.shared_pass, SharedPass::IsolatedInRetry, "{run:?}");
    }
}

#[test]
fn a_pass_in_a_shared_process_stays_pending_when_the_budget_ends_before_the_retry() {
    let clock = FakeClock::new();
    let config = budgeted_config(&clock, Duration::from_millis(150));
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            clock.advance(Duration::from_millis(300));
            Ok(shared_pass(run))
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
    assert_eq!(spawner.runs().len(), 1, "the budget leaves no retry");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert!(outcome.unretried.is_empty(), "{:?}", outcome.unretried);
}

#[test]
fn a_retry_kill_that_its_control_repeats_needs_a_pass_of_the_other_tests() {
    // The kill by b1 stopped the retry, so t1 did not run alone yet.
    for (rest, killer, expected) in [
        (RunStatus::Survived, None, MutantStatus::Survived),
        (RunStatus::Killed, Some(tid("t1")), MutantStatus::Killed),
    ] {
        let (runs, outcome) = shared_survivor_with(
            &config(1),
            |_| two_file_dry(),
            |_, run| {
                Ok(if run.test_ids == [B_TEST] {
                    run_result(run, RunStatus::Killed, Some(B_TEST))
                } else {
                    default_control(run)
                })
            },
            move |run| {
                if run.test_ids.iter().any(|test| test == B_TEST) {
                    run_result(run, RunStatus::Killed, Some(B_TEST))
                } else {
                    run_result(run, rest, killer.as_deref())
                }
            },
        );
        assert_eq!(status(&outcome, "m1"), expected);
        let last = runs.last().expect("a run without b1");
        assert_eq!(last.shared_pass, SharedPass::IsolatedNow);
        assert_eq!(last.test_ids, [tid("t1"), tid("t2")]);
    }
}

#[test]
fn a_retry_kill_whose_control_times_out_is_no_survivor() {
    let (_, outcome) = shared_survivor_with(
        &config(1),
        |_| two_file_dry(),
        |_, run| {
            Ok(if run.test_ids == [B_TEST] {
                run_result(run, RunStatus::Timeout, None)
            } else {
                default_control(run)
            })
        },
        |run| run_result(run, RunStatus::Killed, Some(B_TEST)),
    );
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
}

#[test]
fn a_retry_that_cannot_run_a_test_of_the_first_run_is_no_survivor() {
    let (_, outcome) = shared_survivor_with(
        &config(1),
        |companion| {
            let mut dry = two_file_dry();
            if companion > 0 {
                let test = dry.tests.last_mut().expect("b1");
                test.status = TestStatus::Fail;
            }
            dry
        },
        |_, run| Ok(default_control(run)),
        |run| run_result(run, RunStatus::Survived, None),
    );
    assert_eq!(status(&outcome, "m1"), MutantStatus::RuntimeError);
}
