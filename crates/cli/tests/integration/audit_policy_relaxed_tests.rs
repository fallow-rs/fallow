//! End-to-end tests of the `policy-relaxed` weakening kind and the
//! `policy_changes` records of `fallow audit` (issue #6135).

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

/// A project whose base commit has `config` as its Fallow config.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "policy-relaxed", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(dir.join("src/index.ts"), "export const a = 1;\n").unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

fn audit_json(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let mut args = vec![
        "audit", "--root", root, "--base", "main", "--quiet", "--format", "json",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output.code, json)
}

#[test]
fn disabling_the_weakening_gate_in_config_fails_the_cli_gate() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": true}}"#);
    fs::write(
        tmp.path().join(".fallowrc.json"),
        "{\n  \"audit\": {\n    \"failOnWeakening\": false\n  }\n}\n",
    )
    .unwrap();

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 1, "{json}");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "fail", "{json}");
    assert_eq!(gate["observed"], 1.0);
    assert_eq!(gate["threshold_label"], "policy-relaxed");

    let changes = json["policy_changes"].as_array().expect("policy_changes");
    assert_eq!(changes.len(), 1, "{json}");
    let change = &changes[0];
    assert_eq!(change["key"], "audit.failOnWeakening");
    assert_eq!(change["classification"], "relaxed");
    assert_eq!(change["before"], true);
    assert_eq!(change["after"], false);
    assert_eq!(change["base_path"], ".fallowrc.json");
    assert_eq!(change["head_path"], ".fallowrc.json");

    let (_, brief) = audit_json(tmp.path(), &["--brief"]);
    let signals: Vec<_> = brief["weakening"]
        .as_array()
        .expect("weakening array")
        .iter()
        .filter(|signal| signal["kind"] == "policy-relaxed")
        .collect();
    assert_eq!(signals.len(), 1, "{brief}");
    assert_eq!(signals[0]["file"], ".fallowrc.json");
}

#[test]
fn a_reorder_gives_no_record_and_a_kind_swap_relaxes() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": ["test-weakened", "threshold-lowered"]}}"#);
    fs::write(
        tmp.path().join(".fallowrc.json"),
        "{\n  \"audit\": {\"failOnWeakening\": [\n    \"threshold-lowered\",\n    \"test-weakened\"\n  ]}\n}\n",
    )
    .unwrap();
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 0, "{json}");
    assert!(json.get("policy_changes").is_none(), "{json}");

    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{"audit": {"failOnWeakening": ["threshold-lowered", "suppression-added"]}}"#,
    )
    .unwrap();
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["policy_changes"][0]["classification"], "relaxed");
    assert!(
        json["policy_changes"][0]["evidence"]
            .as_str()
            .unwrap_or_default()
            .contains("test-weakened"),
        "{json}"
    );
}

#[test]
fn a_stricter_gate_is_an_edit_that_passes() {
    let tmp = fixture("{}");
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{"audit": {"gate": "all", "failOnWarnings": true}}"#,
    )
    .unwrap();
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 0, "{json}");
    let classes: Vec<_> = json["policy_changes"]
        .as_array()
        .expect("policy_changes")
        .iter()
        .map(|change| change["classification"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(classes, ["edited", "edited"], "{json}");
}

#[test]
fn removing_a_seal_relaxes_the_source() {
    let tmp = fixture(r#"{"sealed": true, "extends": "./base.json"}"#);
    fs::write(tmp.path().join("base.json"), "{}").unwrap();
    commit_all(tmp.path(), "base config");
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{"extends": "./base.json"}"#,
    )
    .unwrap();
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 1, "{json}");
    let change = &json["policy_changes"][0];
    assert_eq!(change["key"], "sealed", "{json}");
    assert_eq!(change["classification"], "relaxed");
}
