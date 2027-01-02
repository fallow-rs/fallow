use super::super::super::protocol::{RunWorkerMode, WorkersChecked};
use super::*;

const FILES: [&str; 3] = ["test/a.test.ts", "test/b.test.ts", "test/c.test.ts"];
/// The mutants that only `a::t1` covers: enough jobs for a check.
const SHARED_SET: [&str; 4] = ["m0", "m1", "m2", "m3"];
/// The mutant that only `b::u1` covers: too few jobs for a check.
const RARE_SET: &str = "m4";
/// The mutants that only `c::v1` covers: a second set with a check.
const OTHER_SET: [&str; 3] = ["m5", "m6", "m7"];

const CHECKING_CAPS: Capabilities = Capabilities {
    worker_check: true,
    ..VITEST_CAPS
};

fn test_of(file: &str, id: &str) -> DryTest {
    DryTest {
        index: None,
        test_id: format!("{file}::{id}"),
        file: file.to_owned(),
        duration_ms: Some(5.0),
        status: TestStatus::Pass,
        failure_kind: None,
        message: None,
    }
}

/// The setup time of each test file in the dry run. A run in a shared or
/// reused worker saves at most this time, so a first check of a set with a
/// few jobs pays back.
const SLOW_SETUP_MS: f64 = 100.0;

/// The dry run of `files` with `setup_ms` for each file. With `idle_test`,
/// `a` has a second test that no mutant reaches, so the survivor retry of a
/// mutant of `a` runs more tests than its first run.
fn dry_with(files: &[String], setup_ms: f64, idle_test: bool) -> DryRunResult {
    let mut dry = DryRunResult {
        tests: Vec::new(),
        hits: BTreeMap::new(),
        static_hits: Vec::new(),
        file_hits: None,
        unhandled_errors: Vec::new(),
        unloaded_paths: Vec::new(),
        file_setup_ms: BTreeMap::new(),
        duplicate_test_ids: Vec::new(),
        incomplete_files: Vec::new(),
    };
    for file in files {
        let (id, hits): (&str, Vec<&str>) = match file.as_str() {
            "test/a.test.ts" => ("t1", SHARED_SET.to_vec()),
            "test/b.test.ts" => ("u1", vec![RARE_SET]),
            _ => ("v1", OTHER_SET.to_vec()),
        };
        let test = test_of(file, id);
        dry.hits.insert(
            test.test_id.clone(),
            hits.iter().map(|hit| (*hit).to_owned()).collect(),
        );
        dry.file_setup_ms.insert(file.clone(), setup_ms);
        dry.tests.push(test);
        if idle_test && file == "test/a.test.ts" {
            dry.tests.push(test_of(file, "t2"));
        }
    }
    dry
}

fn dry_of(files: &[String]) -> DryRunResult {
    dry_with(files, SLOW_SETUP_MS, false)
}

/// A companion with the `worker_check` capability. `check` answers each
/// `check_workers` request.
fn checking_spawner(
    check: impl Fn(&[String]) -> Result<Response, LinkFault> + Send + Sync + 'static,
) -> FakeSpawner {
    checking_spawner_with(dry_of, check)
}

/// [`checking_spawner`] with the dry run that `dry` gives.
fn checking_spawner_with(
    dry: fn(&[String]) -> DryRunResult,
    check: impl Fn(&[String]) -> Result<Response, LinkFault> + Send + Sync + 'static,
) -> FakeSpawner {
    FakeSpawner::new(move |_, request| match request {
        Request::Init(_) => {
            let Response::Ready(mut ready) = ready(CHECKING_CAPS, "5.0.4") else {
                unreachable!("ready gives a ready response");
            };
            ready.test_files = FILES.map(str::to_owned).to_vec();
            Ok(Response::Ready(ready))
        }
        Request::DryRun { test_files } => Ok(Response::DryRun(dry(test_files))),
        Request::CheckWorkers(body) => check(&body.test_ids),
        Request::Run(run) => Ok(run_result(run, RunStatus::Survived, None)),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Noop,
        })),
        Request::Shutdown
        | Request::Replay(_)
        | Request::Record { .. }
        | Request::Adopt(_)
        | Request::ListUnselected { .. } => Err(LinkFault::Protocol("no response".to_owned())),
    })
}

