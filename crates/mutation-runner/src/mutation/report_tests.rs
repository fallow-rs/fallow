use super::super::scheduler::{
    Killers, MutantOutcome, MutantVerdict, ScheduleTimings, SettledVerdict,
};
use super::*;
use crate::mutation::scheduler::MutantOutcomeFlags;
use fallow_engine::mutation::{
    FunctionFacts, Mutant, MutantChange, MutantId, MutationPlanCounts, Operator, PlannedFile,
    PruneCounts, SkipReason, SkippedFile,
};
use fallow_output::MutationCompletionStatus;
use rustc_hash::FxHashMap;

fn function(name: &str, line: u32) -> FunctionFacts {
    FunctionFacts {
        name: Some(name.to_owned()),
        span: (line * 100, line * 100 + 50),
        line,
        end_line: line + 3,
        cyclomatic: Some(2),
        in_diff: true,
    }
}

fn planned(
    id: &str,
    rank: Option<u32>,
    disposition: MutantDisposition,
    function: Option<FunctionFacts>,
) -> PlannedMutant {
    PlannedMutant {
        mutant: Mutant {
            id: MutantId(id.to_owned()),
            operator: Operator::ArithmeticOperator,
            span: (10, 15),
            line: 2,
            column: 9,
            original: "a + b".to_owned(),
            replacement: "a - b".to_owned(),
            enclosing_function: None,
            change: MutantChange::new("+", "-"),
            in_logger_call: false,
        },
        file: "src/a.ts".to_owned(),
        rank,
        disposition,
        function,
        constant_parameter: false,
        in_diff: false,
        test_reach: Some(fallow_engine::mutation::MutantTestReach {
            reach: ExportTestReach::MockedOnly,
            export_name: Some("add".to_owned()),
            tests: vec!["test/a.test.ts".to_owned()],
            mocked_targets: vec!["src/a.ts".to_owned()],
        }),
    }
}

#[test]
fn output_score_filter_agrees_with_operator_policy() {
    // The runner puts authored edits in a separate section before scoring.
    assert_eq!(
        Operator::Authored.policy(),
        fallow_engine::mutation::MutantPolicy::Authored
    );
    let mut entry = planned("m", Some(1), MutantDisposition::Planned, None);
    for operator in Operator::ALL {
        entry.mutant.operator = operator;
        let result = mutant_result(&entry, None);
        assert_eq!(
            !fallow_output::is_reverted_change(&result),
            operator.policy() == fallow_engine::mutation::MutantPolicy::Standard,
            "{operator}"
        );
    }
}

fn plan(mutants: Vec<PlannedMutant>, pending: usize) -> MutationPlan {
    MutationPlan {
        id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
        files: vec![PlannedFile {
            path: "src/a.ts".to_owned(),
            source_sha256: "ab".repeat(32),
            instrumented_code: "SECRET SOURCE".to_owned(),
            static_test_files: vec!["test/a.test.ts".to_owned()],
        }],
        counts: MutationPlanCounts {
            total: mutants.len(),
            pending,
            pruned: PruneCounts::default(),
            ..MutationPlanCounts::default()
        },
        mutants,
        equivalents: Vec::new(),
        test_files: vec!["test/a.test.ts".to_owned()],
        reach_files: Vec::new(),
        test_file_reach: BTreeMap::new(),
        support_files: Vec::new(),
        no_test_files: false,
        framework_config_checked: false,
        probes: None,
        config_support_files: Vec::new(),
        setup_support_files: Vec::new(),
        imports_root_manifest: false,
        content_files: Vec::new(),
        skipped_files: Vec::new(),
        unmatched_paths: Vec::new(),
        reverts_skipped: Vec::new(),
        skipped_tests: Vec::new(),
        changed_test_files: Vec::new(),
        authored: Vec::new(),
        overlay_sources: BTreeMap::new(),
        overlay_file_test_files: BTreeMap::new(),
        server_fn_imports: BTreeMap::new(),
    }
}

fn outcome(results: &[(&str, MutantStatus)]) -> ScheduleOutcome {
    ScheduleOutcome {
        overlay_results: FxHashMap::default(),
        test_files: FxHashMap::default(),
        duplicate_test_ids: Vec::new(),
        dry_run_reused: 0,
        dry_run_missed: 0,
        dry_run_miss_reasons: BTreeMap::new(),
        dry_run_entries: Vec::new(),
        reach: None,
        reach_audit: None,
        interrupted: false,
        ready: None,
        results: results
            .iter()
            .map(|(id, status)| {
                (
                    (*id).to_owned(),
                    MutantOutcome {
                        flags: MutantOutcomeFlags::empty().with_value(
                            MutantOutcomeFlags::RETRIED,
                            matches!(*status, MutantStatus::Survived | MutantStatus::Timeout),
                        ),
                        verdict: MutantVerdict::Settled(SettledVerdict::from_store(
                            *status,
                            Killers {
                                killed_by: (*status == MutantStatus::Killed)
                                    .then(|| "test/a.test.ts::t1".to_owned()),
                                ..Killers::default()
                            },
                        )),
                        prune_reason: None,
                        covering_tests: vec!["test/a.test.ts::t1".to_owned()],
                        duration_ms: Some(4),
                        attempts: Vec::new(),
                        timeout_cause: None,
                        failure_kind: None,
                    },
                )
            })
            .collect::<FxHashMap<_, _>>(),
        baseline_failures: Vec::new(),
        lost_coverage: crate::mutation::scheduler::LostCoverage::default(),
        unloaded_paths: Vec::new(),
        undiscovered_test_files: Vec::new(),
        findings: Vec::new(),
        unretried: Vec::new(),
        capped: BTreeMap::new(),
        timings: ScheduleTimings::default(),
        workers: 1,
        cache_keys: FxHashMap::default(),
        promoted: Vec::new(),
        targets: Vec::new(),
        worker_modes: None,
    }
}

