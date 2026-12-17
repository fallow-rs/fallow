use std::fs;
use std::path::Path;

#[test]
fn cache_formats_stay_in_the_v3_range() {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").unwrap();
    let crates = Path::new(&manifest).parent().unwrap();
    for (file, name) in [
        ("api/src/mutation/dry_run_cache/mod.rs", "FORMAT_VERSION"),
        ("api/src/mutation/journal/mod.rs", "JOURNAL_FORMAT"),
        ("api/src/mutation/recorded_args/mod.rs", "STORE_FORMAT"),
        (
            "api/src/mutation/recorded_args/witnesses.rs",
            "WITNESS_FORMAT",
        ),
        ("api/src/mutation/result_cache/mod.rs", "FORMAT_VERSION"),
        ("api/src/runtime/mutation_test_run.rs", "PLAN_FORMAT"),
        ("api/src/runtime/mutation_test_run_read.rs", "FACTS_FORMAT"),
        (
            "cli/src/audit_cache.rs",
            "AUDIT_BASE_SNAPSHOT_CACHE_VERSION",
        ),
        ("cli/src/coverage/credentials.rs", "CREDENTIALS_VERSION"),
        ("cli/src/coverage/mod.rs", "SETUP_STATE_SCHEMA_VERSION"),
        ("cli/src/impact.rs", "STORE_SCHEMA_VERSION"),
        ("cli/src/license/mod.rs", "LICENSE_STATUS_SCHEMA_VERSION"),
        (
            "cli/src/security.rs",
            "SECURITY_BASE_SNAPSHOT_CACHE_VERSION",
        ),
        ("cli/src/telemetry.rs", "CONFIG_SCHEMA_VERSION"),
        ("cli/src/telemetry.rs", "TELEMETRY_SCHEMA_VERSION"),
        ("cli/src/walkthrough_state.rs", "VIEWED_STATE_VERSION"),
        ("engine/src/churn.rs", "CHURN_CACHE_VERSION"),
        ("engine/src/flag_age.rs", "CACHE_VERSION"),
        ("extract/src/cache/types.rs", "CACHE_VERSION"),
        ("extract/src/cache/types.rs", "DUPES_CACHE_VERSION"),
        ("graph/src/cache/mod.rs", "GRAPH_CACHE_VERSION"),
        (
            "output/src/health_vital_signs.rs",
            "SNAPSHOT_SCHEMA_VERSION",
        ),
    ] {
        let source = fs::read_to_string(crates.join(file)).unwrap();
        let value = source
            .split_once(&format!("const {name}:"))
            .and_then(|(_, s)| s.split_once('='))
            .and_then(|(_, s)| s.split_once(';'))
            .and_then(|(s, _)| s.trim().replace('_', "").parse::<u64>().ok());
        assert!(value.is_some_and(|v| v < 4000), "{file} {name} = {value:?}");
    }
    for (file, identity) in [
        (
            "api/src/similar_code/cache.rs",
            r#"const MAGIC: &[u8; 8] = b"FSCVEC03";"#,
        ),
        (
            "engine/src/repo_refs.rs",
            r#"const RAW_MATERIALIZATION_MARKER: &str = "fallow-raw-materialized-v1";"#,
        ),
        (
            "engine/src/repo_refs_scope.rs",
            r#"const SCOPE_RULES_VERSION: &str = "rules-3";"#,
        ),
        (
            "cli/src/update_check.rs",
            "const CACHE_SCHEMA_VERSION: u8 = 1;",
        ),
    ] {
        assert!(
            fs::read_to_string(crates.join(file))
                .unwrap()
                .contains(identity),
            "{file} {identity}"
        );
    }
}

