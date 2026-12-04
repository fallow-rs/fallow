use crate::params::*;
use crate::tools::{
    ISSUE_TYPE_FLAGS, VALID_DUPES_MODES, build_analyze_args, build_audit_args,
    build_check_changed_args, build_check_runtime_coverage_args, build_explain_args,
    build_feature_flags_args, build_find_dupes_args, build_find_similar_code_args,
    build_fix_apply_args, build_fix_preview_args, build_get_blast_radius_args,
    build_get_cleanup_candidates_args, build_get_cloud_deployment_changes_args,
    build_get_cloud_review_packet_args, build_get_cloud_runtime_context_args,
    build_get_hot_paths_args, build_get_importance_args, build_get_token_blast_radius_args,
    build_guard_args, build_health_args, build_impact_all_args, build_impact_args,
    build_impact_closure_args, build_inspect_similar_code_args, build_list_boundaries_args,
    build_list_suppressions_args, build_project_info_args, build_security_candidates_args,
    build_trace_clone_args, build_trace_dependency_args, build_trace_export_args,
    build_trace_file_args, parse_candidate_snapshot,
};

/// Parse a validation error body into its `message` field. Arg builders emit
/// structured JSON (`{"error": true, "message": "...", "exit_code": 2}`) so the
/// handler can forward it verbatim to MCP clients; tests decode it here.
fn parse_validation_message(err: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(err)
        .unwrap_or_else(|e| panic!("validation error should be JSON, got `{err}`: {e}"));
    assert_eq!(
        v["error"].as_bool(),
        Some(true),
        "expected error=true in {err}"
    );
    assert_eq!(
        v["exit_code"].as_i64(),
        Some(2),
        "expected exit_code=2 in {err}"
    );
    v["message"]
        .as_str()
        .unwrap_or_else(|| panic!("expected string message in {err}"))
        .to_string()
}

fn check_runtime_coverage(coverage: &str) -> CheckRuntimeCoverageParams {
    CheckRuntimeCoverageParams {
        coverage: coverage.to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        min_invocations_hot: None,
        min_observation_volume: None,
        low_traffic_threshold: None,
        no_cache: None,
        threads: None,
        max_crap: None,
        top: None,
        group_by: None,
        max_output_bytes: None,
    }
}

fn check_changed(since: &str) -> CheckChangedParams {
    CheckChangedParams {
        root: None,
        since: since.to_string(),
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        baseline: None,
        no_baseline: None,
        save_baseline: None,
        fail_on_regression: None,
        tolerance: None,
        regression_baseline: None,
        save_regression_baseline: None,
        include_entry_exports: None,
        show_cascade: None,
        no_cache: None,
        threads: None,
    }
}

#[test]
fn explain_args_emit_json_quiet() {
    let args = build_explain_args(&ExplainParams {
        issue_type: "unused-export".to_string(),
    });
    assert_eq!(
        args,
        ["explain", "unused-export", "--format", "json", "--quiet"]
    );
}

#[test]
fn analyze_args_minimal_produces_base_args() {
    let args = build_analyze_args(&AnalyzeParams::default()).unwrap();
    assert_eq!(
        args,
        ["dead-code", "--format", "json", "--quiet", "--explain"]
    );
}

#[test]
fn shared_helpers_drop_empty_string_paths() {
    let args = build_analyze_args(&AnalyzeParams {
        root: Some(String::new()),
        config: Some(String::new()),
        allow_remote_extends: None,
        workspace: Some(String::new()),
        baseline: Some(String::new()),
        save_baseline: Some(String::new()),
        ..Default::default()
    })
    .unwrap();
    for forbidden in [
        "--root",
        "--config",
        "--workspace",
        "--baseline",
        "--save-baseline",
    ] {
        assert!(
            !args.iter().any(|a| a == forbidden),
            "expected empty-string {forbidden} to be dropped, got {args:?}"
        );
    }
}

#[test]
fn analyze_args_with_all_options() {
    let params = AnalyzeParams {
        root: Some("/my/project".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        no_package_baselines: Some(true),
        workspace: Some("@my/pkg".to_string()),
        issue_types: Some(vec![
            "unused-files".to_string(),
            "unused-exports".to_string(),
        ]),
        boundary_violations: None,
        baseline: Some("baseline.json".to_string()),
        no_baseline: None,
        save_baseline: Some("new-baseline.json".to_string()),
        fail_on_regression: Some(true),
        tolerance: Some("2%".to_string()),
        regression_baseline: Some("reg.json".to_string()),
        save_regression_baseline: Some("new-reg.json".to_string()),
        group_by: Some("owner".to_string()),
        file: None,
        finding_ids: None,
        include_entry_exports: None,
        show_cascade: None,
        no_cache: Some(true),
        threads: Some(4),
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
    };
    let args = build_analyze_args(&params).unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--root",
            "/my/project",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "4",
            "--production",
            "--workspace",
            "@my/pkg",
            "--no-package-baselines",
            "--unused-files",
            "--unused-exports",
            "--baseline",
            "baseline.json",
            "--save-baseline",
            "new-baseline.json",
            "--fail-on-regression",
            "--tolerance",
            "2%",
            "--regression-baseline",
            "reg.json",
            "--save-regression-baseline",
            "new-reg.json",
            "--group-by",
            "owner",
        ]
    );
}

#[test]
fn analyze_args_group_by_section() {
    let params = AnalyzeParams {
        group_by: Some("section".to_string()),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert!(
        args.windows(2).any(|w| w == ["--group-by", "section"]),
        "expected args to contain --group-by section, got {args:?}"
    );
}

#[test]
fn analyze_args_production_false_is_omitted() {
    let params = AnalyzeParams {
        production: Some(false),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert!(!args.contains(&"--production".to_string()));
}

#[test]
fn analyze_args_invalid_issue_type_returns_error() {
    let params = AnalyzeParams {
        issue_types: Some(vec!["nonexistent-type".to_string()]),
        ..Default::default()
    };
    let err = build_analyze_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("Unknown issue type 'nonexistent-type'"));
    assert!(msg.contains("unused-files"));
}

#[test]
fn analyze_args_all_issue_types_accepted() {
    let all_types: Vec<String> = ISSUE_TYPE_FLAGS
        .iter()
        .map(|&(name, _)| name.to_string())
        .collect();
    let params = AnalyzeParams {
        issue_types: Some(all_types),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    for &(_, flag) in ISSUE_TYPE_FLAGS.iter() {
        assert!(
            args.contains(&flag.to_string()),
            "missing flag {flag} in args"
        );
    }
}

#[test]
fn analyze_args_mixed_valid_and_invalid_issue_types_fails_on_first_invalid() {
    let params = AnalyzeParams {
        issue_types: Some(vec![
            "unused-files".to_string(),
            "bogus".to_string(),
            "unused-deps".to_string(),
        ]),
        ..Default::default()
    };
    let err = build_analyze_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("'bogus'"));
}

#[test]
fn analyze_args_empty_issue_types_vec_produces_no_flags() {
    let params = AnalyzeParams {
        issue_types: Some(vec![]),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert_eq!(
        args,
        ["dead-code", "--format", "json", "--quiet", "--explain"]
    );
}

#[test]
fn check_changed_args_includes_since_ref() {
    let args = build_check_changed_args(check_changed("main"));
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--changed-since",
            "main"
        ]
    );
}

#[test]
fn check_changed_args_with_all_options() {
    let params = CheckChangedParams {
        root: Some("/app".to_string()),
        since: "HEAD~5".to_string(),
        config: Some("custom.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("frontend".to_string()),
        baseline: Some("base.json".to_string()),
        no_baseline: None,
        save_baseline: Some("new.json".to_string()),
        fail_on_regression: Some(true),
        tolerance: Some("5".to_string()),
        regression_baseline: Some("reg.json".to_string()),
        save_regression_baseline: Some("new-reg.json".to_string()),
        include_entry_exports: None,
        show_cascade: None,
        no_cache: Some(true),
        threads: Some(2),
    };
    let args = build_check_changed_args(params);
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--changed-since",
            "HEAD~5",
            "--root",
            "/app",
            "--config",
            "custom.json",
            "--no-cache",
            "--threads",
            "2",
            "--production",
            "--workspace",
            "frontend",
            "--baseline",
            "base.json",
            "--save-baseline",
            "new.json",
            "--fail-on-regression",
            "--tolerance",
            "5",
            "--regression-baseline",
            "reg.json",
            "--save-regression-baseline",
            "new-reg.json",
        ]
    );
}

#[test]
fn check_changed_args_with_commit_sha() {
    let args = build_check_changed_args(check_changed("abc123def456"));
    assert!(args.contains(&"abc123def456".to_string()));
}

#[test]
fn security_candidates_args_minimal() {
    let args = build_security_candidates_args(&SecurityCandidatesParams::default()).unwrap();
    assert_eq!(args, ["security", "--format", "json", "--quiet"]);
}

#[test]
fn security_candidates_args_with_scope_and_performance_options() {
    let params = SecurityCandidatesParams {
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        workspace: Some("apps/web".to_string()),
        changed_since: Some("origin/main".to_string()),
        paths: None,
        changed_workspaces: None,
        surface: None,
        gate: None,
        no_cache: Some(true),
        threads: Some(4),
        max_output_bytes: None,
    };
    let args = build_security_candidates_args(&params).unwrap();
    assert_eq!(
        args,
        [
            "security",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "4",
            "--workspace",
            "apps/web",
            "--changed-since",
            "origin/main",
        ]
    );
}

#[test]
fn security_candidates_args_support_surface_inventory() {
    let params = SecurityCandidatesParams {
        surface: Some(true),
        ..Default::default()
    };
    let args = build_security_candidates_args(&params).unwrap();
    assert_eq!(
        args,
        ["security", "--format", "json", "--quiet", "--surface"]
    );
}

#[test]
fn security_candidates_args_support_paths() {
    let params = SecurityCandidatesParams {
        paths: Some(vec![
            "src/app.tsx".to_string(),
            "src/lib/secret.ts".to_string(),
        ]),
        ..Default::default()
    };
    let args = build_security_candidates_args(&params).unwrap();
    assert_eq!(
        args,
        [
            "security",
            "--format",
            "json",
            "--quiet",
            "--file",
            "src/app.tsx",
            "--file",
            "src/lib/secret.ts",
        ]
    );
}

