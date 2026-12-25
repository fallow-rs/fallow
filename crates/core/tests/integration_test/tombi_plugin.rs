//! Integration tests for the Tombi plugin.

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
fn tombi_config_files_credit_dev_dependency() {
    for package_name in ["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"] {
        for config_path in ["tombi.toml", ".tombi.toml", ".config/tombi.toml"] {
            let dir = tempfile::tempdir().expect("temp dir");
            let manifest = format!(
                r#"{{
                    "name": "tombi-config-app",
                    "main": "src/index.ts",
                    "devDependencies": {{
                        "{package_name}": "^0.7.0",
                        "unused-control": "^1.0.0"
                    }}
                }}"#
            );
            write_files(
                dir.path(),
                &[
                    ("package.json", &manifest),
                    (config_path, "toml-version = \"v1.0.0\"\n"),
                    ("src/index.ts", "export const ok = 1;\n"),
                ],
            );

            let unused = unused_dev_deps(dir.path());
            assert!(
                !unused.iter().any(|dep| dep == package_name),
                "{package_name} should be credited by {config_path}, got {unused:?}"
            );
            assert!(
                unused.iter().any(|dep| dep == "unused-control"),
                "unreferenced devDependency should still report for {package_name} with {config_path}, got {unused:?}"
            );
        }
    }
}

#[test]
fn tombi_script_credits_cli_and_unscoped_packages_without_node_modules() {
    for package_name in ["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"] {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest = format!(
            r#"{{
                "name": "tombi-script-app",
                "main": "src/index.ts",
                "scripts": {{
                    "lint:toml": "tombi lint"
                }},
                "devDependencies": {{
                    "{package_name}": "^0.7.0"
                }}
            }}"#
        );
        write_files(
            dir.path(),
            &[
                ("package.json", &manifest),
                ("src/index.ts", "export const ok = 1;\n"),
            ],
        );

        let unused = unused_dev_deps(dir.path());
        assert!(
            !unused.iter().any(|dep| dep == package_name),
            "{package_name} should be credited by the tombi script binary, got {unused:?}"
        );
    }
}

#[test]
fn tombi_script_with_installed_unscoped_package_credits_tombi() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "tombi-installed-app",
                    "main": "src/index.ts",
                    "scripts": {
                        "lint:toml": "tombi lint"
                    },
                    "devDependencies": {
                        "tombi": "^0.7.0"
                    }
                }"#,
            ),
            (
                "node_modules/tombi/package.json",
                r#"{
                    "name": "tombi",
                    "bin": {
                        "tombi": "bin/tombi"
                    }
                }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    assert!(
        !unused.iter().any(|dep| dep == "tombi"),
        "installed tombi package should be credited by tombi lint, got {unused:?}"
    );
}

#[test]
fn pyproject_toml_alone_does_not_credit_tombi() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(
        dir.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "tombi-unused-app",
                    "main": "src/index.ts",
                    "devDependencies": {
                        "tombi": "^0.7.0",
                        "@tombi-toml/cli": "^0.7.0"
                    }
                }"#,
            ),
            ("pyproject.toml", "[project]\nname = \"app\"\n"),
            ("src/index.ts", "export const ok = 1;\n"),
        ],
    );

    let unused = unused_dev_deps(dir.path());
    for package_name in ["tombi", "@tombi-toml/cli"] {
        assert!(
            unused.iter().any(|dep| dep == package_name),
            "{package_name} without tombi config or script should report as unused, got {unused:?}"
        );
    }
}