#[test]
fn a_pending_mutant_that_the_dry_run_never_hit_is_no_coverage() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Pending, None),
            planned("m3", Some(3), MutantDisposition::Pending, None),
        ],
        2,
    );
    let mut outcome = outcome(&[
        ("m1", MutantStatus::Killed),
        ("m3", MutantStatus::NoCoverage),
    ]);
    if let Some(result) = outcome.results.get_mut("m3") {
        result.covering_tests.clear();
    }
    let results = mutant_results(&plan, Some(&outcome));
    let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
    assert_eq!(
        statuses,
        vec![
            MutantStatus::Killed,
            MutantStatus::Pending,
            MutantStatus::NoCoverage,
        ]
    );
    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.coverage, Some(2.0 / 3.0));
}

#[test]
fn a_mutant_that_no_target_covers_is_pruned_and_leaves_score_and_coverage() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        2,
    );
    let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pruned)]);
    let results = mutant_results(&plan, Some(&outcome));
    assert_eq!(results[0].prune_reason, None);
    assert_eq!(results[1].status, MutantStatus::Pruned);
    assert_eq!(results[1].prune_reason.as_deref(), Some(NO_TARGET_COVERAGE));
    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.score, Some(1.0));
    assert_eq!(summary.coverage, Some(1.0));
}

#[test]
fn a_promoted_pending_mutant_reports_its_run_and_the_limit_cuts_nothing() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Pending, None),
            planned("m3", Some(3), MutantDisposition::Pending, None),
        ],
        2,
    );
    let reasons = |m2: MutantStatus| {
        let mut outcome = outcome(&[
            ("m1", MutantStatus::NoCoverage),
            ("m2", m2),
            ("m3", MutantStatus::NoCoverage),
        ]);
        outcome.promoted = vec!["m2".to_owned()];
        let results = mutant_results(&plan, Some(&outcome));
        let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
        assert_eq!(
            statuses,
            vec![MutantStatus::NoCoverage, m2, MutantStatus::NoCoverage]
        );
        completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &outcome.promoted,
        })
        .reasons
    };
    assert_eq!(
        reasons(MutantStatus::Killed),
        Vec::<MutationIncompleteReason>::new(),
        "each covered mutant ran, so the limit cut nothing"
    );
    assert_eq!(
        reasons(MutantStatus::Pending),
        vec![MutationIncompleteReason::TimeBudget],
        "a promoted mutant that did not run before the deadline is a time budget miss"
    );
}

#[test]
fn only_a_confirmed_crash_enters_the_score_after_worker_failures() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
            planned("m3", Some(3), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut outcome = outcome(&[
        ("m1", MutantStatus::Killed),
        ("m2", MutantStatus::Pending),
        ("m3", MutantStatus::RuntimeError),
    ]);
    let crash = outcome.results.get_mut("m1").expect("crash outcome");
    crash.verdict = MutantVerdict::Settled(SettledVerdict::from_store(
        MutantStatus::Killed,
        Killers::default(),
    ));
    crash.failure_kind = Some(fallow_output::MutantFailureKind::Crash);
    outcome
        .results
        .get_mut("m2")
        .expect("pending outcome")
        .flags = outcome
        .results
        .get_mut("m2")
        .expect("pending outcome")
        .flags
        .with(MutantOutcomeFlags::CLOCK_UNCONFIRMED);
    let results = mutant_results(&plan, Some(&outcome));
    let wire = serde_json::to_value(&results).expect("report JSON");
    assert_eq!(wire[0]["failure_kind"], "crash");
    assert_eq!(wire[1]["pending_reason"], "clock-unconfirmed");
    assert_eq!(
        fallow_output::MutationSummary::from_results(&results).score,
        Some(1.0)
    );
    assert_eq!(
        fallow_output::MutationSummary::from_results(&results[1..]).score,
        None
    );
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::empty(),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(completion.status, MutationCompletionStatus::Partial);
    assert_eq!(completion.reasons, [MutationIncompleteReason::RuntimeError]);
}

