//! The dry run of a run with stored dry-run facts.

use super::adopt_tests::{ADOPT_CAPS, Taken, adopt_plan, adopt_spawner, count_of};
use super::shard_tests::{FILES, dry_of, dry_runs, shard_plan, shard_spawner, verdicts};
use super::*;

/// A store in memory. The key of a file is its name and its version, so a
/// test changes the key of a file with [`MemoryStore::change`].
#[derive(Debug, Default)]
struct MemoryStore {
    versions: Mutex<FxHashMap<String, u32>>,
    entries: Mutex<FxHashMap<String, (String, StoredDryRun)>>,
}

impl MemoryStore {
    fn change(&self, file: &str) {
        *self
            .versions
            .lock()
            .unwrap()
            .entry(file.to_owned())
            .or_default() += 1;
    }

    fn put(&self, entries: &[DryRunEntry]) {
        let mut stored = self.entries.lock().unwrap();
        for entry in entries {
            stored.insert(
                entry.test_file.clone(),
                (entry.key.clone(), entry.facts.clone()),
            );
        }
    }

    fn edit(&self, file: &str, edit: impl FnOnce(&mut StoredDryRun)) {
        let mut stored = self.entries.lock().unwrap();
        edit(&mut stored.get_mut(file).expect("stored file").1);
    }
}

impl DryRunLookup for MemoryStore {
    fn key(&self, ready: &Ready, test_file: &str) -> String {
        let version = self
            .versions
            .lock()
            .unwrap()
            .get(test_file)
            .copied()
            .unwrap_or(0);
        format!("{test_file}@{version}@{}", ready.runner_version)
    }

    fn get(&self, test_file: &str, key: &str) -> Option<StoredDryRun> {
        self.entries
            .lock()
            .unwrap()
            .get(test_file)
            .filter(|(stored, _)| stored == key)
            .map(|(_, facts)| facts.clone())
    }
}

fn stored_config(store: &Arc<MemoryStore>, concurrency: usize) -> ScheduleConfig {
    let mut config = config(concurrency);
    config.dry_runs = Some(Arc::clone(store) as Arc<dyn DryRunLookup>);
    config.init.path_map = ["src/a.ts", "src/never.ts"]
        .into_iter()
        .map(|path| (path.to_owned(), format!("run/{path}")))
        .collect();
    config
}

/// The plan of `ids` in which `a` and `b` reach `src/a.ts`, and `c` reaches
/// no source file. The static test files of `src/a.ts` stay each file, so
/// the holder rule must use the reach.
fn reach_plan(ids: &[&str]) -> SchedulePlan {
    SchedulePlan {
        reaching_test_files: BTreeMap::from([(
            "src/a.ts".to_owned(),
            vec!["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()],
        )]),
        ..shard_plan(ids)
    }
}

/// Runs the plan of `ids` with the store and adds the new entries to the
/// store.
fn stored_run(
    store: &Arc<MemoryStore>,
    ids: &[&str],
    concurrency: usize,
) -> (ScheduleOutcome, FakeSpawner) {
    failing_run(store, ids, (concurrency, None))
}

/// [`stored_run`] in which the test of `failing` fails.
fn failing_run(
    store: &Arc<MemoryStore>,
    ids: &[&str],
    (concurrency, failing): (usize, Option<&'static str>),
) -> (ScheduleOutcome, FakeSpawner) {
    let spawner = shard_spawner(failing);
    let outcome = run_schedule(
        &spawner,
        &reach_plan(ids),
        &stored_config(store, concurrency),
    )
    .expect("run");
    store.put(&outcome.dry_run_entries);
    (outcome, spawner)
}

fn cold(ids: &[&str]) -> ScheduleOutcome {
    cold_failing(ids, None)
}

fn cold_failing(ids: &[&str], failing: Option<&'static str>) -> ScheduleOutcome {
    run_schedule(&shard_spawner(failing), &reach_plan(ids), &config(1)).expect("run")
}

/// The files of the first dry run of a run, which dry-runs each file with no
/// valid stored facts. A companion of the mutant phase can dry-run more
/// files for its jobs.
fn first_dry_run(spawner: &FakeSpawner) -> Vec<String> {
    dry_runs(spawner)
        .into_iter()
        .next()
        .map(|(_, files)| files)
        .unwrap_or_default()
}

fn dry_files(spawner: &FakeSpawner) -> Vec<String> {
    let mut files: Vec<String> = dry_runs(spawner)
        .into_iter()
        .flat_map(|(_, files)| files)
        .collect();
    files.sort();
    files
}

#[test]
fn a_repeat_run_with_each_file_stored_sends_no_dry_run() {
    for concurrency in [1, 3] {
        let store = Arc::new(MemoryStore::default());
        // No test hits `m9`, so the run has no mutant job, as a run in
        // which each result comes from the result cache.
        let (first, _) = stored_run(&store, &["m9"], concurrency);
        assert_eq!(first.dry_run_reused, 0);
        assert_eq!(first.dry_run_missed, FILES.len());
        assert_eq!(first.dry_run_entries.len(), FILES.len());

        let (second, spawner) = stored_run(&store, &["m9"], concurrency);
        assert_eq!(second.dry_run_reused, FILES.len());
        assert_eq!(second.dry_run_missed, 0);
        assert!(
            dry_runs(&spawner).is_empty(),
            "no companion dry-runs a file: {:?}",
            dry_runs(&spawner)
        );
        assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);
        assert!(second.dry_run_entries.is_empty());
        let expected = cold(&["m9"]);
        assert_eq!(verdicts(&second), verdicts(&expected));
        assert_eq!(second.test_files, expected.test_files);
        assert_eq!(second.unloaded_paths, vec!["src/never.ts".to_owned()]);
    }
}

#[test]
fn a_repeat_dry_run_reads_and_stores_no_dry_run() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m9"], 1);
    let config = {
        let base = stored_config(&store, 1);
        ScheduleConfig {
            flags: base
                .flags
                .with(crate::mutation::scheduler::ScheduleConfigFlags::REPEAT_DRY_RUN),
            ..base
        }
    };
    let outcome = run_schedule(&shard_spawner(None), &reach_plan(&["m9"]), &config).expect("run");
    assert_eq!(
        outcome.dry_run_reused, 0,
        "a stored dry run can describe inputs that changed since"
    );
    assert!(outcome.dry_run_entries.is_empty());
}

