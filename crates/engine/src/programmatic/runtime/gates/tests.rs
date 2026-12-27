use super::{RegressionOptions, Tolerance, counts};
use crate::programmatic::{AnalysisOptions, DeadCodeOptions, HealthReportOptions, run_health};
use fallow_output::{FindingSeverity, GroupByMode};
use std::fs;

fn project() -> (tempfile::TempDir, AnalysisOptions) {
    let dir = tempfile::tempdir().expect("project");
    fs::create_dir(dir.path().join("src")).expect("src");
    fs::write(dir.path().join("src/index.ts"), "export const entry = 1;").expect("entry");
    fs::write(dir.path().join("src/orphan.ts"), "export const unused = 2;").expect("orphan");
    let options = AnalysisOptions {
        root: Some(dir.path().to_owned()),
        no_cache: true,
        ..Default::default()
    };
    (dir, options)
}

#[test]
fn warning_promotion_changes_the_finding_and_the_gate_together() {
    let (dir, analysis) = project();
    fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .expect("config");
    let mut options = DeadCodeOptions {
        analysis,
        ..Default::default()
    };
    for (strict, severity) in [(false, "warn"), (true, "error")] {
        options.analysis.gates.fail_on_findings = strict;
        let report = crate::programmatic::serialize_dead_code_programmatic_json(
            crate::programmatic::run_dead_code(&options).expect("analysis"),
        )
        .expect("report");
        assert_eq!(report["findings"][0]["severity"], severity);
        assert_eq!(report["exit_code"], u8::from(strict));
    }
}

#[test]
fn grouping_and_report_only_preserve_the_regression_verdict() {
    let (dir, mut analysis) = project();
    let baseline = serde_json::json!({
        "schema_version": counts::REGRESSION_SCHEMA_VERSION,
        "fallow_version": env!("CARGO_PKG_VERSION"),
        "timestamp": "2026-01-01T00:00:00Z",
        "dead_code": {"total_findings": 0}
    });
    fs::write(dir.path().join("counts.json"), baseline.to_string()).expect("counts");
    analysis.gates.fail_on_regression = Some(RegressionOptions {
        regression_baseline: "counts.json".into(),
        tolerance: Tolerance::Absolute(0),
    });
    let mut options = DeadCodeOptions {
        analysis,
        ..Default::default()
    };
    for advisory in [false, true] {
        options.analysis.gates.report_only = advisory;
        options.analysis.gates.group_by = advisory.then_some(GroupByMode::Directory);
        let report = crate::programmatic::serialize_dead_code_programmatic_json(
            crate::programmatic::run_dead_code(&options).expect("analysis"),
        )
        .expect("report");
        let gate = &report["gate_outcomes"]["regression"];
        assert_eq!(gate["status"], "fail", "{report}");
        assert_eq!(gate["enforced"], !advisory);
        assert_eq!(report["exit_code"], u8::from(!advisory));
        if advisory {
            assert_eq!(report["grouped_by"], "directory");
            assert!(report["groups"].is_array());
        } else {
            assert!(report["regression"].is_object());
        }
    }
}

#[test]
fn health_retains_incomplete_semantic_evidence_and_the_score_gate() {
    let (_dir, mut analysis) = project();
    analysis.type_aware.enabled = Some(true);
    analysis.type_aware.require = fallow_config::TypeAwareRequire::Complete;
    let mut request = HealthReportOptions {
        type_coupling: true,
        companion: Some(|_, _, _| Ok(fallow_types::envelope::TypeAwareMeta::default())),
        min_score: Some(50.0),
        min_severity: Some(FindingSeverity::High),
        ..Default::default()
    };
    request.complexity.analysis = analysis;
    let report = crate::programmatic::serialize_health_programmatic_json(
        run_health(&request).expect("analysis"),
    )
    .expect("report");
    let gates = &report["gate_outcomes"];
    assert_eq!(gates["type-aware-require"]["status"], "fail", "{report}");
    assert_eq!(gates["health-min-score"]["threshold"], 50.0);
    assert_eq!(gates["health-min-severity"]["status"], "pass");
    assert!(gates.get("health-findings").is_none());
    assert_eq!(report["exit_code"], 1);
}

