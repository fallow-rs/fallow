use super::*;
use crate::report::grouping;
use crate::report::test_helpers::sample_results;
use fallow_config::RulesConfig;
use fallow_engine::duplication::EngineCloneMetadata;
use fallow_output::{
    CodeClimateAnnotationField, annotate_codeclimate_findings, codeclimate_findings_to_value,
};
use fallow_types::output_dead_code::*;
use fallow_types::results::*;
use std::path::PathBuf;

fn current_dead_code_section() -> serde_json::Value {
    let mut section =
        serde_json::to_value(AnalysisResults::default()).expect("serialize analysis results");
    section["schema_version"] = serde_json::json!(fallow_output::wire::render_version("dead-code"));
    section["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    section["elapsed_ms"] = serde_json::json!(0);
    section["total_findings"] = serde_json::json!(0);
    section["summary"] = serde_json::json!({});
    section
}

fn current_audit_envelope(dead_code: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "schema_version": fallow_output::wire::render_version("audit"),
        "version": env!("CARGO_PKG_VERSION"),
        "command": "audit",
        "verdict": "pass",
        "changed_files_count": 0,
        "base_ref": "main",
        "elapsed_ms": 0,
        "summary": {
            "dead_code_findings": 0,
            "dead_code_has_errors": false,
            "complexity_findings": 0,
            "duplication_clone_groups": 0
        },
        "attribution": {
            "gate": "new-only",
            "dead_code_introduced": 0,
            "dead_code_inherited": 0,
            "complexity_introduced": 0,
            "complexity_inherited": 0,
            "duplication_introduced": 0,
            "duplication_inherited": 0,
            "styling_introduced": 0,
            "styling_inherited": 0,
            "duplication_demoted": 0
        },
        "dead_code": dead_code
    })
}

#[test]
fn stored_dead_code_envelope_renders_codeclimate_without_analysis() {
    let envelope = serde_json::json!({
        "kind": "dead-code",
        "unused_files": [{ "path": "src/dead.ts" }]
    });

    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    for version in [None, Some(9)] {
        let mut input = envelope.clone();
        if let Some(version) = version {
            input["schema_version"] = version.into();
        }
        let cc_rows = envelope_codeclimate_findings(EnvelopeKind::DeadCode, &input, root);
        assert_eq!(cc_rows.len(), 1);
        assert_eq!(cc_rows[0].check_name, "fallow/unused-file");
        assert_eq!(cc_rows[0].location.path, "src/dead.ts");
        assert_eq!(cc_rows[0].location.lines.begin, 1);
    }
}

/// A saved report reaches CodeClimate through the annotation path, which must
/// keep the anchor line of a re-export cycle and fall back to line 1 without it.
#[test]
fn stored_re_export_cycle_keeps_its_anchor_line() {
    let envelope = serde_json::json!({
        "kind": "dead-code",
        "re_export_cycles": [
            { "files": ["src/a.ts", "src/b.ts"], "kind": "multi-node", "line": 3, "col": 2 },
            { "files": ["src/self.ts"], "kind": "self-loop", "line": 0, "col": 0 },
        ]
    });

    let cc_rows = envelope_codeclimate_findings(EnvelopeKind::DeadCode, &envelope, Path::new("."));
    let begins: Vec<(&str, u32)> = cc_rows
        .iter()
        .map(|cc_row| (cc_row.location.path.as_str(), cc_row.location.lines.begin))
        .collect();
    assert_eq!(begins, [("src/a.ts", 3), ("src/self.ts", 1)]);
}

#[test]
fn malformed_current_dead_code_envelope_does_not_fall_back_to_partial_findings() {
    let envelope = serde_json::json!({
        "kind": "dead-code",
        "schema_version": fallow_output::wire::render_version("dead-code"),
        "version": env!("CARGO_PKG_VERSION"),
        "elapsed_ms": 0,
        "total_findings": 1,
        "summary": {},
        "unused_files": [{ "path": "src/dead.ts" }],
        "unused_exports": "invalid"
    });
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");

    let error = envelope_codeclimate_findings_with_config(
        EnvelopeKind::DeadCode,
        &envelope,
        root,
        crate::runtime_support::ConfigFlags::default(),
        None,
    )
    .expect_err("current malformed envelope must fail closed");
    assert!(error.contains("incompatible with this Fallow version"));
}

#[test]
fn current_dead_code_envelope_rejects_an_inconsistent_finding_total() {
    let mut envelope =
        serde_json::to_value(AnalysisResults::default()).expect("serialize empty analysis results");
    envelope["schema_version"] =
        serde_json::json!(fallow_output::wire::render_version("dead-code"));
    envelope["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    envelope["elapsed_ms"] = serde_json::json!(0);
    envelope["total_findings"] = serde_json::json!(1);
    envelope["summary"] = serde_json::json!({});

    let error = envelope_codeclimate_findings_with_config(
        EnvelopeKind::DeadCode,
        &envelope,
        Path::new("/project"),
        crate::runtime_support::ConfigFlags::default(),
        None,
    )
    .expect_err("inconsistent current finding total must fail closed");
    assert_eq!(
        error,
        "saved dead-code envelope declares 1 findings but contains 0"
    );
}

#[test]
fn prior_strict_schemas_preserve_validation_and_block_partial_fallback() {
    for (kind, versions) in [
        (EnvelopeKind::DeadCode, [10, 11]),
        (EnvelopeKind::Architecture, [1, 2]),
    ] {
        for version in versions {
            let mut envelope = current_dead_code_section();
            envelope["schema_version"] = version.into();
            envelope["unused_files"] =
                serde_json::json!([{"path": "src/unused.ts", "actions": []}]);
            envelope["total_findings"] = 1.into();
            let render = |value: &serde_json::Value| {
                envelope_codeclimate_findings_with_config(
                    kind,
                    value,
                    Path::new("/project"),
                    crate::runtime_support::ConfigFlags::default(),
                    None,
                )
            };
            let cc_rows = render(&envelope).expect("valid supported schema");
            assert_eq!(cc_rows[0].check_name, "fallow/unused-file");
            assert_eq!(cc_rows[0].location.path, "src/unused.ts");
            let mut corrupt = envelope.clone();
            corrupt["total_findings"] = 3.into();
            assert!(
                render(&corrupt).is_err(),
                "{kind:?} version {version} corrupt total"
            );
            let mut corrupt = envelope;
            corrupt["unused_exports"] = "invalid".into();
            assert!(
                render(&corrupt).is_err(),
                "{kind:?} version {version} partial fallback"
            );
        }
    }
}

#[test]
fn current_parents_accept_prior_check_schema_but_reject_older_child_shapes() {
    let current = fallow_output::wire::render_version("dead-code");
    for version in [10, current - 1, current, 9, current + 1] {
        let mut section = current_dead_code_section();
        section["schema_version"] = version.into();
        section["unused_files"] = serde_json::json!([{"path": "src/unused.ts", "actions": []}]);
        section["total_findings"] = 1.into();
        let combined = serde_json::json!({
            "schema_version": fallow_output::wire::render_version("combined"),
            "version": env!("CARGO_PKG_VERSION"), "elapsed_ms": 0, "check": section.clone()
        });
        for (kind, envelope) in [
            (EnvelopeKind::Combined, combined),
            (EnvelopeKind::Audit, current_audit_envelope(&section)),
        ] {
            let result = envelope_codeclimate_findings_with_config(
                kind,
                &envelope,
                Path::new("/project"),
                crate::runtime_support::ConfigFlags::default(),
                None,
            );
            if (10..=current).contains(&version) {
                assert_eq!(
                    result.expect("supported prior child schema")[0].check_name,
                    "fallow/unused-file"
                );
            } else {
                assert!(result.is_err(), "older/future child version {version}");
            }
        }
    }
}

#[test]
fn current_parent_envelopes_reject_truncated_dead_code_sections() {
    let mut truncated = current_dead_code_section();
    truncated
        .as_object_mut()
        .expect("dead-code object")
        .remove("summary");

    let combined = serde_json::json!({
        "schema_version": fallow_output::wire::render_version("combined"),
        "version": env!("CARGO_PKG_VERSION"),
        "elapsed_ms": 0,
        "check": truncated.clone()
    });
    let audit = current_audit_envelope(&truncated);

    for (kind, pointer, envelope) in [
        (EnvelopeKind::Combined, "/check", combined),
        (EnvelopeKind::Audit, "/dead_code", audit),
    ] {
        let error = validate_saved_schema(kind, &envelope)
            .expect_err("truncated current child envelope must fail closed");
        assert!(error.contains(&format!("section `{pointer}`")), "{error}");
        assert!(
            error.contains("missing required field `summary`"),
            "{error}"
        );
    }
}

#[test]
fn current_parent_envelopes_reject_malformed_analysis_payloads() {
    let combined = serde_json::json!({
        "schema_version": fallow_output::wire::render_version("combined"),
        "version": env!("CARGO_PKG_VERSION"),
        "elapsed_ms": 0,
        "health": { "findings": "invalid", "summary": {} }
    });
    let mut audit = current_audit_envelope(&current_dead_code_section());
    audit["duplication"] = serde_json::json!({
        "clone_groups": [],
        "clone_families": [],
        "stats": "invalid"
    });

    for (kind, pointer, envelope) in [
        (EnvelopeKind::Combined, "/health", combined),
        (EnvelopeKind::Audit, "/duplication", audit),
    ] {
        let error = validate_saved_schema(kind, &envelope)
            .expect_err("malformed current child payload must fail closed");
        assert!(error.contains(&format!("section `{pointer}`")), "{error}");
    }
}

#[test]
fn current_parent_envelopes_accept_null_optional_sections() {
    let combined = serde_json::json!({
        "schema_version": fallow_output::wire::render_version("combined"),
        "version": env!("CARGO_PKG_VERSION"),
        "elapsed_ms": 0,
        "check": null,
        "duplication": null,
        "health": null
    });

    validate_saved_schema(EnvelopeKind::Combined, &combined)
        .expect("null optional sections are valid");
    let cc_rows = saved_native_codeclimate_findings(
        EnvelopeKind::Combined,
        &combined,
        Path::new("/project"),
        crate::runtime_support::ConfigFlags::default(),
        None,
    )
    .expect("null optional sections render empty");
    assert!(cc_rows.is_empty());
}

#[test]
fn current_envelope_rejects_malformed_type_aware_metadata() {
    let mut envelope = current_dead_code_section();
    envelope["_meta"] = serde_json::json!({
        "type_aware": {
            "required_completeness": "complete",
            "queries": "not-an-array"
        }
    });

    let error = validate_saved_schema(EnvelopeKind::DeadCode, &envelope)
        .expect_err("malformed current type-aware metadata must fail closed");
    assert!(error.contains("saved type-aware metadata at `/_meta/type_aware`"));
}

#[test]
fn every_current_saved_analysis_envelope_requires_its_root_header() {
    for (kind, schema_version) in [
        (
            EnvelopeKind::DeadCode,
            fallow_output::wire::render_version("dead-code"),
        ),
        (
            EnvelopeKind::Duplication,
            fallow_output::wire::render_version("duplication"),
        ),
        (
            EnvelopeKind::Health,
            fallow_output::wire::render_version("health"),
        ),
        (
            EnvelopeKind::Audit,
            fallow_output::wire::render_version("audit"),
        ),
        (
            EnvelopeKind::Combined,
            fallow_output::wire::render_version("combined"),
        ),
    ] {
        let error = validate_saved_schema(
            kind,
            &serde_json::json!({ "schema_version": schema_version }),
        )
        .expect_err("current envelope without its root header must fail closed");
        assert_eq!(
            error,
            format!(
                "saved {} envelope is missing required field `version`",
                envelope_kind_label(kind)
            )
        );
    }
}

#[test]
fn saved_fix_envelope_preserves_empty_codeclimate_compatibility() {
    let cc_rows = envelope_codeclimate_findings_with_config(
        EnvelopeKind::Fix,
        &serde_json::json!({ "actions": [] }),
        Path::new("/project"),
        crate::runtime_support::ConfigFlags::default(),
        None,
    )
    .expect("saved fix CodeClimate compatibility");
    assert!(cc_rows.is_empty());
}

#[test]
fn stored_codeclimate_uses_native_health_categories() {
    assert_eq!(
        native_category("fallow/high-cyclomatic-complexity"),
        "Complexity"
    );
    assert_eq!(native_category("fallow/css-selector-complexity"), "Style");
    assert_eq!(native_category("fallow/untested-file"), "Coverage");
    assert_eq!(
        native_category("fallow/runtime-coverage-unavailable"),
        "Bug Risk"
    );
    assert_eq!(
        native_category("fallow/coverage-intelligence-review"),
        "Bug Risk"
    );
}

#[test]
fn stored_health_codeclimate_preserves_runtime_and_intelligence_contracts() {
    let envelope = serde_json::json!({
        "kind": "health",
        "summary": {},
        "findings": [],
        "runtime_coverage": {
            "findings": [{
                "path": "src/cold.ts",
                "function": "cold",
                "line": 7,
                "verdict": "safe_to_delete",
                "invocations": 0,
                "confidence": "high",
                "evidence": {
                    "static_status": "unused",
                    "test_coverage": "not_covered",
                    "v8_tracking": "tracked"
                },
                "actions": []
            }]
        },
        "coverage_intelligence": {
            "findings": [{
                "id": "fallow:coverage-intel:test",
                "path": "src/risky.ts",
                "identity": "risky",
                "line": 11,
                "verdict": "risky-change-detected",
                "recommendation": "add-test-or-split-before-merge"
            }]
        }
    });

    let cc_rows =
        envelope_codeclimate_findings(EnvelopeKind::Health, &envelope, Path::new("/project"));
    let runtime = cc_rows
        .iter()
        .find(|cc_row| cc_row.check_name == "fallow/runtime-safe-to-delete")
        .expect("runtime finding");
    let intelligence = cc_rows
        .iter()
        .find(|cc_row| cc_row.check_name == "fallow/coverage-intelligence-risky-change")
        .expect("coverage intelligence finding");

    assert_eq!(runtime.severity, CodeClimateSeverity::Critical);
    assert_eq!(intelligence.severity, CodeClimateSeverity::Major);
}

#[test]
fn stored_codeclimate_preserves_native_unused_file_contract() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        root.path().join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .expect("write config");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: root.path().join("src/dead.ts"),
        }));
    let rules = RulesConfig {
        unused_files: Severity::Warn,
        ..RulesConfig::default()
    };
    let direct = fallow_output::build_dead_code_codeclimate(&results, root.path(), &rules);
    let mut envelope = serde_json::to_value(&results).expect("serialize results");
    envelope["kind"] = serde_json::json!("dead-code");
    envelope["unused_files"][0]["path"] = serde_json::json!("src/dead.ts");

    let saved = envelope_codeclimate_findings(EnvelopeKind::DeadCode, &envelope, root.path());

    assert_eq!(
        codeclimate_findings_to_value(&saved),
        codeclimate_findings_to_value(&direct)
    );
}

