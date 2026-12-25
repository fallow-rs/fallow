use std::path::Path;
use std::time::Duration;

use fallow_config::{MutationConfig, MutationOperatorName, OutputFormat};
use fallow_mutation_runner::MutationRunScope;
use fallow_output::{
    GateName, GateStatus, MutantLocation, MutantResult, MutantStatus, MutantTestReach,
    MutationBaselineFailure, MutationCompletion, MutationFunctionResult, MutationIncompleteReason,
    MutationPlanCountsOutput, MutationPlanDisposition, MutationPlanFile, MutationPlanMutant,
    MutationPlanOutput, MutationPlanSchemaVersion, MutationReport, MutationSchemaVersion,
    MutationScopeKind, MutationScopeOutput, MutationStatusCounts, MutationSummary, MutationTimings,
    MutationWorktreeCheck, TestReachClass,
};
use fallow_types::envelope::{ElapsedMs, ToolVersion};

use super::*;
use crate::mutation_human::{
    CodeExcerpt, CodeLookup, RunReportOptions, render_inspect, render_plan, render_run,
};

/// The human output without color codes, so a snapshot shows the text.
fn plain(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        output.push(ch);
    }
    output
}

fn excerpt(before: &str, original: &str, replacement: &str, after: &str) -> CodeExcerpt {
    CodeExcerpt {
        before: before.to_owned(),
        original: original.to_owned(),
        replacement: replacement.to_owned(),
        after: after.to_owned(),
    }
}

/// Renders a run report as plain text.
fn run_text(report: &MutationReport, options: &RunReportOptions<'_>) -> String {
    plain(&render_run(report, options))
}

const OPTIONS: RunReportOptions<'static> = RunReportOptions {
    min_score: None,
    min_coverage: None,
    code: None,
    inspect_flags: Some(""),
    concurrency_source: None,
};

fn input(root: &Path, args: MutationArgs, config: MutationConfig) -> MutationCliInput<'_> {
    MutationCliInput {
        root,
        config_path: None,
        root_flag: None,
        output_file: None,
        allow_remote_extends: false,
        no_cache: false,
        production: None,
        threads: 1,
        changed_since: None,
        diff_file: None,
        quiet: true,
        output: OutputFormat::Json,
        json_style: JsonStyle::default(),
        config,
        args,
        subcommand: None,
        host: None,
    }
}

#[test]
fn mutation_cli_resolves_as_cli_surface() {
    let root = Path::new("/repo");
    let options = run_options(&MutationCliInput {
        host: Some(crate::run_inputs::cli_host(None)),
        ..input(root, MutationArgs::default(), MutationConfig::default())
    })
    .expect("run options");
    let surface = options.analysis.host.map(|host| host.surface);
    assert_eq!(surface, Some(fallow_config::Surface::Cli));
}

#[test]
fn durations_take_a_unit_and_reject_zero_and_garbage() {
    let cases: [(&str, Option<Duration>); 9] = [
        ("90", Some(Duration::from_secs(90))),
        ("90s", Some(Duration::from_secs(90))),
        ("1500ms", Some(Duration::from_millis(1500))),
        ("10m", Some(Duration::from_secs(600))),
        ("2h", Some(Duration::from_secs(7200))),
        ("0s", None),
        ("", None),
        ("5d", None),
        ("m5", None),
    ];
    for (text, expected) in cases {
        assert_eq!(parse_duration(text), expected, "{text}");
    }
}

#[test]
fn mutation_kill_matrix_flag_reaches_the_run_options() {
    use clap::Parser;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: MutationArgs,
    }

    let command = Command::try_parse_from(["mutation", "--kill-matrix"])
        .expect("--kill-matrix must select complete killing-test evidence");
    let options = run_options(&input(
        Path::new("/project"),
        command.args,
        MutationConfig::default(),
    ))
    .unwrap();
    assert!(
        options.kill_matrix,
        "the API must receive the requested matrix mode"
    );
    let normal = run_options(&input(
        Path::new("/project"),
        MutationArgs::default(),
        MutationConfig::default(),
    ))
    .unwrap();
    assert!(
        !normal.kill_matrix,
        "normal runs keep first-killer behavior"
    );
}

#[test]
fn mutation_kill_matrix_for_targets_reach_the_run_options_and_exclude_the_full_matrix() {
    use clap::Parser;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: MutationArgs,
    }

    let command = Command::try_parse_from([
        "mutation",
        "src/a.ts",
        "--kill-matrix-for",
        "test/a.test.ts",
        "--kill-matrix-for",
        "test/b.test.ts::adds, then rounds",
    ])
    .expect("each flag takes one target");
    let mut args = command.args;
    assert_eq!(
        std::mem::take(&mut args.paths),
        [PathBuf::from("src/a.ts")],
        "a target does not take the positional paths"
    );
    let options = run_options(&input(
        Path::new("/project"),
        args,
        MutationConfig::default(),
    ))
    .unwrap();
    assert_eq!(
        options.kill_matrix_targets,
        ["test/a.test.ts", "test/b.test.ts::adds, then rounds"]
    );
    assert!(!options.kill_matrix);
    assert!(
        Command::try_parse_from(["mutation", "--kill-matrix", "--kill-matrix-for", "t.ts"])
            .is_err(),
        "the full matrix and the target matrix are exclusive"
    );

    let plan = MutationArgs {
        plan: true,
        kill_matrix_for: vec!["test/a.test.ts".to_owned()],
        ..MutationArgs::default()
    };
    let error = run_inner(&input(
        Path::new("/project"),
        plan,
        MutationConfig::default(),
    ))
    .expect_err("a plan cannot collect test outcomes");
    assert!(
        error.message.contains("--kill-matrix-for requires a run"),
        "{}",
        error.message
    );
}

#[test]
fn mutation_plan_rejects_a_kill_matrix_before_analysis() {
    let args = MutationArgs {
        plan: true,
        kill_matrix: true,
        ..MutationArgs::default()
    };
    let error = run_inner(&input(
        Path::new("/project"),
        args,
        MutationConfig::default(),
    ))
    .expect_err("a plan cannot collect test outcomes");
    assert_eq!(error.exit_code, 2);
    assert!(
        error.message.contains("--kill-matrix requires a run"),
        "{}",
        error.message
    );
}

#[test]
fn flags_win_over_config_and_config_fills_the_gaps() {
    let root = Path::new("/project");
    let config = MutationConfig {
        operators: Some(vec![MutationOperatorName::RemovedCall]),
        concurrency: Some(3),
        min_score: Some(60.0),
        mutants_per_line: Some(2),
        function_scope: Some(true),
        ..MutationConfig::default()
    };
    let from_config = run_options(&input(root, MutationArgs::default(), config.clone())).unwrap();
    assert_eq!(
        from_config.operators, None,
        "the API plan applies the config operators, so CLI and MCP share one rule"
    );
    assert_eq!(from_config.concurrency, Some(3));
    assert_eq!(
        from_config.mutants_per_line, None,
        "the API applies these config keys, so CLI and MCP share one rule"
    );
    assert!(!from_config.function_scope);
    assert_eq!(from_config.scope, MutationRunScope::Changed { base: None });
    assert!(!from_config.allow_side_effects);

    let args = MutationArgs {
        operators: vec!["arithmetic-operator".to_owned(), "return-value".to_owned()],
        concurrency: Some(1),
        min_score: Some(90.0),
        mutants_per_line: Some(1),
        all: true,
        allow_side_effects: true,
        time_budget: Some("2m".to_owned()),
        setup_timeout: Some("5m".to_owned()),
        ..MutationArgs::default()
    };
    let flagged = input(root, args, config);
    let from_flags = run_options(&flagged).unwrap();
    assert_eq!(
        from_flags.operators,
        Some(vec![Operator::ArithmeticOperator, Operator::ReturnValue])
    );
    assert_eq!(from_flags.concurrency, Some(1));
    assert_eq!(from_flags.mutants_per_line, Some(1), "the flag wins");
    assert_eq!(from_flags.scope, MutationRunScope::All);
    assert!(from_flags.allow_side_effects);
    assert_eq!(from_flags.time_budget, Some(Duration::from_secs(120)));
    assert_eq!(from_flags.runner_timeout, Some(Duration::from_secs(300)));
    assert_eq!(min_score(&flagged).unwrap(), Some(90.0));
}

#[test]
fn a_recheck_never_samples_whatever_the_config_and_the_flags_say() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/add.js"),
        "export const add = (a, b) => a + b;\n",
    )
    .unwrap();
    let digest = crate::mutation_inspect::sha256_hex(b"export const add = (a, b) => a + b;\n");
    let report = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [{
            "mutant_id": "a", "file": "src/add.js", "line": 1, "column": 1,
            "span": [0, 1], "operator": "x", "status": "survived",
        }],
        "files": [{ "path": "src/add.js", "source_sha256": digest }],
    });
    let report_path = dir.path().join("report.json");
    std::fs::write(&report_path, serde_json::to_vec(&report).unwrap()).unwrap();
    let selection = recheck::select(&report_path, dir.path(), &[], None).unwrap();

    let config = MutationConfig {
        mutants_per_line: Some(2),
        function_scope: Some(true),
        ..MutationConfig::default()
    };
    let args = MutationArgs {
        mutants_per_line: Some(3),
        function_scope: true,
        ..MutationArgs::default()
    };
    let rechecking = input(dir.path(), args, config);
    let mut options = run_options(&rechecking).unwrap();
    apply_recheck(&rechecking, &mut options, Some(&selection)).unwrap();

    assert_eq!(options.mutants_per_line, None);
    assert!(!options.function_scope);
    assert_eq!(options.mutant_ids, ["a"]);
}

#[test]
fn invalid_flags_and_scope_conflicts_exit_2() {
    let root = Path::new("/project");
    let cases: [(MutationArgs, Option<&str>, &str); 8] = [
        (
            MutationArgs {
                operators: vec!["bogus".to_owned()],
                ..MutationArgs::default()
            },
            None,
            "unknown mutation operator `bogus`",
        ),
        (
            MutationArgs {
                time_budget: Some("soon".to_owned()),
                ..MutationArgs::default()
            },
            None,
            "not a duration",
        ),
        (
            MutationArgs {
                setup_timeout: Some("later".to_owned()),
                ..MutationArgs::default()
            },
            None,
            "--setup-timeout `later` is not a duration",
        ),
        (
            MutationArgs {
                concurrency: Some(0),
                ..MutationArgs::default()
            },
            None,
            "--concurrency must be at least 1",
        ),
        (
            MutationArgs {
                max_mutants: Some(0),
                ..MutationArgs::default()
            },
            None,
            "--max-mutants must be at least 1",
        ),
        (
            MutationArgs {
                mutants_per_line: Some(0),
                ..MutationArgs::default()
            },
            None,
            "--mutants-per-line must be at least 1",
        ),
        (
            MutationArgs {
                all: true,
                ..MutationArgs::default()
            },
            Some("main"),
            "cannot be combined with --changed-since",
        ),
        (
            MutationArgs {
                paths: vec!["src".into()],
                ..MutationArgs::default()
            },
            Some("main"),
            "cannot be combined with --changed-since",
        ),
    ];
    for (args, changed_since, needle) in cases {
        let mut cli = input(root, args, MutationConfig::default());
        cli.changed_since = changed_since;
        let error = run_options(&cli).unwrap_err();
        assert_eq!(error.exit_code, 2);
        assert!(error.message.contains(needle), "{}", error.message);
    }
    let out_of_range = input(
        root,
        MutationArgs {
            min_score: Some(101.0),
            ..MutationArgs::default()
        },
        MutationConfig::default(),
    );
    assert!(
        min_score(&out_of_range)
            .unwrap_err()
            .message
            .contains("between 0 and 100")
    );
}

fn mutant(id: &str, file: &str, rank: u32, status: MutantStatus) -> MutantResult {
    MutantResult {
        location: MutantLocation {
            mutant_id: id.to_owned(),
            file: file.to_owned(),
            line: rank + 1,
            column: 10,
            span: (rank * 10, rank * 10 + 5),
            operator: "arithmetic-operator".to_owned(),
            function: Some("add".to_owned()),
            function_line: Some(1),
            function_span: None,
            rank: Some(rank),
            change: None,
            in_logger_call: false,
        },
        status,
        prune_reason: (status == MutantStatus::Pruned).then(|| "side-effect-sink".to_owned()),
        pending_reason: None,
        tests_run: None,
        estimated_test_ms: None,
        time_cap_ms: None,
        killed_by: (status == MutantStatus::Killed).then(|| "test/a.test.ts::adds".to_owned()),
        covering_tests: if matches!(status, MutantStatus::Survived | MutantStatus::Killed) {
            vec![
                "test/a.test.ts::adds".to_owned(),
                "test/a.test.ts::subtracts".to_owned(),
            ]
        } else {
            Vec::new()
        },
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        reliability_notes: Vec::new(),
        static_mutant: false,
        duration_ms: Some(3),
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

fn report(mutants: Vec<MutantResult>, reasons: Vec<MutationIncompleteReason>) -> MutationReport {
    let mut counts = MutationStatusCounts::default();
    for mutant in &mutants {
        counts.add_result(mutant);
    }
    MutationReport {
        id_epoch: fallow_output::MUTATION_ID_EPOCH,
        schema_version: MutationSchemaVersion::V1,
        reach_audit: None,
        version: ToolVersion("0.0.0".to_owned()),
        elapsed_ms: ElapsedMs(0),
        completion: MutationCompletion::from_reasons(reasons),
        scope: MutationScopeOutput {
            kind: MutationScopeKind::Changed,
            base_ref: Some("origin/main".to_owned()),
        },
        runner: None,
        cache: None,
        resume: None,
        retry_scope: None,
        summary: MutationSummary::from_results(&mutants),
        kill_matrix: fallow_output::MutationKillMatrix::default(),
        functions: Vec::<MutationFunctionResult>::new(),
        mutants,
        no_test_files: false,
        baseline_failures: Vec::new(),
        skipped_files: Vec::new(),
        unmatched_paths: Vec::new(),
        unmatched_path_reasons: Vec::new(),
        unloaded_paths: Vec::new(),
        worktree: MutationWorktreeCheck {
            checked: true,
            allow_dirty: false,
            dirty_at_start: Vec::new(),
            changed_paths: Vec::new(),
        },
        errors: Vec::new(),
        timings: MutationTimings::default(),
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
    }
}

/// The report with the gate entry of `min_score`, as the run sets it before
/// the serialization.
fn gated(mut report: MutationReport, min_score: Option<f64>) -> MutationReport {
    report.gate_outcomes =
        crate::gates::mutation_gate_outcomes(report.summary.score, min_score, None, None);
    report
}

#[test]
fn exit_code_is_1_only_when_a_minimum_is_set_and_missed() {
    let half = || {
        report(
            vec![
                mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
                mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
            ],
            Vec::new(),
        )
    };
    assert_eq!(run_exit_code(&gated(half(), None)), 0);
    assert_eq!(run_exit_code(&gated(half(), Some(50.0))), 0);
    assert_eq!(run_exit_code(&gated(half(), Some(50.1))), 1);
    let unscored = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Pruned)],
        Vec::new(),
    );
    assert_eq!(run_exit_code(&gated(unscored, Some(100.0))), 0);
}

