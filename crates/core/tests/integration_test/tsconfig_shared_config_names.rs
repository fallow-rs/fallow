//! A shared TypeScript config can have a file name that does not start with
//! `tsconfig` (issue #8048).

use std::path::Path;

use super::common::create_config;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent directory");
    }
    std::fs::write(path, content).expect("write fixture file");
}

/// The unused dev dependencies of a `tooling/typescript` workspace package
/// that declares two config packages and keeps `source` in `file_name`.
fn unused_with_config(file_name: &str, source: &str) -> Vec<String> {
    unused_of(
        &["@tsconfig/node22", "@acme/base-config"],
        file_name,
        source,
    )
}

/// The unused ones of the `declared` dev dependencies of a
/// `tooling/typescript` workspace package that keeps `source` in `file_name`.
fn unused_of(declared: &[&str], file_name: &str, source: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"repro","private":true,"workspaces":["tooling/*"]}"#,
    );
    let package = root.join("tooling/typescript");
    write_file(
        &package.join("package.json"),
        &format!(
            r#"{{"name":"@repro/typescript","private":true,"devDependencies":{{{}}}}}"#,
            declared
                .iter()
                .map(|name| format!(r#""{name}":"1.0.0""#))
                .collect::<Vec<_>>()
                .join(",")
        ),
    );
    write_file(&package.join(file_name), source);

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.clone())
        .collect();
    unused.sort();
    unused
}

#[test]
fn a_shared_config_with_another_file_name_credits_the_package_it_extends() {
    assert_eq!(
        unused_with_config(
            "node.json",
            r#"{"extends":"@tsconfig/node22/tsconfig.json"}"#
        ),
        ["@acme/base-config"]
    );
}

#[test]
fn compiler_options_identify_a_shared_config() {
    assert_eq!(
        unused_with_config(
            "react.json",
            "{\n  // Shared by the apps.\n  \"extends\": [\"@acme/base-config\"],\n  \"compilerOptions\": { \"jsx\": \"react-jsx\" }\n}",
        ),
        ["@tsconfig/node22"]
    );
}

#[test]
fn the_extends_of_another_tool_credits_no_package() {
    let both = ["@acme/base-config", "@tsconfig/node22"];
    assert_eq!(
        unused_with_config("lint.json", r#"{"extends":"@acme/base-config"}"#),
        both
    );
    assert_eq!(
        unused_with_config(
            "lint.json",
            r#"{"extends":["@acme/base-config","@tsconfig/node22"],"rules":{}}"#,
        ),
        both
    );
}

/// Issue #8076: a shared config credits the packages that its compiler options
/// name, as a `tsconfig.*.json` does.
#[test]
fn compiler_options_of_a_shared_config_credit_their_packages() {
    let declared = [
        "@types/node",
        "vitest",
        "preact",
        "typescript-plugin-css-modules",
        "@acme/unread",
    ];
    let source = r#"{"compilerOptions":{"types":["node","vitest/globals"],"jsxImportSource":"preact","plugins":[{"name":"typescript-plugin-css-modules"},{"name":"./local.js"}]}}"#;
    for file_name in ["node.json", "tsconfig.node.json"] {
        assert_eq!(
            unused_of(&declared, file_name, source),
            ["@acme/unread"],
            "{file_name}"
        );
    }
}

/// Another tool can have `compilerOptions` too.
#[test]
fn compiler_options_of_another_tool_credit_no_package() {
    assert_eq!(
        unused_with_config(
            "build.json",
            r#"{"generator":"docs","compilerOptions":{"types":["@tsconfig/node22"]}}"#,
        ),
        ["@acme/base-config", "@tsconfig/node22"]
    );
}
