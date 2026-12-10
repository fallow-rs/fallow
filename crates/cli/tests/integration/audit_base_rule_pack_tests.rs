//! End-to-end tests for `fallow audit --base` when rule packs are renamed or
//! added in the change (issue #6092).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};

const RULE_PACK: &str = r#"{
  "version": 1,
  "name": "team-policy",
  "rules": [
    {
      "id": "no-console",
      "kind": "banned-call",
      "callees": ["console.*"]
    }
  ]
}
"#;

fn init_project(config: &str, pack_name: Option<&str>) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-base-rule-pack", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export function run(x: number): number {\n  console.log(x);\n  return x + 1;\n}\n",
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    if let Some(name) = pack_name {
        fs::write(dir.join(name), RULE_PACK).unwrap();
    }
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

fn audit_json(dir: &Path) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let output = run_fallow_raw(&[
        "audit", "--root", root, "--base", "main", "--format", "json", "--quiet",
    ]);
    let json = parse_json(&output);
    (output.code, json)
}

#[test]
fn renamed_rule_pack_does_not_fail_base_audit() {
    let tmp = init_project(r#"{"rulePacks": ["proofs.json"]}"#, Some("proofs.json"));
    let dir = tmp.path();

    git(dir, &["mv", "proofs.json", "policy.json"]);
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rulePacks": ["policy.json"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export function run(x: number): number {\n  console.log(x);\n  return x + 2;\n}\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir);
    assert_ne!(code, 2, "base audit must not fail with exit 2: {json}");
    assert_eq!(code, 0, "inherited policy violation must not fail: {json}");
}

#[test]
fn new_rule_pack_in_change_does_not_fail_base_audit() {
    let tmp = init_project("{}", None);
    let dir = tmp.path();

    fs::write(dir.join("policy.json"), RULE_PACK).unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rulePacks": ["policy.json"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export function run(x: number): number {\n  console.log(x);\n  return x + 2;\n}\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir);
    assert_ne!(code, 2, "base audit must not fail with exit 2: {json}");
    assert_eq!(code, 0, "inherited policy violation must not fail: {json}");
}
