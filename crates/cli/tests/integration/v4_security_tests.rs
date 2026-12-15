use std::fs;
use std::path::Path;

use crate::common::{parse_json, run_fallow_raw};

fn write_security_fixture(root: &Path, config: &str) {
    fs::write(
        root.join("package.json"),
        r#"{"name": "v4-sec-fixture", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/secret.ts"),
        "export const dbUrl = process.env.DATABASE_URL;\n",
    )
    .unwrap();
    fs::write(
        root.join("src/client.tsx"),
        "\"use client\";\nimport { dbUrl } from \"./secret\";\nexport const view = () => dbUrl;\n",
    )
    .unwrap();
    fs::write(
        root.join("src/sinks.ts"),
        "import { exec } from \"node:child_process\";\n\
         export function runCmd(cmd: string) {\n\
           return exec(cmd);\n\
         }\n\
         export function runEval(code: string) {\n\
           return eval(code);\n\
         }\n\
         export const token = \"ghp_1234567890abcdefghijklmnopqrstuvwxyz1234\";\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "export { view } from \"./client\";\nexport { runCmd, runEval, token } from \"./sinks\";\n",
    )
    .unwrap();
    fs::write(root.join(".fallowrc.json"), config).unwrap();
}

fn security_json(root: &Path, extra_args: &[&str]) -> (i32, serde_json::Value) {
    let mut args = vec![
        "security",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--no-cache",
        "--quiet",
    ];
    args.extend_from_slice(extra_args);
    let out = run_fallow_raw(&args);
    let json = parse_json(&out);
    (out.code, json)
}

fn finding_rules(json: &serde_json::Value) -> Vec<String> {
    let mut rules: Vec<String> = json["security_findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            f["category"]
                .as_str()
                .unwrap_or_else(|| f["kind"].as_str().unwrap())
                .to_owned()
        })
        .collect();
    rules.sort();
    rules
}

#[test]
fn v4_explicit_off_stays_off_and_opt_in_rules_require_direct_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Explicit `off` on `security-sinks` and `server-leaks` stays off on `fallow security`.
    write_security_fixture(
        root,
        r#"{"rules": {"security-sinks": "off", "server-leaks": "off"}}"#,
    );
    let (code, json) = security_json(root, &[]);
    assert_eq!(code, 0, "{json}");
    assert!(finding_rules(&json).is_empty(), "{json}");
    assert_eq!(json["config"]["rules"]["security_sink"]["effective"], "off");
    assert_eq!(
        json["config"]["rules"]["security_client_server_leak"]["effective"],
        "off"
    );

    // `security-sinks: "warn"` enables non-opt-in sinks, never `hardcoded-secret`.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"security-sinks": "warn", "server-leaks": "off"}}"#,
    )
    .unwrap();
    let (code, json) = security_json(root, &[]);
    assert_eq!(code, 0, "{json}");
    let rules = finding_rules(&json);
    assert!(rules.contains(&"command-injection".to_owned()), "{rules:?}");
    assert!(rules.contains(&"code-injection".to_owned()), "{rules:?}");
    assert!(!rules.contains(&"hardcoded-secret".to_owned()), "{rules:?}");

    // Specific code beats group in same object, and naming opt-in code enables it.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"security-sinks": "off", "hardcoded-secret": "error", "server-leaks": "off"}}"#,
    )
    .unwrap();
    let (code, json) = security_json(root, &[]);
    assert_eq!(
        code, 1,
        "error severity on hardcoded-secret should fail gate: {json}"
    );
    assert_eq!(finding_rules(&json), vec!["hardcoded-secret"]);
}

#[test]
fn mixing_legacy_and_v4_security_settings_fails_with_exit_2() {
    let cases = [
        r#"{"rules": {"security-sink": "warn", "security-sinks": "warn"}}"#,
        r#"{"rules": {"security-sink": "warn", "command-injection": "error"}}"#,
        r#"{"rules": {"security-client-server-leak": "warn", "server-leaks": "warn"}}"#,
        r#"{"rules": {"security-sinks": "warn"}, "security": {"categories": {"exclude": ["command-injection"]}}}"#,
        r#"{"rules": {"security-sink": "warn"}, "security": {"candidates": ["security-sinks"]}}"#,
    ];
    for config in cases {
        let dir = tempfile::tempdir().unwrap();
        write_security_fixture(dir.path(), config);
        let (code, json) = security_json(dir.path(), &[]);
        assert_eq!(code, 2, "expected exit 2 for {config}: {json}");
        assert!(
            json["message"]
                .as_str()
                .unwrap_or_default()
                .contains("Cannot mix legacy security setting"),
            "unexpected error for {config}: {json}"
        );
    }

    // Cross-file extends mixing also exits 2.
    let dir = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir.path(),
        r#"{"extends": "./base.json", "rules": {"command-injection": "error"}}"#,
    );
    fs::write(
        dir.path().join("base.json"),
        r#"{"rules": {"security-sink": "warn"}}"#,
    )
    .unwrap();
    let (code, json) = security_json(dir.path(), &[]);
    assert_eq!(code, 2, "{json}");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Cannot mix legacy security setting"),
        "{json}"
    );
}

