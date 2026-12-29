#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix --production` and exports that test-side files import
//! (issue #5251).
//!
//! A production run leaves out test, story, fixture and bench files, so an
//! export that only these files import is unused in production. The finding
//! stays, but the removal of the `export` keyword breaks the import in the
//! test-side file. The fixer keeps such an export with
//! `skip_reason: "test_importers"`. In the production safety scan, unseeded
//! standalone test roots, Node default `test/` files when no test runner is
//! active, and helpers reached from those test roots also protect exports they
//! import or re-export. Detached non-test helpers still do not count. A helper
//! below `src/` that only tests import is not excluded in production, so its
//! import still credits the export, and the export is not reported at all.

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root};

const SOURCE: &str = "export const a = () => 1;\n\
export const onlyTest = () => 2;\n\
export const storyOnly = () => 3;\n\
export const fixtureOnly = () => 4;\n\
export const helperOnly = () => 5;\n\
export const orphanOnly = () => 6;\n\
export const unused = () => 7;\n\
export const factoryOnly = () => 8;\n";

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn write_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{
  "name": "t",
  "main": "src/index.ts",
  "devDependencies": { "vitest": "^3.0.0", "storybook": "^8.0.0", "@storybook/react": "^8.0.0" }
}"#,
    );
    write(
        root,
        ".storybook/main.ts",
        "export default { stories: ['../src/**/*.stories.tsx'] };\n",
    );
    write(root, "src/index.ts", "export { a } from \"./a\";\n");
    write(root, "src/a.ts", SOURCE);
    write(
        root,
        "test/a.test.ts",
        "import { onlyTest } from \"../src/a\";\n\
         import { helper } from \"./helpers\";\n\
         import { data } from \"../src/__fixtures__/data\";\n\
         import { make } from \"../src/testing/factory\";\n\
         onlyTest();\nhelper();\nmake();\nconsole.log(data);\n",
    );
    write(
        root,
        "test/helpers.ts",
        "import { helperOnly } from \"../src/a\";\nexport const helper = () => helperOnly();\n",
    );
    write(
        root,
        "src/__fixtures__/data.ts",
        "import { fixtureOnly } from \"../a\";\nexport const data = fixtureOnly();\n",
    );
    write(
        root,
        "src/testing/factory.ts",
        "import { factoryOnly } from \"../a\";\nexport const make = () => factoryOnly();\n",
    );
    write(
        root,
        "src/Button.stories.tsx",
        "import { storyOnly } from \"./a\";\nexport default { title: 'Button' };\nexport const Primary = () => storyOnly();\n",
    );
    write(
        root,
        "test/orphan-helper.ts",
        "import { orphanOnly } from \"../src/a\";\nexport const orphan = () => orphanOnly();\n",
    );
}

fn export_entries(envelope: &serde_json::Value) -> Vec<(String, Option<String>)> {
    let mut entries: Vec<(String, Option<String>)> = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["type"] == "remove_export" && fix["path"] == "src/a.ts")
        .map(|fix| {
            (
                fix["name"].as_str().unwrap().to_string(),
                fix["skip_reason"].as_str().map(str::to_string),
            )
        })
        .collect();
    entries.sort();
    entries
}

