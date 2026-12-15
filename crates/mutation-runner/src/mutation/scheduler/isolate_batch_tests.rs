//! The runs that ask the companion to run each test file alone after a
//! process of more files passed (issue #6280).

use super::*;

/// The `isolate_passing_batches` value of each run of `id`, in run order.
fn isolate_flags(spawner: &FakeSpawner, id: &str) -> Vec<bool> {
    spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some(id))
        .map(|(_, run)| run.isolate_passing_batches)
        .collect()
}

#[test]
fn only_the_retry_of_a_survivor_asks_for_runs_of_each_file_alone() {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(outcome.results["m1"].status, MutantStatus::Survived);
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
    assert_eq!(outcome.results["m1"].status, MutantStatus::Survived);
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
    assert_eq!(result.status, MutantStatus::Killed);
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
    assert_eq!(result.status, MutantStatus::Survived);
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
        .find(|(_, run)| run.isolate_passing_batches)
        .expect("the retry of the survivor");
    assert!(
        waits[index].as_millis() > 2 * u128::from(retry.timeout_ms),
        "{waits:?} for a timeout of {} ms",
        retry.timeout_ms
    );
}