#[test]
fn stored_grouped_dead_code_preserves_native_owner_contract() {
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("CODEOWNERS"), "src/* @frontend\n").expect("write CODEOWNERS");
    let resolver = OwnershipResolver::Owner(
        crate::codeowners::CodeOwners::load(root.path(), None).expect("load CODEOWNERS"),
    );
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: root.path().join("src/button.ts"),
            export_name: "legacyButton".to_string(),
            is_type_only: false,
            line: 4,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let rules = RulesConfig::default();
    let mut direct = fallow_output::build_dead_code_codeclimate(&results, root.path(), &rules);
    annotate_codeclimate_findings(&mut direct, CodeClimateAnnotationField::Owner, |path| {
        grouping::resolve_owner(Path::new(path), Path::new(""), &resolver)
    });
    let mut envelope = serde_json::to_value(&results).expect("serialize results");
    envelope["kind"] = serde_json::json!("dead-code");
    fallow_output::strip_root_prefix(&mut envelope, &format!("{}/", root.path().display()));

    let saved = envelope_codeclimate_findings_with_config(
        EnvelopeKind::DeadCode,
        &envelope,
        root.path(),
        crate::runtime_support::ConfigFlags::default(),
        Some(&resolver),
    )
    .expect("saved envelope should reconstruct");

    assert_eq!(
        codeclimate_findings_to_value(&saved),
        codeclimate_findings_to_value(&direct)
    );
    assert_eq!(saved[0].owner.as_deref(), Some("@frontend"));
}

#[test]
fn stored_codeclimate_path_is_rebased_once_at_emit_boundary() {
    let envelope = serde_json::json!({
        "kind": "dead-code",
        "unused_files": [{ "path": "src/dead.ts" }]
    });
    let root = PathBuf::from("/project/packages/app");

    let mut cc_rows = envelope_codeclimate_findings(EnvelopeKind::DeadCode, &envelope, &root);
    assert_eq!(cc_rows[0].location.path, "src/dead.ts");

    cc_rows[0].location.path =
        fallow_output::apply_path_prefix("packages/app", &cc_rows[0].location.path);
    assert_eq!(cc_rows[0].location.path, "packages/app/src/dead.ts");
}

#[test]
fn stored_dead_code_codeclimate_covers_native_findings() {
    let root = PathBuf::from("/project");
    let results = sample_results(&root);
    let rules = RulesConfig::default();
    let direct = fallow_output::build_dead_code_codeclimate(&results, &root, &rules);
    let mut envelope = serde_json::to_value(&results).expect("serialize results");
    envelope["kind"] = serde_json::json!("dead-code");
    fallow_output::strip_root_prefix(&mut envelope, "/project/");
    let _: AnalysisResults =
        serde_json::from_value(envelope.clone()).expect("saved dead-code envelope round-trip");

    let saved = envelope_codeclimate_findings(EnvelopeKind::DeadCode, &envelope, &root);
    assert_eq!(
        codeclimate_findings_to_value(&saved),
        codeclimate_findings_to_value(&direct)
    );
}

#[test]
fn codeclimate_missing_suppression_reason_uses_reason_rule_severity() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results.stale_suppressions.push(StaleSuppression {
        finding_id: None,
        path: root.join("src/file.ts"),
        line: 1,
        col: 0,
        origin: SuppressionOrigin::Comment {
            finding_kind: Some("unused-exports".to_string()),
            reason: None,
            is_file_level: false,
            is_range: false,
            kind_known: true,
        },
        missing_reason: true,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(true),
        effective_severity: None,
    });
    let rules = RulesConfig {
        stale_suppressions: Severity::Off,
        require_suppression_reason: Severity::Error,
        ..Default::default()
    };

    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));

    assert_eq!(output[0]["check_name"], "fallow/missing-suppression-reason");
    assert_eq!(output[0]["severity"], "major");
}

#[test]
fn codeclimate_stale_and_missing_suppression_have_distinct_identities() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    let origin = SuppressionOrigin::Comment {
        finding_kind: Some("unused-exports".to_string()),
        reason: None,
        is_file_level: false,
        is_range: false,
        kind_known: true,
    };
    results.stale_suppressions.push(StaleSuppression {
        finding_id: None,
        path: root.join("src/file.ts"),
        line: 1,
        col: 0,
        origin: origin.clone(),
        missing_reason: false,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(false),
        effective_severity: None,
    });
    results.stale_suppressions.push(StaleSuppression {
        finding_id: None,
        path: root.join("src/file.ts"),
        line: 1,
        col: 0,
        origin,
        missing_reason: true,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(true),
        effective_severity: None,
    });
    let rules = RulesConfig {
        stale_suppressions: Severity::Warn,
        require_suppression_reason: Severity::Error,
        ..Default::default()
    };

    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));

    assert_eq!(output[0]["check_name"], "fallow/stale-suppression");
    assert_eq!(output[1]["check_name"], "fallow/missing-suppression-reason");
    assert_ne!(output[0]["fingerprint"], output[1]["fingerprint"]);
}