#[test]
fn fix_production_keeps_exports_that_test_side_files_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);

    let output = run_fallow_in_root(
        "fix",
        root,
        &["--production", "--dry-run", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let kept = Some("test_importers".to_string());
    assert_eq!(
        export_entries(&envelope),
        [
            ("fixtureOnly".to_string(), kept.clone()),
            ("helperOnly".to_string(), kept.clone()),
            ("onlyTest".to_string(), kept.clone()),
            ("orphanOnly".to_string(), None),
            ("storyOnly".to_string(), kept),
            ("unused".to_string(), None),
        ],
        "the fixer keeps each export that a reachable test-side file imports: {envelope:#}"
    );
}

#[test]
fn fix_production_leaves_test_imported_exports_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);

    let output =
        crate::common::apply_fix_plan(root, &["--production", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let fixed = std::fs::read_to_string(root.join("src/a.ts")).unwrap();
    for name in [
        "onlyTest",
        "storyOnly",
        "fixtureOnly",
        "helperOnly",
        "factoryOnly",
    ] {
        assert!(
            fixed.contains(&format!("export const {name} =")),
            "`{name}` keeps its export:\n{fixed}"
        );
    }
    for name in ["orphanOnly", "unused"] {
        assert!(
            fixed.contains(&format!("\nconst {name} =")),
            "`{name}` loses its export:\n{fixed}"
        );
    }
}

#[test]
fn dead_code_production_reports_test_importers_on_the_finding() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);

    let output = run_fallow_in_root(
        "dead-code",
        root,
        &["--production", "--format", "json", "--quiet"],
    );
    let envelope = crate::common::parse_analysis(&output);
    let findings = envelope["unused_exports"].as_array().unwrap();
    let finding = |name: &str| {
        findings
            .iter()
            .find(|finding| finding["export_name"] == name)
            .unwrap_or_else(|| panic!("no finding for {name}: {envelope:#}"))
    };

    let only_test = finding("onlyTest");
    let action = &only_test["actions"][0];
    assert_eq!(action["type"], "remove-export");
    assert_eq!(action["auto_fixable"], false);
    assert!(
        action["note"]
            .as_str()
            .is_some_and(|note| note.contains("test")),
        "the note gives the reason: {action:#}"
    );
    assert_eq!(
        only_test["test_importers"],
        serde_json::json!({ "files": ["test/a.test.ts"], "remaining": 0 })
    );

    let unused = finding("unused");
    assert_eq!(unused["actions"][0]["auto_fixable"], true);
    assert!(unused.get("test_importers").is_none());
    assert!(
        findings
            .iter()
            .all(|finding| finding["export_name"] != "factoryOnly"),
        "a helper below `src/` is not excluded in production, so its import credits the export"
    );
    let orphan = finding("orphanOnly");
    assert_eq!(orphan["actions"][0]["auto_fixable"], true);
    assert!(orphan.get("test_importers").is_none());
}

#[test]
fn dead_code_without_production_has_no_test_importers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);

    let output = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    let envelope = crate::common::parse_analysis(&output);
    for finding in envelope["unused_exports"].as_array().unwrap() {
        assert!(finding.get("test_importers").is_none(), "{finding:#}");
    }
}

#[test]
fn the_scan_adds_no_diagnostic_of_a_test_file_to_the_production_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(root);
    write(
        root,
        "test/broken.test.ts",
        "import { onlyTest } from \"../src/a\";\nconst = ;\n",
    );

    let output = run_fallow_in_root("dead-code", root, &["--production", "--format", "json"]);
    let envelope = parse_json(&output);
    let diagnostics = envelope["workspace_diagnostics"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.to_string().contains("broken.test.ts")),
        "production mode excludes the test file, so the report names none of it: {diagnostics:#?}"
    );
    assert!(
        !output.stderr.contains("broken.test.ts"),
        "the scan prints no warning: {}",
        output.stderr
    );

    let normal = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    assert!(
        parse_json(&normal).to_string().contains("broken.test.ts"),
        "the fixture must degrade the parse of the test file in a normal run"
    );
}

/// A test reaches the export through a barrel, as a default export, through a
/// namespace import, or as a type only. Each form counts as a test import.
#[test]
fn every_import_form_of_a_test_counts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "t", "main": "src/index.ts", "devDependencies": { "vitest": "^3.0.0" } }"#,
    );
    write(root, "src/index.ts", "export { used } from \"./b\";\n");
    write(
        root,
        "src/b.ts",
        "export const used = 1;\n\
         export const viaBarrel = 2;\n\
         export const viaNamespace = 3;\n\
         export type OnlyType = { a: number };\n\
         export default function viaDefault() { return 4; }\n",
    );
    write(root, "src/barrel.ts", "export * from \"./b\";\n");
    write(
        root,
        "test/b.test.ts",
        "import viaDefault from \"../src/b\";\n\
         import * as b from \"../src/b\";\n\
         import { viaBarrel } from \"../src/barrel\";\n\
         import type { OnlyType } from \"../src/b\";\n\
         const value: OnlyType = { a: viaDefault() + b.viaNamespace + viaBarrel };\n\
         console.log(value);\n",
    );

    let output = run_fallow_in_root(
        "dead-code",
        root,
        &["--production", "--format", "json", "--quiet"],
    );
    let envelope = crate::common::parse_analysis(&output);
    let importers = |key: &str, name: &str| -> serde_json::Value {
        envelope[key]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["path"] == "src/b.ts" && finding["export_name"] == name)
            .unwrap_or_else(|| panic!("no {key} finding for {name}: {envelope:#}"))["test_importers"]
            .clone()
    };
    let expected = serde_json::json!({ "files": ["test/b.test.ts"], "remaining": 0 });
    for name in ["viaBarrel", "viaNamespace", "default"] {
        assert_eq!(importers("unused_exports", name), expected, "{name}");
    }
    assert_eq!(importers("unused_types", "OnlyType"), expected);
    let type_finding = envelope["unused_types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["export_name"] == "OnlyType")
        .unwrap();
    assert_eq!(type_finding["actions"][0]["auto_fixable"], false);
}