#[test]
fn stored_facts_give_the_verdicts_of_a_run_without_the_store() {
    for concurrency in [1, 3] {
        let store = Arc::new(MemoryStore::default());
        stored_run(&store, &["m1"], concurrency);
        let (warm, _) = stored_run(&store, &["m0", "m1", "m2", "m3"], concurrency);
        assert_eq!(warm.dry_run_reused, FILES.len());
        let expected = cold(&["m0", "m1", "m2", "m3"]);
        assert_eq!(verdicts(&warm), verdicts(&expected));
        assert_eq!(warm.baseline_failures, expected.baseline_failures);
        for id in ["m0", "m1", "m2", "m3"] {
            assert_eq!(
                warm.results[id].covering_tests, expected.results[id].covering_tests,
                "{id}"
            );
        }
    }
}

#[test]
fn only_a_file_with_a_changed_key_dry_runs_again() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m1"], 1);
    store.change("test/c.test.ts");
    let (warm, spawner) = stored_run(&store, &["m1", "m2"], 1);
    assert_eq!(dry_runs(&spawner)[0].1, vec!["test/c.test.ts".to_owned()]);
    assert_eq!((warm.dry_run_reused, warm.dry_run_missed), (2, 1));
    assert_eq!(
        warm.dry_run_entries
            .iter()
            .map(|entry| entry.test_file.as_str())
            .collect::<Vec<_>>(),
        vec!["test/c.test.ts"]
    );
    assert_eq!(verdicts(&warm), verdicts(&cold(&["m1", "m2"])));
    let runs = spawner.runs();
    assert!(!runs.is_empty());
    assert!(
        dry_runs(&spawner)
            .iter()
            .skip(1)
            .all(|(_, files)| !files.contains(&"test/c.test.ts".to_owned())),
        "a companion of the mutant phase dry-runs the files of its jobs, not the new file again"
    );
}

