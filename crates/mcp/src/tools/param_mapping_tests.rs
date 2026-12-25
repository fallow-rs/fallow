//! Each test sends tool params to the production options builder of the tool
//! and checks the options or the refusal.

use std::path::{Path, PathBuf};

use fallow_config::{AuditGate, AuditWorsened, DetectionMode, TypeAwareRequire};
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::security::SecurityGateMode;
use fallow_engine::programmatic::{
    AuditOptions, DeadCodeOptions, DuplicationOptions, HealthReportOptions, ProjectInfoFlags,
    SecurityFlags, SkippedFiles, TraceCloneOptions, TraceCloneTarget,
};
use fallow_output::{FindingSeverity, GroupByMode};
use fallow_types::finding_filter_set::Selection;
use fallow_types::trace_usage::DependencyUsageQuery;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{
    analyze, architecture, audit, check_runtime_coverage, duplication, health, impact,
    project_info, security, similar_code, suppressions, trace,
};

fn parse<P: DeserializeOwned>(params: Value) -> P {
    serde_json::from_value(params).expect("params deserialize")
}

fn path(value: &str) -> PathBuf {
    PathBuf::from(value)
}

/// The message of a refusal body. The body has `error: true` and exit code 2.
fn message(body: &str) -> String {
    let body: Value = serde_json::from_str(body).expect("a refusal body is JSON");
    assert_eq!(body["error"], true, "{body}");
    assert_eq!(body["exit_code"], 2, "{body}");
    body["message"].as_str().expect("message").to_string()
}

fn analyze(params: Value) -> Result<DeadCodeOptions, String> {
    analyze::dead_code_options_from_params(&parse(params), None, EnvSnapshot::none())
}

fn duplication(params: Value) -> Result<DuplicationOptions, String> {
    duplication::duplication_options_from_params(&parse(params), None, EnvSnapshot::none())
}

fn health(params: Value) -> HealthReportOptions {
    health::health_report_from_params(&parse(params), None, EnvSnapshot::none())
        .expect("health options")
}

fn audit(params: Value) -> Result<AuditOptions, String> {
    audit::audit_options_from_params(&parse(params), None, EnvSnapshot::none())
}

fn trace_clone(params: Value) -> Result<TraceCloneOptions, String> {
    trace::trace_clone_options_from_params(&parse(params), None, EnvSnapshot::none())
}

#[test]
fn analyze_params_reach_the_options() {
    let options = analyze(json!({
        "changed_since": "main",
        "no_package_baselines": true,
        "baseline": "baseline.json",
        "fail_on_regression": true,
        "tolerance": "2%",
        "regression_baseline": "reg.json",
        "group_by": "owner",
        "show_cascade": true,
    }))
    .expect("analyze options");
    let gates = &options.analysis.gates;
    assert_eq!(options.analysis.changed_since.as_deref(), Some("main"));
    assert!(options.analysis.no_package_baselines);
    assert!(options.analysis.explain);
    assert!(options.show_cascade);
    assert_eq!(gates.baselines.dead_code, Some(path("baseline.json")));
    assert_eq!(gates.group_by, Some(GroupByMode::Owner));
    let regression = gates.fail_on_regression.as_ref().expect("regression gate");
    assert_eq!(regression.regression_baseline, Path::new("reg.json"));
    assert_eq!(regression.tolerance.allowed_delta(100), 2.0);

    let blank = analyze(json!({ "baseline": "" })).expect("analyze options");
    assert_eq!(blank.analysis.gates.baselines.dead_code, None);
    assert_eq!(blank.analysis.gates.fail_on_regression, None);
}

#[test]
fn analyze_refuses_an_unknown_rule_and_a_rule_of_another_kind() {
    let unknown = message(&analyze(json!({ "only_rules": ["unused-fil"] })).unwrap_err());
    assert!(unknown.contains("Unknown rule 'unused-fil'"), "{unknown}");
    assert!(unknown.contains("unused-file"), "{unknown}");
    let mixed = analyze(json!({ "only_rules": ["unused-file", "boundaries"] })).unwrap_err();
    assert!(mixed.contains("kind = architecture"), "{mixed}");
}

/// `[]` selects no rule or leaves out no rule. It is not the same as an
/// omitted parameter.
#[test]
fn empty_rule_lists_reach_the_options() {
    let only = analyze(json!({ "only_rules": [] })).expect("analyze options");
    assert!(matches!(only.selection, Selection::Only(rules) if rules.is_empty()));
    let skip = architecture::architecture_options_from_params(
        &parse(json!({ "skip_rules": [] })),
        None,
        EnvSnapshot::none(),
    )
    .expect("architecture options");
    assert!(matches!(skip.selection, Selection::AllExcept(rules) if rules.is_empty()));
}

