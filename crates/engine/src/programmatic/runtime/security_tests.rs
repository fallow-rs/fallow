use super::survivors_input::load_candidate_map;
use super::testing::*;
use super::*;
use fallow_types::results::SecurityReachability;
#[test]
fn survivors_candidate_loader_preserves_validation_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");

    for contents in ["{}", r#"{"security_findings":{}}"#] {
        std::fs::write(&candidates, contents).expect("write candidates");
        let error = load_candidate_map(&candidates)
            .map(|_| ())
            .expect_err("invalid shape should fail");
        assert!(error.contains("security_findings array"));
    }

    std::fs::write(
        &candidates,
        r#"{"security_findings":[{"finding_id":"sec-a"}]}"#,
    )
    .expect("write malformed candidate");
    let malformed = load_candidate_map(&candidates)
        .map(|_| ())
        .expect_err("malformed finding should fail");
    assert!(malformed.contains("malformed security finding"));

    let finding = survivor_candidate_json(
        "sec-a",
        "src/a.ts",
        1,
        SecurityFindingKind::TaintedSink,
        Some("ssrf"),
    );
    std::fs::write(
        &candidates,
        serde_json::json!({
            "security_findings": [finding.clone(), finding]
        })
        .to_string(),
    )
    .expect("write duplicate candidates");
    let duplicate = load_candidate_map(&candidates)
        .map(|_| ())
        .expect_err("duplicate finding should fail");
    assert!(duplicate.contains("duplicate finding_id `sec-a`"));
}

#[test]
fn survivors_candidate_loader_keeps_findings_and_workspace_diagnostics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let root = Path::new("/proj/root");
    let diagnostic = fallow_config::WorkspaceDiagnostic::new(
        root,
        root.join("packages/orphan"),
        fallow_types::workspace::WorkspaceDiagnosticKind::UndeclaredWorkspace,
    );
    let first = survivor_candidate_json(
        "sec-a",
        "src/a.ts",
        1,
        SecurityFindingKind::TaintedSink,
        Some("ssrf"),
    );
    let second = survivor_candidate_json(
        "sec-b",
        "src/b.ts",
        2,
        SecurityFindingKind::TaintedSink,
        Some("xss"),
    );
    std::fs::write(
        &candidates,
        serde_json::json!({
            "security_findings": [second, first],
            "workspace_diagnostics": [diagnostic],
        })
        .to_string(),
    )
    .expect("write candidates");

    let input = load_candidate_map(&candidates).expect("valid candidates load");

    let loaded: Vec<_> = input
        .candidates
        .iter()
        .map(|(id, finding)| {
            (
                id.as_str(),
                serde_json::to_value(finding).expect("finding serializes"),
            )
        })
        .collect();
    assert_eq!(loaded, vec![("sec-a", first), ("sec-b", second)]);
    assert_eq!(
        serde_json::to_value(&input.workspace_diagnostics).expect("diagnostics serialize"),
        serde_json::json!([diagnostic]),
    );

    std::fs::write(&candidates, r#"{"security_findings":null}"#).expect("write null");
    let null_findings = load_candidate_map(&candidates)
        .map(|_| ())
        .expect_err("null findings should fail");
    assert!(null_findings.contains("security_findings array"));

    let mut empty_id = survivor_candidate_json(
        "",
        "src/a.ts",
        1,
        SecurityFindingKind::TaintedSink,
        Some("ssrf"),
    );
    empty_id["finding_id"] = serde_json::json!("");
    std::fs::write(
        &candidates,
        serde_json::json!({ "security_findings": [empty_id] }).to_string(),
    )
    .expect("write empty id");
    let empty = load_candidate_map(&candidates)
        .map(|_| ())
        .expect_err("empty finding_id should fail");
    assert!(empty.contains("empty finding_id"));
}

#[test]
fn unresolved_callee_sample_matches_full_stable_sort() {
    let root = Path::new("/project");
    let diagnostics: Vec<_> = (0..80u32)
            .map(|index| SecurityUnresolvedCalleeDiagnostic {
                path: if index < 40 {
                    if index % 2 == 0 {
                        root.join("src/./same.ts")
                    } else {
                        root.join("src/same.ts")
                    }
                } else if index % 2 == 0 {
                    root.join(format!("src/z{index}.ts"))
                } else {
                    PathBuf::from(format!("outside/z{index}.ts"))
                },
                line: 1,
                col: 0,
                reason: fallow_types::extract::SkippedSecurityCalleeReason::ComputedMember,
                expression_kind:
                    fallow_types::extract::SkippedSecurityCalleeExpressionKind::ComputedMemberExpression,
            })
            .collect();

    for len in [1, UNRESOLVED_CALLEE_SAMPLE_LIMIT, diagnostics.len()] {
        let input = &diagnostics[..len];
        let mut reference = input.to_vec();
        reference.sort_by(|a, b| {
            (&a.path, a.line, a.col, a.reason, a.expression_kind).cmp(&(
                &b.path,
                b.line,
                b.col,
                b.reason,
                b.expression_kind,
            ))
        });
        let expected: Vec<_> = reference
            .iter()
            .take(UNRESOLVED_CALLEE_SAMPLE_LIMIT)
            .map(|diagnostic| SecurityUnresolvedCalleeSample {
                path: relative_key(&diagnostic.path, root),
                line: diagnostic.line,
                col: diagnostic.col,
                reason: diagnostic.reason,
                expression_kind: diagnostic.expression_kind,
            })
            .collect();
        let actual = unresolved_callee_diagnostics(input, root)
            .expect("non-empty diagnostics")
            .sampled;

        assert_eq!(actual.len(), len.min(UNRESOLVED_CALLEE_SAMPLE_LIMIT));
        assert_eq!(
            serde_json::to_value(actual).expect("actual sample serializes"),
            serde_json::to_value(expected).expect("reference sample serializes")
        );
    }
}

