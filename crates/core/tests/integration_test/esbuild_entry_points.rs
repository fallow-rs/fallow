//! End-to-end integration tests for programmatic `esbuild` `entryPoints`
//! (`build`, `buildSync`, `context`) (issue #6642).

use std::fs;
use std::path::Path;

use super::common::{create_config, create_production_config};

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write test file");
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn unused_files(results: &fallow_core::results::AnalysisResults, root: &Path) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| relative(&f.file.path, root))
        .collect();
    files.sort();
    files
}

fn unused_exports(
    results: &fallow_core::results::AnalysisResults,
    root: &Path,
) -> Vec<(String, String)> {
    let mut exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| (relative(&e.export.path, root), e.export.export_name.clone()))
        .collect();
    exports.sort();
    exports
}

#[test]
fn issue_6642_esbuild_string_entry_point_keeps_file_and_imports_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "repro",
  "private": true,
  "type": "module",
  "scripts": { "start": "tsx src/driver.ts" },
  "dependencies": { "esbuild": "1.0.0" },
  "devDependencies": { "tsx": "1.0.0" }
}"#,
    );
    write_file(
        root,
        "node_modules/esbuild/package.json",
        r#"{"name":"esbuild","version":"1.0.0"}"#,
    );
    write_file(
        root,
        "node_modules/tsx/package.json",
        r#"{"name":"tsx","version":"1.0.0"}"#,
    );
    write_file(
        root,
        "src/driver.ts",
        r#"import { build } from "esbuild";

await build({ entryPoints: ["./src/runner/harness.ts"], bundle: true });
"#,
    );
    write_file(
        root,
        "src/runner/harness.ts",
        r#"import { run } from "./helper";

run();
console.log("harness");
"#,
    );
    write_file(
        root,
        "src/runner/helper.ts",
        r"export function run() {
  return 1;
}
export const deadHelperExport = 2;
",
    );
    write_file(root, "src/unrelated-unused.ts", "export const dead = 1;\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["src/unrelated-unused.ts"],
        "esbuild entry point and its transitive import stay live while unrelated unused files stay reported"
    );
    assert_eq!(
        unused_exports(&results, root),
        vec![(
            "src/runner/helper.ts".to_string(),
            "deadHelperExport".to_string()
        )],
        "unused exports inside transitive helpers of an esbuild entry point stay reported"
    );
    assert!(results.unresolved_imports.is_empty());
    assert!(results.unlisted_dependencies.is_empty());
}

#[test]
fn esbuild_build_sync_context_namespace_cjs_object_and_map_entries_with_controls() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "esbuild-forms",
  "private": true,
  "scripts": {
    "build:esm": "node scripts/build-esm.mjs",
    "build:cjs": "node scripts/build-cjs.cjs"
  },
  "devDependencies": { "esbuild": "1.0.0" }
}"#,
    );
    write_file(
        root,
        "node_modules/esbuild/package.json",
        r#"{"name":"esbuild","version":"1.0.0"}"#,
    );
    write_file(
        root,
        "scripts/fake-builder.mjs",
        r"export function build(opts) {
  return opts;
}
",
    );
    write_file(
        root,
        "scripts/build-esm.mjs",
        r#"import * as esbuild from "esbuild";
import { buildSync, context } from "esbuild";
import { build as fakeBuild } from "./fake-builder.mjs";

esbuild.buildSync({
  entryPoints: [{ in: "./src/obj-entry.ts", out: "obj-entry" }],
  bundle: true,
});

buildSync({
  entryPoints: {
    worker: "./src/map-entry.ts",
  },
  bundle: true,
});

await context({
  entryPoints: ["src/ctx-entry.ts"],
  bundle: true,
});

// Control: non-esbuild build({ entryPoints }) must not credit its target.
fakeBuild({ entryPoints: ["./src/fake-target.ts"] });
"#,
    );
    write_file(
        root,
        "scripts/build-cjs.cjs",
        r#"const esbuild = require("esbuild");

esbuild.build({
  entryPoints: ["./src/cjs-entry.ts"],
  bundle: true,
});
"#,
    );
    write_file(
        root,
        "src/obj-entry.ts",
        "export function handler() { return 1; }\n",
    );
    write_file(
        root,
        "src/map-entry.ts",
        "export const mapApi = () => 'ok';\n",
    );
    write_file(root, "src/ctx-entry.ts", "console.log('ctx');\n");
    write_file(root, "src/cjs-entry.ts", "console.log('cjs');\n");
    write_file(root, "src/fake-target.ts", "console.log('fake');\n");
    write_file(root, "src/orphan.ts", "console.log('orphan');\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["src/fake-target.ts", "src/orphan.ts"],
        "esbuild entry points stay live while non-esbuild targets and orphan files stay reported"
    );
    assert!(
        unused_exports(&results, root).is_empty(),
        "value exports of esbuild entry points should be credited"
    );
    assert!(results.unresolved_imports.is_empty());
    assert!(results.unlisted_dependencies.is_empty());
}