/// Run `args` in `root` and return the exit code, or `None` when the run does
/// not finish within a minute.
fn exit_code_within_a_minute(root: &Path, args: &[&str]) -> Option<i32> {
    let stdout = tempfile::tempfile().unwrap();
    let mut child = crate::common::fallow_command()
        .current_dir(root)
        .args(args)
        .stdout(stdout)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
    while std::time::Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Issue #5668: a dead-code pass that runs on a pool worker, beside another
/// pass, starts the test-side scan. With one or two pool threads, each worker
/// waited for a scan that needed a free worker of the same pool.
#[test]
fn the_scan_finishes_when_it_starts_on_every_pool_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"issue-5668","private":true,"version":"1.0.0"}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"production":{"deadCode":true}}"#,
    );
    write(
        root,
        "a.ts",
        "import type { T } from \"./b\";\nexport type B = T;\n",
    );
    write(root, "b.ts", "export type T = number;\n");
    crate::common::git(root, &["init", "-b", "main"]);
    crate::common::commit_all(root, "base");
    crate::common::git(root, &["checkout", "-b", "head"]);
    write(
        root,
        "package.json",
        r#"{"name":"issue-5668","private":true,"version":"1.0.1"}"#,
    );
    crate::common::commit_all(root, "bump the version");

    let common = ["--no-cache", "--format", "json", "--quiet"];
    for threads in ["1", "2"] {
        let audit = [
            &["audit", "--base", "main", "--threads", threads][..],
            &common,
        ]
        .concat();
        assert_eq!(
            exit_code_within_a_minute(root, &audit),
            Some(0),
            "audit with {threads} threads did not finish with exit code 0"
        );
    }
    let combined = [&["--threads", "1"][..], &common].concat();
    assert_eq!(
        exit_code_within_a_minute(root, &combined),
        Some(0),
        "the combined run with one thread must finish and report the unused files"
    );
}

fn write_runnerless_node_test_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{
  "name": "runnerless-node-test",
  "type": "module",
  "main": "src/index.js"
}"#,
    );
    write(
        root,
        "src/index.js",
        "import { usedInProd } from \"./lib.js\";\nconsole.log(usedInProd());\n",
    );
    write(
        root,
        "src/lib.js",
        "export const usedInProd = () => 1;\n\
         export const usedInTest = () => 2;\n\
         export const dead = () => 3;\n",
    );
    write(
        root,
        "src/lib.test.js",
        "import test from \"node:test\";\n\
         import assert from \"node:assert/strict\";\n\
         import { usedInTest } from \"./lib.js\";\n\
         test(\"usedInTest\", () => { assert.equal(usedInTest(), 2); });\n",
    );
}