#[test]
fn a_mutant_over_the_time_cap_is_pending_with_its_reason_and_makes_the_run_partial() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pending)]);
    outcome.capped.insert(
        "m2".to_owned(),
        crate::mutation::scheduler::CappedMutant {
            covering_tests: 40,
            tests_run: 12,
            estimated_test_ms: 600_000,
            cap_ms: 180_000,
        },
    );
    let results = mutant_results(&plan, Some(&outcome));
    assert_eq!(
        results[1].pending_reason.as_deref(),
        Some("mutant-time-cap")
    );
    assert_eq!(results[1].tests_run, Some(12));
    assert_eq!(results[1].estimated_test_ms, Some(600_000));
    assert_eq!(results[1].time_cap_ms, Some(180_000));
    assert_eq!(results[0].pending_reason, None);
    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.mutant_time_capped, 1);
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::empty(),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &outcome.promoted,
    });
    assert_eq!(
        completion.reasons,
        vec![MutationIncompleteReason::MutantTimeCap],
        "the cap is no time budget miss"
    );
}

#[test]
fn only_a_no_coverage_mutant_carries_its_test_reach() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Pending, None),
            planned("m3", None, MutantDisposition::NoCoverage, None),
            planned("m4", Some(3), MutantDisposition::Pending, None),
        ],
        2,
    );
    let mut outcome = outcome(&[
        ("m1", MutantStatus::Killed),
        ("m2", MutantStatus::NoCoverage),
    ]);
    if let Some(result) = outcome.results.get_mut("m2") {
        result.covering_tests.clear();
    }
    let reach = |results: &[MutantResult]| -> Vec<(MutantStatus, Option<TestReachClass>)> {
        results
            .iter()
            .map(|result| {
                (
                    result.status,
                    result.test_reach.as_ref().map(|reach| reach.reach),
                )
            })
            .collect()
    };
    let results = mutant_results(&plan, Some(&outcome));
    let mocked = Some(TestReachClass::MockedOnly);
    assert_eq!(
        reach(&results),
        vec![
            (MutantStatus::Killed, None),
            (MutantStatus::NoCoverage, mocked),
            (MutantStatus::NoCoverage, mocked),
            (MutantStatus::Pending, None),
        ]
    );
    let entry = results[2].test_reach.as_ref().expect("a test reach");
    assert_eq!(entry.export_name.as_deref(), Some("add"));
    assert_eq!(entry.mocked_targets, vec!["src/a.ts"]);
    let value = serde_json::to_value(&results[2]).expect("serializes");
    assert_eq!(value["test_reach"]["reach"], "mocked-only");
    assert!(serde_json::to_value(&results[0]).expect("serializes")["test_reach"].is_null());

    let entries = plan_mutants(&plan);
    let plan_reach: Vec<Option<TestReachClass>> = entries
        .iter()
        .map(|entry| entry.test_reach.as_ref().map(|reach| reach.reach))
        .collect();
    assert_eq!(plan_reach, vec![None, None, mocked, None]);
}

#[test]
fn a_static_survivor_in_an_export_carries_the_test_files_that_name_it() {
    let direct = |export_name: Option<&str>| {
        Some(fallow_engine::mutation::MutantTestReach {
            reach: ExportTestReach::Direct,
            export_name: export_name.map(str::to_owned),
            tests: vec!["test/label.test.ts".to_owned()],
            mocked_targets: Vec::new(),
        })
    };
    let mut in_export = planned("m1", Some(1), MutantDisposition::Planned, None);
    in_export.test_reach = direct(Some("LABEL"));
    let mut outside = planned("m2", Some(2), MutantDisposition::Planned, None);
    outside.test_reach = direct(None);
    let mut in_function = planned("m3", Some(3), MutantDisposition::Planned, None);
    in_function.test_reach = direct(Some("LABEL"));
    let mut killed = planned("m4", Some(4), MutantDisposition::Planned, None);
    killed.test_reach = direct(Some("LABEL"));
    let plan = plan(vec![in_export, outside, in_function, killed], 0);
    let mut outcome = outcome(&[
        ("m1", MutantStatus::Survived),
        ("m2", MutantStatus::Survived),
        ("m3", MutantStatus::Survived),
        ("m4", MutantStatus::Killed),
    ]);
    for id in ["m1", "m2", "m4"] {
        if let Some(result) = outcome.results.get_mut(id) {
            result.flags = result.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
        }
    }
    let results = mutant_results(&plan, Some(&outcome));
    let value = serde_json::to_value(&results[0]).expect("serializes");
    assert_eq!(value["test_reach"]["reach"], "direct");
    assert_eq!(value["test_reach"]["export_name"], "LABEL");
    assert_eq!(
        value["test_reach"]["tests"],
        serde_json::json!(["test/label.test.ts"])
    );
    assert!(
        results[1..]
            .iter()
            .all(|result| result.test_reach.is_none()),
        "a static survivor outside each export, a survivor that runs in a test and a killed mutant get no test reach"
    );
}

