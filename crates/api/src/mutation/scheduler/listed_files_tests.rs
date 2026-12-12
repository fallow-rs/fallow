use super::*;

/// The `options.test_files` of each `init` request, in spawn order.
fn init_test_files(spawner: &FakeSpawner) -> Vec<(usize, Vec<String>)> {
    spawner
        .log
        .lock()
        .expect("log")
        .iter()
        .filter_map(|(index, request)| match request {
            Request::Init(init) => Some((*index, init.options.test_files.clone())),
            _ => None,
        })
        .collect()
}

fn run_with_runner(runner: &str) -> Vec<(usize, Vec<String>)> {
    let spawner = FakeSpawner::new(script(
        |_| standard_dry(),
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let mut config = config(2);
    runner.clone_into(&mut config.init.runner);
    run_schedule(&spawner, &plan(&["m1", "m2"]), &config).expect("run");
    init_test_files(&spawner)
}

/// A glob runner lists its test files one time for each run (issue #6281).
/// Each later companion gets the list of the first companion, so it does not
/// glob the project again.
#[test]
fn later_glob_runner_companions_get_the_test_files_of_the_first() {
    let listed = vec!["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()];
    for runner in ["bun-test", "node-test"] {
        let inits = run_with_runner(runner);
        assert!(inits.len() > 1, "{runner}: more than one companion starts");
        assert_eq!(
            inits[0],
            (0, Vec::new()),
            "{runner}: the first companion globs"
        );
        for (index, files) in &inits[1..] {
            assert_eq!(files, &listed, "{runner}: companion {index}");
        }
    }
}

/// Vitest selects its test files with its own configuration, so each
/// companion gets no list.
#[test]
fn vitest_companions_get_no_test_files() {
    let inits = run_with_runner("vitest");
    assert!(inits.len() > 1);
    assert!(inits.iter().all(|(_, files)| files.is_empty()), "{inits:?}");
}
