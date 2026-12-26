#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{parse_analysis, parse_json, run_fallow_in_root};

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn build_fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "test-only-file-fixture",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": { "vitest": "^3.0.0" }
}"#,
    );
    write_file(
        root,
        "src/index.ts",
        "import { used } from './used';\nconsole.log(used());\n",
    );
    write_file(root, "src/used.ts", "export const used = () => 1;\n");
    write_file(
        root,
        "src/legacy.ts",
        "import { helper } from './sub/legacy-helper';\nexport const legacy = () => helper();\n",
    );
    write_file(
        root,
        "src/sub/legacy-helper.ts",
        "export const helper = () => 42;\n",
    );
    write_file(
        root,
        "src/legacy.test.ts",
        "import { legacy } from './legacy';\nimport { suppressed } from './suppressed';\nconsole.log(legacy(), suppressed());\n",
    );
    write_file(
        root,
        "src/suppressed.ts",
        "// fallow-ignore-file test-only-file\nexport const suppressed = () => 7;\n",
    );
    write_file(root, "src/orphan.ts", "export const orphan = () => 0;\n");
    write_file(
        root,
        "src/__tests__/helper.ts",
        "export const testHelper = () => 99;\n",
    );
    write_file(
        root,
        "src/ambient.d.ts",
        "declare const GLOBAL_FLAG: boolean;\n",
    );

    dir
}

fn dead_code(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--no-cache"];
    args.extend_from_slice(extra);
    parse_analysis(&run_fallow_in_root("dead-code", root, &args))
}

#[test]
fn test_only_file_is_off_by_default() {
    let dir = build_fixture();
    let raw = parse_json(&run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--format", "json", "--quiet", "--no-cache"],
    ));
    assert!(raw.get("test_only_files").is_none());
    assert!(raw["summary"].get("test_only_files").is_none());
    let json = dead_code(dir.path(), &[]);
    assert!(json["test_only_files"].as_array().is_none_or(Vec::is_empty));
}

#[test]
fn reports_direct_and_transitive_test_only_files_and_skips_negatives() {
    let dir = build_fixture();
    let json = dead_code(dir.path(), &["--only-rules", "test-only-file"]);

    let findings = json["test_only_files"]
        .as_array()
        .expect("test_only_files array");
    let mut paths: Vec<&str> = findings
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, vec!["src/legacy.ts", "src/sub/legacy-helper.ts"]);
    assert_eq!(json["summary"]["test_only_files"], 2);

    let legacy = findings
        .iter()
        .find(|f| f["path"] == "src/legacy.ts")
        .unwrap();
    assert_eq!(
        legacy["test_importers"]["files"],
        serde_json::json!(["src/legacy.test.ts"])
    );
    assert_eq!(legacy["colocated_only"], true);
    assert!(
        legacy["finding_id"]
            .as_str()
            .unwrap()
            .starts_with("dc1:test-only-file:")
    );

    let helper = findings
        .iter()
        .find(|f| f["path"] == "src/sub/legacy-helper.ts")
        .unwrap();
    assert_eq!(
        helper["test_importers"]["files"],
        serde_json::json!(["src/legacy.test.ts"])
    );
    assert_eq!(helper["colocated_only"], false);
}

#[test]
fn production_mode_emits_zero_test_only_files_keeps_suppression_non_stale_and_warns() {
    let dir = build_fixture();
    write_file(
        dir.path(),
        ".fallowrc.json",
        r#"{ "rules": { "test-only-file": "warn" } }"#,
    );

    let prod_json = dead_code(dir.path(), &["--production"]);
    assert!(
        prod_json["test_only_files"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let stale = prod_json["stale_suppressions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !stale
            .iter()
            .any(|s| s["path"].as_str() == Some("src/suppressed.ts")),
        "test-only-file suppression must not be reported stale in production mode"
    );

    let output = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &[
            "--format",
            "json",
            "--no-cache",
            "--production",
            "--only-rules",
            "test-only-file",
        ],
    );
    let stderr = &output.stderr;
    assert!(
        stderr.contains("--only-rules test-only-file finds nothing in production mode"),
        "expected production warning on stderr, got: {stderr}"
    );
}

#[test]
fn per_file_override_can_enable_test_only_file() {
    let dir = build_fixture();
    write_file(
        dir.path(),
        ".fallowrc.json",
        r#"{
  "overrides": [
    { "files": ["src/sub/**"], "rules": { "test-only-file": "error" } }
  ]
}"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["test_only_files"]
        .as_array()
        .expect("test_only_files array");
    let paths: Vec<&str> = findings
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["src/sub/legacy-helper.ts"]);
    assert_eq!(findings[0]["effective_severity"], "error");
}

#[test]
fn dual_role_runtime_and_test_entry_point_keeps_production_imports_clean() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_file(
        root,
        "package.json",
        r#"{
  "name": "in-source-test-fixture",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": { "vitest": "^3.0.0" }
}"#,
    );
    write_file(
        root,
        "vitest.config.ts",
        r#"export default { test: { include: ["src/**/*.ts"] } };"#,
    );
    write_file(
        root,
        "src/index.ts",
        "import { prodHelper } from '../lib/prod-helper';\nimport { middle } from './a';\nexport const run = () => prodHelper() + middle();\n",
    );
    write_file(
        root,
        "lib/prod-helper.ts",
        "export const prodHelper = () => 1;\n",
    );
    write_file(
        root,
        "src/a.ts",
        "import { leaf } from '../lib/b';\nexport const middle = () => leaf();\n",
    );
    write_file(root, "lib/b.ts", "export const leaf = () => 2;\n");

    let json = dead_code(root, &["--only-rules", "test-only-file"]);
    assert!(
        json["test_only_files"].as_array().is_none_or(Vec::is_empty),
        "runtime entry and transitive production chain matched by vitest include must not flag production files: {json:#}"
    );
}
