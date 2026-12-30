//! Rollup module bundler plugin.
//!
//! Detects Rollup projects and marks config files as always used.
//! Parses rollup config to extract imports and plugin references as dependencies.

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["rollup"];

/// A package with one rollup build per target names each config
/// `rollup.config.<target>.mjs`, such as `rollup.config.sdk-dts.mjs`.
const CONFIG_PATTERNS: &[&str] = &[
    "rollup.config.{js,ts,mjs,cjs}",
    "rollup.config.*.{js,ts,mjs,cjs}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["rollup"];

define_plugin! {
    struct RollupPlugin => "rollup",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    config_base: super::registry::ConfigBase::WorkingDirectory,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);

        // A rollup config can export an array with one config per output.
        let inputs = ast.array_or_object_string_or_array(&["input"]);
        result.extend_entry_patterns_and_dependencies(inputs, root);

        let external =
            ast.shallow_strings("external");
        for ext in &external {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(ext));
        }

        result
            .referenced_dependencies
            .extend(ast.rollup_plugin_option_dependencies());

        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn resolve_config_input_string() {
        let source = r#"export default { input: "./src/index.js" };"#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        assert_eq!(result.entry_patterns, vec!["src/index.js"]);
    }

    #[test]
    fn resolve_config_input_array() {
        let source = r#"
            export default {
                input: ["./src/index.js", "./src/cli.js"]
            };
        "#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        assert_eq!(result.entry_patterns, vec!["src/index.js", "src/cli.js"]);
    }

    #[test]
    fn resolve_config_input_object() {
        let source = r#"
            export default {
                input: {
                    main: "./src/main.js",
                    vendor: "./src/vendor.js"
                }
            };
        "#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        assert_eq!(result.entry_patterns, vec!["src/main.js", "src/vendor.js"]);
    }

    #[test]
    fn resolve_config_external() {
        let source = r#"
            export default {
                input: "./src/index.js",
                external: ["lodash", "react", "@scope/pkg"]
            };
        "#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"lodash".to_string()));
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"@scope/pkg".to_string()));
    }

    #[test]
    fn resolve_config_imports() {
        let source = r#"
            import resolve from '@rollup/plugin-node-resolve';
            import commonjs from '@rollup/plugin-commonjs';
            export default {
                input: "./src/index.js"
            };
        "#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@rollup/plugin-node-resolve".to_string()));
        assert!(deps.contains(&"@rollup/plugin-commonjs".to_string()));
    }

    #[test]
    fn resolve_config_no_input() {
        let source = r#"
            export default {
                output: { dir: "dist" }
            };
        "#;
        let plugin = RollupPlugin;
        let result =
            plugin.resolve_fixture(Path::new("rollup.config.js"), source, Path::new("/project"));
        assert!(result.entry_patterns.is_empty());
    }

    /// A package with one rollup build per target names each config
    /// `rollup.config.<target>.mjs` and runs it with `rollup -c`.
    #[test]
    fn named_rollup_config_variants_are_config_files() {
        let plugin = RollupPlugin;
        let matches = |patterns: &[&str], name: &str| {
            patterns.iter().any(|pattern| {
                globset::Glob::new(pattern).is_ok_and(|glob| glob.compile_matcher().is_match(name))
            })
        };
        for name in [
            "rollup.config.js",
            "rollup.config.sdk-dts.mjs",
            "rollup.config.browser.ts",
            "rollup.config.node.cjs",
        ] {
            assert!(matches(plugin.config_patterns(), name), "{name}");
            assert!(matches(plugin.always_used(), name), "{name}");
        }
        for name in ["rollup.configs.js", "rollup.config.node.json", "rollup.ts"] {
            assert!(!matches(plugin.config_patterns(), name), "{name}");
            assert!(!matches(plugin.always_used(), name), "{name}");
        }
    }

    #[test]
    fn resolve_config_reads_the_input_of_each_config_in_an_array() {
        let source = r#"
            export default [
                { input: "src/sdk/define/index.ts", output: { file: "dist/define.d.ts" } },
                { input: "src/sdk/billing/index.ts", output: { file: "dist/billing.d.ts" } }
            ];
        "#;
        let result = RollupPlugin.resolve_fixture(
            Path::new("rollup.config.sdk-dts.mjs"),
            source,
            Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        for expected in ["src/sdk/define/index.ts", "src/sdk/billing/index.ts"] {
            assert!(patterns.contains(&expected), "{expected}: got {patterns:?}");
        }
    }

    /// A bare `input` value is either a module request or a path that rollup
    /// resolves against the working directory, so it credits the package and
    /// keeps the entry pattern (issue #2753).
    #[test]
    fn a_bare_input_credits_the_package_and_keeps_the_entry_pattern() {
        let source = r#"export default { input: ["my-lib/client", "src/app", "./src/main.js"] };"#;
        let result = RollupPlugin.resolve_fixture(
            Path::new("rollup.config.js"),
            source,
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"my-lib".to_string()),
            "got {:?}",
            result.referenced_dependencies
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        for expected in ["my-lib/client", "src/app", "src/main.js"] {
            assert!(patterns.contains(&expected), "{expected}: got {patterns:?}");
        }
        assert!(
            patterns
                .iter()
                .any(|pattern| pattern.starts_with("src/app.{")),
            "an extensionless input resolves to the file, got {patterns:?}"
        );
    }

    #[test]
    fn resolve_config_babel_plugin_options() {
        let source = r"
            import babel from '@rollup/plugin-babel';
            import other from 'other-rollup-plugin';
            export default {
                input: 'src/index.js',
                plugins: [
                    babel({
                        presets: ['@babel/preset-react', ['@babel/env', { modules: false }]],
                        plugins: ['transform-runtime', ['@babel/plugin-proposal-decorators', { legacy: true }]],
                    }),
                    other({ presets: ['not-babel'] }),
                ],
            };
        ";
        let result = RollupPlugin.resolve_fixture(
            Path::new("rollup.config.mjs"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        for expected in [
            "@rollup/plugin-babel",
            "@babel/preset-react",
            "@babel/preset-env",
            "babel-plugin-transform-runtime",
            "@babel/plugin-proposal-decorators",
        ] {
            assert!(
                deps.contains(&expected.to_string()),
                "expected {expected}, got {deps:?}"
            );
        }
        assert!(
            !deps.contains(&"babel-preset-not-babel".to_string()),
            "unrelated plugin presets must not be credited, got {deps:?}"
        );

        let named_source = r"
            import { babel, getBabelOutputPlugin } from '@rollup/plugin-babel';
            export default [
                { input: 'src/a.js', plugins: [babel({ presets: ['@babel/typescript'] })] },
                { input: 'src/b.js', plugins: [getBabelOutputPlugin({ plugins: ['macros'] })] },
            ];
        ";
        let named_result = RollupPlugin.resolve_fixture(
            Path::new("rollup.config.mjs"),
            named_source,
            Path::new("/project"),
        );
        assert!(
            named_result
                .referenced_dependencies
                .contains(&"@babel/preset-typescript".to_string()),
            "got {:?}",
            named_result.referenced_dependencies
        );
        assert!(
            named_result
                .referenced_dependencies
                .contains(&"babel-plugin-macros".to_string()),
            "got {:?}",
            named_result.referenced_dependencies
        );
    }
}
