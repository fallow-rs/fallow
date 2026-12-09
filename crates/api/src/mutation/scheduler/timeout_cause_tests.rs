//! The cause of a `timeout` status: the loop check of the mutant switch or a
//! clock (issue #5994).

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
    assert!(outcome.results["m1"].retried);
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
    assert!(outcome.results["m2"].retried);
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