#[test]
fn the_exit_code_reads_the_gate_entry_and_not_the_score() {
    let mut failed = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    let mut gates = fallow_output::GateOutcomes::new();
    gates.insert(
        fallow_output::GateName::MutationMinScore,
        fallow_output::GateOutcome::measured(fallow_output::GateStatus::Fail, true, 100.0, 80.0),
    );
    failed.gate_outcomes = Some(gates);
    assert_eq!(run_exit_code(&failed), 1);
    failed.gate_outcomes = None;
    assert_eq!(run_exit_code(&failed), 0);

    let mut coverage_failed = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    let mut gates = fallow_output::GateOutcomes::new();
    gates.insert(
        fallow_output::GateName::MutationMinScore,
        fallow_output::GateOutcome::measured(fallow_output::GateStatus::Pass, true, 100.0, 80.0),
    );
    gates.insert(
        fallow_output::GateName::MutationMinCoverage,
        fallow_output::GateOutcome::measured(fallow_output::GateStatus::Fail, true, 50.0, 80.0),
    );
    coverage_failed.gate_outcomes = Some(gates);
    assert_eq!(run_exit_code(&coverage_failed), 1);
}

/// Every score and minimum on a half-percent grid: the exit code is 1
/// exactly when the published entry is an enforced fail, and that is the
/// rule `score * 100 < minimum`.
#[test]
fn the_exit_code_and_the_gate_entry_agree_on_a_grid_of_scores() {
    let base = report(Vec::new(), Vec::new());
    for score_step in 0..=200_u32 {
        let score = f64::from(score_step) / 200.0;
        for minimum in 0..=100_u32 {
            let minimum = f64::from(minimum);
            let mut report = base.clone();
            report.summary.score = Some(score);
            let report = gated(report, Some(minimum));
            let entry = report
                .gate_outcomes
                .as_ref()
                .and_then(|gates| gates.get(&fallow_output::GateName::MutationMinScore))
                .expect("a minimum gives an entry");
            let exit = run_exit_code(&report);
            assert_eq!(
                exit,
                u8::from(entry.fails_run()),
                "score {score}, minimum {minimum}"
            );
            assert_eq!(
                exit,
                u8::from(score * 100.0 < minimum),
                "score {score}, minimum {minimum}"
            );
        }
    }
}

#[test]
fn a_recheck_drops_the_configured_minimum_so_its_report_has_no_gate_object() {
    let dir = tempfile::tempdir().unwrap();
    let source = "export const add = (a, b) => a + b;\n";
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/add.js"), source).unwrap();
    let saved = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [{
            "mutant_id": "a", "file": "src/add.js", "line": 1, "column": 1,
            "span": [0, 1], "operator": "x", "status": "survived",
        }],
        "files": [{
            "path": "src/add.js",
            "source_sha256": crate::mutation_inspect::sha256_hex(source.as_bytes()),
        }],
    });
    let path = dir.path().join("report.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let config = MutationConfig {
        min_score: Some(80.0),
        min_coverage: Some(70.0),
        ..MutationConfig::default()
    };
    let cli = input(dir.path(), MutationArgs::default(), config);
    let mut options = run_options(&cli).unwrap();
    assert_eq!(
        apply_recheck(&cli, &mut options, None).unwrap(),
        MutationThresholds {
            min_score: Some(80.0),
            min_coverage: Some(70.0),
        }
    );
    let selection = recheck::select(&path, dir.path(), &[], None).unwrap();
    let thresholds = apply_recheck(&cli, &mut options, Some(&selection)).unwrap();
    assert_eq!(thresholds, MutationThresholds::default());
    let mut rechecked = report(Vec::new(), Vec::new());
    rechecked.gate_outcomes = crate::gates::mutation_gate_outcomes(
        rechecked.summary.score,
        thresholds.min_score,
        rechecked.summary.coverage,
        thresholds.min_coverage,
    );
    assert!(rechecked.gate_outcomes.is_none());
    assert_eq!(run_exit_code(&rechecked), 0);
}

#[test]
fn the_report_has_a_gate_object_only_when_a_minimum_applies() {
    let half = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
        ],
        Vec::new(),
    );
    let ungated = serialize_mutation_json_output(gated(half.clone(), None)).unwrap();
    assert!(ungated.get("gate_outcomes").is_none(), "{ungated}");
    let json = serialize_mutation_json_output(gated(half, Some(80.0))).unwrap();
    assert_eq!(
        json["gate_outcomes"],
        serde_json::json!({
            "mutation-min-score": {
                "status": "fail",
                "enforced": true,
                "observed": 50.0,
                "threshold": 80.0
            }
        })
    );
}

fn baseline_failure(test_id: Option<&str>, message: Option<&str>) -> MutationBaselineFailure {
    MutationBaselineFailure {
        file: Some("test/env.test.ts".to_owned()),
        test_id: test_id.map(str::to_owned),
        message: message.map(str::to_owned),
        mutant_ids: Vec::new(),
    }
}

#[test]
fn a_run_with_baseline_failures_and_no_executed_mutant_exits_2() {
    let mut blocked = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::NoCoverage)],
        vec![MutationIncompleteReason::BaselineFailure],
    );
    blocked.baseline_failures = vec![baseline_failure(
        Some("test/env.test.ts::loads"),
        Some("Invalid environment variables"),
    )];
    let exit = baseline_blocked_run_error(&blocked).map(|error| error.exit_code);
    assert_eq!(exit, Some(2));
    blocked
        .baseline_failures
        .push(baseline_failure(None, Some("second")));
    let error = baseline_blocked_run_error(&blocked).expect("a blocked run");
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_BASELINE_FAILED")
    );
    assert_eq!(
        error.message,
        "no mutant has a test result, because the test suite fails with no active mutant: test/env.test.ts::loads: Invalid environment variables (1 more failure, see `baseline_failures` in the JSON report)"
    );
    let help = error.help.expect("a help text");
    assert!(help.contains("`baseline_failures[].message`"), "{help}");
}

#[test]
fn a_baseline_failure_does_not_fail_a_run_that_left_mutants_pending() {
    let mut stopped = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Pending),
            mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage),
        ],
        vec![
            MutationIncompleteReason::TimeBudget,
            MutationIncompleteReason::BaselineFailure,
        ],
    );
    stopped.baseline_failures = vec![baseline_failure(Some("test/env.test.ts::loads"), None)];
    assert!(
        baseline_blocked_run_error(&stopped).is_none(),
        "the time budget or --max-mutants stopped the run, not the baseline failure"
    );
    assert_eq!(run_exit_code(&stopped), 0);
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
        let (score, coverage) = gate_measurements(&unreliable);
        unreliable.gate_outcomes =
            crate::gates::mutation_gate_outcomes(score, min_score, coverage, min_coverage);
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

#[test]
fn a_run_with_only_runtime_errors_and_baseline_failures_exits_2() {
    let mut errored = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::RuntimeError),
            mutant("m2", "src/a.ts", 2, MutantStatus::CompileError),
            mutant("m3", "src/a.ts", 3, MutantStatus::NoCoverage),
        ],
        vec![MutationIncompleteReason::BaselineFailure],
    );
    errored.baseline_failures = vec![baseline_failure(
        Some("test/env.test.ts::loads"),
        Some("Invalid environment variables"),
    )];
    let error = baseline_blocked_run_error(&errored).expect("a blocked run");
    assert_eq!(error.exit_code, 2);
    assert!(
        error.message.starts_with("no mutant has a test result"),
        "{}",
        error.message
    );
}

#[test]
fn a_baseline_failure_does_not_fail_a_run_whose_targets_ran() {
    let mut targeted = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::NotKilledByTarget),
            mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage),
        ],
        vec![MutationIncompleteReason::BaselineFailure],
    );
    targeted.baseline_failures = vec![baseline_failure(Some("test/env.test.ts::loads"), None)];
    assert!(
        baseline_blocked_run_error(&targeted).is_none(),
        "the target tests ran against the mutant and passed"
    );
}

#[test]
fn a_run_with_only_no_coverage_mutants_and_no_baseline_failure_exits_0() {
    let unreached = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::NoCoverage)],
        Vec::new(),
    );
    assert!(baseline_blocked_run_error(&unreached).is_none());
    assert_eq!(run_exit_code(&unreached), 0);
}

#[test]
fn a_baseline_failure_does_not_fail_a_run_with_an_executed_mutant() {
    let mut partial = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage),
        ],
        vec![MutationIncompleteReason::BaselineFailure],
    );
    partial.baseline_failures = vec![baseline_failure(Some("test/env.test.ts::loads"), None)];
    assert!(baseline_blocked_run_error(&partial).is_none());
    assert_eq!(run_exit_code(&partial), 0);
}

#[test]
fn human_baseline_footer_shows_the_first_line_of_the_failure_message() {
    let mut with_test = report(Vec::new(), vec![MutationIncompleteReason::BaselineFailure]);
    with_test.baseline_failures = vec![baseline_failure(
        Some("test/env.test.ts::loads"),
        Some("Invalid environment variables:\n  NODE_ENV: expected test"),
    )];
    let text = run_text(&with_test, &OPTIONS);
    assert!(
        text.contains(
            "Baseline failure: test/env.test.ts::loads fails with no active mutant, so no mutant uses its result.\n  Message: Invalid environment variables:\n"
        ),
        "{text}"
    );
    assert!(!text.contains("NODE_ENV"), "{text}");

    let mut file_only = report(Vec::new(), vec![MutationIncompleteReason::BaselineFailure]);
    file_only.baseline_failures = vec![
        baseline_failure(None, Some("Cannot find module './setup'")),
        baseline_failure(None, None),
    ];
    let text = run_text(&file_only, &OPTIONS);
    assert!(
        text.contains(
            "First: test/env.test.ts (see --format json)\n  Message: Cannot find module './setup'\n"
        ),
        "{text}"
    );
}

#[test]
fn human_baseline_footer_shows_the_test_error_of_a_control_run_failure() {
    let mut partial = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        vec![MutationIncompleteReason::BaselineFailure],
    );
    partial.baseline_failures = vec![baseline_failure(
        Some("test/a.test.ts::adds"),
        Some(
            "the test fails in a mutant run with no active mutant, but passed in the dry run of its whole file; it can depend on another test of its file: AssertionError: expected 1 to be 2\n    at test/a.test.ts:3:5",
        ),
    )];
    let text = run_text(&partial, &OPTIONS);
    assert!(
        text.contains("\n  Message: the test fails in a mutant run with no active mutant"),
        "{text}"
    );
    assert!(
        text.contains("\n  Error: AssertionError: expected 1 to be 2\n"),
        "{text}"
    );
    assert!(!text.contains("test/a.test.ts:3:5"), "{text}");

    let mut confirmation = report(Vec::new(), vec![MutationIncompleteReason::BaselineFailure]);
    confirmation.baseline_failures = vec![baseline_failure(
        Some("test/a.test.ts::adds"),
        Some(
            "the test fails with no active mutant in a run of each test of its file that passed in the dry run, but passed in the dry run of its whole file; it can depend on a test of its file that failed or was skipped in the dry run, or it can be flaky: Error: boom",
        ),
    )];
    let text = run_text(&confirmation, &OPTIONS);
    assert!(text.contains("\n  Error: Error: boom\n"), "{text}");

    partial.baseline_failures[0].message = Some(
        "the test did not pass in the dry run of a restarted companion; try --concurrency 1 or set mutation.concurrency to 1; parallel companions may share files or a database: EEXIST: shared budget\n    at test/a.test.ts:3:5".to_owned(),
    );
    let text = run_text(&partial, &OPTIONS);
    assert!(text.contains("try --concurrency 1"), "{text}");
    assert!(text.contains("mutation.concurrency to 1"), "{text}");
    assert!(
        text.contains("\n  Error: EEXIST: shared budget\n"),
        "{text}"
    );
}

#[test]
fn human_output_keeps_the_saved_results_of_another_epoch() {
    let mut saved = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Survived)],
        Vec::new(),
    );
    let current = run_text(&saved, &OPTIONS);
    assert!(current.contains("src/a.ts"));
    saved.id_epoch = 99;
    assert_eq!(run_text(&saved, &OPTIONS), current);
}

#[test]
fn human_run_report_groups_survivors_by_file_in_rank_order() {
    let report = report(
        vec![
            mutant("m1", "src/b.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/b.ts", 4, MutantStatus::Survived),
            mutant("m3", "src/a.ts", 3, MutantStatus::Survived),
            mutant("m4", "src/b.ts", 2, MutantStatus::Survived),
            mutant("m5", "src/c.ts", 5, MutantStatus::NoCoverage),
            mutant("m6", "src/c.ts", 6, MutantStatus::Pruned),
        ],
        vec![MutationIncompleteReason::TimeBudget],
    );
    let mut code = CodeLookup::default();
    code.insert("m4".to_owned(), excerpt("return a ", "+", "-", " b;"));
    code.insert("m5".to_owned(), excerpt("", "log(x);", "", ""));
    let text = run_text(
        &report,
        &RunReportOptions {
            min_score: Some(50.0),
            min_coverage: None,
            code: Some(&code),
            inspect_flags: Some(""),
            concurrency_source: None,
        },
    );
    insta::assert_snapshot!(text);
}

