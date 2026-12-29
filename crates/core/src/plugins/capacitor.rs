//! Capacitor plugin.
//!
//! Detects Capacitor cross-platform mobile projects and marks config files as
//! always used. `cap sync` adds the platform packages and the native plugins to
//! the native projects, so an app can use them with no import. The plugin
//! reads each platform list. Without a list, Capacitor selects installed
//! plugins from the platform metadata in each package manifest.

use std::path::Path;

use super::config_modules::{package_dir, reachable_dependencies};
use super::config_parser::{self, ParsedConfigAst};
use super::installed_packages::{declared_dependencies, installed_package_dir, read_json};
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
        let mut automatic = Vec::new();
        for platform in PLATFORMS {
            if let Some(packages) = included_plugins(ast, platform) {
                result.referenced_dependencies.extend(packages);
            } else {
                automatic.push(*platform);
            }
        }
        if !automatic.is_empty() {
            credit_native_plugins(ast, root, &automatic, &mut result);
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

/// A platform without a list selects native plugins from the app manifest.
/// An explicit plugin setting can also name a package from a parent workspace.
fn credit_native_plugins(
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    automatic: &[&str],
    result: &mut PluginResult,
) {
    let dir = package_dir(ast, root);
    let project = crate::discover::project_read::config_project_root(dir);
    let configured = ast.object_keys(&["plugins"]);
    let mut candidates = declared_dependencies(dir, &project);
    if !configured.is_empty() && dir != project {
        candidates.extend(
            reachable_dependencies(ast, root)
                .into_iter()
                .filter(|name| configured.contains(&plugin_name(name))),
        );
        candidates.sort();
        candidates.dedup();
    }
    for package in candidates {
        let named = !configured.is_empty() && configured.contains(&plugin_name(&package));
        let installed = installed_package_dir(dir, &project, &package);
        let manifest = installed
            .as_ref()
            .and_then(|path| read_json(&project, &path.join("package.json")));
        let used = match manifest {
            Some(manifest) => match manifest.get("capacitor") {
                Some(plugin) => {
                    named
                        || automatic
                            .iter()
                            .any(|os| plugin.get(*os).is_some_and(serde_json::Value::is_object))
                }
                // Capacitor falls back to the Cordova descriptor.
                None => installed.is_some_and(|path| {
                    crate::discover::project_read::is_project_file(
                        &project,
                        &path.join("plugin.xml"),
                    )
                }),
            },
            None => named && package.contains("capacitor"),
        };
        if used {
            result.referenced_dependencies.push(package);
        }
    }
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
