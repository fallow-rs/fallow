//! Jest options that name a module to load.
//!
//! Each value is a package or a local file. Jest replaces `<rootDir>` in the
//! value and resolves a relative path against the root directory.

use std::path::Path;

use super::super::config_parser::{self, collect_shallow_path_values, property_expr};
use super::super::module_request::{is_local_module_specifier, push_local_module};
use super::super::{PluginResult, canonical_test_environment, credit_environment_optional_peers};
use super::inline_project_root_dir;

#[path = "jest_transform_options.rs"]
mod transform_options;

const ROOT_DIR_TOKEN: &str = "<rootDir>";

/// A Jest option that names modules, and the values that Jest itself supplies.
struct ModuleOption {
    key: &'static str,
    builtins: &'static [&'static str],
}

const TEST_ENVIRONMENT: &str = "testEnvironment";

const MODULE_OPTIONS: &[ModuleOption] = &[
    option("transform", &[]),
    option("reporters", &["default", "verbose", "summary"]),
    option("watchPlugins", &[]),
    option("snapshotSerializers", &[]),
    option("snapshotResolver", &[]),
    // The bare built-in names resolve inside jest and name no package. Every
    // other value, including the full name `jest-environment-jsdom`, is a
    // package that the project declares.
    option(TEST_ENVIRONMENT, &["node", "jsdom"]),
    option("resolver", &[]),
    option("dependencyExtractor", &[]),
    option(
        "testRunner",
        &["jest-jasmine2", "jest-circus", "jest-circus/runner"],
    ),
    option("runner", &["jest-runner"]),
    option("testSequencer", &["@jest/test-sequencer"]),
    option("testResultsProcessor", &[]),
];

