//! End-to-end tests for Babel plugin and preset dependency detection in
//! programmatic `@babel/core` calls and `babel.config.json` / `.babelrc.cts`
//! configuration files (issue #6623).

use std::fs;

use super::common::create_config;

fn unused_dev_dep_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut names: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.clone())
        .collect();
    names.sort();
    names
}

fn unused_file_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    names.sort();
    names
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn babel_core_transform_call_credits_plugin_dev_dependencies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{
  "name": "babel-core-repro",
  "private": true,
  "type": "module",
  "scripts": {
    "check:compiler": "node scripts/check-compiler.mjs"
  },
  "devDependencies": {
    "@babel/core": "7.29.7",
    "@babel/plugin-syntax-typescript": "7.29.7",
    "babel-plugin-react-compiler": "1.0.0",
    "babel-plugin-unrelated": "1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        root.join("scripts/check-compiler.mjs"),
        r#"import { transformSync } from "@babel/core";

function notBabel(_code, _opts) {}

export function compile(code, isTSX) {
  notBabel(code, { plugins: ["babel-plugin-unrelated"] });
  return transformSync(code, {
    plugins: [
      ["@babel/plugin-syntax-typescript", { isTSX }],
      ["babel-plugin-react-compiler", { target: "19" }],
    ],
  });
}
compile("", false);
"#,
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_dev_dep_names(&results),
        vec!["babel-plugin-unrelated"],
        "only the unrelated plugin should remain unused"
    );
    assert!(
        results.unlisted_dependencies.is_empty(),
        "unexpected unlisted dependencies: {:?}",
        results.unlisted_dependencies
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn babel_config_json_and_babelrc_cts_are_discovered_and_credit_plugins() {
    for (config_name, config_body) in [
        (
            "babel.config.json",
            r#"{
  "plugins": ["@babel/plugin-syntax-typescript"],
  "presets": ["@babel/env"],
  "env": { "test": { "plugins": ["istanbul"] } },
  "overrides": [{ "test": "*.tsx", "env": { "prod": { "presets": ["@babel/react"] } } }]
}"#,
        ),
        (
            ".babelrc.cts",
            r#"export default {
  plugins: ["@babel/plugin-syntax-typescript"],
  presets: ["@babel/env"],
  env: { test: { plugins: ["istanbul"] } },
  overrides: [{ test: "*.tsx", env: { prod: { presets: ["@babel/react"] } } }],
};"#,
        ),
        (
            "babel.config.mts",
            r#"export default {
  plugins: ["@babel/plugin-syntax-typescript"],
  presets: ["@babel/env"],
  env: { test: { plugins: ["istanbul"] } },
  overrides: [{ test: "*.tsx", env: { prod: { presets: ["@babel/react"] } } }],
};"#,
        ),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{
  "name": "babel-config-repro",
  "private": true,
  "devDependencies": {
    "@babel/core": "7.29.7",
    "@babel/plugin-syntax-typescript": "7.29.7",
    "@babel/preset-env": "7.29.7",
    "@babel/preset-react": "7.29.7",
    "babel-plugin-istanbul": "7.0.0",
    "unused-control": "1.0.0"
  }
}"#,
        )
        .unwrap();
        fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
        fs::write(root.join(config_name), config_body).unwrap();

        let config = create_config(root.to_path_buf());
        let results = crate::run(&config).expect("analysis should succeed");

        assert_eq!(
            unused_dev_dep_names(&results),
            vec!["unused-control"],
            "config {config_name} should credit plugins and presets"
        );
        assert!(
            !unused_file_names(&results).contains(&config_name.to_string()),
            "config {config_name} should be marked always used"
        );
    }
}
