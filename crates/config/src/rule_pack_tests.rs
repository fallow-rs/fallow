use super::*;

#[test]
fn loads_gdp_producer_permissions_and_kind_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "gdp.json",
        r#"{
        "version": 1, "name": "gdp",
        "rules": [
            {"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"]},
            {"id": "owner", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/delete.ts"], "proofKinds": ["CanDeleteProject"]}
        ]
    }"#,
    );
    let loaded = load_rule_packs(dir.path(), &[path]);
    assert!(loaded.is_ok(), "gdp proof rules must load: {loaded:?}");
    let pack = &loaded.unwrap()[0];
    let rules = serde_json::to_value(&pack.rules).unwrap();
    assert_eq!(
        rules[0]["allowedFiles"],
        serde_json::json!(["src/proofs/**"])
    );
    assert_eq!(
        rules[1]["proofKinds"],
        serde_json::json!(["CanDeleteProject"])
    );
}

#[test]
fn rejects_empty_gdp_producer_location_patterns() {
    let dir = tempfile::tempdir().unwrap();
    for pattern in ["", "   "] {
        let content = serde_json::json!({
            "version": 1, "name": "gdp",
            "rules": [{"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": [pattern]}]
        });
        let path = write_pack(dir.path(), "gdp.json", &content.to_string());
        let result = load_rule_packs(dir.path(), &[path]);
        assert!(
            result.is_err(),
            "empty producer permission must fail: {pattern:?}"
        );
    }
    let path = write_pack(
        dir.path(),
        "gdp.json",
        r#"{
        "version": 1, "name": "gdp", "rules": [
            {"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"]}
        ]
    }"#,
    );
    assert_eq!(
        load_rule_packs(dir.path(), &[path]).unwrap()[0].rules[0].allowed_files,
        ["src/proofs/**"]
    );
}

#[test]
fn validates_proof_producer_factories_and_producer_only_fields() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"]}),
            "at least one `factories` entry",
        ),
        (
            serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                "factories": [{"package": "effect", "module": "src/a.ts", "export": "x"}]}),
            "exactly one of `package` and `module`",
        ),
        (
            serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                "factories": [{"module": "../outside.ts", "export": "x"}]}),
            "project-root-relative file path",
        ),
        (
            serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                "factories": [{"module": "C:\\client\\src\\a.ts", "export": "x"}]}),
            "project-root-relative file path",
        ),
        (
            serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                "factories": [{"package": "effect", "export": "Brand..refined"}]}),
            "dot-separated member path",
        ),
        (
            serde_json::json!({"id": "r", "kind": "gdp-proof-producer", "allowedFiles": ["src/**"],
                "factories": [{"package": "effect", "export": "x"}]}),
            "`factories` applies only to proof-producer rules",
        ),
        (
            serde_json::json!({"id": "r", "kind": "banned-call", "callees": ["fetch"], "uniqueKinds": true}),
            "`uniqueKinds` applies only to",
        ),
        (
            serde_json::json!({"id": "r", "kind": "banned-call", "callees": ["fetch"], "strictProvenance": true}),
            "`strictProvenance` applies only to",
        ),
    ];
    for (rule, expected) in cases {
        let content = serde_json::json!({"version": 1, "name": "proofs", "rules": [rule]});
        let path = write_pack(dir.path(), "proofs.json", &content.to_string());
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(
            errors.iter().any(|error| error.message.contains(expected)),
            "{expected}: {errors:?}"
        );
    }
    let path = write_pack(
        dir.path(),
        "proofs.json",
        r#"{"version": 1, "name": "proofs", "rules": [
            {"id": "brands", "kind": "proof-producer", "allowedFiles": ["src/brands/**"],
             "factories": [{"package": "effect", "export": "Brand.refined"},
                           {"module": "src/auth/proofs.ts", "export": "mintProof"}],
             "strictProvenance": true},
            {"id": "gdp", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"], "uniqueKinds": true}
        ]}"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    let rules = &packs[0].rules;
    assert!(rules[0].checks_unique_kinds());
    assert!(rules[1].checks_unique_kinds());
    assert_eq!(
        rules[0]
            .proof_factories()
            .iter()
            .map(RulePackSymbol::label)
            .collect::<Vec<_>>(),
        ["effect.Brand.refined", "src/auth/proofs.ts#mintProof"]
    );
    assert_eq!(
        rules[1].proof_factories()[0].label(),
        "@gdp-ts/core.defineProof"
    );
}