#[test]
fn runtime_rank_promotes_hot_and_demotes_never_executed() {
    let root = Path::new("/proj/root");
    let mut findings = [
        tainted_with_runtime(root, Some(SecurityRuntimeState::NeverExecuted)),
        tainted_with_runtime(root, None),
        tainted_with_runtime(root, Some(SecurityRuntimeState::RuntimeHot)),
        tainted_with_runtime(root, Some(SecurityRuntimeState::CoverageUnavailable)),
    ];

    findings.sort_by_key(runtime_rank);

    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.runtime.as_ref().map(|runtime| runtime.state))
            .collect::<Vec<_>>(),
        vec![
            Some(SecurityRuntimeState::RuntimeHot),
            None,
            Some(SecurityRuntimeState::CoverageUnavailable),
            Some(SecurityRuntimeState::NeverExecuted),
        ]
    );
}

#[test]
fn severity_sort_orders_tiers_then_location() {
    let root = Path::new("/proj/root");
    let mut high = sample_finding(root);
    high.path = root.join("z.ts");
    high.severity = SecuritySeverity::High;
    let mut low = sample_finding(root);
    low.path = root.join("a.ts");
    low.severity = SecuritySeverity::Low;
    let mut medium_a = sample_finding(root);
    medium_a.path = root.join("a.ts");
    medium_a.severity = SecuritySeverity::Medium;
    medium_a.reachability = Some(fallow_types::results::SecurityReachability {
        reachable_from_entry: false,
        reachable_from_untrusted_source: true,
        taint_confidence: Some(TaintConfidence::ModuleLevel),
        untrusted_source_hop_count: Some(1),
        untrusted_source_trace: vec![],
        blast_radius: 10,
        crosses_boundary: false,
    });
    let mut medium_b = sample_finding(root);
    medium_b.path = root.join("b.ts");
    medium_b.severity = SecuritySeverity::Medium;
    medium_b.source_backed = true;
    medium_b.reachability = Some(fallow_types::results::SecurityReachability {
        reachable_from_entry: false,
        reachable_from_untrusted_source: true,
        taint_confidence: Some(TaintConfidence::ArgLevel),
        untrusted_source_hop_count: Some(0),
        untrusted_source_trace: vec![],
        blast_radius: 1,
        crosses_boundary: false,
    });
    let mut findings = vec![low, medium_b, high, medium_a];

    sort_by_security_severity(&mut findings);

    assert_eq!(
        findings
            .iter()
            .map(|finding| (finding.severity, finding.path.file_name().unwrap()))
            .collect::<Vec<_>>(),
        vec![
            (SecuritySeverity::High, std::ffi::OsStr::new("z.ts")),
            (SecuritySeverity::Medium, std::ffi::OsStr::new("b.ts")),
            (SecuritySeverity::Medium, std::ffi::OsStr::new("a.ts")),
            (SecuritySeverity::Low, std::ffi::OsStr::new("a.ts")),
        ]
    );
}

#[test]
fn reachability_key_includes_path_kind_and_category() {
    let root = Path::new("/proj/root");
    let mut leak = sample_finding(root);
    leak.reachability = Some(SecurityReachability {
        reachable_from_entry: true,
        reachable_from_untrusted_source: false,
        taint_confidence: None,
        untrusted_source_hop_count: None,
        untrusted_source_trace: vec![],
        blast_radius: 0,
        crosses_boundary: false,
    });
    let mut sink = leak.clone();
    sink.kind = SecurityFindingKind::TaintedSink;
    sink.category = Some("dangerous-html".to_owned());

    assert_eq!(
        security_reachability_key(&leak, root).as_deref(),
        Some("security-reach:src/app.tsx:client-server-leak:client-server-leak")
    );
    assert_eq!(
        security_reachability_key(&sink, root).as_deref(),
        Some("security-reach:src/app.tsx:tainted-sink:dangerous-html")
    );
}

