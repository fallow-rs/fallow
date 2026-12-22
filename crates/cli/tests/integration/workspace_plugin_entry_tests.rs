#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `workspaces.settings[].ignorePluginEntries`: a workspace turns off named
//! plugin entry and fixture patterns, so a leftover file in `__tests__/` or
//! `fixtures/` is reported as unused.

use std::path::Path;

use crate::common::{CommandOutput, fallow_bin, run_fallow_in_root, scrub_analysis_env};
use tempfile::TempDir;

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// A monorepo with Vitest at the root and two packages. Each package has two
/// tests that import its source, one of them in `__tests__/`, plus a helper
/// in `__tests__/` and a module in `fixtures/` that nothing imports.
fn monorepo(config: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "mono", "private": true, "workspaces": ["packages/*"], "devDependencies": { "vitest": "3.0.0" } }"#,
    );
    for name in ["a", "b"] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(r#"{{ "name": "@mono/{name}", "main": "src/index.js" }}"#),
        );
        write(
            root,
            &format!("packages/{name}/src/index.js"),
            "export const value = 1;\n",
        );
        write(
            root,
            &format!("packages/{name}/src/index.test.js"),
            "import { value } from './index.js';\nconsole.log(value);\n",
        );
        write(
            root,
            &format!("packages/{name}/src/__tests__/leftover.js"),
            "export const helper = 1;\n",
        );
        write(
            root,
            &format!("packages/{name}/src/__tests__/value.test.js"),
            "import { value } from '../index.js';\nconsole.log(value);\n",
        );
        write(
            root,
            &format!("packages/{name}/test/fixtures/leftover.js"),
            "export const data = 1;\n",
        );
    }
    write(root, ".fallowrc.json", config);
    dir
}

fn unused_files(root: &Path) -> Vec<String> {
    let output = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    assert!(
        output.code == 0 || output.code == 1,
        "dead-code should not crash. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let json = crate::common::parse_analysis(&output);
    let mut paths: Vec<String> = json["unused_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    paths.sort();
    paths
}

#[test]
fn plugin_patterns_keep_leftover_test_and_fixture_files_used_by_default() {
    let dir = monorepo("{}");
    assert!(unused_files(dir.path()).is_empty());
}

#[test]
fn ignore_plugin_entries_reports_leftovers_only_in_the_selected_workspace() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/a": { "ignorePluginEntries": ["**/__tests__/**", "**/fixtures/**"] } } } }"#,
    );
    assert_eq!(
        unused_files(dir.path()),
        vec![
            "packages/a/src/__tests__/leftover.js".to_string(),
            "packages/a/test/fixtures/leftover.js".to_string(),
        ]
    );
}

#[test]
fn a_star_item_turns_off_every_plugin_entry_pattern() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/b": { "ignorePluginEntries": ["*"] } } } }"#,
    );
    assert_eq!(
        unused_files(dir.path()),
        vec![
            "packages/b/src/__tests__/leftover.js".to_string(),
            "packages/b/src/__tests__/value.test.js".to_string(),
            "packages/b/src/index.test.js".to_string(),
            "packages/b/test/fixtures/leftover.js".to_string(),
        ]
    );
}

#[test]
fn ignore_plugin_entries_keeps_files_that_an_import_reaches() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/*": { "ignorePluginEntries": ["**/__tests__/**"] } } } }"#,
    );
    write(
        dir.path(),
        "packages/b/src/index.test.js",
        "import { value } from './index.js';\nimport { helper } from './__tests__/leftover.js';\nconsole.log(value, helper);\n",
    );
    assert_eq!(
        unused_files(dir.path()),
        vec!["packages/a/src/__tests__/leftover.js".to_string()]
    );
}

/// A root with Vitest, the workspace `packages/a`, and the nested workspace
/// `packages/a/nested`. Each has a helper in `__tests__/` that nothing
/// imports.
fn nested_monorepo(root_package: &str, config: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "package.json", root_package);
    write(
        root,
        "packages/a/package.json",
        r#"{ "name": "a", "main": "src/index.js", "workspaces": ["nested"], "devDependencies": { "vitest": "3.0.0" } }"#,
    );
    write(root, "packages/a/src/index.js", "export const a = 1;\n");
    write(
        root,
        "packages/a/src/__tests__/one.js",
        "export const one = 1;\n",
    );
    write(
        root,
        "packages/a/nested/package.json",
        r#"{ "name": "nested", "main": "src/index.js" }"#,
    );
    write(
        root,
        "packages/a/nested/src/index.js",
        "export const n = 1;\n",
    );
    write(
        root,
        "packages/a/nested/src/__tests__/one.js",
        "export const one = 1;\n",
    );
    write(root, ".fallowrc.json", config);
    dir
}

const NESTED_ROOT: &str = r#"{ "name": "mono", "private": true, "workspaces": ["packages/a", "packages/a/nested"], "devDependencies": { "vitest": "3.0.0" } }"#;

#[test]
fn a_parent_key_does_not_reach_a_nested_workspace_without_a_key() {
    let dir = nested_monorepo(
        NESTED_ROOT,
        r#"{ "workspaces": { "settings": { "packages/a": { "ignorePluginEntries": ["**/__tests__/**"] } } } }"#,
    );
    assert_eq!(
        unused_files(dir.path()),
        vec!["packages/a/src/__tests__/one.js".to_string()]
    );
}

#[test]
fn a_nested_workspace_removes_a_pattern_of_its_parent_plugin_pass() {
    let dir = nested_monorepo(
        r#"{ "name": "mono", "private": true, "workspaces": ["packages/a", "packages/a/nested"] }"#,
        r#"{ "workspaces": { "settings": { "packages/a/nested": { "ignorePluginEntries": ["**/__tests__/**"] } } } }"#,
    );
    assert_eq!(
        unused_files(dir.path()),
        vec!["packages/a/nested/src/__tests__/one.js".to_string()]
    );
}

#[test]
fn a_config_include_equal_to_a_default_pattern_stays() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/a": { "ignorePluginEntries": ["*"] } } } }"#,
    );
    write(
        dir.path(),
        "vitest.config.ts",
        "export default { test: { include: ['**/__tests__/**/*.{js,jsx,ts,tsx,mjs,cjs,mts,cts}'] } };\n",
    );
    let unused = unused_files(dir.path());
    assert!(
        !unused.contains(&"packages/a/src/__tests__/leftover.js".to_string()),
        "{unused:?}"
    );
}