#[test]
fn human_run_report_has_one_line_for_no_tests_and_no_data() {
    let mut no_tests = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::NoCoverage),
            mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage),
            mutant("m3", "src/b.ts", 3, MutantStatus::NoCoverage),
        ],
        Vec::new(),
    );
    no_tests.no_test_files = true;
    let text = run_text(&no_tests, &OPTIONS);
    assert!(
        text.contains(
            "No tests: Fallow found no test files, so the 3 mutants have no coverage.\n  hint: name the test runner in `mutation.runner`."
        ),
        "{text}"
    );
    assert!(!text.contains("No coverage ("), "{text}");
    assert!(!text.contains("src/a.ts"), "{text}");
    assert!(!text.contains("No mutation data"), "{text}");
    assert!(!text.contains("Survived"), "{text}");

    let mut one = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::NoCoverage)],
        Vec::new(),
    );
    one.no_test_files = true;
    let text = run_text(&one, &OPTIONS);
    assert!(text.contains("so the 1 mutant has no coverage."), "{text}");

    let mut all_pruned = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Pruned)],
        Vec::new(),
    );
    all_pruned.no_test_files = true;
    let text = run_text(&all_pruned, &OPTIONS);
    assert!(
        text.contains("No tests: Fallow found no test files, so no mutant can be killed.\n"),
        "{text}"
    );

    let no_data = report(Vec::new(), Vec::new());
    let text = run_text(&no_data, &OPTIONS);
    assert!(
        text.contains(
            "No mutation data: the changed code has no mutant. `fallow mutation --plan --all` lists the mutants of each file and runs no code.\n"
        ),
        "{text}"
    );
    assert!(
        !text.contains("Use --all"),
        "no step runs the tests: {text}"
    );
    assert!(text.contains("Score n/a"), "{text}");
}

#[test]
fn the_score_line_counts_executed_mutants_and_the_coverage_line_counts_unreached_ones() {
    let mut mutants = vec![
        mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
        mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
    ];
    for index in 0..6 {
        mutants.push(mutant(
            &format!("n{index}"),
            "src/b.ts",
            10,
            MutantStatus::NoCoverage,
        ));
    }
    let text = run_text(&report(mutants, Vec::new()), &OPTIONS);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[2], "Score 50.0%  killed 1  survived 1  timeout 0  complete",
        "{text}"
    );
    assert_eq!(lines[3], "Coverage 25.0%  no coverage 6", "{text}");
}

#[test]
fn human_summary_names_pending_equivalent_errors_and_flaky_only_when_not_zero() {
    let mut mutants = vec![
        mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
        mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
    ];
    for (index, status) in [
        MutantStatus::Pending,
        MutantStatus::Pending,
        MutantStatus::Equivalent,
        MutantStatus::RuntimeError,
        MutantStatus::Flaky,
    ]
    .into_iter()
    .enumerate()
    {
        mutants.push(mutant(&format!("x{index}"), "src/a.ts", 10, status));
    }
    let partial = report(mutants, vec![MutationIncompleteReason::MutantLimit]);
    let text = run_text(&partial, &OPTIONS);
    assert_eq!(
        text.lines().nth(2).unwrap_or_default(),
        "Score 50.0%  killed 1  survived 1  timeout 0  unreliable 2  pending 2  equivalent 1  runtime error 1  flaky 1  partial (mutant-limit)",
        "{text}"
    );

    let complete = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
        ],
        Vec::new(),
    );
    let text = run_text(&complete, &OPTIONS);
    assert_eq!(
        text.lines().nth(2).unwrap_or_default(),
        "Score 50.0%  killed 1  survived 1  timeout 0  complete",
        "{text}"
    );
}

#[test]
fn the_summary_line_names_the_sampled_out_mutants() {
    let mut sampled = mutant("m2", "src/a.ts", 2, MutantStatus::Pending);
    sampled.pending_reason = Some("sampled-out".to_owned());
    let sampled_report = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            sampled,
            mutant("m3", "src/a.ts", 3, MutantStatus::Pending),
        ],
        vec![MutationIncompleteReason::SampledOut],
    );
    let text = run_text(&sampled_report, &OPTIONS);
    assert_eq!(
        text.lines().nth(2).unwrap_or_default(),
        "Score 100.0%  killed 1  survived 0  timeout 0  pending 2 (1 sampled out)  partial (sampled-out)",
        "{text}"
    );
}

/// A plan with no mutant, of a project with a supported Vitest.
fn empty_plan() -> MutationPlanOutput {
    MutationPlanOutput {
        id_epoch: fallow_output::MUTATION_ID_EPOCH,
        schema_version: MutationPlanSchemaVersion::V1,
        version: ToolVersion("0.0.0".to_owned()),
        elapsed_ms: ElapsedMs(0),
        scope: MutationScopeOutput {
            kind: MutationScopeKind::All,
            base_ref: None,
        },
        counts: MutationPlanCountsOutput::default(),
        mutants: Vec::new(),
        skipped: None,
        files: Vec::new(),
        test_files: Vec::new(),
        no_test_files: false,
        framework_config_checked: true,
        skipped_files: Vec::new(),
        unmatched_paths: Vec::new(),
        unmatched_path_reasons: Vec::new(),
        runner: fallow_output::MutationPlanRunner {
            name: "vitest".to_owned(),
            package: "vitest".to_owned(),
            installed_version: Some("4.1.5".to_owned()),
            supported_range: ">=4.1.0 <6.0.0".to_owned(),
            supported: Some(true),
            message: None,
            help: None,
        },
    }
}

fn ignored_path() -> Vec<fallow_output::MutationUnmatchedPath> {
    vec![fallow_output::MutationUnmatchedPath {
        path: "pkg".to_owned(),
        reason: "ignored".to_owned(),
    }]
}

#[test]
fn an_ignored_path_is_the_status_of_an_empty_plan_not_missing_tests() {
    let plan = MutationPlanOutput {
        scope: MutationScopeOutput {
            kind: MutationScopeKind::Paths,
            base_ref: None,
        },
        no_test_files: true,
        unmatched_paths: vec!["/project/pkg".to_owned()],
        unmatched_path_reasons: ignored_path(),
        ..empty_plan()
    };
    let text = plain(&render_plan(&plan));
    assert!(
        text.contains("Unmatched path: pkg (ignorePatterns or a built-in ignore excludes it)\n"),
        "{text}"
    );
    assert!(!text.contains("No tests"), "{text}");
}

#[test]
fn an_ignored_path_is_the_status_of_an_empty_run_not_missing_tests() {
    let mut empty = report(Vec::new(), Vec::new());
    empty.no_test_files = true;
    empty.unmatched_paths = vec!["/project/pkg".to_owned()];
    empty.unmatched_path_reasons = ignored_path();
    let text = run_text(&empty, &OPTIONS);
    assert!(
        text.contains("Unmatched path: pkg (ignorePatterns or a built-in ignore excludes it)\n"),
        "{text}"
    );
    assert!(!text.contains("No tests"), "{text}");
}

#[test]
fn a_mutation_ignored_path_names_mutation_ignore_in_plan_and_run_output() {
    let unmatched = vec![fallow_output::MutationUnmatchedPath {
        path: "scripts/tool.ts".to_owned(),
        reason: "mutation-ignored".to_owned(),
    }];
    let plan = MutationPlanOutput {
        scope: MutationScopeOutput {
            kind: MutationScopeKind::Paths,
            base_ref: None,
        },
        no_test_files: true,
        unmatched_paths: vec!["scripts/tool.ts".to_owned()],
        unmatched_path_reasons: unmatched.clone(),
        ..empty_plan()
    };
    let plan_text = plain(&render_plan(&plan));
    assert!(
        plan_text.contains("Unmatched path: scripts/tool.ts (mutation.ignore excludes it)\n"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("No tests"), "{plan_text}");

    let mut empty = report(Vec::new(), Vec::new());
    empty.no_test_files = true;
    empty.unmatched_paths = vec!["scripts/tool.ts".to_owned()];
    empty.unmatched_path_reasons = unmatched;
    let run = run_text(&empty, &OPTIONS);
    assert!(
        run.contains("Unmatched path: scripts/tool.ts (mutation.ignore excludes it)\n"),
        "{run}"
    );
    assert!(!run.contains("No tests"), "{run}");
}

#[test]
fn the_plan_line_names_the_sampled_out_mutants() {
    let plan = MutationPlanOutput {
        counts: MutationPlanCountsOutput {
            total: 4,
            planned: 1,
            pending: 3,
            sampled_out: 2,
            ..MutationPlanCountsOutput::default()
        },
        ..empty_plan()
    };
    let text = plain(&render_plan(&plan));
    assert!(
        text.contains("Mutants: 1 planned, 3 pending (2 sampled out), 0 no coverage, 0 pruned\n"),
        "{text}"
    );
}

#[test]
fn the_only_next_step_is_a_read_only_inspect_of_the_saved_report() {
    let survivor = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Survived)],
        Vec::new(),
    );
    let text = run_text(
        &survivor,
        &RunReportOptions {
            min_score: None,
            min_coverage: None,
            code: None,
            inspect_flags: Some(" --root packages/app"),
            concurrency_source: None,
        },
    );
    let next = text.split("\nNext\n").nth(1).unwrap_or_default();
    assert_eq!(
        next,
        "  Inspect a survivor (runs no code): fallow mutation inspect m1 --root packages/app\n",
        "{text}"
    );
    assert!(!text.contains("runs the tests again"), "{text}");
    assert!(!text.contains('>'), "no shell redirect: {text}");

    let unsaved = run_text(
        &survivor,
        &RunReportOptions {
            min_score: None,
            min_coverage: None,
            code: None,
            inspect_flags: None,
            concurrency_source: None,
        },
    );
    assert!(
        !unsaved.contains("\nNext\n"),
        "no inspect step without a saved report: {unsaved}"
    );
}

#[test]
fn the_inspect_flags_repeat_the_root_and_the_config_of_the_run() {
    let root = Path::new("/project");
    let plain_input = input(root, MutationArgs::default(), MutationConfig::default());
    assert_eq!(inspect_flags(&plain_input), "");
    let mut flagged = input(root, MutationArgs::default(), MutationConfig::default());
    flagged.root_flag = Some(Path::new("packages/my app"));
    flagged.config_path = Some(Path::new("ci/.fallowrc.json"));
    assert_eq!(
        inspect_flags(&flagged),
        " --root 'packages/my app' --config ci/.fallowrc.json"
    );
}

#[test]
fn the_header_says_that_tests_ran_only_when_a_mutant_ran() {
    let ran = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    assert!(run_text(&ran, &OPTIONS).starts_with("Mutation testing (ran the project tests)\n"));

    let mut no_tests = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::NoCoverage)],
        Vec::new(),
    );
    no_tests.no_test_files = true;
    let text = run_text(&no_tests, &OPTIONS);
    assert!(
        text.starts_with("Mutation testing (no test ran)\n"),
        "{text}"
    );

    let empty = report(Vec::new(), Vec::new());
    let text = run_text(&empty, &OPTIONS);
    insta::assert_snapshot!(text);
}

fn vitest_runner() -> fallow_output::MutationRunnerOutput {
    fallow_output::MutationRunnerOutput {
        name: "vitest".to_owned(),
        version: "4.1.5".to_owned(),
        protocol_version: 1,
        runtime: fallow_output::MutationRuntimeOutput {
            name: "node".to_owned(),
            version: "24.0.0".to_owned(),
        },
        concurrency: 2,
        notes: Vec::new(),
        worker_modes: None,
    }
}