#[test]
fn reachability_key_ignores_unreachable_findings() {
    let root = Path::new("/proj/root");
    let finding = sample_finding(root);

    assert!(security_reachability_key(&finding, root).is_none());
}

#[test]
fn relativize_keeps_path_when_outside_root() {
    let root = Path::new("/proj/root");
    let outside = Path::new("/elsewhere/file.ts");
    // Not under root: the original path is returned unchanged.
    assert_eq!(relativize(outside, root), outside.to_path_buf());
}

#[test]
fn relativize_finding_relativizes_anchor_and_every_hop() {
    let root = Path::new("/proj/root");
    let finding = relativize_finding(sample_finding(root), root);
    assert_eq!(
        finding.path.to_string_lossy().replace('\\', "/"),
        "src/app.tsx"
    );
    let hop_paths: Vec<String> = finding
        .trace
        .iter()
        .map(|h| h.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        hop_paths,
        vec!["src/app.tsx", "src/lib/util.ts", "src/lib/secret.ts"]
    );
}

#[test]
fn relativize_finding_relativizes_untrusted_source_trace() {
    let root = Path::new("/proj/root");
    let mut finding = sample_finding(root);
    add_untrusted_source_reachability(&mut finding, root);
    let finding = relativize_finding(finding, root);
    let reach = finding.reachability.as_ref().expect("reachability");
    let hop_paths: Vec<String> = reach
        .untrusted_source_trace
        .iter()
        .map(|h| h.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(hop_paths, vec!["src/routes/api.ts", "src/lib/sink.ts"]);
}

#[test]
fn file_scope_keeps_security_finding_when_anchor_matches() {
    let root = Path::new("/proj/root");
    let mut results = AnalysisResults::default();
    results.security_findings.push(sample_finding(root));

    filter_to_files(&mut results, root, &[PathBuf::from("src/app.tsx")]);

    assert_eq!(results.security_findings.len(), 1);
}

#[test]
fn file_scope_keeps_security_finding_when_trace_hop_matches() {
    let root = Path::new("/proj/root");
    let mut results = AnalysisResults::default();
    results.security_findings.push(sample_finding(root));

    filter_to_files(&mut results, root, &[PathBuf::from("src/lib/secret.ts")]);

    assert_eq!(results.security_findings.len(), 1);
}

#[test]
fn file_scope_drops_unrelated_security_finding() {
    let root = Path::new("/proj/root");
    let mut results = AnalysisResults::default();
    results.security_findings.push(sample_finding(root));

    filter_to_files(&mut results, root, &[PathBuf::from("src/other.ts")]);

    assert!(results.security_findings.is_empty());
}

#[test]
fn the_same_gate_can_report_or_enforce_in_one_process() {
    let dir = tempfile::tempdir().expect("tempdir");
    let patch = dir.path().join("change.diff");
    std::fs::write(
        &patch,
        "diff --git a/src/component.tsx b/src/component.tsx
--- a/src/component.tsx
+++ b/src/component.tsx
@@ -2,0 +3,1 @@
+  return <div dangerouslySetInnerHTML={{ __html: props.html }} />;
",
    )
    .expect("write patch");
    let mut options = SecurityOptions {
        analysis: AnalysisOptions {
            root: Some(
                PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"))
                    .join("../../tests/fixtures/security-dangerous-html"),
            ),
            threads: Some(1),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        flags: SecurityFlags::CANDIDATES,
        gate: Some(SecurityGateMode::New),
        ..SecurityOptions::default()
    };
    let Err(error) = run_security(&options) else {
        panic!("a gate without a comparison cannot pass")
    };
    assert_eq!(error.exit_code, 2);
    options.analysis.diff_file = Some(patch);
    for path in ["no-such-dir", "..", ""] {
        options.scope = Some(path.into());
        let Err(error) = run_security(&options) else {
            panic!("invalid scope {path:?} must not produce an empty pass");
        };
        assert_eq!(error.exit_code, 2);
        assert_eq!(error.code.as_deref(), Some("FALLOW_SECURITY_INPUT"));
    }
    options.scope = Some("src".into());
    for (report_only, code) in [(true, 0), (false, 8)] {
        options.flags = options
            .flags
            .with_value(SecurityFlags::REPORT_ONLY, report_only);
        let run = run_security(&options).expect("security report");
        assert_eq!(run.exit_code, code);
        assert_eq!(run.output.security_findings.len(), 1);
        let gates = run.output.gate_outcomes.expect("gate outcomes");
        let gate = gates.get(&GateName::Security).expect("security gate");
        assert_eq!(gate.status, GateStatus::Fail);
        assert_eq!(gate.enforced, !report_only);
        assert_eq!(
            gates
                .get(&GateName::SecurityAdvisory)
                .expect("advisory")
                .status,
            GateStatus::Skipped
        );
    }
}
