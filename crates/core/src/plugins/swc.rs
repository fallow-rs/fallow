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

        let (plugins, external_helpers) = extract_swc_options(ast);
        for plugin in plugins {
            credit_module(&mut result, dir, &plugin);
        }
        if external_helpers {
            result
                .referenced_dependencies
                .push("@swc/helpers".to_owned());
        }
        result
    },
}

/// Extract `jsc.experimental.plugins` tuple heads and `jsc.externalHelpers`
/// from either a single SWC config object or a JSONC array of config objects.
fn extract_swc_options(ast: &super::config_parser::ParsedConfigAst<'_, '_>) -> (Vec<String>, bool) {
    let mut plugins = ast.array_tuple_heads(&["jsc", "experimental", "plugins"]);
    let mut external_helpers = ast.boolean(&["jsc", "externalHelpers"]) == Some(true);

    let is_json_like = ast
        .path
        .extension()
        .is_none_or(|ext| ext == "json" || ext == "jsonc");
    if is_json_like
        && let Ok(parsed) = fallow_config::jsonc::parse_to_value::<serde_json::Value>(ast.source)
    {
        let items = match parsed {
            serde_json::Value::Array(items) => items,
            obj @ serde_json::Value::Object(_) => vec![obj],
            _ => Vec::new(),
        };
        for item in items {
            let Some(jsc) = item.get("jsc") else {
                continue;
            };
            if jsc
                .get("externalHelpers")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                external_helpers = true;
            }
            if let Some(entries) = jsc
                .get("experimental")
                .and_then(|exp| exp.get("plugins"))
                .and_then(serde_json::Value::as_array)
            {
                for entry in entries {
                    if let Some(name) = entry
                        .as_array()
                        .and_then(|tuple| tuple.first())
                        .and_then(serde_json::Value::as_str)
                        && !plugins.iter().any(|existing| existing == name)
                    {
                        plugins.push(name.to_owned());
                    }
                }
            }
        }
    }

    (plugins, external_helpers)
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

    #[test]
    fn swcrc_array_with_jsonc_comments_credits_plugins_and_external_helpers() {
        let source = r#"
            // Multi-config SWC file
            [
                /* TypeScript target */
                {
                    "test": ".*\\.ts$",
                    "jsc": {
                        "externalHelpers": true,
                        "experimental": {
                            "plugins": [["@swc/plugin-emotion", {}]]
                        }
                    }
                }
            ]
        "#;
        let result =
            SwcPlugin.resolve_fixture(Path::new("/project/.swcrc"), source, Path::new("/project"));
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
    fn swcrc_object_with_leading_jsonc_comment_credits_plugins_and_helpers() {
        let source = r#"
            // SWC config with leading comment
            {
                "jsc": {
                    "externalHelpers": true,
                    "experimental": {
                        "plugins": [["@swc/plugin-emotion", {}]]
                    }
                }
            }
        "#;
        let result =
            SwcPlugin.resolve_fixture(Path::new("/project/.swcrc"), source, Path::new("/project"));
        assert_eq!(
            result.referenced_dependencies,
            ["@swc/plugin-emotion", "@swc/helpers"]
        );
    }
}