fn write_pack(dir: &Path, name: &str, content: &str) -> RulePackRef {
    std::fs::write(dir.join(name), content).unwrap();
    RulePackRef::Path(name.to_owned())
}

fn valid_pack_json() -> &'static str {
    r#"{
        "version": 1,
        "name": "team-policy",
        "description": "House rules",
        "rules": [
            {
                "id": "no-child-process",
                "kind": "banned-call",
                "callees": ["child_process.*", "execa"],
                "files": ["src/**"],
                "exclude": ["src/tooling/**"],
                "message": "Use the sandboxed runner instead.",
                "severity": "error"
            },
            {
                "id": "no-network",
                "kind": "banned-effect",
                "effects": ["network"],
                "message": "Keep this package side-effect free."
            },
            {
                "id": "no-moment",
                "kind": "banned-import",
                "specifiers": ["moment"],
                "ignoreTypeOnly": true,
                "message": "Use date-fns."
            }
        ]
    }"#
}

#[test]
fn loads_valid_json_pack() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(dir.path(), "policy.json", valid_pack_json());
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].name, "team-policy");
    assert_eq!(packs[0].rules.len(), 3);
    assert_eq!(packs[0].rules[0].kind, RulePackRuleKind::BannedCall);
    assert_eq!(packs[0].rules[0].severity, Some(Severity::Error));
    assert_eq!(packs[0].rules[1].kind, RulePackRuleKind::BannedEffect);
    assert_eq!(packs[0].rules[1].effects, vec![EffectKind::Network]);
    assert_eq!(packs[0].rules[2].kind, RulePackRuleKind::BannedImport);
    assert!(packs[0].rules[2].ignore_type_only);
    assert_eq!(packs[0].rules[2].severity, None);
}

#[test]
fn loads_jsonc_pack_with_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.jsonc",
        r#"{
            // why: keep the domain layer pure
            "version": 1,
            "name": "jsonc-policy",
            "rules": [
                { "id": "no-console", "kind": "banned-call", "callees": ["console.*"] },
            ]
        }"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs[0].name, "jsonc-policy");
}

#[test]
fn parses_zone_scoped_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "domain-network", "kind": "banned-effect",
              "effects": ["network"], "zones": ["domain"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs[0].rules[0].zones, vec!["domain"]);
}

#[test]
fn validates_rule_pack_zones_against_resolved_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "domain-network", "kind": "banned-effect",
              "effects": ["network"], "zones": ["unknown"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
    let boundaries = BoundaryConfig {
        zones: vec![crate::config::BoundaryZone {
            name: "domain".to_owned(),
            patterns: vec!["src/domain/**".to_owned()],
            auto_discover: Vec::new(),
            root: None,
            public_files: vec![],
        }],
        ..BoundaryConfig::default()
    };

    let errors = validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("unknown zone 'unknown'"));
    assert!(errors[0].message.contains("configured zones: domain"));
}

#[test]
fn accepts_rule_pack_zones_that_match_configured_zones() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "domain-network", "kind": "banned-effect",
              "effects": ["network"], "zones": ["domain"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
    let boundaries = BoundaryConfig {
        zones: vec![crate::config::BoundaryZone {
            name: "domain".to_owned(),
            patterns: vec!["src/domain/**".to_owned()],
            auto_discover: Vec::new(),
            root: None,
            public_files: vec![],
        }],
        ..BoundaryConfig::default()
    };

    assert!(validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs).is_empty());
}

#[test]
fn accepts_rule_pack_zones_of_the_deep_modules_preset() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/features/billing")).unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "module-network", "kind": "banned-effect",
              "effects": ["network"], "zones": ["modules/billing", "app"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
    let boundaries = BoundaryConfig {
        preset: Some(crate::config::BoundaryPreset::DeepModules),
        ..BoundaryConfig::default()
    };

    assert!(validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs).is_empty());
}

#[test]
fn rule_packs_without_zone_scopes_need_no_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "no-network", "kind": "banned-effect", "effects": ["network"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();

    assert!(
        validate_rule_pack_zones(dir.path(), &BoundaryConfig::default(), &[path], &packs)
            .is_empty()
    );
}

#[test]
fn rejects_rule_pack_zones_when_boundaries_are_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "domain-network", "kind": "banned-effect",
              "effects": ["network"], "zones": ["domain"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
    let errors = validate_rule_pack_zones(dir.path(), &BoundaryConfig::default(), &[path], &packs);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0]
            .message
            .contains("`zones` requires configured boundary zones")
    );
}

