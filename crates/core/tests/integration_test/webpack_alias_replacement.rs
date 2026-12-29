//! Webpack `resolve.alias` replacement files that the resolver never reaches.
//!
//! Fallow applies a plugin alias only when the normal resolution of an import
//! fails. A relative key and a bare key for an installed package resolve
//! without the alias, so the replacement file has no consumer in the graph.

use super::common::create_config;
use fallow_config::ResolvedConfigFlags;

fn write(path: &std::path::Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write file");
}

fn unused_export_keys(
    results: &fallow_core::results::AnalysisResults,
    root: &std::path::Path,
) -> Vec<String> {
    let mut keys: Vec<String> = results
        .unused_exports
        .iter()
        .map(|e| {
            let path = e.export.path.strip_prefix(root).unwrap_or(&e.export.path);
            format!(
                "{}:{}",
                path.to_string_lossy().replace('\\', "/"),
                e.export.export_name
            )
        })
        .collect();
    keys.sort();
    keys
}

fn unused_file_keys(
    results: &fallow_core::results::AnalysisResults,
    root: &std::path::Path,
) -> Vec<String> {
    let mut keys: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            let path = f.file.path.strip_prefix(root).unwrap_or(&f.file.path);
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    keys.sort();
    keys
}

fn write_project(root: &std::path::Path, alias: &str) {
    write(
        &root.join("package.json"),
        r#"{
            "name": "repro",
            "private": true,
            "main": "src/index.js",
            "dependencies": { "pkg": "1.0.0" },
            "devDependencies": { "webpack": "5.0.0" }
        }"#,
    );
    write(
        &root.join("node_modules/pkg/package.json"),
        r#"{ "name": "pkg", "version": "1.0.0", "main": "index.js" }"#,
    );
    write(
        &root.join("node_modules/pkg/index.js"),
        "export const query = () => 'real';\n",
    );
    write(
        &root.join("webpack.config.js"),
        &format!(
            r#"const path = require("path");
module.exports = {{
  entry: "./src/index.js",
  resolve: {{ alias: {{ {alias} }} }},
}};
"#
        ),
    );
}

/// A relative key resolves to the original file in fallow. Webpack joins a
/// relative import with the importer directory relative to the package root,
/// so `./clock.js` in `src/index.js` matches the key `./src/clock.js`, and
/// webpack loads the replacement file instead.
#[test]
fn relative_key_replacement_exports_are_used_with_include_entry_exports() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#""./src/clock.js": path.resolve(__dirname, "mocks/clock.js")"#,
    );
    write(
        &root.join("src/clock.js"),
        "export const now = () => 1;\nexport const unusedReal = 2;\n",
    );
    write(
        &root.join("mocks/clock.js"),
        "export const now = () => 0;\nexport const unusedReal = 0;\n",
    );
    write(
        &root.join("src/index.js"),
        "import { now } from \"./clock.js\";\n\nexport const run = () => now();\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        unused_file_keys(&results, root).is_empty(),
        "webpack loads the replacement file: {:?}",
        unused_file_keys(&results, root)
    );
    assert_eq!(
        unused_export_keys(&results, root),
        vec![
            "src/clock.js:unusedReal".to_string(),
            "src/index.js:run".to_string(),
        ],
        "only the unused export of the original file and the entry stay reportable"
    );
}

/// A bare key names an installed package. The import resolves to the real
/// package, so the exports of the replacement file must stay credited.
#[test]
fn installed_package_key_replacement_exports_are_used_with_include_entry_exports() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(root, r#"pkg: path.resolve(__dirname, "mocks/pkg.js")"#);
    write(
        &root.join("mocks/pkg.js"),
        "export const query = () => 'mock';\nexport const tool = () => 'mock';\n",
    );
    write(
        &root.join("src/index.js"),
        "import { query } from \"pkg\";\n\nexport const run = () => query();\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        unused_file_keys(&results, root).is_empty(),
        "webpack loads the replacement file: {:?}",
        unused_file_keys(&results, root)
    );
    assert_eq!(
        unused_export_keys(&results, root),
        vec!["src/index.js:run".to_string()],
        "the replacement file stands in for the installed package"
    );
}