const fn checked(mode: RunWorkerMode) -> Response {
    Response::WorkersChecked(WorkersChecked { worker_mode: mode })
}

fn checking_plan() -> SchedulePlan {
    let ids: Vec<&str> = SHARED_SET
        .iter()
        .copied()
        .chain([RARE_SET])
        .chain(OTHER_SET)
        .collect();
    SchedulePlan {
        test_files: FILES.map(str::to_owned).to_vec(),
        file_test_files: BTreeMap::from([(
            "src/a.ts".to_owned(),
            FILES.map(str::to_owned).to_vec(),
        )]),
        ..plan(&ids)
    }
}

/// The `check_workers` requests, as the test ids of each.
fn checks(spawner: &FakeSpawner) -> Vec<Vec<String>> {
    spawner
        .log
        .lock()
        .expect("log")
        .iter()
        .filter_map(|(_, request)| match request {
            Request::CheckWorkers(body) => Some(body.test_ids.clone()),
            _ => None,
        })
        .collect()
}

/// The worker mode of the mutant runs of `mutant`.
fn modes_of(spawner: &FakeSpawner, mutant: &str) -> Vec<Option<RunWorkerMode>> {
    spawner
        .runs()
        .iter()
        .filter(|(_, run)| run.mutant_id.as_deref() == Some(mutant))
        .map(|(_, run)| run.worker_mode)
        .collect()
}

fn verdicts(outcome: &ScheduleOutcome) -> Vec<(String, MutantStatus)> {
    let mut verdicts: Vec<_> = outcome
        .results
        .iter()
        .map(|(id, result)| (id.clone(), result.status()))
        .collect();
    verdicts.sort();
    verdicts
}

#[test]
fn a_test_set_of_enough_jobs_gets_one_check_and_its_runs_use_the_mode() {
    let spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    assert_eq!(
        checks(&spawner),
        vec![vec![
            "test/a.test.ts::t1".to_owned(),
            "test/c.test.ts::v1".to_owned()
        ]],
        "one check holds each set with enough jobs"
    );
    for mutant in SHARED_SET {
        let modes = modes_of(&spawner, mutant);
        assert!(!modes.is_empty(), "{mutant} ran");
        assert!(
            modes
                .iter()
                .all(|mode| *mode == Some(RunWorkerMode::Reused)),
            "{mutant}: {modes:?}"
        );
    }
    assert!(
        modes_of(&spawner, RARE_SET).iter().all(Option::is_none),
        "a set of one job gets no check and no mode"
    );
}

#[test]
fn a_reused_screen_gets_time_to_confirm_or_starts_isolated() {
    let isolated = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    let reused = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    for spawner in [&isolated, &reused] {
        run_schedule(spawner, &checking_plan(), &config(1)).expect("run");
    }
    let plain = isolated.waits.lock().expect("waits").clone();
    let waits = reused.waits.lock().expect("waits").clone();
    let runs = reused.runs();
    assert_eq!(runs.len(), waits.len());
    assert_eq!(waits.len(), plain.len());
    let mut screens = 0;
    for ((_, run), (window, base)) in runs.iter().zip(waits.iter().zip(plain.iter())) {
        if run.worker_mode == Some(RunWorkerMode::Reused)
            && run.shared_pass == SharedPass::IsolatedInRetry
        {
            assert_eq!(*window, *base * 3);
            screens += 1;
        } else {
            assert_eq!(window, base);
        }
    }
    assert!(screens > 0);

    let clock = FakeClock::new();
    let limited = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    let config = budgeted_config(&clock, Duration::from_secs(15));
    run_schedule(&limited, &checking_plan(), &config).expect("run");
    assert!(!checks(&limited).is_empty());
    assert!(
        limited.runs().iter().any(|(_, run)| {
            run.mutant_id.as_deref() == Some("m0") && run.worker_mode.is_none()
        })
    );
}

