//! Integration tests for the Steiger plugin.

use std::path::Path;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, contents) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
}

fn unused_files(results: &fallow_core::results::AnalysisResults, root: &Path) -> Vec<String> {
    results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

fn unused_dev_deps(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect()
}

#[test]
fn steiger_config_keeps_config_and_credits_imported_plugin() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "steiger-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "steiger": "^0.5.0",
                        "@feature-sliced/steiger-plugin": "^0.5.0",
                        "unused-control": "^1.0.0"
                    }
                }"#,
            ),
            (
                "steiger.config.ts",
                r#"import { defineConfig } from "steiger";
import fsd from "@feature-sliced/steiger-plugin";

export default defineConfig([...fsd.configs.recommended]);
"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let files = unused_files(&results, dir.path());
    let deps = unused_dev_deps(&results);

    assert!(
        !files.iter().any(|path| path == "steiger.config.ts"),
        "steiger.config.ts should stay used, got {files:?}"
    );
    assert!(
        !deps.iter().any(|dep| dep == "steiger"),
        "steiger should be credited, got {deps:?}"
    );
    assert!(
        !deps
            .iter()
            .any(|dep| dep == "@feature-sliced/steiger-plugin"),
        "@feature-sliced/steiger-plugin should be credited from steiger.config.ts, got {deps:?}"
    );
    assert!(
        deps.iter().any(|dep| dep == "unused-control"),
        "unreferenced devDependency should still report, got {deps:?}"
    );
}

#[test]
fn steiger_workspace_uses_project_root_config() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "steiger-monorepo",
                    "private": true,
                    "workspaces": ["packages/*"],
                    "devDependencies": {
                        "@feature-sliced/steiger-plugin": "^0.5.0"
                    }
                }"#,
            ),
            (
                "steiger.config.js",
                r#"import { defineConfig } from "steiger";
import fsd from "@feature-sliced/steiger-plugin";

export default defineConfig([...fsd.configs.recommended]);
"#,
            ),
            (
                "packages/app/package.json",
                r#"{
                    "name": "app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "steiger": "^0.5.0",
                        "unused-control": "^1.0.0"
                    }
                }"#,
            ),
            ("packages/app/src/index.ts", "export const app = 1;\n"),
        ],
    );

    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let files = unused_files(&results, dir.path());
    let deps = unused_dev_deps(&results);

    assert!(
        !files.iter().any(|path| path == "steiger.config.js"),
        "root steiger.config.js should stay used when a workspace declares steiger, got {files:?}"
    );
    assert!(
        !deps.iter().any(|dep| dep == "steiger"),
        "steiger should be credited in workspace, got {deps:?}"
    );
    assert!(
        deps.iter().any(|dep| dep == "unused-control"),
        "unreferenced devDependency should still report, got {deps:?}"
    );
}

#[test]
fn steiger_script_custom_config_and_file_target() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "steiger-script-app",
                    "main": "src/index.ts",
                    "scripts": {
                        "lint:fsd": "steiger ./src/dead.ts -c tools/fsd.ts"
                    },
                    "devDependencies": {
                        "steiger": "^0.5.0",
                        "@feature-sliced/steiger-plugin": "^0.5.0",
                        "unused-control": "^1.0.0"
                    }
                }"#,
            ),
            (
                "tools/fsd.ts",
                r#"import { defineConfig } from "steiger";
import fsd from "@feature-sliced/steiger-plugin";

export default defineConfig([...fsd.configs.recommended]);
"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("src/dead.ts", "export const dead = 2;\n"),
        ],
    );

    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let files = unused_files(&results, dir.path());
    let deps = unused_dev_deps(&results);

    assert!(
        !files.iter().any(|path| path == "tools/fsd.ts"),
        "custom config passed to steiger -c should stay used, got {files:?}"
    );
    assert!(
        files.iter().any(|path| path == "src/dead.ts"),
        "lint target ./src/dead.ts must not mark dead files as used, got {files:?}"
    );
    assert!(
        !deps.iter().any(|dep| dep == "steiger"),
        "steiger should be credited by the script, got {deps:?}"
    );
    assert!(
        !deps
            .iter()
            .any(|dep| dep == "@feature-sliced/steiger-plugin"),
        "@feature-sliced/steiger-plugin should be credited from tools/fsd.ts, got {deps:?}"
    );
    assert!(
        deps.iter().any(|dep| dep == "unused-control"),
        "unreferenced devDependency should still report, got {deps:?}"
    );
}

#[test]
fn steiger_without_config_or_script_stays_unused() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "steiger-unused-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "steiger": "^0.5.0",
                        "@feature-sliced/steiger-plugin": "^0.5.0"
                    }
                }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let deps = unused_dev_deps(&results);

    assert!(
        deps.iter().any(|dep| dep == "steiger"),
        "steiger without config or script should report as unused, got {deps:?}"
    );
    assert!(
        deps.iter()
            .any(|dep| dep == "@feature-sliced/steiger-plugin"),
        "@feature-sliced/steiger-plugin without config should report as unused, got {deps:?}"
    );
}
