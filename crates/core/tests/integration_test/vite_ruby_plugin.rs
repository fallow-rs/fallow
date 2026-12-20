//! Integration tests for the Vite Ruby plugin.

use std::path::Path;

use super::common::create_config;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
    std::fs::write(path, content).expect("write file");
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(path, content) in files {
        write(root, path, content);
    }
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
fn vite_ruby_default_entrypoints_stay_used_and_orphans_report() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
            "name": "vite-ruby-fixture",
            "private": true,
            "devDependencies": {
                "vite-plugin-ruby": "^5.2.6",
                "unused-dev-pkg": "^1.0.0"
            }
        }"#,
    );
    write(
        root,
        "config/vite.json",
        r#"{ "all": { "sourceCodeDir": "app/frontend", "watchAdditionalPaths": [] } }"#,
    );
    write(
        root,
        "app/frontend/entrypoints/desktop.ts",
        "import { startDesktop } from '../apps/desktop/main.ts';\nstartDesktop();\n",
    );
    write(
        root,
        "app/frontend/apps/desktop/main.ts",
        "export const startDesktop = () => 'desktop started';\n",
    );
    write(
        root,
        "app/frontend/assets/application.css",
        "body { margin: 0; }\n",
    );
    write(
        root,
        "app/frontend/apps/desktop/orphan.ts",
        "export const orphan = 1;\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);

    for used in [
        "app/frontend/entrypoints/desktop.ts",
        "app/frontend/apps/desktop/main.ts",
        "app/frontend/assets/application.css",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "Vite Ruby loads {used}, unused_files={unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|path| path == "app/frontend/apps/desktop/orphan.ts"),
        "unreferenced file under sourceCodeDir must stay reportable, unused_files={unused_files:?}"
    );
    assert!(
        !results
            .unused_dev_dependencies
            .iter()
            .any(|dep| dep.dep.package_name == "vite-plugin-ruby"),
        "config/vite.json credits vite-plugin-ruby, unused_dev_dependencies={:?}",
        results.unused_dev_dependencies
    );
    assert!(
        results
            .unused_dev_dependencies
            .iter()
            .any(|dep| dep.dep.package_name == "unused-dev-pkg"),
        "unreferenced devDependency must stay reportable, unused_dev_dependencies={:?}",
        results.unused_dev_dependencies
    );
}

#[test]
fn vite_rails_custom_dirs_env_overrides_additional_entrypoints_and_aliases() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{ "name": "vite-rails-fixture", "private": true, "devDependencies": { "vite-plugin-rails": "^0.5.0" } }"#,
            ),
            (
                "config/vite.json",
                r#"{
                    "all": {
                        "sourceCodeDir": "client",
                        "entrypointsDir": "packs",
                        "additionalEntrypoints": ["~/widgets/*.ts", "app/components/**/*_component.ts"]
                    },
                    "production": { "entrypointsDir": "prod_packs", "ssrBuildEnabled": true }
                }"#,
            ),
            (
                "client/packs/app.ts",
                "import { boot } from '~/lib/helper';\nimport { badge } from '@/lib/badge';\nimport './missing';\nboot(badge);\n",
            ),
            (
                "client/lib/helper.ts",
                "export const boot = (v: string) => v;\n",
            ),
            ("client/lib/badge.ts", "export const badge = 'ok';\n"),
            ("client/prod_packs/admin.ts", "console.log('admin');\n"),
            ("client/widgets/chart.ts", "console.log('chart');\n"),
            ("app/components/card_component.ts", "console.log('card');\n"),
            (
                "client/ssr/ssr.ts",
                "export default function render() { return ''; }\n",
            ),
            (
                "app/frontend/entrypoints/legacy.ts",
                "console.log('legacy');\n",
            ),
            ("client/assets/unused.css", ".unused { color: red; }\n"),
            ("client/lib/orphan.ts", "export const orphan = 1;\n"),
        ],
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);

    for used in [
        "client/packs/app.ts",
        "client/lib/helper.ts",
        "client/lib/badge.ts",
        "client/prod_packs/admin.ts",
        "client/widgets/chart.ts",
        "app/components/card_component.ts",
        "client/ssr/ssr.ts",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "configured Vite Ruby entry or aliased module {used} should be used, unused_files={unused_files:?}"
        );
    }
    for unused in [
        "app/frontend/entrypoints/legacy.ts",
        "client/assets/unused.css",
        "client/lib/orphan.ts",
    ] {
        assert!(
            unused_files.iter().any(|path| path == unused),
            "non-entrypoint {unused} should stay reportable, unused_files={unused_files:?}"
        );
    }
    let unresolved_specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.specifier.as_str())
        .collect();
    assert_eq!(
        unresolved_specifiers,
        vec!["./missing"],
        "~/ and @/ aliases should resolve while broken relative imports still report"
    );
}