#[test]
fn removed_regression_keys_cannot_silently_reset_the_counts() {
    let (dir, mut analysis) = project();
    analysis.gates.fail_on_regression = Some(RegressionOptions {
        regression_baseline: "counts.json".into(),
        tolerance: Tolerance::Absolute(0),
    });
    let options = DeadCodeOptions {
        analysis,
        ..Default::default()
    };
    for (field, replacement) in [("total_issues", "total_findings"), ("dupes", "duplication")] {
        let mut baseline = serde_json::json!({
            "schema_version": counts::REGRESSION_SCHEMA_VERSION,
            "fallow_version": env!("CARGO_PKG_VERSION"),
            "timestamp": "2026-01-01T00:00:00Z",
            "dead_code": {}
        });
        if field == "total_issues" {
            baseline["dead_code"][field] = 10.into();
        } else {
            baseline[field] = serde_json::json!({"clone_groups": 3});
        }
        fs::write(dir.path().join("counts.json"), baseline.to_string()).expect("counts");
        let error = crate::programmatic::run_dead_code(&options).expect_err("removed key");
        assert_eq!(error.exit_code, 2);
        assert!(error.message.contains(field), "{error}");
        assert!(error.message.contains(replacement), "{error}");
    }
}

#[test]
fn file_scope_skips_regression_before_reading_the_baseline() {
    let (_dir, mut analysis) = project();
    analysis.gates.fail_on_regression = Some(RegressionOptions {
        regression_baseline: "missing.json".into(),
        tolerance: Tolerance::Absolute(0),
    });
    let options = DeadCodeOptions {
        analysis,
        files: vec!["src/index.ts".into()],
        ..Default::default()
    };
    let run = crate::programmatic::run_dead_code(&options).expect("analysis");
    assert_eq!(run.exit_code, 2);
    let json = crate::programmatic::serialize_dead_code_programmatic_json(run).expect("report");
    assert_eq!(json["gate_outcomes"]["regression"]["status"], "skipped");
    assert_eq!(json["exit_code"], 2);
}

#[test]
fn combined_architecture_excludes_dead_code_before_the_verdict() {
    use crate::programmatic::{
        AnalysisKind, CombinedFlags, CombinedOptions, run_combined,
        serialize_combined_programmatic_json,
    };
    let (_dir, analysis) = project();
    let mut options = CombinedOptions {
        analysis,
        flags: CombinedFlags::DEAD_CODE,
        ..Default::default()
    };
    let all = run_combined(&options).expect("all findings");
    assert!(
        all.dead_code
            .as_ref()
            .expect("section")
            .results()
            .total_findings()
            > 0
    );
    options.analysis.gates.only_analyses = vec![AnalysisKind::Architecture];
    let run = run_combined(&options).expect("analysis");
    assert_eq!(run.exit_code, 0);
    assert_eq!(
        run.dead_code
            .as_ref()
            .expect("section")
            .results()
            .total_findings(),
        0
    );
    let json = serialize_combined_programmatic_json(run).expect("report");
    assert_eq!(
        json["gate_outcomes"]["error-severity-findings"]["status"],
        "pass"
    );
    assert_eq!(json["exit_code"], 0);
}

#[test]
fn snapshot_and_trend_share_the_project_root() {
    let (_dir, analysis) = project();
    let mut request = HealthReportOptions::default();
    request.complexity.analysis = analysis;
    request.save_snapshot = Some("snapshot.json".into());
    run_health(&request).expect("save");
    request.trend_from = request.save_snapshot.take();
    let output = run_health(&request).expect("read saved snapshot");
    let json = crate::programmatic::serialize_health_programmatic_json(output).expect("report");
    assert!(json["health_trend"].is_object(), "{json}");
}