#[test]
fn codeclimate_unused_file_severity_follows_rules() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: root.join("src/dead.ts"),
        }));

    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["severity"], "minor");

    let rules = RulesConfig {
        unused_files: Severity::Error,
        ..RulesConfig::default()
    };
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["severity"], "major");
}

#[test]
fn codeclimate_re_export_label_in_description() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: root.join("src/index.ts"),
            export_name: "reExported".to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: true,
            deprecated: false,
            deprecated_reason: None,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("Re-export"));
}

#[test]
fn codeclimate_unlisted_dep_one_finding_per_import_site() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unlisted_dependencies
        .push(UnlistedDependencyFinding::with_actions(
            UnlistedDependency {
                package_name: "chalk".to_string(),
                imported_from: vec![
                    ImportSite {
                        path: root.join("src/a.ts"),
                        line: 1,
                        col: 0,
                    },
                    ImportSite {
                        path: root.join("src/b.ts"),
                        line: 5,
                        col: 0,
                    },
                ],
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let arr = output.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["check_name"], "fallow/unlisted-dependency");
    assert_eq!(arr[1]["check_name"], "fallow/unlisted-dependency");
}

#[test]
fn codeclimate_duplicate_export_one_finding_per_location() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .duplicate_exports
        .push(DuplicateExportFinding::with_actions(DuplicateExport {
            export_name: "Config".to_string(),
            locations: vec![
                DuplicateLocation {
                    path: root.join("src/a.ts"),
                    line: 10,
                    col: 0,
                },
                DuplicateLocation {
                    path: root.join("src/b.ts"),
                    line: 20,
                    col: 0,
                },
                DuplicateLocation {
                    path: root.join("src/c.ts"),
                    line: 30,
                    col: 0,
                },
            ],
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let arr = output.as_array().unwrap();
    assert_eq!(arr.len(), 3);
}

#[test]
fn codeclimate_circular_dep_emits_chain_in_description() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![root.join("src/a.ts"), root.join("src/b.ts")],
                length: 2,
                line: 3,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("Circular dependency"));
    assert!(desc.contains("src/a.ts"));
    assert!(desc.contains("src/b.ts"));
}

#[test]
fn codeclimate_fingerprints_are_unique() {
    let root = PathBuf::from("/project");
    let results = sample_results(&root);
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));

    let mut fps: Vec<&str> = output
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["fingerprint"].as_str().unwrap())
        .collect();
    let original_len = fps.len();
    fps.sort_unstable();
    fps.dedup();
    assert_eq!(fps.len(), original_len, "fingerprints should be unique");
}

#[test]
fn codeclimate_type_only_dep_has_correct_check_name() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .type_only_dependencies
        .push(TypeOnlyDependencyFinding::with_actions(
            TypeOnlyDependency {
                package_name: "zod".to_string(),
                path: root.join("package.json"),
                line: 8,
                declared_and_imported_in: Vec::new(),
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/type-only-dependency");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("zod"));
    assert!(desc.contains("type-only"));
}

#[test]
fn codeclimate_dep_with_zero_line_omits_line_number() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_dependencies
        .push(UnusedDependencyFinding::with_actions(UnusedDependency {
            package_name: "lodash".to_string(),
            location: DependencyLocation::Dependencies,
            path: root.join("package.json"),
            line: 0,
            used_in_workspaces: Vec::new(),
            declared_and_imported_in: Vec::new(),
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["location"]["lines"]["begin"], 1);
}

/// Production mode can turn a rule off and return an empty findings slice.
/// The CodeClimate helpers must check that slice before they map its severity.
/// `Severity::Off` has no CodeClimate equivalent.
#[test]
fn build_codeclimate_with_off_severity_and_empty_findings_does_not_panic() {
    let root = PathBuf::from("/project");
    let results = AnalysisResults::default();
    let rules = RulesConfig {
        unused_dependencies: Severity::Off,
        unused_dev_dependencies: Severity::Off,
        unused_optional_dependencies: Severity::Off,
        unused_exports: Severity::Off,
        unused_types: Severity::Off,
        unused_enum_members: Severity::Off,
        unused_class_members: Severity::Off,
        ..RulesConfig::default()
    };
    let cc_rows = fallow_output::build_dead_code_codeclimate(&results, &root, &rules);
    assert!(cc_rows.is_empty());
}

#[test]
fn health_codeclimate_includes_coverage_gaps() {
    use fallow_output::*;

    let root = PathBuf::from("/project");
    let report = HealthReport {
        summary: HealthSummary {
            files_analyzed: 10,
            functions_analyzed: 50,
            ..Default::default()
        },
        coverage_gaps: Some(CoverageGaps {
            summary: CoverageGapSummary {
                runtime_files: 2,
                covered_files: 0,
                file_coverage_pct: 0.0,
                untested_files: 1,
                untested_exports: 1,
                mocked_seams: 0,
            },
            files: vec![UntestedFileFinding::with_actions(
                UntestedFile {
                    path: root.join("src/app.ts"),
                    value_export_count: 2,
                },
                &root,
            )],
            exports: vec![UntestedExportFinding::with_actions(
                UntestedExport {
                    path: root.join("src/app.ts"),
                    export_name: "loader".into(),
                    line: 12,
                    col: 4,
                },
                &root,
            )],
            mocked_seams: Vec::new(),
        }),
        ..Default::default()
    };

    let output =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = output.as_array().unwrap();
    assert_eq!(cc_rows.len(), 2);
    assert_eq!(cc_rows[0]["check_name"], "fallow/untested-file");
    assert_eq!(cc_rows[0]["categories"][0], "Coverage");
    assert_eq!(cc_rows[0]["location"]["path"], "src/app.ts");
    assert_eq!(cc_rows[1]["check_name"], "fallow/untested-export");
    assert_eq!(cc_rows[1]["location"]["lines"]["begin"], 12);
    assert!(
        cc_rows[1]["description"]
            .as_str()
            .unwrap()
            .contains("loader")
    );
}

#[test]
fn health_codeclimate_includes_coverage_intelligence_finding() {
    use fallow_output::{
        CoverageIntelligenceAction, CoverageIntelligenceConfidence, CoverageIntelligenceEvidence,
        CoverageIntelligenceFinding, CoverageIntelligenceMatchConfidence,
        CoverageIntelligenceRecommendation, CoverageIntelligenceReport,
        CoverageIntelligenceSchemaVersion, CoverageIntelligenceSignal, CoverageIntelligenceSummary,
        CoverageIntelligenceVerdict, HealthReport, HealthSummary,
    };

    let root = PathBuf::from("/project");
    let report = HealthReport {
        summary: HealthSummary {
            files_analyzed: 10,
            functions_analyzed: 50,
            ..Default::default()
        },
        coverage_intelligence: Some(CoverageIntelligenceReport {
            schema_version: CoverageIntelligenceSchemaVersion::V1,
            verdict: CoverageIntelligenceVerdict::HighConfidenceDelete,
            summary: CoverageIntelligenceSummary {
                findings: 1,
                high_confidence_deletes: 1,
                ..Default::default()
            },
            findings: vec![CoverageIntelligenceFinding {
                id: "fallow:coverage-intel:abc123".to_owned(),
                path: root.join("src/dead.ts"),
                identity: Some("deadPath".to_owned()),
                line: 9,
                verdict: CoverageIntelligenceVerdict::HighConfidenceDelete,
                signals: vec![CoverageIntelligenceSignal::RuntimeCold],
                recommendation: CoverageIntelligenceRecommendation::DeleteAfterConfirmingOwner,
                confidence: CoverageIntelligenceConfidence::High,
                related_ids: vec!["fallow:prod:deadbeef".to_owned()],
                evidence: CoverageIntelligenceEvidence {
                    match_confidence: CoverageIntelligenceMatchConfidence::Direct,
                    ..Default::default()
                },
                actions: vec![CoverageIntelligenceAction {
                    kind: "delete-after-confirming-owner".to_owned(),
                    description: "Confirm ownership".to_owned(),
                    auto_fixable: false,
                }],
            }],
        }),
        ..Default::default()
    };

    let output =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = output.as_array().unwrap();
    assert_eq!(cc_rows.len(), 1);
    assert_eq!(
        cc_rows[0]["check_name"],
        "fallow/coverage-intelligence-delete"
    );
    assert!(!cc_rows[0]["fingerprint"].as_str().unwrap().is_empty());
    assert_eq!(cc_rows[0]["location"]["path"], "src/dead.ts");
    assert!(
        cc_rows[0]["description"]
            .as_str()
            .unwrap()
            .contains("deadPath")
    );
}

#[test]
fn health_codeclimate_skips_summary_only_coverage_intelligence() {
    use fallow_output::{
        CoverageIntelligenceReport, CoverageIntelligenceSchemaVersion, CoverageIntelligenceSummary,
        CoverageIntelligenceVerdict, HealthReport,
    };

    let root = PathBuf::from("/project");
    let report = HealthReport {
        coverage_intelligence: Some(CoverageIntelligenceReport {
            schema_version: CoverageIntelligenceSchemaVersion::V1,
            verdict: CoverageIntelligenceVerdict::Clean,
            summary: CoverageIntelligenceSummary {
                skipped_ambiguous_matches: 2,
                ..Default::default()
            },
            findings: vec![],
        }),
        ..Default::default()
    };

    let cc_rows = fallow_output::build_health_codeclimate(&report, &root);
    assert!(cc_rows.is_empty());
}

#[test]
fn health_codeclimate_crap_only_uses_crap_check_name() {
    use fallow_output::{ComplexityViolation, FindingSeverity, HealthReport, HealthSummary};
    let root = PathBuf::from("/project");
    let report = HealthReport {
        findings: vec![
            ComplexityViolation {
                path: root.join("src/untested.ts"),
                name: "risky".to_string(),
                line: 7,
                col: 0,
                cyclomatic: 10,
                cognitive: 10,
                line_count: 20,
                param_count: 1,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: fallow_output::ExceededThreshold::Crap,
                effective_severity: None,
                severity: FindingSeverity::High,
                crap: Some(60.0),
                mutation: None,
                coverage_pct: Some(25.0),
                ..Default::default()
            }
            .into(),
        ],
        summary: HealthSummary {
            functions_analyzed: 10,
            functions_above_threshold: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows[0]["check_name"], "fallow/high-crap-score");
    assert_eq!(cc_rows[0]["severity"], "major");
    let description = cc_rows[0]["description"].as_str().unwrap();
    assert!(description.contains("CRAP score"), "desc: {description}");
    assert!(description.contains("coverage 25%"), "desc: {description}");
}

// ---------------------------------------------------------------------------
// complexity description: Both / Cyclomatic / Cognitive / All thresholds
// ---------------------------------------------------------------------------

#[test]
fn complexity_description_both_threshold_exceeded() {
    use fallow_output::{ComplexityViolation, ExceededThreshold, FindingSeverity};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        findings: vec![
            ComplexityViolation {
                path: root.join("src/fn.ts"),
                name: "bothFn".to_string(),
                line: 1,
                col: 0,
                cyclomatic: 25,
                cognitive: 20,
                line_count: 50,
                param_count: 2,
                exceeded: ExceededThreshold::Both,
                effective_severity: None,
                severity: FindingSeverity::High,
                crap: None,
                contributions: vec![],
                ..Default::default()
            }
            .into(),
        ],
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(
        cc_rows[0]["check_name"],
        "fallow/high-cyclomatic-complexity"
    );
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("cyclomatic complexity"), "desc: {desc}");
    assert!(desc.contains("cognitive complexity"), "desc: {desc}");
}

#[test]
fn complexity_description_cyclomatic_only() {
    use fallow_output::{ComplexityViolation, ExceededThreshold, FindingSeverity};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        findings: vec![
            ComplexityViolation {
                path: root.join("src/fn.ts"),
                name: "cycFn".to_string(),
                line: 1,
                col: 0,
                cyclomatic: 25,
                cognitive: 5,
                line_count: 30,
                param_count: 1,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: ExceededThreshold::Cyclomatic,
                effective_severity: None,
                severity: FindingSeverity::High,
                crap: None,
                mutation: None,
                coverage_pct: None,
                coverage_tier: None,
                coverage_source: None,
                inherited_from: None,
                component_rollup: None,
                contributions: vec![],
                ..Default::default()
            }
            .into(),
        ],
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(
        cc_rows[0]["check_name"],
        "fallow/high-cyclomatic-complexity"
    );
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("cyclomatic complexity"), "desc: {desc}");
    assert!(
        !desc.contains("cognitive"),
        "desc should not mention cognitive: {desc}"
    );
}

#[test]
fn complexity_description_cognitive_only() {
    use fallow_output::{ComplexityViolation, ExceededThreshold, FindingSeverity};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        findings: vec![
            ComplexityViolation {
                path: root.join("src/fn.ts"),
                name: "cogFn".to_string(),
                line: 1,
                col: 0,
                cyclomatic: 5,
                cognitive: 30,
                line_count: 30,
                param_count: 1,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: ExceededThreshold::Cognitive,
                effective_severity: None,
                severity: FindingSeverity::High,
                crap: None,
                mutation: None,
                coverage_pct: None,
                coverage_tier: None,
                coverage_source: None,
                inherited_from: None,
                component_rollup: None,
                contributions: vec![],
                ..Default::default()
            }
            .into(),
        ],
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows[0]["check_name"], "fallow/high-cognitive-complexity");
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("cognitive complexity"), "desc: {desc}");
    assert!(!desc.contains("cyclomatic"), "desc: {desc}");
}