/// A project with `node:test` files and no test script, runner dependency, or
/// runner config still withholds exports imported by test-matching files during
/// `fix --production`, while removing unrelated dead exports and keeping normal
/// reachability rules intact.
#[test]
fn fix_production_keeps_exports_imported_by_runnerless_node_test_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_runnerless_node_test_project(root);

    let prod_dead_code = run_fallow_in_root(
        "dead-code",
        root,
        &["--production", "--format", "json", "--quiet"],
    );
    let prod_envelope = crate::common::parse_analysis(&prod_dead_code);
    let findings = prod_envelope["unused_exports"].as_array().unwrap();
    let finding = |name: &str| {
        findings
            .iter()
            .find(|item| item["path"] == "src/lib.js" && item["export_name"] == name)
            .unwrap_or_else(|| panic!("no finding for {name}: {prod_envelope:#}"))
    };

    let used_in_test = finding("usedInTest");
    assert_eq!(
        used_in_test["test_importers"],
        serde_json::json!({ "files": ["src/lib.test.js"], "remaining": 0 })
    );
    assert_eq!(used_in_test["actions"][0]["auto_fixable"], false);

    let dead = finding("dead");
    assert!(dead.get("test_importers").is_none());
    assert_eq!(dead["actions"][0]["auto_fixable"], true);

    let dry_run = run_fallow_in_root(
        "fix",
        root,
        &["--production", "--dry-run", "--format", "json", "--quiet"],
    );
    assert_eq!(dry_run.code, 0, "{}", dry_run.stderr);
    let dry_envelope = parse_json(&dry_run);
    let mut lib_entries: Vec<(String, Option<String>)> = dry_envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["type"] == "remove_export" && fix["path"] == "src/lib.js")
        .map(|fix| {
            (
                fix["name"].as_str().unwrap().to_string(),
                fix["skip_reason"].as_str().map(str::to_string),
            )
        })
        .collect();
    lib_entries.sort();
    assert_eq!(
        lib_entries,
        [
            ("dead".to_string(), None),
            ("usedInTest".to_string(), Some("test_importers".to_string())),
        ],
        "expected usedInTest to be withheld and dead to remain fixable: {dry_envelope:#}"
    );

    let applied =
        crate::common::apply_fix_plan(root, &["--production", "--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let fixed = std::fs::read_to_string(root.join("src/lib.js")).unwrap();
    assert!(
        fixed.contains("export const usedInTest ="),
        "usedInTest must keep its export:\n{fixed}"
    );
    assert!(
        fixed.contains("\nconst dead ="),
        "dead must lose its export:\n{fixed}"
    );

    let normal_dead_code = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    let normal_envelope = crate::common::parse_analysis(&normal_dead_code);
    assert!(
        normal_envelope["unused_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == "src/lib.test.js"),
        "normal reachability must still classify the unseeded test file as unused: {normal_envelope:#}"
    );
}

fn write_runnerless_edge_cases_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{
  "name": "runnerless-edge-cases",
  "type": "module",
  "main": "src/index.js"
}"#,
    );
    write(
        root,
        "src/index.js",
        "import { live } from \"./lib.js\";\nconsole.log(live());\n",
    );
    write(
        root,
        "src/lib.js",
        "export const live = () => 1;\n\
         export const unreadImport = () => 2;\n\
         export const reExported = () => 3;\n\
         export const fromTestDir = () => 4;\n\
         export const viaHelper = () => 5;\n\
         export const orphanHelperOnly = () => 6;\n\
         export const dead = () => 7;\n",
    );
    write(
        root,
        "src/lib.test.js",
        "import test from \"node:test\";\n\
         import assert from \"node:assert/strict\";\n\
         import { unreadImport } from \"./lib.js\";\n\
         import { helperValue } from \"../tests/helper.js\";\n\
         export { reExported } from \"./lib.js\";\n\
         test(\"helper\", () => { assert.equal(helperValue(), 5); });\n",
    );
    write(
        root,
        "test/foo.js",
        "import test from \"node:test\";\n\
         import assert from \"node:assert/strict\";\n\
         import { fromTestDir } from \"../src/lib.js\";\n\
         test(\"fromTestDir\", () => { assert.equal(fromTestDir(), 4); });\n",
    );
    write(
        root,
        "tests/helper.js",
        "import { viaHelper as value } from \"../src/lib.js\";\n\
         export const helperValue = () => value();\n",
    );
    write(
        root,
        "tests/orphan-helper.js",
        "import { orphanHelperOnly } from \"../src/lib.js\";\n\
         export const unusedHelper = () => orphanHelperOnly();\n",
    );
}