#[test]
fn a_file_whose_share_facts_another_changed_file_can_give_dry_runs_again() {
    // `a` and `b` reach `src/a.ts`, and their share loaded it. `c` reaches
    // no source file. A change of `b` can remove the load that `a` keeps.
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m1"], 1);
    store.change("test/b.test.ts");
    let (warm, spawner) = stored_run(&store, &["m1"], 1);
    assert_eq!(
        dry_runs(&spawner)[0].1,
        vec!["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()]
    );
    assert_eq!(warm.dry_run_reused, 1);
}

#[test]
fn a_static_hit_of_a_share_stays_with_the_files_that_reach_its_source() {
    let spawner = FakeSpawner::new(|index, request| match request {
        Request::DryRun { test_files } => {
            let mut dry = dry_of(test_files, None);
            if test_files.iter().any(|file| file == "test/b.test.ts") {
                dry.static_hits = vec!["m1".to_owned()];
            }
            Ok(Response::DryRun(dry))
        }
        _ => (shard_spawner(None).script)(index, request),
    });
    let store = Arc::new(MemoryStore::default());
    let outcome =
        run_schedule(&spawner, &reach_plan(&["m1"]), &stored_config(&store, 1)).expect("run");
    let facts = |file: &str| {
        outcome
            .dry_run_entries
            .iter()
            .find(|entry| entry.test_file == file)
            .map(|entry| entry.facts.clone())
            .expect("entry")
    };
    let a = facts("test/a.test.ts");
    assert_eq!(a.static_hits, vec!["m1".to_owned()]);
    assert_eq!(a.bound, vec!["test/b.test.ts".to_owned()]);
    assert_eq!(a.loaded_paths, vec!["src/a.ts".to_owned()]);
    let c = facts("test/c.test.ts");
    assert!(c.static_hits.is_empty() && c.loaded_paths.is_empty() && c.bound.is_empty());
}

#[test]
fn stored_facts_with_a_mutant_id_outside_the_plan_dry_run_again() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m1"], 1);
    store.edit("test/c.test.ts", |facts| {
        facts
            .hits
            .insert("test/c.test.ts::v1".to_owned(), vec!["gone".to_owned()]);
    });
    let (warm, spawner) = stored_run(&store, &["m1"], 1);
    assert_eq!(dry_runs(&spawner)[0].1, vec!["test/c.test.ts".to_owned()]);
    assert_eq!(warm.dry_run_reused, 2);
    assert_eq!(
        warm.dry_run_miss_reasons,
        BTreeMap::from([("unknown-mutant", 1)])
    );
}

#[test]
fn bound_facts_without_the_keys_of_their_bound_files_dry_run_again() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m1"], 1);
    store.edit("test/a.test.ts", |facts| facts.bound_keys = None);
    let (warm, spawner) = stored_run(&store, &["m1"], 1);
    assert_eq!(dry_runs(&spawner)[0].1, vec!["test/a.test.ts".to_owned()]);
    assert_eq!(
        warm.dry_run_miss_reasons,
        BTreeMap::from([("bound-file-changed", 1)])
    );
}

#[test]
fn a_file_with_a_failed_test_or_an_error_is_not_stored() {
    let spawner = shard_spawner(Some("test/b.test.ts"));
    let store = Arc::new(MemoryStore::default());
    let outcome =
        run_schedule(&spawner, &shard_plan(&["m1"]), &stored_config(&store, 1)).expect("run");
    let files: Vec<&str> = outcome
        .dry_run_entries
        .iter()
        .map(|entry| entry.test_file.as_str())
        .collect();
    assert_eq!(files, vec!["test/a.test.ts", "test/c.test.ts"]);
}

#[test]
fn without_a_store_each_file_dry_runs_and_no_entry_comes_back() {
    let spawner = shard_spawner(None);
    let outcome = run_schedule(&spawner, &shard_plan(&["m1"]), &config(1)).expect("run");
    assert_eq!(dry_files(&spawner)[..3], FILES.map(str::to_owned));
    assert!(outcome.dry_run_entries.is_empty());
    assert_eq!((outcome.dry_run_reused, outcome.dry_run_missed), (0, 0));
}

#[test]
fn a_stored_file_keeps_its_part_of_the_measured_dry_run_time() {
    let clock = FakeClock::new();
    let ticking = Arc::clone(&clock);
    let spawner = FakeSpawner::new(move |index, request| {
        if let Request::DryRun { .. } = request {
            ticking.advance(Duration::from_secs(9));
        }
        (shard_spawner(None).script)(index, request)
    });
    let store = Arc::new(MemoryStore::default());
    let config = ScheduleConfig {
        clock: Arc::clone(&clock) as Arc<dyn Clock>,
        ..stored_config(&store, 1)
    };
    let outcome = run_schedule(&spawner, &reach_plan(&["m9"]), &config).expect("run");
    let total: f64 = outcome
        .dry_run_entries
        .iter()
        .filter_map(|entry| entry.facts.dry_run_ms)
        .sum();
    assert!(
        (total - 9000.0).abs() < 1.0,
        "the stored parts give the measured time of the dry run, not only the test time: {total}"
    );
}