#[test]
fn the_header_distinguishes_executed_cached_and_neutral_runs() {
    let fake_runner = vitest_runner();

    // The type check rejected the only mutant before its tests, so no test ran.
    let mut rejected = report(
        vec![MutantResult {
            rejected_before_tests: true,
            ..mutant("m1", "src/a.ts", 1, MutantStatus::CompileError)
        }],
        Vec::new(),
    );
    rejected.runner = Some(fake_runner.clone());
    assert!(
        run_text(&rejected, &OPTIONS).starts_with("Mutation testing\n"),
        "{}",
        run_text(&rejected, &OPTIONS)
    );

    // Executed tests: mutant ran in this invocation.
    let mut executed = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    executed.runner = Some(fake_runner.clone());
    executed.cache = Some(fallow_output::MutationCacheOutput {
        hits: 0,
        stored: 1,
        dry_run_hits: 0,
        dry_run_misses: 1,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 1,
        not_keyed: Vec::new(),
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    assert!(
        run_text(&executed, &OPTIONS).starts_with("Mutation testing (ran the project tests)\n"),
        "{}",
        run_text(&executed, &OPTIONS)
    );

    // Partial cache (all mutants cached, but one dry-run missed and executed).
    let mut partial = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    partial.runner = Some(fake_runner.clone());
    partial.cache = Some(fallow_output::MutationCacheOutput {
        hits: 1,
        stored: 0,
        dry_run_hits: 0,
        dry_run_misses: 1,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: Vec::new(),
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    assert!(
        run_text(&partial, &OPTIONS).starts_with("Mutation testing (ran the project tests)\n"),
        "{}",
        run_text(&partial, &OPTIONS)
    );

    // Fully cached run: 0 mutants executed, 0 dry runs executed, all from cache.
    let mut fully_cached = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::Survived),
        ],
        Vec::new(),
    );
    fully_cached.runner = Some(fake_runner.clone());
    fully_cached.cache = Some(fallow_output::MutationCacheOutput {
        hits: 2,
        stored: 0,
        dry_run_hits: 3,
        dry_run_misses: 0,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: Vec::new(),
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    assert!(
        run_text(&fully_cached, &OPTIONS)
            .starts_with("Mutation testing (all results from cache)\n"),
        "{}",
        run_text(&fully_cached, &OPTIONS)
    );

    // Runner present without execution evidence or cache hits -> neutral header.
    let mut neutral = report(Vec::new(), Vec::new());
    neutral.runner = Some(fake_runner);
    assert!(
        run_text(&neutral, &OPTIONS).starts_with("Mutation testing\n"),
        "{}",
        run_text(&neutral, &OPTIONS)
    );
}

#[test]
fn the_header_handles_mixed_recheck_and_authored_provenance() {
    use fallow_output::{
        AuthoredMutantResult, AuthoredMutantStatus, MutationAuthoredOutput, MutationCacheOutput,
        MutationRecheck,
    };

    let cache_dry_hit = |hits: usize| MutationCacheOutput {
        hits,
        stored: 0,
        dry_run_hits: 1,
        dry_run_misses: 0,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: Vec::new(),
        source_key: None,
        reach_selection: None,
        test_run: None,
    };
    let make_recheck = |killed: usize, carried: usize| MutationRecheck {
        report_sha256: "a".repeat(64),
        killed,
        survived: 0,
        no_coverage: 0,
        tests_fail_on_original: 0,
        unsettled: 0,
        mutants: Vec::new(),
        carried,
        stale_files: Vec::new(),
    };

    // Mixed recheck: 1 fresh kill + 1 carried no_coverage + dry-run cache hit must say tests ran.
    let mut carried_nc = mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage);
    carried_nc.carried = true;
    let mut mixed = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            carried_nc,
        ],
        Vec::new(),
    );
    mixed.recheck = Some(make_recheck(1, 1));
    mixed.cache = Some(cache_dry_hit(0));
    let mixed_out = run_text(&mixed, &OPTIONS);
    assert!(
        mixed_out.starts_with("Mutation testing (ran the project tests)\n"),
        "fresh kill + carried no_coverage must report tests ran:\n{mixed_out}"
    );

    // Recheck with only carried kill + dry-run cache hit is not purely cached -> neutral header.
    let mut carried_kill = mutant("m1", "src/a.ts", 1, MutantStatus::Killed);
    carried_kill.carried = true;
    let mut carried_only = report(vec![carried_kill], Vec::new());
    carried_only.recheck = Some(make_recheck(0, 1));
    carried_only.cache = Some(cache_dry_hit(0));
    let carried_out = run_text(&carried_only, &OPTIONS);
    assert!(
        carried_out.starts_with("Mutation testing\n"),
        "carried-only recheck must stay neutral:\n{carried_out}"
    );

    let authored_kill = || AuthoredMutantResult {
        id: "a1".to_owned(),
        author: "reviewer".to_owned(),
        intent: "check guard".to_owned(),
        file: "src/a.ts".to_owned(),
        patch_sha256: "a".repeat(64),
        source_sha256: Some("b".repeat(64)),
        status: AuthoredMutantStatus::Killed,
        reason: None,
        result: None,
    };

    // Cached authored kill (0 fresh executions, cache.hits covers authored kill).
    let mut cached_authored = report(Vec::new(), Vec::new());
    cached_authored.authored = Some(MutationAuthoredOutput::new(vec![authored_kill()]));
    cached_authored.cache = Some(cache_dry_hit(1));
    let cached_authored_out = run_text(&cached_authored, &OPTIONS);
    assert!(
        cached_authored_out.starts_with("Mutation testing (all results from cache)\n"),
        "cached authored kill must not claim tests ran:\n{cached_authored_out}"
    );

    // Carried authored kill during recheck has ambiguous execution provenance -> neutral header.
    let mut carried_authored = report(Vec::new(), Vec::new());
    carried_authored.authored = Some(MutationAuthoredOutput::new(vec![authored_kill()]));
    carried_authored.recheck = Some(make_recheck(0, 1));
    carried_authored.cache = Some(cache_dry_hit(0));
    let carried_authored_out = run_text(&carried_authored, &OPTIONS);
    assert!(
        carried_authored_out.starts_with("Mutation testing\n"),
        "carried authored kill in recheck must stay neutral:\n{carried_authored_out}"
    );

    // Fresh authored kill with no cache/recheck/resume proves tests ran.
    let mut fresh_authored = report(Vec::new(), Vec::new());
    fresh_authored.authored = Some(MutationAuthoredOutput::new(vec![authored_kill()]));
    let fresh_authored_out = run_text(&fresh_authored, &OPTIONS);
    assert!(
        fresh_authored_out.starts_with("Mutation testing (ran the project tests)\n"),
        "fresh uncached authored kill must report tests ran:\n{fresh_authored_out}"
    );
}

#[test]
fn an_empty_scope_of_paths_or_all_has_no_widen_hint() {
    let mut empty = report(Vec::new(), Vec::new());
    empty.scope = MutationScopeOutput {
        kind: MutationScopeKind::All,
        base_ref: None,
    };
    let text = run_text(&empty, &OPTIONS);
    assert!(
        text.contains("No mutation data: all source files have no mutant.\n"),
        "{text}"
    );
    assert!(!text.contains("--all"), "{text}");
}

#[test]
fn no_coverage_is_grouped_by_file_with_a_count_and_a_cap_of_ten_files() {
    let mut mutants = vec![mutant("k", "src/a.ts", 1, MutantStatus::Killed)];
    for file in 0..12 {
        let count = if file == 3 { 3 } else { 1 };
        for index in 0..count {
            mutants.push(mutant(
                &format!("n{file}-{index}"),
                &format!("src/f{file:02}.ts"),
                20 + file,
                MutantStatus::NoCoverage,
            ));
        }
    }
    let text = run_text(&report(mutants, Vec::new()), &OPTIONS);
    let section: Vec<&str> = text
        .split("No coverage (14)")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .collect();
    assert_eq!(
        section,
        vec![
            "  src/f03.ts  3 mutants",
            "  src/f00.ts  1 mutant",
            "  src/f01.ts  1 mutant",
            "  src/f02.ts  1 mutant",
            "  src/f04.ts  1 mutant",
            "  src/f05.ts  1 mutant",
            "  src/f06.ts  1 mutant",
            "  src/f07.ts  1 mutant",
            "  src/f08.ts  1 mutant",
            "  src/f09.ts  1 mutant",
            "  and 2 more files (see --format json)",
        ],
        "{text}"
    );
}

#[test]
fn a_long_line_keeps_the_changed_token_in_the_excerpt() {
    let report = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Survived)],
        Vec::new(),
    );
    let mut code = CodeLookup::default();
    code.insert(
        "m1".to_owned(),
        excerpt(
            "    if (sindex === 1 && segments[segments.length - 1]?.endsWith(",
            "\"/\"",
            "\"\"",
            ")) { return joinedSegments; }",
        ),
    );
    let text = run_text(
        &report,
        &RunReportOptions {
            min_score: None,
            min_coverage: None,
            code: Some(&code),
            inspect_flags: None,
            concurrency_source: None,
        },
    );
    let line = text
        .lines()
        .find(|line| line.contains(" -> "))
        .unwrap_or_default();
    let (original, mutated) = line
        .split_once("arithmetic-operator  ")
        .and_then(|(_, code)| code.split_once(" -> "))
        .unwrap_or_default();
    assert!(original.contains("endsWith(\"/\"))"), "{line}");
    assert!(mutated.contains("endsWith(\"\"))"), "{line}");
    assert!(
        original.starts_with("...") && original.ends_with("..."),
        "{line}"
    );
    assert!(original.chars().count() <= 60, "{line}");
}

#[test]
fn a_typecheck_note_says_that_type_level_kills_are_not_counted() {
    let mut noted = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    let text = run_text(&noted, &OPTIONS);
    assert!(!text.contains("type-check"), "{text}");
    noted.runner = Some(fallow_output::MutationRunnerOutput {
        name: "vitest".to_owned(),
        version: "5.0.4".to_owned(),
        protocol_version: 1,
        runtime: fallow_output::MutationRuntimeOutput {
            name: "node".to_owned(),
            version: "v24.0.0".to_owned(),
        },
        concurrency: 1,
        notes: vec!["typecheck-not-run".to_owned()],
        worker_modes: None,
    });
    let text = run_text(&noted, &OPTIONS);
    assert!(
        text.contains(
            "Type check: the project enables the Vitest type-check pass, and this run did not run it. Type-level kills are not counted.\n"
        ),
        "{text}"
    );
}

#[test]
fn a_run_states_its_worker_count() {
    let mut ran = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    let text = run_text(&ran, &OPTIONS);
    assert!(
        !text.contains("Workers:"),
        "no line without a runner: {text}"
    );
    let runner = |concurrency| fallow_output::MutationRunnerOutput {
        name: "vitest".to_owned(),
        version: "5.0.4".to_owned(),
        protocol_version: 1,
        runtime: fallow_output::MutationRuntimeOutput {
            name: "node".to_owned(),
            version: "v24.0.0".to_owned(),
        },
        concurrency,
        notes: Vec::new(),
        worker_modes: None,
    };
    ran.runner = Some(runner(4));
    let text = run_text(&ran, &OPTIONS);
    assert!(
        text.contains("Workers: 4 runner processes. Pass --concurrency to change the limit.\n"),
        "{text}"
    );
    ran.runner = Some(runner(1));
    let text = run_text(&ran, &OPTIONS);
    assert!(
        text.contains("Workers: 1 runner process. Pass --concurrency to change the limit.\n"),
        "{text}"
    );
    let set = RunReportOptions {
        concurrency_source: Some("mutation.concurrency"),
        ..OPTIONS
    };
    let text = run_text(&ran, &set);
    assert!(
        text.contains("Workers: 1 runner process (the limit comes from mutation.concurrency).\n"),
        "{text}"
    );
}

#[test]
fn cached_results_get_one_line_with_the_opt_out() {
    let mut cached = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::Killed),
        ],
        Vec::new(),
    );
    cached.cache = Some(fallow_output::MutationCacheOutput {
        hits: 0,
        stored: 2,
        dry_run_hits: 0,
        dry_run_misses: 0,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 1,
        not_keyed: vec!["dynamic-imports".to_owned(), "file-reads".to_owned()],
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    let text = run_text(&cached, &OPTIONS);
    assert!(!text.contains("Cache:"), "no line without a hit: {text}");
    cached.cache = Some(fallow_output::MutationCacheOutput {
        hits: 2,
        stored: 0,
        dry_run_hits: 0,
        dry_run_misses: 0,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: vec!["dynamic-imports".to_owned(), "file-reads".to_owned()],
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    let text = run_text(&cached, &OPTIONS);
    assert!(
        text.contains(
            "Cache: 2 results came from an earlier run. Pass --no-cache to run each mutant.\n"
        ),
        "{text}"
    );
    cached.cache = Some(fallow_output::MutationCacheOutput {
        hits: 2,
        stored: 0,
        dry_run_hits: 3,
        dry_run_misses: 7,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: vec!["dynamic-imports".to_owned(), "file-reads".to_owned()],
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    let text = run_text(&cached, &OPTIONS);
    assert!(
        text.contains(
            "Cache: 2 results and the dry run of 3 of 10 test files came from an earlier run. Pass --no-cache to run each mutant and dry-run each test file.\n"
        ),
        "{text}"
    );
    cached.cache = Some(fallow_output::MutationCacheOutput {
        hits: 0,
        stored: 1,
        dry_run_hits: 1,
        dry_run_misses: 0,
        dry_run_miss_reasons: std::collections::BTreeMap::new(),
        dry_run_stored: 0,
        not_keyed: vec!["dynamic-imports".to_owned(), "file-reads".to_owned()],
        source_key: None,
        reach_selection: None,
        test_run: None,
    });
    let text = run_text(&cached, &OPTIONS);
    assert!(
        text.contains(
            "Cache: the dry run of 1 of 1 test file came from an earlier run. Pass --no-cache to run each mutant and dry-run each test file.\n"
        ),
        "{text}"
    );
}

#[test]
fn a_resumed_run_says_which_journal_results_it_did_not_reuse() {
    let mut resumed = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    resumed.resume = Some(fallow_output::MutationResumeOutput {
        journal: ".fallow/mutation/journal.jsonl".to_owned(),
        reused: 3,
        rejected: 2,
        note: None,
    });
    let text = run_text(&resumed, &OPTIONS);
    assert!(
        text.contains(
            "Resumed: 3 results came from the journal of an earlier run, 2 not reused from the journal because their inputs changed.\n"
        ),
        "{text}"
    );
}

#[test]
fn a_survivor_type_check_shows_its_counts_and_a_failed_check_says_so() {
    let mut checked = report(
        vec![
            mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
            mutant("m2", "src/a.ts", 2, MutantStatus::CompileError),
            mutant("m3", "src/a.ts", 3, MutantStatus::Survived),
        ],
        Vec::new(),
    );
    let text = run_text(&checked, &OPTIONS);
    assert!(text.contains("  compile error 1  "), "{text}");
    assert!(!text.contains("Survivor type check"), "{text}");
    checked.typecheck = Some(fallow_output::MutationTypecheckOutput {
        completed: true,
        survivors: 3,
        checked: 2,
        compile_errors: 1,
        hinted: 0,
        skipped: vec![fallow_output::MutationTypecheckSkip {
            reason: fallow_output::MutationTypecheckSkipReason::NoProject,
            count: 1,
        }],
        ..Default::default()
    });
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains(
            "Survivor type check: 2 checked, 1 does not type-check, 1 not checked (no-project 1)\n"
        ),
        "{text}"
    );
    checked.typecheck = Some(fallow_output::MutationTypecheckOutput {
        completed: true,
        survivors: 3,
        checked: 3,
        compile_errors: 0,
        hinted: 2,
        ..Default::default()
    });
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains(
            "Survivor type check: 3 checked, 0 do not type-check, 2 have an equivalence hint\n"
        ),
        "{text}"
    );
    checked.typecheck = Some(fallow_output::MutationTypecheckOutput {
        completed: false,
        survivors: 2,
        checked: 0,
        compile_errors: 0,
        hinted: 0,
        ..Default::default()
    });
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains("Survivor type check: failed, so the 2 survivors keep the status survived\n"),
        "{text}"
    );
    assert!(!text.contains("before the tests"), "{text}");
    checked.typecheck = Some(fallow_output::MutationTypecheckOutput {
        completed: true,
        mode: Some(fallow_types::mutation_typecheck::TypecheckMode::All),
        prechecked: Some(83),
        compile_errors_before_tests: Some(42),
        unchecked_before_tests: Some(3),
        precheck_ms: Some(900),
        ..Default::default()
    });
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains(
            "Type check before the tests: 83 checked, 42 do not type-check and ran no test, 3 not checked\n"
        ),
        "{text}"
    );
    assert!(!text.contains("Survivor type check"), "{text}");
    assert!(!text.contains("equivalence hint"), "{text}");
    if let Some(typecheck) = &mut checked.typecheck {
        typecheck.hinted = 2;
    }
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains("Type check hints: 2 survivors have an equivalence hint\n"),
        "{text}"
    );
    assert!(!text.contains("Survivor type check"), "{text}");
    if let Some(typecheck) = &mut checked.typecheck {
        typecheck.survivors = 4;
        typecheck.checked = 4;
        typecheck.compile_errors = 1;
        typecheck.hinted = 1;
    }
    let text = run_text(&checked, &OPTIONS);
    assert!(
        text.contains(
            "Survivor type check: 4 checked, 1 does not type-check\nType check hints: 1 survivor has an equivalence hint\n"
        ),
        "{text}"
    );
}

