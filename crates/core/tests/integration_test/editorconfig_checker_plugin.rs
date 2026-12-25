//! Integration tests for the `editorconfig-checker` plugin.

use std::path::Path;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, contents) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
}

fn unused_dev_deps(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    results
        .unused_dev_dependencies
        .into_iter()
        .map(|finding| finding.dep.package_name)
        .collect()
}

#[test]
fn editorconfig_checker_json_config_credits_dev_dependency() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "ec-json-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "editorconfig-checker": "^6.0.0",
                        "unused-control": "^1.0.0"
                    }
                }"#,
            ),
            (".editorconfig-checker.json", r#"{ "Exclude": ["dist/"] }"#),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    assert!(
        !unused.iter().any(|dep| dep == "editorconfig-checker"),
        "editorconfig-checker should be credited by .editorconfig-checker.json, got {unused:?}"
    );
    assert!(
        unused.iter().any(|dep| dep == "unused-control"),
        "unreferenced devDependency should still report, got {unused:?}"
    );
}

#[test]
fn editorconfig_checker_legacy_ecrc_credits_dev_dependency() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "ec-legacy-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "editorconfig-checker": "^5.1.4"
                    }
                }"#,
            ),
            (".ecrc", r#"{ "Exclude": ["dist/"] }"#),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    assert!(
        !unused.iter().any(|dep| dep == "editorconfig-checker"),
        "editorconfig-checker should be credited by .ecrc, got {unused:?}"
    );
}

#[test]
fn editorconfig_checker_ec_script_credits_dev_dependency_without_node_modules() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "ec-script-app",
                    "main": "src/index.ts",
                    "scripts": {
                        "lint:ec": "ec"
                    },
                    "devDependencies": {
                        "editorconfig-checker": "^6.0.0"
                    }
                }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    assert!(
        !unused.iter().any(|dep| dep == "editorconfig-checker"),
        "editorconfig-checker should be credited by the ec script binary, got {unused:?}"
    );
}

#[test]
fn editorconfig_file_alone_does_not_credit_editorconfig_checker() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "ec-unused-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "editorconfig-checker": "^6.0.0"
                    }
                }"#,
            ),
            (".editorconfig", "root = true\n"),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    assert!(
        unused.iter().any(|dep| dep == "editorconfig-checker"),
        "editorconfig-checker without config or script should report as unused, got {unused:?}"
    );
}
