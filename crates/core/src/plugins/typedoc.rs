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

        let config_excludes: Vec<String> = ast
            .string_or_array(&["exclude"])
            .iter()
            .filter_map(|pattern| normalize_entry_pattern(dir, root, pattern))
            .collect();
        let mut includes = Vec::new();
        let mut negated_excludes = Vec::new();

        for entry in ast.string_or_array(&["entryPoints"]) {
            let trimmed = entry.trim();
            if let Some(negated) = trimmed.strip_prefix('!') {
                if let Some(pattern) = normalize_entry_pattern(dir, root, negated) {
                    negated_excludes.push(pattern);
                }
            } else if let Some(pattern) = normalize_entry_pattern(dir, root, trimmed) {
                includes.push(pattern);
            }
        }

        let all_excludes: Vec<String> = negated_excludes
            .iter()
            .chain(&config_excludes)
            .cloned()
            .collect();

        for pattern in includes {
            let is_glob = has_glob_syntax(&pattern);
            let is_file = has_source_extension(&pattern);
            if is_glob {
                result
                    .entry_patterns
                    .push(PathRule::from_extglob(&pattern).with_excluded_extglobs(&all_excludes));
                if !is_file {
                    let trimmed = pattern.trim_end_matches('/');
                    let (dir_glob, dir_excludes) = match strategy {
                        EntryPointStrategy::Resolve => (
                            format!("{trimmed}/index.{{{INDEX_EXTENSIONS}}}"),
                            &negated_excludes,
                        ),
                        EntryPointStrategy::Expand => (format!("{trimmed}/**/*"), &all_excludes),
                        EntryPointStrategy::Skip => continue,
                    };
                    result.entry_patterns.push(
                        PathRule::from_extglob(&dir_glob).with_excluded_extglobs(dir_excludes),
                    );
                }
            } else if is_file {
                // Explicit literal files are not filtered by config `exclude`.
                result.entry_patterns.push(
                    PathRule::from_extglob(&pattern).with_excluded_extglobs(&negated_excludes),
                );
            } else {
                let dir_pat = pattern.trim_end_matches('/');
                match strategy {
                    EntryPointStrategy::Resolve => {
                        let index_pat = if dir_pat.is_empty() {
                            format!("index.{{{INDEX_EXTENSIONS}}}")
                        } else {
                            format!("{dir_pat}/index.{{{INDEX_EXTENSIONS}}}")
                        };
                        result.entry_patterns.push(
                            PathRule::from_extglob(&index_pat)
                                .with_excluded_extglobs(&negated_excludes),
                        );
                    }
                    EntryPointStrategy::Expand => {
                        let expand_pat = if dir_pat.is_empty() {
                            "**/*".to_owned()
                        } else {
                            format!("{dir_pat}/**/*")
                        };
                        result.entry_patterns.push(
                            PathRule::from_extglob(&expand_pat)
                                .with_excluded_extglobs(&all_excludes),
                        );
                    }
                    EntryPointStrategy::Skip => {}
                }
            }
        }

        result
    },
}

/// Resolve a `TypeDoc` `entryPoints` or `exclude` path relative to `dir`,
/// lexically normalizing `.` and `..` segments while preserving glob syntax.
/// Leading `**` globs stay unanchored relative to `root`.
/// Returns `None` if the normalized path escapes `root`.
fn normalize_entry_pattern(dir: &Path, root: &Path, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized == "**" || normalized.starts_with("**/") {
        return Some(normalized);
    }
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
    fn typedoc_exclude_does_not_remove_explicit_literal_entries() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{
                "entryPoints": ["src/api.ts", "src"],
                "exclude": ["src/**", "**/index.ts"]
            }"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(&result, "src/api.ts"));
        assert!(super::super::entry_rules_match(&result, "src/index.ts"));
        assert!(!super::super::entry_rules_match(&result, "src/dead.ts"));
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
    fn typedoc_dot_config_normalizes_parent_relative_and_unanchored_globs() {
        let result = TypedocPlugin.resolve_fixture(
            Path::new("/project/.config/typedoc.json"),
            r#"{
                "entryPointStrategy": "expand",
                "entryPoints": ["../src/index.ts", "../src/public", "**/entry.ts"],
                "exclude": ["**/*.test.ts"]
            }"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(&result, "src/index.ts"));
        assert!(super::super::entry_rules_match(
            &result,
            "src/public/helper.ts"
        ));
        assert!(super::super::entry_rules_match(&result, "lib/entry.ts"));
        assert!(!super::super::entry_rules_match(
            &result,
            "src/public/helper.test.ts"
        ));
    }

    #[test]
    fn typedoc_directory_globs_credit_index_under_resolve_and_files_under_expand() {
        let resolve = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{"entryPoints":["src/*"]}"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(&resolve, "src/a/index.ts"));
        assert!(!super::super::entry_rules_match(&resolve, "src/a/dead.ts"));

        let resolve_with_exclude = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{"entryPoints":["packages/*/src"],"exclude":["**/index.ts"]}"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(
            &resolve_with_exclude,
            "packages/p/src/index.ts"
        ));
        assert!(!super::super::entry_rules_match(
            &resolve_with_exclude,
            "packages/p/src/dead.ts"
        ));

        let expand = TypedocPlugin.resolve_fixture(
            Path::new("/project/typedoc.json"),
            r#"{"entryPointStrategy":"expand","entryPoints":["packages/*/src"]}"#,
            Path::new("/project"),
        );
        assert!(super::super::entry_rules_match(
            &expand,
            "packages/a/src/b.ts"
        ));
    }
}
