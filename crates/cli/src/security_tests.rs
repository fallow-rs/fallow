use super::*;
use fallow_output::SecurityUnresolvedCalleeDiagnostics;
use fallow_types::results::{
    SecurityDeadCodeContext, SecurityDeadCodeKind, SecurityFinding, SecurityFindingKind,
    TaintConfidence, TraceHop, TraceHopRole,
};
use fallow_types::results::{SecurityReachability, SecurityTaintFlow, TaintEndpoint, TaintPath};

use engine::testing::{
    add_untrusted_source_reachability, relative_finding as relativize_finding, sample_finding,
    survivor_candidate_json, tainted_with_runtime,
};
fn output_with(findings: Vec<SecurityFinding>, unresolved_edge_files: usize) -> SecurityOutput {
    SecurityOutput {
        gate_outcomes: None,
        request_outcomes: None,
        schema_version: SecuritySchemaVersion::V1,
        version: ToolVersion("test".to_string()),
        elapsed_ms: ElapsedMs(0),
        config: test_output_config(),
        meta: None,
        gate: None,
        workspace_diagnostics: Vec::new(),
        security_findings: findings,
        attack_surface: None,
        matches_without_source_evidence: 0,
        unresolved_edge_files,
        unresolved_callee_sites: 0,
        unresolved_callee_diagnostics: None,
    }
}

fn output_with_gate(verdict: SecurityGateVerdict, new_count: usize) -> SecurityOutput {
    SecurityOutput {
        gate_outcomes: None,
        request_outcomes: None,
        schema_version: SecuritySchemaVersion::V1,
        version: ToolVersion("test".to_string()),
        elapsed_ms: ElapsedMs(0),
        config: test_output_config(),
        meta: None,
        gate: Some(SecurityGate {
            mode: SecurityGateMode::New,
            verdict,
            new_count,
        }),
        workspace_diagnostics: Vec::new(),
        security_findings: vec![],
        attack_surface: None,
        matches_without_source_evidence: 0,
        unresolved_edge_files: 0,
        unresolved_callee_sites: 0,
        unresolved_callee_diagnostics: None,
    }
}

#[test]
fn sarif_fingerprint_equals_json_finding_id() {
    let root = Path::new("/proj/root");
    let mut finding = relativize_finding(sample_finding(root), root);
    finding.finding_id = "stamped-by-pipeline".to_owned();
    let output = output_with(vec![finding], 0);

    let json: serde_json::Value = serde_json::from_str(&render_json(&output)).expect("valid JSON");
    let json_id = json["findings"][0]["finding_id"]
        .as_str()
        .expect("JSON finding_id");
    let sarif = build_security_sarif(&output.security_findings, None, root);
    let sarif_id = sarif["runs"][0]["results"][0]["partialFingerprints"]["fallowSecurity/v2"]
        .as_str()
        .expect("SARIF fingerprint");

    assert_eq!(json_id, "stamped-by-pipeline");
    assert_eq!(sarif_id, json_id);
}

fn sample_unresolved_callee_diagnostics(root: &Path) -> SecurityUnresolvedCalleeDiagnostics {
    unresolved_callee_diagnostics(
            &[
                SecurityUnresolvedCalleeDiagnostic {
                    path: root.join("src/z.ts"),
                    line: 9,
                    col: 4,
                    reason: fallow_types::extract::SkippedSecurityCalleeReason::ComputedMember,
                    expression_kind:
                        fallow_types::extract::SkippedSecurityCalleeExpressionKind::ComputedMemberExpression,
                },
                SecurityUnresolvedCalleeDiagnostic {
                    path: root.join("src/a.ts"),
                    line: 3,
                    col: 2,
                    reason: fallow_types::extract::SkippedSecurityCalleeReason::DynamicDispatch,
                    expression_kind: fallow_types::extract::SkippedSecurityCalleeExpressionKind::Other,
                },
                SecurityUnresolvedCalleeDiagnostic {
                    path: root.join("src/a.ts"),
                    line: 4,
                    col: 2,
                    reason: fallow_types::extract::SkippedSecurityCalleeReason::DynamicDispatch,
                    expression_kind: fallow_types::extract::SkippedSecurityCalleeExpressionKind::Other,
                },
            ],
            root,
        )
        .expect("diagnostics summarized")
}

fn test_output_config() -> SecurityOutputConfig {
    SecurityOutputConfig {
        severity_overrides: std::collections::BTreeMap::new(),
        rules: [(
            "client-server-leak".to_owned(),
            engine::SecurityRuleSeverityConfig {
                configured: None,
                effective: fallow_config::Severity::Warn,
                opt_in: false,
            },
        )]
        .into(),
        candidates: Vec::new(),
    }
}

#[test]
fn survivors_benchmark_uses_only_its_explicit_corpus_files() {
    let root = Path::new("/removed/security-benchmark-project");
    let findings = ["sec-a", "sec-b", "sec-c"]
        .into_iter()
        .map(|finding_id| {
            let mut finding = sample_finding(root);
            finding.finding_id = finding_id.to_owned();
            finding
        })
        .collect();
    let corpus = write_security_survivors_benchmark_corpus(&output_with(findings, 0))
        .expect("self-contained survivors corpus");

    let result = benchmark_security_survivors_json(&corpus)
        .expect("benchmark should only read the explicit corpus files");
    assert_eq!(result.0, 1);
    assert_eq!(result.1, 1);
    assert_eq!(result.2, 1);
    assert_eq!(result.3, 0);
    assert!(result.4 > 0);
}

#[test]
fn blind_spots_benchmark_normalizes_without_project_io() {
    let root = Path::new("/removed/security-benchmark-project");
    let diagnostics: Vec<_> = (0..64)
        .rev()
        .map(|index| SecurityUnresolvedCalleeDiagnostic {
            path: root.join(format!("src/module{}.ts", index % 8)),
            line: index + 1,
            col: index % 4,
            reason: if index % 2 == 0 {
                fallow_types::extract::SkippedSecurityCalleeReason::ComputedMember
            } else {
                fallow_types::extract::SkippedSecurityCalleeReason::DynamicDispatch
            },
            expression_kind: if index % 2 == 0 {
                fallow_types::extract::SkippedSecurityCalleeExpressionKind::ComputedMemberExpression
            } else {
                fallow_types::extract::SkippedSecurityCalleeExpressionKind::Other
            },
        })
        .collect();

    let result = benchmark_security_blind_spots_json(root, &diagnostics);
    assert_eq!(
        result.output.summary.unresolved_callee_sites,
        diagnostics.len()
    );
    assert_eq!(result.output.summary.sampled_callee_sites, 25);
    assert_eq!(result.output.groups.len(), 2);
    assert!(result.rendered_bytes > 0);
}

