//! Babel transpiler plugin.
//!
//! Detects Babel projects and marks config files as always used.
//! Parses babel config to extract presets, plugins, and imports as referenced dependencies.
//! Supports Babel short name resolution for presets/plugins and JSON config files.

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@babel/core"];

const CONFIG_PATTERNS: &[&str] = &[
    "babel.config.{json,js,cjs,mjs,ts,cts,mts}",
    ".babelrc",
    ".babelrc.{json,js,cjs,mjs,cts}",
];

const ALWAYS_USED: &[&str] = &[
    "babel.config.{json,js,cjs,mjs,ts,cts,mts}",
    ".babelrc",
    ".babelrc.{json,js,cjs,mjs,cts}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["@babel/core", "@babel/cli", "@babel/runtime"];

define_plugin! {
    struct BabelPlugin => "babel",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "babel",
    resolve_config(ast, _root) {
        ast.query(|ast| {
            let mut result = PluginResult::default();

            let imports = ast.imports();
            for imp in &imports {
                let dep = crate::resolve::extract_package_name(imp);
                result.referenced_dependencies.push(dep);
            }

            result
                .referenced_dependencies
                .extend(ast.babel_options_packages());

            if let Some(extends) = ast.string(&["extends"]) {
                let dep = crate::resolve::extract_package_name(&extends);
                result.referenced_dependencies.push(dep);
            }

            result
        })
        .unwrap_or_default()
    }
}

pub(super) use fallow_extract::{resolve_babel_plugin_name, resolve_babel_preset_name};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_presets_and_plugins() {
        let source = r#"
            module.exports = {
                presets: ["@babel/env", ["@babel/react", { runtime: "automatic" }]],
                plugins: ["@babel/transform-runtime"]
            };
        "#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("babel.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@babel/preset-env".to_string()));
        assert!(deps.contains(&"@babel/preset-react".to_string()));
        assert!(deps.contains(&"@babel/plugin-transform-runtime".to_string()));
    }

    #[test]
    fn resolve_config_json_babelrc() {
        let source = r#"{"presets": ["@babel/env"], "plugins": ["@babel/transform-runtime"]}"#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new(".babelrc"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@babel/preset-env".to_string()));
        assert!(deps.contains(&"@babel/plugin-transform-runtime".to_string()));
    }

    #[test]
    fn resolve_config_extends() {
        let source = r#"module.exports = { extends: "./base.config.js" };"#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("babel.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(!result.referenced_dependencies.is_empty());
    }

    fn packages(source: &str) -> Vec<String> {
        let mut packages = BabelPlugin
            .resolve_fixture(
                std::path::Path::new("babel.config.js"),
                source,
                std::path::Path::new("/project"),
            )
            .referenced_dependencies;
        packages.sort_unstable();
        packages.dedup();
        packages
    }

    #[test]
    fn reads_entries_from_constants_and_functions() {
        let source = r#"
            const defines = require("./defines.cjs");
            const shared = ["macros", "dev-expression"];
            function replacement(env) {
                return ["transform-replace-expressions", { replace: defines[env] }];
            }
            const makePresets = () => [["@babel/typescript", {}], reactPreset()];
            function reactPreset() {
                const preset = ["@babel/react", { runtime: "automatic" }];
                return preset;
            }
            module.exports = {
                env: {
                    test: { presets: makePresets(), plugins: [...shared, replacement("test")] },
                },
            };
        "#;
        assert_eq!(
            packages(source),
            [
                "@babel/preset-react",
                "@babel/preset-typescript",
                "babel-plugin-dev-expression",
                "babel-plugin-macros",
                "babel-plugin-transform-replace-expressions",
            ]
        );
    }

    #[test]
    fn reads_entries_that_conditions_add() {
        let source = r#"
            function makePlugins(env) {
                if (env === "test") {
                    return ["from-test"];
                }
                const plugins = ["from-other"];
                if (env === "production") {
                    plugins.push("from-push");
                }
                return plugins;
            }
            module.exports = function (api) {
                const presets = ["base"];
                if (api.env("test")) {
                    presets.push("added");
                }
                return {
                    presets,
                    plugins: [
                        ...makePlugins(api.env()),
                        ...(process.env.CI && ["ci"]),
                        ...["filtered", process.env.X && "optional"].filter(Boolean),
                    ],
                };
            };
        "#;
        assert_eq!(
            packages(source),
            [
                "babel-plugin-ci",
                "babel-plugin-filtered",
                "babel-plugin-from-other",
                "babel-plugin-from-push",
                "babel-plugin-from-test",
                "babel-plugin-optional",
                "babel-preset-added",
                "babel-preset-base",
            ]
        );
    }

    #[test]
    fn each_return_of_a_function_gives_its_own_entry() {
        let source = r#"
            function pick(env) {
                if (env) return pair();
                return ["second", {}];
            }
            function pair() { return ["first", {}]; }
            function nested() {
                const picked = pick(process.env.X);
                if (process.env.Y) return picked;
                return ["third", {}];
            }
            function name() {
                switch (process.env.X) {
                    case "a": return "name-a";
                    default: return "name-b";
                }
                return "after-switch";
            }
            function last() {
                try { return ["replaced"]; } finally { return ["final"]; }
            }
            const tuple = [{}];
            tuple.unshift("named");
            module.exports = {
                plugins: [nested(), name(), tuple, ...last()],
            };
        "#;
        assert_eq!(
            packages(source),
            [
                "babel-plugin-final",
                "babel-plugin-first",
                "babel-plugin-name-a",
                "babel-plugin-name-b",
                "babel-plugin-named",
                "babel-plugin-second",
                "babel-plugin-third",
            ]
        );
    }

    #[test]
    fn an_unused_list_leaves_the_budget_for_the_config() {
        let source = r#"
            const list = [["used", { a: 1, b: 2, c: 3 }]];
            const unused = [...list, ...list, ...list, ...list, ...list, ...list, ...list];
            module.exports = { plugins: list };
        "#;
        assert_eq!(packages(source), ["babel-plugin-used"]);
    }

    #[test]
    fn a_list_that_the_config_does_not_use_gives_no_entries() {
        let source = r#"
            const unusedList = ["unused-constant"];
            function unusedFunction() { return ["unused-function"]; }
            let replaced = () => ["replaced"];
            replaced = () => [];
            const loop = [...loop, ...again()];
            function again() { return again(); }
            function early(env) {
                const list = ["branch"];
                if (env) { return list; } else { throw new Error(env); }
                list.push("after-end");
                return ["after-return"];
            }
            const removed = ["kept"];
            removed.push("removed");
            const getRemoved = () => removed;
            const alias = getRemoved();
            alias.pop();
            module.exports = {
                plugins: ["used", ...replaced(), ...loop, ...again(), ...early(1), ...removed, unknown()],
            };
        "#;
        assert_eq!(
            packages(source),
            ["babel-plugin-branch", "babel-plugin-used"]
        );
    }
}