#[test]
fn a_survivor_with_no_retry_carries_the_unretried_mark() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        1,
    );
    let mut budgeted = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
    budgeted.unretried = vec!["m2".to_owned()];
    if let Some(survivor) = budgeted.results.get_mut("m2") {
        survivor.flags = survivor.flags.without(MutantOutcomeFlags::RETRIED);
    }
    let marks: Vec<(bool, bool)> = mutant_results(&plan, Some(&budgeted))
        .iter()
        .map(|result| (result.retried, result.unretried))
        .collect();
    assert_eq!(marks, vec![(false, false), (false, true)]);
}

#[test]
fn plan_dispositions_and_schedule_outcomes_merge_into_one_status_each() {
    let plan = plan(
        vec![
            planned(
                "m1",
                Some(1),
                MutantDisposition::Planned,
                Some(function("add", 1)),
            ),
            planned(
                "m2",
                Some(2),
                MutantDisposition::Planned,
                Some(function("add", 1)),
            ),
            planned("m3", Some(3), MutantDisposition::Planned, None),
            planned("m4", Some(4), MutantDisposition::Pending, None),
            planned(
                "m5",
                None,
                MutantDisposition::NoCoverage,
                Some(function("sub", 9)),
            ),
            planned(
                "m6",
                None,
                MutantDisposition::Pruned(PruneReason::SideEffectSink),
                Some(function("sub", 9)),
            ),
        ],
        1,
    );
    let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
    let results = mutant_results(&plan, Some(&outcome));
    let statuses: Vec<MutantStatus> = results.iter().map(|result| result.status).collect();
    assert_eq!(
        statuses,
        vec![
            MutantStatus::Killed,
            MutantStatus::Survived,
            MutantStatus::Pending,
            MutantStatus::Pending,
            MutantStatus::NoCoverage,
            MutantStatus::Pruned,
        ]
    );
    assert_eq!(results[0].killed_by.as_deref(), Some("test/a.test.ts::t1"));
    assert_eq!(results[0].location.column, 10, "the column is 1-based");
    assert_eq!(results[5].prune_reason.as_deref(), Some("side-effect-sink"));
    assert_eq!(
        results
            .iter()
            .map(|result| result.retried)
            .collect::<Vec<_>>(),
        vec![false, true, false, false, false, false],
        "only the retried survivor carries the flag"
    );

    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.counts.total, 6);
    assert_eq!(
        summary.score,
        Some(0.5),
        "killed / (killed + survived); no_coverage stays out"
    );
    assert_eq!(
        summary.coverage,
        Some(0.8),
        "covered / (covered + no_coverage); the pending mutants count as covered"
    );

    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::empty(),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(
        completion.reasons,
        vec![
            MutationIncompleteReason::MutantLimit,
            MutationIncompleteReason::TimeBudget
        ],
        "m3 is planned with no outcome, m4 is after the limit"
    );
}

#[test]
fn skipped_tests_make_one_warning_with_file_line_and_name_and_no_completion_change() {
    use fallow_engine::mutation::{SkipKind, SkippedTest};
    let skipped = |line, kind, name: Option<&str>| SkippedTest {
        file: "src/a.test.ts".to_owned(),
        line,
        kind,
        name: name.map(str::to_owned),
    };
    let mut plan = plan(Vec::new(), 0);
    assert!(skipped_tests_finding(&plan).is_none());
    plan.skipped_tests = vec![skipped(5, SkipKind::Skip, Some("adds negatives"))];
    let finding = skipped_tests_finding(&plan).expect("one warning");
    assert_eq!(finding.code, "skipped-tests");
    assert_eq!(
        finding.message,
        "1 test is skipped or todo: src/a.test.ts:5 (adds negatives). A skipped test checks nothing, so it cannot kill a mutant. Run each test or remove it."
    );
    plan.skipped_tests = (1..=12)
        .map(|line| skipped(line, SkipKind::Todo, None))
        .collect();
    let finding = skipped_tests_finding(&plan).expect("one warning");
    assert!(
        finding
            .message
            .starts_with("12 tests are skipped or todo: src/a.test.ts:1, "),
        "{}",
        finding.message
    );
    assert!(
        finding.message.contains(" and 2 more. "),
        "{}",
        finding.message
    );
}

#[test]
fn a_sampled_out_mutant_is_pending_with_a_reason_and_makes_the_run_partial() {
    let mut plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", None, MutantDisposition::SampledOut, None),
        ],
        0,
    );
    plan.counts.sampled_out = 1;
    let outcome = outcome(&[("m1", MutantStatus::Killed)]);
    let results = mutant_results(&plan, Some(&outcome));
    assert_eq!(results[1].status, MutantStatus::Pending);
    assert_eq!(results[1].pending_reason.as_deref(), Some("sampled-out"));
    assert_eq!(results[0].pending_reason, None);
    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.counts.pending, 1);
    assert_eq!(summary.sampled_out, 1);
    let counts = plan_counts(&plan);
    assert_eq!((counts.pending, counts.sampled_out), (1, 1));
    let entries = plan_mutants(&plan);
    assert_eq!(entries[1].disposition, MutationPlanDisposition::Pending);
    assert_eq!(entries[1].pending_reason.as_deref(), Some("sampled-out"));
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::empty(),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(
        completion.reasons,
        vec![MutationIncompleteReason::SampledOut]
    );
}