#[test]
fn survivors_json_keeps_survivors_and_review_candidates_by_finding_id() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let verdicts = dir.path().join("verdicts.json");
    std::fs::write(
            &candidates,
            serde_json::json!({
                "kind": "security",
                "workspace_diagnostics": [{
                    "kind": "undeclared-workspace",
                    "path": "packages/orphan",
                    "message": "Workspace is not declared."
                }],
                "security_findings": [
                    survivor_candidate_json("sec-a", "src/a.ts", 10, SecurityFindingKind::TaintedSink, Some("ssrf")),
                    survivor_candidate_json("sec-b", "src/b.ts", 11, SecurityFindingKind::TaintedSink, Some("redos-regex")),
                    survivor_candidate_json("sec-c", "src/c.ts", 12, SecurityFindingKind::ClientServerLeak, None)
                ]
            })
            .to_string(),
        )
        .expect("write candidates");
    std::fs::write(
            &verdicts,
            serde_json::json!({
                "schema_version": "fallow-security-verdicts/v1",
                "verdicts": [
                    { "schema_version": "fallow-security-verdict/v1", "finding_id": "sec-b", "verdict": "dismissed" },
                    { "schema_version": "fallow-security-verdict/v1", "finding_id": "sec-a", "verdict": "survivor", "rationale": "input controls URL" },
                    { "schema_version": "fallow-security-verdict/v1", "finding_id": "sec-c", "verdict": "needs-human-review" }
                ]
            })
            .to_string(),
        )
        .expect("write verdicts");

    let output = build_survivors_output(&SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &candidates,
        verdicts: &verdicts,
        require_verdict_for_each_candidate: false,
    })
    .expect("survivors output");
    let rendered: serde_json::Value =
        serde_json::from_str(&render_survivors_json(&output)).expect("json");

    assert_eq!(rendered["kind"], "security-survivors");
    assert_eq!(
        rendered["workspace_diagnostics"][0]["path"],
        "packages/orphan"
    );
    assert!(rendered["survivors"]["sec-a"].is_object());
    assert!(rendered["survivors"]["sec-b"].is_null());
    assert!(rendered["needs_human_review"]["sec-c"].is_object());
    assert_eq!(rendered["summary"]["dismissed"], 1);
}

#[test]
fn survivors_reject_duplicate_verdicts_and_unknown_candidates() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let verdicts = dir.path().join("verdicts.json");
    std::fs::write(
            &candidates,
            serde_json::json!({
                "security_findings": [
                    survivor_candidate_json("sec-a", "src/a.ts", 1, SecurityFindingKind::TaintedSink, Some("ssrf"))
                ]
            })
            .to_string(),
        )
        .expect("write candidates");
    std::fs::write(
            &verdicts,
            r#"[
                {"schema_version":"fallow-security-verdict/v1","finding_id":"sec-a","verdict":"survivor"},
                {"schema_version":"fallow-security-verdict/v1","finding_id":"sec-a","verdict":"dismissed"}
            ]"#,
        )
        .expect("write duplicate verdicts");
    let duplicate = build_survivors_output(&SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &candidates,
        verdicts: &verdicts,
        require_verdict_for_each_candidate: false,
    })
    .expect_err("duplicate verdict should fail");
    assert!(duplicate.contains("duplicate verdict"));

    std::fs::write(
            &verdicts,
            r#"[{"schema_version":"fallow-security-verdict/v1","finding_id":"sec-missing","verdict":"survivor"}]"#,
        )
        .expect("write missing verdict");
    let missing = build_survivors_output(&SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &candidates,
        verdicts: &verdicts,
        require_verdict_for_each_candidate: false,
    })
    .expect_err("missing candidate should fail");
    assert!(missing.contains("unknown finding_id"));
    assert!(missing.contains("Key verdicts by stable_finding_id"));
}

#[test]
fn survivors_reject_malformed_schema_versions_and_unknown_verdicts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let verdicts = dir.path().join("verdicts.json");
    std::fs::write(
            &candidates,
            serde_json::json!({
                "security_findings": [
                    survivor_candidate_json("sec-a", "src/a.ts", 1, SecurityFindingKind::TaintedSink, Some("ssrf"))
                ]
            })
            .to_string(),
        )
        .expect("write candidates");
    std::fs::write(
        &verdicts,
        r#"[{"schema_version":"wrong","finding_id":"sec-a","verdict":"survivor"}]"#,
    )
    .expect("write bad schema");
    let bad_schema = build_survivors_output(&SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &candidates,
        verdicts: &verdicts,
        require_verdict_for_each_candidate: false,
    })
    .expect_err("bad schema should fail");
    assert!(bad_schema.contains("schema_version"));

    std::fs::write(
            &verdicts,
            r#"[{"schema_version":"fallow-security-verdict/v1","finding_id":"sec-a","verdict":"maybe"}]"#,
        )
        .expect("write unknown verdict");
    let unknown = build_survivors_output(&SecuritySurvivorsOptions {
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        candidates: &candidates,
        verdicts: &verdicts,
        require_verdict_for_each_candidate: false,
    })
    .expect_err("unknown verdict should fail");
    assert!(unknown.contains("Failed to parse verifier verdict file"));
}

#[test]
fn blind_spots_group_existing_diagnostics_with_suggestions() {
    let root = Path::new("/proj/root");
    let mut output = output_with(vec![], 2);
    output.unresolved_callee_sites = 99;
    output.unresolved_callee_diagnostics = Some(sample_unresolved_callee_diagnostics(root));

    let blind_spots = build_blind_spots_output(&output);
    let rendered: serde_json::Value =
        serde_json::from_str(&render_blind_spots_json(&blind_spots)).expect("json");

    assert_eq!(rendered["kind"], "security-blind-spots");
    assert_eq!(rendered["summary"]["unresolved_edge_files"], 2);
    assert_eq!(rendered["summary"]["unresolved_callee_sites"], 3);
    assert_eq!(rendered["groups"][0]["reason"], "dynamic-dispatch");
    assert_eq!(rendered["groups"][0]["expression_kind"], "other");
    assert_eq!(rendered["groups"][0]["files"][0]["path"], "src/a.ts");
    assert!(rendered["groups"][0]["suggestion"].is_string());
}

#[test]
fn blind_spots_human_preserves_non_clean_bill_framing() {
    let root = Path::new("/proj/root");
    let mut output = output_with(vec![], 0);
    output.unresolved_callee_sites = 3;
    output.unresolved_callee_diagnostics = Some(sample_unresolved_callee_diagnostics(root));

    let out = render_blind_spots_human(&build_blind_spots_output(&output));

    assert!(out.contains("may have missed security candidates"));
    assert!(out.contains("dynamic-dispatch / other"));
    assert!(out.contains("Next: inspect dynamic dispatch targets"));
}

#[test]
fn human_render_includes_runtime_context_line() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(
        tainted_with_runtime(root, Some(SecurityRuntimeState::RuntimeHot)),
        root,
    );
    let out = render_human(&output_with(vec![finding], 0));

    assert!(
        out.contains("runtime: runtime-hot in render:10"),
        "got: {out}"
    );
    assert!(out.contains("production runtime evidence"), "got: {out}");
}

#[test]
fn sarif_render_includes_runtime_context_in_message() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(
        tainted_with_runtime(root, Some(SecurityRuntimeState::RuntimeHot)),
        root,
    );
    let rendered = render_sarif(&output_with(vec![finding], 0), Path::new("/"));
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");
    let message = sarif["runs"][0]["results"][0]["message"]["text"]
        .as_str()
        .expect("message text");

    assert!(message.contains("Runtime context"), "got: {message}");
    assert!(
        message.contains("runtime-hot in render:10"),
        "got: {message}"
    );
}

