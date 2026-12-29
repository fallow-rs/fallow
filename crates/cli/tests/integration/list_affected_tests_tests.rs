#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow project info --affected-tests --base <REF>` lists the test files that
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
        "project",
        "info",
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
fn unmarked_runner_tests_reach_source_without_promoting_helpers_to_tests() {
    for (runner, dir, registration) in [
        (
            "mocha",
            "test",
            "describe('math', () => it('adds', check));",
        ),
        ("jest", "src/__tests__", "test.each([1])('adds', check);"),
        (
            "jest",
            "src/__tests__",
            "test.each`x\n${1}`('adds', check);",
        ),
        (
            "mocha",
            "test",
            "const {it: verify} = require('mocha'); verify('adds', check);",
        ),
        (
            "ava",
            "test",
            "const verify = require('ava').serial; verify('adds', check);",
        ),
        (
            "vitest",
            "checks",
            "import { it as verify } from 'vitest'; verify('adds', check);",
        ),
        (
            "ava",
            "test",
            "import test from 'ava'; test.serial('adds', check);",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write(
            root,
            "package.json",
            &serde_json::json!({"name":"math", "devDependencies":{(runner):"*"}}).to_string(),
        );
        if runner == "vitest" {
            write(
                root,
                "vitest.config.js",
                "export default { test: { include: ['checks/*.js'] } };",
            );
        }
        let path = format!("{dir}/math.js");
        let helper = format!("{dir}/helper.js");
        write(root, "value.js", "export const value = 1;");
        write(
            root,
            &helper,
            "export const check = () => /test/.test('test');",
        );
        write(
            root,
            &path,
            &format!(
                "import {{ value }} from '{}value.js'; import {{ check }} from './helper.js'; void value; {registration}",
                if runner == "jest" { "../../" } else { "../" }
            ),
        );
        write(
            root,
            &format!("{dir}/hooks.js"),
            if runner == "ava" {
                "import test from 'ava'; test.beforeEach(() => {});"
            } else {
                "import { test } from 'shelljs'; /* it('example', fn) */ beforeEach(() => test('-d', 'tmp'));"
            },
        );
        git(root, &["init", "-b", "main"]);
        commit_all(root, "base");

        write(root, "value.js", "export const value = 2;");
        let selection = listing(root);
        assert_eq!(
            selection["full_run_required"], false,
            "{runner}: {selection}"
        );
        assert_eq!(
            test_paths(&selection),
            [path.as_str()],
            "{runner}: {selection}"
        );

        write(root, ".env.test", "MODE=ci");
        let full = list(root, false);
        assert_eq!(full.code, 0, "{}", full.stderr);
        assert_eq!(full.stdout.trim(), path, "{runner}: {}", full.stderr);
    }
}

#[test]
fn mocha_runs_ordered_tests_and_keeps_setup_imports_out_of_the_list() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"math","devDependencies":{"mocha":"*"}}"#,
    );
    write(
        root,
        ".mocharc.json",
        r#"{"file":["checks/boot.js","checks/first.js"],"spec":"checks/unit/*.js"}"#,
    );
    write(
        root,
        "checks/boot.js",
        "require('../env'); beforeEach(() => {});",
    );
    write(root, "env.js", "exports.port = 1;");
    write(root, "value.js", "exports.value = 1;");
    write(
        root,
        "checks/first.js",
        "const value = require('../value'); describe('math', () => { beforeEach(() => value); it('loads', () => value); });",
    );
    write(root, "checks/unit/math.js", "it('adds', () => {});");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    write(root, "value.js", "exports.value = 2;");
    let selection = listing(root);
    assert_eq!(selection["full_run_required"], false, "{selection}");
    assert_eq!(test_paths(&selection), ["checks/first.js"], "{selection}");

    write(root, "env.js", "exports.port = 2;");
    assert_eq!(reasons(&listing(root)), [("env.js", "setup-file")]);
    let full = list(root, false);
    assert_eq!(full.code, 0, "{}", full.stderr);
    assert_eq!(
        full.stdout.lines().collect::<Vec<_>>(),
        ["checks/first.js", "checks/unit/math.js"]
    );
}