#[test]
fn missing_companion_records_a_fallback_but_a_failed_query_keeps_the_rules() {
    let (_dir, mut analysis) = project();
    analysis.type_aware.enabled = Some(true);
    analysis.semantic_refinement = Some(|_, _, _, _| {
        Err(fallow_output::ProgrammaticError::new("missing", 2)
            .with_code(super::semantic::SIDECAR_NOT_FOUND))
    });
    let mut options = DeadCodeOptions {
        analysis,
        ..Default::default()
    };
    let run = crate::programmatic::run_dead_code(&options).expect("best effort");
    let report = crate::programmatic::serialize_dead_code_programmatic_json(run).expect("report");
    assert_eq!(
        report["gate_outcomes"]["type-aware-fallback"]["status"],
        "skipped"
    );
    options.analysis.semantic_refinement = Some(|_, _, _, _| {
        Err(fallow_output::ProgrammaticError::new("query", 2).with_code("FALLOW_TYPE_AWARE_FAILED"))
    });
    let run = crate::programmatic::run_dead_code(&options).expect("best effort");
    let report = crate::programmatic::serialize_dead_code_programmatic_json(run).expect("report");
    assert!(report["gate_outcomes"].get("type-aware-fallback").is_none());
    options.analysis.type_aware.require = fallow_config::TypeAwareRequire::Complete;
    assert_eq!(
        crate::programmatic::run_dead_code(&options)
            .expect_err("required query")
            .exit_code,
        2
    );
}

#[test]
fn inspect_query_errors_follow_dead_code_without_lowering_severity() {
    use crate::programmatic::inspect::{InspectHost, InspectOptions, InspectTarget, report};
    use fallow_config::TypeAwareRequire::{BestEffort, Complete};
    struct FailedQuery;
    impl InspectHost for FailedQuery {
        fn trace(
            &self,
            _: &fallow_config::ResolvedConfig,
            _: fallow_types::semantic::SemanticSymbol,
        ) -> super::super::ProgrammaticResult<fallow_types::semantic::SemanticSymbolTrace> {
            Err(fallow_output::ProgrammaticError::new("query failed", 2)
                .with_code("FALLOW_TRACE_FAILED")
                .with_context("inspect.trace_export"))
        }
    }
    let (_dir, mut analysis) = project();
    analysis.type_aware.enabled = Some(true);
    analysis.semantic_refinement = Some(|_, _, _, _| {
        Err(fallow_output::ProgrammaticError::new("query failed", 2)
            .with_code("FALLOW_TYPE_AWARE_FAILED"))
    });
    analysis.gates.findings_gate = false;
    for policy in [BestEffort, Complete] {
        analysis.type_aware.require = policy;
        let control = crate::programmatic::run_dead_code(&DeadCodeOptions {
            analysis: analysis.clone(),
            ..Default::default()
        })
        .and_then(crate::programmatic::serialize_dead_code_programmatic_json);
        for target in [
            InspectTarget::File {
                file: "src/index.ts".into(),
            },
            InspectTarget::Symbol {
                file: "src/index.ts".into(),
                export_name: "entry".into(),
            },
        ] {
            let result = report(
                &InspectOptions {
                    analysis: analysis.clone(),
                    target,
                    symbol_chain: false,
                    cloud: false,
                    include_churn: false,
                    max_file_size: None,
                    analysis_run_id: None,
                },
                &FailedQuery,
            );
            match &control {
                Ok(dead) => {
                    let inspection = result.expect("syntactic report");
                    assert_eq!(inspection["exit_code"], dead["exit_code"]);
                    assert!(inspection["gate_outcomes"]["type-aware-fallback"].is_null());
                    assert!(
                        inspection["evidence"]["dead_code"]["message"]
                            .as_str()
                            .expect("query failure")
                            .contains("query failed")
                    );
                }
                Err(error) => assert_eq!(
                    result.expect_err("required query").exit_code,
                    error.exit_code
                ),
            }
        }
    }
}