#[test]
fn a_warm_run_gives_new_companions_the_stored_test_index() {
    let store = Arc::new(MemoryStore::default());
    let config = || ScheduleConfig {
        concurrency: 2,
        ..stored_config(&store, 2)
    };
    let cold_taken = Taken::default();
    let cold = adopt_spawner(ADOPT_CAPS, RunStatus::Killed, &cold_taken);
    let first = run_schedule(&cold, &adopt_plan(&["m1", "m2"]), &config()).expect("run");
    store.put(&first.dry_run_entries);
    assert!(
        first.dry_run_entries.iter().all(|entry| entry
            .facts
            .tests
            .iter()
            .all(|test| test.index.is_some())),
        "each stored test keeps its index entry"
    );

    let warm_taken = Taken::default();
    let warm = adopt_spawner(ADOPT_CAPS, RunStatus::Killed, &warm_taken);
    let second = run_schedule(&warm, &adopt_plan(&["m1", "m2"]), &config()).expect("run");
    assert_eq!(second.dry_run_reused, FILES.len());
    assert_eq!(
        count_of(&warm, "dry_run"),
        0,
        "no companion dry-runs a file"
    );
    assert!(
        count_of(&warm, "adopt") > 0,
        "the companions take the stored index"
    );
    assert_eq!(verdicts(&second), verdicts(&first));
}

#[test]
fn a_file_with_a_failed_test_dry_runs_again_alone() {
    // `a` and `b` reach `src/a.ts`, so the facts of `a` are bound to `b`.
    // The failed `b` gets no entry, but its key does not change, so the
    // facts of `a` stay valid.
    const IDS: [&str; 4] = ["m0", "m1", "m2", "m3"];
    let b = Some("test/b.test.ts");
    for concurrency in [1, 3] {
        let store = Arc::new(MemoryStore::default());
        let (first, _) = failing_run(&store, &IDS, (concurrency, b));
        assert_eq!(first.dry_run_entries.len(), 2);

        let (failed_again, spawner) = failing_run(&store, &IDS, (concurrency, b));
        assert_eq!(first_dry_run(&spawner), vec!["test/b.test.ts".to_owned()]);
        assert_eq!(
            (failed_again.dry_run_reused, failed_again.dry_run_missed),
            (2, 1)
        );
        assert_eq!(
            failed_again.dry_run_miss_reasons,
            BTreeMap::from([("no-entry", 1)])
        );
        let expected = cold_failing(&IDS, b);
        assert_eq!(verdicts(&failed_again), verdicts(&expected));
        assert_eq!(failed_again.baseline_failures, expected.baseline_failures);

        // The test of `b` passes again. Only `b` dry-runs, and its test can
        // kill a mutant again.
        let (passed, spawner) = failing_run(&store, &IDS, (concurrency, None));
        assert_eq!(first_dry_run(&spawner), vec!["test/b.test.ts".to_owned()]);
        let expected = cold(&IDS);
        assert_eq!(verdicts(&passed), verdicts(&expected));
        assert!(passed.baseline_failures.is_empty());

        let (repeat, _) = failing_run(&store, &IDS, (concurrency, None));
        assert_eq!((repeat.dry_run_reused, repeat.dry_run_missed), (3, 0));
        assert_eq!(verdicts(&repeat), verdicts(&expected));
    }
}

#[test]
fn a_passing_file_whose_stored_test_now_fails_dry_runs_again() {
    // A stored pass must not hide a failure: the edit of `b` changes its key.
    const IDS: [&str; 4] = ["m0", "m1", "m2", "m3"];
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &IDS, 1);
    store.change("test/b.test.ts");
    let (warm, spawner) = failing_run(&store, &IDS, (1, Some("test/b.test.ts")));
    assert_eq!(
        first_dry_run(&spawner),
        vec!["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()]
    );
    let expected = cold_failing(&IDS, Some("test/b.test.ts"));
    assert_eq!(verdicts(&warm), verdicts(&expected));
    assert_eq!(warm.baseline_failures, expected.baseline_failures);
}

