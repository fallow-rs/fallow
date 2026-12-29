//! Ava test runner plugin.
//!
//! Detects Ava projects and marks test files as entry points. Reads the `ava`
//! config for the test files in `files`, and for the modules in `require` and
//! `nodeArguments`.

use std::path::Path;

use super::config_modules::{credit_module, node_option_modules, tool_dir};
use super::config_parser::{self, ParsedConfigAst};
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["ava"];

const ENTRY_PATTERNS: &[&str] = &[
    "test/**/*.{ts,tsx,js,jsx}",
    "tests/**/*.{ts,tsx,js,jsx}",
    "**/*.test.{ts,tsx,js,jsx}",
    "**/*.spec.{ts,tsx,js,jsx}",
];

/// The default test locations of Ava, without the extension.
const DEFAULT_LOCATIONS: &[&str] = &[
    "test",
    "{src,source}/test",
    "**/test-*",
    "**/*.{test,spec}",
    "**/__tests__/**/*",
    "**/{test,tests}/**/*",
];

/// The files in the default locations that Ava does not run.
const DEFAULT_EXCLUSIONS: &[&str] = &[
    "**/_*",
    "**/__tests__/**/__{helper,helpers,fixture,fixtures}__/**",
    "**/{test,tests}/**/{helper,helpers,fixture,fixtures}/**",
];

/// The extensions that Ava runs without an `extensions` option. Ava 8 no
/// longer runs `cjs` files by default.
const DEFAULT_EXTENSIONS: &[&str] = &["js", "mjs", "cjs"];

/// The extensions that `@ava/typescript` adds without its own option.
const TYPESCRIPT_EXTENSIONS: &[&str] = &["ts", "cts", "mts"];

const CONFIG_PATTERNS: &[&str] = &["ava.config.{js,cjs,mjs}"];

const TOOLING_DEPENDENCIES: &[&str] = &["ava", "@ava/typescript"];

pub struct AvaPlugin;

impl Plugin for AvaPlugin {
    fn name(&self) -> &'static str {
        "ava"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn entry_pattern_rules(&self) -> Vec<PathRule> {
        default_rules(DEFAULT_EXTENSIONS, &[])
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("ava")
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);

        let dir = tool_dir(ast, root);
        let (excluded, included): (Vec<String>, Vec<String>) = ast
            .string_or_array(&["files"])
            .into_iter()
            .partition(|pattern| pattern.starts_with('!'));
        // An excluded folder leaves out each file below it.
        let excluded: Vec<String> = excluded
            .iter()
            .map(|pattern| pattern[1..].trim_start_matches("./").trim_end_matches('/'))
            .flat_map(|pattern| [pattern.to_owned(), format!("{pattern}/**/*")])
            .collect();
        let extensions = configured_extensions(ast);
        // Without a pattern in `files`, Ava uses its default locations. A
        // config below the root says nothing about the files of the root.
        let is_custom = !included.is_empty() || !excluded.is_empty() || extensions.is_some();
        let extensions = extensions.unwrap_or_else(|| to_strings(DEFAULT_EXTENSIONS));
        // A root config keeps the test files of a config in a nested package.
        result.accumulate_config_entry_patterns = true;
        if dir == root && is_custom {
            result.replace_entry_patterns = true;
            result.entry_patterns = if included.is_empty() {
                default_rules(&extensions, &excluded)
            } else {
                conventional_rules()
            };
        }
        let excluded: Vec<String> = excluded
            .iter()
            .map(|pattern| config_parser::pattern_from_root(dir, root, pattern))
            .collect();
        for pattern in included {
            // Ava runs only files with a known extension.
            result.entry_patterns.push(
                PathRule::from_extglob(&config_parser::pattern_from_root(dir, root, &pattern))
                    .with_excluded_extglobs(&excluded)
                    .with_excluded_globs(["**/_*"])
                    .with_required_glob(format!("**/*.{{{}}}", extensions.join(","))),
            );
        }

        for module in ast.shallow_strings("require") {
            // Ava first looks for a project file, also without a leading `./`.
            let file = dir.join(&module);
            if crate::discover::project_read::is_probed_file_if_cached(&file) {
                result.setup_files.push(file);
            } else {
                credit_module(&mut result, dir, &module);
            }
        }
        for module in node_option_modules(&ast.string_or_array(&["nodeArguments"])) {
            credit_module(&mut result, dir, module);
        }
        result
    }
}

/// The test files that Fallow enters for each project with Ava.
fn conventional_rules() -> Vec<PathRule> {
    ENTRY_PATTERNS
        .iter()
        .map(|pattern| PathRule::from_static(pattern))
        .collect()
}

/// [`conventional_rules`] and the default test locations of Ava for
/// `extensions`, without the paths that `excluded` matches.
fn default_rules(extensions: &[impl AsRef<str>], excluded: &[String]) -> Vec<PathRule> {
    let extensions: Vec<&str> = extensions.iter().map(AsRef::as_ref).collect();
    let extensions = extensions.join(",");
    let locations = DEFAULT_LOCATIONS.iter().map(|location| {
        PathRule::new(format!("{location}.{{{extensions}}}"))
            .with_excluded_globs(DEFAULT_EXCLUSIONS.iter().copied())
            .with_excluded_extglobs(excluded)
    });
    conventional_rules().into_iter().chain(locations).collect()
}

/// The extensions that the config sets, or `None` for a config that keeps the
/// default ones. `extensions` is a list, or a map from an extension to its
/// module type.
fn configured_extensions(ast: &ParsedConfigAst<'_, '_>) -> Option<Vec<String>> {
    let mut extensions = ast.object_keys(&["extensions"]);
    if extensions.is_empty() {
        extensions = ast.string_or_array(&["extensions"]);
    }
    let uses_typescript = !ast.object_keys(&["typescript"]).is_empty();
    if extensions.is_empty() && !uses_typescript {
        return None;
    }
    if extensions.is_empty() {
        extensions = to_strings(DEFAULT_EXTENSIONS);
    }
    if uses_typescript {
        let configured = ast.string_or_array(&["typescript", "extensions"]);
        extensions.extend(if configured.is_empty() {
            to_strings(TYPESCRIPT_EXTENSIONS)
        } else {
            configured
        });
    }
    Some(extensions)
}

fn to_strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}
