use super::*;

fn counts(statuses: &[MutantStatus]) -> MutationStatusCounts {
    let mut counts = MutationStatusCounts::default();
    for status in statuses {
        counts.add(*status);
    }
    counts
}

#[test]
fn the_score_counts_executed_mutants_and_coverage_counts_reached_mutants() {
    let counts = counts(&[
        MutantStatus::Killed,
        MutantStatus::Killed,
        MutantStatus::Timeout,
        MutantStatus::Survived,
        MutantStatus::NoCoverage,
        MutantStatus::NoCoverage,
        MutantStatus::RuntimeError,
        MutantStatus::Flaky,
        MutantStatus::Pruned,
        MutantStatus::Pending,
    ]);
    assert_eq!(counts.total, 10);
    assert_eq!(counts.killed, 2);
    assert_eq!(counts.timeout, 1);
    assert_eq!(counts.survived, 1);
    assert_eq!(counts.no_coverage, 2);
    assert_eq!(counts.runtime_error, 1);
    assert_eq!(counts.flaky, 1);
    assert_eq!(counts.pruned, 1);
    assert_eq!(counts.pending, 1);
    assert_eq!(counts.score(), Some(0.75));
}

fn result(status: MutantStatus, covering_tests: &[&str]) -> MutantResult {
    MutantResult {
        location: MutantLocation {
            mutant_id: "m".to_owned(),
            file: "src/a.ts".to_owned(),
            line: 1,
            column: 1,
            span: (0, 1),
            operator: "arithmetic-operator".to_owned(),
            function: None,
            function_line: None,
            function_span: None,
            rank: None,
            change: None,
            in_logger_call: false,
        },
        status,
        prune_reason: None,
        pending_reason: None,
        tests_run: None,
        estimated_test_ms: None,
        time_cap_ms: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: None,
        covering_tests: covering_tests
            .iter()
            .map(|test| (*test).to_owned())
            .collect(),
        reliability_notes: Vec::new(),
        static_mutant: false,
        duration_ms: None,
        test_reach: None,
        retried: false,
        unretried: false,
        attempts: Vec::new(),
        cached: false,
        resumed: false,
        carried: false,
        type_error_codes: Vec::new(),
        rejected_before_tests: false,
        equivalence_hint: None,
        witness: None,
        timeout_cause: None,
        failure_kind: None,
        cause: None,
    }
}

#[test]
fn coverage_counts_executed_mutants_with_a_test_and_pending_mutants_as_covered() {
    let summary = MutationSummary::from_results(&[
        result(MutantStatus::Killed, &["t1"]),
        result(MutantStatus::Survived, &["t1"]),
        result(MutantStatus::RuntimeError, &["t2"]),
        result(MutantStatus::Pending, &[]),
        result(MutantStatus::NoCoverage, &[]),
        result(MutantStatus::Equivalent, &["t1"]),
        result(MutantStatus::Pruned, &[]),
    ]);
    assert_eq!(summary.score, Some(0.5));
    assert_eq!(summary.coverage, Some(0.8));
    assert_eq!(
        MutationSummary::from_results(&[result(MutantStatus::Pruned, &[])]).coverage,
        None
    );
}

#[test]
fn a_capped_run_reports_the_coverage_of_the_full_run() {
    let full = MutationSummary::from_results(&[
        result(MutantStatus::Killed, &["t1"]),
        result(MutantStatus::Survived, &["t1"]),
        result(MutantStatus::NoCoverage, &[]),
        result(MutantStatus::NoCoverage, &[]),
    ]);
    let capped = MutationSummary::from_results(&[
        result(MutantStatus::Killed, &["t1"]),
        result(MutantStatus::Pending, &[]),
        result(MutantStatus::NoCoverage, &[]),
        result(MutantStatus::NoCoverage, &[]),
    ]);
    assert_eq!(full.coverage, Some(0.5));
    assert_eq!(capped.coverage, Some(0.5));
    assert_eq!(full.score, Some(0.5));
    assert_eq!(capped.score, Some(1.0));
}

#[test]
fn equivalent_mutants_leave_the_score() {
    let mut counts = counts(&[
        MutantStatus::Killed,
        MutantStatus::Survived,
        MutantStatus::Survived,
    ]);
    assert_eq!(counts.score(), Some(1.0 / 3.0));
    counts.remove(MutantStatus::Survived);
    counts.add(MutantStatus::Equivalent);
    assert_eq!(counts.total, 3);
    assert_eq!(counts.survived, 1);
    assert_eq!(counts.equivalent, 1);
    assert_eq!(counts.score(), Some(0.5));
    counts.remove(MutantStatus::Timeout);
    assert_eq!(counts.total, 3, "removing an absent status changes nothing");
}