#[test]
fn complexity_description_all_threshold_crap_no_coverage() {
    use fallow_output::{ComplexityViolation, ExceededThreshold, FindingSeverity};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        findings: vec![
            ComplexityViolation {
                path: root.join("src/fn.ts"),
                name: "allFn".to_string(),
                line: 1,
                col: 0,
                cyclomatic: 30,
                cognitive: 20,
                line_count: 80,
                param_count: 2,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: ExceededThreshold::All,
                effective_severity: None,
                severity: FindingSeverity::Critical,
                crap: Some(110.0),
                mutation: None,
                coverage_pct: None,
                coverage_tier: None,
                coverage_source: None,
                inherited_from: None,
                component_rollup: None,
                contributions: vec![],
                ..Default::default()
            }
            .into(),
        ],
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows[0]["check_name"], "fallow/high-crap-score");
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("CRAP score"), "desc: {desc}");
    assert!(
        !desc.contains("coverage"),
        "no coverage pct should appear: {desc}"
    );
}

// ---------------------------------------------------------------------------
// coverage_intelligence_finding: None identity falls back to "code"
// ---------------------------------------------------------------------------

#[test]
fn coverage_intelligence_finding_none_identity_uses_code_label() {
    use fallow_output::{
        CoverageIntelligenceAction, CoverageIntelligenceConfidence, CoverageIntelligenceEvidence,
        CoverageIntelligenceFinding, CoverageIntelligenceMatchConfidence,
        CoverageIntelligenceRecommendation, CoverageIntelligenceReport,
        CoverageIntelligenceSchemaVersion, CoverageIntelligenceSummary,
        CoverageIntelligenceVerdict,
    };
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        coverage_intelligence: Some(CoverageIntelligenceReport {
            schema_version: CoverageIntelligenceSchemaVersion::V1,
            verdict: CoverageIntelligenceVerdict::ReviewRequired,
            summary: CoverageIntelligenceSummary {
                findings: 1,
                ..Default::default()
            },
            findings: vec![CoverageIntelligenceFinding {
                id: "fallow:coverage-intel:xyz".to_owned(),
                path: root.join("src/util.ts"),
                identity: None,
                line: 3,
                verdict: CoverageIntelligenceVerdict::ReviewRequired,
                signals: vec![],
                recommendation: CoverageIntelligenceRecommendation::ReviewBeforeChanging,
                confidence: CoverageIntelligenceConfidence::Low,
                related_ids: vec![],
                evidence: CoverageIntelligenceEvidence {
                    match_confidence: CoverageIntelligenceMatchConfidence::Direct,
                    ..Default::default()
                },
                actions: vec![CoverageIntelligenceAction {
                    kind: "review".to_owned(),
                    description: "Review before changing".to_owned(),
                    auto_fixable: false,
                }],
            }],
        }),
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows.len(), 1);
    assert_eq!(
        cc_rows[0]["check_name"],
        "fallow/coverage-intelligence-review"
    );
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(
        desc.contains("'code'"),
        "description should say 'code': {desc}"
    );
}

// ---------------------------------------------------------------------------
// coverage_intelligence_finding: Clean/Unknown verdicts are filtered out
// ---------------------------------------------------------------------------

#[test]
fn coverage_intelligence_clean_verdict_emits_no_finding() {
    use fallow_output::{
        CoverageIntelligenceAction, CoverageIntelligenceConfidence, CoverageIntelligenceEvidence,
        CoverageIntelligenceFinding, CoverageIntelligenceMatchConfidence,
        CoverageIntelligenceRecommendation, CoverageIntelligenceReport,
        CoverageIntelligenceSchemaVersion, CoverageIntelligenceSummary,
        CoverageIntelligenceVerdict,
    };
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        coverage_intelligence: Some(CoverageIntelligenceReport {
            schema_version: CoverageIntelligenceSchemaVersion::V1,
            verdict: CoverageIntelligenceVerdict::Clean,
            summary: CoverageIntelligenceSummary {
                findings: 1,
                ..Default::default()
            },
            findings: vec![CoverageIntelligenceFinding {
                id: "fallow:coverage-intel:clean".to_owned(),
                path: root.join("src/util.ts"),
                identity: Some("cleanFn".to_owned()),
                line: 3,
                verdict: CoverageIntelligenceVerdict::Clean,
                signals: vec![],
                recommendation: CoverageIntelligenceRecommendation::ReviewBeforeChanging,
                confidence: CoverageIntelligenceConfidence::Low,
                related_ids: vec![],
                evidence: CoverageIntelligenceEvidence {
                    match_confidence: CoverageIntelligenceMatchConfidence::Direct,
                    ..Default::default()
                },
                actions: vec![CoverageIntelligenceAction {
                    kind: "review".to_owned(),
                    description: "Review before changing".to_owned(),
                    auto_fixable: false,
                }],
            }],
        }),
        ..Default::default()
    };
    let cc_rows = fallow_output::build_health_codeclimate(&report, &root);
    assert!(
        cc_rows.is_empty(),
        "Clean verdict should not produce a finding"
    );
}

// ---------------------------------------------------------------------------
// untested_file_finding: singular vs plural export count in description
// ---------------------------------------------------------------------------

#[test]
fn untested_file_singular_export_count() {
    use fallow_output::{CoverageGapSummary, CoverageGaps, UntestedFile, UntestedFileFinding};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        coverage_gaps: Some(CoverageGaps {
            summary: CoverageGapSummary {
                runtime_files: 1,
                covered_files: 0,
                file_coverage_pct: 0.0,
                untested_files: 1,
                untested_exports: 0,
                mocked_seams: 0,
            },
            files: vec![UntestedFileFinding::with_actions(
                UntestedFile {
                    path: root.join("src/single.ts"),
                    value_export_count: 1,
                },
                &root,
            )],
            exports: vec![],
            mocked_seams: Vec::new(),
        }),
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows.len(), 1);
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("1 value export)"), "singular: {desc}");
    assert!(
        !desc.contains("exports"),
        "singular should not say 'exports': {desc}"
    );
}