#[test]
fn gate_human_header_fail_says_review_required_not_fail() {
    let gate = SecurityGate {
        mode: SecurityGateMode::New,
        verdict: SecurityGateVerdict::Fail,
        new_count: 2,
    };
    let header = gate_human_header(&gate);
    assert!(header.contains("REVIEW REQUIRED"));
    assert!(header.contains("2 new security items"));
    assert!(header.contains("not confirmed a vulnerability"));
    assert!(!header.to_uppercase().contains("GATE: FAIL"));
}

#[test]
fn gate_human_header_fail_singular_for_one_candidate() {
    // The gate makes new_count == 1 the common case (one PR adds one sink).
    let gate = SecurityGate {
        mode: SecurityGateMode::New,
        verdict: SecurityGateVerdict::Fail,
        new_count: 1,
    };
    let header = gate_human_header(&gate);
    assert!(header.contains("1 new security item in changed lines"));
    assert!(!header.contains("1 new security candidates"));
}

#[test]
fn gate_human_header_pass() {
    let gate = SecurityGate {
        mode: SecurityGateMode::New,
        verdict: SecurityGateVerdict::Pass,
        new_count: 0,
    };
    assert!(gate_human_header(&gate).contains("Gate: PASS"));
}

#[test]
fn gate_json_block_is_snake_case_and_present_on_pass() {
    let json = render_json(&output_with_gate(SecurityGateVerdict::Pass, 0));
    let value: serde_json::Value = serde_json::from_str(&json).expect("security JSON must parse");
    assert_eq!(value["gate"]["mode"], "new");
    assert_eq!(value["gate"]["verdict"], "pass");
    assert_eq!(value["gate"]["new_count"], 0);
}

#[test]
fn gate_absent_from_json_when_no_gate_ran() {
    let json = render_json(&output_with(vec![], 0));
    assert!(!json.contains("\"gate\""));
}

#[test]
fn gate_sarif_is_a_run_property_not_result_severity() {
    let sarif = render_sarif(
        &output_with_gate(SecurityGateVerdict::Fail, 1),
        Path::new("/"),
    );
    assert!(sarif.contains("fallowGate"));
    // The gate verdict is a run property and creates no result severity.
    assert!(!sarif.contains("\"level\": \"error\""));
    assert!(!sarif.contains("\"level\": \"warning\""));
}

fn add_taint_flow(finding: &mut SecurityFinding, root: &Path) {
    finding.taint_flow = Some(SecurityTaintFlow {
        source: TaintEndpoint {
            path: root.join("src/routes/api.ts"),
            line: 3,
            col: 0,
        },
        sink: TaintEndpoint {
            path: root.join("src/lib/sink.ts"),
            line: 9,
            col: 2,
        },
        path: TaintPath {
            intra_module: false,
            cross_module_hops: 1,
        },
    });
}

#[test]
fn hop_role_labels_cover_every_role() {
    assert_eq!(
        hop_role_label(TraceHopRole::ClientBoundary),
        "client boundary"
    );
    assert_eq!(
        hop_role_label(TraceHopRole::UntrustedSource),
        "untrusted source"
    );
    assert_eq!(hop_role_label(TraceHopRole::ModuleSource), "source module");
    assert_eq!(hop_role_label(TraceHopRole::Intermediate), "intermediate");
    assert_eq!(hop_role_label(TraceHopRole::SecretSource), "secret source");
    assert_eq!(hop_role_label(TraceHopRole::Sink), "sink site");
}

/// SARIF counts `startColumn` in UTF-16 code units when the run sets no
/// `columnKind`, so a non-ASCII prefix must not move the column to the
/// right (issue #4405). The finding, its related locations and its code
/// flow all read the same source line.
#[test]
fn sarif_columns_count_utf16_code_units() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let line = "/* \u{e9} \u{1f600} */ export const leak = process.env.SECRET_KEY;";
    let byte_col = u32::try_from(line.find("leak").expect("name")).expect("short line");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(root.join("src/app.tsx"), format!("{line}\n")).expect("write source");
    let mut finding = sample_finding(root);
    finding.line = 1;
    finding.col = byte_col;
    finding.trace.truncate(1);
    finding.trace[0].line = 1;
    finding.trace[0].col = byte_col;
    let finding = relativize_finding(finding, root);

    let sarif = build_security_sarif(&[finding], None, root);

    let result = &sarif["runs"][0]["results"][0];
    for pointer in [
        "/locations/0/physicalLocation/region/startColumn",
        "/relatedLocations/0/physicalLocation/region/startColumn",
        "/codeFlows/0/threadFlows/0/locations/0/location/physicalLocation/region/startColumn",
    ] {
        assert_eq!(
            result.pointer(pointer),
            Some(&serde_json::json!(25)),
            "{pointer}: {result:#}"
        );
    }
}

#[test]
fn sarif_location_clamps_line_and_offsets_column() {
    // A zero line clamps to 1; the 0-based column becomes 1-based.
    let loc = sarif_location(Path::new("a\\b.ts"), 0, 0, &mut SourceLines::default());
    let region = &loc["physicalLocation"]["region"];
    assert_eq!(region["startLine"], 1);
    assert_eq!(region["startColumn"], 1);
    // Backslash separators normalize to forward slashes in the URI.
    assert_eq!(loc["physicalLocation"]["artifactLocation"]["uri"], "a/b.ts");
}

#[test]
fn human_summary_reports_zero_without_edge_line() {
    let out = render_human_summary(&output_with(vec![], 0));
    assert!(
        out.contains("Security review: no items to check in the scanned code."),
        "got: {out}"
    );
    assert!(!out.contains("Blind spot"));
}

#[test]
fn human_summary_pluralizes_and_surfaces_unresolved_edges() {
    let root = Path::new("/proj/root");
    let out = render_human_summary(&output_with(vec![sample_finding(root)], 2));
    assert!(
        out.contains("Security review: 1 item to check."),
        "got: {out}"
    );
    assert!(out.contains("not confirmed vulnerabilities"));
    assert!(out.contains("unsafe input, secrets, or settings"));
    assert!(out.contains("Blind spot: 2 client files use dynamic imports"));
}