#[test]
fn security_candidates_validates_rule_names_on_v359() {
    let dir = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir.path(),
        r#"{"security": {"candidates": ["security-sinks", "not-a-real-rule"]}}"#,
    );
    let (code, json) = security_json(dir.path(), &[]);
    assert_eq!(code, 2, "{json}");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("not-a-real-rule"),
        "{json}"
    );
}

#[test]
fn migrate_v4_security_categories_preserves_security_findings_and_exit_code() {
    // 1. include + exclude + error severity + --preserve-v3-defaults
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_security_fixture(
        root,
        r#"{
            "rules": {"security-sink": "error"},
            "security": {
                "categories": {
                    "include": ["command-injection", "code-injection"],
                    "exclude": ["code-injection"]
                },
                "requestReceivers": ["myReq"]
            }
        }"#,
    );
    let (before_code, before_json) = security_json(root, &[]);
    assert_eq!(before_code, 1, "{before_json}");
    let before_rules = finding_rules(&before_json);
    assert!(before_rules.contains(&"command-injection".to_owned()));
    assert!(!before_rules.contains(&"code-injection".to_owned()));

    let migrate = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--preserve-v3-defaults",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(migrate.code, 0, "{}\n{}", migrate.stdout, migrate.stderr);
    let migrated: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap()).unwrap();
    assert_eq!(migrated["rules"]["security-sinks"], "off");
    assert_eq!(migrated["rules"]["command-injection"], "error");
    assert!(migrated["rules"].get("code-injection").is_none());
    assert!(migrated["security"].get("categories").is_none());
    assert_eq!(
        migrated["security"]["requestReceivers"],
        serde_json::json!(["myReq"])
    );
    assert_eq!(
        migrated["security"]["candidates"],
        serde_json::json!(["command-injection", "server-leaks"])
    );

    let (after_code, after_json) = security_json(root, &[]);
    assert_eq!(after_code, before_code);
    assert_eq!(finding_rules(&after_json), before_rules);

    // Repeat run is idempotent.
    let again = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--preserve-v3-defaults",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(again.code, 0, "{}\n{}", again.stdout, again.stderr);
    assert!(parse_json(&again)["changes"].as_array().unwrap().is_empty());

    // 2. Default migration (no --preserve-v3-defaults) never writes security.candidates.
    let dir2 = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir2.path(),
        r#"{"security": {"categories": {"exclude": ["code-injection"]}}}"#,
    );
    let migrate2 = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        dir2.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(migrate2.code, 0, "{}\n{}", migrate2.stdout, migrate2.stderr);
    let migrated2: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir2.path().join(".fallowrc.json")).unwrap())
            .unwrap();
    assert_eq!(migrated2["rules"]["code-injection"], "off");
    assert!(migrated2.get("security").is_none());
}

#[test]
fn migrate_v4_handles_empty_include_opt_in_excludes_and_dropped_category_ids() {
    // 1. Empty include writes `security-sinks: "off"` and keeps security parity.
    let dir = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir.path(),
        r#"{"security": {"categories": {"include": []}}}"#,
    );
    let (before_code, before_json) = security_json(dir.path(), &[]);
    let before_rules = finding_rules(&before_json);
    assert_eq!(before_rules, vec!["client-server-leak"]);

    let out = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--preserve-v3-defaults",
        "--root",
        dir.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let migrated: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join(".fallowrc.json")).unwrap())
            .unwrap();
    assert_eq!(migrated["rules"]["security-sinks"], "off");
    assert_eq!(
        migrated["security"]["candidates"],
        serde_json::json!(["server-leaks"])
    );
    let (after_code, after_json) = security_json(dir.path(), &[]);
    assert_eq!(after_code, before_code);
    assert_eq!(finding_rules(&after_json), before_rules);

    // 2. Fully excluded include also writes `security-sinks: "off"`.
    let dir2 = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir2.path(),
        r#"{"security": {"categories": {"include": ["command-injection"], "exclude": ["command-injection"]}}}"#,
    );
    let out2 = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        dir2.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out2.code, 0, "{}\n{}", out2.stdout, out2.stderr);
    let migrated2: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir2.path().join(".fallowrc.json")).unwrap())
            .unwrap();
    assert_eq!(migrated2["rules"]["security-sinks"], "off");
    assert!(migrated2["rules"].get("command-injection").is_none());

    // 3. Unknown and graph IDs are dropped with notes; opt-in excludes get explicit `"off"`.
    let dir3 = tempfile::tempdir().unwrap();
    write_security_fixture(
        dir3.path(),
        r#"{"security": {"categories": {"exclude": ["hardcoded-secret", "client-server-leak", "unknown-cat"]}}}"#,
    );
    let out3 = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        dir3.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out3.code, 0, "{}\n{}", out3.stdout, out3.stderr);
    let notes = parse_json(&out3)["notes"].as_array().unwrap().clone();
    assert!(
        notes.iter().any(|n| n
            .as_str()
            .unwrap_or_default()
            .contains("client-server-leak")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().unwrap_or_default().contains("unknown-cat")),
        "{notes:?}"
    );
    let migrated3: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir3.path().join(".fallowrc.json")).unwrap())
            .unwrap();
    assert_eq!(migrated3["rules"]["hardcoded-secret"], "off");
    assert!(migrated3["rules"].get("client-server-leak").is_none());
    assert!(migrated3["rules"].get("unknown-cat").is_none());
}

