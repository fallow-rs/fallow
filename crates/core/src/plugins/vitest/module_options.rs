//! Vitest options that name a module to load, such as `test.runner`.
//!
//! Vitest loads each value as a package or, relative to its root, as a file.

use std::path::Path;

use super::super::config_parser::{
    ParsedConfigAst, collect_shallow_path_values, get_nested_expression,
};
use super::super::module_request::{
    has_source_extension, is_local_module_specifier, push_local_module, resolve_local_module,
};
use super::{PluginResult, inline_project_root};

/// A `test` option that names modules.
struct ModuleOption {
    path: &'static [&'static str],
    /// The values that are not packages. `None` when another reader credits
    /// the packages of the option.
    builtins: Option<&'static [&'static str]>,
}

const MODULE_OPTIONS: &[ModuleOption] = &[
    ModuleOption {
        path: &["test", "environment"],
        builtins: None,
    },
    ModuleOption {
        path: &["test", "runner"],
        builtins: Some(&[]),
    },
    ModuleOption {
        path: &["test", "snapshotSerializers"],
        builtins: Some(&[]),
    },
    ModuleOption {
        path: &["test", "snapshotEnvironment"],
        builtins: Some(&[]),
    },
    ModuleOption {
        path: &["test", "diff"],
        builtins: Some(&[]),
    },
    ModuleOption {
        path: &["test", "pool"],
        builtins: Some(&[
            "threads",
            "forks",
            "vmThreads",
            "vmForks",
            "browser",
            "typescript",
        ]),
    },
    ModuleOption {
        path: &["test", "coverage", "customProviderModule"],
        builtins: Some(&[]),
    },
    ModuleOption {
        path: &["test", "benchmark", "reporters"],
        builtins: Some(&["default", "verbose"]),
    },
];

/// Credit the modules of the config and of its inline projects.
pub(super) fn credit_module_options(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    vitest_root: &Path,
) {
    for option in MODULE_OPTIONS {
        if !option.path.iter().all(|key| ast.source.contains(key)) {
            continue;
        }
        ast.visit_config_objects(|config, program| {
            if let Some(value) = get_nested_expression(config, option.path) {
                let ctx = CreditContext {
                    program,
                    config_path: ast.path,
                    root,
                    vitest_root,
                };
                credit_values(result, option, value, &ctx);
            }
        });
        if ast.source.contains("projects") {
            ast.visit_config_array_objects(&["test", "projects"], |project, program| {
                let project_root = inline_project_root(project, vitest_root);
                let ctx = CreditContext {
                    program,
                    config_path: ast.path,
                    root,
                    vitest_root: &project_root,
                };
                for object in project {
                    if let Some(value) = get_nested_expression(object, option.path) {
                        credit_values(result, option, value, &ctx);
                    }
                }
            });
        }
    }
}

struct CreditContext<'a> {
    program: &'a oxc_ast::ast::Program<'a>,
    config_path: &'a Path,
    root: &'a Path,
    vitest_root: &'a Path,
}

fn credit_values(
    result: &mut PluginResult,
    option: &ModuleOption,
    value: &oxc_ast::ast::Expression<'_>,
    ctx: &CreditContext<'_>,
) {
    // An object, such as inline `diff` options, names no module.
    if matches!(
        value.get_inner_expression(),
        oxc_ast::ast::Expression::ObjectExpression(_)
    ) {
        return;
    }
    for module in collect_shallow_path_values(value, ctx.program, ctx.config_path) {
        if option
            .builtins
            .is_some_and(|names| names.contains(&module.as_str()))
        {
            continue;
        }
        let path = resolve_local_module(ctx.vitest_root, &module);
        if is_local_module_specifier(&module)
            || (has_source_extension(&module)
                && crate::discover::project_read::is_probed_file_if_cached(&path))
        {
            if path.starts_with(ctx.root) {
                push_local_module(result, ctx.vitest_root, &module);
            }
        } else if option.builtins.is_some() {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&module));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;

    #[test]
    fn local_modules_are_used_files_and_packages_are_dependencies() {
        let root = Path::new("/project");
        let result = super::super::VitestPlugin.resolve_fixture(
            &root.join("vitest.config.ts"),
            r#"
            export default {
                test: {
                    environment: "./test/environment.ts",
                    runner: "./test/runner.ts",
                    snapshotSerializers: ["./test/serializer.ts", "jest-serializer-path"],
                    snapshotEnvironment: "./test/snapshot-environment.ts",
                    diff: "./test/diff.ts",
                    pool: "./test/pool.ts",
                    coverage: { provider: "custom", customProviderModule: "./test/coverage.ts" },
                    benchmark: { reporters: ["default", "./test/bench-reporter.ts"] },
                    projects: [{ test: { root: "./apps/a", pool: "forks", runner: "./runner.ts" } }],
                },
            };
            "#,
            root,
        );
        assert_eq!(
            result.setup_files,
            [
                "test/environment.ts",
                "test/runner.ts",
                "apps/a/runner.ts",
                "test/serializer.ts",
                "test/snapshot-environment.ts",
                "test/diff.ts",
                "test/pool.ts",
                "test/coverage.ts",
                "test/bench-reporter.ts",
            ]
            .map(|file| root.join(file))
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"jest-serializer-path".to_string())
        );
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|dependency| dependency.contains("./") || dependency == "forks")
        );
    }

    #[test]
    fn path_expressions_resolve_to_local_setup_files() {
        let root = std::env::temp_dir().join("fallow-vitest-module-options");
        let result = super::super::VitestPlugin.resolve_fixture(
            &root.join("vitest.config.mts"),
            r#"
            import path from "node:path";
            import { fileURLToPath } from "node:url";

            const __dirname = fileURLToPath(new URL(".", import.meta.url));

            export default {
                test: {
                    snapshotSerializers: [path.resolve(__dirname, "src/test-utils/custom-serializer.ts")],
                    environment: fileURLToPath(new URL("./test/env.ts", import.meta.url)),
                    benchmark: {
                        reporters: [[path.join(__dirname, "test/bench-reporter.ts"), { outputFile: "out.json" }]],
                    },
                },
            };
            "#,
            &root,
        );
        assert_eq!(
            result.setup_files,
            [
                root.join("test/env.ts"),
                root.join("src/test-utils/custom-serializer.ts"),
                root.join("test/bench-reporter.ts"),
            ]
        );
        assert!(
            !result.referenced_dependencies.iter().any(|dependency| {
                dependency.contains("custom-serializer")
                    || dependency.contains("env.ts")
                    || dependency.contains("bench-reporter")
            }),
            "path expressions must not become dependencies: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn unanchored_extensionless_path_resolve_credits_local_file_not_package() {
        let root = std::env::temp_dir().join("fallow-vitest-unanchored-resolve");
        let result = super::super::VitestPlugin.resolve_fixture(
            &root.join("vitest.config.ts"),
            r#"
            import path from "node:path";

            export default {
                test: {
                    snapshotSerializers: [path.resolve("test/serializer")],
                },
            };
            "#,
            &root,
        );
        assert_eq!(result.setup_files, [root.join("test/serializer")]);
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|dependency| dependency == "test"),
            "path.resolve must not credit 'test' as a package: {:?}",
            result.referenced_dependencies
        );
    }
}