#[test]
fn an_unanswered_reused_run_reports_its_full_wait() {
    let mut spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    let script = Arc::clone(&spawner.script);
    spawner.script = Arc::new(move |index, request| match request {
        Request::Run(run)
            if run.mutant_id.as_deref() == Some("m0")
                && run.shared_pass == SharedPass::IsolatedInRetry =>
        {
            Err(LinkFault::Timeout)
        }
        other => script(index, other),
    });
    let outcome = run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");
    let runs = spawner.runs();
    let index = runs
        .iter()
        .position(|(_, run)| run.mutant_id.as_deref() == Some("m0"))
        .expect("m0");
    assert_eq!(runs[index].1.worker_mode, Some(RunWorkerMode::Reused));
    let wait = spawner.waits.lock().expect("waits")[index];
    let first = &outcome.results["m0"].attempts[0];
    assert!(first.watchdog);
    assert_eq!(first.duration_ms, u64::try_from(wait.as_millis()).ok());
}

#[test]
fn a_set_that_differs_in_one_worker_keeps_isolated_runs() {
    let spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    assert_eq!(
        checks(&spawner).len(),
        3,
        "the check of both sets, then one check of each set, and no more"
    );
    for mutant in SHARED_SET {
        assert!(modes_of(&spawner, mutant).iter().all(Option::is_none));
    }
}

#[test]
fn a_check_with_no_answer_restarts_the_companion_and_keeps_isolated_runs() {
    let spawner = checking_spawner(|_| Err(LinkFault::Timeout));
    let outcome = run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    assert_eq!(
        checks(&spawner).len(),
        3,
        "the check of both sets, then one check of each set, and no more"
    );
    for mutant in SHARED_SET {
        assert!(modes_of(&spawner, mutant).iter().all(Option::is_none));
    }
    let plain = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    let expected = run_schedule(&plain, &checking_plan(), &config(1)).expect("run");
    assert_eq!(verdicts(&outcome), verdicts(&expected));
    assert!(
        spawner.spawns.load(Ordering::SeqCst) > 1,
        "the companion restarted"
    );
}

#[test]
fn concurrent_workers_check_each_set_one_time() {
    // Each of the 3 companions dry-runs one test file, so a companion can
    // check only the set of its own file.
    let spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Shared)));
    let outcome = run_schedule(&spawner, &checking_plan(), &config(3)).expect("run");

    let mut checked_tests: Vec<String> = checks(&spawner).into_iter().flatten().collect();
    let count = checked_tests.len();
    checked_tests.sort();
    checked_tests.dedup();
    assert_eq!(checked_tests.len(), count, "no test is in two checks");
    for mutant in SHARED_SET.iter().chain(OTHER_SET.iter()) {
        assert!(
            modes_of(&spawner, mutant)
                .iter()
                .all(|mode| matches!(mode, None | Some(RunWorkerMode::Shared))),
            "{mutant}"
        );
    }
    let plain = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    let expected = run_schedule(&plain, &checking_plan(), &config(1)).expect("run");
    assert_eq!(verdicts(&outcome), verdicts(&expected));
}

#[test]
fn a_runner_without_the_capability_gets_no_check() {
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(_) => {
            let Response::Ready(mut ready) = ready(VITEST_CAPS, "5.0.4") else {
                unreachable!("ready gives a ready response");
            };
            ready.test_files = FILES.map(str::to_owned).to_vec();
            Ok(Response::Ready(ready))
        }
        other => (checking_spawner(|_| Ok(checked(RunWorkerMode::Reused))).script)(index, other),
    });
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    assert!(checks(&spawner).is_empty());
    assert!(
        spawner
            .runs()
            .iter()
            .all(|(_, run)| run.worker_mode.is_none())
    );
}

