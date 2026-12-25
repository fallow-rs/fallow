//! Issue #7380: `dprint` loads the plugin packages that its config names.

use super::common::create_config;

const CONFIG: &str = r#"{
  // dprint reads comments in each config file.
  "extends": "./node_modules/shared-dprint/dprint.json",
  "plugins": [
    "./node_modules/@dprint/typescript/plugin.wasm",
    "node_modules/dprint-plugin-yaml/plugin.wasm@0123abcd",
    "npm:@dprint/json",
    "npm:@dprint/exec/plugin.json",
    "npm:@dprint/markdown@0.19.0",
    "https://plugins.dprint.dev/node_modules/dprint-plugin-remote/plugin.wasm",
    "./tools/plugin.wasm"
  ]
}"#;

const PACKAGES: &[&str] = &[
    "dprint",
    "shared-dprint",
    "@dprint/typescript",
    "dprint-plugin-yaml",
    "@dprint/json",
    "@dprint/exec",
    "@dprint/markdown",
    "dprint-plugin-remote",
    "@dprint/unused",
];

fn unused_dev_dependencies(config_name: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let dependencies: serde_json::Map<String, serde_json::Value> = PACKAGES
        .iter()
        .map(|name| ((*name).to_string(), "*".into()))
        .collect();
    let manifest = serde_json::json!({
        "name": "app",
        "main": "index.js",
        "scripts": { "fmt": "dprint fmt" },
        "devDependencies": dependencies,
    });
    let config_path = root.join(config_name);
    std::fs::create_dir_all(config_path.parent().expect("parent")).expect("config dir");
    std::fs::write(config_path, CONFIG).expect("config");
    std::fs::write(root.join("package.json"), manifest.to_string()).expect("manifest");
    std::fs::write(root.join("index.js"), "").expect("entry");

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis succeeds");
    let mut names: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect();
    names.sort_unstable();
    names
}

/// A plugin path into `node_modules` and an `npm:` specifier without a version
/// use the installed package. dprint downloads a URL and an `npm:` specifier
/// with a version, so these two use no installed package.
#[test]
fn each_dprint_config_credits_the_installed_packages_that_it_names() {
    for name in [
        "dprint.json",
        "dprint.jsonc",
        ".dprint.json",
        ".dprint.jsonc",
        ".config/dprint.json",
    ] {
        assert_eq!(
            unused_dev_dependencies(name),
            ["@dprint/markdown", "@dprint/unused", "dprint-plugin-remote"],
            "{name}"
        );
    }
}

#[test]
fn a_file_that_dprint_does_not_read_gives_no_credit() {
    let unused = unused_dev_dependencies("dprint.config.json");
    assert!(
        unused.contains(&"@dprint/typescript".to_string()),
        "{unused:?}"
    );
}