#[test]
fn configured_refinement_requires_a_host_opt_in() {
    let (dir, mut analysis) = project();
    fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"typeAware":{"enabled":true}}"#,
    )
    .expect("config");
    analysis.semantic_refinement = Some(|_, _, _, _| {
        Err(fallow_output::ProgrammaticError::new("missing", 2)
            .with_code(super::semantic::SIDECAR_NOT_FOUND))
    });
    let mut options = DeadCodeOptions {
        analysis,
        ..Default::default()
    };
    assert!(super::super::type_aware_config::layers_turn_on_type_aware(
        &options.analysis
    ));
    let error = crate::programmatic::run_dead_code(&options).expect_err("host handles config");
    assert_eq!(
        error.code.as_deref(),
        Some(crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED)
    );
    options.analysis.gates.type_aware_policy = super::TypeAwarePolicy::Configured;
    let run = crate::programmatic::run_dead_code(&options).expect("configured request");
    let report = crate::programmatic::serialize_dead_code_programmatic_json(run).expect("report");
    assert_eq!(
        report["gate_outcomes"]["type-aware-fallback"]["status"],
        "skipped"
    );
}

#[test]
fn gate_options_round_trip_and_keep_omitted_defaults() {
    let json = serde_json::json!({
        "group_by": "directory",
        "only_analyses": ["architecture", "duplication"],
        "baselines": {"duplication": "saved.json"},
        "fail_on_regression": {"regression_baseline": "counts.json", "tolerance": {"absolute": 2}}
    });
    let gates: super::GateOptions = serde_json::from_value(json).expect("options");
    assert_eq!(gates.group_by, Some(GroupByMode::Directory));
    assert!(gates.findings_gate);
    assert!(!gates.fail_on_findings);
    assert!(!gates.report_only);
    let encoded = serde_json::to_value(&gates).expect("encode");
    assert_eq!(
        serde_json::from_value::<super::GateOptions>(encoded).expect("decode"),
        gates
    );
}

/// Only a `complete` query with an input gap counts, and only under the
/// `complete` policy. A query that two sections share counts one time. The note never fails a run.
#[test]
fn the_unresolved_types_note_counts_complete_queries_with_a_gap() {
    use fallow_types::semantic::{
        SemanticCapability, SemanticCompleteness, SemanticInputGap, SemanticInputGapKind,
        SemanticQuerySummary,
    };
    let query = |query_id, status, gaps: usize| SemanticQuerySummary {
        query_id,
        capability: SemanticCapability::TypeCoupling,
        assertion: String::new(),
        status,
        reason_code: None,
        total_evidence_count: 0,
        truncated: false,
        omissions: Vec::new(),
        input_gaps: vec![
            SemanticInputGap {
                kind: SemanticInputGapKind::UnresolvedModuleRequest,
                count: 3,
            };
            gaps
        ],
        actions: Vec::new(),
    };
    let meta = |queries| fallow_types::envelope::TypeAwareMeta {
        queries,
        ..Default::default()
    };
    let affected = [
        meta(vec![
            query(0, SemanticCompleteness::Complete, 2),
            query(1, SemanticCompleteness::Complete, 0),
            query(2, SemanticCompleteness::Partial, 1),
        ]),
        meta(vec![
            query(0, SemanticCompleteness::Complete, 2),
            query(3, SemanticCompleteness::Complete, 1),
        ]),
    ];
    let note = super::unresolved_types_outcome(true, &affected).expect("two queries have a gap");
    assert_eq!(note.status, fallow_output::GateStatus::Warn);
    assert_eq!(note.observed, Some(2.0));
    assert!(!note.fails_run());

    assert_eq!(super::unresolved_types_outcome(false, &affected), None);
    let clean = [meta(vec![query(0, SemanticCompleteness::Complete, 0)])];
    assert_eq!(super::unresolved_types_outcome(true, &clean), None);
}