/// Unread named imports, re-exports, Node default `test/*.js` files, and
/// transitive test helpers reached from test roots all protect exports during
/// `fix --production`, while detached helpers under `tests/` do not.
#[test]
fn fix_production_protects_unread_imports_reexports_node_test_dir_and_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_runnerless_edge_cases_project(root);

    let dry_run = run_fallow_in_root(
        "fix",
        root,
        &["--production", "--dry-run", "--format", "json", "--quiet"],
    );
    assert_eq!(dry_run.code, 0, "{}", dry_run.stderr);
    let dry_envelope = parse_json(&dry_run);
    let mut lib_entries: Vec<(String, Option<String>)> = dry_envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["type"] == "remove_export" && fix["path"] == "src/lib.js")
        .map(|fix| {
            (
                fix["name"].as_str().unwrap().to_string(),
                fix["skip_reason"].as_str().map(str::to_string),
            )
        })
        .collect();
    lib_entries.sort();
    let kept = Some("test_importers".to_string());
    assert_eq!(
        lib_entries,
        [
            ("dead".to_string(), None),
            ("fromTestDir".to_string(), kept.clone()),
            ("orphanHelperOnly".to_string(), None),
            ("reExported".to_string(), kept.clone()),
            ("unreadImport".to_string(), kept.clone()),
            ("viaHelper".to_string(), kept),
        ],
        "expected test-linked exports to be withheld and dead/orphan exports to remain fixable: {dry_envelope:#}"
    );

    let applied =
        crate::common::apply_fix_plan(root, &["--production", "--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    let fixed = std::fs::read_to_string(root.join("src/lib.js")).unwrap();
    for name in [
        "live",
        "unreadImport",
        "reExported",
        "fromTestDir",
        "viaHelper",
    ] {
        assert!(
            fixed.contains(&format!("export const {name} =")),
            "`{name}` must keep its export:\n{fixed}"
        );
    }
    for name in ["orphanHelperOnly", "dead"] {
        assert!(
            fixed.contains(&format!("\nconst {name} =")),
            "`{name}` must lose its export:\n{fixed}"
        );
    }
}

/// Write an enum with one member for each kind of use, and a `package.json`
/// with the text of `manifest`.
fn write_enum_project(root: &Path, manifest: &str) {
    write(root, "package.json", manifest);
    write(
        root,
        "src/index.ts",
        "import { Kind } from \"./kind\";\nconsole.log(Kind.Live);\n",
    );
    write(
        root,
        "src/kind.ts",
        "export enum Kind {\n  Live = \"live\",\n  Probe = \"probe\",\n  Story = \"story\",\n  Dead = \"dead\",\n  Orphan = \"orphan\",\n}\n",
    );
}

/// Write the manifest of each installed package, so no peer dependency
/// caveat withholds a dependency removal.
fn install(root: &Path, packages: &[&str]) {
    for name in packages {
        write(
            root,
            &format!("node_modules/{name}/package.json"),
            &format!(r#"{{"name":"{name}","version":"1.0.0"}}"#),
        );
    }
}

fn write_vitest_storybook_enum_project(root: &Path) {
    write_enum_project(
        root,
        r#"{
  "name": "t",
  "main": "src/index.ts",
  "dependencies": {
    "dead-dep": "1.0.0",
    "left-pad": "1.0.0",
    "orphan-dep": "1.0.0",
    "story-dep": "1.0.0"
  },
  "devDependencies": { "vitest": "^3.0.0", "storybook": "^8.0.0", "@storybook/react": "^8.0.0" }
}"#,
    );
    install(
        root,
        &[
            "dead-dep",
            "left-pad",
            "orphan-dep",
            "story-dep",
            "vitest",
            "storybook",
            "@storybook/react",
        ],
    );
    write(
        root,
        ".storybook/main.ts",
        "export default { stories: ['../src/**/*.stories.tsx'] };\n",
    );
    write(
        root,
        "test/kind.test.ts",
        "import { test } from \"vitest\";\n\
         import leftPad from \"left-pad\";\n\
         import { Kind } from \"../src/kind\";\n\
         test(\"probe\", () => { leftPad(Kind.Probe, 3); });\n",
    );
    write(
        root,
        "src/Kind.stories.tsx",
        "import decorate from \"story-dep\";\n\
         import { Kind } from \"./kind\";\n\
         export default { title: \"Kind\" };\n\
         export const Primary = () => decorate(Kind.Story);\n",
    );
    write(
        root,
        "test/orphan.ts",
        "import orphan from \"orphan-dep\";\n\
         import { Kind } from \"../src/kind\";\n\
         export const unused = () => orphan(Kind.Orphan);\n",
    );
}

const PREVIEW: &[&str] = &["--production", "--dry-run", "--format", "json", "--quiet"];

/// The name and the skip reason of each fix entry of `kind`, in name order.
fn entries_of(root: &Path, kind: &str) -> Vec<(String, Option<String>)> {
    let output = run_fallow_in_root("fix", root, PREVIEW);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let mut entries: Vec<(String, Option<String>)> = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["type"] == kind)
        .map(|fix| {
            let name = fix["name"].as_str().or_else(|| fix["package"].as_str());
            (
                name.unwrap().to_string(),
                fix["skip_reason"].as_str().map(str::to_string),
            )
        })
        .collect();
    entries.sort();
    entries
}

