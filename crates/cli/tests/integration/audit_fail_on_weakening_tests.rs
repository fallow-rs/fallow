//! End-to-end tests of `fallow audit --fail-on-weakening` and the
//! `audit.failOnWeakening` config key (issue #6070).

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

const TESTS: &str = "import { price } from './index';\n\nit('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n";
const CI: &str = "on: pull_request\njobs:\n  check:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npm audit --audit-level=high\n      - run: npm test\n";

/// A project with one source file, one test file and one CI workflow.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "fail-on-weakening", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    fs::write(dir.join("src/index.test.ts"), TESTS).unwrap();
    fs::write(dir.join(".github/workflows/ci.yml"), CI).unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

/// Skip one test: one `test-weakened` signal.
fn skip_a_test(dir: &Path) {
    fs::write(
        dir.join("src/index.test.ts"),
        TESTS.replacen("it('doubles'", "it.skip('doubles'", 1),
    )
    .unwrap();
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
fn skipped_test_passes_without_the_gate() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");
    assert!(
        json["gate_outcomes"].get("guardrail-weakening").is_none(),
        "{json}"
    );
}

#[test]
fn flag_fails_a_skipped_test() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening"]);
    assert_eq!(code, 1, "{json}");
    // The gate is independent of the rule-severity verdict.
    assert_eq!(json["verdict"], "warn");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "fail", "{json}");
    assert_eq!(gate["enforced"], true);
    assert_eq!(gate["observed"], 1.0);
    assert_eq!(gate["threshold"], 0.0);
    assert_eq!(gate["threshold_label"], "all");
}

#[test]
fn kind_list_gates_only_the_listed_kinds() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=threshold-lowered"]);
    assert_eq!(code, 0, "{json}");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "pass", "{json}");
    assert_eq!(gate["observed"], 0.0);
    assert_eq!(gate["threshold_label"], "threshold-lowered");
}

#[test]
fn config_key_fails_and_no_flag_overrides_it() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": ["test-weakened"]}}"#);
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["threshold_label"],
        "test-weakened"
    );

    let (code, json) = audit_json(tmp.path(), &["--no-fail-on-weakening"]);
    assert_eq!(code, 0, "{json}");
    assert!(
        json["gate_outcomes"].get("guardrail-weakening").is_none(),
        "{json}"
    );
}

#[test]
fn removed_ci_security_step_fails_the_gate() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": true}}"#);
    let dir = tmp.path();
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        CI.replace("      - run: npm audit --audit-level=high\n", ""),
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        1.0
    );

    let (code, json) = audit_json(dir, &["--fail-on-weakening=test-weakened"]);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn human_output_names_each_signal() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());
    let root = tmp.path().to_str().unwrap();

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--fail-on-weakening",
    ]);
    assert_eq!(output.code, 1, "{}", output.stderr);
    assert!(
        output.stderr.contains("Guardrail-weakening gate failed"),
        "{}",
        output.stderr
    );
    assert!(
        output
            .stderr
            .contains("src/index.test.ts: test-weakened: it.skip added"),
        "{}",
        output.stderr
    );
}

/// The review brief never fails a run, so the gate stands down there.
#[test]
fn brief_stands_down() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--brief", "--fail-on-weakening"]);
    assert_eq!(code, 0, "{json}");
}