#[test]
fn workspace_esbuild_script_resolves_package_local_entry_point() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "monorepo",
  "private": true,
  "workspaces": ["packages/*"],
  "devDependencies": { "esbuild": "1.0.0" }
}"#,
    );
    write_file(
        root,
        "packages/app/package.json",
        r#"{
  "name": "@repo/app",
  "scripts": { "build": "node scripts/build.mjs" }
}"#,
    );
    write_file(
        root,
        "packages/app/scripts/build.mjs",
        r#"import { build } from "esbuild";

await build({ entryPoints: ["src/entry.ts"], bundle: true });
"#,
    );
    write_file(
        root,
        "packages/app/src/entry.ts",
        "console.log('app entry');\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        unused_files(&results, root).is_empty(),
        "workspace build script should resolve package-local esbuild entryPoints"
    );
    assert!(results.unresolved_imports.is_empty());
}

#[test]
fn unreachable_script_and_speculative_missing_entry_behave_safely() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "safety-checks",
  "main": "src/index.ts",
  "scripts": { "build": "node scripts/build.mjs" },
  "devDependencies": { "esbuild": "1.0.0" }
}"#,
    );
    write_file(root, "src/index.ts", "export const app = 1;\n");
    write_file(
        root,
        "scripts/build.mjs",
        r#"import { build } from "esbuild";

await build({ entryPoints: ["./generated/runtime.ts"], bundle: true });
"#,
    );
    write_file(
        root,
        "scripts/dead-build.mjs",
        r#"import { build } from "esbuild";

await build({ entryPoints: ["./src/dead-entry.ts"], bundle: true });
"#,
    );
    write_file(root, "src/dead-entry.ts", "console.log('dead');\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["scripts/dead-build.mjs", "src/dead-entry.ts"],
        "dead build script must not keep its esbuild entry point alive"
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "missing speculative entry point must not fabricate unresolved-import findings"
    );
    assert!(
        results.unlisted_dependencies.is_empty(),
        "missing speculative entry point must not fabricate unlisted-dependency findings"
    );

    let prod_config = create_production_config(root.to_path_buf());
    let prod_results = crate::run(&prod_config).expect("production analysis should succeed");
    assert!(
        prod_results.dev_dependencies_in_production.is_empty(),
        "dev build script must not leak into production mode"
    );
}

#[test]
fn nested_script_prefers_project_root_over_script_directory_for_entry_points() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "nested-script-cwd",
  "private": true,
  "scripts": { "build": "node lib/build.mjs" },
  "devDependencies": { "esbuild": "1.0.0" }
}"#,
    );
    write_file(
        root,
        "node_modules/esbuild/package.json",
        r#"{"name":"esbuild","version":"1.0.0"}"#,
    );
    write_file(
        root,
        "lib/build.mjs",
        r#"import { build } from "esbuild";

await build({
  entryPoints: ["src/index.ts", "lib/../src/normalized.ts"],
  bundle: true,
});
"#,
    );
    write_file(root, "src/index.ts", "console.log('real entry');\n");
    write_file(root, "src/normalized.ts", "console.log('normalized');\n");
    write_file(
        root,
        "lib/src/index.ts",
        "console.log('unused sibling under lib/src');\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["lib/src/index.ts"],
        "esbuild resolves relative entryPoints from package/project root, not lib/"
    );
    assert!(results.unresolved_imports.is_empty());
}
