//! Capacitor plugin.
//!
//! Detects Capacitor cross-platform mobile projects and marks config files as
//! always used. `cap sync` adds the platform packages and the native plugins to
//! the native projects, so an app can use them with no import. The plugin
//! credits the platform packages, the packages in `includePlugins`, and each
//! declared package that has options under `plugins`.

use std::path::Path;

use super::config_modules::{package_dir, reachable_dependencies};
use super::config_parser::{self, ParsedConfigAst};
use super::installed_packages::{installed_package_dir, read_json};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@capacitor/core", "@capacitor/cli"];

const CONFIG_PATTERNS: &[&str] = &["capacitor.config.{ts,js,json}"];

/// Only a config file at the package root gets the `default` export credit.
const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[("capacitor.config.{ts,js}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@capacitor/core",
    "@capacitor/cli",
    "@capacitor/android",
    "@capacitor/ios",
];

define_plugin! {
    struct CapacitorPlugin => "capacitor",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    config_default_export_opt_out: CONFIG_PATTERNS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let mut has_platform_without_list = false;
        for platform in PLATFORMS {
            if let Some(packages) = included_plugins(ast, platform) {
                result.referenced_dependencies.extend(packages);
            } else {
                has_platform_without_list = true;
            }
        }
        let package_dir = package_dir(ast, root);
        let configured = ast.object_keys(&["plugins"]);
        if has_platform_without_list && !configured.is_empty() {
            result.referenced_dependencies.extend(
                reachable_dependencies(ast, root)
                    .into_iter()
                    .filter(|package| {
                        configured.contains(&plugin_name(package))
                            && is_native_plugin(package_dir, package)
                    }),
            );
        }
        result
    }
}

/// The native projects that Capacitor syncs.
const PLATFORMS: &[&str] = &["android", "ios"];

/// The packages in the `includePlugins` list that applies to `platform`: its
/// own list, or else the shared one. `None` when no list limits the platform.
fn included_plugins(ast: &ParsedConfigAst<'_, '_>, platform: &str) -> Option<Vec<String>> {
    ast.read(|program| {
        let config = config_parser::find_config_object(program)?;
        config_parser::property_object(config, platform)
            .and_then(|options| config_parser::property_expr(options, "includePlugins"))
            .or_else(|| config_parser::property_expr(config, "includePlugins"))
            .map(config_parser::expression_to_string_or_array)
    })
}

/// True when `package` is a Capacitor plugin: its installed manifest has a
/// `capacitor` key, or it is not installed and its name has the word.
fn is_native_plugin(package_dir: &Path, package: &str) -> bool {
    let project_root = crate::discover::project_read::config_project_root(package_dir);
    installed_package_dir(package_dir, &project_root, package)
        .and_then(|dir| read_json(&project_root, &dir.join("package.json")))
        .map_or_else(
            || package.contains("capacitor"),
            |manifest| manifest.get("capacitor").is_some(),
        )
}

/// The name that a plugin package registers by convention, which is also its
/// key under `plugins`: `@capacitor/splash-screen` registers `SplashScreen`.
fn plugin_name(package: &str) -> String {
    let name = package.rsplit('/').next().unwrap_or(package);
    name.split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect()
}