#[test]
fn human_render_empty_states_no_candidates() {
    colored::control::set_override(false);
    let out = render_human(&output_with(vec![], 0));
    assert!(out.contains("Security review: 0 items to check"));
    assert!(out.contains("No security details to show."));
    assert!(out.contains("Result: 0 security items to check."));

    let mut omitted = output_with(vec![], 0);
    omitted.matches_without_source_evidence = 1;
    insta::assert_snapshot!(render_human(&omitted), @"
    Security review: no candidates to list.
    Fallow omitted 1 match without source evidence. Use --candidates to include it.
    ");
}

#[test]
fn human_render_shows_finding_trace_and_next_action() {
    colored::control::set_override(false);
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    let out = render_human(&output_with(vec![finding], 0));
    assert!(out.contains("[H] high client-server-leak"));
    assert!(out.contains("client-server-leak"));
    assert!(out.contains("src/app.tsx:12"));
    assert!(out.contains("evidence: reaches process.env.SECRET_KEY"));
    assert!(out.contains("import trace:"));
    assert!(out.contains("src/lib/secret.ts:8 (secret source)"));
    assert!(out.contains("src/app.tsx:12 (client boundary)"));
    assert!(out.contains("Next: check whether this import can ship a secret to the browser"));
    assert!(out.contains("Result: 1 security item to check."));
}

#[test]
fn human_render_shows_dead_code_hint_and_delete_next_step() {
    colored::control::set_override(false);
    let root = Path::new("/proj/root");
    let mut finding = relativize_finding(sample_finding(root), root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.dead_code = Some(SecurityDeadCodeContext {
        kind: SecurityDeadCodeKind::UnusedFile,
        export_name: None,
        line: None,
        guidance: "delete instead of harden".to_string(),
    });
    let out = render_human(&output_with(vec![finding], 0));
    assert!(
        out.contains("dead-code: also reported as unused-file"),
        "got: {out}"
    );
    assert!(
        out.contains("If the code is safe to remove, delete it"),
        "got: {out}"
    );
}

#[test]
fn human_render_shows_untrusted_source_path_as_module_context() {
    colored::control::set_override(false);
    let root = Path::new("/proj/root");
    let mut finding = sample_finding(root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.category = Some("command-injection".to_string());
    add_untrusted_source_reachability(&mut finding, root);
    let finding = relativize_finding(finding, root);

    let out = render_human(&output_with(vec![finding], 0));

    assert!(
        out.contains("reachable from a module that receives untrusted input via 1 import hop"),
        "got: {out}"
    );
    assert!(out.contains("input import trace:"), "got: {out}");
    assert!(
        out.contains("src/routes/api.ts:3 (source module)"),
        "got: {out}"
    );
}

#[test]
fn human_render_surfaces_unresolved_edge_blind_spot() {
    colored::control::set_override(false);
    let out = render_human(&output_with(vec![], 3));
    assert!(out.contains("Blind spot: 3 client files use dynamic imports"));
    assert!(out.contains("Code behind those imports may be missing from this report."));
}

fn output_without_client_roots() -> SecurityOutput {
    let mut output = output_with(vec![], 0);
    output.workspace_diagnostics = vec![
        fallow_config::WorkspaceDiagnostic::new(
            Path::new("/proj"),
            PathBuf::from("/proj"),
            fallow_config::WorkspaceDiagnosticKind::ClientServerLeakNoClientRoots,
        )
        .into_root_relative(Path::new("/proj")),
    ];
    output
}

#[test]
fn human_render_says_the_leak_rule_had_no_client_roots() {
    colored::control::set_override(false);
    let out = render_human(&output_without_client_roots());
    assert!(
        out.contains(
            "Blind spot: no file has a top-level \"use client\" directive and no \
                 framework plugin supplies a client root, so the client-server-leak rule"
        ),
        "got: {out}"
    );
    let summary = render_human_summary(&output_without_client_roots());
    assert!(
        summary.contains("Blind spot: no file has a top-level \"use client\" directive"),
        "got: {summary}"
    );
}

#[test]
fn human_render_omits_the_no_client_roots_line_without_the_diagnostic() {
    colored::control::set_override(false);
    let out = render_human(&output_with(vec![], 0));
    assert!(!out.contains("\"use client\""), "got: {out}");
}

#[test]
fn human_render_blind_spots_use_singular_verbs() {
    colored::control::set_override(false);
    let mut output = output_with(vec![], 1);
    output.unresolved_callee_sites = 1;

    let out = render_human(&output);

    assert!(out.contains("Blind spot: 1 client file uses dynamic imports"));
    assert!(out.contains("Blind spot: 1 call site uses code patterns"));
}

#[test]
fn human_render_mentions_top_unresolved_callee_reason_and_file() {
    colored::control::set_override(false);
    let root = Path::new("/proj/root");
    let mut output = output_with(vec![], 0);
    output.unresolved_callee_sites = 3;
    output.unresolved_callee_diagnostics = Some(sample_unresolved_callee_diagnostics(root));

    let out = render_human(&output);

    assert!(
        out.contains("Most unresolved callees: dynamic-dispatch in src/a.ts."),
        "got: {out}"
    );
}

#[test]
fn json_render_carries_schema_version_and_findings() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    let rendered = render_json(&output_with(vec![finding], 1));
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["version"], "test");
    assert_eq!(value["elapsed_ms"], 0);
    assert_eq!(
        value["config"]["rules"]["client-server-leak"]["configured"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["config"]["rules"]["client-server-leak"]["effective"],
        "warn"
    );
    assert_eq!(value["config"]["candidates"], serde_json::json!([]));
    assert_eq!(value["unresolved_edge_files"], 1);
    let findings = value["findings"].as_array().expect("array");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["details"]["kind"], "client-server-leak");
    assert_eq!(findings[0]["location"]["path"], "src/app.tsx");
    assert_eq!(findings[0]["severity"], "high");
}

#[test]
fn json_render_carries_bounded_unresolved_callee_diagnostics() {
    let root = Path::new("/proj/root");
    let mut output = output_with(vec![], 0);
    output.unresolved_callee_sites = 3;
    output.unresolved_callee_diagnostics = Some(sample_unresolved_callee_diagnostics(root));

    let rendered = render_json(&output);
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");
    let diagnostics = &value["unresolved_callee_diagnostics"];

    assert_eq!(diagnostics["sample_limit"], 25);
    assert_eq!(diagnostics["top_files_limit"], 10);
    assert_eq!(diagnostics["sampled"][0]["path"], "src/a.ts");
    assert_eq!(diagnostics["sampled"][0]["reason"], "dynamic-dispatch");
    assert_eq!(diagnostics["sampled"][0]["expression_kind"], "other");
    assert_eq!(diagnostics["top_files"][0]["path"], "src/a.ts");
    assert_eq!(diagnostics["top_files"][0]["count"], 2);
    assert_eq!(diagnostics["by_reason"][0]["reason"], "dynamic-dispatch");
    assert_eq!(diagnostics["by_reason"][0]["count"], 2);
}

#[test]
fn json_summary_omits_finding_arrays_and_counts_security_findings() {
    let root = Path::new("/proj/root");
    let mut leak = relativize_finding(sample_finding(root), root);
    leak.severity = SecuritySeverity::High;

    let mut sink = relativize_finding(sample_finding(root), root);
    sink.kind = SecurityFindingKind::TaintedSink;
    sink.category = Some("dangerous-html".to_string());
    sink.severity = SecuritySeverity::Medium;
    sink.source_backed = true;
    sink.reachability = Some(SecurityReachability {
        reachable_from_entry: true,
        reachable_from_untrusted_source: true,
        taint_confidence: Some(TaintConfidence::ArgLevel),
        untrusted_source_hop_count: Some(0),
        untrusted_source_trace: vec![],
        blast_radius: 3,
        crosses_boundary: true,
    });
    sink.runtime = Some(SecurityRuntimeContext {
        state: SecurityRuntimeState::RuntimeHot,
        function: "render".to_owned(),
        line: 10,
        invocations: Some(120),
        stable_id: Some("src/app.tsx::render:10".to_owned()),
        evidence: Some("production hot path observed".to_owned()),
    });

    let mut output = output_with(vec![leak, sink], 2);
    output.elapsed_ms = ElapsedMs(17);
    output.unresolved_callee_sites = 3;

    let rendered = render_json_summary(&output);
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");

    assert_eq!(value["kind"], "security");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["version"], "test");
    assert_eq!(value["elapsed_ms"], 17);
    assert!(value.get("config").is_some());
    assert!(value.get("security_findings").is_none());
    assert!(value.get("attack_surface").is_none());
    assert!(value.get("_meta").is_none());
    assert_eq!(value["summary"]["security_findings"], 2);
    assert_eq!(value["summary"]["by_severity"]["high"], 1);
    assert_eq!(value["summary"]["by_severity"]["medium"], 1);
    assert_eq!(value["summary"]["by_severity"]["low"], 0);
    assert_eq!(value["summary"]["by_category"]["client-server-leak"], 1);
    assert_eq!(value["summary"]["by_category"]["dangerous-html"], 1);
    assert_eq!(value["summary"]["by_reachability"]["entry_reachable"], 1);
    assert_eq!(
        value["summary"]["by_reachability"]["untrusted_source_reachable"],
        1
    );
    assert_eq!(value["summary"]["by_reachability"]["arg_level"], 1);
    assert_eq!(value["summary"]["by_reachability"]["module_level"], 0);
    assert_eq!(value["summary"]["by_reachability"]["crosses_boundary"], 1);
    assert_eq!(value["summary"]["by_reachability"]["source_backed"], 1);
    assert_eq!(value["summary"]["by_runtime_state"]["runtime_hot"], 1);
    assert_eq!(value["summary"]["by_runtime_state"]["runtime_cold"], 0);
    assert_eq!(value["summary"]["by_runtime_state"]["never_executed"], 0);
    assert_eq!(value["summary"]["by_runtime_state"]["low_traffic"], 0);
    assert_eq!(
        value["summary"]["by_runtime_state"]["coverage_unavailable"],
        0
    );
    assert_eq!(value["summary"]["by_runtime_state"]["runtime_unknown"], 0);
    assert_eq!(value["summary"]["by_runtime_state"]["not_collected"], 1);
    assert_eq!(value["summary"]["unresolved_edge_files"], 2);
    assert_eq!(value["summary"]["unresolved_callee_sites"], 3);
    assert_eq!(value["summary"]["attack_surface_entries"], 0);
}