/// The flag wins over the config key, also when the flag has no value.
#[test]
fn the_typecheck_flag_wins_over_the_config_mode() {
    use fallow_types::mutation_typecheck::TypecheckMode;
    let root = Path::new("/project");
    let mode = |typecheck, configured| {
        let args = MutationArgs {
            typecheck,
            ..MutationArgs::default()
        };
        let config = MutationConfig {
            typecheck: configured,
            ..MutationConfig::default()
        };
        run_options(&input(root, args, config)).unwrap().typecheck
    };
    assert_eq!(mode(None, None), TypecheckMode::Off);
    assert_eq!(mode(None, Some(TypecheckMode::All)), TypecheckMode::All);
    assert_eq!(
        mode(Some(TypecheckFlag::Survivors), Some(TypecheckMode::All)),
        TypecheckMode::Survivors
    );
    assert_eq!(
        mode(Some(TypecheckFlag::All), Some(TypecheckMode::Off)),
        TypecheckMode::All
    );
}

#[test]
fn inspect_marks_each_line_of_a_multi_line_mutant() {
    let packet = fallow_output::MutationInspectOutput {
        id_epoch: fallow_output::MUTATION_ID_EPOCH,
        schema_version: fallow_output::MutationInspectSchemaVersion::V1,
        version: ToolVersion("0.0.0".to_owned()),
        status: fallow_output::MutationInspectStatus::Fresh,
        stale_reason: None,
        location: mutant("m1", "src/a.ts", 3, MutantStatus::Survived).location,
        report_status: Some(MutantStatus::Survived),
        report_sha256: None,
        current_sha256: None,
        code: Some(fallow_output::MutationInspectCode {
            original: "record(\n    items.length,\n    0,\n  );".to_owned(),
            replacement: "void 0;".to_owned(),
            original_lines: "  record(\n    items.length,\n    0,\n  );".to_owned(),
            mutated_lines: "  void 0;".to_owned(),
        }),
        covering_tests: Vec::new(),
        static_test_files: Vec::new(),
        killed_by: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        test_reach: None,
        replay: None,
        authored: None,
    };
    let text = plain(&render_inspect(&packet));
    let diff: Vec<&str> = text.lines().skip(2).take(5).collect();
    assert_eq!(
        diff,
        vec![
            "-    4 |   record(",
            "-    5 |     items.length,",
            "-    6 |     0,",
            "-    7 |   );",
            "+    4 |   void 0;",
        ],
        "{text}"
    );
}

fn reached(mut mutant: MutantResult, reach: TestReachClass) -> MutantResult {
    mutant.test_reach = Some(MutantTestReach {
        reach,
        export_name: None,
        tests: Vec::new(),
        mocked_targets: Vec::new(),
    });
    mutant
}

#[test]
fn each_no_coverage_file_line_counts_the_test_reach_classes() {
    let no_coverage = |id: &str, file: &str| mutant(id, file, 5, MutantStatus::NoCoverage);
    let mutants = vec![
        reached(no_coverage("n1", "src/a.ts"), TestReachClass::NoneFile),
        reached(no_coverage("n2", "src/a.ts"), TestReachClass::MockedOnly),
        reached(no_coverage("n3", "src/a.ts"), TestReachClass::MockedOnly),
        reached(no_coverage("n4", "src/b.ts"), TestReachClass::None),
        no_coverage("n5", "src/c.ts"),
    ];
    let text = run_text(&report(mutants, Vec::new()), &OPTIONS);
    let section: Vec<&str> = text
        .split("No coverage (5)")
        .nth(1)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .take(3)
        .collect();
    assert_eq!(
        section,
        vec![
            "  src/a.ts  3 mutants  test reach: 2 mocked-only, 1 none-file",
            "  src/b.ts  1 mutant  test reach: 1 none",
            "  src/c.ts  1 mutant",
        ],
        "{text}"
    );
}

#[test]
fn human_plan_counts_the_no_coverage_mutants_by_test_reach() {
    let entry = |id: &str, reach: Option<TestReachClass>| MutationPlanMutant {
        location: mutant(id, "src/a.ts", 1, MutantStatus::Pending).location,
        disposition: MutationPlanDisposition::NoCoverage,
        prune_reason: None,
        pending_reason: None,
        test_reach: reach.map(|reach| MutantTestReach {
            reach,
            export_name: None,
            tests: Vec::new(),
            mocked_targets: Vec::new(),
        }),
    };
    let plan = MutationPlanOutput {
        counts: MutationPlanCountsOutput {
            total: 3,
            no_coverage: 3,
            ..MutationPlanCountsOutput::default()
        },
        mutants: vec![
            entry("m1", Some(TestReachClass::NoneFile)),
            entry("m2", Some(TestReachClass::MockedOnly)),
            entry("m3", Some(TestReachClass::MockedOnly)),
        ],
        ..empty_plan()
    };
    let text = plain(&render_plan(&plan));
    assert!(
        text.contains("No coverage by test reach: 2 mocked-only, 1 none-file\n"),
        "{text}"
    );
}

#[test]
fn human_plan_lists_planned_mutants_and_prune_reasons() {
    let planned = |id: &str, rank: u32, disposition, reason: Option<&str>| MutationPlanMutant {
        location: mutant(id, "src/a.ts", rank, MutantStatus::Pending).location,
        disposition,
        prune_reason: reason.map(str::to_owned),
        pending_reason: None,
        test_reach: None,
    };
    let plan = MutationPlanOutput {
        counts: MutationPlanCountsOutput {
            total: 4,
            planned: 2,
            pruned_side_effect_sink: 1,
            pruned_generated: 1,
            ..MutationPlanCountsOutput::default()
        },
        mutants: vec![
            planned("m1", 1, MutationPlanDisposition::Planned, None),
            planned("m2", 2, MutationPlanDisposition::Planned, None),
            planned(
                "m3",
                3,
                MutationPlanDisposition::Pruned,
                Some("side-effect-sink"),
            ),
            planned("m4", 4, MutationPlanDisposition::Pruned, Some("generated")),
        ],
        files: vec![MutationPlanFile {
            path: "src/a.ts".to_owned(),
            source_sha256: "ab".repeat(32),
            static_test_files: vec!["test/a.test.ts".to_owned()],
        }],
        test_files: vec!["test/a.test.ts".to_owned()],
        ..empty_plan()
    };
    insta::assert_snapshot!(render_plan(&plan));
}

fn inspect_packet(
    status: fallow_output::MutationInspectStatus,
    stale_reason: Option<fallow_output::MutationStaleReason>,
) -> fallow_output::MutationInspectOutput {
    fallow_output::MutationInspectOutput {
        id_epoch: fallow_output::MUTATION_ID_EPOCH,
        schema_version: fallow_output::MutationInspectSchemaVersion::V1,
        version: ToolVersion("0.0.0".to_owned()),
        status,
        stale_reason,
        location: mutant("m1", "src/a.ts", 3, MutantStatus::Survived).location,
        report_status: Some(MutantStatus::Survived),
        report_sha256: None,
        current_sha256: None,
        code: None,
        covering_tests: Vec::new(),
        static_test_files: Vec::new(),
        killed_by: None,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        test_reach: None,
        replay: None,
        authored: None,
    }
}

fn replay_call(
    side: fallow_output::MutationReplaySide,
    index: u32,
    outcome: fallow_output::MutationReplayOutcome,
    text: &str,
) -> fallow_output::MutationReplayCall {
    fallow_output::MutationReplayCall {
        side,
        index,
        outcome,
        value: serde_json::Value::Null,
        text: text.to_owned(),
    }
}

fn replay_output(
    verdict: fallow_output::MutationReplayVerdict,
    reason: Option<&str>,
    mutant: (fallow_output::MutationReplayOutcome, &str),
) -> fallow_output::MutationReplayOutput {
    use fallow_output::{MutationReplayOutcome, MutationReplaySide};
    let calls = (1..=3)
        .flat_map(|index| {
            [
                replay_call(
                    MutationReplaySide::Original,
                    index,
                    MutationReplayOutcome::Returned,
                    "5",
                ),
                replay_call(MutationReplaySide::Mutant, index, mutant.0, mutant.1),
            ]
        })
        .collect();
    fallow_output::MutationReplayOutput {
        contract_version: 1,
        verdict,
        reason: reason.map(str::to_owned),
        export: Some("add".to_owned()),
        inputs_checked: 1,
        input: fallow_output::MutationReplayInput {
            source: fallow_output::MutationReplayInputSource::Argument,
            input_id: None,
            args: vec![serde_json::json!(2), serde_json::json!(3)],
        },
        calls_per_side: 3,
        call_timeout_ms: 5000,
        clock_ms: 1_767_225_600_000,
        seed: 1,
        calls,
        duration_ms: 10,
    }
}

#[test]
fn an_inspect_replay_shows_both_sides_side_by_side_and_the_verdict() {
    use fallow_output::{MutationReplayOutcome, MutationReplayVerdict};
    let mut packet = inspect_packet(fallow_output::MutationInspectStatus::Fresh, None);
    packet.replay = Some(replay_output(
        MutationReplayVerdict::Witness,
        None,
        (MutationReplayOutcome::Threw, "RangeError: too big"),
    ));
    let text = plain(&render_inspect(&packet));
    assert!(text.contains("Replay  add(2, 3)\n"), "{text}");
    assert!(text.contains("  call  original  mutant\n"), "{text}");
    assert!(
        text.contains("  1     5         threw RangeError: too big\n"),
        "{text}"
    );
    assert!(
        text.contains("Witness: each side gave the same result"),
        "{text}"
    );
    assert!(text.contains("Replay contract 1:"), "{text}");

    for (verdict, reason, expected) in [
        (
            MutationReplayVerdict::NoWitnessFound,
            Some("no witness found (1 input, --args, 3 calls of each side)"),
            "No witness found (1 input, --args, 3 calls of each side). Another input can still show a difference.",
        ),
        (
            MutationReplayVerdict::Unstable,
            Some("the calls differ"),
            "Unstable: the calls differ. A difference that does not repeat is not a witness.",
        ),
        (
            MutationReplayVerdict::Timeout,
            Some("a call did not end"),
            "Timeout: a call did not end.",
        ),
        (
            MutationReplayVerdict::NotReplayable,
            Some("no export holds it"),
            "Not replayable: no export holds it.",
        ),
    ] {
        packet.replay = Some(replay_output(
            verdict,
            reason,
            (MutationReplayOutcome::Returned, "5"),
        ));
        let text = plain(&render_inspect(&packet));
        assert!(text.contains(expected), "{verdict:?}: {text}");
        assert!(!text.contains("equivalent"), "{verdict:?}: {text}");
    }
    let mut empty = replay_output(
        MutationReplayVerdict::NotReplayable,
        Some("x"),
        (MutationReplayOutcome::Returned, "5"),
    );
    empty.calls.clear();
    packet.replay = Some(empty);
    assert!(!plain(&render_inspect(&packet)).contains("call  original"));
}

#[test]
fn a_stale_inspect_names_the_reason_and_suggests_no_run() {
    let packet = inspect_packet(
        fallow_output::MutationInspectStatus::Stale,
        Some(fallow_output::MutationStaleReason::SourceChanged),
    );
    let text = plain(&render_inspect(&packet));
    assert!(
        text.contains(
            "Stale: the file changed after the report. The report no longer describes this code.\n"
        ),
        "{text}"
    );
    assert!(!text.contains("again"), "{text}");
    assert!(!text.contains("Run `fallow mutation`"), "{text}");
}

#[test]
fn the_covered_by_line_names_the_count_and_one_shortened_test() {
    let mut survivor = mutant("m1", "src/a.ts", 1, MutantStatus::Survived);
    let long_name = format!(
        "test/join.test.ts::joinRelativeURL > {}",
        "joinRelativeURL(\"../a\", \"../../../../b\") === \"../../../b\"".repeat(4)
    );
    survivor.covering_tests = (0..28)
        .map(|index| format!("{long_name} {index}"))
        .collect();
    let text = run_text(&report(vec![survivor], Vec::new()), &OPTIONS);
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("covered by"))
        .expect("a covered-by line");
    assert!(
        line.trim_start()
            .starts_with("covered by 28 tests, first: test/join.test.ts::joinRelativeURL"),
        "{line}"
    );
    assert!(line.ends_with("..."), "{line}");
    assert!(
        line.chars().count() <= 100,
        "{} chars: {line}",
        line.chars().count()
    );

    let mut single = mutant("m1", "src/a.ts", 1, MutantStatus::Survived);
    single.covering_tests = vec!["test/a.test.ts::adds".to_owned()];
    let text = run_text(&report(vec![single], Vec::new()), &OPTIONS);
    assert!(
        text.contains("      covered by 1 test: test/a.test.ts::adds\n"),
        "{text}"
    );
}

#[test]
fn a_static_survivor_names_the_test_files_of_its_export() {
    let reach = |tests: &[&str], class: fallow_output::TestReachClass| {
        Some(fallow_output::MutantTestReach {
            reach: class,
            export_name: Some("LABEL".to_owned()),
            tests: tests.iter().map(|test| (*test).to_owned()).collect(),
            mocked_targets: Vec::new(),
        })
    };
    let mut named = mutant("m1", "src/a.ts", 1, MutantStatus::Survived);
    named.static_mutant = true;
    named.covering_tests = vec!["test/a.test.ts::adds".to_owned()];
    named.test_reach = reach(
        &[
            "test/a.test.ts",
            "test/b.test.ts",
            "test/c.test.ts",
            "test/d.test.ts",
        ],
        fallow_output::TestReachClass::Direct,
    );
    let mut unnamed = mutant("m2", "src/b.ts", 1, MutantStatus::Survived);
    unnamed.static_mutant = true;
    unnamed.test_reach = reach(&[], fallow_output::TestReachClass::Transitive);
    let text = run_text(&report(vec![named, unnamed], Vec::new()), &OPTIONS);
    assert!(
        text.contains(
            "      test files that name `LABEL`: test/a.test.ts, test/b.test.ts, test/c.test.ts, +1 more\n      covered by 1 test: test/a.test.ts::adds\n"
        ),
        "the note comes before the covering tests and shows at most three files: {text}"
    );
    assert!(
        text.contains(
            "      no test file names `LABEL`: tests reach it only through other modules\n"
        ),
        "{text}"
    );

    let mut mocked = mutant("m3", "src/c.ts", 1, MutantStatus::Survived);
    mocked.static_mutant = true;
    mocked.test_reach = reach(
        &["test/c.test.ts"],
        fallow_output::TestReachClass::MockedOnly,
    );
    let text = run_text(&report(vec![mocked], Vec::new()), &OPTIONS);
    assert!(
        text.contains(
            "      test files that name `LABEL` through a mocked module: test/c.test.ts\n"
        ),
        "{text}"
    );

    let mut packet = inspect_with_tests(1);
    packet.report_status = Some(MutantStatus::Survived);
    packet.test_reach = reach(&["test/a.test.ts"], fallow_output::TestReachClass::Direct);
    let text = plain(&render_inspect(&packet));
    assert!(
        text.contains(
            "\n\ntest files that name `LABEL`: test/a.test.ts\n\n\u{25cf} Covering tests (1)\n"
        ),
        "{text}"
    );
}