fn planned(name: &str) -> (String, Option<String>) {
    (name.to_string(), None)
}

fn kept(name: &str) -> (String, Option<String>) {
    (name.to_string(), Some("test_importers".to_string()))
}

#[test]
fn fix_production_keeps_enum_members_and_dependencies_that_tests_and_stories_use() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_vitest_storybook_enum_project(root);

    assert_eq!(
        entries_of(root, "remove_enum_member"),
        [
            planned("Dead"),
            planned("Orphan"),
            kept("Probe"),
            kept("Story")
        ],
    );
    assert_eq!(
        entries_of(root, "remove_dependency"),
        [
            planned("dead-dep"),
            kept("left-pad"),
            planned("orphan-dep"),
            kept("story-dep"),
        ],
    );

    let report = run_fallow_in_root(
        "dead-code",
        root,
        &["--production", "--format", "json", "--quiet"],
    );
    let envelope = crate::common::parse_analysis(&report);
    for (key, name_key, name, importer) in [
        (
            "unused_enum_members",
            "member_name",
            "Probe",
            Some("test/kind.test.ts"),
        ),
        (
            "unused_enum_members",
            "member_name",
            "Story",
            Some("src/Kind.stories.tsx"),
        ),
        ("unused_enum_members", "member_name", "Orphan", None),
        (
            "unused_dependencies",
            "package_name",
            "left-pad",
            Some("test/kind.test.ts"),
        ),
        ("unused_dependencies", "package_name", "orphan-dep", None),
    ] {
        let finding = envelope[key]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding[name_key] == name)
            .unwrap_or_else(|| panic!("no finding for {name}: {envelope:#}"));
        let importers = importer.map_or(
            serde_json::Value::Null,
            |file| serde_json::json!({ "files": [file], "remaining": 0 }),
        );
        assert_eq!(finding["test_importers"], importers, "{name}");
        assert_eq!(
            finding["actions"][0]["auto_fixable"],
            importer.is_none(),
            "{name}"
        );
    }

    let applied =
        crate::common::apply_fix_plan(root, &["--production", "--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert_eq!(
        std::fs::read_to_string(root.join("src/kind.ts")).unwrap(),
        "export enum Kind {\n  Live = \"live\",\n  Probe = \"probe\",\n  Story = \"story\",\n}\n"
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["dependencies"],
        serde_json::json!({ "left-pad": "1.0.0", "story-dep": "1.0.0" })
    );
}

/// Without a test runner, a test file name and Node's `test/` folder make a
/// file a test root. A detached helper below `tests/` is not one.
#[test]
fn fix_production_keeps_enum_members_and_dependencies_of_runnerless_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_enum_project(
        root,
        r#"{
  "name": "t",
  "type": "module",
  "main": "src/index.ts",
  "dependencies": { "dead-dep": "1.0.0", "left-pad": "1.0.0", "orphan-dep": "1.0.0" }
}"#,
    );
    write(
        root,
        "src/kind.test.ts",
        "import test from \"node:test\";\n\
         import leftPad from \"left-pad\";\n\
         import { Kind } from \"./kind\";\n\
         test(\"probe\", () => { leftPad(Kind.Probe, 3); });\n",
    );
    write(
        root,
        "test/story.ts",
        "import test from \"node:test\";\n\
         import { Kind } from \"../src/kind\";\n\
         test(\"story\", () => { console.log(Kind.Story); });\n",
    );
    write(
        root,
        "tests/orphan.ts",
        "import orphan from \"orphan-dep\";\n\
         import { Kind } from \"../src/kind\";\n\
         export const unused = () => orphan(Kind.Orphan);\n",
    );

    assert_eq!(
        entries_of(root, "remove_enum_member"),
        [
            planned("Dead"),
            planned("Orphan"),
            kept("Probe"),
            kept("Story")
        ],
    );
    assert_eq!(
        entries_of(root, "remove_dependency"),
        [planned("dead-dep"), kept("left-pad"), planned("orphan-dep")],
    );
}