/// A bare key for a package that is not installed routes the import to the
/// replacement file, so an unused export there stays reportable.
#[test]
fn missing_package_key_keeps_precise_export_tracking() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#"absent: path.resolve(__dirname, "mocks/absent.js")"#,
    );
    write(
        &root.join("mocks/absent.js"),
        "export const used = 1;\nexport const unusedMock = 2;\n",
    );
    write(
        &root.join("src/index.js"),
        "import { used } from \"absent\";\n\nexport const run = () => used;\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_export_keys(&results, root),
        vec![
            "mocks/absent.js:unusedMock".to_string(),
            "src/index.js:run".to_string(),
        ],
        "the resolver routes the import to the replacement file"
    );
}

/// A path-alias key, such as `@lib`, routes the import to the replacement
/// file, so an unused export there stays reportable.
#[test]
fn path_alias_key_keeps_precise_export_tracking() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#""@lib": path.resolve(__dirname, "src/lib/index.js")"#,
    );
    write(
        &root.join("src/lib/index.js"),
        "export const used = 1;\nexport const unusedLib = 2;\n",
    );
    write(
        &root.join("src/index.js"),
        "import { used } from \"@lib\";\n\nexport const run = () => used;\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_export_keys(&results, root),
        vec![
            "src/index.js:run".to_string(),
            "src/lib/index.js:unusedLib".to_string(),
        ],
        "the resolver routes the import to the replacement file"
    );
}

/// A trailing `$` marks an exact-match key. `pkg$` still names the installed
/// package, so webpack loads the replacement file.
#[test]
fn exact_match_installed_package_key_seeds_the_replacement() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(root, r#"pkg$: path.resolve(__dirname, "mocks/pkg.js")"#);
    write(
        &root.join("mocks/pkg.js"),
        "export const query = () => 'mock';\nexport const tool = () => 'mock';\n",
    );
    write(
        &root.join("src/index.js"),
        "import { query } from \"pkg\";\n\nexport const run = () => query();\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        unused_file_keys(&results, root).is_empty(),
        "webpack loads the replacement file: {:?}",
        unused_file_keys(&results, root)
    );
    assert_eq!(
        unused_export_keys(&results, root),
        vec!["src/index.js:run".to_string()],
        "the replacement file stands in for the installed package"
    );
}

fn unlisted_and_unresolved(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let unlisted = results
        .unlisted_dependencies
        .iter()
        .map(|issue| format!("unlisted {}", issue.dep.package_name));
    let unresolved = results
        .unresolved_imports
        .iter()
        .map(|issue| format!("unresolved {}", issue.import.specifier));
    unlisted.chain(unresolved).collect()
}

/// An exact key matches no subpath. The bundler loads `pkg/styles.css` from
/// the package, also when no manifest declares that package.
#[test]
fn exact_match_key_of_an_undeclared_package_captures_no_subpath() {
    for (config, contents) in [
        (
            "webpack.config.js",
            r#"module.exports = { entry: "./src/index.js", resolve: { alias: { "@m/ui$": "./src/stub" } } };"#,
        ),
        (
            "vite.config.js",
            r#"export default { resolve: { alias: [{ find: /^@m\/ui$/, replacement: "./src/stub" }] } };"#,
        ),
        (
            "vitest.config.js",
            r#"export default { test: { alias: [{ find: /^@m\/ui$/, replacement: "./src/stub" }] } };"#,
        ),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("package.json"),
            r#"{"name":"repro","private":true,"main":"src/index.js","devDependencies":{"webpack":"5","vite":"6","vitest":"3"}}"#,
        );
        write(&root.join(config), contents);
        write(
            &root.join("src/index.js"),
            "import { used } from '@m/ui';\nimport '@m/ui/styles.css';\nconsole.log(used);\n",
        );
        write(
            &root.join("src/stub.js"),
            "export const used = 1;\nexport const dead = 2;\n",
        );

        let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");

        assert_eq!(
            unlisted_and_unresolved(&results),
            ["unlisted @m/ui"],
            "{config}: only the subpath import needs the package"
        );
        assert_eq!(
            unused_export_keys(&results, root),
            ["src/stub.js:dead"],
            "{config}"
        );
    }
}