#[test]
fn type_aware_params_reach_analyze_health_and_audit() {
    let analyze = analyze(json!({
        "type_aware": true,
        "type_aware_projects": ["tsconfig.app.json"],
        "type_aware_require": "complete",
    }))
    .expect("analyze options")
    .analysis;
    assert_eq!(analyze.type_aware.enabled, Some(true));
    assert_eq!(
        analyze.type_aware.projects,
        [PathBuf::from("tsconfig.app.json")]
    );
    assert_eq!(analyze.type_aware.require, TypeAwareRequire::Complete);
    assert!(analyze.type_aware_require_explicit);

    let health = health(json!({
        "type_aware": true,
        "type_coupling": true,
        "shallow_directories": true,
    }));
    assert_eq!(health.complexity.analysis.type_aware.enabled, Some(true));
    assert!(health.type_coupling);
    assert!(health.shallow_directories);

    // `best-effort` is the default, so only `complete` shows that the value arrives.
    let audit = audit(json!({ "type_aware": true, "type_aware_require": "complete" }))
        .expect("audit options")
        .analysis;
    assert_eq!(audit.type_aware.enabled, Some(true));
    assert_eq!(audit.type_aware.require, TypeAwareRequire::Complete);
    assert!(audit.type_aware_require_explicit);
}

/// `no_baseline` turns the `baselines` config section off for one call, as
/// `--no-baseline` does on the CLI.
#[test]
fn analysis_tools_forward_no_baseline() {
    let set = |value: bool| {
        let params = json!({ "no_baseline": value });
        [
            analyze(params.clone()).expect("analyze").analysis,
            health(params.clone()).complexity.analysis,
            duplication(params.clone()).expect("duplication").analysis,
            architecture::architecture_options_from_params(
                &parse(params.clone()),
                None,
                EnvSnapshot::none(),
            )
            .expect("architecture")
            .analysis,
            audit(params).expect("audit").analysis,
        ]
        .map(|analysis| analysis.no_baseline)
    };
    assert_eq!(set(true), [true; 5]);
    assert_eq!(set(false), [false; 5]);
}

#[test]
fn duplication_gate_params_reach_the_options() {
    let options = duplication(json!({
        "only_rules": ["suppressions"],
        "no_package_baselines": true,
        "threshold": 5.5,
        "explain_skipped": true,
        "baseline": "base.json",
        "group_by": "section",
    }))
    .expect("duplication options");
    let gates = &options.analysis.gates;
    assert!(matches!(options.selection, Selection::Only(rules) if !rules.is_empty()));
    assert!(options.analysis.no_package_baselines);
    assert_eq!(options.threshold, Some(5.5));
    assert_eq!(gates.explain_skipped, SkippedFiles::Explain);
    assert_eq!(gates.baselines.duplication, Some(path("base.json")));
    assert_eq!(gates.group_by, Some(GroupByMode::Section));
}

/// `false` turns the config value off, so it must stay different from an
/// omitted parameter.
#[test]
fn duplication_switches_keep_an_explicit_false() {
    for value in [Some(true), Some(false), None] {
        let params = json!({
            "fingerprint": "dup:7f3a2c1e",
            "ignore_symlinks": value,
            "ignore_imports": value,
        });
        for options in [
            duplication(params.clone()).expect("duplication options"),
            trace_clone(params).expect("trace options").duplication,
        ] {
            assert_eq!(options.ignore_symlinks, value);
            assert_eq!(options.ignore_imports, value);
        }
    }
}