#[test]
fn json_summary_carries_security_meta_when_explain_requested() {
    let root = Path::new("/proj/root");
    let mut output = output_with(vec![relativize_finding(sample_finding(root), root)], 0);
    output.meta = Some(crate::explain::security_meta());

    let rendered = render_json_summary(&output);
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");

    assert!(value.get("security_findings").is_none());
    assert!(value["_meta"]["field_definitions"]["security_findings[]"].is_string());
    assert!(value["_meta"]["field_definitions"]["summary.by_reachability"].is_string());
    assert!(value["_meta"]["field_definitions"]["summary.by_runtime_state"].is_string());
    assert!(value["_meta"]["field_definitions"]["unresolved_callee_sites"].is_string());
}

#[test]
fn json_summary_preserves_gate_block() {
    let output = output_with_gate(SecurityGateVerdict::Fail, 1);
    let rendered = render_json_summary(&output);
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");

    assert_eq!(value["kind"], "security");
    assert_eq!(value["gate"]["mode"], "new");
    assert_eq!(value["gate"]["verdict"], "fail");
    assert_eq!(value["gate"]["new_count"], 1);
    assert_eq!(value["summary"]["security_findings"], 0);
}

#[test]
fn json_render_carries_security_meta_when_explain_requested() {
    let mut output = output_with(vec![], 0);
    output.meta = Some(crate::explain::security_meta());

    let rendered = render_json(&output);
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");

    assert_eq!(
        value["_meta"]["field_definitions"]["security_findings[]"],
        "Unverified security candidates for downstream human or agent verification."
    );
    assert!(value["_meta"]["rules"]["fallow/sql-injection"].is_object());
}

#[test]
fn json_render_carries_candidate_record_and_omits_impact() {
    // Issue #900: every finding carries a 3-slot candidate record; there is
    // NO `impact` key on the wire (agent-owned, documented in the schema). A
    // client-server-leak has no source kind and no taint flow.
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    let rendered = render_json(&output_with(vec![finding], 0));
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");
    let finding = &value["findings"][0]["details"];

    let candidate = &finding["candidate"];
    assert!(candidate.is_object(), "candidate record present");
    assert!(candidate["sink"].is_object(), "sink slot present");
    assert_eq!(candidate["boundary"]["client_server"], true);
    assert!(
        candidate.get("impact").is_none(),
        "impact must NOT be a wire field"
    );
    assert!(
        candidate.get("source_kind").is_none(),
        "client-server-leak has no source kind"
    );
    assert!(
        finding.get("taint_flow").is_none(),
        "no untrusted-source flow on a client-server-leak"
    );
    assert!(
        value["findings"][0].get("finding_id").is_some(),
        "finding_id is on the wire"
    );
}

#[test]
fn json_render_carries_dead_code_context() {
    let root = Path::new("/proj/root");
    let mut finding = relativize_finding(sample_finding(root), root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.dead_code = Some(SecurityDeadCodeContext {
        kind: SecurityDeadCodeKind::UnusedExport,
        export_name: Some("handler".to_string()),
        line: Some(12),
        guidance: "remove export instead of harden".to_string(),
    });
    let rendered = render_json(&output_with(vec![finding], 0));
    let value: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");
    let context = &value["findings"][0]["details"]["dead_code"];
    assert_eq!(context["kind"], "unused-export");
    assert_eq!(context["export_name"], "handler");
    assert_eq!(context["line"], 12);
}

#[test]
fn sarif_render_emits_warning_level_with_fingerprint_and_related_locations() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    let rendered = render_sarif(&output_with(vec![finding], 0), Path::new("/"));
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");
    assert_eq!(sarif["version"], "2.1.0");
    let run = &sarif["runs"][0];
    assert_eq!(run["tool"]["driver"]["name"], "fallow");
    let result = &run["results"][0];
    // Candidate framing: a high-priority finding is warning, never error.
    assert_eq!(result["level"], "warning");
    assert_eq!(result["ruleId"], "fallow/client-server-leak");
    assert_eq!(result["message"]["text"], "reaches process.env.SECRET_KEY");
    // Trace hops surface as relatedLocations and codeFlows.
    assert_eq!(result["relatedLocations"].as_array().unwrap().len(), 3);
    let flow_locations = result["codeFlows"][0]["threadFlows"][0]["locations"]
        .as_array()
        .expect("thread flow locations");
    assert_eq!(flow_locations.len(), 3);
    assert_eq!(
        flow_locations[0]["location"]["physicalLocation"]["artifactLocation"]["uri"],
        "src/app.tsx"
    );
    assert_eq!(
        flow_locations[2]["location"]["physicalLocation"]["artifactLocation"]["uri"],
        "src/lib/secret.ts"
    );
    assert_eq!(
        flow_locations[2]["kinds"][0],
        serde_json::json!("secret-source")
    );
    // Stable dedup fingerprint present for GHAS.
    assert!(result["partialFingerprints"]["fallowSecurity/v2"].is_string());

    let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
    assert_eq!(rules[0]["name"], "Client-server secret leak");
    assert!(rules[0]["help"]["text"].is_string());
    assert!(rules[0].get("relationships").is_none());
    assert!(run.get("taxonomies").is_none());
}

