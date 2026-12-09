#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::common::{copy_fixture, parse_json, run_fallow_in_root};

const FIXTURE: &str = "low-signal-tests";

fn dead_code(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--no-cache"];
    args.extend_from_slice(extra);
    parse_json(&run_fallow_in_root("dead-code", root, &args))
}

fn write_config(root: &Path, config: &str) {
    std::fs::write(root.join(".fallowrc.json"), config).expect("write config");
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn default_config_reports_no_low_signal_tests() {
    let dir = copy_fixture(FIXTURE);
    let json = dead_code(dir.path(), &[]);
    assert!(
        json.get("low_signal_tests").is_none()
            || json["low_signal_tests"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "default config must leave low-signal-tests off"
    );
}

#[test]
fn warn_rule_reports_all_five_categories_with_title_path_and_honors_suppression() {
    let dir = copy_fixture(FIXTURE);
    write_config(dir.path(), r#"{ "rules": { "low-signal-tests": "warn" } }"#);
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");

    let price_findings: Vec<&Value> = findings
        .iter()
        .filter(|f| f["path"] == "src/price.test.ts")
        .collect();
    let categories: Vec<&str> = price_findings
        .iter()
        .map(|f| f["category"].as_str().unwrap())
        .collect();
    assert_eq!(
        categories,
        vec![
            "smoke",
            "mock-call-mirror",
            "real-timer-wait",
            "wall-clock-perf",
            "duplicate-table-case",
        ],
        "expected one finding per category in src/price.test.ts (suppressed test excluded)"
    );

    let smoke = price_findings[0];
    assert_eq!(smoke["evidence"], "no assertion");
    assert_eq!(
        smoke["title_path"],
        serde_json::json!(["checkout", "applies the discount"])
    );
    assert_eq!(smoke["actions"][0]["type"], "suppress-line");

    assert!(
        findings.iter().any(|f| f["path"] == "src/critical.test.ts"),
        "critical.test.ts should report before keep is configured"
    );
}

#[test]
fn keep_glob_silences_test_file_that_reaches_matching_source() {
    let dir = copy_fixture(FIXTURE);
    // A type-only import runs no code of the kept file in a test.
    std::fs::write(
        dir.path().join("src/types.test.ts"),
        "import type { verifyToken } from \"./critical\";\nimport { it } from \"vitest\";\n\nit(\"only types\", () => {});\n",
    )
    .expect("write type-only test");
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-tests": "warn" },
          "lowSignalTests": { "keep": ["src/critical.ts"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");
    assert!(
        !findings.iter().any(|f| f["path"] == "src/critical.test.ts"),
        "keep glob must silence src/critical.test.ts"
    );
    assert!(
        findings.iter().any(|f| f["path"] == "src/price.test.ts"),
        "keep glob must not silence unrelated test files"
    );
    assert!(
        findings.iter().any(|f| f["path"] == "src/types.test.ts"),
        "a type-only import of a kept file must not silence the test file"
    );
}

#[test]
fn categories_filter_restricts_reported_categories() {
    let dir = copy_fixture(FIXTURE);
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-tests": "warn" },
          "lowSignalTests": { "categories": ["smoke", "duplicate-table-case"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");
    let price_categories: Vec<&str> = findings
        .iter()
        .filter(|f| f["path"] == "src/price.test.ts")
        .map(|f| f["category"].as_str().unwrap())
        .collect();
    assert_eq!(price_categories, vec!["smoke", "duplicate-table-case"]);
}

#[test]
fn unknown_category_returns_config_error_with_suggestion() {
    let dir = copy_fixture(FIXTURE);
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-tests": "warn" },
          "lowSignalTests": { "categories": ["smok"] }
        }"#,
    );
    let output = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--no-cache"]);
    assert_ne!(output.code, 0, "unknown category must fail config load");
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    assert!(
        combined.contains("did you mean 'smoke'"),
        "expected suggestion for typo 'smok', got: {combined}"
    );
}

#[test]
fn production_mode_is_silent_and_keeps_suppression_valid() {
    let dir = copy_fixture(FIXTURE);
    // Production mode analyzes `src/index.ts`, so its marker reaches the
    // stale-suppression check.
    let index = dir.path().join("src/index.ts");
    let source = std::fs::read_to_string(&index).expect("read index");
    std::fs::write(
        &index,
        format!("// fallow-ignore-next-line low-signal-test\n{source}"),
    )
    .expect("write index");
    write_config(dir.path(), r#"{ "rules": { "low-signal-tests": "warn" } }"#);
    let json = dead_code(dir.path(), &["--production"]);
    assert!(
        json.get("low_signal_tests").is_none()
            || json["low_signal_tests"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "production mode must report no low-signal-tests"
    );
    let stale = json["stale_suppressions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !stale
            .iter()
            .any(|s| s["origin"]["issue_kind"] == "low-signal-test"),
        "low-signal-test suppression must not become stale in production mode"
    );
}

#[test]
fn audit_marks_new_low_signal_test_as_introduced_and_gates_at_error() {
    let dir = copy_fixture(FIXTURE);
    write_config(
        dir.path(),
        r#"{ "rules": { "low-signal-tests": "error" } }"#,
    );
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "--no-gpg-sign", "-m", "base"]);
    git(dir.path(), &["checkout", "-q", "-b", "feat/add-test"]);

    // Append a new smoke test to src/critical.test.ts while leaving the existing one intact.
    let updated = r#"import { describe, it } from "vitest";
import { verifyToken } from "./critical";

describe("auth", () => {
  it("smoke checks critical module", () => {
    verifyToken("abc");
  });

  it("newly introduced smoke test", () => {
    verifyToken("xyz");
  });
});
"#;
    std::fs::write(dir.path().join("src/critical.test.ts"), updated).expect("update test file");
    git(dir.path(), &["add", "."]);
    git(
        dir.path(),
        &["commit", "-q", "--no-gpg-sign", "-m", "add smoke test"],
    );

    let output = run_fallow_in_root(
        "audit",
        dir.path(),
        &[
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(
        output.code, 1,
        "audit must fail when a new low-signal-test finding is introduced at error severity; output: {}",
        output.stdout
    );
    let findings = json["dead_code"]["low_signal_tests"]
        .as_array()
        .expect("audit dead_code.low_signal_tests array");
    let introduced = findings
        .iter()
        .find(|f| f["title_path"] == serde_json::json!(["auth", "newly introduced smoke test"]))
        .expect("newly introduced smoke test finding");
    assert_eq!(introduced["introduced"], true);
    let inherited = findings
        .iter()
        .find(|f| f["title_path"] == serde_json::json!(["auth", "smoke checks critical module"]))
        .expect("inherited smoke test finding");
    assert_eq!(inherited["introduced"], false);
}
