//! SWC plugin.
//!
//! Detects SWC projects and marks config files as always used. Parses `.swcrc`
//! and `swc.config.*` to credit `jsc.experimental.plugins` and `@swc/helpers`
//! when `jsc.externalHelpers` is enabled.

use super::config_modules::{config_dir, credit_module};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@swc/core", "@swc/cli"];

const CONFIG_PATTERNS: &[&str] = &[".swcrc", "swc.config.{js,cjs,mjs,ts}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@swc/core",
    "@swc/cli",
    "@swc/jest",
    "@swc/register",
    "swc-loader",
];

define_plugin! {
    struct SwcPlugin => "swc",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);

        for plugin in ast.array_tuple_heads(&["jsc", "experimental", "plugins"]) {
            credit_module(&mut result, dir, &plugin);
        }
        if has_external_helpers(ast) {
            result
                .referenced_dependencies
                .push("@swc/helpers".to_owned());
        }
        result
    },
}

/// Whether the SWC config (a single object or an array of config objects) sets
/// `jsc.externalHelpers: true`.
fn has_external_helpers(ast: &super::config_parser::ParsedConfigAst<'_, '_>) -> bool {
    if ast.boolean(&["jsc", "externalHelpers"]) == Some(true) {
        return true;
    }
    if ast.source.trim_start().starts_with('[')
        && let Ok(serde_json::Value::Array(items)) = serde_json::from_str(ast.source)
    {
        return items.iter().any(|item| {
            item.get("jsc")
                .and_then(|jsc| jsc.get("externalHelpers"))
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        });
    }
    false
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn swcrc_credits_experimental_plugins_and_external_helpers() {
        let result = SwcPlugin.resolve_fixture(
            Path::new("/project/.swcrc"),
            r#"{"jsc":{"externalHelpers":true,"experimental":{"plugins":[["@swc/plugin-emotion",{}]]}}}"#,
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@swc/plugin-emotion".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@swc/helpers".to_string())
        );
    }

    #[test]
    fn swcrc_without_external_helpers_does_not_credit_helpers() {
        let result = SwcPlugin.resolve_fixture(
            Path::new("/project/.swcrc"),
            r#"{"jsc":{"externalHelpers":false}}"#,
            Path::new("/project"),
        );
        assert!(result.referenced_dependencies.is_empty());
    }
}