#[test]
fn sarif_render_keeps_low_severity_as_note() {
    let root = Path::new("/proj/root");
    let mut finding = sample_finding(root);
    finding.severity = SecuritySeverity::Low;
    let rendered = render_sarif(
        &output_with(vec![relativize_finding(finding, root)], 0),
        root,
    );
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");

    assert_eq!(sarif["runs"][0]["results"][0]["level"], "note");
}

#[test]
fn sarif_render_includes_dead_code_hint_in_message() {
    let root = Path::new("/proj/root");
    let mut finding = relativize_finding(sample_finding(root), root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.dead_code = Some(SecurityDeadCodeContext {
        kind: SecurityDeadCodeKind::UnusedFile,
        export_name: None,
        line: None,
        guidance: "delete instead of harden".to_string(),
    });
    let rendered = render_sarif(&output_with(vec![finding], 0), Path::new("/"));
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");
    let message = sarif["runs"][0]["results"][0]["message"]["text"]
        .as_str()
        .expect("message text");
    assert!(message.contains("Dead-code cross-link"), "got: {message}");
    assert!(
        message.contains("delete this file instead of hardening"),
        "got: {message}"
    );
}

#[test]
fn sarif_render_includes_untrusted_source_context_and_related_locations() {
    let root = Path::new("/proj/root");
    let mut finding = sample_finding(root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.category = Some("command-injection".to_string());
    add_untrusted_source_reachability(&mut finding, root);
    add_taint_flow(&mut finding, root);
    finding.trace.push(TraceHop::new(
        root.join("src/lib/sink.ts"),
        9,
        2,
        TraceHopRole::Sink,
    ));
    let rendered = render_sarif(
        &output_with(vec![relativize_finding(finding, root)], 0),
        root,
    );
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");
    let result = &sarif["runs"][0]["results"][0];
    let message = result["message"]["text"].as_str().expect("message text");
    assert!(message.contains("Module-level context"), "got: {message}");
    assert!(
        message.contains("does not prove value flow"),
        "got: {message}"
    );
    // The sink appears in both trace families, but SARIF relatedLocations requires unique items.
    assert_eq!(result["relatedLocations"].as_array().unwrap().len(), 5);
    let flow_locations = result["codeFlows"][0]["threadFlows"][0]["locations"]
        .as_array()
        .expect("thread flow locations");
    assert_eq!(flow_locations.len(), 2);
    assert_eq!(
        flow_locations[0]["location"]["physicalLocation"]["artifactLocation"]["uri"],
        "src/routes/api.ts"
    );
    assert_eq!(
        flow_locations[1]["location"]["physicalLocation"]["artifactLocation"]["uri"],
        "src/lib/sink.ts"
    );
}

#[test]
fn sarif_tainted_sink_uses_per_category_rule_id_and_cwe_metadata() {
    let root = Path::new("/proj/root");
    let mut finding = sample_finding(root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.category = Some("dangerous-html".to_owned());
    finding.cwe = Some(79);
    let rendered = render_sarif(
        &output_with(vec![relativize_finding(finding, root)], 0),
        root,
    );
    let sarif: serde_json::Value = serde_json::from_str(&rendered).expect("valid SARIF JSON");
    let run = &sarif["runs"][0];
    // The finding is grouped under its own per-category rule, not collapsed
    // into client-server-leak, and stays candidate-framed.
    let result = &run["results"][0];
    assert_eq!(result["level"], "warning");
    assert_eq!(result["ruleId"], "fallow/dangerous-html");
    // Exactly one rule definition, carrying compatible tags plus SARIF-native CWE taxonomy.
    let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["id"], "fallow/dangerous-html");
    assert_eq!(rules[0]["name"], "Dangerous HTML sink");
    assert!(
        rules[0]["help"]["text"]
            .as_str()
            .expect("help text")
            .contains("Verify this unverified")
    );
    assert!(
        rules[0]["help"]["markdown"]
            .as_str()
            .expect("help markdown")
            .contains("**Dangerous HTML sink**")
    );
    let tags = rules[0]["properties"]["tags"].as_array().unwrap();
    assert!(tags.iter().any(|t| t == "external/cwe/cwe-79"));
    let relationship = &rules[0]["relationships"][0];
    assert_eq!(relationship["target"]["id"], "CWE-79");
    assert_eq!(relationship["target"]["index"], 0);
    assert_eq!(relationship["target"]["toolComponent"]["name"], "CWE");
    assert_eq!(relationship["kinds"][0], "superset");

    let taxonomy = &run["taxonomies"][0];
    assert_eq!(taxonomy["name"], "CWE");
    assert_eq!(taxonomy["taxa"][0]["id"], "CWE-79");
    assert_eq!(
        run["tool"]["driver"]["supportedTaxonomies"][0]["name"],
        "CWE"
    );
}

#[test]
fn write_sarif_file_creates_parent_dir_and_writes_valid_sarif() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    let output = output_with(vec![finding], 0);
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nested/out.sarif");
    crate::report::sarif::write_sarif_document_to_file(
        &path,
        true,
        &sarif::sarif_document(&output, root),
    );
    let written = std::fs::read_to_string(&path).expect("file exists");
    let sarif: serde_json::Value = serde_json::from_str(&written).expect("valid SARIF JSON");
    assert_eq!(sarif["version"], "2.1.0");
}

/// The run of a fixture, leaked so that the `&'a ResolvedRun` field
/// borrows it.
fn test_run(root: &Path) -> &'static fallow_engine::resolved_run::ResolvedRun {
    let run = crate::cli_production::benchmark_run(root, fallow_config::CommandKind::Security, 1);
    Box::leak(Box::new(run.expect("fixture run")))
}

fn leak_fixture_root() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures/security-client-server-leak")
}

fn source_reachability_fixture_root() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures/security-source-reachability-885")
}

fn run_opts(root: &Path, output: OutputFormat, fail_on_findings: bool) -> SecurityOptions<'_> {
    SecurityOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root,
        run: test_run(root),
        output,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: fallow_types::flag_set!(SecurityFlags {
            NO_CACHE: true,
            QUIET: true,
            FAIL_ON_FINDINGS: fail_on_findings,
        }),
        threads: 1,
        sarif_file: None,
        changed_since: None,
        workspace: None,
        changed_workspaces: None,
        file: &[],
        scope: None,
        gate: None,
        runtime_coverage: None,
        min_invocations_hot: 100,
    }
}

