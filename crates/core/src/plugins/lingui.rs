//! Lingui plugin.
//!
//! The Lingui CLI, the Vite plugin and the macro load the Lingui config by
//! convention, so no module imports it. `@lingui/conf` searches the package
//! directory for `lingui.config.{js,cjs,ts,mjs}`, the `lingui` key of
//! `package.json`, and `.linguirc`, `.linguirc.json`, `.linguirc.ts` and
//! `.linguirc.js`. The plugin keeps these files used and credits the package
//! imports of a script config. It also credits the packages that
//! `runtimeConfigModule` names, because the macro imports them into the code
//! that it compiles.

use std::path::Path;

use oxc_ast::ast::Expression;

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &[
    "@lingui/cli",
    "@lingui/conf",
    "@lingui/vite-plugin",
    "@lingui/loader",
    "@lingui/macro",
    "@lingui/babel-plugin-lingui-macro",
    "@lingui/metro-transformer",
];

const CONFIG_PATTERNS: &[&str] = &[
    "lingui.config.{js,cjs,ts,mjs}",
    ".linguirc",
    ".linguirc.{json,ts,js}",
];

const ALWAYS_USED: &[&str] = &[
    "lingui.config.{js,cjs,ts,mjs}",
    ".linguirc",
    ".linguirc.{json,ts,js}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["@lingui/cli"];

const SCRIPT_CONFIG_BINARIES: &[&str] = &["lingui"];

define_plugin! {
    struct LinguiPlugin => "lingui",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "lingui",
    script_config_binaries: SCRIPT_CONFIG_BINARIES,
    resolve_config(config_path, source, _root) {
        let mut result = PluginResult::default();
        // `.linguirc` has no extension, but it holds JSON.
        let json_path;
        let parse_path = if config_path.extension().is_none() {
            json_path = config_path.with_extension("json");
            json_path.as_path()
        } else {
            config_path
        };
        crate::plugins::add_import_referenced_dependencies(&mut result, source, parse_path);
        result
            .referenced_dependencies
            .extend(runtime_config_module_packages(source, parse_path));
        result
    },
}

/// The packages that `runtimeConfigModule` names. The value is a
/// `[module, export]` tuple, or an object that maps `i18n`, `Trans` and
/// `useLingui` to such tuples.
fn runtime_config_module_packages(source: &str, path: &Path) -> Vec<String> {
    config_parser::extract_from_source(source, path, |program| {
        let config = config_parser::find_config_object(program)?;
        let value = &config_parser::find_property(config, "runtimeConfigModule")?.value;
        let mut modules = Vec::new();
        match value {
            Expression::ObjectExpression(map) => {
                for prop in &map.properties {
                    if let Some(prop) = prop.as_property() {
                        modules.extend(tuple_module(&prop.value));
                    }
                }
            }
            tuple => modules.extend(tuple_module(tuple)),
        }
        Some(
            modules
                .iter()
                .filter_map(|module| config_parser::config_string_package_name(module))
                .collect(),
        )
    })
    .unwrap_or_default()
}

/// The module of a `[module, export]` tuple.
fn tuple_module(expr: &Expression<'_>) -> Option<String> {
    let first = config_parser::array_expression(expr)?.elements.first()?;
    config_parser::expression_to_string(first.as_expression()?)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn credited(file: &str, source: &str) -> Vec<String> {
        LinguiPlugin
            .resolve_config(Path::new(file), source, Path::new("/p"))
            .referenced_dependencies
    }

    #[test]
    fn runtime_config_module_tuple_in_a_script_config() {
        let source = r#"
            import { defineConfig } from "@lingui/cli";
            export default defineConfig({
                locales: ["en"],
                runtimeConfigModule: ["@app/i18n-runtime/setup", "i18n"],
            });
        "#;
        let deps = credited("lingui.config.ts", source);
        assert!(deps.contains(&"@app/i18n-runtime".to_string()), "{deps:?}");
        assert!(!deps.contains(&"i18n".to_string()), "{deps:?}");
    }

    #[test]
    fn runtime_config_module_map_in_an_extensionless_linguirc() {
        let source = r#"{
            "locales": ["en"],
            "runtimeConfigModule": {
                "i18n": ["i18n-runtime", "i18n"],
                "Trans": ["./src/trans", "Trans"]
            }
        }"#;
        let deps = credited(".linguirc", source);
        assert_eq!(deps, ["i18n-runtime"]);
    }

    #[test]
    fn runtime_config_module_in_the_package_json_key() {
        let source = r#"{"runtimeConfigModule":{"useLingui":["react-i18n-hooks","useLingui"]}}"#;
        let deps = credited("lingui.config.json", source);
        assert_eq!(deps, ["react-i18n-hooks"]);
    }
}