/// The import of `react` loads the replacement package, so the exports that it
/// names belong to that package.
#[test]
fn package_alias_import_resolves_to_the_replacement_package() {
    for (config, contents) in [
        (
            "webpack.config.js",
            r#"module.exports = { entry: "./src/index.js", resolve: { alias: { react: "@acme/shim" } } };"#,
        ),
        (
            "vite.config.js",
            r#"export default { resolve: { alias: { react: "@acme/shim" } } };"#,
        ),
        (
            "vitest.config.js",
            r#"export default { test: { alias: { react: "@acme/shim" } } };"#,
        ),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("package.json"),
            r#"{"name":"repro","private":true,"main":"src/index.js","workspaces":["packages/*"],"dependencies":{"@acme/shim":"*"},"devDependencies":{"webpack":"5","vite":"6","vitest":"3"}}"#,
        );
        write(&root.join(config), contents);
        write(
            &root.join("src/index.js"),
            "import { h } from 'react';\nimport { jsx } from 'react/jsx-runtime';\nconsole.log(h, jsx);\n",
        );
        write(
            &root.join("packages/shim/package.json"),
            r#"{"name":"@acme/shim","private":true,"exports":{".":"./index.js","./jsx-runtime":"./jsx.js"}}"#,
        );
        write(
            &root.join("packages/shim/index.js"),
            "export const h = 1;\nexport const dead = 2;\n",
        );
        write(
            &root.join("packages/shim/jsx.js"),
            "export const jsx = 1;\n",
        );
        let mut resolved = create_config(root.to_path_buf());
        resolved.runtime = resolved
            .runtime
            .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);

        let results = crate::run(&resolved).expect("analysis");

        assert_eq!(
            unlisted_and_unresolved(&results),
            [""; 0],
            "{config}: the alias provides `react`"
        );
        assert_eq!(
            unused_export_keys(&results, root),
            ["packages/shim/index.js:dead"],
            "{config}"
        );
    }
}

/// A manifest covers the files of its own package. The `react` entry of
/// `packages/other` says nothing about the imports of `apps/web`.
#[test]
fn package_alias_applies_when_only_another_workspace_declares_the_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{"name":"repro","private":true,"workspaces":["apps/*","packages/*"]}"#,
    );
    write(
        &root.join("apps/web/package.json"),
        r#"{"name":"web","private":true,"main":"src/index.js","dependencies":{"@acme/shim":"*"},"devDependencies":{"vite":"6"}}"#,
    );
    write(
        &root.join("apps/web/vite.config.js"),
        r#"export default { resolve: { alias: { react: "@acme/shim" } } };"#,
    );
    write(
        &root.join("apps/web/src/index.js"),
        "import { h } from 'react';\nconsole.log(h);\n",
    );
    write(
        &root.join("packages/other/package.json"),
        r#"{"name":"other","private":true,"main":"index.js","dependencies":{"react":"19"}}"#,
    );
    write(
        &root.join("packages/other/index.js"),
        "import { useState } from 'react';\nconsole.log(useState);\n",
    );
    write(
        &root.join("packages/shim/package.json"),
        r#"{"name":"@acme/shim","private":true,"exports":"./index.js"}"#,
    );
    write(
        &root.join("packages/shim/index.js"),
        "export const h = 1;\nexport const dead = 2;\n",
    );
    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);

    let results = crate::run(&config).expect("analysis");

    assert_eq!(unlisted_and_unresolved(&results), [""; 0]);
    assert_eq!(
        unused_export_keys(&results, root),
        ["packages/shim/index.js:dead"]
    );
    assert!(
        results.unused_dependencies.is_empty(),
        "each package uses its own dependency: {:?}",
        results.unused_dependencies
    );
}