#[test]
fn security_rule_selection_and_per_code_suppressions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_security_fixture(root, "{}");

    // `--only-rules command-injection` keeps only command-injection.
    let (code, json) = security_json(root, &["--only-rules", "command-injection"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(finding_rules(&json), vec!["command-injection"]);

    // `--only-rules hardcoded-secret` enables the opt-in rule directly.
    let (code, json) = security_json(root, &["--only-rules", "hardcoded-secret"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(finding_rules(&json), vec!["hardcoded-secret"]);

    // `--only-rules server-leaks` keeps only server leaks.
    let (code, json) = security_json(root, &["--only-rules", "server-leaks"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(finding_rules(&json), vec!["client-server-leak"]);

    // `--skip-rules security-sinks` keeps only server leaks.
    let (code, json) = security_json(root, &["--skip-rules", "security-sinks"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(finding_rules(&json), vec!["client-server-leak"]);

    // `--only-rules <code>` never overrides an explicit config `"off"`.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"command-injection": "off", "hardcoded-secret": "off"}}"#,
    )
    .unwrap();
    let (code, json) = security_json(
        root,
        &["--only-rules", "command-injection,hardcoded-secret"],
    );
    assert_eq!(code, 0, "{json}");
    assert!(finding_rules(&json).is_empty(), "{json}");

    // Legacy `security.categories.include` exclusion also stays excluded under `--only-rules`.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"security": {"categories": {"include": ["command-injection"]}}}"#,
    )
    .unwrap();
    let (code, json) = security_json(root, &["--only-rules", "code-injection"]);
    assert_eq!(code, 0, "{json}");
    assert!(finding_rules(&json).is_empty(), "{json}");

    // Restore clean config for inline suppression test.
    fs::write(root.join(".fallowrc.json"), "{}").unwrap();

    // Per-code inline suppression silences only the matching sink code.
    fs::write(
        root.join("src/sinks.ts"),
        "import { exec } from \"node:child_process\";\n\
         export function runCmd(cmd: string) {\n\
           // fallow-ignore-next-line command-injection -- validated caller\n\
           return exec(cmd);\n\
         }\n\
         export function runEval(code: string) {\n\
           return eval(code);\n\
         }\n",
    )
    .unwrap();
    let (code, json) = security_json(root, &["--only-rules", "security-sinks"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(finding_rules(&json), vec!["code-injection"]);

    // Path-level override disables a specific code on matching files.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "rules": {"security-sinks": "error", "server-leaks": "off"},
            "overrides": [{"files": ["src/sinks.ts"], "rules": {"code-injection": "off"}}]
        }"#,
    )
    .unwrap();
    let (code, json) = security_json(root, &[]);
    assert_eq!(code, 0, "{json}");
    assert!(finding_rules(&json).is_empty(), "{json}");

    // Stale per-code security suppression is detected by dead-code stale-suppressions
    // when the corresponding v4 security rule is enabled.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"command-injection": "warn", "stale-suppression": "warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/sinks.ts"),
        "export function safe() {\n\
           // fallow-ignore-next-line command-injection -- no longer calls exec\n\
           return 42;\n\
         }\n",
    )
    .unwrap();
    let stale_out = run_fallow_raw(&[
        "dead-code",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--no-cache",
        "--quiet",
    ]);
    let stale_json = parse_json(&stale_out);
    assert!(
        stale_json["stale_suppressions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["origin"]["issue_kind"] == "command-injection"),
        "expected stale command-injection suppression in {stale_json}"
    );
}