#[test]
fn a_failed_check_of_two_sets_gives_each_set_its_own_check() {
    // The two files differ in one worker, and each passes alone.
    let spawner = checking_spawner(|tests| {
        Ok(checked(if tests.len() > 1 {
            RunWorkerMode::Isolated
        } else {
            RunWorkerMode::Reused
        }))
    });
    let outcome = run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    let mut seen = checks(&spawner);
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(seen.remove(0).len(), 2, "the first check holds both sets");
    seen.sort();
    assert_eq!(
        seen,
        vec![
            vec!["test/a.test.ts::t1".to_owned()],
            vec!["test/c.test.ts::v1".to_owned()]
        ]
    );
    let reused = SHARED_SET
        .iter()
        .chain(OTHER_SET.iter())
        .flat_map(|mutant| modes_of(&spawner, mutant))
        .filter(|mode| *mode == Some(RunWorkerMode::Reused))
        .count();
    assert!(
        reused > 0,
        "the runs after the single checks use their mode"
    );
    let plain = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    let expected = run_schedule(&plain, &checking_plan(), &config(1)).expect("run");
    assert_eq!(verdicts(&outcome), verdicts(&expected));
}

#[test]
fn the_retry_phase_checks_no_set_whose_check_failed() {
    // The survivor retry of a mutant of `a` also runs `a::t2`, so the set of
    // `a` has a test that its failed check did not run.
    let spawner = checking_spawner_with(
        |files| dry_with(files, SLOW_SETUP_MS, true),
        |_| Ok(checked(RunWorkerMode::Isolated)),
    );
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    let seen = checks(&spawner);
    assert_eq!(
        seen.len(),
        3,
        "the check of both sets, then one check of each set: {seen:?}"
    );
    assert!(
        seen.iter()
            .flatten()
            .all(|test| test != "test/a.test.ts::t2"),
        "no check for the retry tests: {seen:?}"
    );
    for mutant in SHARED_SET {
        assert!(modes_of(&spawner, mutant).iter().all(Option::is_none));
    }
}

#[test]
fn the_retry_phase_checks_a_passed_set_again_only_when_a_retry_adds_tests() {
    let spawner = checking_spawner_with(
        |files| dry_with(files, SLOW_SETUP_MS, true),
        |_| Ok(checked(RunWorkerMode::Reused)),
    );
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    let seen = checks(&spawner);
    assert_eq!(
        seen,
        vec![
            vec![
                "test/a.test.ts::t1".to_owned(),
                "test/c.test.ts::v1".to_owned()
            ],
            vec![
                "test/a.test.ts::t1".to_owned(),
                "test/a.test.ts::t2".to_owned()
            ],
        ],
        "the retry phase checks only the set whose retry adds a test"
    );
}

#[test]
fn a_first_check_that_cannot_pay_back_does_not_start() {
    // The tests take 5 ms and each file 1 ms outside its tests: two check
    // rounds cost more than the few runs of a set can save.
    let spawner = checking_spawner_with(
        |files| dry_with(files, 1.0, false),
        |_| Ok(checked(RunWorkerMode::Reused)),
    );
    run_schedule(&spawner, &checking_plan(), &config(1)).expect("run");

    assert!(checks(&spawner).is_empty(), "{:?}", checks(&spawner));
    assert!(
        spawner
            .runs()
            .iter()
            .all(|(_, run)| run.worker_mode.is_none())
    );
}

/// A setup timeout far above the dry-run time of the tests, as with
/// `--setup-timeout 2m`.
const LONG_SETUP: Duration = Duration::from_secs(120);

/// The `timeout_ms` of each `check_workers` request.
fn check_timeouts(spawner: &FakeSpawner) -> Vec<u64> {
    spawner
        .log
        .lock()
        .expect("log")
        .iter()
        .filter_map(|(_, request)| match request {
            Request::CheckWorkers(body) => Some(body.timeout_ms),
            _ => None,
        })
        .collect()
}

#[test]
fn a_check_takes_its_timeout_from_the_dry_run_not_from_the_setup_timeout() {
    let spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    let config = ScheduleConfig {
        runner_timeout: LONG_SETUP,
        ..config(1)
    };
    run_schedule(&spawner, &checking_plan(), &config).expect("run");

    // Two tests of 5 ms: 1.5 x 10 ms + 5,000 ms.
    assert_eq!(check_timeouts(&spawner), vec![5_015]);
    let waits = spawner.check_waits.lock().expect("waits").clone();
    assert_eq!(waits.len(), 1);
    assert!(
        waits[0] < Duration::from_secs(30),
        "the wait comes from the test time and the setup time of the set: {waits:?}"
    );
}

