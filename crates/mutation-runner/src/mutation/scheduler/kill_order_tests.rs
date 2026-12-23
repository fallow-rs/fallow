//! The test order of a mutant run: the killers of the same function and file
//! first (issue #5500).

use super::*;

/// t1, t2 and t3 hit each mutant. t3 is the slowest and the only test that
/// can fail.
fn wide_dry() -> DryRunResult {
    let ids = ["m1", "m2", "m3"].map(str::to_owned).to_vec();
    DryRunResult {
        tests: vec![
            test("t1", 2.0, TestStatus::Pass),
            test("t2", 50.0, TestStatus::Pass),
            test("t3", 100.0, TestStatus::Pass),
        ],
        hits: BTreeMap::from([
            (tid("t1"), ids.clone()),
            (tid("t2"), ids.clone()),
            (tid("t3"), ids),
        ]),
        ..standard_dry()
    }
}

/// `killer` kills each mutant in `killed` when the run executes it. Each
/// other run survives.
fn kills_with(
    killer: &'static str,
    killed: &'static [&'static str],
) -> impl Fn(usize, &RunRequest) -> Result<Response, LinkFault> + Send + Sync + 'static {
    move |_, run| {
        let target = run
            .mutant_id
            .as_deref()
            .is_some_and(|id| killed.contains(&id));
        Ok(if target && run.test_ids.contains(&tid(killer)) {
            run_result(run, RunStatus::Killed, Some(&tid(killer)))
        } else {
            run_result(run, RunStatus::Survived, None)
        })
    }
}

/// The tests of the first run of `id`.
fn first_run_tests(spawner: &FakeSpawner, id: &str) -> Vec<String> {
    spawner
        .runs()
        .into_iter()
        .find(|(_, run)| run.mutant_id.as_deref() == Some(id))
        .map(|(_, run)| run.test_ids)
        .expect("the mutant ran")
}

/// A plan of `ids` in `src/a.ts`, each in the function that starts at the
/// given line.
fn plan_in_functions(ids: &[(&str, Option<u32>)]) -> SchedulePlan {
    let mut plan = plan(&ids.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    for (mutant, (_, function)) in plan.mutants.iter_mut().zip(ids) {
        mutant.function = *function;
    }
    plan
}

#[test]
fn the_killer_of_an_earlier_mutant_of_the_function_runs_first() {
    let spawner = FakeSpawner::new(script(|_| wide_dry(), kills_with("t3", &["m1", "m2"])));
    let outcome = run_schedule(
        &spawner,
        &plan_in_functions(&[("m1", Some(1)), ("m2", Some(1))]),
        &config(1),
    )
    .expect("run");
    assert_eq!(
        first_run_tests(&spawner, "m1"),
        [tid("t1"), tid("t2"), tid("t3")],
        "with no kill yet the order is fastest first"
    );
    assert_eq!(
        first_run_tests(&spawner, "m2"),
        [tid("t3"), tid("t1"), tid("t2")],
        "t3 killed m1, a mutant of the same function"
    );
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    assert_eq!(outcome.results["m2"].killed_by().cloned(), Some(tid("t3")));
}

#[test]
fn a_killer_of_the_same_file_runs_first_when_the_function_has_no_killer() {
    let spawner = FakeSpawner::new(script(|_| wide_dry(), kills_with("t3", &["m1", "m2"])));
    run_schedule(
        &spawner,
        &plan_in_functions(&[("m1", Some(1)), ("m2", Some(9))]),
        &config(1),
    )
    .expect("run");
    assert_eq!(first_run_tests(&spawner, "m2")[0], tid("t3"));
}

#[test]
fn a_killer_of_the_function_runs_before_a_killer_of_the_file() {
    // t2 kills m1 (function 9), t3 kills m2 (function 1). m3 is in
    // function 1, so t3 comes first and t2 next.
    let run = |_: usize, run: &RunRequest| {
        let killer = match run.mutant_id.as_deref() {
            Some("m1") => "t2",
            Some("m2") => "t3",
            _ => return Ok(run_result(run, RunStatus::Survived, None)),
        };
        Ok(if run.test_ids.contains(&tid(killer)) {
            run_result(run, RunStatus::Killed, Some(&tid(killer)))
        } else {
            run_result(run, RunStatus::Survived, None)
        })
    };
    let spawner = FakeSpawner::new(script(|_| wide_dry(), run));
    run_schedule(
        &spawner,
        &plan_in_functions(&[("m1", Some(9)), ("m2", Some(1)), ("m3", Some(1))]),
        &config(1),
    )
    .expect("run");
    assert_eq!(
        first_run_tests(&spawner, "m3"),
        [tid("t3"), tid("t2"), tid("t1")]
    );
}

#[test]
fn a_survivor_still_runs_each_covering_test() {
    let spawner = FakeSpawner::new(script(|_| wide_dry(), kills_with("t3", &["m1"])));
    let outcome = run_schedule(
        &spawner,
        &plan_in_functions(&[("m1", Some(1)), ("m2", Some(1))]),
        &config(1),
    )
    .expect("run");
    let mut tests = first_run_tests(&spawner, "m2");
    assert_eq!(tests[0], tid("t3"));
    tests.sort();
    assert_eq!(tests, [tid("t1"), tid("t2"), tid("t3")]);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Survived);
    assert_eq!(
        outcome.results["m2"].covering_tests,
        [tid("t1"), tid("t2"), tid("t3")]
    );
}

#[test]
fn the_kill_matrix_keeps_the_fastest_first_order() {
    let spawner = FakeSpawner::new(script(|_| wide_dry(), kills_with("t3", &["m1", "m2"])));
    let mut matrix = config(1);
    matrix.flags = matrix
        .flags
        .with(crate::mutation::scheduler::ScheduleConfigFlags::KILL_MATRIX);
    run_schedule(
        &spawner,
        &plan_in_functions(&[("m1", Some(1)), ("m2", Some(1))]),
        &matrix,
    )
    .expect("run");
    assert_eq!(
        first_run_tests(&spawner, "m2"),
        [tid("t1"), tid("t2"), tid("t3")]
    );
}