#[test]
fn the_scope_line_shortens_a_full_sha_base_ref() {
    let mut empty = report(Vec::new(), Vec::new());
    empty.scope.base_ref = Some("f06c800d0c59f2a4a1b9ba65eb6cb61a84419be6".to_owned());
    let text = run_text(&empty, &OPTIONS);
    assert!(
        text.contains("Scope: changed code against f06c800d0c59\n"),
        "{text}"
    );
    assert_eq!(
        text.matches("f06c800d0c59").count(),
        1,
        "the base ref is printed once: {text}"
    );
    assert!(!text.contains("f06c800d0c59f2a4"), "{text}");
}

fn inspect_with_tests(count: usize) -> fallow_output::MutationInspectOutput {
    let mut packet = inspect_packet(fallow_output::MutationInspectStatus::Fresh, None);
    packet.covering_tests = (1..=count)
        .map(|index| format!("test/a.test.ts::case {index}"))
        .collect();
    packet
}

#[test]
fn inspect_caps_the_covering_tests_at_ten() {
    let text = plain(&render_inspect(&inspect_with_tests(12)));
    assert!(
        text.contains("\n\n\u{25cf} Covering tests (12)\n"),
        "a blank line comes before the section, as in the run output: {text}"
    );
    assert!(text.contains("  test/a.test.ts::case 10\n"), "{text}");
    assert!(!text.contains("case 11"), "{text}");
    assert!(
        text.contains("  and 2 more tests (see --format json)\n"),
        "{text}"
    );
}

#[test]
fn inspect_puts_a_blank_line_before_each_block_after_the_code() {
    let mut killed = inspect_with_tests(12);
    killed.killed_by = Some("test/a.test.ts::case 3".to_owned());
    let text = plain(&render_inspect(&killed));
    assert!(
        text.contains(
            "  and 2 more tests (see --format json)\n\nKilled by: test/a.test.ts::case 3\n"
        ),
        "{text}"
    );

    let mut unreached = inspect_packet(fallow_output::MutationInspectStatus::Fresh, None);
    unreached.static_test_files = vec!["test/a.test.ts".to_owned()];
    let text = plain(&render_inspect(&unreached));
    assert!(
        text.contains("\n\n\u{25cf} Test files that reach the file (1)\n  test/a.test.ts\n"),
        "{text}"
    );
}

#[test]
fn inspect_shows_ten_covering_tests_with_no_more_line() {
    let text = plain(&render_inspect(&inspect_with_tests(10)));
    assert!(text.contains("  test/a.test.ts::case 10\n"), "{text}");
    assert!(!text.contains("more test"), "{text}");
}

fn min_score_line(score: Option<f64>, min_score: f64) -> String {
    let mut scored = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    scored.summary.score = score;
    let options = RunReportOptions {
        min_score: Some(min_score),
        min_coverage: None,
        code: None,
        inspect_flags: Some(""),
        concurrency_source: None,
    };
    run_text(&scored, &options)
        .lines()
        .find(|line| line.contains("Minimum score"))
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_met_minimum_score_shows_the_ok_prefix() {
    assert_eq!(
        min_score_line(Some(0.8), 50.0),
        "[OK] Minimum score 50%: met"
    );
}

#[test]
fn a_missed_minimum_score_shows_the_failure_prefix() {
    assert_eq!(
        min_score_line(Some(0.4), 50.0),
        "[X] Minimum score 50%: missed"
    );
}

#[test]
fn an_unmeasured_minimum_score_shows_the_inactive_prefix() {
    assert_eq!(
        min_score_line(None, 50.0),
        "[-] Minimum score 50%: not measured"
    );
}

#[test]
fn an_error_line_names_its_mutant() {
    let mut errored = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::RuntimeError)],
        Vec::new(),
    );
    errored.errors = vec![
        fallow_output::MutationRunFinding {
            code: "runtime-error".to_owned(),
            message: "the companion exited".to_owned(),
            mutant_id: Some("m1".to_owned()),
            stderr_tail: None,
        },
        fallow_output::MutationRunFinding {
            code: "test-files-not-discovered".to_owned(),
            message: "the runner does not list 1 static test file".to_owned(),
            mutant_id: None,
            stderr_tail: None,
        },
    ];
    let text = run_text(&errored, &OPTIONS);
    assert!(
        text.contains("Error (runtime-error), mutant m1: the companion exited\n"),
        "{text}"
    );
    assert!(
        text.contains("Error (test-files-not-discovered): the runner does not list"),
        "{text}"
    );
}

#[test]
fn duplicate_test_ids_show_as_a_warning_and_other_findings_as_errors() {
    let mut warned = report(Vec::new(), Vec::new());
    warned.errors = vec![
        fallow_output::MutationRunFinding {
            code: fallow_output::DUPLICATE_TEST_IDS_CODE.to_owned(),
            message: "2 dry-run test ids belong to tests with the same title".to_owned(),
            mutant_id: None,
            stderr_tail: None,
        },
        fallow_output::MutationRunFinding {
            code: "runtime-error".to_owned(),
            message: "the companion exited".to_owned(),
            mutant_id: None,
            stderr_tail: None,
        },
    ];
    let text = run_text(&warned, &OPTIONS);
    assert!(
        text.contains("Warning (duplicate-test-ids): 2 dry-run test ids"),
        "{text}"
    );
    assert!(
        text.contains("Error (runtime-error): the companion exited"),
        "{text}"
    );
}

#[test]
fn the_survived_section_shows_ten_mutants_and_one_more_line() {
    let survivors: Vec<MutantResult> = (1..=12)
        .map(|rank| {
            mutant(
                &format!("s{rank}"),
                if rank % 2 == 0 {
                    "src/a.ts"
                } else {
                    "src/b.ts"
                },
                rank,
                MutantStatus::Survived,
            )
        })
        .collect();
    let text = run_text(&report(survivors, Vec::new()), &OPTIONS);
    assert!(text.contains("\u{25cf} Survived (12)\n"), "{text}");
    assert_eq!(text.matches("      id s").count(), 10, "{text}");
    assert!(text.contains("id s10\n"), "{text}");
    assert!(!text.contains("id s11\n"), "{text}");
    assert!(
        text.contains("  and 2 more survivors (see --format json)\n"),
        "{text}"
    );

    let ten: Vec<MutantResult> = (1..=10)
        .map(|rank| {
            mutant(
                &format!("s{rank}"),
                "src/a.ts",
                rank,
                MutantStatus::Survived,
            )
        })
        .collect();
    let text = run_text(&report(ten, Vec::new()), &OPTIONS);
    assert_eq!(text.matches("      id s").count(), 10, "{text}");
    assert!(!text.contains("more survivor"), "{text}");
}

#[test]
fn inspect_caps_the_static_test_files_under_a_section_header() {
    let mut packet = inspect_packet(fallow_output::MutationInspectStatus::Fresh, None);
    packet.static_test_files = (1..=12)
        .map(|index| format!("test/case-{index:02}.test.ts"))
        .collect();
    let text = plain(&render_inspect(&packet));
    assert!(
        text.contains("\n\n\u{25cf} Test files that reach the file (12)\n"),
        "a blank line comes before the section, as in the run output: {text}"
    );
    assert!(text.contains("  test/case-10.test.ts\n"), "{text}");
    assert!(!text.contains("case-11"), "{text}");
    assert!(
        text.contains("  and 2 more files (see --format json)\n"),
        "{text}"
    );
}

fn excerpt_sides(code: CodeExcerpt) -> (String, String) {
    let report = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Survived)],
        Vec::new(),
    );
    let mut lookup = CodeLookup::default();
    lookup.insert("m1".to_owned(), code);
    let text = run_text(
        &report,
        &RunReportOptions {
            min_score: None,
            min_coverage: None,
            code: Some(&lookup),
            inspect_flags: None,
            concurrency_source: None,
        },
    );
    let line = text
        .lines()
        .find(|line| line.contains(" -> "))
        .unwrap_or_default()
        .to_owned();
    let (original, mutated) = line
        .split_once("arithmetic-operator  ")
        .and_then(|(_, code)| code.split_once(" -> "))
        .unwrap_or_default();
    (original.to_owned(), mutated.to_owned())
}

#[test]
fn a_long_span_centers_the_excerpt_on_the_changed_token() {
    let (original, mutated) = excerpt_sides(excerpt(
        "  return ",
        "alpha_very_long_operand_name_number_one === beta_very_long_operand_name_two || gamma === delta",
        "alpha_very_long_operand_name_number_one === beta_very_long_operand_name_two && gamma === delta",
        ";",
    ));
    assert!(original.contains("two || gamma"), "{original}");
    assert!(mutated.contains("two && gamma"), "{mutated}");
    assert_eq!(
        original.replace("||", "&&"),
        mutated,
        "one window for both sides"
    );
    assert!(original.chars().count() <= 60, "{original}");
}

#[test]
fn the_original_and_the_replacement_share_one_window() {
    let (original, mutated) = excerpt_sides(excerpt(
        "if (inputString === \".\" || ",
        "inputString === \"..\"",
        "false",
        ") return true;",
    ));
    assert_eq!(
        original, "...utString === \".\" || inputString === \"..\") return true;",
        "{original}"
    );
    assert_eq!(
        mutated, "...utString === \".\" || false) return true;",
        "{mutated}"
    );
}

#[test]
fn a_relative_output_file_resolves_against_the_process_directory() {
    let mut relative = input(
        Path::new("/project"),
        MutationArgs::default(),
        MutationConfig::default(),
    );
    relative.output_file = Some(Path::new("reports/mutation.json"));
    let options = run_options(&relative).expect("options");
    let cwd = std::env::current_dir().expect("cwd");
    assert_eq!(
        options.output_paths,
        vec![cwd.join("reports/mutation.json")]
    );
    let absolute = cwd.join("mutation.json");
    relative.output_file = Some(&absolute);
    let options = run_options(&relative).expect("options");
    assert_eq!(options.output_paths, vec![absolute]);
}

#[test]
fn the_plan_list_shows_twenty_mutants_and_one_more_line() {
    let plan = MutationPlanOutput {
        counts: MutationPlanCountsOutput {
            total: 21,
            planned: 21,
            ..MutationPlanCountsOutput::default()
        },
        mutants: (1..=21)
            .map(|rank| MutationPlanMutant {
                location: mutant(&format!("p{rank}"), "src/a.ts", rank, MutantStatus::Pending)
                    .location,
                disposition: MutationPlanDisposition::Planned,
                prune_reason: None,
                pending_reason: None,
                test_reach: None,
            })
            .collect(),
        test_files: vec!["test/a.test.ts".to_owned()],
        ..empty_plan()
    };
    let text = plain(&render_plan(&plan));
    assert!(text.contains("  p20\n"), "{text}");
    assert!(!text.contains("  p21\n"), "{text}");
    assert!(
        text.contains("  and 1 more mutant (see --format json)\n"),
        "{text}"
    );
}