#[test]
fn duplication_and_trace_refuse_a_bad_mode_or_occurrence_count() {
    let refusals = |params: Value| {
        let mut trace_params = params.clone();
        trace_params["fingerprint"] = json!("dup:7f3a2c1e");
        [
            message(&duplication(params).unwrap_err()),
            message(&trace_clone(trace_params).unwrap_err()),
        ]
    };
    for mode in ["aggressive", "Exact"] {
        for text in refusals(json!({ "mode": mode })) {
            assert!(text.contains(&format!("Invalid mode '{mode}'")), "{text}");
            for valid in ["exact", "structural", "loose"] {
                assert!(text.contains(valid), "{text}");
            }
        }
    }
    for (mode, replacement) in [
        ("strict", "exact"),
        ("mild", "exact"),
        ("weak", "exact with normalization.ignoreStringValues: true"),
        (
            "semantic",
            "loose (set normalization.consistentIdentifiers: false to keep v3 matches)",
        ),
    ] {
        for text in refusals(json!({ "mode": mode })) {
            assert!(
                text.contains(&format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )),
                "{mode}: {text}"
            );
        }
    }
    for text in refusals(json!({ "min_occurrences": 1 })) {
        assert!(
            text.contains("min_occurrences must be at least 2"),
            "{text}"
        );
        assert!(text.contains("(got 1)"), "{text}");
    }
    for text in refusals(json!({ "min_tokens": 0 })) {
        assert!(text.contains("min_tokens must be at least 1"), "{text}");
    }
    let blank = duplication(json!({ "mode": "" })).expect("a blank mode is not set");
    assert_eq!(blank.mode, None);
}

#[test]
fn health_gate_and_coverage_params_reach_the_options() {
    let options = health(json!({
        "baseline": "base.json",
        "baseline_mode": "identity",
        "runtime_coverage": "./coverage",
        "min_invocations_hot": 250,
        "min_observation_volume": 7500,
        "low_traffic_threshold": 0.002,
        "min_score": 70.0,
        "min_severity": "critical",
        "churn_file": "churn.json",
        "trend": true,
        "trend_from": "/ci/baseline.json",
        "group_by": "owner",
        "group": "@team/a,!@team/b",
        "max_file_lines": 400,
    }));
    let gates = &options.complexity.analysis.gates;
    assert_eq!(gates.baselines.health, Some(path("base.json")));
    assert_eq!(gates.group_by, Some(GroupByMode::Owner));
    assert_eq!(
        options.group_filter,
        Some(vec!["@team/a".to_string(), "!@team/b".to_string()])
    );
    let runtime = options
        .complexity
        .runtime_coverage
        .as_ref()
        .expect("runtime coverage");
    assert_eq!(runtime.path, Path::new("./coverage"));
    assert_eq!(runtime.min_invocations_hot, 250);
    assert_eq!(runtime.min_observation_volume, Some(7500));
    assert_eq!(runtime.low_traffic_threshold, Some(0.002));
    assert_eq!(options.complexity.max_file_lines, Some(400));
    assert_eq!(options.min_score, Some(70.0));
    assert_eq!(options.min_severity, Some(FindingSeverity::Critical));
    assert_eq!(options.churn_file, Some(path("churn.json")));
    assert!(options.trend);
    assert_eq!(options.trend_from, Some(path("/ci/baseline.json")));
}

#[test]
fn health_thresholds_keep_their_limit_values() {
    let options = health(json!({ "max_cyclomatic": 0, "max_cognitive": u16::MAX, "top": 0 }));
    assert_eq!(options.complexity.max_cyclomatic, Some(0));
    assert_eq!(options.complexity.max_cognitive, Some(u16::MAX));
    assert_eq!(options.complexity.top, Some(0));
}

#[test]
fn runtime_coverage_params_reach_the_health_options() {
    let params = check_runtime_coverage::health_params(&parse(json!({
        "coverage": "./coverage/coverage-final.json",
        "root": "/my/project",
        "config": ".fallowrc.json",
        "allow_remote_extends": true,
        "production": true,
        "workspace": "apps/web",
        "min_invocations_hot": 500,
        "min_observation_volume": 10_000,
        "low_traffic_threshold": 0.005,
        "no_cache": true,
        "threads": 8,
        "max_crap": 42.5,
        "top": 10,
        "group_by": "owner",
    })));
    let options = health::health_options_from_params(&params, None, EnvSnapshot::none())
        .expect("health options");
    let analysis = &options.analysis;
    assert_eq!(analysis.root, Some(path("/my/project")));
    assert_eq!(analysis.config_path, Some(path(".fallowrc.json")));
    assert!(analysis.allow_remote_extends);
    assert_eq!(analysis.production_override, Some(true));
    assert_eq!(analysis.workspace, Some(vec!["apps/web".to_string()]));
    assert!(analysis.no_cache);
    assert_eq!(analysis.threads, Some(8));
    assert_eq!(analysis.gates.group_by, Some(GroupByMode::Owner));
    assert_eq!(options.max_crap, Some(42.5));
    assert_eq!(options.top, Some(10));
    let runtime = options.runtime_coverage.expect("runtime coverage");
    assert_eq!(runtime.path, Path::new("./coverage/coverage-final.json"));
    assert_eq!(runtime.min_invocations_hot, 500);
    assert_eq!(runtime.min_observation_volume, Some(10_000));
    assert_eq!(runtime.low_traffic_threshold, Some(0.005));
}