#[test]
fn rejects_unsupported_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 2, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(
        errors[0]
            .message
            .contains("unsupported rule pack version 2")
    );
}

#[test]
fn rejects_unknown_kind_with_expected_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-thing", "callees": ["fetch"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("banned-thing"));
    assert!(errors[0].message.contains("banned-effect"));
    assert!(errors[0].message.contains("banned-call"));
    assert!(errors[0].message.contains("banned-import"));
    assert!(errors[0].message.contains("banned-export"));
}

#[test]
fn rejects_unknown_field() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"], "file": ["src/**"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("file"));
}

#[test]
fn rejects_empty_rules_and_empty_pack_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": " ", "rules": [] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    let joined = errors
        .iter()
        .map(|e| e.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("declares no rules"));
    assert!(joined.contains("`name` must not be empty"));
}

#[test]
fn rejects_pack_names_that_cannot_be_scoped_suppression_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "team/policy", "rules": [
            { "id": "no-child-process", "kind": "banned-call", "callees": ["fetch"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("pack `name` 'team/policy'"));
    assert!(errors[0].message.contains("ASCII letters"));
}

#[test]
fn rejects_rule_ids_that_cannot_be_scoped_suppression_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "team-policy", "rules": [
            { "id": "no:child-process", "kind": "banned-call", "callees": ["fetch"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("rule `id` 'no:child-process'"));
    assert!(errors[0].message.contains("ASCII letters"));
}

#[test]
fn rejects_duplicate_rule_ids_within_pack() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"] },
            { "id": "a", "kind": "banned-import", "specifiers": ["moment"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("duplicate rule id 'a'"));
}

#[test]
fn rejects_duplicate_pack_names() {
    let dir = tempfile::tempdir().unwrap();
    let a = write_pack(
        dir.path(),
        "a.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
        ] }"#,
    );
    let b = write_pack(
        dir.path(),
        "b.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "b", "kind": "banned-call", "callees": ["eval"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[a, b]).unwrap_err();
    assert!(errors[0].message.contains("rule pack name 'p'"));
}

#[test]
fn rejects_cross_kind_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"],
              "specifiers": ["moment"], "effects": ["network"], "exports": ["default"],
              "ignoreTypeOnly": true },
            { "id": "b", "kind": "banned-import", "specifiers": ["moment"],
              "callees": ["fetch"], "effects": ["network"], "exports": ["default"] },
            { "id": "c", "kind": "banned-effect", "effects": ["network"],
              "callees": ["fetch"], "specifiers": ["moment"], "exports": ["default"],
              "ignoreTypeOnly": true },
            { "id": "d", "kind": "banned-export", "exports": ["default"],
              "callees": ["fetch"], "specifiers": ["moment"], "effects": ["network"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    let joined = errors
        .iter()
        .map(|e| e.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("`specifiers` applies only to banned-import"));
    assert!(joined.contains("`ignoreTypeOnly` applies only to banned-import and banned-export"));
    assert!(joined.contains("`callees` applies only to banned-call"));
    assert!(joined.contains("`effects` applies only to banned-effect"));
    assert!(joined.contains("`exports` applies only to banned-export"));
}

#[test]
fn accepts_allow_names_on_banned_import_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-import", "specifiers": ["three"],
              "allowNames": ["Vector3", "default"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs[0].rules[0].allow_names, ["Vector3", "default"]);
}

#[test]
fn rejects_allow_names_on_other_kinds_and_inexact_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"], "allowNames": ["x"] },
            { "id": "b", "kind": "banned-effect", "effects": ["network"], "allowNames": ["x"] },
            { "id": "c", "kind": "banned-export", "exports": ["default"], "allowNames": ["x"] },
            { "id": "d", "kind": "gdp-proof-producer", "allowedFiles": ["src/**"], "allowNames": ["x"] },
            { "id": "e", "kind": "banned-import", "specifiers": ["three"],
              "allowNames": ["Vector*", "*", " "] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    let joined = errors
        .iter()
        .map(|e| e.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    for id in ["a", "b", "c", "d"] {
        assert!(
            joined.contains(&format!(
                "rule '{id}': `allowNames` applies only to banned-import rules"
            )),
            "{joined}"
        );
    }
    assert!(
        joined.contains(
            "rule 'e': `allowNames` entry `Vector*` contains `*`; entries are exact imported names, not globs"
        ),
        "{joined}"
    );
    assert!(
        joined.contains("rule 'e': `allowNames` entry `*` contains `*`"),
        "{joined}"
    );
    assert!(
        joined.contains("rule 'e': `allowNames` entries must not be empty"),
        "{joined}"
    );
}

#[test]
fn rejects_missing_kind_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call" },
            { "id": "b", "kind": "banned-import" },
            { "id": "c", "kind": "banned-effect" },
            { "id": "d", "kind": "banned-export" }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    let joined = errors
        .iter()
        .map(|e| e.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("must list at least one `callees` pattern"));
    assert!(joined.contains("must list at least one `specifiers` entry"));
    assert!(joined.contains("must list at least one `effects` entry"));
    assert!(joined.contains("must list at least one `exports` entry"));
}

#[test]
fn loads_banned_export_rule() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "no-default", "kind": "banned-export",
              "exports": ["default", "internal*"], "ignoreTypeOnly": true }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs[0].rules[0].kind, RulePackRuleKind::BannedExport);
    assert_eq!(packs[0].rules[0].exports, vec!["default", "internal*"]);
    assert!(packs[0].rules[0].ignore_type_only);
}

#[test]
fn rejects_invalid_banned_export_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "bad", "kind": "banned-export",
              "exports": ["", "*", "a*b"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    let joined = errors
        .iter()
        .map(|e| e.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("export pattern must not be empty"));
    assert!(joined.contains("may only use a single trailing `*` after a prefix"));
    assert!(joined.contains("may only use `*` as a single trailing prefix wildcard"));
}

#[test]
fn rejects_inert_callee_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call",
              "callees": ["*", "a..b", "child*", "a.*.b"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert_eq!(errors.len(), 4);
}

#[test]
fn rejects_glob_specifiers() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-import", "specifiers": ["moment/**"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("segment-aware, not glob"));
}

#[test]
fn accepts_trailing_star_deep_import_specifier() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "no-ui-deep-imports", "kind": "banned-import",
              "specifiers": ["@org/ui/*"] }
        ] }"#,
    );
    let packs = load_rule_packs(dir.path(), &[path]).unwrap();
    assert_eq!(packs[0].rules[0].specifiers, vec!["@org/ui/*"]);
}

#[test]
fn rejects_non_trailing_star_import_specifier() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "bad-deep-imports", "kind": "banned-import",
              "specifiers": ["@org/*/x"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("single trailing `/*`"));
}

