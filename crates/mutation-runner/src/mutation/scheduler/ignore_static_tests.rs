use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;

fn ignore_static_config(concurrency: usize) -> ScheduleConfig {
    {
        let base = config(concurrency);
        ScheduleConfig {
            flags: base
                .flags
                .with(crate::mutation::scheduler::ScheduleConfigFlags::IGNORE_STATIC),
            ..base
        }
    }
}

fn executed_ids(spawner: &FakeSpawner) -> Vec<String> {
    spawner
        .runs()
        .into_iter()
        .filter_map(|(_, run)| run.mutant_id)
        .collect()
}

#[test]
fn ignore_static_skips_covered_static_mutants_without_running_tests() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m0".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let outcome = run_schedule(&spawner, &plan(&["m0", "m1"]), &ignore_static_config(1))
        .expect("schedule runs");
    assert_eq!(
        executed_ids(&spawner),
        vec!["m1".to_owned()],
        "no test run starts for static m0"
    );
    let m0 = &outcome.results["m0"];
    assert_eq!(m0.status(), MutantStatus::Pruned);
    assert_eq!(m0.prune_reason, Some(fallow_output::IGNORED_STATIC_REASON));
    assert!(m0.flags.contains(MutantOutcomeFlags::STATIC_MUTANT));
    assert_eq!(m0.covering_tests, vec![tid("t1"), tid("t2")]);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
}

#[test]
fn ignore_static_reports_pruned_instead_of_reusing_a_cached_static_result() {
    // FakeCache holds a killed entry for m1; mark m1 static so it would hit
    // cache unless ignore_static prunes it before cache lookup.
    let cache = Arc::new(FakeCache::default());
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m1".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let cfg = ScheduleConfig {
        cache: Some(Arc::clone(&cache) as Arc<dyn ResultLookup>),
        ..ignore_static_config(1)
    };
    let outcome = run_schedule(&spawner, &plan(&["m1", "m2"]), &cfg).expect("schedule runs");
    let m1 = &outcome.results["m1"];
    assert_eq!(m1.status(), MutantStatus::Pruned);
    assert_eq!(m1.prune_reason, Some(fallow_output::IGNORED_STATIC_REASON));
    assert!(
        !m1.flags.contains(MutantOutcomeFlags::CACHED),
        "an ignored static mutant is never a cache hit"
    );
    assert!(m1.flags.contains(MutantOutcomeFlags::STATIC_MUTANT));
    assert!(
        cache
            .queries
            .lock()
            .expect("queries")
            .iter()
            .all(|(id, _, _, _)| id != "m1"),
        "cache is not queried for ignored static m1"
    );
}

#[test]
fn ignore_static_frees_max_mutants_slots_and_prunes_pending_static_mutants() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            hits: BTreeMap::from([
                (tid("t1"), vec!["m1".to_owned(), "m2".to_owned()]),
                (tid("t2"), vec!["m2".to_owned()]),
            ]),
            static_hits: vec!["m0".to_owned(), "m3".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let mut limited = plan(&["m0", "m1"]);
    limited.pending = vec![scheduled_mutant("m2"), scheduled_mutant("m3")];
    limited.known_ids.extend(["m2".to_owned(), "m3".to_owned()]);
    let outcome = run_schedule(&spawner, &limited, &ignore_static_config(1)).expect("run");

    assert_eq!(outcome.promoted, vec!["m2"]);
    assert_eq!(status(&outcome, "m1"), MutantStatus::Killed);
    assert_eq!(status(&outcome, "m2"), MutantStatus::Killed);
    for id in ["m0", "m3"] {
        let result = &outcome.results[id];
        assert_eq!(result.status(), MutantStatus::Pruned, "{id}");
        assert_eq!(
            result.prune_reason,
            Some(fallow_output::IGNORED_STATIC_REASON),
            "{id}"
        );
        assert!(
            result.flags.contains(MutantOutcomeFlags::STATIC_MUTANT),
            "{id}"
        );
    }
}

#[test]
fn ignore_static_skips_unreached_static_map_miss_and_keeps_the_finding() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m0".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let mut with_unreached = plan(&["m1"]);
    with_unreached.unreached = vec![scheduled_mutant("m0")];
    with_unreached.known_ids.insert("m0".to_owned());
    let outcome = run_schedule(&spawner, &with_unreached, &ignore_static_config(1)).expect("run");
    assert_eq!(executed_ids(&spawner), vec!["m1".to_owned()]);
    assert_eq!(outcome.results["m0"].status(), MutantStatus::Pruned);
    assert_eq!(
        outcome.results["m0"].prune_reason,
        Some(fallow_output::IGNORED_STATIC_REASON)
    );
    assert!(
        outcome
            .findings
            .iter()
            .any(|finding| finding.code == "static-map-miss"
                && finding.mutant_id.as_deref() == Some("m0")),
        "static map miss finding stays visible: {:?}",
        outcome.findings
    );
}