#[test]
fn a_check_that_hangs_ends_at_the_time_budget_and_keeps_its_sets_isolated() {
    let clock = FakeClock::new();
    let start = clock.now();
    let mut spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    spawner.hang_checks = Some(Arc::clone(&clock));
    // One round of the check fits in this budget, two rounds do not.
    let budgeted = ScheduleConfig {
        runner_timeout: LONG_SETUP,
        ..budgeted_config(&clock, Duration::from_secs(15))
    };
    let outcome = run_schedule(&spawner, &checking_plan(), &budgeted).expect("run");

    let elapsed = clock.now().saturating_duration_since(start);
    assert_eq!(
        elapsed,
        Duration::from_secs(15),
        "the check stops at the deadline"
    );
    assert_eq!(
        checks(&spawner).len(),
        1,
        "no check starts after the deadline"
    );
    assert!(
        spawner
            .runs()
            .iter()
            .all(|(_, run)| run.worker_mode.is_none()),
        "a set whose check did not end runs isolated"
    );
    assert!(
        spawner.spawns.load(Ordering::SeqCst) > 1,
        "the companion restarted"
    );
    let counts = outcome.worker_modes.expect("a check ran");
    assert_eq!(counts.checks.runs, 1);
    assert_eq!(counts.check_timeouts, 1);

    let isolated = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    let expected = run_schedule(&isolated, &checking_plan(), &config(1)).expect("run");
    let expected: FxHashMap<String, MutantStatus> = verdicts(&expected).into_iter().collect();
    for (id, status) in verdicts(&outcome) {
        if status != MutantStatus::Pending {
            assert_eq!(Some(&status), expected.get(&id), "{id}");
        }
    }
}

#[test]
fn no_check_starts_when_one_round_cannot_end_before_the_time_budget() {
    let clock = FakeClock::new();
    let start = clock.now();
    let mut spawner = checking_spawner(|_| Ok(checked(RunWorkerMode::Reused)));
    spawner.hang_checks = Some(Arc::clone(&clock));
    // One round waits about 10.6 s: two test timeouts and the setup.
    let budgeted = ScheduleConfig {
        runner_timeout: LONG_SETUP,
        ..budgeted_config(&clock, Duration::from_secs(8))
    };
    let outcome = run_schedule(&spawner, &checking_plan(), &budgeted).expect("run");

    assert!(checks(&spawner).is_empty(), "{:?}", checks(&spawner));
    assert_eq!(clock.now(), start, "no run moved the clock");
    assert!(
        spawner
            .runs()
            .iter()
            .all(|(_, run)| run.worker_mode.is_none()),
        "each run is isolated"
    );
    let isolated = checking_spawner(|_| Ok(checked(RunWorkerMode::Isolated)));
    let expected = run_schedule(&isolated, &checking_plan(), &config(1)).expect("run");
    assert_eq!(verdicts(&outcome), verdicts(&expected));
    assert_eq!(
        spawner.spawns.load(Ordering::SeqCst),
        isolated.spawns.load(Ordering::SeqCst),
        "no companion restarts for a check"
    );
}

const WIDE_FILES: [&str; 4] = [
    "test/a.test.ts",
    "test/b.test.ts",
    "test/c.test.ts",
    "test/d.test.ts",
];
const WIDE_MUTANTS: [&str; 4] = ["m0", "m1", "m2", "m3"];