#[test]
fn health_min_score_uses_score_range_to_pass_skip_or_fail() {
    use fallow_output::{GateName, GateStatus};

    let check = |score, lowest| {
        super::health_gate_outcomes(
            &super::HealthGateInputs {
                report_only: false,
                min_score: Some((95.0, Some(super::ScoreRange { score, lowest }))),
                min_severity: None,
                coverage_gaps: None,
                runtime_coverage: None,
                baseline_staleness: None,
                fail_on_stale_baseline: false,
                blocking_findings: 0,
                type_aware_meta: None,
                parse_error: None,
                stale_threshold_override: None,
                unmatched_coverage: None,
            },
            None,
            false,
        )
        .expect("health gates")
    };

    for (score, lowest, expected_status, expected_unjudged) in [
        (100.0, 100.0, GateStatus::Pass, false),
        (100.0, 90.0, GateStatus::Skipped, true),
        (94.0, 84.0, GateStatus::Fail, false),
    ] {
        let gates = check(score, lowest);
        let outcome = gates
            .get(&GateName::HealthMinScore)
            .expect("health-min-score");
        assert_eq!(outcome.status, expected_status);
        assert_eq!(outcome.observed, Some(score));
        assert_eq!(outcome.threshold, Some(95.0));
        assert_eq!(super::min_score_unjudged(Some(&gates)), expected_unjudged);
    }
}

#[test]
fn combined_health_decides_on_the_type_coupling_evidence() {
    use crate::programmatic::{
        CombinedFlags, CombinedOptions, run_combined, serialize_combined_programmatic_json,
    };
    use fallow_config::TypeAwareRequire::{BestEffort, Complete};
    use fallow_types::envelope::TypeAwareMeta;
    use fallow_types::semantic::{SemanticAnalysisIdentity, SemanticCompleteness};

    fn meta(completeness: SemanticCompleteness) -> TypeAwareMeta {
        TypeAwareMeta {
            identity: Some(SemanticAnalysisIdentity {
                completeness,
                ..Default::default()
            }),
            executed: true,
            ..Default::default()
        }
    }

    let (_dir, mut analysis) = project();
    analysis.type_aware.enabled = Some(true);
    analysis.gates.findings_gate = false;
    analysis.semantic_refinement =
        Some(|_, _, _, _| Ok(Some(meta(SemanticCompleteness::Complete))));

    let failed_coupling: super::health::TypeCoupling = |_, _, _| {
        Err(fallow_output::ProgrammaticError::new("coupling failed", 2)
            .with_code("FALLOW_TYPE_AWARE_FAILED"))
    };
    let evidences: [(&str, super::health::TypeCoupling); 3] = [
        ("complete", |_, _, _| {
            Ok(meta(SemanticCompleteness::Complete))
        }),
        ("partial", |_, _, _| Ok(meta(SemanticCompleteness::Partial))),
        ("failed", failed_coupling),
    ];

    for flags in [
        CombinedFlags::HEALTH,
        CombinedFlags::HEALTH.with(CombinedFlags::DUPLICATION),
        CombinedFlags::HEALTH.with(CombinedFlags::DEAD_CODE),
    ] {
        for (evidence_kind, companion) in evidences {
            for policy in [BestEffort, Complete] {
                let mut options = CombinedOptions {
                    analysis: analysis.clone(),
                    flags,
                    companion: Some(companion),
                    ..Default::default()
                };
                options.analysis.type_aware.require = policy;
                let outcome = run_combined(&options);
                if evidence_kind == "failed" && policy == Complete {
                    assert_eq!(outcome.expect_err("required coupling failure").exit_code, 2);
                    continue;
                }
                let report = serialize_combined_programmatic_json(outcome.expect("combined run"))
                    .expect("report");
                let health_meta = &report["_meta"]["health"]["type_aware"];
                assert!(
                    health_meta.is_object(),
                    "{flags:?} {evidence_kind} {policy:?}: {report}"
                );
                let expected_policy = if policy == Complete {
                    "complete"
                } else {
                    "best-effort"
                };
                assert_eq!(health_meta["required_completeness"], expected_policy);
                if evidence_kind == "failed" {
                    assert!(
                        health_meta["warnings"]
                            .as_array()
                            .is_some_and(|warnings| !warnings.is_empty()),
                        "{health_meta}"
                    );
                }
                match (policy, evidence_kind) {
                    (Complete, "complete") => {
                        assert_eq!(report["exit_code"], 0, "{report}");
                        assert_eq!(
                            report["gate_outcomes"]["type-aware-require"]["status"], "pass",
                            "{report}"
                        );
                    }
                    (Complete, "partial") => {
                        assert_eq!(report["exit_code"], 1, "{report}");
                        assert_eq!(
                            report["gate_outcomes"]["type-aware-require"]["status"], "fail",
                            "{report}"
                        );
                    }
                    (BestEffort, _) => {
                        assert_eq!(report["exit_code"], 0, "{report}");
                        assert!(report["gate_outcomes"].get("type-aware-require").is_none());
                    }
                    (Complete, _) => unreachable!(),
                }
            }
        }
    }
}

