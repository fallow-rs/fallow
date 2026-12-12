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
fn the_first_run_of_a_static_mutant_asks_for_runs_of_each_file_alone() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m1".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(outcome.results["m1"].status, MutantStatus::Survived);
    assert_eq!(isolate_flags(&spawner, "m1"), [true]);
}

#[test]
fn a_retry_kill_in_runs_of_each_file_alone_is_a_kill() {
    let isolated_kill = retried_m1(
        |run| Ok(run_result(run, RunStatus::Survived, None)),
        |run| {
            let Response::Run(result) = run_result(run, RunStatus::Killed, Some(&tid("t1"))) else {
                unreachable!("run_result gives a run result")
            };
            Ok(Response::Run(RunResult {
                isolated_after_pass: true,
                ..result
            }))
        },
    );
    assert_eq!(isolated_kill.status, MutantStatus::Killed);
    assert!(isolated_kill.retried);
}