fn wide_dry_run(files: &[String], known: &mut FxHashSet<String>) -> DryRunResult {
    let mut dry = DryRunResult {
        tests: Vec::new(),
        hits: BTreeMap::new(),
        static_hits: Vec::new(),
        file_hits: None,
        unhandled_errors: Vec::new(),
        unloaded_paths: Vec::new(),
        file_setup_ms: BTreeMap::new(),
        duplicate_test_ids: Vec::new(),
        incomplete_files: Vec::new(),
    };
    for file in files {
        let test_id = format!("{file}::t1");
        dry.hits
            .insert(test_id.clone(), WIDE_MUTANTS.map(str::to_owned).to_vec());
        dry.file_setup_ms.insert(file.clone(), 1000.0);
        for id in [test_id, format!("{file}::t2")] {
            known.insert(id.clone());
            dry.tests.push(DryTest {
                index: Some(serde_json::json!({ "task": id })),
                test_id: id,
                file: file.clone(),
                duration_ms: Some(5.0),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
            });
        }
    }
    dry
}

fn wide_checking_spawner() -> FakeSpawner {
    use super::super::super::protocol::Adopted;

    let caps = Capabilities {
        adopt: true,
        worker_check: true,
        ..VITEST_CAPS
    };
    let known: Arc<Mutex<FxHashMap<usize, FxHashSet<String>>>> = Arc::default();
    FakeSpawner::new(move |companion, request| match request {
        Request::Init(_) => {
            let Response::Ready(mut ready) = ready(caps, "5.0.4") else {
                unreachable!("ready gives a ready response");
            };
            ready.test_files = WIDE_FILES.map(str::to_owned).to_vec();
            Ok(Response::Ready(ready))
        }
        Request::DryRun { test_files } => {
            let dry = {
                let mut map = known.lock().expect("known");
                wide_dry_run(test_files, map.entry(companion).or_default())
            };
            Ok(Response::DryRun(dry))
        }
        Request::Adopt(body) => {
            known
                .lock()
                .expect("known")
                .entry(companion)
                .or_default()
                .extend(body.tests.iter().map(|test| test.test_id.clone()));
            Ok(Response::Adopted(Adopted {
                tests: body.tests.len(),
            }))
        }
        Request::CheckWorkers(body) => {
            let missing: Vec<&str> = body
                .test_ids
                .iter()
                .filter(|test_id| {
                    !known
                        .lock()
                        .expect("known")
                        .get(&companion)
                        .expect("companion ran dry_run or adopt")
                        .contains(*test_id)
                })
                .map(String::as_str)
                .collect();
            assert!(
                missing.is_empty(),
                "companion {companion} checked unknown tests: {missing:?}"
            );
            Ok(checked(RunWorkerMode::Reused))
        }
        Request::Run(run) => Ok(run_result(run, RunStatus::Survived, None)),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Noop,
        })),
        Request::Shutdown
        | Request::Replay(_)
        | Request::Record { .. }
        | Request::ListUnselected { .. } => Err(LinkFault::Protocol("no response".to_owned())),
    })
}

#[test]
fn split_parts_of_wide_jobs_check_and_reuse_the_whole_job_set() {
    let spawner = wide_checking_spawner();
    let plan = SchedulePlan {
        test_files: WIDE_FILES.map(str::to_owned).to_vec(),
        file_test_files: BTreeMap::from([(
            "src/a.ts".to_owned(),
            WIDE_FILES.map(str::to_owned).to_vec(),
        )]),
        ..plan(&WIDE_MUTANTS)
    };
    let outcome = run_schedule(&spawner, &plan, &config(5)).expect("run");

    for mutant in WIDE_MUTANTS {
        assert_eq!(status(&outcome, mutant), MutantStatus::Survived);
        assert!(
            outcome.results[mutant]
                .flags
                .contains(MutantOutcomeFlags::RETRIED)
        );
    }
    let first_pass_checked: Vec<String> = WIDE_FILES
        .iter()
        .map(|file| format!("{file}::t1"))
        .collect();
    let mut retry_checked: Vec<String> = WIDE_FILES
        .iter()
        .flat_map(|file| [format!("{file}::t1"), format!("{file}::t2")])
        .collect();
    retry_checked.sort();
    assert_eq!(
        checks(&spawner),
        vec![first_pass_checked, retry_checked],
        "split wide jobs check their whole file set once in the first pass and once when retries add tests"
    );
    let (retry_splits, first_splits): (Vec<_>, Vec<_>) = spawner
        .runs()
        .into_iter()
        .filter(|(_, run)| run.mutant_id.is_some())
        .filter(|(_, run)| {
            let files: FxHashSet<&str> = run
                .test_ids
                .iter()
                .filter_map(|id| id.split("::").next())
                .collect();
            files.len() < WIDE_FILES.len()
        })
        .partition(|(_, run)| run.test_ids.iter().any(|id| id.ends_with("::t2")));
    assert!(
        !first_splits.is_empty() && !retry_splits.is_empty(),
        "concurrency > 1 splits wide jobs in both passes: first={}, retry={}",
        first_splits.len(),
        retry_splits.len()
    );
    let first_reused: Vec<_> = first_splits
        .iter()
        .filter(|(_, run)| run.worker_mode == Some(RunWorkerMode::Reused))
        .collect();
    let retry_reused: Vec<_> = retry_splits
        .iter()
        .filter(|(_, run)| run.worker_mode == Some(RunWorkerMode::Reused))
        .collect();
    assert!(
        !first_reused.is_empty(),
        "first-pass split parts reuse the checked mode"
    );
    assert!(
        !retry_reused.is_empty(),
        "retry-phase split parts reuse the checked mode"
    );
    assert!(
        first_reused
            .iter()
            .chain(&retry_reused)
            .all(|(_, run)| run.confirm_reused_kills),
        "reused split parts always request isolated confirmation of kills"
    );
}

