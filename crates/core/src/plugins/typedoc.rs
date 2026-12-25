//! `TypeDoc` plugin.
//!
//! Detects `TypeDoc` projects and marks config files as always used. Parses
//! `typedoc.{json,jsonc,js,cjs,mjs}`, `typedoc.config.{js,cjs,mjs,ts}`, the
//! same names under `.config/`, and `package.json` `typedocOptions` to credit
//! `plugin` modules and `entryPoints`.

use std::path::Path;

use super::config_modules::{config_dir, credit_module};
use super::config_parser;
use super::module_request::has_glob_syntax;
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["typedoc"];

const CONFIG_PATTERNS: &[&str] = &[
    "typedoc.{json,jsonc,js,cjs,mjs}",
    "typedoc.config.{js,cjs,mjs,ts}",
    ".config/typedoc.{json,jsonc,js,cjs,mjs}",
    ".config/typedoc.config.{js,cjs,mjs,ts}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["typedoc"];

define_plugin! {
    struct TypedocPlugin => "typedoc",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "typedocOptions",
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);

        for plugin in ast.string_or_array(&["plugin"]) {
            credit_module(&mut result, dir, &plugin);
        }

        for entry in ast.string_or_array(&["entryPoints"]) {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let pattern = config_parser::pattern_from_root(dir, root, trimmed);
            let rule_pattern = if has_glob_syntax(&pattern) || Path::new(&pattern).extension().is_some() {
                pattern
            } else {
                let dir_pat = pattern.trim_end_matches('/');
                if dir_pat.is_empty() {
                    "**/*".to_owned()
                } else {
                    format!("{dir_pat}/**/*")
                }
            };
            result
                .entry_patterns
                .push(PathRule::from_extglob(&rule_pattern));
        }

        result
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typedoc_json_credits_plugins_and_entry_points() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{"plugin":["typedoc-plugin-markdown","./docs/plugin.mjs"],"entryPoints":["src/api.ts","src/public"]}"#,
            Path::new("/project"),
        );
        assert_eq!(result.referenced_dependencies, ["typedoc-plugin-markdown"]);
        assert_eq!(result.setup_files, [Path::new("/project/docs/plugin.mjs")]);
        assert!(super::super::entry_rules_match(&result, "src/api.ts"));
        assert!(super::super::entry_rules_match(
            &result,
            "src/public/index.ts"
        ));
    }
}