#[test]
fn security_candidates_args_reject_blank_paths() {
    let params = SecurityCandidatesParams {
        paths: Some(vec!["src/app.tsx".to_string(), "  ".to_string()]),
        ..Default::default()
    };
    let err = build_security_candidates_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("paths entries must not be empty"));
}

#[test]
fn security_candidates_args_support_changed_workspaces() {
    let params = SecurityCandidatesParams {
        changed_workspaces: Some("origin/main".to_string()),
        ..Default::default()
    };
    let args = build_security_candidates_args(&params).unwrap();
    assert!(
        args.windows(2)
            .any(|w| w == ["--changed-workspaces", "origin/main"])
    );
}

#[test]
fn security_candidates_args_support_newly_reachable_gate() {
    let params = SecurityCandidatesParams {
        changed_since: Some("origin/main".to_string()),
        gate: Some("newly-reachable".to_string()),
        ..Default::default()
    };
    let args = build_security_candidates_args(&params).unwrap();
    assert!(
        args.windows(2).any(|w| w == ["--gate", "newly-reachable"]),
        "expected --gate newly-reachable, got {args:?}"
    );
}

#[test]
fn security_candidates_args_reject_invalid_gate() {
    let params = SecurityCandidatesParams {
        gate: Some("all".to_string()),
        ..Default::default()
    };
    let err = build_security_candidates_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("Invalid gate 'all'"));
}

#[test]
fn security_candidates_args_reject_newly_reachable_without_changed_since() {
    let params = SecurityCandidatesParams {
        gate: Some("newly-reachable".to_string()),
        ..Default::default()
    };
    let err = build_security_candidates_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("requires changed_since"));
}

#[test]
fn security_candidates_args_reject_workspace_with_changed_workspaces() {
    let params = SecurityCandidatesParams {
        workspace: Some("apps/web".to_string()),
        changed_workspaces: Some("origin/main".to_string()),
        ..Default::default()
    };
    let err = build_security_candidates_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("workspace and changed_workspaces are mutually exclusive"));
}

#[test]
fn security_candidates_args_do_not_expose_ci_or_write_surfaces() {
    let params = SecurityCandidatesParams {
        root: Some("/repo".to_string()),
        changed_since: Some("origin/main".to_string()),
        ..Default::default()
    };
    let args = build_security_candidates_args(&params).unwrap();
    for forbidden in [
        "--ci",
        "--fail-on-issues",
        "--sarif-file",
        "--summary",
        "--baseline",
        "--save-baseline",
        "--fail-on-regression",
        "--regression-baseline",
        "--save-regression-baseline",
        "--diff-file",
        "--diff-stdin",
    ] {
        assert!(
            !args.iter().any(|arg| arg == forbidden),
            "security_candidates must not emit {forbidden}, got {args:?}"
        );
    }
}

#[test]
fn find_similar_code_args_minimal() {
    let args = build_find_similar_code_args(&FindSimilarCodeParams::default()).unwrap();
    assert_eq!(args, ["similar-code", "--format", "json", "--quiet"]);
}

#[test]
fn find_similar_code_args_include_bounded_scope() {
    let params = FindSimilarCodeParams {
        root: Some("/repo".to_owned()),
        changed_since: Some("origin/main".to_owned()),
        paths: Some(vec!["src/a.ts".to_owned(), "src/b.ts".to_owned()]),
        threshold: Some(0.91),
        min_lines: Some(5),
        top: Some(20),
        ..Default::default()
    };
    let args = build_find_similar_code_args(&params).unwrap();
    assert_eq!(
        args,
        [
            "similar-code",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "--changed-since",
            "origin/main",
            "--file",
            "src/a.ts",
            "--file",
            "src/b.ts",
            "--threshold",
            "0.91",
            "--min-lines",
            "5",
            "--top",
            "20",
        ]
    );
}

#[test]
fn find_similar_code_rejects_invalid_threshold() {
    let params = FindSimilarCodeParams {
        threshold: Some(1.1),
        ..Default::default()
    };
    let error = build_find_similar_code_args(&params).unwrap_err();
    assert!(parse_validation_message(&error).contains("threshold"));
}

#[test]
fn inspect_similar_code_requires_and_forwards_candidate_id() {
    let params: InspectSimilarCodeParams = serde_json::from_value(serde_json::json!({
        "candidate_id": "sc_abc123",
        "root": "/repo",
        "snapshot": similar_code_snapshot_json("sc_abc123"),
    }))
    .unwrap();
    let snapshot = parse_candidate_snapshot(&params.snapshot).unwrap();
    let args = build_inspect_similar_code_args(&params, &snapshot).unwrap();
    assert_eq!(
        args,
        [
            "similar-code",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "inspect",
            "sc_abc123",
            "--candidate-snapshot-stdin",
        ]
    );
}

/// The wire `snapshot` parameter is an open JSON object, so a malformed
/// snapshot must still be refused by name instead of surfacing a serde parser
/// message the caller cannot dispatch on.
#[test]
fn inspect_similar_code_names_a_malformed_snapshot_refusal() {
    let mut snapshot = similar_code_snapshot_json("sc_abc123");
    snapshot["candidate"]["similarity"] = serde_json::json!("high");
    let params: InspectSimilarCodeParams = serde_json::from_value(serde_json::json!({
        "candidate_id": "sc_abc123",
        "snapshot": snapshot,
    }))
    .expect("snapshot is an open object on the wire");

    let error = parse_candidate_snapshot(&params.snapshot).unwrap_err();
    let body: serde_json::Value = serde_json::from_str(&error).expect("refusal is JSON");

    assert_eq!(body["code"], "FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT");
    assert_eq!(body["exit_code"], 2);
    assert_eq!(body["context"], "inspect_similar_code.snapshot");
    assert!(
        body["help"]
            .as_str()
            .is_some_and(|help| help.contains("fallow://schema/similar-code-snapshot")),
        "{body}"
    );
}