#[test]
fn source_reachability_fixture_marks_cross_module_sink() {
    let root = source_reachability_fixture_root();
    let mut opts = run_opts(&root, OutputFormat::Json, false);
    opts.flags.insert(SecurityFlags::CANDIDATES);
    let analysis = build_security_command_output(&opts).expect("fixture analyzes");
    let finding = analysis
        .output
        .security_findings
        .iter()
        .find(|finding| finding.path.ends_with("src/runner.ts"))
        .expect("runner sink finding");
    let reach = finding.reachability.as_ref().expect("reachability");

    assert!(reach.reachable_from_untrusted_source);
    assert_eq!(reach.untrusted_source_hop_count, Some(1));
    // Cross-module reachability is module-level: the structured discriminator
    // says so, and the source node is honestly labeled `ModuleSource`, never
    // `UntrustedSource` (which is reserved for an arg-level same-module read).
    assert_eq!(reach.taint_confidence, Some(TaintConfidence::ModuleLevel));
    assert_eq!(
        reach
            .untrusted_source_trace
            .iter()
            .map(|hop| hop.role)
            .collect::<Vec<_>>(),
        vec![TraceHopRole::ModuleSource, TraceHopRole::Sink]
    );
    assert!(
        reach.untrusted_source_trace[0]
            .path
            .ends_with("src/route.ts")
    );

    // Issue #900: the candidate boundary slot records the cross-module hop,
    // and the taint-flow triple re-projects the reachability endpoints + a
    // compact path (not a duplicate hop array).
    assert!(
        finding.candidate.boundary.cross_module,
        "a sink reached across a module hop crosses a module boundary"
    );
    let flow = finding.taint_flow.as_ref().expect("taint_flow present");
    assert!(!flow.path.intra_module);
    assert_eq!(flow.path.cross_module_hops, 1);
    assert!(flow.source.path.ends_with("src/route.ts"));
    assert!(flow.sink.path.ends_with("src/runner.ts"));
}

#[test]
fn run_is_advisory_and_exits_zero_even_with_candidates() {
    // The rule defaults to off; the command forces it to warn, so findings on
    // the fixture are surfaced but the exit stays 0 (advisory) by default.
    let root = leak_fixture_root();
    let code = run(&run_opts(&root, OutputFormat::Json, false));
    assert_eq!(code, ExitCode::SUCCESS);
}

#[test]
fn run_with_fail_on_findings_exits_one_when_candidates_found() {
    // The fixture has real leak candidates, so --fail-on-findings raises exit 1.
    let root = leak_fixture_root();
    let code = run(&run_opts(&root, OutputFormat::Human, true));
    assert_eq!(code, crate::exit_codes::exit_gate_failed());
}

#[test]
fn run_rejects_unsupported_output_format() {
    // Only human / json / sarif are supported; compact exits 2 before analysis.
    let root = leak_fixture_root();
    let code = run(&run_opts(&root, OutputFormat::Compact, false));
    assert_eq!(code, crate::exit_codes::exit_invalid_input());
}

#[test]
fn run_summary_mode_dispatches_compact_human_renderer() {
    let root = leak_fixture_root();
    let opts = {
        let base = run_opts(&root, OutputFormat::Human, false);
        SecurityOptions {
            flags: base.flags.with(SecurityFlags::SUMMARY),
            ..base
        }
    };
    assert_eq!(run(&opts), ExitCode::SUCCESS);
}

#[test]
fn run_sarif_format_dispatches_sarif_renderer() {
    let root = leak_fixture_root();
    assert_eq!(
        run(&run_opts(&root, OutputFormat::Sarif, false)),
        ExitCode::SUCCESS
    );
}

#[test]
fn run_writes_sarif_sidecar_file_when_requested() {
    let root = leak_fixture_root();
    let dir = tempfile::tempdir().expect("tempdir");
    let sidecar = dir.path().join("security.sarif");
    let opts = SecurityOptions {
        sarif_file: Some(&sidecar),
        ..run_opts(&root, OutputFormat::Human, false)
    };
    assert_eq!(run(&opts), ExitCode::SUCCESS);
    let written = std::fs::read_to_string(&sidecar).expect("sidecar SARIF written");
    let sarif: serde_json::Value = serde_json::from_str(&written).expect("valid SARIF JSON");
    assert_eq!(sarif["version"], "2.1.0");
}

#[test]
fn cli_and_typed_security_agree_on_workspace_and_path_scope() {
    let dir = tempfile::tempdir().expect("project");
    let root = dunce::canonicalize(dir.path()).expect("root");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"example","private":true,"workspaces":["packages/*"]}"#,
    )
    .expect("workspace root");
    for name in ["one", "two"] {
        let package = root.join("packages").join(name);
        std::fs::create_dir_all(&package).expect("package");
        std::fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"{name}","main":"index.tsx"}}"#),
        )
        .expect("manifest");
        std::fs::write(
            package.join("index.tsx"),
            "export function Markup(props: { html: string }) {
                return <div dangerouslySetInnerHTML={{ __html: props.html }} />;
            }",
        )
        .expect("component");
    }

    let workspace = ["one".to_owned()];
    let mut cli = run_opts(&root, OutputFormat::Json, true);
    cli.flags.insert(SecurityFlags::CANDIDATES);
    cli.workspace = Some(&workspace);
    let mut typed = engine::SecurityOptions {
        analysis: AnalysisOptions {
            root: Some(root.clone()),
            threads: Some(1),
            no_cache: true,
            workspace: Some(workspace.to_vec()),
            ..AnalysisOptions::default()
        },
        flags: engine::SecurityFlags::CANDIDATES.with(engine::SecurityFlags::FAIL_ON_FINDINGS),
        ..engine::SecurityOptions::default()
    };
    for (path, count) in [(".", 1), ("packages/two", 2)] {
        // The CLI resolves the root to no extra scope before dispatch.
        cli.scope = (path != ".").then(|| root.join(path));
        typed.scope = Some(path.into());
        let mut command = build_security_command_output(&cli).expect("CLI report");
        let embedded = run_security(&typed).expect("in-process report");
        assert_eq!(command.exit_code, 1);
        assert_eq!(embedded.exit_code, command.exit_code);
        assert_eq!(embedded.output.security_findings.len(), count);
        // The CLI request log and comparison status belong to the whole process.
        // Compare the runner reports before the CLI adds its process status.
        command.output.request_outcomes = None;
        command.output.elapsed_ms = embedded.output.elapsed_ms;
        let expected =
            engine::serialize_security_programmatic_json(command, None).expect("CLI report JSON");
        let actual = engine::serialize_security_programmatic_json(embedded, None)
            .expect("engine report JSON");
        assert_eq!(actual, expected);

        let all_flags = typed.flags;
        typed.flags = engine::SecurityFlags::default();
        let default_run = run_security(&typed).expect("default in-process report");
        assert!(default_run.output.security_findings.is_empty());
        assert_eq!(default_run.output.matches_without_source_evidence, count);
        let report = engine::serialize_security_programmatic_json(default_run, None)
            .expect("default report JSON");
        assert_eq!(report["matches_without_source_evidence"], count);
        typed.flags = all_flags;
    }
}