#[test]
fn every_v4_default_has_a_recognized_rule_name() {
    let defaults: serde_json::Value =
        serde_json::from_str(include_str!("../../src/migrate/v4/v4-defaults.json")).unwrap();
    let missing: Vec<_> = defaults
        .as_object()
        .unwrap()
        .keys()
        .filter(|name| !fallow_config::is_known_rule_name(name))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn accepts_v4_settings_and_reports_one_note_for_both_rule_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    let rules = serde_json::json!({"invalid-suppression-marker":"error","invalid-threshold-override":"off","code-duplication":"warn"});
    let config = serde_json::json!({"audit":{"failOnFindings":true,"failOnWarnings":true,"worsenedTolerance":{"cyclomatic":2,"cognitive":3,"lines":5}},"rules":rules,"overrides":[{"files":["**"],"rules":rules}]});
    fs::write(&path, config.to_string()).unwrap();
    let settings = fallow_config::FallowConfig::load(&path).unwrap();
    assert_eq!(settings.audit.fail_on_warnings, Some(true));
    let run = || {
        crate::common::run_fallow_raw_with_env(
            &[
                "dead-code",
                "--root",
                dir.path().to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
            &[("RUST_LOG", "warn")],
        )
    };
    let output = run();
    assert_eq!(
        output.stderr.matches("have no effect in v3").count(),
        1,
        "{}",
        output.stderr
    );
    fs::write(
        path,
        r#"{"audit":{"failOnFindings":false,"failOnWarnings":true}}"#,
    )
    .unwrap();
    assert_eq!(run().code, 2);
}

#[test]
fn narrow_root_warns_about_moved_paths_and_unlisted_plugins_only() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let plugins = app.join(".fallow/plugins");
    fs::create_dir_all(&plugins).unwrap();
    fs::write(app.join("index.ts"), "export const entry = 1;").unwrap();
    fs::write(app.join("package.json"), "{}").unwrap();
    fs::write(plugins.join("extra.json"), r#"{"name":"extra"}"#).unwrap();
    fs::write(dir.path().join(".fallowrc.json"),r#"{"entry":["app/index.ts"],"cache":{"dir":"cache"},"ignorePatterns":["**/generated/**"]}"#).unwrap();
    let output = crate::common::run_fallow_raw_with_env(
        &[
            "dead-code",
            "--root",
            app.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
        &[("RUST_LOG", "warn")],
    );
    assert!(
        output.stderr.contains("ancestor config directory: entry"),
        "{}",
        output.stderr
    );
    assert!(
        output
            .stderr
            .contains("ancestor config: app/.fallow/plugins/extra.json"),
        "{}",
        output.stderr
    );
    assert!(!output.stderr.contains("cache.dir"));
    assert!(!output.stderr.contains("ignorePatterns"));
}

#[test]
fn migration_recognizes_every_v3_suppression_token() {
    let dir = tempfile::tempdir().unwrap();
    let tokens = fallow_types::suppress::KNOWN_ISSUE_KIND_NAMES.join(", ");
    fs::write(
        dir.path().join("index.ts"),
        format!("// fallow-ignore-next-line {tokens}, unknown-probe\nexport const x = 1;\n"),
    )
    .unwrap();
    let output = crate::common::run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        dir.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = crate::common::parse_json(&output);
    let unknown: Vec<_> = json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter(|note| note.contains("is not a rule code"))
        .collect();
    assert_eq!(unknown.len(), 1, "{unknown:?}");
    assert!(unknown[0].contains("unknown-probe"), "{unknown:?}");
}

#[test]
fn disabling_the_dead_code_gate_preserves_the_error_count() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"example","main":"index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("index.ts"), "export const entry = 1;").unwrap();
    fs::write(root.join("orphan.ts"), "export const unused = 1;").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-files":"error"}}"#,
    )
    .unwrap();
    for enforced in [true, false] {
        let mut args = vec![
            "dead-code",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ];
        if !enforced {
            args.push("--no-findings-gate");
        }
        let output = crate::common::run_fallow_raw(&args);
        assert_eq!(output.code, i32::from(enforced), "{}", output.stderr);
        let json = crate::common::parse_json(&output);
        let gate = &json["gate_outcomes"]["error-severity-findings"];
        assert_eq!(gate["status"], "fail");
        assert_eq!(gate["enforced"], enforced);
        assert_eq!(gate["observed"], 1.0);
    }
}
