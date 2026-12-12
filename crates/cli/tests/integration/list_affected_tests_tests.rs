#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow list --affected-tests --base <REF>` lists the test files that
//! reach a changed file through imports (#6074).

use std::fs;
use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// A Vitest project with two unit tests, one import that a `vi.mock`
/// factory replaces, and one
/// Playwright spec, committed on `main`. The caller then edits the tree.
fn project() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name": "affected", "type": "module",
            "devDependencies": {"vitest": "^3.0.0", "@playwright/test": "^1.50.0"}}"#,
    );
    write(
        root,
        "vitest.config.ts",
        "export default { test: { include: ['tests/**/*.test.ts'] } };\n",
    );
    write(
        root,
        "playwright.config.ts",
        "export default { testDir: './e2e' };\n",
    );
    write(
        root,
        "src/util.ts",
        "export const double = (n: number) => n * 2;\n",
    );
    write(
        root,
        "src/math.ts",
        "import { double } from './util';\nexport const quad = (n: number) => double(double(n));\n",
    );
    write(root, "src/other.ts", "export const other = 1;\n");
    write(root, "src/mocked.ts", "export const mocked = 1;\n");
    write(
        root,
        "tests/math.test.ts",
        "import { test, expect } from 'vitest';\nimport { quad } from '../src/math';\n\
         test('quad', () => expect(quad(1)).toBe(4));\n",
    );
    write(
        root,
        "tests/other.test.ts",
        "import { test, expect, vi } from 'vitest';\nimport { other } from '../src/other';\n\
         import { mocked } from '../src/mocked';\nvi.mock('../src/mocked', () => ({ mocked: 1 }));\n\
         test('other', () => expect(other + mocked).toBe(2));\n",
    );
    write(
        root,
        "e2e/app.spec.ts",
        "import { test } from '@playwright/test';\nimport { quad } from '../src/math';\n\
         test('app', async () => { void quad; });\n",
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    tmp
}

fn list(root: &Path, json: bool) -> crate::common::CommandOutput {
    let root_arg = root.to_str().unwrap();
    let mut args = vec![
        "list",
        "--affected-tests",
        "--root",
        root_arg,
        "--base",
        "main",
    ];
    if json {
        args.extend_from_slice(&["--format", "json", "--quiet"]);
    }
    run_fallow_raw(&args)
}

fn listing(root: &Path) -> Value {
    let output = list(root, true);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    parse_json(&output)["affected_tests"].clone()
}

fn test_paths(listing: &Value) -> Vec<&str> {
    listing["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|test| test["path"].as_str().unwrap())
        .collect()
}

#[test]
fn a_transitive_change_selects_the_test_with_its_import_chain() {
    let tmp = project();
    write(
        tmp.path(),
        "src/util.ts",
        "export const double = (n: number) => n + n;\n",
    );
    let listing = listing(tmp.path());
    assert_eq!(listing["full_run_required"], false, "{listing}");
    assert_eq!(test_paths(&listing), ["tests/math.test.ts"], "{listing}");
    let test = &listing["tests"][0];
    assert_eq!(
        test["chain"],
        serde_json::json!(["tests/math.test.ts", "src/math.ts", "src/util.ts"])
    );
    assert_eq!(test["changed_files"], serde_json::json!(["src/util.ts"]));
    assert_eq!(listing["e2e_spec_count"], 1, "{listing}");
}

#[test]
fn human_output_prints_only_test_paths_on_stdout() {
    let tmp = project();
    write(tmp.path(), "src/other.ts", "export const other = 2;\n");
    let output = list(tmp.path(), false);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(output.stdout.trim(), "tests/other.test.ts");
    assert!(output.stderr.contains("advisory"), "{}", output.stderr);
}

#[test]
fn a_mocked_module_does_not_select_the_test_that_mocks_it() {
    let tmp = project();
    write(tmp.path(), "src/mocked.ts", "export const mocked = 2;\n");
    let listing = listing(tmp.path());
    assert_eq!(test_paths(&listing), Vec::<&str>::new(), "{listing}");
    assert_eq!(listing["untested_changes"][0]["path"], "src/mocked.ts");
    assert_eq!(listing["untested_changes"][0]["reason"], "no-test-reaches");
}

#[test]
fn a_changed_test_file_selects_itself() {
    let tmp = project();
    let path = tmp.path().join("tests/other.test.ts");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{text}// edit\n")).unwrap();
    let listing = listing(tmp.path());
    assert_eq!(test_paths(&listing), ["tests/other.test.ts"], "{listing}");
    assert_eq!(
        listing["tests"][0]["chain"],
        serde_json::json!(["tests/other.test.ts"])
    );
}

#[test]
fn a_lockfile_or_env_change_requires_a_full_run_and_lists_every_test() {
    let tmp = project();
    write(tmp.path(), "pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
    write(tmp.path(), ".env.test", "API=1\n");
    let listing = listing(tmp.path());
    assert_eq!(listing["full_run_required"], true, "{listing}");
    let reasons: Vec<(&str, &str)> = listing["full_run_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap(),
                row["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [(".env.test", "env-file"), ("pnpm-lock.yaml", "lockfile")]
    );
    let output = list(tmp.path(), false);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let stdout: Vec<&str> = output.stdout.lines().collect();
    assert_eq!(stdout, ["tests/math.test.ts", "tests/other.test.ts"]);
    assert!(output.stderr.contains("Full test run required"));
}

#[test]
fn a_deleted_source_file_requires_a_full_run() {
    let tmp = project();
    fs::remove_file(tmp.path().join("src/other.ts")).unwrap();
    let listing = listing(tmp.path());
    assert_eq!(listing["full_run_reasons"][0]["path"], "src/other.ts");
    assert_eq!(listing["full_run_reasons"][0]["reason"], "deleted-source");
}

#[test]
fn affected_tests_without_base_is_an_input_error() {
    let tmp = project();
    let output = run_fallow_raw(&[
        "list",
        "--affected-tests",
        "--root",
        tmp.path().to_str().unwrap(),
    ]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
    assert!(
        output.stderr.contains("requires --base"),
        "{}",
        output.stderr
    );
}
