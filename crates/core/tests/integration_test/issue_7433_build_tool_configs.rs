//! Integration tests for #7433: configs, plugins, presets, and hooks loaded
//! by remark, release-it, Prettier, PostCSS, semantic-release, SWC, SVGR,
//! TypeDoc, and Stylelint.

use super::common::create_config;

/// Collect sorted unused file basenames and unused dependency package names.
fn unused(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let unused_files = results.unused_files.iter().map(|finding| {
        finding
            .file
            .path
            .strip_prefix(dir.path())
            .expect("relative path")
            .to_string_lossy()
            .replace('\\', "/")
    });
    let unused_deps = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|finding| finding.dep.package_name.clone()),
        );
    let mut all: Vec<String> = unused_files.chain(unused_deps).collect();
    all.sort();
    all
}

#[test]
fn remark_credits_prefixed_short_and_local_plugins() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "remark-cli": "*",
            "remark-lint": "*",
            "remark-toc": "*",
            "remark-dead": "*"
        },
        "scripts": { "lint": "remark ." }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            ".remarkrc.json",
            r#"{ "plugins": ["remark-lint", ["toc", {}], "./tools/rule.js"] }"#,
        ),
        ("tools/rule.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["remark-dead"]);
}

#[test]
fn release_it_yaml_credits_plugins_and_hooks() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "release-it": "*",
            "release-it-pnpm": "*",
            "release-it-dead": "*"
        },
        "scripts": { "release": "release-it" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            ".release-it.yaml",
            "plugins:\n  release-it-pnpm: {}\n  ./release/plugin.js: {}\nhooks:\n  after:bump: node release/after-bump.js\n",
        ),
        ("release/plugin.js", "console.log(1);"),
        ("release/after-bump.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["release-it-dead"]);
}

#[test]
fn prettier_extensionless_yaml_credits_local_plugin() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": { "prettier": "*" },
        "scripts": { "format": "prettier --write ." }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (".prettierrc", "plugins:\n  - ./tools/plugin.mjs\n"),
        ("tools/plugin.mjs", "console.log(1);"),
    ];
    assert!(unused(&files).is_empty());
}

#[test]
fn postcss_credits_parser_and_local_plugin() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "postcss": "*",
            "autoprefixer": "*",
            "postcss-scss": "*",
            "postcss-dead": "*"
        }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "postcss.config.js",
            "module.exports = { parser: 'postcss-scss', plugins: { autoprefixer: {}, './css/plugin.js': {} } };",
        ),
        ("css/plugin.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["postcss-dead"]);
}

#[test]
fn semantic_release_yaml_credits_extends_local_plugin_and_exec() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "semantic-release": "*",
            "@semantic-release/exec": "*",
            "semantic-release-monorepo": "*",
            "semantic-release-slack": "*"
        },
        "scripts": { "release": "semantic-release" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            ".releaserc.yml",
            "extends: semantic-release-monorepo\nplugins:\n  - semantic-release-slack\n  - ./release/plugin.js\n  - - '@semantic-release/exec'\n    - prepareCmd: node release/prepare.js\n",
        ),
        ("release/plugin.js", "console.log(1);"),
        ("release/prepare.js", "console.log(1);"),
    ];
    assert!(unused(&files).is_empty());
}

#[test]
fn swc_credits_experimental_plugins_and_external_helpers() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "@swc/core": "*",
            "@swc/cli": "*",
            "@swc/plugin-emotion": "*",
            "@swc/plugin-dead": "*"
        },
        "dependencies": { "@swc/helpers": "*" },
        "scripts": { "build": "swc src -d dist" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            ".swcrc",
            r#"{ "jsc": { "externalHelpers": true, "experimental": { "plugins": [["@swc/plugin-emotion", {}]] } } }"#,
        ),
    ];
    assert_eq!(unused(&files), ["@swc/plugin-dead"]);
}

#[test]
fn svgr_credits_plugins() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "@svgr/cli": "*",
            "@svgr/plugin-svgo": "*",
            "@svgr/plugin-jsx": "*",
            "@svgr/plugin-prettier": "*"
        },
        "scripts": { "icons": "svgr icons" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "svgr.config.js",
            "module.exports = { plugins: ['@svgr/plugin-svgo', '@svgr/plugin-jsx'] };",
        ),
    ];
    assert_eq!(unused(&files), ["@svgr/plugin-prettier"]);
}

#[test]
fn typedoc_credits_plugins_and_entry_points() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "typedoc": "*",
            "typedoc-plugin-markdown": "*",
            "typedoc-plugin-dead": "*"
        },
        "scripts": { "docs": "typedoc index.js" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "typedoc.json",
            r#"{ "plugin": ["typedoc-plugin-markdown", "./docs/plugin.mjs"], "entryPoints": ["src/api.ts", "src/public"] }"#,
        ),
        ("docs/plugin.mjs", "export function load() {}"),
        ("src/api.ts", "export const x = 1;"),
        ("src/public/index.ts", "export const y = 2;"),
        ("src/public/dead.ts", "export const z = 3;"),
    ];
    assert_eq!(
        unused(&files),
        ["src/public/dead.ts", "typedoc-plugin-dead"]
    );
}

#[test]
fn stylelint_credits_processors_and_formatter() {
    let package = r#"{
        "main": "index.js",
        "devDependencies": {
            "stylelint": "*",
            "stylelint-processor-x": "*",
            "stylelint-formatter-x": "*"
        },
        "scripts": { "lint": "stylelint '**/*.css'" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "stylelint.config.mjs",
            "export default { processors: ['stylelint-processor-x', './lint/processor.mjs'], formatter: 'stylelint-formatter-x', rules: {} };",
        ),
        ("lint/processor.mjs", "console.log(1);"),
    ];
    assert!(unused(&files).is_empty());
}