#[test]
fn rejects_traversal_globs() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_pack(
        dir.path(),
        "policy.json",
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"],
              "files": ["../outside/**"] }
        ] }"#,
    );
    let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
    assert!(errors[0].message.contains("invalid `files` glob"));
}

#[test]
fn rejects_missing_pack_file_and_bad_extension() {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path(), "policy.toml", "version = 1");
    let errors =
        load_rule_packs(dir.path(), &["missing.json".into(), "policy.toml".into()]).unwrap_err();
    assert_eq!(errors.len(), 2);
    assert!(errors[0].message.contains("failed to read rule pack"));
    assert!(
        errors[1]
            .message
            .contains("unsupported rule pack extension")
    );
}

#[test]
fn rejects_paths_outside_root() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("project");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(
        dir.path().join("outside.json"),
        r#"{ "version": 1, "name": "p", "rules": [
            { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
        ] }"#,
    )
    .unwrap();
    let errors = load_rule_packs(&inner, &["../outside.json".into()]).unwrap_err();
    assert!(errors[0].message.contains("outside the project root"));
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn outside_paths_get_one_message_whether_or_not_they_exist() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("project");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(dir.path().join("outside.json"), "{}").unwrap();
    let existing = load_rule_packs(&inner, &["../outside.json".into()]).unwrap_err();
    let missing = load_rule_packs(&inner, &["../missing.json".into()]).unwrap_err();
    assert!(existing[0].message.contains("outside the project root"));
    assert_eq!(existing[0].message, missing[0].message);
}

#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn rejects_a_pack_link_to_a_device_outside_the_root() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/dev/null", dir.path().join("policy.json")).unwrap();
    let errors = load_rule_packs(dir.path(), &["policy.json".into()]).unwrap_err();
    assert!(
        errors[0].message.contains("outside the project root"),
        "{}",
        errors[0].message
    );
}

