//! Expo Router framework plugin.
//!
//! Detects Expo Router projects, discovers the configured route root from app
//! config, and marks route files plus special-file exports as framework-used.

use std::path::Path;

use super::registry::path_in_package;
use super::{PathRule, Plugin, PluginResult, UsedExportRule, config_parser};

const ROUTE_FILE_EXPORTS: &[&str] = &[
    "default",
    "ErrorBoundary",
    "SuspenseFallback",
    "loader",
    "generateStaticParams",
    "generateMetadata",
    "getNavOptions",
    "unstable_settings",
];
const API_ROUTE_EXPORTS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const NATIVE_INTENT_EXPORTS: &[&str] = &["redirectSystemPath", "legacy_subscribe"];
const MIDDLEWARE_EXPORTS: &[&str] = &["default", "unstable_settings"];
const DEFAULT_EXPORTS: &[&str] = &["default"];

define_plugin!(
    struct ExpoRouterPlugin => "expo-router",
    enablers: &["expo-router"],
    config_patterns: &["app.json", "app.config.{ts,js,mjs,cjs}"],
    always_used: &[
        "app.json",
        "app.config.{ts,js,mjs,cjs}",
        "metro.config.{ts,js,mjs,cjs}",
        "babel.config.{ts,js,mjs,cjs}",
        "expo-env.d.ts",
        super::expo::FINGERPRINT_CONFIG,
    ],
    tooling_dependencies: &[
        "expo",
        "expo-router",
        "expo-linking",
        "expo-server",
        "@expo/metro-runtime",
    ],
    resolve_config(ast, root) {
        resolve_app_config(ast, root)
    },
    resolve_config_in_project(ast, root, project_root) {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = resolve_app_config(ast, root);
        super::expo_packages::add_installed_package_credits(
            &mut result,
            source,
            config_path,
            project_root,
        );
        result
    },
);

/// The dependencies, config plugins and route files of an app config.
fn resolve_app_config(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
    let mut result = PluginResult::default();

    for import in ast.imports() {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&import));
    }

    super::expo::add_config_plugins(&mut result, ast, root);
    super::expo::add_system_ui_requirement(&mut result, ast);

    let route_root =
        extract_route_root(ast, root).unwrap_or_else(|| default_route_root(ast.path, root));
    add_route_root_patterns(&mut result, &route_root);

    result
}

fn extract_route_root(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> Option<String> {
    let config_path = ast.path;
    let raw = ast
        .plugin_option_string(&["plugins"], "expo-router", "root")
        .or_else(|| ast.plugin_option_string(&["expo", "plugins"], "expo-router", "root"))?;

    config_parser::normalize_config_path(raw.trim(), config_path, root)
}

/// The route directory of the app that owns `config_path`, relative to `root`.
fn default_route_root(config_path: &Path, root: &Path) -> String {
    let source_dir = path_in_package("src/app", config_path, root);
    if crate::discover::project_read::is_probed_dir(&root.join(&source_dir)) {
        source_dir
    } else {
        path_in_package("app", config_path, root)
    }
}

fn add_route_root_patterns(result: &mut PluginResult, route_root: &str) {
    let route_pattern = format!("{route_root}/**/*.{{ts,tsx,js,jsx}}");
    let special_patterns = special_route_patterns(route_root);

    result
        .entry_patterns
        .push(PathRule::new(route_pattern.clone()));
    result.used_exports.push(
        UsedExportRule::new(route_pattern, ROUTE_FILE_EXPORTS.iter().copied())
            .with_excluded_globs(special_patterns.iter().map(|(pattern, _)| pattern.clone())),
    );

    for (pattern, exports) in special_patterns {
        result
            .used_exports
            .push(UsedExportRule::new(pattern, exports.iter().copied()));
    }
}

fn special_route_patterns(route_root: &str) -> Vec<(String, &'static [&'static str])> {
    vec![
        (
            format!("{route_root}/**/*+api.{{ts,tsx,js,jsx}}"),
            API_ROUTE_EXPORTS,
        ),
        (
            format!("{route_root}/**/+native-intent.{{ts,tsx,js,jsx}}"),
            NATIVE_INTENT_EXPORTS,
        ),
        (
            format!("{route_root}/**/+middleware.{{ts,tsx,js,jsx}}"),
            MIDDLEWARE_EXPORTS,
        ),
        (
            format!("{route_root}/**/+html.{{ts,tsx,js,jsx}}"),
            DEFAULT_EXPORTS,
        ),
        (
            format!("{route_root}/**/+not-found.{{ts,tsx,js,jsx}}"),
            DEFAULT_EXPORTS,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    fn has_entry_pattern(result: &PluginResult, pattern: &str) -> bool {
        result
            .entry_patterns
            .iter()
            .any(|entry_pattern| entry_pattern.pattern == pattern)
    }

    #[test]
    fn resolve_config_uses_custom_route_root() {
        let plugin = ExpoRouterPlugin;
        let source = r#"{
            "plugins": [
                ["expo-router", { "root": "src/app" }]
            ]
        }"#;

        let result = plugin.resolve_fixture(
            Path::new("/project/app.json"),
            source,
            Path::new("/project"),
        );

        assert!(
            has_entry_pattern(&result, "src/app/**/*.{ts,tsx,js,jsx}"),
            "entry patterns: {:?}",
            result.entry_patterns
        );
        assert!(result.used_exports.iter().any(|rule| {
            rule.path.pattern == "src/app/**/*.{ts,tsx,js,jsx}"
                && rule.exports.iter().any(|export| export == "loader")
        }));
    }

    #[test]
    fn resolve_config_prefers_src_app_even_when_root_app_exists() {
        let temp = tempdir().unwrap();
        fs::create_dir_all(temp.path().join("src/app")).unwrap();
        fs::create_dir_all(temp.path().join("app")).unwrap();

        let plugin = ExpoRouterPlugin;
        let result = plugin.resolve_fixture(
            temp.path().join("app.json").as_path(),
            r#"{"expo":{"name":"demo"}}"#,
            temp.path(),
        );

        assert!(
            has_entry_pattern(&result, "src/app/**/*.{ts,tsx,js,jsx}"),
            "entry patterns: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn route_rules_exclude_special_files_from_generic_exports() {
        let mut result = PluginResult::default();
        add_route_root_patterns(&mut result, "src/app");

        let generic_rule = result
            .used_exports
            .iter()
            .find(|rule| rule.path.pattern == "src/app/**/*.{ts,tsx,js,jsx}")
            .expect("missing generic route rule");

        assert!(
            generic_rule
                .path
                .exclude_globs
                .iter()
                .any(|pattern| pattern == "src/app/**/*+api.{ts,tsx,js,jsx}")
        );
    }
}