#[test]
fn untested_file_plural_export_count() {
    use fallow_output::{CoverageGapSummary, CoverageGaps, UntestedFile, UntestedFileFinding};
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        coverage_gaps: Some(CoverageGaps {
            summary: CoverageGapSummary {
                runtime_files: 1,
                covered_files: 0,
                file_coverage_pct: 0.0,
                untested_files: 1,
                untested_exports: 0,
                mocked_seams: 0,
            },
            files: vec![UntestedFileFinding::with_actions(
                UntestedFile {
                    path: root.join("src/multi.ts"),
                    value_export_count: 3,
                },
                &root,
            )],
            exports: vec![],
            mocked_seams: Vec::new(),
        }),
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("3 value exports)"), "plural: {desc}");
}

// ---------------------------------------------------------------------------
// push_dep_cc_findings: workspace context included in description
// ---------------------------------------------------------------------------

#[test]
fn unused_dep_with_workspace_context_includes_workspace_in_description() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_dependencies
        .push(UnusedDependencyFinding::with_actions(UnusedDependency {
            package_name: "shared-lib".to_string(),
            location: DependencyLocation::Dependencies,
            path: root.join("package.json"),
            line: 10,
            used_in_workspaces: vec![root.join("packages/app")],
            declared_and_imported_in: Vec::new(),
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(
        desc.contains("imported in other workspaces"),
        "desc: {desc}"
    );
    assert!(desc.contains("packages/app"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_private_type_leak_findings
// ---------------------------------------------------------------------------

#[test]
fn private_type_leak_emits_correct_check_name_and_description() {
    use fallow_config::Severity;
    use fallow_types::output_dead_code::PrivateTypeLeakFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .private_type_leaks
        .push(PrivateTypeLeakFinding::with_actions(PrivateTypeLeak {
            path: root.join("src/api.ts"),
            export_name: "ApiResponse".to_string(),
            type_name: "InternalState".to_string(),
            line: 7,
            col: 0,
            span_start: 0,
            semantic: None,
        }));
    // private_type_leaks defaults to Off; enable it so the finding is emitted.
    let rules = RulesConfig {
        private_type_leaks: Severity::Error,
        ..RulesConfig::default()
    };
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let arr = output.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["check_name"], "fallow/private-type-leak");
    let desc = arr[0]["description"].as_str().unwrap();
    assert!(desc.contains("ApiResponse"), "desc: {desc}");
    assert!(desc.contains("InternalState"), "desc: {desc}");
    assert_eq!(arr[0]["location"]["lines"]["begin"], 7);
}

// ---------------------------------------------------------------------------
// push_type_only_dep_findings / push_test_only_dep_findings: zero line -> line 1
// ---------------------------------------------------------------------------

#[test]
fn type_only_dep_zero_line_defaults_to_1() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .type_only_dependencies
        .push(TypeOnlyDependencyFinding::with_actions(
            TypeOnlyDependency {
                package_name: "ts-types".to_string(),
                path: root.join("package.json"),
                line: 0,
                declared_and_imported_in: Vec::new(),
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["location"]["lines"]["begin"], 1);
}

#[test]
fn test_only_dep_zero_line_defaults_to_1() {
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .test_only_dependencies
        .push(TestOnlyDependencyFinding::with_actions(
            TestOnlyDependency {
                package_name: "vitest".to_string(),
                path: root.join("package.json"),
                line: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/test-only-dependency");
    assert_eq!(output[0]["location"]["lines"]["begin"], 1);
}

// ---------------------------------------------------------------------------
// push_re_export_cycle_findings: self-loop and multi-node arms
// ---------------------------------------------------------------------------

#[test]
fn re_export_cycle_self_loop_description_contains_self_loop_tag() {
    use fallow_types::output_dead_code::ReExportCycleFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .re_export_cycles
        .push(ReExportCycleFinding::with_actions(ReExportCycle {
            files: vec![root.join("src/index.ts")],
            kind: ReExportCycleKind::SelfLoop,
            line: 0,
            col: 0,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/re-export-cycle");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("(self-loop)"), "desc: {desc}");
}

#[test]
fn re_export_cycle_multi_node_description_has_no_kind_tag() {
    use fallow_types::output_dead_code::ReExportCycleFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .re_export_cycles
        .push(ReExportCycleFinding::with_actions(ReExportCycle {
            files: vec![root.join("src/a.ts"), root.join("src/b.ts")],
            kind: ReExportCycleKind::MultiNode,
            line: 0,
            col: 0,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.starts_with("Re-export cycle: "), "desc: {desc}");
    assert!(!desc.contains("(self-loop)"), "desc: {desc}");
    assert!(!desc.contains("(multi-node)"), "desc: {desc}");
    assert!(desc.contains("src/a.ts"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_boundary_coverage_findings and push_boundary_call_findings
// ---------------------------------------------------------------------------

#[test]
fn boundary_coverage_violation_emits_correct_check_name() {
    use fallow_types::output_dead_code::BoundaryCoverageViolationFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .boundary_coverage_violations
        .push(BoundaryCoverageViolationFinding::with_actions(
            BoundaryCoverageViolation {
                path: root.join("src/orphan.ts"),
                line: 0,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/boundary-coverage");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("no configured zone"), "desc: {desc}");
}

#[test]
fn boundary_call_violation_emits_pattern_in_description() {
    use fallow_types::output_dead_code::BoundaryCallViolationFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .boundary_call_violations
        .push(BoundaryCallViolationFinding::with_actions(
            BoundaryCallViolation {
                path: root.join("src/ui/App.ts"),
                line: 5,
                col: 0,
                zone: "ui".to_string(),
                callee: "fs.readFile".to_string(),
                pattern: "fs.*".to_string(),
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/boundary-call-violation");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("fs.readFile"), "desc: {desc}");
    assert!(desc.contains("fs.*"), "desc: {desc}");
    assert!(desc.contains("'ui'"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_policy_findings: error severity and optional message
// ---------------------------------------------------------------------------

#[test]
fn policy_violation_error_severity_maps_to_major() {
    use fallow_types::output_dead_code::PolicyViolationFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .policy_violations
        .push(PolicyViolationFinding::with_actions(PolicyViolation {
            path: root.join("src/service.ts"),
            line: 2,
            col: 0,
            pack: "security".to_string(),
            rule_id: "no-eval".to_string(),
            kind: PolicyRuleKind::BannedCall,
            matched: "eval".to_string(),
            severity: PolicyViolationSeverity::Error,
            message: None,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/policy-violation");
    assert_eq!(output[0]["severity"], "major");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("eval"), "desc: {desc}");
    assert!(desc.contains("security/no-eval"), "desc: {desc}");
}

#[test]
fn policy_violation_warn_severity_maps_to_minor() {
    use fallow_types::output_dead_code::PolicyViolationFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .policy_violations
        .push(PolicyViolationFinding::with_actions(PolicyViolation {
            path: root.join("src/service.ts"),
            line: 2,
            col: 0,
            pack: "style".to_string(),
            rule_id: "no-console".to_string(),
            kind: PolicyRuleKind::BannedCall,
            matched: "console.log".to_string(),
            severity: PolicyViolationSeverity::Warn,
            message: Some("Use the project logger instead".to_string()),
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["severity"], "minor");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(
        desc.contains("Use the project logger instead"),
        "desc: {desc}"
    );
}

// ---------------------------------------------------------------------------
// push_invalid_client_export_findings and push_mixed_client_server_barrel_findings
// ---------------------------------------------------------------------------

#[test]
fn invalid_client_export_emits_correct_check_name_and_directive() {
    use fallow_types::output_dead_code::InvalidClientExportFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .invalid_client_exports
        .push(InvalidClientExportFinding::with_actions(
            InvalidClientExport {
                path: root.join("src/page.ts"),
                export_name: "metadata".to_string(),
                directive: "use client".to_string(),
                line: 3,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/invalid-client-export");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("metadata"), "desc: {desc}");
    assert!(desc.contains("use client"), "desc: {desc}");
}

#[test]
fn mixed_client_server_barrel_emits_correct_check_name_and_origins() {
    use fallow_types::output_dead_code::MixedClientServerBarrelFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .mixed_client_server_barrels
        .push(MixedClientServerBarrelFinding::with_actions(
            MixedClientServerBarrel {
                path: root.join("src/index.ts"),
                client_origin: "./client-comp".to_string(),
                server_origin: "./server-only".to_string(),
                line: 1,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/mixed-client-server-barrel");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("./client-comp"), "desc: {desc}");
    assert!(desc.contains("./server-only"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_misplaced_directive_findings
// ---------------------------------------------------------------------------

#[test]
fn misplaced_directive_emits_correct_check_name_and_guidance() {
    use fallow_types::output_dead_code::MisplacedDirectiveFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .misplaced_directives
        .push(MisplacedDirectiveFinding::with_actions(
            MisplacedDirective {
                path: root.join("src/page.ts"),
                directive: "use client".to_string(),
                line: 5,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/misplaced-directive");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("use client"), "desc: {desc}");
    assert!(desc.contains("leading position"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unrendered_component_findings
// ---------------------------------------------------------------------------

#[test]
fn unrendered_component_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnrenderedComponentFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unrendered_components
        .push(UnrenderedComponentFinding::with_actions(
            UnrenderedComponent {
                path: root.join("src/Dead.vue"),
                component_name: "Dead".to_string(),
                framework: "vue".to_string(),
                reachable_via: None,
                line: 1,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unrendered-component");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`Dead`"), "desc: {desc}");
    assert!(desc.contains("rendered nowhere"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_component_prop_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_component_prop_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedComponentPropFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_component_props
        .push(UnusedComponentPropFinding::with_actions(
            UnusedComponentProp {
                path: root.join("src/Card.vue"),
                component_name: "Card".to_string(),
                prop_name: "color".to_string(),
                line: 3,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-component-prop");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`color`"), "desc: {desc}");
    assert!(desc.contains("Card"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_component_emit_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_component_emit_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedComponentEmitFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_component_emits
        .push(UnusedComponentEmitFinding::with_actions(
            UnusedComponentEmit {
                path: root.join("src/Button.vue"),
                component_name: "Button".to_string(),
                emit_name: "close".to_string(),
                line: 4,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-component-emit");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`close`"), "desc: {desc}");
    assert!(desc.contains("Button"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_svelte_event_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_svelte_event_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedSvelteEventFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_svelte_events
        .push(UnusedSvelteEventFinding::with_actions(UnusedSvelteEvent {
            path: root.join("src/Child.svelte"),
            component_name: "Child".to_string(),
            event_name: "submit".to_string(),
            line: 2,
            col: 0,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-svelte-event");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`submit`"), "desc: {desc}");
    assert!(desc.contains("listened to nowhere"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_component_input_findings and push_unused_component_output_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_component_input_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedComponentInputFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_component_inputs
        .push(UnusedComponentInputFinding::with_actions(
            UnusedComponentInput {
                path: root.join("src/card.component.ts"),
                component_name: "CardComponent".to_string(),
                input_name: "label".to_string(),
                line: 5,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-component-input");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`label`"), "desc: {desc}");
    assert!(desc.contains("CardComponent"), "desc: {desc}");
}

#[test]
fn unused_component_output_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedComponentOutputFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_component_outputs
        .push(UnusedComponentOutputFinding::with_actions(
            UnusedComponentOutput {
                path: root.join("src/toggle.component.ts"),
                component_name: "ToggleComponent".to_string(),
                output_name: "changed".to_string(),
                line: 6,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-component-output");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`changed`"), "desc: {desc}");
    assert!(desc.contains("ToggleComponent"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_server_action_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_server_action_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedServerActionFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_server_actions
        .push(UnusedServerActionFinding::with_actions(
            UnusedServerAction {
                path: root.join("src/app/actions.ts"),
                action_name: "deleteUser".to_string(),
                line: 8,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-server-action");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`deleteUser`"), "desc: {desc}");
    assert!(desc.contains("\"use server\""), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_load_data_key_findings
// ---------------------------------------------------------------------------

#[test]
fn unused_load_data_key_emits_correct_check_name_and_description() {
    use fallow_types::output_dead_code::UnusedLoadDataKeyFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_load_data_keys
        .push(UnusedLoadDataKeyFinding::with_actions(UnusedLoadDataKey {
            path: root.join("src/routes/+page.ts"),
            key_name: "postCount".to_string(),
            line: 7,
            col: 0,
            route_dir: None,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-load-data-key");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`postCount`"), "desc: {desc}");
    assert!(desc.contains("no consumer"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_route_collision_findings and push_dynamic_segment_name_conflict_findings
// ---------------------------------------------------------------------------

#[test]
fn route_collision_emits_correct_check_name_and_url_in_description() {
    use fallow_types::output_dead_code::RouteCollisionFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .route_collisions
        .push(RouteCollisionFinding::with_actions(RouteCollision {
            path: root.join("src/app/about/page.tsx"),
            url: "/about".to_string(),
            conflicting_paths: vec![root.join("src/app/(marketing)/about/page.tsx")],
            line: 1,
            col: 0,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/route-collision");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`/about`"), "desc: {desc}");
    assert!(desc.contains("1 other file"), "desc: {desc}");
}

#[test]
fn dynamic_segment_name_conflict_emits_correct_check_name_and_position() {
    use fallow_types::output_dead_code::DynamicSegmentNameConflictFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .dynamic_segment_name_conflicts
        .push(DynamicSegmentNameConflictFinding::with_actions(
            DynamicSegmentNameConflict {
                path: root.join("src/app/shop/[id]/page.tsx"),
                position: "/shop".to_string(),
                conflicting_segments: vec!["[id]".to_string(), "[slug]".to_string()],
                conflicting_paths: vec![root.join("src/app/shop/[slug]/page.tsx")],
                line: 1,
                col: 0,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(
        output[0]["check_name"],
        "fallow/dynamic-segment-name-conflict"
    );
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("`/shop`"), "desc: {desc}");
    assert!(desc.contains("[id]"), "desc: {desc}");
    assert!(desc.contains("[slug]"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unresolved_catalog_reference_findings: default and named catalog
// ---------------------------------------------------------------------------

#[test]
fn unresolved_catalog_reference_default_catalog_description() {
    use fallow_types::output_dead_code::UnresolvedCatalogReferenceFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unresolved_catalog_references
        .push(UnresolvedCatalogReferenceFinding::with_actions(
            UnresolvedCatalogReference {
                entry_name: "react".to_string(),
                catalog_name: "default".to_string(),
                path: root.join("packages/app/package.json"),
                line: 5,
                available_in_catalogs: vec![],
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(
        output[0]["check_name"],
        "fallow/unresolved-catalog-reference"
    );
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("the default catalog"), "desc: {desc}");
    assert!(desc.contains("react"), "desc: {desc}");
    assert!(desc.contains("catalog:"), "desc: {desc}");
}

#[test]
fn unresolved_catalog_reference_named_catalog_description() {
    use fallow_types::output_dead_code::UnresolvedCatalogReferenceFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unresolved_catalog_references
        .push(UnresolvedCatalogReferenceFinding::with_actions(
            UnresolvedCatalogReference {
                entry_name: "lodash".to_string(),
                catalog_name: "react17".to_string(),
                path: root.join("packages/legacy/package.json"),
                line: 3,
                available_in_catalogs: vec!["default".to_string()],
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("catalog 'react17'"), "desc: {desc}");
    assert!(desc.contains("available in"), "desc: {desc}");
    assert!(desc.contains("default"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// push_unused_dependency_override_findings: hint included in description
// ---------------------------------------------------------------------------

#[test]
fn unused_dependency_override_with_hint_includes_hint_in_description() {
    use fallow_types::output_dead_code::UnusedDependencyOverrideFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_dependency_overrides
        .push(UnusedDependencyOverrideFinding::with_actions(
            UnusedDependencyOverride {
                raw_key: "react".to_string(),
                target_package: "react".to_string(),
                parent_package: None,
                version_constraint: None,
                version_range: "^18.0.0".to_string(),
                source: DependencyOverrideSource::PnpmPackageJson,
                path: root.join("package.json"),
                line: 12,
                hint: Some("verify lockfile before removing".to_string()),
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-dependency-override");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("react"), "desc: {desc}");
    assert!(desc.contains("verify lockfile"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// fallow_output::build_health_codeclimate: runtime coverage findings
// ---------------------------------------------------------------------------

#[test]
fn health_codeclimate_runtime_safe_to_delete_maps_to_critical_severity() {
    use fallow_output::{
        RuntimeCoverageConfidence, RuntimeCoverageDataSource, RuntimeCoverageEvidence,
        RuntimeCoverageFinding, RuntimeCoverageReport, RuntimeCoverageReportVerdict,
        RuntimeCoverageSchemaVersion, RuntimeCoverageSummary, RuntimeCoverageVerdict,
    };
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        runtime_coverage: Some(RuntimeCoverageReport {
            schema_version: RuntimeCoverageSchemaVersion::V1,
            verdict: RuntimeCoverageReportVerdict::ColdCodeDetected,
            summary: RuntimeCoverageSummary {
                data_source: RuntimeCoverageDataSource::Local,
                last_received_at: None,
                functions_tracked: Some(10),
                functions_hit: 8,
                functions_unhit: Some(2),
                functions_untracked: 0,
                coverage_percent: Some(80.0),
                trace_count: 1000,
                period_days: 7,
                deployments_seen: 1,
                ..Default::default()
            },
            findings: vec![RuntimeCoverageFinding {
                cloud_context: None,
                id: "fallow:prod:aabbccdd".to_string(),
                stable_id: None,
                source_hash: None,
                path: root.join("src/legacy.ts"),
                function: "legacyHelper".to_string(),
                line: 12,
                verdict: RuntimeCoverageVerdict::SafeToDelete,
                invocations: Some(0),
                confidence: RuntimeCoverageConfidence::High,
                evidence: RuntimeCoverageEvidence {
                    static_status: "unused".to_string(),
                    test_coverage: "not_covered".to_string(),
                    test_only_reference: None,
                    v8_tracking: "tracked".to_string(),
                    untracked_reason: None,
                    observation_days: 30,
                    deployments_observed: 3,
                },
                actions: vec![],
                discriminators: None,
            }],
            actionable: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    assert_eq!(cc_rows.len(), 1);
    assert_eq!(cc_rows[0]["check_name"], "fallow/runtime-safe-to-delete");
    assert_eq!(cc_rows[0]["severity"], "critical");
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("legacyHelper"), "desc: {desc}");
    assert!(desc.contains("safe to delete"), "desc: {desc}");
    assert!(desc.contains("0 invocations"), "desc: {desc}");
    assert_eq!(cc_rows[0]["location"]["path"], "src/legacy.ts");
    assert_eq!(cc_rows[0]["location"]["lines"]["begin"], 12);
}

#[test]
fn health_codeclimate_runtime_finding_with_none_invocations_shows_untracked() {
    use fallow_output::{
        RuntimeCoverageConfidence, RuntimeCoverageDataSource, RuntimeCoverageEvidence,
        RuntimeCoverageFinding, RuntimeCoverageReport, RuntimeCoverageReportVerdict,
        RuntimeCoverageSchemaVersion, RuntimeCoverageSummary, RuntimeCoverageVerdict,
    };
    let root = PathBuf::from("/project");
    let report = fallow_output::HealthReport {
        runtime_coverage: Some(RuntimeCoverageReport {
            schema_version: RuntimeCoverageSchemaVersion::V1,
            verdict: RuntimeCoverageReportVerdict::ColdCodeDetected,
            summary: RuntimeCoverageSummary {
                data_source: RuntimeCoverageDataSource::Local,
                last_received_at: None,
                functions_tracked: Some(5),
                functions_hit: 4,
                functions_unhit: Some(0),
                functions_untracked: 1,
                coverage_percent: Some(80.0),
                trace_count: 500,
                period_days: 7,
                deployments_seen: 1,
                ..Default::default()
            },
            findings: vec![RuntimeCoverageFinding {
                cloud_context: None,
                id: "fallow:prod:11223344".to_string(),
                stable_id: None,
                source_hash: None,
                path: root.join("src/worker.ts"),
                function: "workerFn".to_string(),
                line: 5,
                verdict: RuntimeCoverageVerdict::CoverageUnavailable,
                invocations: None,
                confidence: RuntimeCoverageConfidence::Low,
                evidence: RuntimeCoverageEvidence {
                    static_status: "used".to_string(),
                    test_coverage: "not_covered".to_string(),
                    test_only_reference: None,
                    v8_tracking: "untracked".to_string(),
                    untracked_reason: Some("worker_thread".to_string()),
                    observation_days: 7,
                    deployments_observed: 1,
                },
                actions: vec![],
                discriminators: None,
            }],
            actionable: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let json =
        codeclimate_findings_to_value(&fallow_output::build_health_codeclimate(&report, &root));
    let cc_rows = json.as_array().unwrap();
    let desc = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc.contains("untracked"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// fallow_output::duplication_output::build_duplication_codeclimate
// ---------------------------------------------------------------------------

#[test]
fn duplication_codeclimate_one_finding_per_instance() {
    use fallow_types::duplication::{
        CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
    };
    let root = PathBuf::from("/project");
    let report = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 10,
                    end_line: 20,
                    start_col: 0,
                    end_col: 0,
                    fragment: "const x = 1;\nconst y = 2;".to_string(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: root.join("src/b.ts"),
                    start_line: 30,
                    end_line: 40,
                    start_col: 0,
                    end_col: 0,
                    fragment: "const x = 1;\nconst y = 2;".to_string(),
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 20,
            line_count: 10,
            similarity: None,
            ..Default::default()
        }],
        near_clone_groups: Vec::new(),
        test_harness_profile: None,
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats::default(),
    };
    let output = codeclimate_findings_to_value(
        &fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            &report, &root,
        ),
    );
    let cc_rows = output.as_array().unwrap();
    assert_eq!(cc_rows.len(), 2, "one finding per clone instance");
    assert_eq!(cc_rows[0]["check_name"], "fallow/code-duplication");
    assert_eq!(cc_rows[1]["check_name"], "fallow/code-duplication");
    assert_eq!(cc_rows[0]["location"]["path"].as_str().unwrap(), "src/a.ts");
    assert_eq!(cc_rows[1]["location"]["path"].as_str().unwrap(), "src/b.ts");
    assert_eq!(cc_rows[0]["location"]["lines"]["begin"], 10);
    assert_eq!(cc_rows[0]["location"]["lines"]["end"], 20);
    assert_eq!(cc_rows[1]["location"]["lines"]["begin"], 30);
    assert_eq!(cc_rows[1]["location"]["lines"]["end"], 40);
    assert_eq!(cc_rows[0]["other_locations"][0]["path"], "src/b.ts");
    assert_eq!(cc_rows[0]["other_locations"][0]["lines"]["begin"], 30);
    assert_eq!(cc_rows[0]["other_locations"][0]["lines"]["end"], 40);
    assert_eq!(cc_rows[1]["other_locations"][0]["path"], "src/a.ts");
    assert_eq!(cc_rows[0]["categories"][0], "Duplication");
}

#[test]
fn duplication_codeclimate_description_uses_stable_clone_handle_not_ordinal() {
    use fallow_types::duplication::{
        CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
    };
    let root = PathBuf::from("/project");
    let report = DuplicationReport {
        clone_groups: vec![
            CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 0,
                    fragment: "x".to_string(),
                    added: None,
                    token_end: None,
                }],
                token_count: 5,
                line_count: 8,
                similarity: None,
                ..Default::default()
            },
            CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/b.ts"),
                    start_line: 5,
                    end_line: 12,
                    start_col: 0,
                    end_col: 0,
                    fragment: "y".to_string(),
                    added: None,
                    token_end: None,
                }],
                token_count: 3,
                line_count: 6,
                similarity: None,
                ..Default::default()
            },
        ],
        near_clone_groups: Vec::new(),
        test_harness_profile: None,
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats::default(),
    };
    let output = codeclimate_findings_to_value(
        &fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            &report, &root,
        ),
    );
    let cc_rows = output.as_array().unwrap();
    assert_eq!(cc_rows.len(), 2);
    let desc0 = cc_rows[0]["description"].as_str().unwrap();
    assert!(desc0.contains("(clone group dup:"), "first group: {desc0}");
    assert!(!desc0.contains("group 1"), "ordinal leaked: {desc0}");
    assert!(desc0.contains("8 lines"), "first group line count: {desc0}");
    let desc1 = cc_rows[1]["description"].as_str().unwrap();
    assert!(desc1.contains("(clone group dup:"), "second group: {desc1}");
    assert!(!desc1.contains("group 2"), "ordinal leaked: {desc1}");
    assert!(
        desc1.contains("6 lines"),
        "second group line count: {desc1}"
    );

    let mut reordered = report;
    reordered.clone_groups.reverse();
    let reordered_output = codeclimate_findings_to_value(
        &fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            &reordered, &root,
        ),
    );
    let descriptions_by_path = |cc_rows: &serde_json::Value| {
        cc_rows
            .as_array()
            .expect("issues array")
            .iter()
            .map(|cc_row| {
                (
                    cc_row["location"]["path"]
                        .as_str()
                        .expect("location path")
                        .to_owned(),
                    cc_row["description"]
                        .as_str()
                        .expect("description")
                        .to_owned(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        descriptions_by_path(&output),
        descriptions_by_path(&reordered_output),
        "clone handles must not depend on report order"
    );
}

#[test]
fn duplication_codeclimate_empty_report_produces_empty_array() {
    use fallow_types::duplication::{DuplicationReport, DuplicationStats};
    let root = PathBuf::from("/project");
    let report = DuplicationReport {
        clone_groups: vec![],
        near_clone_groups: Vec::new(),
        test_harness_profile: None,
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats::default(),
    };
    let output = codeclimate_findings_to_value(
        &fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            &report, &root,
        ),
    );
    assert!(output.as_array().unwrap().is_empty());
}

#[test]
fn duplication_codeclimate_fingerprints_are_unique_across_instances() {
    use fallow_types::duplication::{
        CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
    };
    let root = PathBuf::from("/project");
    let report = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: root.join("src/x.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 0,
                    fragment: "hello".to_string(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: root.join("src/y.ts"),
                    start_line: 10,
                    end_line: 14,
                    start_col: 0,
                    end_col: 0,
                    fragment: "hello".to_string(),
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 5,
            line_count: 4,
            similarity: None,
            ..Default::default()
        }],
        near_clone_groups: Vec::new(),
        test_harness_profile: None,
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats::default(),
    };
    let output = codeclimate_findings_to_value(
        &fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            &report, &root,
        ),
    );
    let cc_rows = output.as_array().unwrap();
    let fp0 = cc_rows[0]["fingerprint"].as_str().unwrap();
    let fp1 = cc_rows[1]["fingerprint"].as_str().unwrap();
    assert_ne!(
        fp0, fp1,
        "different file+line instances must have distinct fingerprints"
    );
}

// ---------------------------------------------------------------------------
// circular_dep: cross-package variant includes cross-package label
// ---------------------------------------------------------------------------

#[test]
fn circular_dep_cross_package_description_contains_label() {
    use fallow_types::output_dead_code::CircularDependencyFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![
                    root.join("packages/a/src/index.ts"),
                    root.join("packages/b/src/index.ts"),
                ],
                length: 2,
                line: 0,
                col: 0,
                edges: Vec::new(),
                is_cross_package: true,
            },
        ));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("(cross-package)"), "desc: {desc}");
}

// ---------------------------------------------------------------------------
// is_re_export: unused_types re-export label
// ---------------------------------------------------------------------------

#[test]
fn unused_type_re_export_uses_type_re_export_label() {
    use fallow_types::output_dead_code::UnusedTypeFinding;
    let root = PathBuf::from("/project");
    let mut results = AnalysisResults::default();
    results
        .unused_types
        .push(UnusedTypeFinding::with_actions(UnusedExport {
            path: root.join("src/index.ts"),
            export_name: "ReExportedType".to_string(),
            is_type_only: true,
            line: 2,
            col: 0,
            span_start: 0,
            is_re_export: true,
            deprecated: false,
            deprecated_reason: None,
        }));
    let rules = RulesConfig::default();
    let output = codeclimate_findings_to_value(&fallow_output::build_dead_code_codeclimate(
        &results, &root, &rules,
    ));
    assert_eq!(output[0]["check_name"], "fallow/unused-type");
    let desc = output[0]["description"].as_str().unwrap();
    assert!(desc.contains("Type re-export"), "desc: {desc}");
}

#[test]
fn codeclimate_result_contract_exclusions_are_explicit() {
    use std::collections::BTreeSet;

    let missing: BTreeSet<&str> = fallow_output::finding_output_contracts()
        .filter(|contract| contract.codeclimate_check_names.is_empty())
        .map(|contract| contract.code)
        .collect();

    assert_eq!(BTreeSet::<&str>::new(), missing);

    let check_names: BTreeSet<String> = fallow_output::finding_output_contracts()
        .flat_map(|contract| contract.codeclimate_check_names)
        .collect();
    assert!(check_names.contains("fallow/stale-suppression"));
    assert!(!check_names.contains("fallow/missing-suppression-reason"));
    assert!(check_names.contains("fallow/prop-drilling"));
    assert!(check_names.contains("fallow/thin-wrapper"));
    assert!(check_names.contains("fallow/duplicate-prop-shape"));
}

#[test]
fn saved_section_bumped_after_decoupling_is_legacy() {
    // A health section saved before a later health bump: the root version
    // of its parent did not move, so only the section version shows it.
    let section = SavedSection {
        name: "complexity",
        kind: EnvelopeKind::Health,
        first_decoupled_version: fallow_output::wire::render_version("health") - 1,
    };
    let mut envelope = current_audit_envelope(&current_dead_code_section());
    envelope["complexity"] = serde_json::json!({
        "schema_version": fallow_output::wire::render_version("health") - 1,
        "findings": []
    });
    assert!(saved_section_is_legacy(section, &envelope));

    envelope["complexity"]["schema_version"] = fallow_output::wire::render_version("health").into();
    assert!(!saved_section_is_legacy(section, &envelope));
}

#[test]
fn saved_section_older_than_decoupling_is_not_legacy() {
    // No Fallow version wrote this section version inside a decoupled
    // parent, so the parent stays strict.
    // Health 13 is the first health version inside a decoupled parent.
    let mut envelope = current_audit_envelope(&current_dead_code_section());
    envelope["complexity"] = serde_json::json!({
        "schema_version": 12,
        "findings": [],
        "summary": {}
    });
    assert!(!saved_schema_is_legacy(EnvelopeKind::Audit, &envelope));

    // Duplication 10 is the first section version in a decoupled parent.
    let combined = serde_json::json!({
        "schema_version": fallow_output::wire::render_version("combined"),
        "duplication": {
            "schema_version": fallow_output::wire::render_version("duplication") - 1,
            "clone_groups": []
        }
    });
    assert!(!saved_schema_is_legacy(EnvelopeKind::Combined, &combined));
}

#[test]
fn saved_audit_with_a_newer_section_version_is_rejected() {
    let mut envelope = current_audit_envelope(&current_dead_code_section());
    let newer = fallow_output::wire::render_version("health") + 1;
    envelope["complexity"] = serde_json::json!({
        "schema_version": newer,
        "findings": [],
        "summary": {}
    });

    let error = validate_saved_schema(EnvelopeKind::Audit, &envelope)
        .expect_err("a section from a newer Fallow version must fail closed");
    assert_eq!(
        error,
        format!(
            "unsupported saved audit section `complexity` schema version {newer}; this Fallow version supports versions 1 through {}",
            fallow_output::wire::render_version("health")
        )
    );
}

#[test]
fn saved_audit_brief_accepts_canonical_deep_dive_and_legacy_alias() {
    let brief = |effort: &str| {
        serde_json::json!({
            "schema_version": fallow_output::wire::render_version("audit-brief"),
            "version": env!("CARGO_PKG_VERSION"),
            "kind": "audit-brief",
            "command": "audit-brief",
            "verdict": "warn",
            "changed_files_count": 25,
            "base_ref": "HEAD~1",
            "elapsed_ms": 0,
            "triage": {
                "files": 25,
                "risk_class": "high",
                "review_effort": effort
            },
            "graph_facts": {
                "exports_added": 0,
                "api_width_delta": 0,
                "boundaries_touched": []
            },
            "partition": {
                "units": [],
                "order": []
            },
            "summary": {
                "dead_code_findings": 0,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
                "dead_code_has_errors": false
            },
            "attribution": {
                "gate": "new-only",
                "dead_code_introduced": 0,
                "dead_code_inherited": 0,
                "complexity_introduced": 0,
                "complexity_inherited": 0,
                "duplication_introduced": 0,
                "duplication_inherited": 0,
                "styling_introduced": 0,
                "styling_inherited": 0,
                "duplication_demoted": 0
            }
        })
    };

    validate_saved_schema(EnvelopeKind::Audit, &brief("deep_dive"))
        .expect("canonical deep_dive review_effort must validate");
    validate_saved_schema(EnvelopeKind::Audit, &brief("deep-dive"))
        .expect("compatibility alias deep-dive review_effort must validate");

    let error = validate_saved_schema(EnvelopeKind::Audit, &brief("marathon"))
        .expect_err("unknown review_effort must fail validation");
    assert!(
        error.contains("`glance`, `review`, or `deep_dive`"),
        "unexpected error: {error}"
    );
}

#[test]
fn security_codeclimate_fingerprints_distinguish_same_line_columns() {
    use rustc_hash::FxHashSet;

    let root = PathBuf::from("/project");
    let envelope = serde_json::json!({
        "security_findings": [
            {
                "finding_id": "sec:leak:1:10",
                "kind": "client-server-leak",
                "path": "dist/bundle.min.js",
                "line": 1,
                "col": 10,
                "severity": "high",
                "evidence": "el.innerHTML = a",
                "candidate": { "sink": { "callee": "innerHTML" } }
            },
            {
                "finding_id": "sec:leak:1:42",
                "kind": "client-server-leak",
                "path": "dist/bundle.min.js",
                "line": 1,
                "col": 42,
                "severity": "high",
                "evidence": "el.innerHTML = b",
                "candidate": { "sink": { "callee": "innerHTML" } }
            },
            {
                "kind": "client-server-leak",
                "path": "dist/bundle.min.js",
                "line": 1,
                "col": 88,
                "severity": "high",
                "evidence": "el.innerHTML = c",
                "candidate": { "sink": { "callee": "innerHTML" } }
            }
        ],
        "config": {
            "rules": {},
            "severity_overrides": {}
        }
    });

    let findings = annotation_codeclimate_findings(
        EnvelopeKind::Security,
        &envelope,
        &root,
        ConfigFlags::default(),
        None,
    );
    assert_eq!(findings.len(), 3);

    let fingerprints: FxHashSet<&str> = findings
        .iter()
        .map(|finding| finding.fingerprint.as_str())
        .collect();
    assert_eq!(
        fingerprints.len(),
        3,
        "distinct same-line columns must produce distinct CodeClimate fingerprints: {findings:?}"
    );

    let replay = annotation_codeclimate_findings(
        EnvelopeKind::Security,
        &envelope,
        &root,
        ConfigFlags::default(),
        None,
    );
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.fingerprint.as_str())
            .collect::<Vec<_>>(),
        replay
            .iter()
            .map(|finding| finding.fingerprint.as_str())
            .collect::<Vec<_>>(),
        "security CodeClimate fingerprints must stay deterministic across live and saved runs"
    );
}

#[test]
fn security_codeclimate_fingerprints_preserve_legacy_evidence_distinction() {
    use rustc_hash::FxHashSet;

    let root = PathBuf::from("/project");
    let legacy_envelope = serde_json::json!({
        "security_findings": [
            {
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "severity": "high",
                "evidence": "import 'server-only-a'",
                "candidate": { "sink": { "callee": "import" } }
            },
            {
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "severity": "high",
                "evidence": "import 'server-only-b'",
                "candidate": { "sink": { "callee": "import" } }
            },
            {
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "col": 0,
                "severity": "high",
                "evidence": "el.innerHTML = a",
                "candidate": { "sink": { "callee": "innerHTML" } }
            },
            {
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "col": 0,
                "severity": "high",
                "evidence": "el.innerHTML = b",
                "candidate": { "sink": { "callee": "innerHTML" } }
            }
        ],
        "config": {
            "rules": {},
            "severity_overrides": {}
        }
    });
    let legacy_findings = annotation_codeclimate_findings(
        EnvelopeKind::Security,
        &legacy_envelope,
        &root,
        ConfigFlags::default(),
        None,
    );
    assert_eq!(legacy_findings.len(), 4);
    let legacy_fps: FxHashSet<&str> = legacy_findings
        .iter()
        .map(|finding| finding.fingerprint.as_str())
        .collect();
    assert_eq!(
        legacy_fps.len(),
        4,
        "legacy findings without finding_id must remain distinct by evidence and raw col: {legacy_findings:?}"
    );
}

#[test]
fn security_codeclimate_fingerprints_vary_independently_by_col_and_finding_id() {
    use rustc_hash::FxHashSet;

    let root = PathBuf::from("/project");
    let current_envelope = serde_json::json!({
        "security_findings": [
            {
                "finding_id": "sec:leak:a",
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "col": 10,
                "severity": "high",
                "evidence": "el.innerHTML = x",
                "candidate": { "sink": { "callee": "innerHTML" } }
            },
            {
                "finding_id": "sec:leak:a",
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "col": 25,
                "severity": "high",
                "evidence": "el.innerHTML = x",
                "candidate": { "sink": { "callee": "innerHTML" } }
            },
            {
                "finding_id": "sec:leak:b",
                "kind": "client-server-leak",
                "path": "src/app.ts",
                "line": 1,
                "col": 10,
                "severity": "high",
                "evidence": "el.innerHTML = x",
                "candidate": { "sink": { "callee": "innerHTML" } }
            }
        ],
        "config": {
            "rules": {},
            "severity_overrides": {}
        }
    });
    let current_findings = annotation_codeclimate_findings(
        EnvelopeKind::Security,
        &current_envelope,
        &root,
        ConfigFlags::default(),
        None,
    );
    assert_eq!(current_findings.len(), 3);
    let current_fps: FxHashSet<&str> = current_findings
        .iter()
        .map(|finding| finding.fingerprint.as_str())
        .collect();
    assert_eq!(
        current_fps.len(),
        3,
        "column and finding_id must independently distinguish security fingerprints: {current_findings:?}"
    );
}
