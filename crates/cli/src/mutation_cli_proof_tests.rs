use super::*;

/// The killing test of `m2` also fails with no active mutant. No other test
/// detects `m2`, so the gate counts it as a survivor.
#[test]
fn a_gate_does_not_pass_because_an_unproven_kill_left_the_score() {
    let mut run = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::RuntimeError),
        ],
        vec![MutationIncompleteReason::RuntimeError],
    );
    run.errors = vec![fallow_output::MutationRunFinding {
        code: fallow_output::UNPROVEN_KILL_CODE.to_owned(),
        message: "the same error occurs with no active mutant".to_owned(),
        mutant_id: Some(run.mutants[1].location.mutant_id.clone()),
        stderr_tail: None,
    }];
    assert_eq!(run.summary.score, Some(1.0));
    run.gate_outcomes =
        crate::gates::mutation_gate_outcomes(gate_measurements(&run), Some(90.0), None);
    assert_eq!(run_exit_code(&run), 1);

    let entry = serde_json::to_value(&run.gate_outcomes).expect("gate entry");
    assert_eq!(
        entry["mutation-min-score"],
        serde_json::json!({
            "status": "fail",
            "enforced": true,
            "observed": 50.0,
            "threshold": 90.0,
            "observed_adjustment": { "reason": "unproven-kill", "count": 1 }
        })
    );
    let text = run_text(
        &run,
        &RunReportOptions {
            min_score: Some(90.0),
            ..OPTIONS
        },
    );
    assert!(
        text.contains(
            "The minimum compares 50.0%: 1 mutant with an unproven kill counts as a survivor."
        ),
        "{text}"
    );
}

/// The target-first mode has no survivors, so an unproven kill must not give
/// its score gate a value.
#[test]
fn a_target_first_run_has_no_score_for_the_gate() {
    let mut run = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::RuntimeError),
        ],
        vec![MutationIncompleteReason::RuntimeError],
    );
    run.errors = vec![fallow_output::MutationRunFinding {
        code: fallow_output::UNPROVEN_KILL_CODE.to_owned(),
        message: "the same error occurs with no active mutant".to_owned(),
        mutant_id: Some(run.mutants[1].location.mutant_id.clone()),
        stderr_tail: None,
    }];
    run.kill_matrix.target_mode = Some(fallow_output::MutationKillMatrixTargetMode::TargetFirst);
    run.withhold_target_first_scores();
    run.gate_outcomes =
        crate::gates::mutation_gate_outcomes(gate_measurements(&run), Some(90.0), None);

    let gate = run
        .gate_outcomes
        .as_ref()
        .and_then(|gates| gates.get(&GateName::MutationMinScore))
        .expect("a gate entry");
    assert_eq!(gate.status, GateStatus::Skipped);
    assert_eq!(run_exit_code(&run), 0);
}

/// The one survivor of this run lost its test and is `runtime_error`, so the
/// score is 100%. The gate must not pass because the mutant left the score.
#[test]
fn a_gate_does_not_pass_on_a_run_with_an_unreliable_baseline() {
    let gated_run = |min_score, min_coverage| {
        let mut unreliable = report(
            vec![
                mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
                mutant("m2", "src/a.ts", 2, MutantStatus::RuntimeError),
            ],
            vec![MutationIncompleteReason::BaselineFailure],
        );
        unreliable.errors = vec![fallow_output::MutationRunFinding {
            code: fallow_output::UNRELIABLE_BASELINE_CODE.to_owned(),
            message: "this run is not reliable".to_owned(),
            mutant_id: None,
            stderr_tail: None,
        }];
        assert_eq!(unreliable.summary.score, Some(1.0));
        assert_eq!(unreliable.summary.coverage, Some(1.0));
        let measured = gate_measurements(&unreliable);
        unreliable.gate_outcomes =
            crate::gates::mutation_gate_outcomes(measured, min_score, min_coverage);
        unreliable
    };
    for (name, minimums) in [
        (GateName::MutationMinScore, (Some(80.0), None)),
        (GateName::MutationMinCoverage, (None, Some(80.0))),
    ] {
        let mut unreliable = gated_run(minimums.0, minimums.1);
        let gates = unreliable.gate_outcomes.as_ref().expect("a gate entry");
        assert_eq!(
            gates.get(&name).map(|gate| gate.status),
            Some(GateStatus::Skipped)
        );
        let error = unreliable_gate_error(&unreliable).expect("no gate verdict");
        assert_eq!(error.exit_code, 2);
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNRELIABLE_BASELINE")
        );
        let text = run_text(
            &unreliable,
            &RunReportOptions {
                min_score: minimums.0,
                min_coverage: minimums.1,
                ..OPTIONS
            },
        );
        assert!(text.contains("80%: not measured"), "{text}");
        if let Some(gates) = &mut unreliable.gate_outcomes {
            gates.make_advisory();
        }
        assert!(unreliable_gate_error(&unreliable).is_none(), "report only");
    }
    assert!(unreliable_gate_error(&gated_run(None, None)).is_none());
}