const fn option(key: &'static str, builtins: &'static [&'static str]) -> ModuleOption {
    ModuleOption { key, builtins }
}

/// Credit the modules of the top-level config. `cwd` is the directory where
/// Jest usually runs.
pub(super) fn credit_config_modules(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    cwd: &Path,
    root_dir: &Path,
    effective_roots: &[std::path::PathBuf],
    result: &mut PluginResult,
) {
    for option in MODULE_OPTIONS {
        let mut values = Vec::new();
        ast.visit_config_objects(|config, program| {
            if let Some(value) = property_expr(config, option.key) {
                values.extend(collect_shallow_path_values(value, program, ast.path));
            }
        });
        if values.is_empty() {
            values.extend(ast.string(&[option.key]));
        }
        for value in values {
            if value.starts_with(ROOT_DIR_TOKEN)
                || (is_local_module_specifier(&value) && !Path::new(&value).is_absolute())
            {
                for dir in effective_roots {
                    credit_module(option, &value, dir, result);
                }
            } else {
                credit_module(option, &value, root_dir, result);
            }
        }
    }
    ast.visit_config_objects(|config, program| {
        let site = transform_options::Site {
            program,
            config_path: ast.path,
            cwd,
            root_dirs: effective_roots,
        };
        transform_options::credit(config, &site, result);
    });
}

/// Credit the modules of each inline project. A `<rootDir>` path resolves
/// against the root directory of that project.
pub(super) fn credit_inline_project_modules(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    config_dir: &Path,
    cwd: &Path,
    result: &mut PluginResult,
) {
    ast.visit_config_array_objects(&["projects"], |project, program| {
        for object in project {
            let raw_root_dir = config_parser::property_string(object, "rootDir");
            let root_dir = inline_project_root_dir(raw_root_dir.as_ref(), config_dir);
            for option in MODULE_OPTIONS {
                let Some(value) = property_expr(object, option.key) else {
                    continue;
                };
                for value in collect_shallow_path_values(value, program, ast.path) {
                    credit_module(option, &value, &root_dir, result);
                }
            }
            let site = transform_options::Site {
                program,
                config_path: ast.path,
                cwd,
                root_dirs: &[root_dir],
            };
            transform_options::credit(object, &site, result);
        }
    });
}

fn credit_module(option: &ModuleOption, value: &str, root_dir: &Path, result: &mut PluginResult) {
    if let Some(relative) = value.strip_prefix(ROOT_DIR_TOKEN) {
        push_local_module(result, root_dir, relative.trim_start_matches(['/', '\\']));
        return;
    }
    if is_local_module_specifier(value) {
        push_local_module(result, root_dir, value);
        return;
    }
    if option.key == TEST_ENVIRONMENT {
        credit_environment_optional_peers(value, result);
    }
    if option.builtins.contains(&value) {
        return;
    }
    if option.key == TEST_ENVIRONMENT {
        // Jest also resolves the short name of a `jest-environment-` package.
        result.referenced_dependencies.push(format!(
            "jest-environment-{}",
            canonical_test_environment(value)
        ));
    }
    result
        .referenced_dependencies
        .push(crate::resolve::extract_package_name(value));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::JestPlugin;
    use super::*;
    use crate::plugins::Plugin;

    fn resolve(source: &str) -> (PathBuf, PluginResult) {
        let root = std::env::temp_dir().join("fallow-jest-modules");
        let result = JestPlugin.resolve_fixture(&root.join("jest.config.js"), source, &root);
        (root, result)
    }

    #[test]
    fn local_modules_are_used_files_and_packages_are_dependencies() {
        let (root, result) = resolve(
            r#"module.exports = {
                transform: {
                    "\\.svg$": "<rootDir>/jest/svg.js",
                    "\\.ts$": ["./jest/ts.js", { a: "option" }],
                    "\\.js$": "@swc/jest",
                },
                reporters: ["default", ["<rootDir>/jest/reporter.js", {}], "jest-junit"],
                snapshotSerializers: ["./jest/serializer.js", "enzyme-to-json/serializer"],
                resolver: "<rootDir>/jest/resolver.js",
                testSequencer: "./jest/sequencer.js",
                testEnvironment: "./jest/environment.js",
                runner: "<rootDir>/jest/runner.js",
                testResultsProcessor: "jest-sonar-reporter",
            };"#,
        );
        assert_eq!(
            result.setup_files,
            [
                "svg",
                "ts",
                "reporter",
                "serializer",
                "environment",
                "resolver",
                "runner",
                "sequencer"
            ]
            .map(|name| root.join("jest").join(format!("{name}.js")))
        );
        assert_eq!(
            result.referenced_dependencies,
            [
                "@swc/jest",
                "jest-junit",
                "enzyme-to-json",
                "jest-sonar-reporter"
            ]
        );
    }

    #[test]
    fn inline_project_modules_resolve_against_the_project_root_dir() {
        let (root, result) = resolve(
            r#"module.exports = { projects: [{
                rootDir: "<rootDir>/packages/a",
                transform: { "\\.ts$": "<rootDir>/transform.js" },
                testEnvironment: "./environment.js",
                runner: "jest-runner-eslint",
            }] };"#,
        );
        let project = root.join("packages").join("a");
        assert_eq!(
            result.setup_files,
            [project.join("transform.js"), project.join("environment.js")]
        );
        assert_eq!(result.referenced_dependencies, ["jest-runner-eslint"]);
    }

    #[test]
    fn path_expressions_resolve_to_local_setup_files() {
        let (root, result) = resolve(
            r#"const path = require("node:path");
            module.exports = {
                transform: { "\\.ts$": path.resolve(__dirname, "jest/ts.js") },
                snapshotSerializers: [path.join(__dirname, "jest/serializer.js")],
                resolver: path.resolve(__dirname, "jest/resolver.js"),
            };"#,
        );
        assert_eq!(
            result.setup_files,
            ["ts", "serializer", "resolver"]
                .map(|name| root.join("jest").join(format!("{name}.js")))
        );
        assert!(
            !result.referenced_dependencies.iter().any(|dependency| {
                dependency.contains("ts.js")
                    || dependency.contains("serializer.js")
                    || dependency.contains("resolver.js")
            }),
            "path expressions must not become dependencies: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn unanchored_path_calls_resolve_as_local_files_not_packages() {
        let (root, result) = resolve(
            r#"const path = require("node:path");
            module.exports = {
                snapshotSerializers: [
                    path.join(process.cwd(), "config/serializer.js"),
                    path.resolve("config/other-serializer.js"),
                ],
            };"#,
        );
        assert_eq!(
            result.setup_files,
            [
                root.join("config/serializer.js"),
                root.join("config/other-serializer.js"),
            ]
        );
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|dependency| dependency == "config"),
            "path calls must not credit 'config' as a package: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn require_resolve_anchors_relative_paths_at_config_dir_and_keeps_packages() {
        let root = std::env::temp_dir().join("fallow-jest-nested-require-resolve");
        let config_path = root.join("config/jest/jest.config.js");
        let result = JestPlugin.resolve_fixture(
            &config_path,
            r#"module.exports = {
                rootDir: "../..",
                transform: {
                    "\\.ts$": require.resolve("./transform.js"),
                    "\\.js$": require.resolve("some-pkg"),
                },
            };"#,
            &root,
        );
        assert_eq!(result.setup_files, [root.join("config/jest/transform.js")]);
        assert!(
            result
                .referenced_dependencies
                .contains(&"some-pkg".to_string()),
            "bare require.resolve must still credit package: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn nested_config_anchors_process_cwd_at_root_dir_and_dirname_at_config_dir() {
        let root = std::env::temp_dir().join("fallow-jest-nested-cwd");
        let config_path = root.join("config/check.cjs");
        let result = JestPlugin.resolve_fixture(
            &config_path,
            r#"const path = require("node:path");
            module.exports = {
                rootDir: "..",
                snapshotSerializers: [
                    path.join(process.cwd(), "cfg/serialize.cjs"),
                    path.join(__dirname, "local/serialize.cjs"),
                ],
            };"#,
            &root,
        );
        assert_eq!(
            result.setup_files,
            [
                root.join("cfg/serialize.cjs"),
                root.join("config/local/serialize.cjs"),
            ]
        );
    }

    #[test]
    fn snapshot_serializers_follow_script_root_dir_override() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"jest --rootDir live"}}"#,
        )
        .expect("write package.json");
        let config_path = root.join("jest.config.cjs");
        let config_source = r#"module.exports = {
                rootDir: "./other",
                snapshotSerializers: ["<rootDir>/serializer.js", "./relative-serializer.js"],
            };"#;
        std::fs::write(&config_path, config_source).expect("write jest.config.cjs");
        let result = JestPlugin.resolve_fixture(&config_path, config_source, root);
        assert_eq!(
            result.setup_files,
            [
                root.join("live/serializer.js"),
                root.join("live/relative-serializer.js"),
            ]
        );
    }
}