#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn rejects_a_pack_link_to_a_pipe_inside_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(dir.path().join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo must create the test pipe");
    std::os::unix::fs::symlink("pipe", dir.path().join("policy.json")).unwrap();
    let errors = load_rule_packs(dir.path(), &["policy.json".into()]).unwrap_err();
    assert!(
        errors[0].message.contains("not a regular file"),
        "{}",
        errors[0].message
    );
}

#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn a_dot_dot_after_a_pack_link_is_outside_whether_or_not_the_file_exists() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dunce::canonicalize(dir.path()).unwrap();
    let root = outer.join("project");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(outer.join("policy.json"), valid_pack_json()).unwrap();
    std::os::unix::fs::symlink(&root, root.join("sub/home")).unwrap();
    let existing = load_rule_packs(&root, &["sub/home/../../policy.json".into()]).unwrap_err();
    let missing = load_rule_packs(&root, &["sub/home/../../missing.json".into()]).unwrap_err();
    assert!(existing[0].message.contains("outside the project root"));
    assert_eq!(existing[0].message, missing[0].message);
}

#[test]
fn schema_validates_doc_example_shape() {
    let schema = RulePackDef::json_schema();
    for key in ["version", "name", "rules"] {
        assert!(schema["properties"].get(key).is_some(), "missing {key}");
    }

    let pack: RulePackDef = serde_json::from_str(valid_pack_json()).unwrap();
    assert_eq!(pack.version, 1);
}

#[test]
fn inline_rule_pack_ref_deserializes_validates_and_preserves_unknown_field_errors() {
    let dir = tempfile::tempdir().unwrap();
    let json = r#"[
        "packs/ext.json",
        {
            "version": 1,
            "name": "inline-policy",
            "rules": [
                {
                    "id": "no-legacy-root",
                    "kind": "banned-import",
                    "specifiers": ["effect"],
                    "denyNames": ["runSync"],
                    "matchSubpaths": false
                }
            ]
        }
    ]"#;
    let refs: Vec<RulePackRef> = serde_json::from_str(json).unwrap();
    assert_eq!(refs[0].as_path(), Some("packs/ext.json"));
    assert!(refs[1].as_inline().is_some());

    let loaded = load_rule_packs(dir.path(), std::slice::from_ref(&refs[1])).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].name, "inline-policy");
    assert_eq!(loaded[0].rules[0].deny_names, ["runSync"]);
    assert!(!loaded[0].rules[0].match_subpaths);

    // Custom visitor preserves exact unknown-field errors instead of an untagged catch-all.
    let bad = r#"{"version": 1, "name": "bad", "unknownKey": true, "rules": []}"#;
    let err = serde_json::from_str::<RulePackRef>(bad)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("unknown field `unknownKey`"),
        "expected exact unknown-field error, got: {err}"
    );
}

#[test]
fn validates_deny_names_and_match_subpaths_constraints() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            serde_json::json!({
                "id": "both",
                "kind": "banned-import",
                "specifiers": ["pkg"],
                "allowNames": ["a"],
                "denyNames": ["b"]
            }),
            "mutually exclusive",
        ),
        (
            serde_json::json!({
                "id": "glob-deny",
                "kind": "banned-import",
                "specifiers": ["pkg"],
                "denyNames": ["foo*"]
            }),
            "`denyNames` entry `foo*` contains `*`",
        ),
        (
            serde_json::json!({
                "id": "exact-star",
                "kind": "banned-import",
                "specifiers": ["pkg/*"],
                "matchSubpaths": false
            }),
            "`matchSubpaths: false`",
        ),
        (
            serde_json::json!({
                "id": "wrong-kind-deny",
                "kind": "banned-call",
                "callees": ["eval"],
                "denyNames": ["x"]
            }),
            "`denyNames` applies only to banned-import rules",
        ),
        (
            serde_json::json!({
                "id": "wrong-kind-subpaths",
                "kind": "banned-call",
                "callees": ["eval"],
                "matchSubpaths": false
            }),
            "`matchSubpaths` applies only to banned-import rules",
        ),
    ];
    for (rule, expected) in cases {
        let def: RulePackDef = serde_json::from_value(serde_json::json!({
            "version": 1,
            "name": "p",
            "rules": [rule]
        }))
        .unwrap();
        let errs = load_rule_packs(dir.path(), &[RulePackRef::Inline(Box::new(def))]).unwrap_err();
        assert!(
            errs.iter().any(|e| e.message.contains(expected)),
            "expected '{expected}', got: {errs:?}"
        );
    }
}
