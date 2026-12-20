//! `fallow mutation laws`, `claims` and `verify-tests` run project code, so
//! `--plan`, which promises to run none, refuses them before any call.

use std::fs;

use super::common::{parse_json, run_fallow_in_root};

#[test]
fn plan_refuses_the_subcommands_that_run_project_code() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"p","private":true,"type":"module"}"#,
    )
    .expect("package.json");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(
        root.join("src/mark.mjs"),
        "import { writeFileSync } from \"node:fs\";\nwriteFileSync(new URL(\"../ran\", import.meta.url), \"\");\nexport const same = (value) => value;\n",
    )
    .expect("mark.mjs");
    fs::write(
        root.join("laws.json"),
        r#"{"schema_version":"1","laws":[{"id":"same","target":{"file":"src/mark.mjs","export":"same"},"predicate":{"kind":"idempotent"},"cases":[{"id":"one","args":[1]}],"calibration":{"case":{"id":"two","args":[2]},"wrong":3}}]}"#,
    )
    .expect("laws.json");
    let cases: [&[&str]; 3] = [
        &["--plan", "laws", "--laws", "laws.json"],
        &["--plan", "claims", "--claims", "laws.json"],
        &["--plan", "verify-tests", "--base", "HEAD"],
    ];
    for args in cases {
        let mut flags = args.to_vec();
        flags.extend(["--format", "json", "--quiet"]);
        let output = run_fallow_in_root("mutation", root, &flags);
        assert_eq!(output.code, 2, "{} {}", output.stdout, output.stderr);
        let error = parse_json(&output);
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("--plan")),
            "{error}"
        );
    }
    assert!(!root.join("ran").exists());
}

fn write(root: &std::path::Path, file: &str, text: &str) {
    let target = root.join(file);
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(target, text).expect("write");
}

fn git(root: &std::path::Path, args: &[&str]) {
    fallow_engine::git_fixture::fixture_git(root, args);
}

const TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/ratio.mjs\";\n\ntest(\"ratio of equal values\", () => {\n  assert.equal(ratio(3, 3), 1);\n});\n";

fn changed_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    write(
        &root,
        "package.json",
        r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/"}}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        r#"{"entry":["src/ratio.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
    );
    write(
        &root,
        "src/ratio.mjs",
        "export const ratio = (a, b) => a / b;\n",
    );
    write(&root, "test/ratio.test.mjs", TEST);
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "base"]);
    git(&root, &["branch", "base"]);
    write(
        &root,
        "src/ratio.mjs",
        "export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);\n",
    );
    write(
        &root,
        "test/ratio.test.mjs",
        &TEST.replace("(3, 3)", "(5, 5)"),
    );
    dir
}

#[test]
fn mutation_verify_tests_production_precedence() {
    let dir = changed_project();
    super::command_production_rule_tests::production_cases(dir.path(), |mut cmd, production| {
        cmd.args([
            "mutation",
            "verify-tests",
            "--base",
            "base",
            "--format",
            "json",
            "--quiet",
        ]);
        let output = crate::common::execute_command(cmd);
        assert_eq!(
            output.code,
            i32::from(!production),
            "{} {}",
            output.stdout,
            output.stderr
        );
        let report = parse_json(&output);
        assert_eq!(
            report["summary"]["test_files"],
            usize::from(!production),
            "{report}"
        );
        assert_eq!(report["summary"]["passed"], production, "{report}");
    });
}

#[test]
fn mutation_run_production_precedence() {
    let dir = changed_project();
    super::command_production_rule_tests::production_cases(dir.path(), |mut cmd, production| {
        cmd.args([
            "mutation",
            "--all",
            "--allow-dirty",
            "--format",
            "json",
            "--quiet",
        ]);
        let output = crate::common::execute_command(cmd);
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
        let report = parse_json(&output);
        let counts = &report["summary"]["counts"];
        let total = counts["total"].as_u64().expect("mutants");
        assert!(total > 0);
        assert_eq!(counts["no_coverage"] == total, production, "{report}");
    });
}

/// `verify-tests` exits 1 when no changed test fails on the base code, and 0
/// when one does.
#[test]
fn verify_tests_exits_1_when_no_test_detects_the_production_change() {
    let dir = changed_project();
    let root = dunce::canonicalize(dir.path()).expect("root");
    let flags = [
        "verify-tests",
        "--base",
        "base",
        "--format",
        "json",
        "--quiet",
    ];
    let output = run_fallow_in_root("mutation", &root, &flags);
    assert_eq!(output.code, 1, "{} {}", output.stdout, output.stderr);
    let report = parse_json(&output);
    assert_eq!(report["kind"], "mutation-verify-tests");
    assert_eq!(report["summary"]["passes_on_base"], 1);
    assert_eq!(report["summary"]["passed"], false);

    write(
        &root,
        "test/ratio.test.mjs",
        &format!(
            "{TEST}\ntest(\"ratio is symmetric\", () => {{\n  assert.equal(ratio(4, 2), ratio(2, 4));\n}});\n"
        ),
    );
    let output = run_fallow_in_root("mutation", &root, &flags);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    let report = parse_json(&output);
    assert_eq!(report["summary"]["fail_to_pass"], 1);
}
