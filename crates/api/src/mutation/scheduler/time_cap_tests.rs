//! The cap of test time of one mutant and the cheapest-first order (issue
//! #5501).

use super::*;

/// t1 (2 ms), t2 (50 ms) and t3 (100 ms) hit m1. Only t1 hits m2.
fn wide_dry() -> DryRunResult {
    DryRunResult {
        tests: vec![
            test("t1", 2.0, TestStatus::Pass),
            test("t2", 50.0, TestStatus::Pass),
            test("t3", 100.0, TestStatus::Pass),
        ],
        hits: BTreeMap::from([
            (tid("t1"), vec!["m1".to_owned(), "m2".to_owned()]),
            (tid("t2"), vec!["m1".to_owned()]),
            (tid("t3"), vec!["m1".to_owned()]),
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

#[test]
fn a_mutant_over_the_cap_with_no_kill_is_pending_and_gets_no_retry() {
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Survived, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(runs_of(&spawner, "m1"), [vec![tid("t1"), tid("t2")]]);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Pending);
    assert!(!outcome.results["m1"].retried);
    assert_eq!(
        outcome.capped.get("m1"),
        Some(&CappedMutant {
            covering_tests: 3,
            tests_run: 2,
            estimated_test_ms: 228,
        })
    );
    assert_eq!(
        outcome.results["m1"].covering_tests,
        [tid("t1"), tid("t2"), tid("t3")],
        "the report lists each covering test"
    );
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
    let spawner = FakeSpawner::new(script(
        |_| wide_dry(),
        |_, run| Ok(run_result(run, RunStatus::Timeout, None)),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m1"]), &capped_config()).expect("run");
    assert_eq!(status(&outcome, "m1"), MutantStatus::Timeout);
    assert_eq!(
        runs_of(&spawner, "m1"),
        [vec![tid("t1"), tid("t2")], vec![tid("t1"), tid("t2")]],
        "the retry with a doubled timeout runs the kept tests"
    );
    assert_eq!(
        outcome.results["m1"].covering_tests,
        [tid("t1"), tid("t2"), tid("t3")]
    );
    assert!(outcome.capped.is_empty(), "a timeout is no cap pending");
}

#[test]
fn a_runner_without_a_test_filter_keeps_whole_test_files() {
    // t1, t2 and t3 are in one file. The runner runs whole files, so the
    // cap cannot cut inside the file, and m1 runs each covering test.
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