#[test]
fn a_sampled_out_mutant_that_no_test_covers_is_no_coverage_without_a_reason() {
    let plan = plan(
        vec![planned("m1", None, MutantDisposition::SampledOut, None)],
        0,
    );
    let outcome = outcome(&[("m1", MutantStatus::NoCoverage)]);
    let results = mutant_results(&plan, Some(&outcome));
    assert_eq!(results[0].status, MutantStatus::NoCoverage);
    assert_eq!(results[0].pending_reason, None);
}

#[test]
fn functions_roll_up_by_file_and_span_with_their_survivors() {
    let plan = plan(
        vec![
            planned(
                "m1",
                Some(1),
                MutantDisposition::Planned,
                Some(function("add", 1)),
            ),
            planned(
                "m2",
                Some(2),
                MutantDisposition::Planned,
                Some(function("add", 1)),
            ),
            planned("m3", Some(3), MutantDisposition::Planned, None),
            planned(
                "m4",
                Some(4),
                MutantDisposition::Planned,
                Some(function("sub", 9)),
            ),
        ],
        0,
    );
    let outcome = outcome(&[
        ("m1", MutantStatus::Killed),
        ("m2", MutantStatus::Survived),
        ("m3", MutantStatus::Timeout),
        ("m4", MutantStatus::Survived),
    ]);
    let results = mutant_results(&plan, Some(&outcome));
    let functions = function_results(&plan, &results);
    type Shape<'a> = (
        Option<&'a str>,
        Option<u32>,
        usize,
        Option<f64>,
        Vec<&'a str>,
    );
    let shape: Vec<Shape<'_>> = functions
        .iter()
        .map(|function| {
            (
                function.name.as_deref(),
                function.line,
                function.counts.total,
                function.score,
                function.survived.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            (None, None, 1, Some(1.0), vec![]),
            (Some("add"), Some(1), 2, Some(0.5), vec!["m2"]),
            (Some("sub"), Some(9), 1, Some(0.0), vec!["m4"]),
        ]
    );
    assert!(functions[1].in_diff);
    assert_eq!(functions[1].end_line, Some(4));
    assert_eq!(
        completion(&CompletionFacts {
            plan: &plan,
            flags: CompletionFactsFlags::empty(),
            results: &results,
            baseline_failures: &[],
            unloaded_paths: &[],
            undiscovered_test_files: &[],
            promoted: &[],
        })
        .reasons,
        Vec::<MutationIncompleteReason>::new()
    );
}

#[test]
fn runtime_errors_skipped_files_baseline_failures_and_worktree_changes_make_a_run_partial() {
    let mut plan = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    plan.skipped_files.push(SkippedFile {
        path: "src/big.ts".to_owned(),
        reason: SkipReason::NotAnalyzed,
    });
    let outcome = outcome(&[("m1", MutantStatus::RuntimeError)]);
    let results = mutant_results(&plan, Some(&outcome));
    let failure = MutationBaselineFailure {
        file: Some("test/a.test.ts".to_owned()),
        test_id: None,
        message: Some("boom".to_owned()),
        mutant_ids: Vec::new(),
    };
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[failure],
        flags: CompletionFactsFlags::WORKTREE_CHANGED,
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(
        completion.reasons,
        vec![
            MutationIncompleteReason::RuntimeError,
            MutationIncompleteReason::SkippedFiles,
            MutationIncompleteReason::BaselineFailure,
            MutationIncompleteReason::WorktreeChanged,
        ]
    );
    assert_eq!(skipped_files(&plan)[0].reason, "not-analyzed");
}

#[test]
fn an_unretried_mutant_and_an_unchecked_worktree_make_a_run_partial() {
    let plan = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    let outcome = outcome(&[("m1", MutantStatus::Survived)]);
    let results = mutant_results(&plan, Some(&outcome));
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::WORKTREE_UNCHECKED.with(CompletionFactsFlags::UNRETRIED),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(
        completion.reasons,
        vec![
            MutationIncompleteReason::TimeBudget,
            MutationIncompleteReason::WorktreeUnchecked,
        ]
    );
}

/// Issue #6110: a signal leaves the same pending mutants as the time
/// budget, and the reason names the signal.
#[test]
fn a_signal_gives_the_reason_interrupted_and_not_the_time_budget() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        0,
    );
    let outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Pending)]);
    let results = mutant_results(&plan, Some(&outcome));
    let completion = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::UNRETRIED.with(CompletionFactsFlags::INTERRUPTED),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(completion.status, MutationCompletionStatus::Partial);
    assert_eq!(
        completion.reasons,
        vec![MutationIncompleteReason::Interrupted]
    );
}