#[test]
fn combined_without_health_or_type_aware_skips_coupling_companion() {
    use crate::programmatic::{CombinedFlags, CombinedOptions, run_combined};
    use fallow_config::TypeAwareRequire::Complete;
    use fallow_types::envelope::TypeAwareMeta;
    use fallow_types::semantic::{SemanticAnalysisIdentity, SemanticCompleteness};

    let (_dir, mut analysis) = project();
    analysis.type_aware.enabled = Some(true);
    analysis.gates.findings_gate = false;
    analysis.semantic_refinement = Some(|_, _, _, _| {
        Ok(Some(TypeAwareMeta {
            identity: Some(SemanticAnalysisIdentity {
                completeness: SemanticCompleteness::Complete,
                ..Default::default()
            }),
            executed: true,
            ..Default::default()
        }))
    });

    let fail_if_called: super::health::TypeCoupling = |_, _, _| {
        Err(
            fallow_output::ProgrammaticError::new("unexpected coupling call", 2)
                .with_code("FALLOW_TYPE_AWARE_FAILED"),
        )
    };

    let mut no_health = CombinedOptions {
        analysis: analysis.clone(),
        flags: CombinedFlags::DEAD_CODE,
        companion: Some(fail_if_called),
        ..Default::default()
    };
    no_health.analysis.type_aware.require = Complete;
    assert_eq!(
        run_combined(&no_health).expect("dead-code only").exit_code,
        0
    );

    let mut disabled = CombinedOptions {
        analysis,
        flags: CombinedFlags::HEALTH,
        companion: Some(fail_if_called),
        ..Default::default()
    };
    disabled.analysis.type_aware.enabled = Some(false);
    assert_eq!(run_combined(&disabled).expect("disabled").exit_code, 0);
}

#[test]
fn combined_health_only_host_resolves_configured_type_aware_without_dead_code_callback() {
    use crate::programmatic::{
        CombinedFlags, CombinedOptions, run_combined, serialize_combined_programmatic_json,
    };
    use fallow_types::envelope::TypeAwareMeta;
    use fallow_types::semantic::{SemanticAnalysisIdentity, SemanticCompleteness};

    let (dir, mut analysis) = project();
    fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"typeAware":{"enabled":true,"require":"complete"}}"#,
    )
    .expect("config");
    analysis.gates.findings_gate = false;
    analysis.gates.type_aware_policy = super::TypeAwarePolicy::Configured;

    let options = CombinedOptions {
        analysis,
        flags: CombinedFlags::HEALTH,
        companion: Some(|_, _, _| {
            Ok(TypeAwareMeta {
                identity: Some(SemanticAnalysisIdentity {
                    completeness: SemanticCompleteness::Complete,
                    ..Default::default()
                }),
                executed: true,
                ..Default::default()
            })
        }),
        ..Default::default()
    };
    let report =
        serialize_combined_programmatic_json(run_combined(&options).expect("health-only run"))
            .expect("report");
    assert_eq!(report["exit_code"], 0, "{report}");
    assert_eq!(
        report["gate_outcomes"]["type-aware-require"]["status"], "pass",
        "{report}"
    );
    assert_eq!(
        report["_meta"]["health"]["type_aware"]["required_completeness"],
        "complete"
    );
}