#[test]
fn adopt_failure_during_split_retry_recheck_falls_back_to_isolated_without_looping() {
    use super::super::super::protocol::Adopted;

    let caps = Capabilities {
        adopt: true,
        worker_check: true,
        ..VITEST_CAPS
    };
    let adopt_count: Arc<Mutex<FxHashMap<usize, usize>>> = Arc::default();
    let spawner = FakeSpawner::new(move |companion, request| match request {
        Request::Init(_) => {
            let Response::Ready(mut ready) = ready(caps, "5.0.4") else {
                unreachable!("ready gives a ready response");
            };
            ready.test_files = WIDE_FILES.map(str::to_owned).to_vec();
            Ok(Response::Ready(ready))
        }
        Request::DryRun { test_files } => {
            let mut dummy = FxHashSet::default();
            Ok(Response::DryRun(wide_dry_run(test_files, &mut dummy)))
        }
        Request::Adopt(body) => {
            let nth = {
                let mut counts = adopt_count.lock().expect("counts");
                let count = counts.entry(companion).or_insert(0);
                *count += 1;
                let value = *count;
                drop(counts);
                value
            };
            // Reject the second Adopt on a companion (the extra whole-job
            // adopt inside `adopt_for_check`), while allowing the first Adopt
            // from `ensure_for` to succeed.
            if nth >= 2 {
                return Err(LinkFault::Protocol("adopt failed".to_owned()));
            }
            Ok(Response::Adopted(Adopted {
                tests: body.tests.len(),
            }))
        }
        Request::CheckWorkers(_) => Ok(checked(RunWorkerMode::Reused)),
        Request::Run(run) => Ok(run_result(run, RunStatus::Survived, None)),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Noop,
        })),
        Request::Shutdown
        | Request::Replay(_)
        | Request::Record { .. }
        | Request::ListUnselected { .. } => Err(LinkFault::Protocol("no response".to_owned())),
    });
    let plan = SchedulePlan {
        test_files: WIDE_FILES.map(str::to_owned).to_vec(),
        file_test_files: BTreeMap::from([(
            "src/a.ts".to_owned(),
            WIDE_FILES.map(str::to_owned).to_vec(),
        )]),
        ..plan(&WIDE_MUTANTS)
    };
    let outcome = run_schedule(&spawner, &plan, &config(5)).expect("run");

    for mutant in WIDE_MUTANTS {
        assert_eq!(status(&outcome, mutant), MutantStatus::Survived);
        assert!(
            outcome.results[mutant]
                .flags
                .contains(MutantOutcomeFlags::RETRIED)
        );
    }
    assert!(
        spawner.spawns.load(Ordering::SeqCst) < 32,
        "companion restarts stay bounded when adopt_for_check fails"
    );
}