#[test]
fn vite_ruby_empty_additional_entrypoints_opts_out_and_vite_config_activates() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
            "name": "vite-ruby-config-activation",
            "private": true,
            "devDependencies": {
                "vite": "^6.0.0"
            }
        }"#,
    );
    write(
        root,
        "vite.config.ts",
        "import RubyPlugin from 'vite-plugin-ruby';\nexport default { plugins: [RubyPlugin()] };\n",
    );
    write(
        root,
        "config/vite.json",
        r#"{ "all": { "additionalEntrypoints": [] } }"#,
    );
    write(
        root,
        "app/frontend/entrypoints/main.ts",
        "console.log('main');\n",
    );
    write(
        root,
        "app/frontend/assets/unused.css",
        ".unused { display: none; }\n",
    );
    write(root, "app/frontend/orphan.ts", "export const orphan = 1;\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "app/frontend/entrypoints/main.ts"),
        "vite.config.ts import should activate vite-ruby, unused_files={unused_files:?}"
    );
    for unused in ["app/frontend/assets/unused.css", "app/frontend/orphan.ts"] {
        assert!(
            unused_files.iter().any(|path| path == unused),
            "{unused} should stay reportable when additionalEntrypoints is empty, unused_files={unused_files:?}"
        );
    }
}

#[test]
fn vite_ruby_workspace_config_parses_when_root_also_activates_in_normal_and_production_runs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
            "name": "monorepo-root",
            "private": true,
            "workspaces": ["packages/*"],
            "devDependencies": {
                "vite-plugin-ruby": "^5.2.6"
            }
        }"#,
    );
    write(
        root,
        "config/vite.json",
        r#"{ "all": { "sourceCodeDir": "app/frontend", "additionalEntrypoints": [] } }"#,
    );
    write(
        root,
        "app/frontend/entrypoints/root.ts",
        "console.log('root');\n",
    );
    write(
        root,
        "packages/web/package.json",
        r#"{
            "name": "@repo/web",
            "private": true,
            "devDependencies": {
                "vite-plugin-ruby": "^5.2.6"
            }
        }"#,
    );
    write(
        root,
        "packages/web/config/vite.json",
        r#"{ "all": { "sourceCodeDir": "client", "additionalEntrypoints": [] } }"#,
    );
    write(
        root,
        "packages/web/client/entrypoints/app.ts",
        "console.log('web');\n",
    );
    write(
        root,
        "packages/web/app/frontend/entrypoints/stale.ts",
        "console.log('stale default');\n",
    );

    for production in [false, true] {
        let mut config = create_config(root.to_path_buf());
        config.runtime = config
            .runtime
            .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, production);
        let results = crate::run(&config).expect("analysis should succeed");
        let unused_files = unused_file_paths(root, &results);

        for used in [
            "app/frontend/entrypoints/root.ts",
            "packages/web/client/entrypoints/app.ts",
        ] {
            assert!(
                !unused_files.iter().any(|path| path == used),
                "production={production}: {used} should be an entry point, unused_files={unused_files:?}"
            );
        }
        assert!(
            unused_files
                .iter()
                .any(|path| path == "packages/web/app/frontend/entrypoints/stale.ts"),
            "production={production}: replaced workspace default must stay reportable, unused_files={unused_files:?}"
        );
    }
}

#[test]
fn vite_ruby_workspace_named_app_prefixes_package_relative_patterns() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
            "name": "workspace-collision-root",
            "private": true,
            "workspaces": ["app"]
        }"#,
    );
    write(
        root,
        "app/frontend/entrypoints/root-orphan.ts",
        "console.log('root orphan');\n",
    );
    write(
        root,
        "app/package.json",
        r#"{
            "name": "@repo/app",
            "private": true,
            "devDependencies": {
                "vite-plugin-ruby": "^5.2.6"
            }
        }"#,
    );
    write(
        root,
        "app/app/frontend/entrypoints/main.ts",
        "console.log('workspace entry');\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "app/app/frontend/entrypoints/main.ts"),
        "workspace entry under app/ must stay used, unused_files={unused_files:?}"
    );
    assert!(
        unused_files
            .iter()
            .any(|path| path == "app/frontend/entrypoints/root-orphan.ts"),
        "root orphan matching the unprefixed pattern must stay reportable, unused_files={unused_files:?}"
    );
}

#[test]
fn vite_ruby_distinct_env_source_dirs_scope_aliases_to_each_tree() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
            "name": "vite-ruby-multi-source-dir",
            "private": true,
            "devDependencies": {
                "vite-plugin-ruby": "^5.2.6"
            }
        }"#,
    );
    write(
        root,
        "config/vite.json",
        r#"{
            "all": { "sourceCodeDir": "client", "additionalEntrypoints": [] },
            "production": { "sourceCodeDir": "release", "additionalEntrypoints": [] }
        }"#,
    );
    write(
        root,
        "client/entrypoints/main.ts",
        "import { value } from '~/lib/shared';\nconsole.log(value);\n",
    );
    write(
        root,
        "client/lib/shared.ts",
        "export const value = 'client';\n",
    );
    write(
        root,
        "release/entrypoints/main.ts",
        "import { value } from '~/lib/shared';\nconsole.log(value);\n",
    );
    write(
        root,
        "release/lib/shared.ts",
        "export const value = 'release';\n",
    );
    write(root, "release/lib/orphan.ts", "export const orphan = 1;\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);

    for used in [
        "client/entrypoints/main.ts",
        "client/lib/shared.ts",
        "release/entrypoints/main.ts",
        "release/lib/shared.ts",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "{used} should resolve in its own sourceCodeDir tree, unused_files={unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|path| path == "release/lib/orphan.ts"),
        "orphan in release tree must stay reportable, unused_files={unused_files:?}"
    );
}