/// The scan also runs when the only findings are dependencies.
#[test]
fn fix_production_keeps_a_test_dependency_without_other_findings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"t","main":"src/index.ts","dependencies":{"dead-dep":"1.0.0","left-pad":"1.0.0"}}"#,
    );
    write(root, "src/index.ts", "console.log(1);\n");
    write(
        root,
        "src/index.test.ts",
        "import leftPad from \"left-pad\";\nleftPad(\"a\", 3);\n",
    );

    assert_eq!(
        entries_of(root, "remove_dependency"),
        [planned("dead-dep"), kept("left-pad")],
    );
}

/// A whole-enum read, also through a barrel or an alias, uses each member.
#[test]
fn fix_production_keeps_each_member_of_an_enum_that_a_test_reads_as_a_whole() {
    for (import, read) in [
        ("import { Kind } from \"./kind\";", "Object.values(Kind)"),
        ("import { Sort } from \"./barrel\";", "Object.values(Sort)"),
        (
            "import * as kinds from \"./kind\";",
            "Object.keys(kinds.Kind)",
        ),
        (
            "import * as all from \"./barrel\";",
            "Object.values(all.inner.Kind)",
        ),
        (
            "import { Kind } from \"./kind\";\nclass Box { kinds = Kind }",
            "Object.values(new Box().kinds)",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_enum_project(root, r#"{"name":"t","main":"src/index.ts"}"#);
        write(
            root,
            "src/barrel.ts",
            "export { Kind as Sort } from \"./kind\";\nexport * as inner from \"./kind\";\n",
        );
        write(
            root,
            "src/kind.test.ts",
            &format!("{import}\nconsole.log({read});\n"),
        );
        assert_eq!(
            entries_of(root, "remove_enum_member"),
            [kept("Dead"), kept("Orphan"), kept("Probe"), kept("Story")],
            "{import}"
        );
    }
}

/// The test-side scan cannot follow a path alias that has no target. The
/// import can still name the enum, so no member is removed.
#[test]
fn fix_production_keeps_an_enum_that_a_test_imports_through_an_unknown_alias() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_enum_project(root, r#"{"name":"t","main":"src/index.ts"}"#);
    write(
        root,
        "src/kind.test.ts",
        "import { Kind } from \"@/kind\";\nconsole.log(Kind.Probe);\n",
    );
    let entries = entries_of(root, "remove_enum_member");
    assert_eq!(entries.len(), 4, "{entries:?}");
    assert!(
        entries
            .iter()
            .all(|(_, reason)| reason.as_deref() == Some("excluded_importer")),
        "{entries:?}"
    );
}

/// The root copy that the test loads comes from the workspace without a copy
/// of its own.
#[test]
fn fix_production_does_not_credit_a_workspace_with_its_own_copy_for_a_hoisted_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"r","private":true,"workspaces":["packages/*"]}"#,
    );
    for (name, dependencies) in [
        ("a", r#"{"left-pad":"1.0.0"}"#),
        ("b", r#"{"left-pad":"2.0.0"}"#),
        ("c", "{}"),
    ] {
        write(
            root,
            &format!("packages/{name}/package.json"),
            &format!(r#"{{"name":"{name}","main":"index.ts","dependencies":{dependencies}}}"#),
        );
        write(
            root,
            &format!("packages/{name}/index.ts"),
            "console.log(1);\n",
        );
    }
    install(root, &["left-pad"]);
    install(&root.join("packages/b"), &["left-pad"]);
    write(
        root,
        "packages/c/index.test.ts",
        "import leftPad from \"left-pad\";\nleftPad(\"a\", 3);\n",
    );
    assert_eq!(
        entries_of(root, "remove_dependency"),
        [planned("left-pad"), kept("left-pad")]
    );
    let output = run_fallow_in_root("fix", root, PREVIEW);
    let planned_file = parse_json(&output)["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["type"] == "remove_dependency" && fix["skip_reason"].is_null())
        .map(|fix| fix["file"].clone());
    assert_eq!(planned_file, Some("packages/b/package.json".into()));
}