#[test]
fn an_unloaded_file_that_a_dry_run_test_reaches_makes_a_run_partial() {
    let mut plan = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    plan.files.push(PlannedFile {
        path: "src/b.ts".to_owned(),
        source_sha256: "cd".repeat(32),
        instrumented_code: String::new(),
        static_test_files: Vec::new(),
    });
    let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::NoCoverage)])));
    let reasons = |unloaded: &[String]| {
        completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: unloaded,
            undiscovered_test_files: &[],
            promoted: &[],
        })
        .reasons
    };
    assert_eq!(
        reasons(&["src/a.ts".to_owned()]),
        vec![MutationIncompleteReason::UnloadedFiles],
        "a static test reaches src/a.ts, so the runner had to load it"
    );
    assert_eq!(
        reasons(&["src/b.ts".to_owned()]),
        Vec::new(),
        "no static test reaches src/b.ts, so it is a fact, not a fault"
    );
}

#[test]
fn a_static_test_file_that_the_runner_does_not_list_makes_a_run_partial() {
    let plan = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::Survived)])));
    let completion_with = |undiscovered: &[String]| {
        completion(&CompletionFacts {
            plan: &plan,
            results: &results,
            baseline_failures: &[],
            flags: CompletionFactsFlags::empty(),
            unloaded_paths: &[],
            undiscovered_test_files: undiscovered,
            promoted: &[],
        })
    };
    let partial = completion_with(&["test/integration.test.ts".to_owned()]);
    assert_eq!(partial.status, MutationCompletionStatus::Partial);
    assert_eq!(
        partial.reasons,
        vec![MutationIncompleteReason::TestFilesNotDiscovered],
        "a test that never ran can kill the survivor, so the survivor list is not conclusive"
    );
    assert_eq!(
        completion_with(&[]).status,
        MutationCompletionStatus::Complete
    );
}

#[test]
fn a_static_map_miss_takes_the_schedule_outcome() {
    let plan = plan(
        vec![
            planned("m1", None, MutantDisposition::NoCoverage, None),
            planned("m2", None, MutantDisposition::NoCoverage, None),
        ],
        0,
    );
    let results = mutant_results(&plan, Some(&outcome(&[("m1", MutantStatus::Killed)])));
    assert_eq!(results[0].status, MutantStatus::Killed);
    assert_eq!(results[0].killed_by.as_deref(), Some("test/a.test.ts::t1"));
    assert_eq!(results[1].status, MutantStatus::NoCoverage);
}

#[test]
fn a_cached_result_is_marked_in_the_report_and_counts_like_a_run() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut outcome = outcome(&[("m1", MutantStatus::Killed), ("m2", MutantStatus::Survived)]);
    if let Some(result) = outcome.results.get_mut("m1") {
        result.flags = result.flags.with(MutantOutcomeFlags::CACHED);
    }
    let results = mutant_results(&plan, Some(&outcome));
    assert!(results[0].cached);
    assert!(!results[1].cached);
    assert_eq!(
        fallow_output::MutationSummary::from_results(&results).score,
        Some(0.5)
    );
}