fn similar_code_snapshot_json(candidate_id: &str) -> serde_json::Value {
    let location = |path: &str| {
        serde_json::json!({
            "path": path,
            "name": "candidate",
            "start_line": 1,
            "start_column": 1,
            "end_line": 3,
            "end_column": 2,
            "source_sha256": "00".repeat(32),
        })
    };
    serde_json::json!({
        "schema_version": "1",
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
fn find_dupes_args_minimal() {
    let args = build_find_dupes_args(&FindDupesParams::default()).unwrap();
    assert_eq!(
        args,
        [
            "dupes",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--no-fragments"
        ]
    );
}

#[test]
fn find_dupes_args_with_all_options() {
    let params = FindDupesParams {
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        workspace: Some("@my/lib".to_string()),
        no_package_baselines: Some(true),
        mode: Some("semantic".to_string()),
        near: None,
        min_tokens: Some(100),
        min_lines: Some(10),
        threshold: Some(5.5),
        skip_local: Some(true),
        ignore_symlinks: Some(true),
        cross_language: Some(true),
        ignore_imports: Some(true),
        explain_skipped: Some(true),
        top: Some(5),
        baseline: Some("base.json".to_string()),
        no_baseline: None,
        save_baseline: Some("new.json".to_string()),
        no_cache: Some(true),
        threads: Some(8),
        changed_since: Some("main".to_string()),
        group_by: None,
        min_occurrences: None,
        include_fragments: Some(true),
    };
    let args = build_find_dupes_args(&params).unwrap();
    assert_eq!(
        args,
        [
            "dupes",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--root",
            "/repo",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "8",
            "--workspace",
            "@my/lib",
            "--no-package-baselines",
            "--mode",
            "semantic",
            "--min-tokens",
            "100",
            "--min-lines",
            "10",
            "--threshold",
            "5.5",
            "--skip-local",
            "--cross-language",
            "--ignore-symlinks",
            "--ignore-imports",
            "--explain-skipped",
            "--top",
            "5",
            "--baseline",
            "base.json",
            "--save-baseline",
            "new.json",
            "--changed-since",
            "main",
        ]
    );
}

#[test]
fn find_dupes_args_all_valid_modes_accepted() {
    for mode in VALID_DUPES_MODES {
        let params = FindDupesParams {
            mode: Some(mode.to_string()),
            ..Default::default()
        };
        let args = build_find_dupes_args(&params).unwrap();
        assert!(
            args.contains(&mode.to_string()),
            "mode '{mode}' should be in args"
        );
    }
}

#[test]
fn find_dupes_args_invalid_mode_returns_error() {
    let params = FindDupesParams {
        mode: Some("aggressive".to_string()),
        ..Default::default()
    };
    let err = build_find_dupes_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("Invalid mode 'aggressive'"));
    assert!(msg.contains("strict"));
    assert!(msg.contains("mild"));
    assert!(msg.contains("weak"));
    assert!(msg.contains("semantic"));
}

#[test]
fn find_dupes_args_skip_local_false_is_omitted() {
    let params = FindDupesParams {
        skip_local: Some(false),
        ..Default::default()
    };
    let args = build_find_dupes_args(&params).unwrap();
    assert!(!args.contains(&"--skip-local".to_string()));
}

#[test]
fn find_dupes_args_group_by_section() {
    let params = FindDupesParams {
        group_by: Some("section".to_string()),
        ..Default::default()
    };
    let args = build_find_dupes_args(&params).unwrap();
    assert!(
        args.windows(2).any(|w| w == ["--group-by", "section"]),
        "expected --group-by section, got {args:?}"
    );
}

#[test]
fn find_dupes_args_min_occurrences_forwards_flag() {
    let params = FindDupesParams {
        min_occurrences: Some(3),
        ..Default::default()
    };
    let args = build_find_dupes_args(&params).unwrap();
    assert!(
        args.windows(2).any(|w| w == ["--min-occurrences", "3"]),
        "expected --min-occurrences 3, got {args:?}"
    );
}

#[test]
fn find_dupes_args_min_occurrences_rejects_one() {
    let params = FindDupesParams {
        min_occurrences: Some(1),
        ..Default::default()
    };
    let err = build_find_dupes_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("min_occurrences must be at least 2"), "{msg}");
    assert!(msg.contains("(got 1)"), "{msg}");
}

#[test]
fn fix_preview_args_include_dry_run() {
    let args = build_fix_preview_args(&FixParams::default());
    assert_eq!(args, ["fix", "--dry-run", "--format", "json", "--quiet"]);
}

#[test]
fn fix_apply_args_include_yes_flag() {
    let args = build_fix_apply_args(&FixParams::default());
    assert!(args.contains(&"--yes".to_string()));
    assert!(!args.contains(&"--dry-run".to_string()));
    assert_eq!(args[0], "fix");
}

#[test]
fn fix_preview_args_with_all_options() {
    let params = FixParams {
        root: Some("/app".to_string()),
        config: Some("config.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("frontend".to_string()),
        no_create_config: Some(true),
        show_cascade: Some(true),
        no_cache: Some(true),
        threads: Some(4),
        max_output_bytes: None,
    };
    let args = build_fix_preview_args(&params);
    assert_eq!(
        args,
        [
            "fix",
            "--dry-run",
            "--format",
            "json",
            "--quiet",
            "--no-create-config",
            "--show-cascade",
            "--root",
            "/app",
            "--config",
            "config.json",
            "--no-cache",
            "--threads",
            "4",
            "--production",
            "--workspace",
            "frontend",
        ]
    );
}

#[test]
fn fix_apply_args_with_all_options() {
    let params = FixParams {
        root: Some("/app".to_string()),
        config: Some("config.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("frontend".to_string()),
        no_create_config: Some(true),
        show_cascade: Some(true),
        no_cache: Some(true),
        threads: Some(4),
        max_output_bytes: None,
    };
    let args = build_fix_apply_args(&params);
    assert_eq!(
        args,
        [
            "fix",
            "--yes",
            "--format",
            "json",
            "--quiet",
            "--no-create-config",
            "--show-cascade",
            "--root",
            "/app",
            "--config",
            "config.json",
            "--no-cache",
            "--threads",
            "4",
            "--production",
            "--workspace",
            "frontend",
        ]
    );
}

#[test]
fn fix_preview_args_no_create_config_in_isolation() {
    let params = FixParams {
        no_create_config: Some(true),
        ..FixParams::default()
    };
    let args = build_fix_preview_args(&params);
    assert_eq!(
        args,
        [
            "fix",
            "--dry-run",
            "--format",
            "json",
            "--quiet",
            "--no-create-config",
        ]
    );
}

#[test]
fn fix_apply_args_no_create_config_in_isolation() {
    let params = FixParams {
        no_create_config: Some(true),
        ..FixParams::default()
    };
    let args = build_fix_apply_args(&params);
    assert_eq!(
        args,
        [
            "fix",
            "--yes",
            "--format",
            "json",
            "--quiet",
            "--no-create-config",
        ]
    );
}

#[test]
fn fix_preview_args_no_create_config_false_omits_flag() {
    for value in [None, Some(false)] {
        let params = FixParams {
            no_create_config: value,
            ..FixParams::default()
        };
        let args = build_fix_preview_args(&params);
        assert!(
            !args.contains(&"--no-create-config".to_string()),
            "no_create_config={value:?} must NOT emit the flag, got {args:?}",
        );
    }
}

#[test]
fn project_info_args_minimal() {
    let args = build_project_info_args(&ProjectInfoParams::default());
    assert_eq!(args, ["list", "--format", "json", "--quiet"]);
}

#[test]
fn project_info_args_with_all_options() {
    let params = ProjectInfoParams {
        root: Some("/workspace".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        entry_points: Some(true),
        files: Some(true),
        plugins: Some(true),
        boundaries: Some(true),
        no_cache: Some(true),
        threads: Some(2),
    };
    let args = build_project_info_args(&params);
    assert_eq!(
        args,
        [
            "list",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/workspace",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "2",
            "--entry-points",
            "--files",
            "--plugins",
            "--boundaries",
        ]
    );
}

#[test]
fn trace_export_args_minimal() {
    let args = build_trace_export_args(&TraceExportParams {
        file: "src/utils.ts".to_string(),
        export_name: "usedFunction".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--trace",
            "src/utils.ts:usedFunction",
        ]
    );
}

#[test]
fn trace_file_args_with_scope() {
    let args = build_trace_file_args(&TraceFileParams {
        file: "src/utils.ts".to_string(),
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("packages/web".to_string()),
        no_cache: Some(true),
        threads: Some(3),
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "3",
            "--production",
            "--workspace",
            "packages/web",
            "--trace-file",
            "src/utils.ts",
        ]
    );
}

#[test]
fn impact_closure_args_with_scope() {
    let args = build_impact_closure_args(&ImpactClosureParams {
        path: "src/utils.ts".to_string(),
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("packages/web".to_string()),
        no_cache: Some(true),
        threads: Some(3),
        max_output_bytes: None,
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "3",
            "--production",
            "--workspace",
            "packages/web",
            "--impact-closure",
            "src/utils.ts",
        ]
    );
}

#[test]
fn trace_dependency_args_minimal() {
    let args = build_trace_dependency_args(&TraceDependencyParams {
        package_name: "react".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--trace-dependency",
            "react",
        ]
    );
}

#[test]
fn trace_dependency_args_without_usage_fields_keep_the_dead_code_trace() {
    let args = build_trace_dependency_args(&TraceDependencyParams {
        package_name: "react".to_string(),
        production: Some(true),
        workspace: Some("app".to_string()),
        usage: Some(false),
        sites: Some(false),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--production",
            "--workspace",
            "app",
            "--trace-dependency",
            "react",
        ]
    );
}

#[test]
fn trace_dependency_args_with_usage_fields_use_the_trace_command() {
    let args = build_trace_dependency_args(&TraceDependencyParams {
        package_name: "react-redux".to_string(),
        production: Some(true),
        workspace: Some("app".to_string()),
        specifiers: Some(vec!["useSelector".to_string(), "connect".to_string()]),
        limit: Some(5),
        cursor: Some("v1.00".to_string()),
        closure_depth: Some(2),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "trace",
            "--format",
            "json",
            "--quiet",
            "--production",
            "--workspace",
            "app",
            "--dependency",
            "react-redux",
            "--specifier",
            "useSelector",
            "--specifier",
            "connect",
            "--sites",
            "--limit",
            "5",
            "--cursor",
            "v1.00",
            "--callers",
            "--depth",
            "2",
        ]
    );
    let counts_only = build_trace_dependency_args(&TraceDependencyParams {
        package_name: "react-redux".to_string(),
        usage: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        counts_only,
        [
            "trace",
            "--format",
            "json",
            "--quiet",
            "--dependency",
            "react-redux"
        ]
    );
}

#[test]
fn trace_dependency_args_reject_usage_values_out_of_range() {
    for params in [
        TraceDependencyParams {
            package_name: "react-redux".to_string(),
            limit: Some(0),
            ..Default::default()
        },
        TraceDependencyParams {
            package_name: "react-redux".to_string(),
            limit: Some(501),
            ..Default::default()
        },
        TraceDependencyParams {
            package_name: "react-redux".to_string(),
            closure_depth: Some(11),
            ..Default::default()
        },
    ] {
        let err = build_trace_dependency_args(&params).unwrap_err();
        assert!(err.contains("\"exit_code\":2"), "{err}");
    }
}

#[test]
fn trace_clone_args_with_all_options() {
    let args = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(12),
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        workspace: Some("packages/ui".to_string()),
        mode: Some("semantic".to_string()),
        near: None,
        min_tokens: Some(80),
        min_lines: Some(7),
        threshold: Some(3.5),
        skip_local: Some(true),
        ignore_symlinks: Some(true),
        cross_language: Some(true),
        ignore_imports: Some(true),
        no_cache: Some(true),
        threads: Some(6),
        min_occurrences: None,
    })
    .unwrap();
    assert_eq!(
        args,
        [
            "dupes",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "6",
            "--workspace",
            "packages/ui",
            "--mode",
            "semantic",
            "--min-tokens",
            "80",
            "--min-lines",
            "7",
            "--threshold",
            "3.5",
            "--skip-local",
            "--cross-language",
            "--ignore-symlinks",
            "--ignore-imports",
            "--trace",
            "src/original.ts:12",
        ]
    );
}

#[test]
fn trace_clone_args_by_fingerprint() {
    let args = build_trace_clone_args(&TraceCloneParams {
        fingerprint: Some("dup:7f3a2c1e".to_string()),
        ..Default::default()
    })
    .expect("fingerprint-only is a valid addressing form");
    assert_eq!(
        args,
        vec![
            "dupes".to_string(),
            "--format".to_string(),
            "json".to_string(),
            "--quiet".to_string(),
            "--trace".to_string(),
            "dup:7f3a2c1e".to_string(),
        ]
    );
}

#[test]
fn trace_clone_args_ignore_symlinks_emits_both_directions() {
    let args = |ignore_symlinks| {
        build_trace_clone_args(&TraceCloneParams {
            fingerprint: Some("dup:7f3a2c1e".to_string()),
            ignore_symlinks,
            ..Default::default()
        })
        .expect("fingerprint-only is a valid addressing form")
    };
    let on = args(Some(true));
    assert!(on.contains(&"--ignore-symlinks".to_string()));
    assert!(!on.contains(&"--no-ignore-symlinks".to_string()));
    let off = args(Some(false));
    assert!(off.contains(&"--no-ignore-symlinks".to_string()));
    assert!(!off.contains(&"--ignore-symlinks".to_string()));
    let unset = args(None);
    assert!(!unset.iter().any(|arg| arg.contains("ignore-symlinks")));
}

#[test]
fn trace_clone_args_ignore_imports_false_emits_opt_out() {
    let args = build_trace_clone_args(&TraceCloneParams {
        fingerprint: Some("dup:7f3a2c1e".to_string()),
        ignore_imports: Some(false),
        ..Default::default()
    })
    .expect("fingerprint-only is a valid addressing form");
    assert!(args.contains(&"--no-ignore-imports".to_string()));
    assert!(!args.contains(&"--ignore-imports".to_string()));
}

#[test]
fn trace_clone_args_ignore_imports_none_emits_neither() {
    let args = build_trace_clone_args(&TraceCloneParams {
        fingerprint: Some("dup:7f3a2c1e".to_string()),
        ignore_imports: None,
        ..Default::default()
    })
    .expect("fingerprint-only is a valid addressing form");
    assert!(!args.contains(&"--ignore-imports".to_string()));
    assert!(!args.contains(&"--no-ignore-imports".to_string()));
}

#[test]
fn trace_clone_args_both_addressing_forms_is_error() {
    let err = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        line: Some(12),
        fingerprint: Some("dup:7f3a2c1e".to_string()),
        ..Default::default()
    })
    .expect_err("file+line and fingerprint together must be rejected");
    assert!(err.contains("not both"), "unexpected error: {err}");
}

#[test]
fn trace_clone_args_no_addressing_form_is_error() {
    let err = build_trace_clone_args(&TraceCloneParams::default())
        .expect_err("neither file+line nor fingerprint must be rejected");
    assert!(err.contains("fingerprint"), "unexpected error: {err}");
}

#[test]
fn trace_clone_args_invalid_mode_returns_error() {
    let err = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(2),
        root: None,
        config: None,
        allow_remote_extends: None,
        workspace: None,
        mode: Some("bogus".to_string()),
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: None,
    })
    .unwrap_err();
    assert!(parse_validation_message(&err).contains("Invalid mode 'bogus'"));
}