#[test]
fn api_runs_compare_only_counts_that_belong_together() {
    use fallow_types::finding_filter_set::Selection;
    use fallow_types::rules::{Rule, RuleSet};
    let (dir, mut analysis) = project();
    let path = dir.path().join("counts.json");
    let baseline = serde_json::json!({
        "schema_version": counts::REGRESSION_SCHEMA_VERSION,
        "fallow_version": env!("CARGO_PKG_VERSION"), "timestamp": "t",
        "count_settings": [],
        "dead_code": {"total_findings": 2, "unused_exports": 2}
    });
    fs::write(&path, baseline.to_string()).expect("write baseline");
    analysis.gates.fail_on_regression = Some(RegressionOptions {
        regression_baseline: path,
        tolerance: Tolerance::Absolute(0),
    });
    let mut options = DeadCodeOptions {
        analysis,
        selection: Selection::Only(RuleSet::empty().with(Rule::UnusedFile)),
        ..Default::default()
    };
    let report = crate::programmatic::run_dead_code(&options).expect("compare selected counts");
    assert_eq!(report.exit_code, 1);
    let comparison = report.output.regression.expect("comparison");
    assert_eq!(comparison.baseline_total, Some(0));
    assert_eq!(comparison.current_total, Some(1));
    options.show_cascade = true;
    let err = crate::programmatic::run_dead_code(&options).expect_err("settings differ");
    assert_eq!(err.exit_code, 2);

    let architecture = crate::programmatic::ArchitectureOptions {
        analysis: options.analysis,
        ..Default::default()
    };
    let report =
        crate::programmatic::run_architecture(&architecture).expect("compare architecture");
    let comparison = report.output.regression.expect("architecture gate");
    assert_eq!(comparison.baseline_total, Some(0));
    assert_eq!(comparison.current_total, Some(0));
}

#[test]
fn every_counted_result_key_has_a_saved_count() {
    use fallow_types::results::TOTAL_FINDING_RESULT_KEYS;
    let mut json = serde_json::json!({});
    for &key in TOTAL_FINDING_RESULT_KEYS {
        json[key] = 1.into();
        assert!(
            fallow_types::rules::RuleSet::for_result_key(key).is_some(),
            "{key}"
        );
    }
    let counts: counts::CheckCounts = serde_json::from_value(json).expect("read counts");
    let deltas = counts::CheckCounts::default().deltas(&counts);
    for &key in TOTAL_FINDING_RESULT_KEYS {
        assert!(deltas.contains(&(key, 1)), "missing count for {key}");
    }
}

#[test]
fn combined_runs_check_the_settings_of_the_dead_code_session() {
    use crate::programmatic::{CombinedFlags, CombinedOptions, run_combined};

    let (dir, mut analysis) = project();
    let path = dir.path().join("counts.json");
    fs::write(
        &path,
        r#"{
        "schema_version":3, "fallow_version":"4", "timestamp":"t",
        "count_settings":["show-cascade"], "dead_code":{"total_findings":0}
    }"#,
    )
    .expect("write baseline");
    analysis.gates.fail_on_regression = Some(RegressionOptions {
        regression_baseline: path,
        tolerance: Tolerance::Absolute(0),
    });
    for flags in [CombinedFlags::DEAD_CODE, CombinedFlags::ALL_DOMAINS] {
        let mut options = CombinedOptions {
            analysis: analysis.clone(),
            flags,
            ..Default::default()
        };
        let err = run_combined(&options).expect_err("settings differ");
        assert_eq!(err.exit_code, 2);
        options.flags = flags.with(CombinedFlags::SHOW_CASCADE);
        let run = run_combined(&options).expect("same settings");
        assert_eq!(run.exit_code, 1);
        assert!(
            run.dead_code
                .expect("dead code")
                .output
                .regression
                .expect("comparison")
                .exceeded
        );
    }
}