#[test]
fn plan_output_parts_carry_no_source_text() {
    let plan = plan(
        vec![planned(
            "m1",
            Some(1),
            MutantDisposition::Pruned(PruneReason::FrameworkConfig),
            None,
        )],
        0,
    );
    let files = serde_json::to_string(&plan_files(&plan)).expect("json");
    let mutants = serde_json::to_string(&plan_mutants(&plan)).expect("json");
    assert!(
        mutants.contains(r#""change":{"from":"+","to":"-"}"#),
        "{mutants}"
    );
    for text in [&files, &mutants] {
        assert!(!text.contains("SECRET SOURCE"));
        assert!(!text.contains("a + b"));
        assert!(!text.contains("a - b"));
    }
    assert!(mutants.contains(r#""disposition":"pruned""#), "{mutants}");
    assert!(
        mutants.contains(r#""prune_reason":"framework-config""#),
        "{mutants}"
    );
    assert!(files.contains("test/a.test.ts"), "{files}");
}

#[test]
fn the_build_tool_only_count_is_absent_when_zero() {
    let mut plan = plan(
        vec![planned(
            "m1",
            Some(1),
            MutantDisposition::Pruned(PruneReason::BuildToolOnly),
            None,
        )],
        0,
    );
    let mutants = serde_json::to_string(&plan_mutants(&plan)).expect("json");
    assert!(
        mutants.contains(r#""prune_reason":"build-tool-only""#),
        "{mutants}"
    );
    let without = serde_json::to_string(&plan_counts(&plan)).expect("json");
    assert!(!without.contains("pruned_build_tool_only"), "{without}");
    plan.counts.pruned.build_tool_only = 1;
    let with = serde_json::to_string(&plan_counts(&plan)).expect("json");
    assert!(with.contains(r#""pruned_build_tool_only":1"#), "{with}");
}

#[test]
fn results_carry_the_change_without_project_text() {
    let mut logical = planned("m1", Some(1), MutantDisposition::Planned, None);
    logical.mutant.operator = Operator::LogicalOperator;
    logical.mutant.original = "??".to_owned();
    logical.mutant.replacement = "&&".to_owned();
    logical.mutant.change = MutantChange::new("??", "&&");
    let mut string = planned("m2", Some(2), MutantDisposition::Planned, None);
    string.mutant.operator = Operator::StringLiteral;
    string.mutant.original = "\"SECRET SOURCE\"".to_owned();
    string.mutant.replacement = "\"\"".to_owned();
    string.mutant.change = MutantChange::new(MutantChange::STRING, "\"\"");
    let plan = plan(vec![logical, string], 2);
    let value = serde_json::to_value(mutant_results(&plan, None)).expect("json");
    assert_eq!(
        value[0]["change"],
        serde_json::json!({"from": "??", "to": "&&"})
    );
    assert_eq!(
        value[1]["change"],
        serde_json::json!({"from": "<string>", "to": "\"\""})
    );
    assert!(!value.to_string().contains("SECRET SOURCE"), "{value}");
}

#[test]
fn ignored_static_keeps_its_own_prune_reason_and_leaves_the_run_complete() {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
            planned("m3", Some(3), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut sched = outcome(&[
        ("m1", MutantStatus::Killed),
        ("m2", MutantStatus::Pruned),
        ("m3", MutantStatus::Pruned),
    ]);
    let m2 = sched.results.get_mut("m2").expect("m2");
    m2.flags = m2.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
    m2.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
    let m3 = sched.results.get_mut("m3").expect("m3");
    m3.prune_reason = Some(NO_TARGET_COVERAGE);

    let results = mutant_results(&plan, Some(&sched));
    assert_eq!(results[1].status, MutantStatus::Pruned);
    assert_eq!(
        results[1].prune_reason.as_deref(),
        Some(fallow_output::IGNORED_STATIC_REASON)
    );
    assert!(results[1].static_mutant);
    assert_eq!(results[2].prune_reason.as_deref(), Some(NO_TARGET_COVERAGE));

    let summary = fallow_output::MutationSummary::from_results(&results);
    assert_eq!(summary.ignored_static, 1);
    assert_eq!(summary.counts.pruned, 2);
    assert_eq!(summary.score, Some(1.0));
    assert_eq!(summary.coverage, Some(1.0));

    let done = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &[],
        flags: CompletionFactsFlags::empty(),
        unloaded_paths: &[],
        undiscovered_test_files: &[],
        promoted: &[],
    });
    assert_eq!(done.status, MutationCompletionStatus::Complete);
    assert!(done.reasons.is_empty());
}

#[test]
fn baseline_blocked_run_allows_all_ignored_static_but_still_blocks_uncovered_mutants() {
    let make_report = |mutants: Vec<MutantResult>| MutationReport {
        id_epoch: fallow_output::MUTATION_ID_EPOCH,
        schema_version: fallow_output::MutationSchemaVersion::V1,
        reach_audit: None,
        version: tool_version(),
        elapsed_ms: fallow_types::envelope::ElapsedMs(1),
        completion: MutationCompletion::from_reasons(vec![
            MutationIncompleteReason::BaselineFailure,
        ]),
        kill_matrix: fallow_output::MutationKillMatrix::default(),
        scope: fallow_output::MutationScopeOutput {
            kind: fallow_output::MutationScopeKind::All,
            base_ref: None,
        },
        runner: None,
        cache: None,
        resume: None,
        retry_scope: None,
        summary: fallow_output::MutationSummary::from_results(&mutants),
        functions: Vec::new(),
        mutants,
        no_test_files: false,
        baseline_failures: vec![MutationBaselineFailure {
            file: Some("test/unrelated.test.ts".to_owned()),
            test_id: Some("test/unrelated.test.ts::breaks".to_owned()),
            message: Some("boom".to_owned()),
            mutant_ids: Vec::new(),
        }],
        skipped_files: Vec::new(),
        unmatched_paths: Vec::new(),
        unmatched_path_reasons: Vec::new(),
        unloaded_paths: Vec::new(),
        worktree: fallow_output::MutationWorktreeCheck {
            checked: true,
            allow_dirty: false,
            dirty_at_start: Vec::new(),
            changed_paths: Vec::new(),
        },
        errors: Vec::new(),
        timings: fallow_output::MutationTimings::default(),
        files: Vec::new(),
        verdicts: None,
        typecheck: None,
        recheck: None,
        compare: None,
        gate_outcomes: None,
        recording: None,
        reverted_changes: None,
        survivor_causes: None,
        authored: None,
        journal_run_id: None,
    };

    let one = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    let mut sched = outcome(&[("m1", MutantStatus::Pruned)]);
    let m1 = sched.results.get_mut("m1").expect("m1");
    m1.flags = m1.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
    m1.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
    let only_ignored = make_report(mutant_results(&one, Some(&sched)));
    assert!(
        baseline_blocked_run_error(&only_ignored).is_none(),
        "intentional ignored-static skips preserve the partial report instead of failing exit 2"
    );

    let two = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", Some(2), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut sched_two = outcome(&[
        ("m1", MutantStatus::Pruned),
        ("m2", MutantStatus::NoCoverage),
    ]);
    let m1 = sched_two.results.get_mut("m1").expect("m1");
    m1.flags = m1.flags.with(MutantOutcomeFlags::STATIC_MUTANT);
    m1.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON);
    let with_blocked = make_report(mutant_results(&two, Some(&sched_two)));
    let err = baseline_blocked_run_error(&with_blocked)
        .expect("a non-ignored uncovered mutant with baseline failures still triggers exit 2");
    assert_eq!(err.code.as_deref(), Some("FALLOW_MUTATION_BASELINE_FAILED"));
}

pub(in crate::mutation) fn assert_partial_for_time_budget(sched: &ScheduleOutcome) {
    let plan = plan(
        vec![
            planned("m1", Some(1), MutantDisposition::Planned, None),
            planned("m2", None, MutantDisposition::NoCoverage, None),
        ],
        0,
    );
    let mut plan = plan;
    plan.mutants[1].file = "src/lazy.ts".into();
    let results = mutant_results(&plan, Some(sched));
    let done = completion(&CompletionFacts {
        plan: &plan,
        results: &results,
        baseline_failures: &baseline_failures(Some(sched)),
        flags: CompletionFactsFlags::empty()
            .with_value(CompletionFactsFlags::UNRETRIED, !sched.unretried.is_empty()),
        unloaded_paths: &sched.unloaded_paths,
        undiscovered_test_files: &sched.undiscovered_test_files,
        promoted: &sched.promoted,
    });
    let summary = fallow_output::MutationSummary::from_results(&results);
    assert!(
        done.reasons.contains(&MutationIncompleteReason::TimeBudget),
        "{done:?} {summary:?}"
    );
}

pub(in crate::mutation) fn assert_score_gate_fails(sched: &ScheduleOutcome) {
    use fallow_engine::programmatic::mutation::{mutation_gate_outcomes, run_exit_code};
    let plan = plan(
        vec![
            planned("p1", Some(1), MutantDisposition::Planned, None),
            planned("p2", Some(2), MutantDisposition::Planned, None),
        ],
        0,
    );
    let mut r = crate::mutation::verdicts::tests::report(mutant_results(&plan, Some(sched)));
    r.errors = findings(Some(sched));
    r.baseline_failures = baseline_failures(Some(sched));
    r.gate_outcomes = mutation_gate_outcomes(gate_measurements(&r), Some(90.), None);
    assert!(baseline_blocked_run_error(&r).is_none());
    assert_eq!(
        run_exit_code(&r),
        1,
        "{:?} {:?} {:?}",
        sched.results,
        r.errors,
        r.gate_outcomes
    );
}

pub(in crate::mutation) fn assert_null_score_fails_gate_at_zero(sched: &ScheduleOutcome) {
    use fallow_engine::programmatic::mutation::{mutation_gate_outcomes, run_exit_code};
    let plan = plan(
        vec![planned("m1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    let mut r = crate::mutation::verdicts::tests::report(mutant_results(&plan, Some(sched)));
    r.errors = findings(Some(sched));
    r.baseline_failures = baseline_failures(Some(sched));
    r.gate_outcomes = mutation_gate_outcomes(gate_measurements(&r), Some(90.), None);
    assert!(baseline_blocked_run_error(&r).is_none());
    assert_eq!(r.summary.score, None);
    assert_eq!(r.summary.coverage, Some(1.0), "a test reached the mutant");
    let gate = r
        .gate_outcomes
        .as_ref()
        .and_then(|gates| gates.get(&fallow_output::GateName::MutationMinScore))
        .expect("a gate entry");
    assert_eq!(gate.observed, Some(0.0));
    assert_eq!(gate.observed_adjustment.map(|it| it.count), Some(1));
    assert_eq!(run_exit_code(&r), 1);
}

pub(in crate::mutation) fn assert_no_score(sched: &ScheduleOutcome) {
    use fallow_engine::programmatic::mutation::mutation_gate_outcomes;
    let plan = plan(
        vec![planned("p1", Some(1), MutantDisposition::Planned, None)],
        0,
    );
    let mut r = crate::mutation::verdicts::tests::report(mutant_results(&plan, Some(sched)));
    r.errors = findings(Some(sched));
    r.baseline_failures = baseline_failures(Some(sched));
    let gates = mutation_gate_outcomes(gate_measurements(&r), Some(90.), None);
    assert!(
        r.summary.score.is_none(),
        "{:?} {:?} {gates:?}",
        sched.results,
        r.summary
    );
}