#[test]
fn mocha_lists_tests_with_root_hooks_and_keeps_their_setup_role() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"math","devDependencies":{"mocha":"*"},"scripts":{"test":"mocha test 'checks/smoke/*.js'"}}"#,
    );
    write(root, ".mocharc.json", r#"{"file":"checks/root.js"}"#);
    write(root, "env.js", "exports.port = 1;");
    write(
        root,
        "checks/root.js",
        "const env = require('../env'); beforeEach(() => env); it('loads', () => {});",
    );
    write(
        root,
        "checks/smoke/rule.js",
        "const {RuleTester} = require('eslint'); new RuleTester().run('rule', rule, cases);",
    );
    write(root, "checks/smoke/helper.js", "module.exports = () => 1;");
    write(root, "test/math.mjs", "it('adds', () => {});");
    write(
        root,
        "test/shared.cjs",
        "module.exports = () => { it('shared', () => {}); };",
    );
    write(
        root,
        "test/other.cjs",
        "const shared = require('./shared.cjs'); shared();",
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    write(root, "env.js", "exports.port = 2;");
    assert_eq!(reasons(&listing(root)), [("env.js", "setup-file")]);
    let full = list(root, false);
    assert_eq!(full.code, 0, "{}", full.stderr);
    assert_eq!(
        full.stdout.lines().collect::<Vec<_>>(),
        [
            "checks/root.js",
            "checks/smoke/rule.js",
            "test/math.mjs",
            "test/other.cjs"
        ]
    );
}

#[test]
fn mocha_limits_exported_tests_to_the_files_in_the_config() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"math","devDependencies":{"mocha":"*"}}"#,
    );
    write(
        root,
        ".mocharc.json",
        r#"{"ui":"exports","spec":"test/*.js","ignore":"test/old.js"}"#,
    );
    write(
        root,
        "test/math.js",
        "module.exports = { math: { adds() {} } };",
    );
    write(root, "test/old.js", "module.exports = { old() {} };");
    write(root, "test/hooks.js", "module.exports = { before() {} };");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    write(root, ".env.test", "MODE=ci");
    let full = list(root, false);
    assert_eq!(full.code, 0, "{}", full.stderr);
    assert_eq!(full.stdout.trim(), "test/math.js");
}

