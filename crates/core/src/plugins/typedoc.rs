//! `TypeDoc` plugin.
//!
//! Detects `TypeDoc` projects and marks config files as always used. Parses
//! `typedoc.{json,jsonc,js,cjs,mjs}`, `typedoc.config.{js,cjs,mjs,ts}`, the
//! same names under `.config/`, and `package.json` `typedocOptions` to credit
//! `plugin` modules and `entryPoints`.

use std::path::Path;

use super::config_modules::{config_dir, credit_module};
use super::config_parser;
use super::module_request::{has_glob_syntax, has_source_extension};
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

/// Index file extensions that `TypeDoc` resolves for a directory entry point
/// under the default `resolve` strategy.
const INDEX_EXTENSIONS: &str = "ts,cts,mts,tsx,js,cjs,mjs,jsx";

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryPointStrategy {
    Resolve,
    Expand,
    Skip,
}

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

        let strategy = match ast
            .string(&["entryPointStrategy"])
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("resolve") => EntryPointStrategy::Resolve,
            Some("expand") => EntryPointStrategy::Expand,
            Some(_) => EntryPointStrategy::Skip,
        };
        if strategy == EntryPointStrategy::Skip {
            return result;
        }

        let mut includes = Vec::new();
        let mut excludes: Vec<String> = ast
            .string_or_array(&["exclude"])
            .iter()
            .filter_map(|pattern| normalize_entry_pattern(dir, root, pattern))
            .collect();

        for entry in ast.string_or_array(&["entryPoints"]) {
            let trimmed = entry.trim();
            if let Some(negated) = trimmed.strip_prefix('!') {
                if let Some(pattern) = normalize_entry_pattern(dir, root, negated) {
                    excludes.push(pattern);
                }
            } else if let Some(pattern) = normalize_entry_pattern(dir, root, trimmed) {
                includes.push(pattern);
            }
        }

        for pattern in includes {
            let rule_pattern = if has_glob_syntax(&pattern) || has_source_extension(&pattern) {
                pattern
            } else {
                let dir_pat = pattern.trim_end_matches('/');
                match strategy {
                    EntryPointStrategy::Resolve => {
                        if dir_pat.is_empty() {
                            format!("index.{{{INDEX_EXTENSIONS}}}")
                        } else {
                            format!("{dir_pat}/index.{{{INDEX_EXTENSIONS}}}")
                        }
                    }
                    EntryPointStrategy::Expand => {
                        if dir_pat.is_empty() {
                            "**/*".to_owned()
                        } else {
                            format!("{dir_pat}/**/*")
                        }
                    }
                    EntryPointStrategy::Skip => continue,
                }
            };
            result
                .entry_patterns
                .push(PathRule::from_extglob(&rule_pattern).with_excluded_extglobs(&excludes));
        }

        result
    },
}

/// Resolve a `TypeDoc` `entryPoints` or `exclude` path relative to `dir`,
/// lexically normalizing `.` and `..` segments while preserving glob syntax.
/// Returns `None` if the normalized path escapes `root`.
fn normalize_entry_pattern(dir: &Path, root: &Path, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let joined = if Path::new(&normalized).is_absolute() {
        config_parser::path_from_config_string(&normalized)
    } else {
        dir.join(config_parser::path_from_config_string(&normalized))
    };
    let lexical = config_parser::lexical_normalize(&joined);
    let relative = lexical.strip_prefix(root).ok()?;
    Some(config_parser::path_to_config_string(relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typedoc_json_credits_plugins_and_entry_points() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{"plugin":["typedoc-plugin-markdown","./docs/plugin.mjs"],"entryPoints":["src/api.ts","src/public","src/v1.0"]}"#,
            Path::new("/project"),
        );
        assert_eq!(result.referenced_dependencies, ["typedoc-plugin-markdown"]);
        assert_eq!(result.setup_files, [Path::new("/project/docs/plugin.mjs")]);
        assert!(super::super::entry_rules_match(&result, "src/api.ts"));
        assert!(super::super::entry_rules_match(
            &result,
            "src/public/index.ts"
        ));
        assert!(super::super::entry_rules_match(
            &result,
            "src/v1.0/index.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/public/dead.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/v1.0/dead.ts"
        ));
    }

    #[test]
    fn typedoc_expand_strategy_respects_exclude_and_negated_entries() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{
                "entryPointStrategy": "expand",
                "entryPoints": ["src/public", "!src/public/negated.ts"],
                "exclude": ["src/public/ignored.ts"]
            }"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(
            &result,
            "src/public/helper.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/public/ignored.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/public/negated.ts"
        ));
    }

    #[test]
    fn typedoc_packages_and_merge_strategies_emit_no_entry_patterns() {
        for strategy in ["packages", "merge"] {
            let result = TypedocPlugin.resolve_fixture(
                Path::new("/project/typedoc.json"),
                &format!(r#"{{"entryPointStrategy":"{strategy}","entryPoints":["packages/*"]}}"#),
                Path::new("/project"),
            );
            assert!(result.entry_patterns.is_empty(), "{strategy}");
        }
    }

    #[test]
    fn typedoc_dot_config_normalizes_parent_relative_entry_points() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/.config/typedoc.json"),
            r#"{"entryPoints":["../src/index.ts","../src/public"]}"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(&result, "src/index.ts"));
        assert!(super::super::entry_rules_match(
            &result,
            "src/public/index.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/public/dead.ts"
        ));
    }
}
