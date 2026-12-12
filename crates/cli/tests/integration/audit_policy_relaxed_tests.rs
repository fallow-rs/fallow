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

#[test]
fn a_relaxed_root_config_outside_the_scope_still_fails() {
    let tmp = fixture(r#"{"audit": {"failOnWarnings": true}}"#);
    fs::write(tmp.path().join(".fallowrc.json"), "{}").unwrap();
    fs::write(tmp.path().join("src/index.ts"), "export const a = 2;\n").unwrap();
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=policy-relaxed", "src"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["policy_changes"][0]["key"], "audit.failOnWarnings");
    assert_eq!(json["policy_changes"][0]["classification"], "relaxed");
}

#[test]
fn a_changed_npm_config_package_fails_the_gate_as_unknown() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    let package = dir.join("node_modules/@acme/config");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name": "@acme/config", "version": "1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        package.join(".fallowrc.json"),
        r#"{"audit": {"failOnWarnings": true}}"#,
    )
    .unwrap();
    fs::write(dir.join(".gitignore"), "node_modules\n").unwrap();
    let manifest = |spec: &str| {
        format!(
            "{{\n  \"name\": \"app\",\n  \"main\": \"src/index.ts\",\n  \"devDependencies\": {{\n    \"@acme/config\": \"{spec}\"\n  }}\n}}\n"
        )
    };
    fs::write(dir.join("package.json"), manifest("1.0.0")).unwrap();
    fs::write(dir.join("src/index.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"extends": "npm:@acme/config"}"#,
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");

    fs::write(dir.join("package.json"), manifest("file:./vendor/config")).unwrap();
    fs::write(
        package.join(".fallowrc.json"),
        r#"{"audit": {"failOnWarnings": false}}"#,
    )
    .unwrap();
    let (code, json) = audit_json(dir, &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 1, "{json}");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["observed"], 0.0, "{json}");
    let changes = json["policy_changes"].as_array().expect("policy_changes");
    assert!(
        changes
            .iter()
            .all(|change| change["classification"] == "unknown" && change["base_known"] == false),
        "{json}"
    );

    // A change that does not touch the package gives no record.
    fs::write(dir.join("package.json"), manifest("1.0.0")).unwrap();
    fs::write(dir.join("src/index.ts"), "export const a = 2;\n").unwrap();
    let (code, json) = audit_json(dir, &["--fail-on-weakening=policy-relaxed"]);
    assert_eq!(code, 0, "{json}");
    assert!(json.get("policy_changes").is_none(), "{json}");
}

#[test]
fn an_explicit_config_file_is_the_one_that_compares() {
    let tmp = fixture("{}");
    fs::write(tmp.path().join("ci.json"), r#"{"audit": {"gate": "all"}}"#).unwrap();
    commit_all(tmp.path(), "ci config");
    fs::write(
        tmp.path().join("ci.json"),
        r#"{"audit": {"gate": "new-only"}}"#,
    )
    .unwrap();
    let config = tmp.path().join("ci.json");
    let (code, json) = audit_json(
        tmp.path(),
        &[
            "--config",
            config.to_str().unwrap(),
            "--fail-on-weakening=policy-relaxed",
        ],
    );
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["policy_changes"][0]["key"], "audit.gate", "{json}");
    assert_eq!(json["policy_changes"][0]["classification"], "relaxed");
    assert_eq!(json["policy_changes"][0]["head_path"], "ci.json");
}

#[cfg(unix)]
#[test]
fn a_symlink_at_the_explicit_config_path_compares_with_the_base_file() {
    let tmp = fixture("{}");
    fs::write(tmp.path().join("ci.json"), r#"{"audit": {"gate": "all"}}"#).unwrap();
    commit_all(tmp.path(), "ci config");
    fs::write(tmp.path().join("relaxed.json"), "{}").unwrap();
    fs::remove_file(tmp.path().join("ci.json")).unwrap();
    std::os::unix::fs::symlink("relaxed.json", tmp.path().join("ci.json")).unwrap();
    let config = tmp.path().join("ci.json");
    let (code, json) = audit_json(
        tmp.path(),
        &[
            "--config",
            config.to_str().unwrap(),
            "--fail-on-weakening=policy-relaxed",
        ],
    );
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["policy_changes"][0]["classification"], "relaxed",
        "{json}"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_parent_of_the_explicit_config_compares_with_the_base_file() {
    let tmp = fixture("{}");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("cfg")).unwrap();
    fs::write(dir.join("cfg/ci.json"), r#"{"audit": {"gate": "all"}}"#).unwrap();
    commit_all(dir, "ci config");
    fs::remove_dir_all(dir.join("cfg")).unwrap();
    fs::create_dir_all(dir.join("relaxed")).unwrap();
    fs::write(dir.join("relaxed/ci.json"), "{}").unwrap();
    std::os::unix::fs::symlink("relaxed", dir.join("cfg")).unwrap();
    let config = dir.join("cfg/ci.json");
    let (code, json) = audit_json(
        dir,
        &[
            "--config",
            config.to_str().unwrap(),
            "--fail-on-weakening=policy-relaxed",
        ],
    );
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["policy_changes"][0]["classification"], "relaxed",
        "{json}"
    );
}
