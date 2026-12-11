//! Integration tests for the Paraglide JS plugin.

use std::path::Path;

use super::common::create_config;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
    std::fs::write(path, content).expect("write file");
}

fn unused_file_paths(root: &Path, results: &fallow_types::results::AnalysisResults) -> Vec<String> {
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

#[test]
fn paraglide_config_files_in_the_project_directory_stay_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "paraglide-fixture",
            "private": true,
            "main": "src/index.ts",
            "scripts": { "postinstall": "paraglide-js compile" },
            "dependencies": {
                "@inlang/paraglide-js": "3.5.1",
                "@acme/i18n-strategy": "1.0.0",
                "@inlang/plugin-i18next": "1.0.0",
                "vite": "6.0.0"
            }
        }"#,
    );
    write(root, "src/index.ts", "export const app = true;\n");
    // The default project directory.
    write(
        root,
        "project.inlang/paraglide.config.ts",
        "import { strategy } from '@acme/i18n-strategy';\n\
         export default { outdir: './src/paraglide', strategy };\n",
    );
    write(
        root,
        "project.inlang/settings.json",
        r#"{ "baseLocale": "en", "locales": ["en"], "modules": ["./node_modules/@inlang/plugin-i18next/dist/index.js"] }"#,
    );
    // A project directory without the `.inlang` suffix, named in the Vite config.
    write(
        root,
        "vite.config.ts",
        "import { defineConfig } from 'vite';\n\
         import { paraglideVitePlugin } from '@inlang/paraglide-js';\n\
         export default defineConfig({\n\
           plugins: [paraglideVitePlugin({ project: './i18n/app', outdir: './src/paraglide' })],\n\
         });\n",
    );
    write(
        root,
        "i18n/app/paraglide.config.mjs",
        "export default {};\n",
    );
    // Paraglide JS reads the config file only inside the project directory.
    write(root, "src/paraglide.config.ts", "export default {};\n");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files = unused_file_paths(root, &results);
    for used in [
        "project.inlang/paraglide.config.ts",
        "i18n/app/paraglide.config.mjs",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "{used} is a Paraglide JS config file. unused_files={unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|path| path == "src/paraglide.config.ts"),
        "a config file outside the project directory stays reportable. unused_files={unused_files:?}"
    );

    let unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    for dep in [
        "@inlang/paraglide-js",
        "@acme/i18n-strategy",
        "@inlang/plugin-i18next",
    ] {
        assert!(
            !unused_deps.contains(&dep),
            "{dep} should be credited by the Paraglide JS plugin. unused_deps={unused_deps:?}"
        );
    }
}

fn unused_dependency_names(results: &fallow_types::results::AnalysisResults) -> Vec<&str> {
    results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|dep| dep.dep.package_name.as_str()),
        )
        .collect()
}

#[test]
fn inlang_settings_modules_are_credited_without_a_paraglide_config() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "paraglide-cli-fixture",
            "private": true,
            "main": "src/index.ts",
            "scripts": { "build": "paraglide-js compile" },
            "dependencies": {
                "@inlang/paraglide-js": "3.5.1",
                "@inlang/plugin-i18next": "1.0.0"
            }
        }"#,
    );
    write(root, "src/index.ts", "export const app = true;\n");
    write(
        root,
        "project.inlang/settings.json",
        r#"{ "baseLocale": "en", "locales": ["en"], "modules": ["./node_modules/@inlang/plugin-i18next/dist/index.js"] }"#,
    );

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused = unused_dependency_names(&results);
    for dep in ["@inlang/paraglide-js", "@inlang/plugin-i18next"] {
        assert!(
            !unused.contains(&dep),
            "{dep} is used by the inlang project. unused={unused:?}"
        );
    }
}

#[test]
fn unrelated_vite_config_does_not_credit_an_unused_paraglide_dependency() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "paraglide-unused-fixture",
            "private": true,
            "main": "src/index.ts",
            "devDependencies": { "@inlang/paraglide-js": "3.5.1", "vite": "6.0.0" }
        }"#,
    );
    write(root, "src/index.ts", "export const app = true;\n");
    write(root, "vite.config.ts", "export default {};\n");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused = unused_dependency_names(&results);
    assert!(
        unused.contains(&"@inlang/paraglide-js"),
        "nothing in the project runs Paraglide JS. unused={unused:?}"
    );
}