#[test]
fn human_output_prints_only_test_paths_on_stdout() {
    let tmp = project();
    write(tmp.path(), "src/other.ts", "export const other = 2;\n");
    let output = list(tmp.path(), false);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(output.stdout.trim(), "tests/other.test.ts");
    assert!(
        output
            .stderr
            .contains("1 test file reaches the files changed since main"),
        "{}",
        output.stderr
    );
    assert!(output.stderr.contains("advisory"), "{}", output.stderr);

    write(
        tmp.path(),
        "src/util.ts",
        "export const double = (n: number) => n + n;\n",
    );
    let plural_output = list(tmp.path(), false);
    assert_eq!(plural_output.code, 0, "stderr: {}", plural_output.stderr);
    assert!(
        plural_output
            .stderr
            .contains("2 test files reach the files changed since main"),
        "{}",
        plural_output.stderr
    );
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
        "project",
        "info",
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

fn reasons(listing: &Value) -> Vec<(&str, &str)> {
    listing["full_run_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap(),
                row["reason"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_renamed_source_file_requires_a_full_run() {
    let tmp = project();
    git(tmp.path(), &["mv", "src/other.ts", "src/renamed.ts"]);
    let listing = listing(tmp.path());
    assert_eq!(
        reasons(&listing),
        [("src/other.ts", "deleted-source")],
        "{listing}"
    );
}

#[test]
fn a_module_that_a_setup_file_imports_requires_a_full_run() {
    let tmp = project();
    write(
        tmp.path(),
        "vitest.config.ts",
        "export default { test: { include: ['tests/**/*.test.ts'], setupFiles: ['./test/setup.ts'] } };\n",
    );
    write(tmp.path(), "test/setup.ts", "import './boot';\n");
    write(tmp.path(), "test/boot.ts", "export const ready = true;\n");
    commit_all(tmp.path(), "setup");
    write(tmp.path(), "test/boot.ts", "export const ready = false;\n");
    let listing = listing(tmp.path());
    assert_eq!(
        reasons(&listing),
        [("test/boot.ts", "setup-file")],
        "{listing}"
    );
}

#[test]
fn a_test_alias_file_requires_a_full_run_with_its_own_reason() {
    let tmp = project();
    write(
        tmp.path(),
        "vitest.config.ts",
        "export default { test: { include: ['tests/**/*.test.ts'], setupFiles: ['./test/both.ts'],\n\
         alias: { vscode: './test/vscode.ts', both: './test/both.ts', settings: './test/mock-config.ts' } } };\n",
    );
    write(tmp.path(), "test/vscode.ts", "export const window = {};\n");
    write(tmp.path(), "test/both.ts", "export const both = 1;\n");
    write(
        tmp.path(),
        "test/mock-config.ts",
        "export const port = 1;\n",
    );
    commit_all(tmp.path(), "alias");
    write(
        tmp.path(),
        "test/vscode.ts",
        "export const window = { active: true };\n",
    );
    write(tmp.path(), "test/both.ts", "export const both = 2;\n");
    // The word `config` in the path does not make the file a runner config.
    write(
        tmp.path(),
        "test/mock-config.ts",
        "export const port = 2;\n",
    );
    let listing = listing(tmp.path());
    assert_eq!(
        reasons(&listing),
        [
            ("test/both.ts", "setup-file"),
            ("test/mock-config.ts", "test-alias"),
            ("test/vscode.ts", "test-alias")
        ],
        "{listing}"
    );
}

#[test]
fn a_computed_dynamic_import_requires_a_full_run() {
    let tmp = project();
    write(
        tmp.path(),
        "src/other.ts",
        "export const other = 1;\nexport const load = (name: string) => import(name);\n",
    );
    let listing = listing(tmp.path());
    assert_eq!(
        reasons(&listing),
        [("src/other.ts", "unresolved-import")],
        "{listing}"
    );
}

#[test]
fn production_mode_in_the_config_keeps_the_tests() {
    let tmp = project();
    write(tmp.path(), ".fallowrc.json", r#"{"production": true}"#);
    commit_all(tmp.path(), "production");
    write(tmp.path(), "src/other.ts", "export const other = 2;\n");
    let listing = listing(tmp.path());
    assert_eq!(test_paths(&listing), ["tests/other.test.ts"], "{listing}");
}

#[test]
fn the_chain_avoids_a_module_that_the_test_mocks() {
    let tmp = project();
    write(tmp.path(), "src/base.ts", "export const base = 1;\n");
    write(tmp.path(), "src/mid.ts", "export { base } from './base';\n");
    write(
        tmp.path(),
        "src/long1.ts",
        "export { base } from './long2';\n",
    );
    write(
        tmp.path(),
        "src/long2.ts",
        "export { base } from './base';\n",
    );
    write(
        tmp.path(),
        "tests/base.test.ts",
        "import { test, expect, vi } from 'vitest';\nimport { base as a } from '../src/mid';\n\
         import { base as b } from '../src/long1';\nvi.mock('../src/mid', () => ({ base: 1 }));\n\
         test('base', () => expect(a + b).toBe(2));\n",
    );
    commit_all(tmp.path(), "mocked route");
    write(tmp.path(), "src/base.ts", "export const base = 2;\n");
    let listing = listing(tmp.path());
    assert_eq!(test_paths(&listing), ["tests/base.test.ts"], "{listing}");
    assert_eq!(
        listing["tests"][0]["chain"],
        serde_json::json!([
            "tests/base.test.ts",
            "src/long1.ts",
            "src/long2.ts",
            "src/base.ts"
        ])
    );
}

fn list_with(root: &Path, extra: &[&str]) -> crate::common::CommandOutput {
    let mut args = vec![
        "project",
        "info",
        "--affected-tests",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "main",
    ];
    args.extend_from_slice(extra);
    run_fallow_raw(&args)
}

#[test]
fn committed_only_ignores_the_working_tree_and_untracked_files() {
    let tmp = project();
    git(tmp.path(), &["checkout", "-b", "feature"]);
    write(
        tmp.path(),
        "src/util.ts",
        "export const double = (n: number) => n + n;\n",
    );
    commit_all(tmp.path(), "util");
    write(tmp.path(), "src/other.ts", "export const other = 2;\n");
    write(tmp.path(), ".env.local", "API=1\n");
    let output = list_with(
        tmp.path(),
        &["--committed-only", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let committed = parse_json(&output)["affected_tests"].clone();
    assert_eq!(committed["full_run_required"], false, "{committed}");
    assert_eq!(
        test_paths(&committed),
        ["tests/math.test.ts"],
        "{committed}"
    );
    // Without the flag, the edit and the untracked file count.
    let all = listing(tmp.path());
    assert_eq!(all["full_run_required"], true, "{all}");
}

#[test]
fn committed_only_ignores_an_uncommitted_rename() {
    let tmp = project();
    git(tmp.path(), &["mv", "src/other.ts", "src/renamed.ts"]);
    let output = list_with(
        tmp.path(),
        &["--committed-only", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let listing = parse_json(&output)["affected_tests"].clone();
    assert_eq!(reasons(&listing), Vec::<(&str, &str)>::new(), "{listing}");
}

/// A pnpm monorepo with a Vitest test in two packages, each test beside
/// its source, committed on `main`.
fn monorepo() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name": "mono", "private": true, "devDependencies": {"vitest": "^3.0.0"}}"#,
    );
    write(root, "pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n");
    for name in ["web", "api"] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(r#"{{"name": "{name}", "devDependencies": {{"vitest": "^3.0.0"}}}}"#),
        );
        write(
            root,
            &format!("packages/{name}/src/lib.ts"),
            "export const value = 1;\n",
        );
        write(
            root,
            &format!("packages/{name}/src/lib.test.ts"),
            "import { test, expect } from 'vitest';\nimport { value } from './lib';\n\
             test('value', () => expect(value).toBe(1));\n",
        );
    }
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    for name in ["web", "api"] {
        write(
            root,
            &format!("packages/{name}/src/lib.ts"),
            "export const value = 2;\n",
        );
    }
    tmp
}

#[test]
fn each_test_row_names_its_workspace() {
    let tmp = monorepo();
    let listing = listing(tmp.path());
    let rows: Vec<(&str, &str)> = listing["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|test| {
            (
                test["path"].as_str().unwrap(),
                test["workspace"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("packages/api/src/lib.test.ts", "api"),
            ("packages/web/src/lib.test.ts", "web"),
        ],
        "{listing}"
    );
}

#[test]
fn workspace_lists_the_tests_of_one_package_relative_to_its_root() {
    let tmp = monorepo();
    let output = list_with(tmp.path(), &["--workspace", "web"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(output.stdout.trim(), "src/lib.test.ts", "{}", output.stderr);

    let output = list_with(
        tmp.path(),
        &["--workspace", "web", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let listing = parse_json(&output)["affected_tests"].clone();
    assert_eq!(
        test_paths(&listing),
        ["packages/web/src/lib.test.ts"],
        "{listing}"
    );
    assert_eq!(listing["test_count"], 1, "{listing}");
    assert_eq!(
        listing["workspace"],
        serde_json::json!({"name": "web", "path": "packages/web"})
    );
    // The api tests still reach the api change, so it is not untested.
    assert_eq!(
        listing["untested_changes"],
        serde_json::json!([]),
        "{listing}"
    );
}

#[test]
fn workspace_full_run_lists_the_tests_of_that_package() {
    let tmp = monorepo();
    write(tmp.path(), "pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
    let output = list_with(tmp.path(), &["--workspace", "api"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(output.stdout.trim(), "src/lib.test.ts", "{}", output.stderr);
}

#[test]
fn workspace_that_matches_two_packages_is_an_input_error() {
    let tmp = monorepo();
    let output = list_with(tmp.path(), &["--workspace", "web,api"]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
    assert!(output.stderr.contains("one package"), "{}", output.stderr);
}

#[cfg(unix)]
#[test]
fn a_symlinked_workspace_root_owns_its_tests() {
    let tmp = monorepo();
    let root = tmp.path();
    std::os::unix::fs::symlink("packages/web", root.join("linked-web")).unwrap();
    write(root, "pnpm-workspace.yaml", "packages:\n  - 'linked-web'\n");
    let output = list_with(root, &["--workspace", "web"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(output.stdout.trim(), "src/lib.test.ts", "{}", output.stderr);
}

#[test]
fn two_packages_with_one_name_filter_by_root() {
    let tmp = monorepo();
    write(
        tmp.path(),
        "packages/api/package.json",
        r#"{"name": "web", "devDependencies": {"vitest": "^3.0.0"}}"#,
    );
    let output = list_with(
        tmp.path(),
        &["--workspace", "packages/web", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let listing = parse_json(&output)["affected_tests"].clone();
    assert_eq!(
        test_paths(&listing),
        ["packages/web/src/lib.test.ts"],
        "{listing}"
    );
}