#[test]
fn trace_args_reject_blank_required_values() {
    let export_err = build_trace_export_args(&TraceExportParams {
        file: " ".to_string(),
        export_name: "usedFunction".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&export_err),
        "file must not be empty"
    );

    let export_name_err = build_trace_export_args(&TraceExportParams {
        file: "src/utils.ts".to_string(),
        export_name: String::new(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&export_name_err),
        "export_name must not be empty"
    );

    let file_err = build_trace_file_args(&TraceFileParams {
        file: "\t".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&file_err),
        "file must not be empty"
    );

    let impact_closure_err = build_impact_closure_args(&ImpactClosureParams {
        path: "\t".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        max_output_bytes: None,
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&impact_closure_err),
        "path must not be empty"
    );

    let dependency_err = build_trace_dependency_args(&TraceDependencyParams {
        package_name: String::new(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        ..Default::default()
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&dependency_err),
        "package_name must not be empty"
    );
}

#[test]
fn trace_clone_args_reject_zero_line() {
    let err = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(0),
        root: None,
        config: None,
        allow_remote_extends: None,
        workspace: None,
        mode: None,
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: None,
    })
    .unwrap_err();
    assert_eq!(
        parse_validation_message(&err),
        "line must be greater than 0"
    );
}

#[test]
fn trace_clone_args_min_occurrences_forwards_flag() {
    let args = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(42),
        root: None,
        config: None,
        allow_remote_extends: None,
        workspace: None,
        mode: None,
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: Some(3),
    })
    .unwrap();
    assert!(
        args.windows(2).any(|w| w == ["--min-occurrences", "3"]),
        "expected --min-occurrences 3, got {args:?}"
    );
}

#[test]
fn trace_clone_args_min_occurrences_rejects_one() {
    let err = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(42),
        root: None,
        config: None,
        allow_remote_extends: None,
        workspace: None,
        mode: None,
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: Some(1),
    })
    .unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("min_occurrences must be at least 2"), "{msg}");
}

#[test]
fn validation_errors_use_structured_json_body() {
    let errors = [
        build_trace_clone_args(&TraceCloneParams {
            file: Some("src/original.ts".to_string()),
            fingerprint: None,
            line: Some(0),
            root: None,
            config: None,
            allow_remote_extends: None,
            workspace: None,
            mode: None,
            near: None,
            min_tokens: None,
            min_lines: None,
            threshold: None,
            skip_local: None,
            ignore_symlinks: None,
            cross_language: None,
            ignore_imports: None,
            no_cache: None,
            threads: None,
            min_occurrences: None,
        })
        .unwrap_err(),
        build_trace_export_args(&TraceExportParams {
            file: String::new(),
            export_name: "foo".to_string(),
            root: None,
            config: None,
            allow_remote_extends: None,
            production: None,
            workspace: None,
            no_cache: None,
            threads: None,
        })
        .unwrap_err(),
        build_find_dupes_args(&FindDupesParams {
            mode: Some("nope".to_string()),
            ..Default::default()
        })
        .unwrap_err(),
        build_analyze_args(&AnalyzeParams {
            issue_types: Some(vec!["bogus".to_string()]),
            ..Default::default()
        })
        .unwrap_err(),
    ];

    for body in &errors {
        let v: serde_json::Value = serde_json::from_str(body)
            .unwrap_or_else(|e| panic!("body should be valid JSON: `{body}` ({e})"));
        let keys: Vec<&str> = v
            .as_object()
            .expect("refusal body is an object")
            .keys()
            .map(String::as_str)
            .collect();
        for key in &keys {
            assert!(
                matches!(
                    *key,
                    "error" | "message" | "exit_code" | "code" | "help" | "context"
                ),
                "unexpected key '{key}' in {body}; a refusal carries the three required fields \
                 plus at most the three typed ones"
            );
        }
        assert_eq!(
            v["error"],
            serde_json::Value::Bool(true),
            "error=true in {body}"
        );
        assert_eq!(
            v["exit_code"],
            serde_json::Value::from(2),
            "exit_code=2 in {body}"
        );
        assert!(v["message"].is_string(), "message is a string in {body}");
        assert!(
            !v["message"].as_str().unwrap().is_empty(),
            "message is non-empty in {body}",
        );
    }
}

#[test]
fn health_args_minimal() {
    let args = build_health_args(&HealthParams::default());
    assert_eq!(args, ["health", "--format", "json", "--quiet", "--explain"]);
}