#[test]
fn verdict_documents_reject_unknown_fields_and_verdicts() {
    let valid: MutationVerdictInput = serde_json::from_value(serde_json::json!({
        "schema_version": "1",
        "verdicts": [{ "review_key": "abc", "verdict": "equivalent", "note": "same result" }]
    }))
    .expect("valid document");
    assert_eq!(valid.verdicts[0].verdict, MutationVerdictKind::Equivalent);
    for invalid in [
        serde_json::json!({ "schema_version": "1", "verdicts": [{ "review_key": "a", "verdict": "killed" }] }),
        serde_json::json!({ "schema_version": "1", "verdicts": [{ "review_key": "a", "verdict": "equivalent", "extra": 1 }] }),
        serde_json::json!({ "schema_version": "2", "verdicts": [] }),
        serde_json::json!({ "verdicts": [] }),
    ] {
        assert!(
            serde_json::from_value::<MutationVerdictInput>(invalid.clone()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn the_score_is_null_when_no_mutant_counts() {
    let excluded = counts(&[
        MutantStatus::RuntimeError,
        MutantStatus::Pruned,
        MutantStatus::Flaky,
    ]);
    assert_eq!(excluded.score(), None);
    assert_eq!(counts(&[MutantStatus::Survived]).score(), Some(0.0));
    assert_eq!(counts(&[MutantStatus::Timeout]).score(), Some(1.0));
}

#[test]
fn completion_is_partial_only_with_a_reason() {
    let complete = MutationCompletion::from_reasons(Vec::new());
    assert_eq!(complete.status, MutationCompletionStatus::Complete);
    let partial = MutationCompletion::from_reasons(vec![
        MutationIncompleteReason::TimeBudget,
        MutationIncompleteReason::RuntimeError,
        MutationIncompleteReason::TimeBudget,
    ]);
    assert_eq!(partial.status, MutationCompletionStatus::Partial);
    assert_eq!(
        partial.reasons,
        vec![
            MutationIncompleteReason::RuntimeError,
            MutationIncompleteReason::TimeBudget
        ]
    );
}

#[test]
fn a_mutant_result_serializes_flat_with_snake_case_status_and_no_source_text() {
    let result = MutantResult {
        location: MutantLocation {
            mutant_id: "m1".to_owned(),
            file: "src/math.ts".to_owned(),
            line: 2,
            column: 10,
            span: (40, 45),
            operator: "arithmetic".to_owned(),
            function: Some("add".to_owned()),
            function_line: Some(1),
            function_span: None,
            rank: Some(1),
            change: None,
            in_logger_call: false,
        },
        status: MutantStatus::NoCoverage,
        prune_reason: None,
        pending_reason: None,
        tests_run: None,
        estimated_test_ms: None,
        time_cap_ms: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: None,
        covering_tests: Vec::new(),
        reliability_notes: Vec::new(),
        static_mutant: false,
        duration_ms: None,
        test_reach: None,
        retried: false,
        unretried: false,
        attempts: Vec::new(),
        cached: false,
        resumed: false,
        carried: false,
        type_error_codes: Vec::new(),
        rejected_before_tests: false,
        equivalence_hint: None,
        witness: None,
        timeout_cause: None,
        failure_kind: None,
        cause: None,
    };
    let value = serde_json::to_value(&result).expect("serializes");
    assert_eq!(
        value,
        serde_json::json!({
            "mutant_id": "m1",
            "file": "src/math.ts",
            "line": 2,
            "column": 10,
            "span": [40, 45],
            "operator": "arithmetic",
            "function": "add",
            "function_line": 1,
            "rank": 1,
            "status": "no_coverage",
            "killing_tests": [],
            "kill_matrix_complete": false
        })
    );
}
#[test]
fn a_retried_mutant_serializes_each_attempt_in_run_order() {
    let attempt = |status, duration_ms, failure_kind| MutantAttempt {
        status,
        duration_ms: Some(duration_ms),
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: None,
        failure_kind,
        detail: None,
        watchdog: false,
    };
    let result = MutantResult {
        location: MutantLocation {
            mutant_id: "m1".to_owned(),
            file: "src/math.ts".to_owned(),
            line: 2,
            column: 10,
            span: (40, 45),
            operator: "arithmetic".to_owned(),
            function: None,
            function_line: None,
            function_span: None,
            rank: None,
            change: None,
            in_logger_call: false,
        },
        status: MutantStatus::Flaky,
        prune_reason: None,
        pending_reason: None,
        tests_run: None,
        estimated_test_ms: None,
        time_cap_ms: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: None,
        covering_tests: Vec::new(),
        reliability_notes: Vec::new(),
        static_mutant: false,
        duration_ms: Some(5000),
        test_reach: None,
        retried: true,
        unretried: false,
        attempts: vec![
            attempt(
                MutantStatus::Timeout,
                5000,
                Some(MutantFailureKind::Timeout),
            ),
            attempt(MutantStatus::Survived, 12, None),
        ],
        cached: false,
        resumed: false,
        carried: false,
        type_error_codes: Vec::new(),
        rejected_before_tests: false,
        equivalence_hint: None,
        witness: None,
        timeout_cause: None,
        failure_kind: None,
        cause: None,
    };
    let value = serde_json::to_value(&result).expect("serializes");
    assert_eq!(
        value["attempts"],
        serde_json::json!([
            {"status": "timeout", "duration_ms": 5000, "failure_kind": "timeout", "killing_tests": [], "kill_matrix_complete": false},
            {"status": "survived", "duration_ms": 12, "killing_tests": [], "kill_matrix_complete": false}
        ])
    );
    assert_eq!(value["retried"], serde_json::json!(true));
}

fn reverted(status: MutantStatus, witness: Option<MutantWitness>) -> MutantResult {
    let mut result = result(status, &["t"]);
    result.location.operator = crate::mutation_revert::REVERTED_CHANGE_OPERATOR.to_owned();
    result.witness = witness;
    result
}

fn witness(verdict: crate::mutation_replay::MutationReplayVerdict, inputs: u32) -> MutantWitness {
    MutantWitness {
        verdict,
        input_id: None,
        inputs_checked: inputs,
        reason: None,
    }
}

#[test]
fn the_summary_leaves_out_reverted_change_mutants() {
    let summary = MutationSummary::from_results(&[
        result(MutantStatus::Killed, &["t"]),
        reverted(MutantStatus::Survived, None),
        reverted(MutantStatus::Survived, None),
    ]);
    assert_eq!(summary.counts.total, 1);
    assert_eq!(summary.counts.survived, 0);
    assert_eq!(summary.score, Some(1.0));
}

#[test]
fn a_reverted_change_outcome_reads_the_status_and_the_witness() {
    use crate::mutation_replay::MutationReplayVerdict as Verdict;
    use crate::mutation_revert::MutationRevertOutcome as Outcome;
    let cases = [
        (reverted(MutantStatus::Killed, None), Outcome::Detected),
        (reverted(MutantStatus::Timeout, None), Outcome::Detected),
        (
            reverted(MutantStatus::Survived, Some(witness(Verdict::Witness, 1))),
            Outcome::Unprotected,
        ),
        (
            reverted(
                MutantStatus::Survived,
                Some(witness(Verdict::NoWitnessFound, 3)),
            ),
            Outcome::NoDifferenceFound,
        ),
        (
            reverted(
                MutantStatus::Survived,
                Some(witness(Verdict::NoWitnessFound, 0)),
            ),
            Outcome::Survived,
        ),
        (
            reverted(MutantStatus::Survived, Some(witness(Verdict::Unstable, 2))),
            Outcome::Survived,
        ),
        (reverted(MutantStatus::Survived, None), Outcome::Survived),
        (
            reverted(MutantStatus::CompileError, None),
            Outcome::CompileError,
        ),
        (
            reverted(MutantStatus::NoCoverage, None),
            Outcome::NoCoverage,
        ),
        (reverted(MutantStatus::Flaky, None), Outcome::Inconclusive),
    ];
    for (result, outcome) in &cases {
        assert_eq!(Outcome::of(result), *outcome, "{:?}", result.status);
    }
    let results: Vec<MutantResult> = cases.into_iter().map(|(result, _)| result).collect();
    let section =
        crate::mutation_revert::MutationRevertedChanges::from_results(&results, Vec::new(), None);
    assert_eq!(section.counts.total, 10);
    assert_eq!(section.counts.detected, 2);
    assert_eq!(section.counts.unprotected, 1);
    assert_eq!(section.counts.no_difference_found, 1);
    assert_eq!(section.counts.survived, 3);
    assert_eq!(section.counts.inconclusive, 1);
}

#[test]
fn ignored_static_mutants_count_in_pruned_and_coverage_not_in_score() {
    let mut ignored = result(MutantStatus::Pruned, &["test/a.test.ts::loads"]);
    ignored.prune_reason = Some(IGNORED_STATIC_REASON.to_owned());
    ignored.static_mutant = true;

    let mut static_rule_pruned = result(MutantStatus::Pruned, &[]);
    static_rule_pruned.prune_reason = Some("side-effect-sink".to_owned());

    let summary = MutationSummary::from_results(&[
        result(MutantStatus::Killed, &["t"]),
        result(MutantStatus::Survived, &["t"]),
        result(MutantStatus::NoCoverage, &[]),
        ignored,
        static_rule_pruned,
    ]);
    assert_eq!(summary.counts.total, 5);
    assert_eq!(summary.counts.pruned, 2);
    assert_eq!(summary.ignored_static, 1);
    assert_eq!(summary.score, Some(0.5));
    // Covered: 1 killed + 1 survived + 1 ignored-static = 3; uncovered = 1 -> 0.75.
    assert_eq!(summary.coverage, Some(0.75));

    let with_ignored = serde_json::to_value(summary).expect("serializes");
    assert_eq!(with_ignored["ignored_static"], serde_json::json!(1));

    let without_ignored = serde_json::to_value(MutationSummary::from_results(&[result(
        MutantStatus::Killed,
        &["t"],
    )]))
    .expect("serializes");
    assert!(
        without_ignored.get("ignored_static").is_none(),
        "default summary omits zero ignored_static: {without_ignored}"
    );
}