#[test]
fn audit_params_reach_the_options() {
    let options = audit(json!({
        "base": "develop",
        "css": false,
        "css_deep": false,
        "gate": "all",
        "worsened": "error",
        "fail_on_findings": true,
        "gate_test_files": false,
        "explain_skipped": true,
        "max_crap": 42.5,
        "coverage": "coverage/coverage-final.json",
        "coverage_root": "/ci/build",
        "runtime_coverage": ".fallow/runtime.json",
        "min_invocations_hot": 250,
        "include_entry_exports": true,
        "group_by": "section",
        "dead_code_baseline": "dead-code.json",
        "health_baseline": "health.json",
        "health_baseline_mode": "identity",
        "duplication_baseline": "duplication.json",
    }))
    .expect("audit options");
    let gates = &options.analysis.gates;
    assert_eq!(options.base.as_deref(), Some("develop"));
    assert_eq!(options.css, Some(false));
    assert_eq!(options.css_deep, Some(false));
    assert_eq!(options.gate, Some(AuditGate::All));
    assert_eq!(options.worsened, Some(AuditWorsened::Error));
    assert_eq!(options.fail_on_findings, Some(true));
    assert!(gates.fail_on_findings);
    assert_eq!(options.gate_test_files, Some(false));
    assert_eq!(options.max_crap, Some(42.5));
    assert_eq!(options.coverage, Some(path("coverage/coverage-final.json")));
    assert_eq!(options.coverage_root, Some(path("/ci/build")));
    assert_eq!(options.runtime_coverage, Some(path(".fallow/runtime.json")));
    assert_eq!(options.min_invocations_hot, 250);
    assert!(options.include_entry_exports);
    assert_eq!(gates.explain_skipped, SkippedFiles::Explain);
    assert_eq!(gates.group_by, Some(GroupByMode::Section));
    assert_eq!(gates.baselines.dead_code, Some(path("dead-code.json")));
    assert_eq!(gates.baselines.health, Some(path("health.json")));
    assert_eq!(gates.baselines.duplication, Some(path("duplication.json")));
}

#[test]
fn audit_refuses_an_unknown_gate() {
    let refusal = message(&audit(json!({ "gate": "strict" })).unwrap_err());
    assert!(refusal.contains("Invalid gate 'strict'"), "{refusal}");
    assert!(refusal.contains("new-only, all"), "{refusal}");
}

#[test]
fn audit_forwards_the_sub_analysis_selection() {
    use fallow_engine::programmatic::AnalysisKind;
    let skip = audit(json!({ "skip_analyses": ["dead-code", "duplication"] }))
        .expect("skip is valid")
        .analysis
        .gates;
    assert_eq!(
        skip.skip_analyses,
        [AnalysisKind::DeadCode, AnalysisKind::Duplication]
    );
    let only = audit(json!({ "only_analyses": ["health"] }))
        .expect("only is valid")
        .analysis
        .gates;
    assert_eq!(only.only_analyses, [AnalysisKind::Health]);
    let unset = audit(json!({})).expect("defaults are valid").analysis.gates;
    assert!(unset.only_analyses.is_empty() && unset.skip_analyses.is_empty());
}

#[test]
fn audit_refuses_an_invalid_sub_analysis_selection() {
    for only in [json!(["health"]), json!([])] {
        let both = audit(json!({ "only_analyses": only, "skip_analyses": ["duplication"] }))
            .expect_err("only_analyses and skip_analyses exclude each other");
        assert!(
            both.contains("only_analyses") && both.contains("skip_analyses"),
            "{both}"
        );
    }
    for (name, hint) in [
        ("helth", "health"),
        ("unused-export", "only_rules"),
        ("check", "Unknown analysis"),
    ] {
        let unknown =
            audit(json!({ "skip_analyses": [name] })).expect_err("the analysis is not valid");
        assert!(unknown.contains(hint), "{unknown}");
    }
}

#[test]
fn audit_refuses_a_baseline_of_an_analysis_that_does_not_run() {
    for (selection, names, baseline) in [
        ("skip_analyses", "dead-code", "dead_code_baseline"),
        ("only_analyses", "dead-code", "health_baseline"),
    ] {
        let error = audit(json!({ selection: [names], baseline: "b.json" }))
            .expect_err("the analysis reads no baseline");
        assert!(error.contains(baseline), "{error}");
    }
    for (selection, names, baseline) in [
        ("skip_analyses", "architecture", "dead_code_baseline"),
        ("only_analyses", "architecture", "dead_code_baseline"),
        ("only_analyses", "duplication", "duplication_baseline"),
    ] {
        audit(json!({ selection: [names], baseline: "b.json" }))
            .unwrap_or_else(|error| panic!("{selection}={names} reads {baseline}: {error}"));
    }
}

