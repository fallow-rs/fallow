//! The load check of a timeout (issue #5527): a fast control run of the same
//! tests with no active mutant makes a timeout final with no retry.

use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;

/// A passing control run that takes `duration_ms`.
fn control_of(run: &RunRequest, duration_ms: f64) -> Response {
    let Response::Run(result) = passing_control(run) else {
        unreachable!("passing_control gives a run response")
    };
    Response::Run(RunResult {
        duration_ms: Some(duration_ms),
        ..result
    })
}

/// The control runs of the load check. The self-check of the run path is a
/// control run too, but it runs with no bail, so that it names each failing
/// test.
fn load_checks(spawner: &FakeSpawner) -> Vec<(usize, RunRequest)> {
    spawner
        .controls()
        .into_iter()
        .filter(|(_, run)| run.bail)
        .collect()
}

/// `spawner` with `check` as the answer of each load check. The self-check
/// passes.
fn with_load_check(
    spawner: FakeSpawner,
    check: impl Fn(&RunRequest) -> Result<Response, LinkFault> + Send + Sync + 'static,
) -> FakeSpawner {
    spawner.with_control(move |_, run| {
        if run.bail {
            check(run)
        } else {
            Ok(passing_control(run))
        }
    })
}

/// m1 (covered by t1 only, `timeout_ms` 5003) times out in the first
/// companion and survives in each later one.
fn timeout_then_survived() -> FakeSpawner {
    FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Timeout, None)
            } else {
                run_result(run, RunStatus::Survived, None)
            })
        },
    ))
}

#[test]
fn a_timeout_with_a_fast_control_run_is_final_with_no_retry() {
    let spawner = with_load_check(timeout_then_survived(), |run| Ok(passing_control(run)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert!(
        !outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(spawner.runs().len(), 1, "no doubled retry");
    let controls = load_checks(&spawner);
    assert_eq!(controls.len(), 1);
    let (index, control) = &controls[0];
    assert_eq!(
        *index, 0,
        "the control runs on the companion of the timeout"
    );
    assert_eq!(control.test_ids, vec![tid("t1")]);
    assert_eq!(control.timeout_ms, 5003, "the timeout of the mutant run");
    assert_eq!(control.loop_budget_ms, None);
}

#[test]
fn a_timeout_with_a_slow_control_run_gets_the_doubled_retry() {
    let spawner = with_load_check(timeout_then_survived(), |run| Ok(control_of(run, 2600.0)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(
        status(&outcome, "m1"),
        MutantStatus::Survived,
        "a control run of more than half the timeout shows a loaded host"
    );
    let runs = spawner.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].1.timeout_ms, 2 * runs[0].1.timeout_ms);
}

#[test]
fn a_control_run_of_half_the_timeout_still_settles() {
    let spawner = with_load_check(timeout_then_survived(), |run| Ok(control_of(run, 2501.0)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert_eq!(spawner.runs().len(), 1);
}

#[test]
fn a_timeout_whose_control_run_does_not_pass_gets_the_doubled_retry() {
    for control in [
        RunStatus::Killed,
        RunStatus::Timeout,
        RunStatus::RuntimeError,
    ] {
        let spawner = with_load_check(timeout_then_survived(), move |run| {
            Ok(run_result(run, control, Some(&tid("t1"))))
        });
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
        assert_eq!(
            status(&outcome, "m1"),
            MutantStatus::Survived,
            "{control:?}"
        );
        assert_eq!(spawner.runs().len(), 3, "{control:?}");
    }
}

#[test]
fn a_control_run_with_no_result_gets_the_doubled_retry_in_a_new_companion() {
    let spawner = with_load_check(timeout_then_survived(), |_| Err(LinkFault::Timeout));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    let runs = spawner.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].0, 1);
}

#[test]
fn a_watchdog_timeout_gets_no_load_check_in_the_first_pass() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            if index == 0 {
                Err(LinkFault::Timeout)
            } else {
                Ok(run_result(run, RunStatus::Timeout, None))
            }
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert!(
        outcome.results["m1"]
            .flags
            .contains(MutantOutcomeFlags::RETRIED)
    );
    assert!(
        load_checks(&spawner).iter().all(|(index, _)| *index > 0),
        "the watchdog ended the companion, so the first pass runs no load check"
    );
}

#[test]
fn a_watchdog_timeout_in_each_run_marks_each_attempt() {
    let spawner = FakeSpawner::new(script(|_| standard_dry(), |_, _| Err(LinkFault::Timeout)));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    let result = &outcome.results["m1"];
    assert_eq!(result.status(), MutantStatus::Timeout);
    let marks: Vec<bool> = result
        .attempts
        .iter()
        .map(|attempt| attempt.watchdog)
        .collect();
    assert_eq!(marks, [true, true]);
}

#[test]
fn a_test_timeout_of_the_runner_is_no_watchdog_timeout() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    let result = &outcome.results["m1"];
    assert_eq!(result.status(), MutantStatus::Timeout);
    assert!(result.flags.contains(MutantOutcomeFlags::RETRIED));
    assert!(result.attempts.iter().all(|attempt| !attempt.watchdog));
}

#[test]
fn a_timeout_in_the_retry_phase_runs_no_control() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |index, run| {
            Ok(if index == 0 {
                run_result(run, RunStatus::Survived, None)
            } else {
                run_result(run, RunStatus::Timeout, None)
            })
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Survived);
    assert!(
        load_checks(&spawner).is_empty(),
        "a retry is the last attempt, so a control run decides nothing"
    );
}

#[test]
fn a_settled_loop_timeout_runs_no_control() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| {
            let Response::Run(result) = run_result(run, RunStatus::Timeout, None) else {
                unreachable!("run_result gives a run response")
            };
            Ok(Response::Run(RunResult {
                loop_timeout: true,
                ..result
            }))
        },
    ));
    let outcome = run_schedule(&spawner, &plan(&["m2"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m2"), MutantStatus::Timeout);
    assert!(load_checks(&spawner).is_empty());
}

#[test]
fn an_ended_time_budget_runs_no_control_after_a_timeout() {
    let clock = FakeClock::new();
    let run_clock = Arc::clone(&clock);
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        move |_, run| {
            run_clock.advance(Duration::from_millis(300));
            Ok(run_result(run, RunStatus::Timeout, None))
        },
    ));
    let config = budgeted_config(&clock, Duration::from_millis(150));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert!(load_checks(&spawner).is_empty());
    assert_eq!(outcome.unretried, vec!["m1".to_owned()]);
}

#[test]
fn a_fast_control_run_that_did_not_run_each_test_gets_the_doubled_retry() {
    let incomplete: [fn(RunResult) -> RunResult; 3] = [
        |result| RunResult {
            tests_executed: 0,
            tests: Vec::new(),
            ..result
        },
        |result| RunResult {
            switch_visit: None,
            mutant_id: Some("m1".to_owned()),
            ..result
        },
        |result| RunResult {
            unhandled_errors: vec![UnhandledError {
                origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                message: "boom".to_owned(),
                file: None,
            }],
            ..result
        },
    ];
    for (case, change) in incomplete.into_iter().enumerate() {
        let spawner = with_load_check(timeout_then_survived(), move |run| {
            let Response::Run(result) = passing_control(run) else {
                unreachable!("passing_control gives a run response")
            };
            Ok(Response::Run(change(result)))
        });
        let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
        assert_eq!(
            status(&outcome, "m1"),
            MutantStatus::Survived,
            "case {case}"
        );
        assert_eq!(spawner.runs().len(), 3, "case {case}");
    }
}