#[test]
fn ignore_static_keeps_no_coverage_for_uncovered_static_mutant() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            tests: vec![DryTest {
                index: None,
                test_id: tid("t1"),
                file: "test/a.test.ts".to_owned(),
                duration_ms: Some(10.0),
                status: TestStatus::Fail,
                failure_kind: None,
                message: Some("broken test".to_owned()),
            }],
            hits: BTreeMap::new(),
            static_hits: vec!["m0".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let outcome =
        run_schedule(&spawner, &plan(&["m0"]), &ignore_static_config(1)).expect("schedule runs");
    assert_eq!(outcome.results["m0"].status(), MutantStatus::NoCoverage);
    assert_eq!(outcome.results["m0"].prune_reason, None);
    assert!(
        outcome.results["m0"]
            .flags
            .contains(MutantOutcomeFlags::STATIC_MUTANT)
    );
}

#[test]
fn ignore_static_skips_reverted_changes_but_runs_authored_edits() {
    let spawner = FakeSpawner::new(script(
        |_| DryRunResult {
            static_hits: vec!["m0".to_owned(), "m3".to_owned()],
            ..standard_dry()
        },
        |_, run| Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
    ));
    let mut with_authored = plan(&["m0", "m3"]);
    with_authored.mutants[0].policy = Operator::Authored.policy();
    with_authored.mutants[1].policy = Operator::RevertedChange.policy();
    let outcome = run_schedule(&spawner, &with_authored, &ignore_static_config(1)).expect("run");
    assert_eq!(status(&outcome, "m0"), MutantStatus::Killed);
    assert!(
        outcome.results["m0"]
            .flags
            .contains(MutantOutcomeFlags::STATIC_MUTANT)
    );
    assert_eq!(
        outcome.results["m3"].prune_reason,
        Some(fallow_output::IGNORED_STATIC_REASON)
    );
}

#[test]
fn target_filter_takes_precedence_over_ignore_static_for_planned_and_pending_mutants() {
    let other_test = "test/other.test.ts::unrelated".to_owned();
    let dry_other = other_test.clone();
    let spawner = FakeSpawner::new(move |_, request| match request {
        Request::Init(_) => Ok(Response::Ready(Ready {
            runner_version: "5.0.4".to_owned(),
            runtime_version: "24.0.0".to_owned(),
            capabilities: VITEST_CAPS,
            test_files: vec!["test/a.test.ts".to_owned(), "test/other.test.ts".to_owned()],
            notes: Vec::new(),
        })),
        Request::DryRun { .. } => {
            let mut dry = standard_dry();
            dry.tests.push(DryTest {
                index: None,
                test_id: dry_other.clone(),
                file: "test/other.test.ts".to_owned(),
                duration_ms: Some(5.0),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
            });
            dry.hits.insert(dry_other.clone(), vec!["m2".to_owned()]);
            // m0 and m3 are static in src/a.ts (covered only by test/a.test.ts, NOT by target test/other.test.ts).
            // m4 is static in src/b.ts (covered by target test/other.test.ts).
            dry.static_hits = vec!["m0".to_owned(), "m3".to_owned(), "m4".to_owned()];
            Ok(Response::DryRun(dry))
        }
        Request::Run(run) => Ok(run_result(run, RunStatus::Killed, Some(&other_test))),
        Request::Reload => Ok(Response::Reloaded(Reloaded {
            method: ReloadMethod::Noop,
        })),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut target_plan = plan(&["m0", "m2", "m4"]);
    target_plan.mutants[2].file = "src/b.ts".to_owned();
    target_plan.pending = vec![scheduled_mutant("m3")];
    target_plan.known_ids.insert("m4".to_owned());
    target_plan.test_files.push("test/other.test.ts".to_owned());
    target_plan
        .file_test_files
        .insert("src/b.ts".to_owned(), vec!["test/other.test.ts".to_owned()]);

    let cfg = ScheduleConfig {
        targets: vec!["test/other.test.ts::unrelated".to_owned()],
        ..ignore_static_config(1)
    };
    let outcome = run_schedule(&spawner, &target_plan, &cfg).expect("target run");

    for id in ["m0", "m3"] {
        assert_eq!(outcome.results[id].status(), MutantStatus::Pruned, "{id}");
        assert_eq!(
            outcome.results[id].prune_reason,
            Some(crate::mutation::report::NO_TARGET_COVERAGE),
            "non-target static mutant {id} must be pruned as no-target-coverage, not ignored-static"
        );
    }
    assert_eq!(outcome.results["m4"].status(), MutantStatus::Pruned);
    assert_eq!(
        outcome.results["m4"].prune_reason,
        Some(fallow_output::IGNORED_STATIC_REASON),
        "target-covered static mutant m4 gets ignored-static"
    );
    let executed = executed_ids(&spawner);
    assert!(!executed.is_empty());
    assert!(
        executed.iter().all(|id| id == "m2"),
        "only target-covered non-static m2 should execute (including unique-kill retry): {executed:?}"
    );
}