fn skipped(path: &str, reason: &str) -> fallow_output::MutationSkippedFile {
    fallow_output::MutationSkippedFile {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

#[test]
fn skipped_files_get_one_line_with_the_count_of_each_reason() {
    let mut run = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        vec![MutationIncompleteReason::SkippedFiles],
    );
    run.skipped_files = vec![
        skipped("src/A.vue", "runner-cannot-load"),
        skipped("src/b.ts", "parse"),
        skipped("src/C.vue", "runner-cannot-load"),
    ];
    let text = run_text(&run, &OPTIONS);
    assert!(
        text.contains("Skipped files: 1 parse, 2 runner-cannot-load (see --format json)\n"),
        "{text}"
    );

    let mut plan = MutationPlanOutput {
        skipped_files: vec![skipped("src/A.vue", "runner-cannot-load")],
        ..empty_plan()
    };
    let text = plain(&render_plan(&plan));
    assert!(
        text.contains("Skipped files: 1 runner-cannot-load (see --format json)\n"),
        "{text}"
    );
    assert!(
        text.contains("Set mutation.runner to vitest to test component files.\n"),
        "{text}"
    );
    plan.skipped_files = vec![skipped("src/b.ts", "parse")];
    let text = plain(&render_plan(&plan));
    assert!(!text.contains("mutation.runner"), "{text}");
}

#[test]
fn the_runner_config_flag_resolves_inside_the_root() {
    let project = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(project.path()).expect("root");
    std::fs::write(
        root.join("vitest.integration.config.mjs"),
        "export default {};\n",
    )
    .expect("write");
    let args = MutationArgs {
        runner_config: Some(PathBuf::from("vitest.integration.config.mjs")),
        ..MutationArgs::default()
    };
    let options = run_options(&input(&root, args, MutationConfig::default())).unwrap();
    assert_eq!(
        options.runner_config,
        Some(root.join("vitest.integration.config.mjs"))
    );

    let missing = MutationArgs {
        runner_config: Some(PathBuf::from("vitest.missing.config.mjs")),
        ..MutationArgs::default()
    };
    let error = run_options(&input(&root, missing, MutationConfig::default())).unwrap_err();
    assert_eq!(error.exit_code, 2);
    assert_eq!(error.context.as_deref(), Some("mutation.runnerConfig"));
    assert!(
        error.message.starts_with("--runner-config: "),
        "{}",
        error.message
    );
}

#[test]
fn the_runner_project_flags_reach_the_run_options() {
    let project = tempfile::tempdir().expect("dir");
    let args = MutationArgs {
        runner_projects: vec!["unit".to_owned(), "api".to_owned()],
        ..MutationArgs::default()
    };
    let options = run_options(&input(project.path(), args, MutationConfig::default())).unwrap();
    assert_eq!(options.runner_projects, ["unit", "api"]);
}

fn kill_matrix_fixture() -> fallow_output::MutationKillMatrix {
    use fallow_output::{MutationKillMatrix, MutationKillMatrixStatus, MutationTestKillRow};

    MutationKillMatrix {
        status: MutationKillMatrixStatus::Complete,
        reasons: Vec::new(),
        candidates: vec!["test/a.test.ts::adds".to_owned()],
        coverage_without_kills: vec!["test/c.test.ts::loads".to_owned()],
        tests: vec![
            MutationTestKillRow {
                test_id: "test/a.test.ts::adds".to_owned(),
                file: "test/a.test.ts".to_owned(),
                kills: vec!["m1".to_owned()],
                unique_kills: Vec::new(),
                subsuming_tests: vec!["test/b.test.ts::adds".to_owned()],
                notes: vec!["static-test-file-only-export-reach".to_owned()],
                target_only_kills: None,
            },
            MutationTestKillRow {
                test_id: "test/b.test.ts::adds".to_owned(),
                file: "test/b.test.ts".to_owned(),
                kills: vec!["m1".to_owned(), "m2".to_owned()],
                unique_kills: vec!["m2".to_owned()],
                subsuming_tests: Vec::new(),
                notes: Vec::new(),
                target_only_kills: None,
            },
            MutationTestKillRow {
                test_id: "test/c.test.ts::loads".to_owned(),
                file: "test/c.test.ts".to_owned(),
                kills: Vec::new(),
                unique_kills: Vec::new(),
                subsuming_tests: Vec::new(),
                notes: vec!["observed-instrumented-file-only-test".to_owned()],
                target_only_kills: None,
            },
        ],
        targets: None,
        target_mode: None,
    }
}

#[test]
fn mutation_kill_matrix_human_report_distinguishes_candidates_and_evidence_limits() {
    use fallow_output::{MutationKillMatrix, MutationKillMatrixStatus};

    let mut measured = report(
        vec![mutant("m1", "src/math.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    measured.kill_matrix = kill_matrix_fixture();
    let text = run_text(&measured, &OPTIONS);
    for expected in [
        "Test kill evidence: complete",
        "Redundant-test candidates for review (1)",
        "Review each candidate individually.",
        "Removing candidates together can remove all tests for a mutant.",
        "test/a.test.ts::adds\n    File: test/a.test.ts\n    Kills: m1\n    Unique kills: none\n    Individual subsumers: test/b.test.ts::adds",
        "test/b.test.ts::adds\n    File: test/b.test.ts\n    Kills: m1, m2\n    Unique kills: m2\n    Individual subsumers: none",
        "Observed coverage without observed kills (1)",
        "test/c.test.ts::loads\n    File: test/c.test.ts\n    Kills: none",
        "Only this test was observed covering at least one instrumented file.",
        "Only this test file reaches a public export in the static import graph.",
        "Per-test export coverage is unknown.",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }

    measured.kill_matrix.status = MutationKillMatrixStatus::Incomplete;
    measured.kill_matrix.reasons = vec![
        "partial-mutation-run".to_owned(),
        "baseline-failure".to_owned(),
    ];
    measured.kill_matrix.candidates.clear();
    let partial = run_text(&measured, &OPTIONS);
    for expected in [
        "Test kill evidence: incomplete",
        "Candidates are unavailable because the kill matrix is incomplete.",
        "partial-mutation-run:",
        "baseline-failure:",
        "Kills: m1, m2",
    ] {
        assert!(
            partial.contains(expected),
            "missing {expected:?}: {partial}"
        );
    }
    assert!(
        !partial.contains("Redundant-test candidates for review"),
        "{partial}"
    );

    measured.kill_matrix = MutationKillMatrix::default();
    let normal = run_text(&measured, &OPTIONS);
    assert!(
        normal.contains("Test kill evidence: unavailable"),
        "{normal}"
    );
    assert!(normal.contains("kill-matrix-disabled:"), "{normal}");
    assert!(normal.contains("Use --kill-matrix."), "{normal}");
}

#[test]
fn mutation_kill_matrix_human_report_explains_missing_test_file_metadata() {
    use fallow_output::MutationKillMatrixStatus;

    let mut measured = report(Vec::new(), Vec::new());
    measured.kill_matrix = kill_matrix_fixture();
    measured.kill_matrix.status = MutationKillMatrixStatus::Incomplete;
    measured.kill_matrix.reasons = vec!["missing-test-file-metadata".to_owned()];
    measured.kill_matrix.candidates.clear();
    let text = run_text(&measured, &OPTIONS);
    assert!(
        text.contains(
            "missing-test-file-metadata: the runner did not report the test file of some tests."
        ),
        "{text}"
    );
}

#[test]
fn mutation_human_matrix_bounds_rows_and_ids_without_truncating_json() {
    let mut measured = report(Vec::new(), Vec::new());
    measured.kill_matrix = kill_matrix_fixture();
    let templates = measured.kill_matrix.tests.clone();
    measured.kill_matrix.tests.clear();
    measured.kill_matrix.candidates.clear();
    measured.kill_matrix.coverage_without_kills.clear();
    let long_name = "long-test-name-".repeat(12);
    for (group, template) in templates.into_iter().enumerate() {
        for index in 0..11 {
            let mut row = template.clone();
            row.test_id = format!("test/group-{group}/{index:02}::{long_name}");
            if !row.kills.is_empty() {
                row.kills = (0..5).map(|id| format!("mutant-{id:02}")).collect();
                row.unique_kills = (0..4).map(|id| format!("unique-{id:02}")).collect();
                row.subsuming_tests = (0..5)
                    .map(|id| format!("test/index.spec.ts::case-{id:02}::{long_name}"))
                    .collect();
            }
            match group {
                0 => measured.kill_matrix.candidates.push(row.test_id.clone()),
                2 => measured
                    .kill_matrix
                    .coverage_without_kills
                    .push(row.test_id.clone()),
                _ => {}
            }
            measured.kill_matrix.tests.push(row);
        }
    }
    let text = run_text(&measured, &OPTIONS);
    assert!(
        text.contains("Kills: mutant-00, mutant-01, mutant-02"),
        "{text}"
    );
    assert!(
        text.contains("Unique kills: unique-00, unique-01, unique-02"),
        "{text}"
    );
    assert!(
        text.contains("      test/index.spec.ts::case-00::")
            && text.contains("      test/index.spec.ts::case-01::"),
        "{text}"
    );
    assert!(
        text.contains("and 1 more test (see the saved JSON report)"),
        "{text}"
    );
    assert!(
        text.contains("and 2 more mutants (see the saved JSON report)"),
        "{text}"
    );
    assert!(
        text.contains("and 1 more mutant (see the saved JSON report)"),
        "{text}"
    );
    assert!(
        text.contains("and 2 more tests (see the saved JSON report)"),
        "{text}"
    );
    assert!(
        text.contains("See the saved JSON report for complete evidence."),
        "{text}"
    );
    for group in 0..3 {
        let prefix = format!("  test/group-{group}/00::");
        let first = text
            .lines()
            .find(|line| line.starts_with(&prefix))
            .expect("visible first row");
        assert!(first.ends_with("..."), "{first}");
        assert!(first.chars().count() <= 62, "{first}");
        assert!(
            !text.contains(&format!("test/group-{group}/10::")),
            "{text}"
        );
    }
    for line in text
        .lines()
        .filter(|line| line.contains("Individual subsumers:"))
    {
        assert!(line.chars().count() <= 100, "{line}");
    }
    assert!(!text.contains("mutant-04"), "{text}");
    assert!(!text.contains("unique-03"), "{text}");
    assert!(!text.contains("case-04"), "{text}");

    let json = serialize_mutation_json_output(measured).unwrap();
    let rows = json["kill_matrix"]["tests"].as_array().unwrap();
    assert_eq!(rows.len(), 33);
    assert_eq!(rows[10]["test_id"], format!("test/group-0/10::{long_name}"));
    assert_eq!(rows[0]["kills"][4], "mutant-04");
    assert_eq!(rows[0]["unique_kills"][3], "unique-03");
    assert_eq!(
        rows[0]["subsuming_tests"][4],
        format!("test/index.spec.ts::case-04::{long_name}")
    );
}

#[test]
fn mutation_human_inspect_bounds_killers_without_truncating_json() {
    let mut packet = inspect_packet(fallow_output::MutationInspectStatus::Fresh, None);
    let long_name = "long-killing-test-name-".repeat(10);
    packet.kill_matrix_complete = true;
    packet.killing_tests = (0..11)
        .map(|id| format!("test/killers/{id:02}::{long_name}"))
        .collect();
    let text = plain(&render_inspect(&packet));
    assert!(text.contains("Killing tests (complete matrix)"), "{text}");
    assert!(
        text.contains("and 1 more test (see the saved JSON report)"),
        "{text}"
    );
    assert!(
        text.contains("See the saved JSON report for complete evidence."),
        "{text}"
    );
    let first = text
        .lines()
        .find(|line| line.starts_with("  test/killers/00::"))
        .expect("first killer stays visible");
    assert!(first.ends_with("..."), "{first}");
    assert!(first.chars().count() <= 62, "{first}");
    assert!(!text.contains("test/killers/10::"), "{text}");
    let json = serialize_mutation_inspect_json_output(packet).unwrap();
    assert_eq!(json["killing_tests"].as_array().unwrap().len(), 11);
    assert_eq!(
        json["killing_tests"][10],
        format!("test/killers/10::{long_name}")
    );
}

#[test]
fn a_hinted_survivor_shows_the_advisory_note() {
    let plain = mutant("m1", "src/a.ts", 1, MutantStatus::Survived);
    let mut hinted = mutant("m2", "src/a.ts", 2, MutantStatus::Survived);
    hinted.equivalence_hint = Some(fallow_output::MutantEquivalenceHint::TypeNonNullish);
    let text = run_text(&report(vec![plain.clone(), hinted], Vec::new()), &OPTIONS);
    assert_eq!(
        text.matches("hint: the type of the receiver").count(),
        1,
        "{text}"
    );
    assert!(text.contains("record it in a verdict file"), "{text}");
    let without = run_text(&report(vec![plain], Vec::new()), &OPTIONS);
    assert!(!without.contains("hint: the type"), "{without}");
}

#[path = "mutation_cli_kill_matrix_tests.rs"]
mod kill_matrix_targets;

#[test]
fn min_score_flag_with_the_target_first_mode_is_an_input_error() {
    let root = Path::new("/project");
    let target_first = MutationArgs {
        min_score: Some(80.0),
        kill_matrix_for: vec!["test/a.test.ts".to_owned()],
        ..MutationArgs::default()
    };
    let error = min_score(&input(
        root,
        target_first.clone(),
        MutationConfig::default(),
    ))
    .expect_err("the target-first mode has no score");
    assert_eq!(error.exit_code, 2);
    assert!(
        error.message.contains("--kill-matrix-full"),
        "{}",
        error.message
    );

    let full = MutationArgs {
        kill_matrix_full: true,
        ..target_first
    };
    assert_eq!(
        min_score(&input(root, full, MutationConfig::default())).unwrap(),
        Some(80.0)
    );
    let configured = MutationConfig {
        min_score: Some(80.0),
        ..MutationConfig::default()
    };
    let targets_only = MutationArgs {
        kill_matrix_for: vec!["test/a.test.ts".to_owned()],
        ..MutationArgs::default()
    };
    assert_eq!(
        min_score(&input(root, targets_only, configured)).unwrap(),
        Some(80.0),
        "the project minScore skips the gate instead of failing the run"
    );
}

#[test]
fn min_coverage_validates_range_and_prefers_flag_over_config() {
    let root = Path::new(".");
    let configured = MutationConfig {
        min_coverage: Some(75.0),
        ..MutationConfig::default()
    };
    assert_eq!(
        min_coverage(&input(root, MutationArgs::default(), configured.clone())).unwrap(),
        Some(75.0)
    );
    let flagged = MutationArgs {
        min_coverage: Some(90.0),
        ..MutationArgs::default()
    };
    assert_eq!(
        min_coverage(&input(root, flagged, configured)).unwrap(),
        Some(90.0)
    );
    for invalid in [-1.0, 100.1, f64::NAN, f64::INFINITY] {
        let args = MutationArgs {
            min_coverage: Some(invalid),
            ..MutationArgs::default()
        };
        let error = min_coverage(&input(root, args, MutationConfig::default()))
            .expect_err("out of range min-coverage fails");
        assert_eq!(error.exit_code, 2);
        assert!(
            error.message.contains("--min-coverage"),
            "{}",
            error.message
        );
    }
}

#[test]
fn human_output_renders_minimum_coverage_met_missed_and_not_measured() {
    let covered_half = {
        let mut r = report(
            vec![
                mutant("m1", "src/a.ts", 1, MutantStatus::Killed),
                mutant("m2", "src/a.ts", 2, MutantStatus::NoCoverage),
            ],
            Vec::new(),
        );
        r.summary.coverage = Some(0.5);
        r
    };
    let missed = run_text(
        &covered_half,
        &RunReportOptions {
            min_coverage: Some(80.0),
            ..OPTIONS
        },
    );
    assert!(missed.contains("Minimum coverage 80%: missed"), "{missed}");

    let met = run_text(
        &covered_half,
        &RunReportOptions {
            min_coverage: Some(50.0),
            ..OPTIONS
        },
    );
    assert!(met.contains("Minimum coverage 50%: met"), "{met}");

    let unmeasured = report(Vec::new(), Vec::new());
    let skipped = run_text(
        &unmeasured,
        &RunReportOptions {
            min_coverage: Some(50.0),
            ..OPTIONS
        },
    );
    assert!(
        skipped.contains("Minimum coverage 50%: not measured"),
        "{skipped}"
    );

    // 399 of 499 covered (79.9599...%) at minimum 80 must not print "Coverage 80.0%".
    let mut tight = report(Vec::new(), Vec::new());
    tight.summary.counts.total = 499;
    tight.summary.counts.killed = 399;
    tight.summary.counts.no_coverage = 100;
    tight.summary.score = Some(1.0);
    tight.summary.coverage = Some(399.0 / 499.0);
    let tight_text = run_text(
        &tight,
        &RunReportOptions {
            min_coverage: Some(80.0),
            ..OPTIONS
        },
    );
    assert!(
        tight_text.contains("Coverage 79.96%  no coverage 100"),
        "{tight_text}"
    );
    assert!(
        tight_text.contains("Minimum coverage 80%: missed"),
        "{tight_text}"
    );
}

#[path = "mutation_cli_retry_scope_tests.rs"]
mod retry_scope;

#[path = "mutation_cli_time_cap_tests.rs"]
mod time_cap;

#[path = "mutation_cli_reach_tests.rs"]
mod reach_line;

#[path = "mutation_cli_watchdog_tests.rs"]
mod watchdog_note;

#[path = "mutation_cli_timeout_cause_tests.rs"]
mod timeout_cause;

#[test]
fn repeat_dry_run_refuses_the_reach_check() {
    let root = Path::new("/repo");
    let args = MutationArgs {
        repeat_dry_run: true,
        reach_selection: Some(ReachSelectionFlag::Check),
        ..MutationArgs::default()
    };
    let error = run_options(&input(root, args, MutationConfig::default()))
        .expect_err("the two flags conflict");
    assert!(
        error.message.contains("--repeat-dry-run"),
        "{}",
        error.message
    );
}

#[test]
fn the_mutants_document_conflicts_with_a_plan_and_fails_closed_before_a_run() {
    use clap::Parser;
    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: MutationArgs,
    }
    assert!(Command::try_parse_from(["mutation", "--mutants", "authored.json", "--plan"]).is_err());
    // A recheck takes the document to run the authored mutants of the report.
    assert!(
        Command::try_parse_from(["mutation", "--mutants", "authored.json", "--recheck"]).is_ok()
    );
    let dir = tempfile::tempdir().expect("dir");
    let document = dir.path().join("authored.json");
    std::fs::write(
        &document,
        r#"[{"id":"a","source":"../outside.ts","find":"x","replace":"y","intent":"i","author":"a"}]"#,
    )
    .expect("write");
    let args = MutationArgs {
        authored_mutants: Some(document),
        ..MutationArgs::default()
    };
    let error = run_inner(&input(dir.path(), args, MutationConfig::default()))
        .expect_err("a source outside the root stops the run");
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_AUTHORED_INVALID")
    );
    assert_eq!(error.exit_code, 2);
}

#[test]
fn a_recheck_merges_the_earlier_authored_mutants_that_it_did_not_run() {
    use fallow_output::{AuthoredMutantResult, AuthoredMutantRun, AuthoredMutantStatus};
    let dir = tempfile::tempdir().unwrap();
    let source = "export const add = (a, b) => a + b;\n";
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/add.js"), source).unwrap();
    let sha = crate::mutation_inspect::sha256_hex(source.as_bytes());
    let spec = |id: &str| fallow_mutation_runner::AuthoredMutantSpec {
        id: id.to_owned(),
        source: "src/add.js".to_owned(),
        find: "a + b".to_owned(),
        replace: "a - b".to_owned(),
        intent: "i".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    };
    let entry = |id: &str, status: AuthoredMutantStatus| AuthoredMutantResult {
        id: id.to_owned(),
        author: "reviewer".to_owned(),
        intent: "i".to_owned(),
        file: "src/add.js".to_owned(),
        patch_sha256: fallow_mutation_runner::authored_patch_sha256(&spec(id)),
        source_sha256: Some(sha.clone()),
        status,
        reason: None,
        result: Some(AuthoredMutantRun {
            mutant_id: format!("{id}-mutant"),
            line: 1,
            column: 29,
            span: Some((29, 34)),
            function: None,
            mode: None,
            killed_by: None,
            covering_tests: Vec::new(),
        }),
    };
    // A kill whose test file is gone does not carry, and an entry without a
    // run result carries without a count.
    let mut lost_kill = entry("lost-kill", AuthoredMutantStatus::Killed);
    lost_kill.result.as_mut().unwrap().killed_by = Some("test/gone.test.js::t".to_owned());
    let mut not_applied = entry("z-no-match", AuthoredMutantStatus::DoesNotApply);
    not_applied.result = None;
    not_applied.reason = Some(fallow_output::AuthoredNotAppliedReason::NoMatch);
    let saved = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [],
        "files": [{ "path": "src/add.js", "source_sha256": sha }],
        "authored": { "mutants": [
            entry("rerun", AuthoredMutantStatus::Survived),
            entry("kept", AuthoredMutantStatus::Survived),
            lost_kill,
            not_applied,
        ] },
    });
    let path = dir.path().join("report.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let document = [spec("rerun"), spec("kept")]
        .into_iter()
        .map(|spec| (spec.id.clone(), spec))
        .collect();
    let selection =
        recheck::select(&path, dir.path(), &["rerun".to_owned()], Some(&document)).unwrap();
    let mut run = report(Vec::new(), Vec::new());
    run.authored = Some(fallow_output::MutationAuthoredOutput::new(vec![entry(
        "rerun",
        AuthoredMutantStatus::Killed,
    )]));

    let recheck = selection.merge_into(&mut run);

    let authored = run.authored.as_ref().unwrap();
    let statuses: Vec<_> = authored
        .mutants
        .iter()
        .map(|entry| (entry.id.as_str(), entry.status))
        .collect();
    assert_eq!(
        statuses,
        [
            ("kept", AuthoredMutantStatus::Survived),
            ("rerun", AuthoredMutantStatus::Killed),
            ("z-no-match", AuthoredMutantStatus::DoesNotApply)
        ]
    );
    assert_eq!(recheck.carried, 1);
    assert!(recheck.stale_files.is_empty());
    assert_eq!(recheck.killed, 1);
    assert_eq!(recheck.mutants[0].authored_id.as_deref(), Some("rerun"));
    assert_eq!(recheck.mutants[0].mutant_id, "rerun-mutant");
}

#[test]
fn recheck_merge_preserves_overlay_mode_on_new_and_carried_entries() {
    use fallow_output::{
        AuthoredMutantMode, AuthoredMutantResult, AuthoredMutantRun, AuthoredMutantStatus,
    };
    let dir = tempfile::tempdir().unwrap();
    let source = "export const LIMIT = 3;\n";
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/limit.ts"), source).unwrap();
    let sha = crate::mutation_inspect::sha256_hex(source.as_bytes());
    let spec = |id: &str| fallow_mutation_runner::AuthoredMutantSpec {
        id: id.to_owned(),
        source: "src/limit.ts".to_owned(),
        find: "LIMIT = 3".to_owned(),
        replace: "LIMIT = 4".to_owned(),
        intent: "raise limit".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    };
    let overlay_entry = |id: &str, status: AuthoredMutantStatus| AuthoredMutantResult {
        id: id.to_owned(),
        author: "reviewer".to_owned(),
        intent: "raise limit".to_owned(),
        file: "src/limit.ts".to_owned(),
        patch_sha256: fallow_mutation_runner::authored_patch_sha256(&spec(id)),
        source_sha256: Some(sha.clone()),
        status,
        reason: None,
        result: Some(AuthoredMutantRun {
            mutant_id: format!("{id}-mutant"),
            line: 1,
            column: 13,
            span: Some((13, 22)),
            function: None,
            mode: Some(AuthoredMutantMode::Overlay),
            killed_by: None,
            covering_tests: vec!["test/limit.test.ts::checks".to_owned()],
        }),
    };
    let saved = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [],
        "authored": { "mutants": [
            overlay_entry("ov-carried", AuthoredMutantStatus::Survived),
            overlay_entry("ov-rerun", AuthoredMutantStatus::Survived),
        ] },
    });
    let path = dir.path().join("report.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let document = [spec("ov-carried"), spec("ov-rerun")]
        .into_iter()
        .map(|spec| (spec.id.clone(), spec))
        .collect();
    let selection =
        recheck::select(&path, dir.path(), &["ov-rerun".to_owned()], Some(&document)).unwrap();
    let mut run = report(Vec::new(), Vec::new());
    run.authored = Some(fallow_output::MutationAuthoredOutput::new(vec![
        overlay_entry("ov-rerun", AuthoredMutantStatus::Killed),
    ]));

    let recheck = selection.merge_into(&mut run);

    let authored = run.authored.as_ref().unwrap();
    assert_eq!(authored.mutants.len(), 2);
    assert_eq!(authored.mutants[0].id, "ov-carried");
    assert_eq!(authored.mutants[0].status, AuthoredMutantStatus::Survived);
    assert_eq!(
        authored.mutants[0].result.as_ref().and_then(|r| r.mode),
        Some(AuthoredMutantMode::Overlay)
    );
    assert_eq!(authored.mutants[1].id, "ov-rerun");
    assert_eq!(authored.mutants[1].status, AuthoredMutantStatus::Killed);
    assert_eq!(
        authored.mutants[1].result.as_ref().and_then(|r| r.mode),
        Some(AuthoredMutantMode::Overlay)
    );
    assert_eq!(recheck.carried, 1);
    assert_eq!(recheck.killed, 1);
    assert_eq!(recheck.mutants[0].authored_id.as_deref(), Some("ov-rerun"));
    assert_eq!(recheck.mutants[0].mutant_id, "ov-rerun-mutant");
}