#[test]
fn security_params_reach_the_options() {
    let options = security::security_options_from_params(
        &parse(json!({
            "candidates": true,
            "surface": true,
            "root": "/repo",
            "config": "fallow.toml",
            "workspace": "apps/web",
            "changed_since": "origin/main",
            "gate": "newly-reachable",
            "files": ["src/app.tsx", "src/lib/secret.ts"],
            "no_cache": true,
            "threads": 4,
        })),
        None,
        EnvSnapshot::none(),
    )
    .expect("security options");
    assert!(options.flags.contains(SecurityFlags::CANDIDATES));
    assert!(options.flags.contains(SecurityFlags::SURFACE));
    assert!(matches!(
        options.gate,
        Some(SecurityGateMode::NewlyReachable)
    ));
    assert_eq!(
        options.file,
        [
            PathBuf::from("src/app.tsx"),
            PathBuf::from("src/lib/secret.ts")
        ]
    );
    let analysis = &options.analysis;
    assert_eq!(analysis.root, Some(path("/repo")));
    assert_eq!(analysis.config_path, Some(path("fallow.toml")));
    assert_eq!(analysis.workspace, Some(vec!["apps/web".to_string()]));
    assert_eq!(analysis.changed_since.as_deref(), Some("origin/main"));
    assert!(analysis.no_cache);
    assert_eq!(analysis.threads, Some(4));

    let changed = security::security_options_from_params(
        &parse(json!({ "changed_workspaces": "origin/main" })),
        None,
        EnvSnapshot::none(),
    )
    .expect("security options");
    assert_eq!(
        changed.analysis.changed_workspaces.as_deref(),
        Some("origin/main")
    );
    assert!(!changed.flags.contains(SecurityFlags::CANDIDATES));
    assert!(changed.gate.is_none());
}

/// `security` takes a ref only from its parameter. The inherited
/// `FALLOW_CHANGED_SINCE` must not narrow a security scan.
#[test]
fn security_takes_the_diff_but_no_ref_from_the_environment() {
    let options = security::security_options_from_params(
        &parse(json!({})),
        None,
        EnvSnapshot::from_pairs(
            &[
                ("FALLOW_DIFF_FILE", "pr.diff"),
                ("FALLOW_CHANGED_SINCE", "origin/main"),
            ],
            None,
        ),
    )
    .expect("security options");
    let analysis = &options.analysis;
    assert_eq!(analysis.ambient_diff_file, Some(path("pr.diff")));
    assert_eq!(analysis.changed_since, None);
    assert_eq!(analysis.ambient_changed_since, None);
}

#[test]
fn security_refuses_invalid_params() {
    for (params, expected) in [
        (
            json!({ "files": ["src/app.tsx", "  "] }),
            "Entries in files must not be empty",
        ),
        (json!({ "gate": "all" }), "Invalid gate 'all'"),
        (
            json!({ "gate": "newly-reachable" }),
            "requires changed_since",
        ),
        (
            json!({ "workspace": "apps/web", "changed_workspaces": "origin/main" }),
            "workspace and changed_workspaces are mutually exclusive",
        ),
    ] {
        let refusal =
            security::security_options_from_params(&parse(params), None, EnvSnapshot::none())
                .err()
                .expect("the params are not valid");
        let refusal = message(&refusal);
        assert!(refusal.contains(expected), "{refusal}");
    }
}

#[test]
fn suppression_params_reach_the_analysis() {
    let analysis = suppressions::analysis_from_params(
        &parse(json!({
            "root": "/project",
            "config": ".fallowrc.json",
            "allow_remote_extends": true,
            "production": true,
            "workspace": "@app/core",
            "changed_since": "main",
            "no_cache": true,
            "threads": 4,
        })),
        None,
    );
    assert_eq!(analysis.root, Some(path("/project")));
    assert_eq!(analysis.config_path, Some(path(".fallowrc.json")));
    assert!(analysis.allow_remote_extends);
    assert_eq!(analysis.production_override, Some(true));
    assert_eq!(analysis.workspace, Some(vec!["@app/core".to_string()]));
    assert_eq!(analysis.changed_since.as_deref(), Some("main"));
    assert!(analysis.no_cache);
    assert_eq!(analysis.threads, Some(4));

    let refusal = suppressions::validate_list_suppressions(&parse(json!({
        "files": ["src/a.ts", "  "]
    })))
    .unwrap_err();
    assert!(message(&refusal).contains("Entries in files must not be empty"));
}

