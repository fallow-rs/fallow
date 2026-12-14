//! End-to-end tests for `fallow audit --base` when rule packs are renamed or
//! added in the change (issue #6092).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw};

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
    let json = parse_analysis(&output);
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
    assert_eq!(code, 0, "base audit must not fail: {json}");
    assert_policy_violations_inherited(&json);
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
    assert_eq!(code, 0, "base audit must not fail: {json}");
    assert_policy_violations_inherited(&json);
}

/// Assert that the audit reports at least one policy violation and that each
/// one is inherited from the base.
fn assert_policy_violations_inherited(json: &serde_json::Value) {
    let violations = json["dead_code"]["policy_violations"]
        .as_array()
        .unwrap_or_else(|| panic!("policy_violations missing: {json}"));
    assert!(!violations.is_empty(), "no policy violation: {json}");
    for violation in violations {
        assert_eq!(
            violation["introduced"], false,
            "the base has the same violation: {json}"
        );
    }
}

/// Audit a change that adds the zone `features/b` below an `autoDiscover`
/// path. The base revision has no `features/b` zone. The change names the
/// zone in a boundary rule when `boundary_rule` is true, and in the rule
/// pack when `pack_zone` is true.
fn audit_head_only_zone(boundary_rule: bool, pack_zone: bool) -> (i32, serde_json::Value) {
    const ZONES: &str = r#"[{"name": "features", "autoDiscover": ["src/features"]}]"#;
    let pack = |zones: &str| {
        format!(
            r#"{{"version": 1, "name": "p", "rules": [{{"id": "no-console", "kind": "banned-call", "callees": ["console.*"], "zones": [{zones}]}}]}}"#
        )
    };
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src/features/a")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-base-zones", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { a } from \"./features/a/a\";\nexport const x = a;\n",
    )
    .unwrap();
    fs::write(dir.join("src/features/a/a.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        format!(
            r#"{{"boundaries": {{"zones": {ZONES}, "rules": []}}, "rulePacks": ["policy.json"]}}"#
        ),
    )
    .unwrap();
    fs::write(dir.join("policy.json"), pack(r#""features/a""#)).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");

    fs::create_dir_all(dir.join("src/features/b")).unwrap();
    fs::write(dir.join("src/features/b/b.ts"), "export const b = 2;\n").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { a } from \"./features/a/a\";\nimport { b } from \"./features/b/b\";\nexport const x = a + b;\n",
    )
    .unwrap();
    let rules = if boundary_rule {
        r#"[{"from": "features/b", "allow": []}]"#
    } else {
        "[]"
    };
    fs::write(
        dir.join(".fallowrc.json"),
        format!(r#"{{"boundaries": {{"zones": {ZONES}, "rules": {rules}}}, "rulePacks": ["policy.json"]}}"#),
    )
    .unwrap();
    if pack_zone {
        fs::write(
            dir.join("policy.json"),
            pack(r#""features/a", "features/b""#),
        )
        .unwrap();
    }
    audit_json(dir)
}

#[test]
fn head_only_zone_in_rule_pack_does_not_fail_base_audit() {
    let (code, json) = audit_head_only_zone(false, true);
    assert_eq!(code, 0, "base audit must not fail: {json}");
}

#[test]
fn head_only_zone_in_boundary_rule_does_not_fail_base_audit() {
    let (code, json) = audit_head_only_zone(true, false);
    assert_eq!(code, 0, "base audit must not fail: {json}");
}