#[test]
fn a_changed_failed_file_drops_the_facts_that_are_bound_to_it() {
    let b = Some("test/b.test.ts");
    let store = Arc::new(MemoryStore::default());
    failing_run(&store, &["m1"], (1, b));
    store.change("test/b.test.ts");
    let (warm, spawner) = failing_run(&store, &["m1"], (1, b));
    assert_eq!(
        first_dry_run(&spawner),
        vec!["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()]
    );
    assert_eq!(
        warm.dry_run_miss_reasons,
        BTreeMap::from([("bound-file-changed", 1), ("no-entry", 1)])
    );
}

/// A spawner whose mutant runs end at the loop budget: the first one, or
/// each one when `endless`. A control run with no mutant passes in 12 ms,
/// so a test is slower in a companion than its duration in a test run.
fn loop_spawner(endless: bool) -> FakeSpawner {
    let runs = Arc::new(AtomicUsize::new(0));
    FakeSpawner::new(move |index, request| match request {
        Request::Run(run) => {
            let timeout = endless || runs.fetch_add(1, Ordering::SeqCst) == 0;
            let status = if timeout {
                RunStatus::Timeout
            } else {
                RunStatus::Survived
            };
            let Response::Run(result) = run_result(run, status, None) else {
                unreachable!("run_result gives a run response")
            };
            Ok(Response::Run(RunResult {
                loop_timeout: timeout,
                ..result
            }))
        }
        _ => (shard_spawner(None).script)(index, request),
    })
    .with_control(|_, run| Ok(run_result(run, RunStatus::Survived, None)))
}

fn loop_timeout_run(test_run: bool, endless: bool) -> (ScheduleOutcome, FakeSpawner) {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m9"], 1);
    store.edit("test/a.test.ts", |facts| facts.from_test_run = test_run);
    let spawner = loop_spawner(endless);
    let outcome =
        run_schedule(&spawner, &reach_plan(&["m1"]), &stored_config(&store, 1)).expect("run");
    assert_eq!(outcome.dry_run_reused, FILES.len());
    (outcome, spawner)
}

#[test]
fn a_loop_timeout_on_durations_of_a_test_run_runs_again_in_the_measured_window() {
    let (outcome, spawner) = loop_timeout_run(true, false);
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Survived);
    let windows: Vec<(u64, Option<u64>)> = spawner
        .runs()
        .iter()
        .filter(|(_, run)| run.mutant_id.is_some())
        .map(|(_, run)| (run.timeout_ms, run.loop_budget_ms))
        .collect();
    assert_eq!(
        windows[..2],
        [(5008, Some(508)), (5018, Some(518))],
        "the second run has the window of the 12 ms control run"
    );
}

#[test]
fn an_endless_loop_on_durations_of_a_test_run_costs_one_control_run_more() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m9"], 1);
    store.edit("test/a.test.ts", |facts| facts.from_test_run = true);
    // The tests take 400 ms on a companion, so the measured window has a
    // loop budget that does not settle a loop timeout by itself.
    let spawner = loop_spawner(true).with_control(|_, run| {
        let Response::Run(result) = run_result(run, RunStatus::Survived, None) else {
            unreachable!("run_result gives a run response")
        };
        Ok(Response::Run(RunResult {
            duration_ms: Some(400.0),
            ..result
        }))
    });
    let outcome =
        run_schedule(&spawner, &reach_plan(&["m1"]), &stored_config(&store, 1)).expect("run");
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Timeout);
    let mutant_runs = spawner
        .runs()
        .iter()
        .filter(|(_, run)| run.mutant_id.is_some())
        .count();
    assert_eq!(
        (mutant_runs, spawner.controls().len()),
        (2, 2),
        "the first attempt, one control run, and the attempt in the measured window; the other control run is the self-check of each run"
    );
}

#[test]
fn a_loop_timeout_on_stored_dry_run_durations_stays_final() {
    let (outcome, spawner) = loop_timeout_run(false, false);
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Timeout);
    assert!(
        !outcome.results["m1"]
            .flags
            .contains(crate::mutation::scheduler::MutantOutcomeFlags::RETRIED)
    );
    assert_eq!(
        spawner
            .runs()
            .iter()
            .filter(|(_, run)| run.mutant_id.is_some())
            .count(),
        1
    );
}

#[test]
fn reach_audit_runs_stored_and_unmapped_files_and_reports_only_new_paths() {
    let store = Arc::new(MemoryStore::default());
    stored_run(&store, &["m3"], 1);
    let config = ScheduleConfig {
        dry_run_scope: DryRunScope::AllListed,
        ..stored_config(&store, 1)
    };
    let spawner = shard_spawner(None);
    let plan = plan(&["m3"]);
    let outcome = run_schedule(&spawner, &plan, &config).expect("audit");
    assert_eq!(first_dry_run(&spawner), FILES);
    assert_eq!(outcome.dry_run_reused, 0);
    assert!(outcome.dry_run_entries.is_empty());
    let audit = outcome.reach_audit.expect("audit");
    assert_eq!(audit.test_files, FILES);
    assert_eq!(audit.unplanned_edges.len(), 1);
    assert_eq!(audit.unplanned_edges[0].test_file, FILES[1]);
    assert_eq!(audit.unplanned_edges[0].mutants, ["m3"]);
}