/// The member reads of a module object from `require()` are not tracked, so
/// the namespace re-exports of a required entry stay credited. An alias gives
/// the same findings as a `require()` of the replacement package itself. The
/// workspace package `@acme/legacy` has no `lost` file, so that import has no
/// target before the alias applies.
#[test]
fn package_alias_of_a_require_call_keeps_the_commonjs_provenance() {
    let findings = |specifier: &str| {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("package.json"),
            r#"{"name":"repro","private":true,"main":"src/index.js","workspaces":["packages/*"],"dependencies":{"@acme/shim":"*"},"devDependencies":{"webpack":"5"}}"#,
        );
        write(
            &root.join("webpack.config.js"),
            r#"module.exports = { entry: "./src/index.js", resolve: { alias: { react: "@acme/shim", "@acme/legacy": "@acme/shim" } } };"#,
        );
        write(
            &root.join("src/index.js"),
            &format!("const shim = require('{specifier}');\nconsole.log(shim.api.used);\n"),
        );
        write(
            &root.join("packages/shim/package.json"),
            r#"{"name":"@acme/shim","private":true,"exports":{".":"./index.js","./lost":"./index.js"}}"#,
        );
        write(
            &root.join("packages/legacy/package.json"),
            r#"{"name":"@acme/legacy","private":true}"#,
        );
        write(
            &root.join("packages/shim/index.js"),
            "export * as api from './api.js';\n",
        );
        write(
            &root.join("packages/shim/api.js"),
            "export const used = 1;\nexport const other = 2;\n",
        );
        let mut config = create_config(root.to_path_buf());
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
        let results = crate::run(&config).expect("analysis");
        (
            unlisted_and_unresolved(&results),
            unused_export_keys(&results, root),
        )
    };

    let direct = findings("@acme/shim");
    assert_eq!(direct, (Vec::new(), Vec::new()));
    for alias in ["react", "@acme/legacy/lost"] {
        assert_eq!(findings(alias), direct, "{alias}");
    }
}

#[test]
fn package_alias_keeps_the_runtime_export_and_the_declared_types() {
    for (name, types) in [("react", "@types/react"), ("@m/ui", "@types/m__ui")] {
        for usage in [
            "import { h } from 'pkg';",
            "import { h } from './barrel.js';",
            "const { h } = await import('pkg');",
            "const { h } = require('pkg');",
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dir.path();
            write(
                &root.join("package.json"),
                &serde_json::json!({
                    "name": "app", "private": true, "main": "src/index.js",
                    "workspaces": ["packages/*"], "dependencies": {"@acme/shim": "*"},
                    "devDependencies": {"webpack": "5", types: "1", "@types/unused": "1"}
                })
                .to_string(),
            );
            write(
                &root.join("webpack.config.js"),
                &format!(
                    "module.exports = {{ resolve: {{ alias: {{ '{name}': '@acme/shim' }} }} }};"
                ),
            );
            if usage.contains("barrel") {
                write(
                    &root.join("src/barrel.js"),
                    &format!("export {{ h }} from '{name}';"),
                );
            }
            write(
                &root.join("src/index.js"),
                &format!("{}\nconsole.log(h);", usage.replace("pkg", name)),
            );
            write(
                &root.join("packages/shim/package.json"),
                r#"{"name":"@acme/shim","private":true,"exports":"./index.js"}"#,
            );
            write(
                &root.join("packages/shim/index.js"),
                "export const h = 1;\nexport const dead = 2;\n",
            );
            let mut config = create_config(root.to_path_buf());
            config.runtime = config
                .runtime
                .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
            let results = crate::run(&config).expect("analysis");
            assert_eq!(
                unlisted_and_unresolved(&results),
                [""; 0],
                "{name}: {usage}"
            );
            assert_eq!(
                unused_export_keys(&results, root),
                ["packages/shim/index.js:dead"],
                "{name}: {usage}"
            );
            let unused: Vec<_> = results
                .unused_dev_dependencies
                .iter()
                .map(|dep| dep.dep.package_name.as_str())
                .collect();
            assert_eq!(unused, ["@types/unused"], "{name}: {usage}");
        }
    }
}

#[test]
fn package_alias_preserves_the_original_type_import_in_production() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts","dependencies":{"@types/react":"18","preact":"10","schema":"1"},"devDependencies":{"webpack":"5"}}"#,
    );
    write(
        &root.join("webpack.config.js"),
        "module.exports = { resolve: { alias: { react: 'preact/compat' } } };",
    );
    write(
        &root.join("src/index.ts"),
        "import { h } from 'react';\nimport type { Schema } from 'schema';\nexport const view: Schema = h();\n",
    );
    let config = super::common::create_production_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis");
    let type_only: Vec<_> = results
        .type_only_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert_eq!(type_only, ["schema"]);
}