#[test]
fn unranked_human_survivors_order_behavioral_before_string_and_logger_noise() {
    let mut logger_removed = mutant("m-logger", "src/a.ts", 1, MutantStatus::Survived);
    logger_removed.location.rank = None;
    logger_removed.location.line = 2;
    logger_removed.location.operator = "removed-call".to_owned();
    logger_removed.location.in_logger_call = true;

    let mut regular_string = mutant("m-string", "src/a.ts", 2, MutantStatus::Survived);
    regular_string.location.rank = None;
    regular_string.location.line = 3;
    regular_string.location.operator = "string-literal".to_owned();

    let mut relational = mutant("m-rel", "src/a.ts", 3, MutantStatus::Survived);
    relational.location.rank = None;
    relational.location.line = 4;
    relational.location.operator = "relational-operator".to_owned();

    let run = report(vec![logger_removed, regular_string, relational], Vec::new());
    let text = run_text(&run, &OPTIONS);
    let rel_pos = text.find("id m-rel").expect("relational shown");
    let str_pos = text.find("id m-string").expect("string shown");
    let log_pos = text.find("id m-logger").expect("logger shown");
    assert!(
        rel_pos < str_pos && str_pos < log_pos,
        "expected relational < string < logger in human output:\n{text}"
    );
}

#[test]
fn ignore_static_flag_overrides_config_and_plan_refuses_it() {
    let root = Path::new("/project");
    let unset = run_options(&input(
        root,
        MutationArgs::default(),
        MutationConfig::default(),
    ))
    .unwrap();
    assert_eq!(unset.ignore_static, None);

    let enabled = run_options(&input(
        root,
        MutationArgs {
            ignore_static: true,
            ..MutationArgs::default()
        },
        MutationConfig {
            ignore_static: Some(false),
            ..MutationConfig::default()
        },
    ))
    .unwrap();
    assert_eq!(enabled.ignore_static, Some(true));

    let disabled = run_options(&input(
        root,
        MutationArgs {
            no_ignore_static: true,
            ..MutationArgs::default()
        },
        MutationConfig {
            ignore_static: Some(true),
            ..MutationConfig::default()
        },
    ))
    .unwrap();
    assert_eq!(disabled.ignore_static, Some(false));

    for args in [
        MutationArgs {
            plan: true,
            ignore_static: true,
            ..MutationArgs::default()
        },
        MutationArgs {
            plan: true,
            no_ignore_static: true,
            ..MutationArgs::default()
        },
    ] {
        let error = run_inner(&input(root, args, MutationConfig::default()))
            .expect_err("plan cannot detect static mutants");
        assert_eq!(error.exit_code, 2);
        assert!(
            error.message.contains("--ignore-static"),
            "{}",
            error.message
        );
    }
}

#[test]
fn human_output_reports_ignored_static_count_only_when_nonzero() {
    let base = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    let base_text = run_text(&base, &OPTIONS);
    assert!(
        !base_text.contains("ignored static") && !base_text.contains("Ignored static"),
        "default output stays clean:\n{base_text}"
    );

    let mut ignored = mutant("m2", "src/a.ts", 2, MutantStatus::Pruned);
    ignored.static_mutant = true;
    ignored.prune_reason = Some(fallow_output::IGNORED_STATIC_REASON.to_owned());
    let with_ignored = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed), ignored],
        Vec::new(),
    );
    let text = run_text(&with_ignored, &OPTIONS);
    assert!(text.contains("ignored static 1"), "{text}");
    assert!(
        text.contains(
            "Ignored static: 1 mutant in module-level code did not run (--ignore-static); excluded from the score."
        ),
        "{text}"
    );
    assert!(text.contains("Pruned: 1 ignored-static"), "{text}");
}

#[test]
fn authored_human_output_marks_whole_file_overlays() {
    use fallow_output::{
        AuthoredMutantMode, AuthoredMutantResult, AuthoredMutantRun, AuthoredMutantStatus,
        MutationAuthoredOutput,
    };

    let make = |id: &str, mode: Option<AuthoredMutantMode>| AuthoredMutantResult {
        id: id.to_owned(),
        author: "reviewer".to_owned(),
        intent: format!("intent of {id}"),
        file: "src/retry.ts".to_owned(),
        patch_sha256: "a".repeat(64),
        source_sha256: Some("b".repeat(64)),
        status: AuthoredMutantStatus::Killed,
        reason: None,
        result: Some(AuthoredMutantRun {
            mutant_id: format!("mid-{id}"),
            line: 3,
            column: 0,
            span: Some((10, 20)),
            function: None,
            mode,
            killed_by: Some("test/retry.test.ts::t1".to_owned()),
            covering_tests: vec!["test/retry.test.ts::t1".to_owned()],
        }),
    };
    let section = MutationAuthoredOutput::new(vec![
        make("ov", Some(AuthoredMutantMode::Overlay)),
        make("sw", None),
    ]);
    let rendered = super::authored_human::render(&section);
    let ov_line = rendered
        .lines()
        .find(|line| line.contains("ov"))
        .expect("overlay line");
    let sw_line = rendered
        .lines()
        .find(|line| line.contains("sw"))
        .expect("switch line");
    assert!(
        ov_line.contains("whole file"),
        "overlay line must mention whole file: {ov_line}"
    );
    assert!(
        !sw_line.contains("whole file"),
        "switch line must not mention whole file: {sw_line}"
    );
}