#[test]
fn similar_code_params_reach_the_options() {
    let options = similar_code::similar_code_options_from_params(
        &parse(json!({
            "root": "/repo",
            "changed_since": "origin/main",
            "files": ["src/a.ts", "src/b.ts"],
            "threshold": 0.91,
            "min_lines": 5,
            "top": 20,
        })),
        None,
    )
    .expect("similar-code options");
    assert_eq!(options.analysis.root, Some(path("/repo")));
    assert_eq!(
        options.analysis.changed_since.as_deref(),
        Some("origin/main")
    );
    assert_eq!(
        options.files,
        [PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")]
    );
    assert_eq!(options.threshold, Some(0.91));
    assert_eq!(options.min_lines, Some(5));
    assert_eq!(options.top, Some(20));

    let refusal =
        similar_code::similar_code_options_from_params(&parse(json!({ "threshold": 1.1 })), None)
            .expect_err("the threshold is out of range");
    assert!(message(&refusal).contains("threshold"), "{refusal}");
}

#[test]
fn similar_code_inspect_needs_the_candidate_of_the_snapshot() {
    let snapshot = similar_code::parse_candidate_snapshot(&similar_code_snapshot_json("sc_abc123"))
        .expect("the snapshot is valid");
    let validate = |candidate_id: &str| {
        let params = parse(json!({ "candidate_id": candidate_id, "snapshot": {} }));
        similar_code::validate_inspect_similar_code(&params, &snapshot)
    };
    validate(" sc_abc123 ").expect("the candidate matches the snapshot");
    let params = parse(json!({ "candidate_id": "sc_abc123", "snapshot": {}, "root": "/repo" }));
    let analysis = similar_code::inspect_analysis_from_params(&params, None);
    assert_eq!(analysis.root, Some(path("/repo")));
    for (candidate_id, expected) in [
        ("  ", "candidate_id must not be empty"),
        ("sc_other", "must match candidate_id"),
    ] {
        let refusal = message(&validate(candidate_id).unwrap_err());
        assert!(refusal.contains(expected), "{refusal}");
    }
}

/// The wire `snapshot` parameter is an open JSON object, so a malformed
/// snapshot must still be refused by name instead of surfacing a serde parser
/// message the caller cannot dispatch on.
#[test]
fn inspect_similar_code_names_a_malformed_snapshot_refusal() {
    let mut snapshot = similar_code_snapshot_json("sc_abc123");
    snapshot["candidate"]["similarity"] = json!("high");
    let params: crate::params::InspectSimilarCodeParams = serde_json::from_value(json!({
        "candidate_id": "sc_abc123",
        "snapshot": snapshot,
    }))
    .expect("snapshot is an open object on the wire");

    let error = similar_code::parse_candidate_snapshot(&params.snapshot).unwrap_err();
    let body: Value = serde_json::from_str(&error).expect("refusal is JSON");

    assert_eq!(body["code"], "FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT");
    assert_eq!(body["exit_code"], 2);
    assert_eq!(body["context"], "similar_code.snapshot");
    assert!(
        body["help"]
            .as_str()
            .is_some_and(|help| help.contains("kind = find")
                && help.contains("fallow://schema/similar-code-snapshot")),
        "{body}"
    );
}

fn similar_code_snapshot_json(candidate_id: &str) -> Value {
    let location = |path: &str| {
        json!({
            "path": path,
            "name": "candidate",
            "start_line": 1,
            "start_column": 1,
            "end_line": 3,
            "end_column": 2,
            "source_sha256": "00".repeat(32),
        })
    };
    json!({
        "schema_version": 1,
        "generation": {
            "extraction_semantics_version": 1,
            "embedding_semantics_version": 1,
            "provider": {
                "provider": "official-local-companion",
                "companion_version": "3.18.0",
                "protocol_version": 2,
                "source_left_machine": false,
            },
            "model": {
                "model_id": "model",
                "revision": "revision",
                "artifact_sha256": "digest",
                "license": "Apache-2.0",
                "dimensions": 768,
            },
            "parameters": {
                "dtype": "f32",
                "pooling": "mean",
                "normalized": true,
                "batch_size": 1,
                "max_tokens": 1024,
                "parameter_sha256": "parameters",
            },
            "scope": { "active": false, "paths": [] },
            "threshold": 0.8,
            "min_lines": 3,
        },
        "candidate": {
            "candidate_id": candidate_id,
            "review_key": "review-key",
            "left": location("src/a.ts"),
            "right": location("src/b.ts"),
            "similarity": 0.9,
            "similarity_band": "high",
            "verification_status": "unverified",
            "enrichment": {
                "graph_relationship": "not-requested",
                "entry_point_reachability": "not-requested",
                "callers": "not-requested",
                "callees": "not-requested",
                "ownership": "not-requested",
                "churn": "not-requested",
                "tests": "not-requested",
                "deterministic_clone_coverage": "not-requested",
                "runtime": "not-requested",
            },
            "actions": [],
        },
        "completion": {
            "status": "complete",
            "phases": [],
            "limits": {
                "max_files": 1,
                "max_functions": 2,
                "max_source_bytes": 1,
                "max_function_bytes": 1,
                "max_batch_size": 1,
                "max_vector_bytes": 1,
                "max_comparisons": 1,
                "max_candidates": 1,
                "max_neighbors_per_function": 1,
                "timeout_ms": 1,
            },
            "skips": [],
            "cache": {
                "status": "disabled",
                "hits": 0,
                "misses": 0,
                "writes": 0,
                "invalid_entries": 0,
            },
            "provider_inference_ms": 0,
        },
        "diagnostics": [],
    })
}

#[test]
fn project_info_sections_reach_the_options() {
    let flags = |params: Value| {
        project_info::project_info_options_from_params(&parse(params), None, EnvSnapshot::none())
            .flags
    };
    let some = flags(json!({ "sections": ["entry_points", "files", "plugins"] }));
    assert!(some.contains(ProjectInfoFlags::ENTRY_POINTS));
    assert!(some.contains(ProjectInfoFlags::FILES));
    assert!(some.contains(ProjectInfoFlags::PLUGINS));
    assert!(!some.contains(ProjectInfoFlags::BOUNDARIES));
    assert!(!flags(json!({})).contains(ProjectInfoFlags::FILES));
}

#[test]
fn trace_targets_reach_the_options() {
    let export = trace::trace_export_options_from_params(
        &parse(json!({ "file": "src/utils.ts", "export_name": "used" })),
        None,
        EnvSnapshot::none(),
    )
    .expect("trace export options");
    assert_eq!(export.file, "src/utils.ts");
    assert_eq!(export.export_name, "used");
    let file = trace::trace_file_options_from_params(
        &parse(json!({ "file": "src/utils.ts" })),
        None,
        EnvSnapshot::none(),
    )
    .expect("trace file options");
    assert_eq!(file.file, "src/utils.ts");
    let closure = impact::analysis_from_params(
        &parse(json!({ "file": "src/utils.ts", "root": "/repo", "production": true })),
        None,
        EnvSnapshot::none(),
    );
    assert_eq!(closure.root, Some(path("/repo")));
    assert_eq!(closure.production_override, Some(true));
}

fn dependency_usage(params: Value) -> Result<Option<DependencyUsageQuery>, String> {
    let mut params = params;
    params["package_name"] = json!("react-redux");
    trace::trace_dependency_options_from_params(&parse(params), None, EnvSnapshot::none())
        .map(|options| options.usage)
}

#[test]
fn dependency_usage_params_reach_the_query() {
    assert_eq!(
        dependency_usage(json!({ "usage": false, "sites": false })).expect("options"),
        None
    );
    assert_eq!(
        dependency_usage(json!({ "usage": true })).expect("options"),
        Some(DependencyUsageQuery::default())
    );
    let query = dependency_usage(json!({
        "specifiers": ["useSelector", "connect"],
        "limit": 5,
        "cursor": "v1.00",
        "closure_depth": 2,
    }))
    .expect("options")
    .expect("usage query");
    assert_eq!(query.specifiers, ["useSelector", "connect"]);
    assert_eq!(query.closure_depth, Some(2));
    let sites = query.sites.expect("site page");
    assert_eq!(sites.limit, 5);
    assert_eq!(sites.cursor.as_deref(), Some("v1.00"));
}

#[test]
fn dependency_usage_refuses_values_out_of_range() {
    for params in [
        json!({ "limit": 0 }),
        json!({ "limit": 501 }),
        json!({ "closure_depth": 11 }),
    ] {
        let refusal = dependency_usage(params).expect_err("the value is out of range");
        assert!(!message(&refusal).is_empty(), "{refusal}");
    }
}

#[test]
fn trace_clone_params_reach_the_options() {
    let options = trace_clone(json!({
        "file": "src/original.ts",
        "line": 12,
        "mode": "loose",
        "min_tokens": 80,
        "min_lines": 7,
        "min_occurrences": 3,
        "threshold": 3.5,
        "skip_local": true,
        "cross_language": true,
    }))
    .expect("trace clone options");
    assert_eq!(
        options.target,
        TraceCloneTarget::Location {
            file: "src/original.ts".to_string(),
            line: 12
        }
    );
    let duplication = options.duplication;
    assert_eq!(duplication.mode, Some(DetectionMode::Loose));
    assert_eq!(duplication.min_tokens, Some(80));
    assert_eq!(duplication.min_lines, Some(7));
    assert_eq!(duplication.min_occurrences, Some(3));
    assert_eq!(duplication.threshold, Some(3.5));
    assert_eq!(duplication.skip_local, Some(true));
    assert_eq!(duplication.cross_language, Some(true));

    let by_fingerprint =
        trace_clone(json!({ "fingerprint": "dup:7f3a2c1e" })).expect("trace clone options");
    assert_eq!(
        by_fingerprint.target,
        TraceCloneTarget::Fingerprint("dup:7f3a2c1e".to_string())
    );
}

#[test]
fn trace_tools_refuse_a_missing_or_blank_target() {
    for (params, expected) in [
        (
            json!({ "file": "a.ts", "line": 12, "fingerprint": "dup:7f3a2c1e" }),
            "not both",
        ),
        (json!({}), "fingerprint"),
        (
            json!({ "file": "a.ts", "line": 0 }),
            "line must be greater than 0",
        ),
    ] {
        let refusal = message(&trace_clone(params).unwrap_err());
        assert!(refusal.contains(expected), "{refusal}");
    }

    let export = |params: Value| {
        trace::trace_export_options_from_params(&parse(params), None, EnvSnapshot::none())
            .unwrap_err()
    };
    for (refusal, expected) in [
        (
            export(json!({ "file": " ", "export_name": "used" })),
            "file must not be empty",
        ),
        (
            export(json!({ "file": "src/utils.ts", "export_name": "" })),
            "export_name must not be empty",
        ),
        (
            trace::trace_file_options_from_params(
                &parse(json!({ "file": "\t" })),
                None,
                EnvSnapshot::none(),
            )
            .unwrap_err(),
            "file must not be empty",
        ),
        (
            impact::validate_impact_closure(&parse(json!({ "file": "\t" }))).unwrap_err(),
            "file must not be empty",
        ),
        (
            trace::trace_dependency_options_from_params(
                &parse(json!({ "package_name": "" })),
                None,
                EnvSnapshot::none(),
            )
            .unwrap_err(),
            "package_name must not be empty",
        ),
    ] {
        assert_eq!(message(&refusal), expected);
    }
}

#[test]
fn validation_errors_use_the_structured_json_body() {
    for body in [
        trace_clone(json!({ "file": "a.ts", "line": 0 })).unwrap_err(),
        duplication(json!({ "mode": "nope" })).unwrap_err(),
        analyze(json!({ "only_rules": ["bogus"] })).unwrap_err(),
    ] {
        assert!(!message(&body).is_empty(), "{body}");
        let value: Value = serde_json::from_str(&body).expect("a refusal body is JSON");
        for key in value.as_object().expect("an object").keys() {
            assert!(
                matches!(
                    key.as_str(),
                    "error" | "message" | "exit_code" | "code" | "help" | "context"
                ),
                "unexpected key '{key}' in {body}"
            );
        }
    }
}

#[test]
fn an_option_value_that_cannot_work_is_refused() {
    for tolerance in ["zz-bogus", "-1", "NaN%"] {
        let refusal = analyze(json!({ "tolerance": tolerance })).unwrap_err();
        assert!(message(&refusal).contains("tolerance"), "{refusal}");
    }
    assert!(analyze(json!({ "tolerance": "2%" })).is_ok());
    let env = EnvSnapshot::none;
    for refusal in [
        health::health_options_from_params(&parse(json!({ "max_crap": -1.0 })), None, env())
            .map(|_| ())
            .unwrap_err(),
        audit::audit_options_from_params(&parse(json!({ "max_crap": -1.0 })), None, env())
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert!(message(&refusal).contains("max_crap"), "{refusal}");
    }
}