#[test]
fn type_aware_options_reach_analyze_health_and_audit() {
    let analyze = build_analyze_args(&AnalyzeParams {
        type_aware: Some(true),
        type_aware_projects: Some(vec!["tsconfig.app.json".to_string()]),
        type_aware_require: Some(TypeAwareRequireParam::Complete),
        ..Default::default()
    })
    .expect("type-aware analyze params are valid");
    assert!(analyze.contains(&"--type-aware".to_string()));
    assert!(
        analyze
            .windows(2)
            .any(|args| args == ["--type-aware-project", "tsconfig.app.json"])
    );
    assert!(
        analyze
            .windows(2)
            .any(|args| args == ["--type-aware-require", "complete"])
    );

    let health = build_health_args(&HealthParams {
        type_aware: Some(true),
        type_coupling: Some(true),
        ..Default::default()
    });
    assert!(health.contains(&"--type-aware".to_string()));
    assert!(health.contains(&"--type-coupling".to_string()));

    let shallow = build_health_args(&HealthParams {
        shallow_directories: Some(true),
        ..Default::default()
    });
    assert!(shallow.contains(&"--shallow-directories".to_string()));

    let audit = build_audit_args(&AuditParams {
        type_aware: Some(true),
        type_aware_require: Some(TypeAwareRequireParam::BestEffort),
        ..Default::default()
    })
    .expect("type-aware audit params are valid");
    assert!(audit.contains(&"--type-aware".to_string()));
    assert!(
        audit
            .windows(2)
            .any(|args| args == ["--type-aware-require", "best-effort"])
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_args_with_all_options() {
    let params = HealthParams {
        root: Some("/src".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        max_cyclomatic: Some(25),
        max_cognitive: Some(15),
        max_crap: Some(42.0),
        max_file_lines: None,
        top: Some(20),
        sort: Some("cognitive".to_string()),
        changed_since: Some("develop".to_string()),
        complexity: Some(true),
        complexity_breakdown: Some(true),
        css: None,
        file_scores: Some(true),
        hotspots: Some(true),
        targets: None,
        coverage_gaps: Some(true),
        score: None,
        min_score: None,
        since: Some("6m".to_string()),
        min_commits: Some(5),
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
        type_coupling: None,
        shallow_directories: None,
        churn_file: None,
        workspace: Some("packages/ui".to_string()),
        production: Some(true),
        save_snapshot: None,
        baseline: Some("base.json".to_string()),
        no_baseline: None,
        save_baseline: Some("new.json".to_string()),
        baseline_mode: Some(crate::params::BaselineModeParam::Identity),
        no_cache: Some(true),
        threads: Some(4),
        trend: None,
        effort: Some("high".to_string()),
        summary: Some(true),
        coverage: Some("coverage/coverage-final.json".to_string()),
        coverage_root: Some("/ci/build".to_string()),
        runtime_coverage: Some("./coverage".to_string()),
        min_invocations_hot: Some(250),
        min_observation_volume: Some(7500),
        low_traffic_threshold: Some(0.002),
        min_severity: None,
        ownership: None,
        ownership_email_mode: None,
        group_by: None,
        group: None,
        trend_from: None,
    };
    let args = build_health_args(&params);
    assert_eq!(
        args,
        [
            "health",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--root",
            "/src",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "4",
            "--production",
            "--workspace",
            "packages/ui",
            "--max-cyclomatic",
            "25",
            "--max-cognitive",
            "15",
            "--max-crap",
            "42",
            "--top",
            "20",
            "--sort",
            "cognitive",
            "--changed-since",
            "develop",
            "--complexity",
            "--complexity-breakdown",
            "--file-scores",
            "--hotspots",
            "--coverage-gaps",
            "--since",
            "6m",
            "--min-commits",
            "5",
            "--baseline",
            "base.json",
            "--save-baseline",
            "new.json",
            "--baseline-mode",
            "identity",
            "--effort",
            "high",
            "--summary",
            "--coverage",
            "coverage/coverage-final.json",
            "--coverage-root",
            "/ci/build",
            "--runtime-coverage",
            "./coverage",
            "--min-invocations-hot",
            "250",
            "--min-observation-volume",
            "7500",
            "--low-traffic-threshold",
            "0.002",
        ]
    );
}

#[test]
fn health_args_partial_options() {
    let params = HealthParams {
        max_cyclomatic: Some(10),
        sort: Some("cyclomatic".to_string()),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert_eq!(
        args,
        [
            "health",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--max-cyclomatic",
            "10",
            "--sort",
            "cyclomatic",
        ]
    );
}

#[test]
fn health_args_group_by_section() {
    let params = HealthParams {
        group_by: Some("section".to_string()),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(
        args.windows(2).any(|w| w == ["--group-by", "section"]),
        "expected --group-by section, got {args:?}"
    );
}

#[test]
fn health_args_group_selector_and_trend_from() {
    let params = HealthParams {
        group_by: Some("owner".to_string()),
        group: Some("@team/a,!@team/b".to_string()),
        trend_from: Some("/tmp/baseline.json".to_string()),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(
        args.windows(2)
            .any(|w| w == ["--group", "@team/a,!@team/b"]),
        "expected --group, got {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--trend-from", "/tmp/baseline.json"]),
        "expected --trend-from, got {args:?}"
    );
}

#[test]
fn health_args_max_crap_alone() {
    let params = HealthParams {
        max_crap: Some(25.5),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(
        args.windows(2).any(|w| w == ["--max-crap", "25.5"]),
        "expected --max-crap 25.5, got {args:?}"
    );
}

#[test]
fn health_args_max_crap_integer_value() {
    let params = HealthParams {
        max_crap: Some(30.0),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(
        args.windows(2).any(|w| w == ["--max-crap", "30"]),
        "expected --max-crap 30 (no trailing zero), got {args:?}"
    );
}

#[test]
fn impact_args_minimal() {
    let args = build_impact_args(&ImpactParams::default());
    assert_eq!(args, ["impact", "--format", "json", "--quiet"]);
}

#[test]
fn impact_args_with_root() {
    let args = build_impact_args(&ImpactParams {
        root: Some("/some/project".to_string()),
        max_output_bytes: None,
    });
    assert_eq!(
        args,
        [
            "impact",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/some/project"
        ]
    );
}

#[test]
fn impact_args_empty_root_dropped() {
    let args = build_impact_args(&ImpactParams {
        root: Some(String::new()),
        max_output_bytes: None,
    });
    assert_eq!(args, ["impact", "--format", "json", "--quiet"]);
}

#[test]
fn guard_args_emit_json_quiet_and_files() {
    let args = build_guard_args(&GuardParams {
        files: vec!["src/domain/user.ts".to_string(), "src/new.ts".to_string()],
        root: None,
        allow_remote_extends: None,
        max_output_bytes: None,
    })
    .expect("plain file entries are valid");
    assert_eq!(
        args,
        [
            "guard",
            "--format",
            "json",
            "--quiet",
            "src/domain/user.ts",
            "src/new.ts"
        ]
    );
}

#[test]
fn guard_args_with_root() {
    let args = build_guard_args(&GuardParams {
        files: vec!["src/domain/user.ts".to_string()],
        root: Some("/repo".to_string()),
        allow_remote_extends: None,
        max_output_bytes: None,
    })
    .expect("plain file entries are valid");
    assert_eq!(
        args,
        [
            "guard",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/repo",
            "src/domain/user.ts"
        ]
    );
}

#[test]
fn impact_all_args_minimal() {
    let args = build_impact_all_args(&ImpactAllParams::default());
    assert_eq!(args, ["impact", "--all", "--format", "json", "--quiet"]);
}

#[test]
fn impact_all_args_with_sort_and_limit() {
    let args = build_impact_all_args(&ImpactAllParams {
        sort: Some("resolved".to_string()),
        limit: Some(5),
        max_output_bytes: None,
    });
    assert_eq!(
        args,
        [
            "impact", "--all", "--format", "json", "--quiet", "--sort", "resolved", "--limit", "5"
        ]
    );
}

#[test]
fn impact_all_args_empty_sort_dropped() {
    let args = build_impact_all_args(&ImpactAllParams {
        sort: Some(String::new()),
        limit: None,
        max_output_bytes: None,
    });
    assert_eq!(args, ["impact", "--all", "--format", "json", "--quiet"]);
}

#[test]
fn check_runtime_coverage_minimal_emits_coverage_flag() {
    let args = build_check_runtime_coverage_args(&check_runtime_coverage("./coverage"));
    assert_eq!(
        args,
        [
            "health",
            "--format",
            "json",
            "--quiet",
            "--explain",
            "--runtime-coverage",
            "./coverage",
        ]
    );
}

#[test]
fn check_runtime_coverage_all_tuning_flags_emit() {
    let params = CheckRuntimeCoverageParams {
        coverage: "./coverage/coverage-final.json".to_string(),
        root: Some("/my/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("apps/web".to_string()),
        min_invocations_hot: Some(500),
        min_observation_volume: Some(10_000),
        low_traffic_threshold: Some(0.005),
        no_cache: Some(true),
        threads: Some(8),
        max_crap: Some(42.5),
        top: Some(10),
        group_by: Some("owner".to_string()),
        max_output_bytes: None,
    };
    let args = build_check_runtime_coverage_args(&params);
    assert!(args.contains(&"--root".to_string()));
    assert!(args.contains(&"/my/project".to_string()));
    assert!(args.contains(&"--config".to_string()));
    assert!(args.contains(&".fallowrc.json".to_string()));
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--workspace".to_string()));
    assert!(args.contains(&"apps/web".to_string()));
    assert!(args.contains(&"--min-invocations-hot".to_string()));
    assert!(args.contains(&"500".to_string()));
    assert!(args.contains(&"--min-observation-volume".to_string()));
    assert!(args.contains(&"10000".to_string()));
    assert!(args.contains(&"--low-traffic-threshold".to_string()));
    assert!(args.contains(&"0.005".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--threads".to_string()));
    assert!(args.contains(&"8".to_string()));
    assert!(
        args.windows(2).any(|w| w == ["--max-crap", "42.5"]),
        "expected --max-crap 42.5, got {args:?}"
    );
    assert!(
        args.windows(2).any(|w| w == ["--top", "10"]),
        "expected --top 10, got {args:?}"
    );
    assert!(
        args.windows(2).any(|w| w == ["--group-by", "owner"]),
        "expected --group-by owner, got {args:?}"
    );
}

#[test]
fn check_runtime_coverage_includes_explain() {
    let args = build_check_runtime_coverage_args(&check_runtime_coverage("./coverage"));
    assert!(
        args.contains(&"--explain".to_string()),
        "check_runtime_coverage should include --explain"
    );
}

#[test]
fn runtime_context_split_tools_share_runtime_coverage_pipeline() {
    let params = check_runtime_coverage("./coverage");
    let expected = build_check_runtime_coverage_args(&params);
    assert_eq!(build_get_hot_paths_args(&params), expected);
    assert_eq!(build_get_blast_radius_args(&params), expected);
    assert_eq!(build_get_importance_args(&params), expected);
    assert_eq!(build_get_cleanup_candidates_args(&params), expected);
}

fn cloud_runtime_context(repo: &str) -> CloudRuntimeContextParams {
    CloudRuntimeContextParams {
        repo: repo.to_string(),
        ..CloudRuntimeContextParams::default()
    }
}

/// The key is never a builder input: the CLI resolves it, so a key that
/// `fallow cloud login` stored works the same as `FALLOW_API_KEY`.
#[test]
fn get_cloud_runtime_context_builds_args_without_a_key_check() {
    let args = build_get_cloud_runtime_context_args(&cloud_runtime_context("acme/web"))
        .expect("the builder does not read the key");
    assert!(!args.iter().any(|arg| arg.contains("api-key")));
}

#[test]
fn get_cloud_runtime_context_minimal_emits_the_cloud_pull() {
    let args = build_get_cloud_runtime_context_args(&cloud_runtime_context("acme/web"))
        .expect("a repo plus a key is enough");
    assert_eq!(args[0], "coverage");
    assert_eq!(args[1], "analyze");
    assert!(args.contains(&"--cloud".to_string()));
    assert!(args.windows(2).any(|pair| pair == ["--repo", "acme/web"]));
    assert!(!args.contains(&"--coverage-period".to_string()));
    assert!(!args.contains(&"--project-id".to_string()));
    assert!(!args.contains(&"--environment".to_string()));
    assert!(!args.contains(&"--commit-sha".to_string()));
    assert!(
        !args.contains(&"--runtime-coverage".to_string()),
        "the cloud pull must never select a local artifact too: {args:?}"
    );
}

#[test]
fn get_cloud_runtime_context_forwards_every_selector() {
    let params = CloudRuntimeContextParams {
        repo: "  acme/web  ".to_string(),
        project_id: Some("apps/dashboard".to_string()),
        period_days: Some(7),
        environment: Some("production".to_string()),
        commit_sha: Some("abc123".to_string()),
        root: Some("/my/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        min_invocations_hot: Some(500),
        top: Some(10),
        no_cache: Some(true),
        threads: Some(8),
        max_output_bytes: None,
    };
    let args = build_get_cloud_runtime_context_args(&params).expect("selectors are valid");
    assert!(
        args.windows(2).any(|pair| pair == ["--repo", "acme/web"]),
        "a padded repo must reach the cloud trimmed: {args:?}"
    );
    for pair in [
        ["--project-id", "apps/dashboard"],
        ["--coverage-period", "7"],
        ["--environment", "production"],
        ["--commit-sha", "abc123"],
        ["--min-invocations-hot", "500"],
        ["--top", "10"],
        ["--root", "/my/project"],
        ["--config", ".fallowrc.json"],
        ["--threads", "8"],
    ] {
        assert!(
            args.windows(2).any(|window| window == pair),
            "expected {pair:?} in {args:?}"
        );
    }
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
}

/// A dot-only repo becomes a `.` or `..` URL path segment, so every cloud
/// tool refuses it before the CLI runs, with the CLI's rule.
#[test]
fn cloud_tools_reject_a_dot_only_repo() {
    for repo in [".", "..", " ... "] {
        let refusals = [
            build_get_cloud_runtime_context_args(&cloud_runtime_context(repo))
                .expect_err("runtime context must refuse"),
            build_get_cloud_review_packet_args(&CloudReviewPacketParams {
                repo: repo.to_string(),
                ..CloudReviewPacketParams::default()
            })
            .expect_err("review packet must refuse"),
            build_get_cloud_deployment_changes_args(&CloudDeploymentChangesParams {
                repo: repo.to_string(),
                ..CloudDeploymentChangesParams::default()
            })
            .expect_err("deployment changes must refuse"),
        ];
        for refusal in refusals {
            assert_eq!(
                parse_typed_validation_code(&refusal).as_deref(),
                Some("cloud_repo_invalid"),
                "{repo:?}: {refusal}"
            );
        }
    }
    build_get_cloud_runtime_context_args(&cloud_runtime_context("acme/.github"))
        .expect("dots inside a repository name stay valid");
}

#[test]
fn get_cloud_runtime_context_rejects_an_empty_repo_and_an_unservable_window() {
    let empty = build_get_cloud_runtime_context_args(&cloud_runtime_context("   "))
        .expect_err("an empty repo must refuse");
    assert_eq!(
        parse_typed_validation_code(&empty).as_deref(),
        Some("cloud_repo_missing")
    );

    let mut params = cloud_runtime_context("acme/web");
    params.period_days = Some(91);
    let too_wide = build_get_cloud_runtime_context_args(&params)
        .expect_err("a window the cloud does not serve must refuse");
    assert_eq!(
        parse_typed_validation_code(&too_wide).as_deref(),
        Some("cloud_period_out_of_range")
    );

    params.period_days = Some(0);
    let zero =
        build_get_cloud_runtime_context_args(&params).expect_err("a zero-day window must refuse");
    assert_eq!(
        parse_typed_validation_code(&zero).as_deref(),
        Some("cloud_period_out_of_range")
    );
}

/// The `code` field of a typed refusal body, for tests that care which
/// refusal fired rather than what its prose says.
fn parse_typed_validation_code(err: &str) -> Option<String> {
    let body: serde_json::Value = serde_json::from_str(err).ok()?;
    body["code"].as_str().map(str::to_string)
}

#[test]
fn get_token_blast_radius_emits_css_health_json() {
    let args = build_get_token_blast_radius_args(&GetTokenBlastRadiusParams::default());
    assert_eq!(
        args,
        vec![
            "health".to_string(),
            "--css".to_string(),
            "--format".to_string(),
            "json".to_string(),
        ],
        "get_token_blast_radius must force `health --css --format json`"
    );
}

#[test]
fn get_token_blast_radius_threads_root_and_config() {
    let params = GetTokenBlastRadiusParams {
        root: Some("/repo".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        no_cache: Some(true),
        threads: Some(4),
        max_output_bytes: None,
    };
    let args = build_get_token_blast_radius_args(&params);
    assert!(args.starts_with(&[
        "health".to_string(),
        "--css".to_string(),
        "--format".to_string(),
        "json".to_string(),
    ]));
    assert!(args.contains(&"--root".to_string()));
    assert!(args.contains(&"/repo".to_string()));
    assert!(args.contains(&"--config".to_string()));
    assert!(args.contains(&"fallow.toml".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--threads".to_string()));
    assert!(args.contains(&"4".to_string()));
}

#[test]
fn tools_with_explain_include_flag() {
    let analyze = build_analyze_args(&AnalyzeParams::default()).unwrap();
    assert!(
        analyze.contains(&"--explain".to_string()),
        "analyze should include --explain"
    );

    let changed = build_check_changed_args(check_changed("main"));
    assert!(
        changed.contains(&"--explain".to_string()),
        "check_changed should include --explain"
    );

    let dupes = build_find_dupes_args(&FindDupesParams::default()).unwrap();
    assert!(
        dupes.contains(&"--explain".to_string()),
        "find_dupes should include --explain"
    );

    let health = build_health_args(&HealthParams::default());
    assert!(
        health.contains(&"--explain".to_string()),
        "health should include --explain"
    );

    let feature_flags = build_feature_flags_args(&FeatureFlagsParams::default());
    assert!(
        feature_flags.contains(&"--explain".to_string()),
        "feature_flags should include --explain"
    );
}

#[test]
fn fix_tools_do_not_include_explain() {
    let preview = build_fix_preview_args(&FixParams::default());
    assert!(
        !preview.contains(&"--explain".to_string()),
        "fix_preview should not include --explain"
    );

    let apply = build_fix_apply_args(&FixParams::default());
    assert!(
        !apply.contains(&"--explain".to_string()),
        "fix_apply should not include --explain"
    );
}

#[test]
fn project_info_does_not_include_explain() {
    let args = build_project_info_args(&ProjectInfoParams::default());
    assert!(
        !args.contains(&"--explain".to_string()),
        "project_info should not include --explain"
    );
}

#[test]
fn trace_tools_do_not_include_explain() {
    let export = build_trace_export_args(&TraceExportParams {
        file: "src/utils.ts".to_string(),
        export_name: "usedFunction".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap();
    let file = build_trace_file_args(&TraceFileParams {
        file: "src/utils.ts".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
    })
    .unwrap();
    let dep = build_trace_dependency_args(&TraceDependencyParams {
        package_name: "react".to_string(),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        no_cache: None,
        threads: None,
        ..Default::default()
    })
    .unwrap();
    let clone = build_trace_clone_args(&TraceCloneParams {
        file: Some("src/original.ts".to_string()),
        fingerprint: None,
        line: Some(2),
        root: None,
        config: None,
        allow_remote_extends: None,
        workspace: None,
        mode: None,
        near: None,
        min_tokens: None,
        min_lines: None,
        threshold: None,
        skip_local: None,
        ignore_symlinks: None,
        cross_language: None,
        ignore_imports: None,
        no_cache: None,
        threads: None,
        min_occurrences: None,
    })
    .unwrap();

    for (name, args) in [
        ("trace_export", export),
        ("trace_file", file),
        ("trace_dependency", dep),
        ("trace_clone", clone),
    ] {
        assert!(
            !args.contains(&"--explain".to_string()),
            "{name} should not include --explain"
        );
    }
}

#[test]
fn no_cache_false_is_omitted_across_all_tools() {
    let analyze = build_analyze_args(&AnalyzeParams {
        no_cache: Some(false),
        ..Default::default()
    })
    .unwrap();
    assert!(!analyze.contains(&"--no-cache".to_string()));

    let check_changed = build_check_changed_args(CheckChangedParams {
        since: "main".to_string(),
        no_cache: Some(false),
        root: None,
        config: None,
        allow_remote_extends: None,
        production: None,
        workspace: None,
        baseline: None,
        no_baseline: None,
        save_baseline: None,
        fail_on_regression: None,
        tolerance: None,
        regression_baseline: None,
        save_regression_baseline: None,
        include_entry_exports: None,
        show_cascade: None,
        threads: None,
    });
    assert!(!check_changed.contains(&"--no-cache".to_string()));

    let dupes = build_find_dupes_args(&FindDupesParams {
        no_cache: Some(false),
        ..Default::default()
    })
    .unwrap();
    assert!(!dupes.contains(&"--no-cache".to_string()));

    let fix = build_fix_preview_args(&FixParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!fix.contains(&"--no-cache".to_string()));

    let info = build_project_info_args(&ProjectInfoParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!info.contains(&"--no-cache".to_string()));

    let health = build_health_args(&HealthParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!health.contains(&"--no-cache".to_string()));

    let fix_apply = build_fix_apply_args(&FixParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!fix_apply.contains(&"--no-cache".to_string()));

    let audit = build_audit_args(&AuditParams {
        no_cache: Some(false),
        ..Default::default()
    })
    .expect("audit params are valid");
    assert!(!audit.contains(&"--no-cache".to_string()));

    let list_boundaries = build_list_boundaries_args(&ListBoundariesParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!list_boundaries.contains(&"--no-cache".to_string()));

    let feature_flags = build_feature_flags_args(&FeatureFlagsParams {
        no_cache: Some(false),
        ..Default::default()
    });
    assert!(!feature_flags.contains(&"--no-cache".to_string()));
}

#[test]
fn audit_args_minimal_produces_base_args() {
    let args = build_audit_args(&AuditParams::default()).expect("default params are valid");
    assert_eq!(args, ["audit", "--format", "json", "--quiet", "--explain"]);
}

#[test]
fn audit_args_with_base() {
    let args = build_audit_args(&AuditParams {
        base: Some("main".to_string()),
        ..Default::default()
    })
    .expect("base is valid");
    assert!(args.contains(&"--base".to_string()));
    assert!(args.contains(&"main".to_string()));
}

#[test]
fn audit_args_with_all_options() {
    let args = build_audit_args(&AuditParams {
        root: Some("/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: None,
        base: Some("develop".to_string()),
        production: Some(true),
        production_dead_code: None,
        production_health: Some(true),
        production_dupes: None,
        only: None,
        skip: None,
        css: None,
        css_deep: Some(true),
        workspace: Some("@app/core".to_string()),
        no_cache: Some(true),
        threads: Some(4),
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
        group_by: None,
        gate: Some("all".to_string()),
        worsened: Some("error".to_string()),
        fail_on_warnings: Some(true),
        dead_code_baseline: None,
        health_baseline: None,
        health_baseline_mode: None,
        dupes_baseline: None,
        no_baseline: None,
        explain_skipped: Some(true),
        max_crap: Some(30.0),
        coverage: Some("coverage/coverage-final.json".to_string()),
        coverage_root: Some("/ci/build".to_string()),
        include_entry_exports: None,
        show_cascade: None,
        runtime_coverage: Some(".fallow/runtime.json".to_string()),
        min_invocations_hot: Some(250),
    })
    .expect("all options are valid");
    assert!(args.contains(&"--root".to_string()));
    assert!(args.contains(&"/project".to_string()));
    assert!(args.contains(&"--config".to_string()));
    assert!(args.contains(&".fallowrc.json".to_string()));
    assert!(args.contains(&"--base".to_string()));
    assert!(args.contains(&"develop".to_string()));
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--production-health".to_string()));
    assert!(args.contains(&"--css-deep".to_string()));
    assert!(args.contains(&"--fail-on-warnings".to_string()));
    assert!(args.contains(&"--workspace".to_string()));
    assert!(args.contains(&"@app/core".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--threads".to_string()));
    assert!(args.contains(&"4".to_string()));
    assert!(args.windows(2).any(|w| w == ["--gate", "all"]));
    assert!(args.windows(2).any(|w| w == ["--worsened", "error"]));
    assert!(args.contains(&"--explain-skipped".to_string()));
    assert!(
        args.windows(2)
            .any(|w| w == ["--coverage", "coverage/coverage-final.json"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--coverage-root", "/ci/build"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--runtime-coverage", ".fallow/runtime.json"])
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--min-invocations-hot", "250"])
    );
}

#[test]
fn audit_args_css_opt_outs_forward_to_cli() {
    let args = build_audit_args(&AuditParams {
        css: Some(false),
        css_deep: Some(false),
        ..Default::default()
    })
    .expect("css opt-outs are valid");

    assert!(args.contains(&"--no-css".to_string()));
    assert!(args.contains(&"--no-css-deep".to_string()));
}

#[test]
fn audit_args_forward_the_sub_analysis_selection() {
    let skip = |values: &[&str]| AuditParams {
        skip: Some(values.iter().map(ToString::to_string).collect()),
        ..Default::default()
    };
    let args = build_audit_args(&skip(&["dead-code", "dupes"])).expect("skip is valid");
    assert!(args.windows(2).any(|w| w == ["--skip", "dead-code,dupes"]));

    let args = build_audit_args(&AuditParams {
        only: Some(vec!["health".to_string()]),
        ..Default::default()
    })
    .expect("only is valid");
    assert!(args.windows(2).any(|w| w == ["--only", "health"]));

    let unset = build_audit_args(&AuditParams::default()).expect("defaults are valid");
    assert!(!unset.iter().any(|arg| arg == "--only" || arg == "--skip"));
}

#[test]
fn audit_args_reject_an_invalid_sub_analysis_selection() {
    let both = build_audit_args(&AuditParams {
        only: Some(vec!["health".to_string()]),
        skip: Some(vec!["dupes".to_string()]),
        ..Default::default()
    })
    .expect_err("only and skip are exclusive");
    assert!(both.contains("mutually exclusive"), "{both}");

    let unknown = build_audit_args(&AuditParams {
        skip: Some(vec!["styling".to_string()]),
        ..Default::default()
    })
    .expect_err("styling is not a sub-analysis");
    assert!(
        unknown.contains("Invalid sub-analysis 'styling'"),
        "{unknown}"
    );
}

#[test]
fn audit_args_reject_a_baseline_for_a_left_out_sub_analysis() {
    let err = build_audit_args(&AuditParams {
        skip: Some(vec!["dead-code".to_string()]),
        dead_code_baseline: Some("baseline.json".to_string()),
        ..Default::default()
    })
    .expect_err("a skipped sub-analysis reads no baseline");
    assert!(err.contains("dead_code_baseline"), "{err}");

    let err = build_audit_args(&AuditParams {
        only: Some(vec!["dead-code".to_string()]),
        health_baseline: Some("health.json".to_string()),
        ..Default::default()
    })
    .expect_err("only leaves health out");
    assert!(err.contains("health_baseline"), "{err}");

    build_audit_args(&AuditParams {
        skip: Some(vec!["architecture".to_string()]),
        dead_code_baseline: Some("baseline.json".to_string()),
        ..Default::default()
    })
    .expect("skipping architecture keeps the dead-code pass");

    let err = build_audit_args(&AuditParams {
        skip: Some(vec!["check".to_string()]),
        dead_code_baseline: Some("baseline.json".to_string()),
        ..Default::default()
    })
    .expect_err("check is the dead-code alias");
    assert!(err.contains("dead_code_baseline"), "{err}");

    for (only, baseline) in [
        ("architecture", "dead_code_baseline"),
        ("dupes", "dupes_baseline"),
    ] {
        let mut params = AuditParams {
            only: Some(vec![only.to_string()]),
            ..Default::default()
        };
        match baseline {
            "dead_code_baseline" => params.dead_code_baseline = Some("b.json".to_string()),
            _ => params.dupes_baseline = Some("b.json".to_string()),
        }
        build_audit_args(&params)
            .unwrap_or_else(|err| panic!("only={only} runs the pass {baseline} reads: {err}"));
    }

    build_audit_args(&AuditParams {
        only: Some(Vec::new()),
        skip: Some(vec!["dupes".to_string()]),
        ..Default::default()
    })
    .expect("an empty only is unset");
}

#[test]
fn audit_args_group_by_section() {
    let args = build_audit_args(&AuditParams {
        group_by: Some("section".to_string()),
        ..Default::default()
    })
    .expect("group_by is valid");
    assert!(
        args.windows(2).any(|w| w == ["--group-by", "section"]),
        "expected --group-by section, got {args:?}"
    );
}

#[test]
fn audit_args_max_crap_forwards_to_cli() {
    let args = build_audit_args(&AuditParams {
        max_crap: Some(42.5),
        ..Default::default()
    })
    .expect("max_crap is valid");
    assert!(
        args.windows(2).any(|w| w == ["--max-crap", "42.5"]),
        "expected --max-crap 42.5, got {args:?}"
    );
}

#[test]
fn audit_args_coverage_forwards_to_cli() {
    let args = build_audit_args(&AuditParams {
        coverage: Some("coverage/coverage-final.json".to_string()),
        coverage_root: Some("/home/runner/work/myapp".to_string()),
        ..Default::default()
    })
    .expect("coverage paths are valid");
    assert!(
        args.windows(2)
            .any(|w| w == ["--coverage", "coverage/coverage-final.json"]),
        "expected --coverage path, got {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--coverage-root", "/home/runner/work/myapp"]),
        "expected --coverage-root path, got {args:?}"
    );
}

#[test]
fn audit_args_empty_coverage_strings_are_dropped() {
    let args = build_audit_args(&AuditParams {
        coverage: Some(String::new()),
        coverage_root: Some(String::new()),
        ..Default::default()
    })
    .expect("empty strings should not be a validation error");
    assert!(
        !args.iter().any(|a| a == "--coverage"),
        "expected empty coverage to be dropped, got {args:?}"
    );
    assert!(
        !args.iter().any(|a| a == "--coverage-root"),
        "expected empty coverage_root to be dropped, got {args:?}"
    );
}

#[test]
fn audit_args_include_entry_exports_forwards_to_cli() {
    let args = build_audit_args(&AuditParams {
        include_entry_exports: Some(true),
        ..Default::default()
    })
    .expect("include_entry_exports is valid");
    assert!(
        args.contains(&"--include-entry-exports".to_string()),
        "expected --include-entry-exports, got {args:?}"
    );
}

#[test]
fn audit_args_include_entry_exports_omitted_by_default() {
    let args = build_audit_args(&AuditParams::default()).expect("default params are valid");
    assert!(
        !args.contains(&"--include-entry-exports".to_string()),
        "expected no --include-entry-exports by default, got {args:?}"
    );
}

#[test]
fn audit_args_gate_forwards_to_cli() {
    let args = build_audit_args(&AuditParams {
        gate: Some("all".to_string()),
        ..Default::default()
    })
    .expect("gate=all is valid");
    assert!(
        args.windows(2).any(|w| w == ["--gate", "all"]),
        "expected --gate all, got {args:?}"
    );
}

#[test]
fn audit_args_invalid_gate_rejected() {
    let err = build_audit_args(&AuditParams {
        gate: Some("strict".to_string()),
        ..Default::default()
    })
    .expect_err("invalid gate must be rejected");
    assert!(
        err.contains("Invalid gate 'strict'"),
        "error should name the offending value, got {err}"
    );
    assert!(
        err.contains("new-only") && err.contains("all"),
        "error should list valid values, got {err}"
    );
}

#[test]
fn audit_args_per_analysis_baselines() {
    let args = build_audit_args(&AuditParams {
        dead_code_baseline: Some(".fallow-dead-code.json".to_string()),
        health_baseline: Some(".fallow-health.json".to_string()),
        dupes_baseline: Some(".fallow-dupes.json".to_string()),
        ..Default::default()
    })
    .expect("baseline paths are valid");
    assert!(
        args.windows(2)
            .any(|w| w == ["--dead-code-baseline", ".fallow-dead-code.json"]),
        "expected --dead-code-baseline, got {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--health-baseline", ".fallow-health.json"]),
        "expected --health-baseline, got {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--dupes-baseline", ".fallow-dupes.json"]),
        "expected --dupes-baseline, got {args:?}"
    );
}

#[test]
fn audit_args_without_baselines_does_not_emit_flags() {
    let args = build_audit_args(&AuditParams::default()).expect("default params are valid");
    assert!(!args.iter().any(|a| a == "--dead-code-baseline"));
    assert!(!args.iter().any(|a| a == "--health-baseline"));
    assert!(!args.iter().any(|a| a == "--dupes-baseline"));
}

#[test]
fn list_boundaries_args_minimal() {
    let args = build_list_boundaries_args(&ListBoundariesParams::default());
    assert_eq!(
        args,
        ["list", "--boundaries", "--format", "json", "--quiet"]
    );
}

#[test]
fn list_boundaries_args_all_options() {
    let params = ListBoundariesParams {
        root: Some("/workspace".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        no_cache: Some(true),
        threads: Some(4),
    };
    let args = build_list_boundaries_args(&params);
    assert_eq!(
        args,
        [
            "list",
            "--boundaries",
            "--format",
            "json",
            "--quiet",
            "--root",
            "/workspace",
            "--config",
            "fallow.toml",
            "--no-cache",
            "--threads",
            "4",
        ]
    );
}

#[test]
fn find_dupes_args_changed_since() {
    let params = FindDupesParams {
        changed_since: Some("feature/branch".to_string()),
        ..Default::default()
    };
    let args = build_find_dupes_args(&params).unwrap();
    assert!(args.contains(&"--changed-since".to_string()));
    assert!(args.contains(&"feature/branch".to_string()));
}

#[test]
fn analyze_args_boundary_violations() {
    let params = AnalyzeParams {
        boundary_violations: Some(true),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert!(args.contains(&"--boundary-violations".to_string()));
}

#[test]
fn analyze_args_boundary_violations_false_is_omitted() {
    let params = AnalyzeParams {
        boundary_violations: Some(false),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert_eq!(
        args.iter()
            .filter(|a| *a == "--boundary-violations")
            .count(),
        0
    );
}

#[test]
fn analyze_args_boundary_violations_deduped_with_issue_types() {
    let params = AnalyzeParams {
        boundary_violations: Some(true),
        issue_types: Some(vec!["boundary-violations".to_string()]),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    let count = args
        .iter()
        .filter(|a| *a == "--boundary-violations")
        .count();
    assert_eq!(
        count, 1,
        "boundary_violations convenience param is skipped when issue_types already includes it"
    );
}

#[test]
fn analyze_args_boundary_violations_emitted_when_not_in_issue_types() {
    let params = AnalyzeParams {
        boundary_violations: Some(true),
        issue_types: Some(vec!["unused-files".to_string()]),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert!(args.contains(&"--boundary-violations".to_string()));
    assert!(args.contains(&"--unused-files".to_string()));
}

#[test]
fn project_info_args_section_flags() {
    let params = ProjectInfoParams {
        entry_points: Some(true),
        files: Some(true),
        plugins: Some(true),
        boundaries: Some(true),
        ..Default::default()
    };
    let args = build_project_info_args(&params);
    assert!(args.contains(&"--entry-points".to_string()));
    assert!(args.contains(&"--files".to_string()));
    assert!(args.contains(&"--plugins".to_string()));
    assert!(args.contains(&"--boundaries".to_string()));
}

#[test]
fn project_info_args_section_flags_false_are_omitted() {
    let params = ProjectInfoParams {
        entry_points: Some(false),
        files: Some(false),
        plugins: Some(false),
        boundaries: Some(false),
        ..Default::default()
    };
    let args = build_project_info_args(&params);
    assert!(!args.contains(&"--entry-points".to_string()));
    assert!(!args.contains(&"--files".to_string()));
    assert!(!args.contains(&"--plugins".to_string()));
    assert!(!args.contains(&"--boundaries".to_string()));
}

#[test]
fn feature_flags_args_minimal_produces_base_args() {
    let args = build_feature_flags_args(&FeatureFlagsParams::default());
    assert_eq!(args, ["flags", "--format", "json", "--quiet", "--explain"]);
}

#[test]
fn feature_flags_args_with_all_options() {
    let args = build_feature_flags_args(&FeatureFlagsParams {
        root: Some("/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        workspace: Some("@app/core".to_string()),
        top: Some(5),
        no_cache: Some(true),
        threads: Some(4),
        retirement: Some(true),
        flag_state: Some("flag-state.json".to_string()),
        flag_age: Some("off".to_string()),
    });
    assert!(args.contains(&"--retirement".to_string()));
    assert!(args.contains(&"--flag-state".to_string()));
    assert!(args.contains(&"--flag-age".to_string()));
    assert!(args.contains(&"--root".to_string()));
    assert!(args.contains(&"/project".to_string()));
    assert!(args.contains(&"--config".to_string()));
    assert!(args.contains(&".fallowrc.json".to_string()));
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--workspace".to_string()));
    assert!(args.contains(&"@app/core".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--threads".to_string()));
    assert!(args.contains(&"4".to_string()));
    assert!(args.contains(&"--top".to_string()));
    assert!(args.contains(&"5".to_string()));
}

#[test]
fn list_suppressions_args_minimal_produces_base_args() {
    let args = build_list_suppressions_args(&ListSuppressionsParams::default()).unwrap();
    assert_eq!(args, ["suppressions", "--format", "json", "--quiet"]);
}

#[test]
fn list_suppressions_args_with_all_options() {
    let args = build_list_suppressions_args(&ListSuppressionsParams {
        root: Some("/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: Some(true),
        production: Some(true),
        workspace: Some("@app/core".to_string()),
        changed_since: Some("main".to_string()),
        file: Some(vec!["src/a.ts".to_string(), "src/b.ts".to_string()]),
        no_cache: Some(true),
        threads: Some(4),
        max_output_bytes: None,
    })
    .unwrap();
    assert!(args.contains(&"--allow-remote-extends".to_string()));
    assert!(args.contains(&"--root".to_string()));
    assert!(args.contains(&"/project".to_string()));
    assert!(args.contains(&"--config".to_string()));
    assert!(args.contains(&".fallowrc.json".to_string()));
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--workspace".to_string()));
    assert!(args.contains(&"@app/core".to_string()));
    assert!(args.contains(&"--changed-since".to_string()));
    assert!(args.contains(&"main".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--threads".to_string()));
    assert!(args.contains(&"4".to_string()));
    // Repeated --file emission: one flag per path, both paths forwarded.
    assert_eq!(args.iter().filter(|a| *a == "--file").count(), 2);
    assert!(args.contains(&"src/a.ts".to_string()));
    assert!(args.contains(&"src/b.ts".to_string()));
}

#[test]
fn list_suppressions_args_reject_empty_file_entries() {
    let params = ListSuppressionsParams {
        file: Some(vec!["src/a.ts".to_string(), "  ".to_string()]),
        ..Default::default()
    };
    let err = build_list_suppressions_args(&params).unwrap_err();
    let msg = parse_validation_message(&err);
    assert!(msg.contains("file entries must not be empty"));
}

fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

#[test]
fn get_cloud_review_packet_forwards_files_functions_and_selectors() {
    let params = CloudReviewPacketParams {
        repo: " acme/web ".to_string(),
        files: Some(vec!["src/a.ts".to_string(), " ".to_string()]),
        functions: Some(vec![
            CloudFunctionTarget {
                file: "src/b.ts".to_string(),
                name: "handler".to_string(),
                line: Some(12),
            },
            CloudFunctionTarget {
                file: "src/c.ts".to_string(),
                name: "render".to_string(),
                line: None,
            },
        ]),
        period_days: Some(7),
        project_id: Some("web".to_string()),
        commit_sha: Some("abc1234".to_string()),
        base: Some("origin/main".to_string()),
        root: Some("/repo".to_string()),
        ..CloudReviewPacketParams::default()
    };
    let args = build_get_cloud_review_packet_args(&params).expect("valid params");
    assert_eq!(args[0], "coverage");
    assert_eq!(args[1], "review-packet");
    assert!(has_pair(&args, "--repo", "acme/web"));
    assert!(has_pair(&args, "--file", "src/a.ts"));
    assert_eq!(args.iter().filter(|arg| *arg == "--file").count(), 1);
    assert!(has_pair(&args, "--function", "src/b.ts:handler:12"));
    assert!(has_pair(&args, "--function", "src/c.ts:render"));
    assert!(has_pair(&args, "--coverage-period", "7"));
    assert!(has_pair(&args, "--project-id", "web"));
    assert!(has_pair(&args, "--commit-sha", "abc1234"));
    assert!(has_pair(&args, "--base", "origin/main"));
    assert!(has_pair(&args, "--root", "/repo"));
}

#[test]
fn get_cloud_review_packet_refuses_without_repo_or_valid_scope() {
    let params = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        ..CloudReviewPacketParams::default()
    };
    build_get_cloud_review_packet_args(&params).expect("the builder does not read the key");

    let err = build_get_cloud_review_packet_args(&CloudReviewPacketParams::default())
        .expect_err("no repo");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_repo_missing");

    let wide = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        period_days: Some(91),
        ..CloudReviewPacketParams::default()
    };
    let err = build_get_cloud_review_packet_args(&wide).expect_err("period");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_period_out_of_range");

    let too_many = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        files: Some(vec!["src/a.ts".to_string(); 1001]),
        ..CloudReviewPacketParams::default()
    };
    let err = build_get_cloud_review_packet_args(&too_many).expect_err("scope");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_scope_too_large");
}

#[test]
fn get_cloud_deployment_changes_forwards_sha_base_and_paging() {
    let params = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        sha: Some("abc1234".to_string()),
        base: Some("def5678".to_string()),
        change: Some("stopped".to_string()),
        limit: Some(50),
        cursor: Some("NTA".to_string()),
        ..CloudDeploymentChangesParams::default()
    };
    let args = build_get_cloud_deployment_changes_args(&params).expect("valid params");
    assert_eq!(args[1], "deployment-changes");
    assert!(has_pair(&args, "--repo", "acme/web"));
    assert!(has_pair(&args, "--sha", "abc1234"));
    assert!(has_pair(&args, "--base", "def5678"));
    assert!(has_pair(&args, "--change", "stopped"));
    assert!(has_pair(&args, "--limit", "50"));
    assert!(has_pair(&args, "--cursor", "NTA"));

    let minimal = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        ..CloudDeploymentChangesParams::default()
    };
    let args = build_get_cloud_deployment_changes_args(&minimal).expect("valid params");
    assert!(!args.contains(&"--sha".to_string()));
    assert!(!args.contains(&"--base".to_string()));
}

#[test]
fn get_cloud_deployment_changes_refuses_bad_filters() {
    let bad_change = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        change: Some("vanished".to_string()),
        ..CloudDeploymentChangesParams::default()
    };
    let err = build_get_cloud_deployment_changes_args(&bad_change).expect_err("change");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_change_kind_invalid");

    let bad_limit = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        limit: Some(0),
        ..CloudDeploymentChangesParams::default()
    };
    let err = build_get_cloud_deployment_changes_args(&bad_limit).expect_err("limit");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_limit_out_of_range");
}

/// `no_baseline` turns the `baselines` config section off for one call, as
/// `--no-baseline` does on the CLI.
#[test]
fn analysis_tools_forward_no_baseline() {
    fn params<T: serde::de::DeserializeOwned>(extra: &[(&str, &str)]) -> T {
        let mut value = serde_json::json!({ "no_baseline": true });
        for (key, field) in extra {
            value[*key] = serde_json::json!(field);
        }
        serde_json::from_value(value).expect("params deserialize")
    }
    let no_baseline = "--no-baseline".to_string();
    let arg_lists = [
        build_analyze_args(&params(&[])).expect("analyze args"),
        build_health_args(&params(&[])),
        build_find_dupes_args(&params(&[])).expect("dupes args"),
        crate::tools::build_architecture_args(&params(&[])),
        build_audit_args(&params(&[])).expect("audit args"),
        build_check_changed_args(params(&[("since", "main")])),
    ];
    for args in arg_lists {
        assert!(args.contains(&no_baseline), "{args:?}");
    }

    let unset: AnalyzeParams = serde_json::from_value(serde_json::json!({})).expect("params");
    let args = build_analyze_args(&unset).expect("analyze args");
    assert!(!args.contains(&no_baseline), "{args:?}");
}