#[test]
fn security_help_lists_all_accepted_output_formats() {
    let help = crate::security_help::render_security_help(
        crate::security_help::SecurityHelpTarget::Parent,
    );
    let description = help
        .split("\nUsage:")
        .next()
        .expect("security help should include description before Usage:");
    for format in [
        "human",
        "json",
        "sarif",
        "codeclimate",
        "github-annotations",
        "github-summary",
    ] {
        assert!(
            description.contains(format),
            "security --help description must mention accepted format `{format}`:\n{description}"
        );
    }
}

#[test]
fn live_security_github_formats_match_replay_and_preserve_exit_code() {
    // Each live run reads the process-wide request record again.
    if !crate::isolated_test::is_isolated_child(
        "security::tests::live_security_github_formats_match_replay_and_preserve_exit_code",
    ) {
        return;
    }
    let root = leak_fixture_root();
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = dir.path().join("security.json");
    let (json_text, json_code) =
        crate::report::sink::capture(|| run(&run_opts(&root, OutputFormat::Json, true)));
    assert_eq!(json_code, crate::exit_codes::exit_gate_failed());
    std::fs::write(&saved, &json_text).expect("write saved report");

    let (direct_annotations, ann_code) = crate::report::sink::capture(|| {
        run(&run_opts(&root, OutputFormat::GithubAnnotations, true))
    });
    assert_eq!(ann_code, crate::exit_codes::exit_gate_failed());
    let (replayed_annotations, replay_ann_code) = crate::report::sink::capture(|| {
        crate::cli_report::run_report(
            &saved,
            OutputFormat::GithubAnnotations,
            &root,
            crate::runtime_support::ConfigFlags::default(),
            true,
            None,
        )
    });
    assert_eq!(replay_ann_code, ExitCode::SUCCESS);
    assert_eq!(direct_annotations, replayed_annotations);
    assert!(
        direct_annotations.starts_with("::notice::Fallow: Gates: failed security-advisory."),
        "direct annotations must start with the gate verdict notice: {direct_annotations}"
    );

    let (direct_summary, sum_code) =
        crate::report::sink::capture(|| run(&run_opts(&root, OutputFormat::GithubSummary, true)));
    assert_eq!(sum_code, crate::exit_codes::exit_gate_failed());
    let (replayed_summary, replay_sum_code) = crate::report::sink::capture(|| {
        crate::cli_report::run_report(
            &saved,
            OutputFormat::GithubSummary,
            &root,
            crate::runtime_support::ConfigFlags::default(),
            true,
            None,
        )
    });
    assert_eq!(replay_sum_code, ExitCode::SUCCESS);
    assert_eq!(direct_summary, replayed_summary);
    assert!(
        direct_summary.contains("\n\nGates: failed security-advisory.\n"),
        "direct summary must end with the gate verdict footer: {direct_summary}"
    );
}

#[test]
fn print_security_github_matches_replay_for_failed_passed_and_stood_down_gates() {
    let root = leak_fixture_root();
    let finding = relativize_finding(sample_finding(&root), &root);
    let cases = [
        (
            "failed",
            fallow_output::GateOutcome::new(fallow_output::GateStatus::Fail, true),
            "Gates: failed security.",
        ),
        (
            "passed",
            fallow_output::GateOutcome::new(fallow_output::GateStatus::Pass, true),
            "Gates: passed security.",
        ),
        (
            "stood-down",
            fallow_output::GateOutcome::new(fallow_output::GateStatus::Skipped, false),
            "Gates: stood down security.",
        ),
    ];

    for (label, outcome, expected_verdict) in cases {
        let mut gates = fallow_output::GateOutcomes::new();
        gates.insert(fallow_output::GateName::Security, outcome);
        let mut output = output_with(vec![finding.clone()], 0);
        output.gate_outcomes = gates.into_option();

        let envelope = fallow_output::serialize_security_json_output(output.clone(), None)
            .expect("security envelope serializes");

        for format in [OutputFormat::GithubAnnotations, OutputFormat::GithubSummary] {
            let opts = run_opts(&root, format, false);
            let (direct, result) =
                crate::report::sink::capture(|| print_security_github(&opts, &output, 0));
            assert!(result.is_ok(), "{label} {format:?} failed");

            let (replayed, _) = crate::report::sink::capture(|| match format {
                OutputFormat::GithubAnnotations => {
                    crate::report::github_annotations::print_annotations(
                        crate::report::github_annotations::EnvelopeKind::Security,
                        &envelope,
                        &root,
                    )
                }
                OutputFormat::GithubSummary => crate::report::github_summary::print_summary(
                    crate::report::github_annotations::EnvelopeKind::Security,
                    &envelope,
                    &root,
                ),
                _ => unreachable!(),
            });
            assert_eq!(direct, replayed, "{label} {format:?}");
            assert!(
                direct.contains(expected_verdict),
                "{label} {format:?} missing `{expected_verdict}`: {direct}"
            );
        }
    }
}

#[test]
fn live_security_gate_new_emits_verdict_and_exits_eight() {
    // Each live run reads the process-wide request record again.
    if !crate::isolated_test::is_isolated_child(
        "security::tests::live_security_gate_new_emits_verdict_and_exits_eight",
    ) {
        return;
    }
    let dir = tempfile::tempdir().expect("temp git repo");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    let git = |args: &[&str]| {
        fallow_engine::git_fixture::fixture_git(&root, args);
    };
    git(&["init", "-q"]);
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"gate-test","main":"src/app.tsx"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("src/app.tsx"),
        "export function App() { return <div />; }\n",
    )
    .expect("write base app");
    git(&["add", "."]);
    git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"]);

    std::fs::write(
        root.join("src/app.tsx"),
        "export function App(props: { html: string }) {\n  return <div dangerouslySetInnerHTML={{ __html: props.html }} />;\n}\n",
    )
    .expect("write head app");
    git(&["add", "."]);
    git(&[
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "add sink",
    ]);

    let gate_opts = |format| {
        let mut opts = run_opts(&root, format, false);
        opts.flags.insert(SecurityFlags::CANDIDATES);
        opts.gate = Some(SecurityGateMode::New);
        opts.changed_since = Some("HEAD~1");
        opts
    };

    let (json_text, json_code) =
        crate::report::sink::capture(|| run(&gate_opts(OutputFormat::Json)));
    assert_eq!(json_code, ExitCode::from(8));
    let saved = root.join("security-gate.json");
    std::fs::write(&saved, &json_text).expect("write saved json");

    for format in [OutputFormat::GithubAnnotations, OutputFormat::GithubSummary] {
        let (direct, code) = crate::report::sink::capture(|| run(&gate_opts(format)));
        assert_eq!(code, ExitCode::from(8), "{format:?} must preserve exit 8");
        let (replayed, replay_code) = crate::report::sink::capture(|| {
            crate::cli_report::run_report(
                &saved,
                format,
                &root,
                crate::runtime_support::ConfigFlags::default(),
                true,
                None,
            )
        });
        assert_eq!(replay_code, ExitCode::SUCCESS);
        assert_eq!(direct, replayed, "{format:?} must match report --from");
        assert!(
            direct.contains("Gates: failed security; stood down security-advisory."),
            "{format:?} must include failed security gate verdict: {direct}"
        );
    }
}
