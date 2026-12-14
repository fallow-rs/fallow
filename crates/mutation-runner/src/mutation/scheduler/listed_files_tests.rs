use std::borrow::Cow;

use super::*;

const LISTED: [&str; 2] = ["test/a.test.ts", "test/b.test.ts"];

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

/// The dry run of one requested file: the standard tests, moved to that file.
fn dry_of(request: &Request) -> DryRunResult {
    let Request::DryRun { test_files } = request else {
        unreachable!("only a dry run asks for test files")
    };
    let file = test_files.first().map_or("test/a.test.ts", String::as_str);
    let moved = |id: &str| id.replacen("test/a.test.ts", file, 1);
    let mut dry = standard_dry();
    for test in &mut dry.tests {
        test.test_id = moved(&test.test_id);
        file.clone_into(&mut test.file);
    }
    dry.hits = dry
        .hits
        .into_iter()
        .map(|(id, hits)| (moved(&id), hits))
        .collect();
    dry
}

/// Two runner-known test files make the dry run start two companions.
fn run_with_runner(runner: &str) -> Vec<(usize, Vec<String>)> {
    let spawner = FakeSpawner::new(|index, request| match request {
        Request::DryRun { .. } => Ok(Response::DryRun(dry_of(request))),
        Request::Run(run) => {
            let killer = run.test_ids.first().map(String::as_str);
            Ok(run_result(run, RunStatus::Killed, killer))
        }
        _ => script(|_| standard_dry(), |_, run| Ok(passing_control(run)))(index, request),
    });
    let mut plan = plan(&["m1", "m2"]);
    plan.test_files = LISTED.map(str::to_owned).to_vec();
    let mut config = config(2);
    runner.clone_into(&mut config.init.runner);
    run_schedule(&spawner, &plan, &config).expect("run");
    init_test_files(&spawner)
}

/// A glob runner lists its test files one time for each run (issue #6281).
/// Each later companion gets the list of the first companion, so it does not
/// glob the project again.
#[test]
fn later_glob_runner_companions_get_the_test_files_of_the_first() {
    for runner in ["bun-test", "node-test"] {
        let inits = run_with_runner(runner);
        assert!(inits.len() > 1, "{runner}: more than one companion starts");
        assert_eq!(
            inits[0],
            (0, Vec::new()),
            "{runner}: the first companion globs"
        );
        for (index, files) in &inits[1..] {
            assert_eq!(files, &LISTED, "{runner}: companion {index}");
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

fn ready_with(files: &[&str]) -> Ready {
    let Response::Ready(mut ready) = ready(VITEST_CAPS, "1.4.3") else {
        unreachable!("ready gives a ready response")
    };
    ready.test_files = files.iter().map(|file| (*file).to_owned()).collect();
    ready
}

/// The shared list replaces the extra files, keeps a list that the caller
/// set, and needs a started companion with test files.
#[test]
fn the_shared_list_needs_a_ready_list_and_keeps_a_caller_list() {
    let mut base = config(2);
    "bun-test".clone_into(&mut base.init.runner);
    base.init.options.extra_test_files = vec!["test/a.test.ts".to_owned()];
    let shared = with_listed_test_files(&base, Some(&ready_with(&LISTED)));
    assert_eq!(shared.init.options.test_files, LISTED);
    assert!(shared.init.options.extra_test_files.is_empty());

    for ready in [None, Some(ready_with(&[]))] {
        let kept = with_listed_test_files(&base, ready.as_ref());
        assert!(matches!(kept, Cow::Borrowed(_)), "{ready:?}");
    }

    let mut caller = base.clone();
    caller.init.options.test_files = vec!["test/a.test.ts".to_owned()];
    let kept = with_listed_test_files(&caller, Some(&ready_with(&LISTED)));
    assert_eq!(kept.init.options.test_files, ["test/a.test.ts"]);
}