fn run_with_default_log(root: &Path) -> CommandOutput {
    let mut cmd = std::process::Command::new(fallow_bin());
    cmd.env("NO_COLOR", "1")
        .env_remove("RUST_LOG")
        .env_remove("FALLOW_QUIET");
    scrub_analysis_env(&mut cmd);
    let output = cmd
        .args(["dead-code", "--no-cache", "--root"])
        .arg(root)
        .output()
        .expect("run fallow");
    CommandOutput::from_process(output)
}

#[test]
fn an_item_that_removes_no_plugin_entry_warns() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/a": { "ignorePluginEntries": ["**/__test__/**"] } } } }"#,
    );
    let output = run_with_default_log(dir.path());
    assert!(
        output.stderr.contains(
            "workspaces.settings['packages/a'].ignorePluginEntries item '**/__test__/**' named no built-in plugin pattern"
        ),
        "stderr: {}",
        output.stderr
    );
}

#[test]
fn a_negated_item_fails_config_load() {
    let dir = monorepo(
        r#"{ "workspaces": { "settings": { "packages/a": { "ignorePluginEntries": ["!**/__tests__/**"] } } } }"#,
    );
    let output = run_fallow_in_root("dead-code", dir.path(), &["--format", "json"]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
}

/// A config names a Nitro default by its exact text, so that text must not
/// change. The Vite config keeps the defaults in `web`, where `serverEntry`
/// makes the plugin register them again.
#[test]
fn nitro_default_patterns_keep_their_names() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "mono", "private": true, "workspaces": ["packages/*"] }"#,
    );
    for (name, dependency) in [("api", "nitropack"), ("web", "nitro")] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(
                r#"{{ "name": "@mono/{name}", "devDependencies": {{ "{dependency}": "*" }} }}"#
            ),
        );
        write(
            root,
            &format!("packages/{name}/routes/leftover.ts"),
            "export default () => 'ok';\n",
        );
    }
    write(root, "packages/web/vite.config.ts", "export default {};\n");
    write(
        root,
        "packages/web/nitro.config.ts",
        "export default { serverEntry: false };\n",
    );
    let leftovers = [
        "packages/api/routes/leftover.ts",
        "packages/web/routes/leftover.ts",
    ];
    let reported = || {
        let mut unused = unused_files(root);
        unused.retain(|path| leftovers.contains(&path.as_str()));
        unused
    };
    assert!(reported().is_empty(), "{:?}", reported());

    write(
        root,
        ".fallowrc.json",
        r#"{ "workspaces": { "settings": { "packages/*": {
            "ignorePluginEntries": ["routes/**/*.{ts,js}"]
        } } } }"#,
    );
    assert_eq!(reported(), leftovers);
}
