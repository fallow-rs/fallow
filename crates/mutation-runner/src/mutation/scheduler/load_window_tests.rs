//! The retry of a watchdog timeout gets a window from a control run that
//! measures the host (issue #5561).

use super::*;

/// m1 (covered by t1, `timeout_ms` 5003) gets no result before the
/// watchdog in the first companion. A later run kills it when its
/// `timeout_ms` is at least `needed_ms`, as a run on a loaded host does.
/// Each other run gets no result.
fn watchdog_then_kill_in(needed_ms: u64) -> FakeSpawner {
    FakeSpawner::new(script(
        |_| standard_dry(),
        move |index, run| {
            if index > 0 && run.timeout_ms >= needed_ms {
                Ok(run_result(run, RunStatus::Killed, Some(&tid("t1"))))
            } else {
                Err(LinkFault::Timeout)
            }
        },
    ))
}

/// A passing control run of `duration_ms`.
fn control_in(duration_ms: f64) -> impl Fn(usize, &RunRequest) -> Result<Response, LinkFault> {
    move |_, run| {
        let Response::Run(result) = passing_control(run) else {
            unreachable!("passing_control gives a run response")
        };
        Ok(Response::Run(RunResult {
            duration_ms: Some(duration_ms),
            ..result
        }))
    }
}

#[test]
fn a_slow_control_run_widens_the_retry_of_a_watchdog_timeout() {
    let spawner = watchdog_then_kill_in(30_000).with_control(control_in(20_000.0));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    let runs = spawner.runs();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1].1.timeout_ms, 2 * (30_000 + 5000));
    let controls = spawner.controls();
    let retry_controls: Vec<_> = controls.iter().filter(|(index, _)| *index > 0).collect();
    assert_eq!(retry_controls.len(), 1, "one control run before the retry");
    assert!(
        retry_controls[0].1.timeout_ms > runs[1].1.timeout_ms,
        "the control run has the wide window"
    );
}

#[test]
fn a_fast_control_run_keeps_the_doubled_retry_of_a_watchdog_timeout() {
    // t1 takes 2 ms in the dry run, so a control run of 2 ms shows no load.
    let spawner = watchdog_then_kill_in(30_000).with_control(control_in(2.0));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    let runs = spawner.runs();
    assert_eq!(runs[1].1.timeout_ms, 2 * runs[0].1.timeout_ms);
}

#[test]
fn a_control_run_with_no_result_keeps_the_doubled_retry_of_a_watchdog_timeout() {
    let spawner = watchdog_then_kill_in(30_000).with_control(|index, run| {
        if index > 0 {
            Err(LinkFault::Timeout)
        } else {
            Ok(passing_control(run))
        }
    });
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    let runs = spawner.runs();
    assert_eq!(runs[1].1.timeout_ms, 2 * runs[0].1.timeout_ms);
}

#[test]
fn the_retry_of_a_test_timeout_runs_no_control_run() {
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
    run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    let retry_controls = spawner
        .controls()
        .into_iter()
        .filter(|(index, _)| *index > 0)
        .count();
    assert_eq!(retry_controls, 0);
}

#[test]
fn the_widened_watchdog_stays_inside_the_time_budget() {
    let clock = FakeClock::new();
    let config = budgeted_config(&clock, Duration::from_secs(40));
    let spawner = watchdog_then_kill_in(1_000_000).with_control(control_in(60_000.0));
    let waits = Arc::clone(&spawner.waits);
    run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
    let waits = waits.lock().expect("waits").clone();
    assert_eq!(waits.len(), 2);
    assert!(
        waits[1] <= Duration::from_secs(40),
        "the retry watchdog {:?} ends at the deadline",
        waits[1]
    );
    assert!(waits[1] > Duration::from_millis(2 * 5003 + 2000));
}

#[test]
fn the_retry_window_gets_only_the_budget_that_the_control_run_left() {
    let clock = FakeClock::new();
    let config = budgeted_config(&clock, Duration::from_secs(40));
    let control_clock = Arc::clone(&clock);
    let spawner = watchdog_then_kill_in(1_000_000).with_control(move |index, run| {
        if index > 0 && run.bail {
            control_clock.advance(Duration::from_secs(30));
        }
        control_in(30_000.0)(index, run)
    });
    let waits = Arc::clone(&spawner.waits);
    run_schedule(&spawner, &plan(&["m1"]), &config).expect("run");
    let waits = waits.lock().expect("waits").clone();
    assert_eq!(
        waits[1],
        Duration::from_millis(2 * 5003 + 2000),
        "10 s are left after the control run, so the retry keeps the doubled window"
    );
}

#[test]
fn a_control_run_with_an_absurd_duration_gives_the_widest_window() {
    let spawner = watchdog_then_kill_in(1_000_000).with_control(control_in(1e30));
    let waits = Arc::clone(&spawner.waits);
    run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    let waits = waits.lock().expect("waits").clone();
    assert_eq!(waits[1], Duration::from_millis(8 * (2 * 5003 + 2000)));
}

#[test]
fn a_worker_whose_reload_restarts_the_companion_skips_the_control_run_after_the_first() {
    let caps = Capabilities {
        hot_switch: false,
        ..VITEST_CAPS
    };
    let spawner = FakeSpawner::new(move |_, request| match request {
        Request::Init(_) => Ok(ready(caps, "5.0.4")),
        Request::DryRun { .. } => Ok(Response::DryRun(standard_dry())),
        Request::Run(_) => Err(LinkFault::Timeout),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::RestartRequired,
        })),
        Request::Shutdown
        | Request::Replay(_)
        | Request::Record { .. }
        | Request::Adopt(_)
        | Request::CheckWorkers(_)
        | Request::ListUnselected { .. } => Err(LinkFault::Protocol("no response".to_owned())),
    });
    run_schedule(&spawner, &plan(&["m1", "m2"]), &config(1)).expect("run");
    // Each mutant run needs a new companion: the watchdog or a reload ends
    // the one before. The control run before the first retry adds one
    // companion and shows that a reload restarts it. The second retry runs
    // no control run, so it adds none.
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 7);
}
