//! dprint plugin.
//!
//! dprint loads the formatter plugins that the `plugins` list of its config
//! names, and the shared configs of `extends`. An entry can be a file of an
//! installed package. No source file imports that package.

use super::paraglide::node_modules_package;
use super::{Plugin, PluginResult};
use crate::resolve::extract_package_name;

const ENABLERS: &[&str] = &["dprint"];

/// dprint reads these names in the project root, in a subdirectory and in
/// `.config`. A pattern without `**` also finds a hidden file on disk.
const CONFIG_PATTERNS: &[&str] = &[
    "dprint.{json,jsonc}",
    ".dprint.{json,jsonc}",
    ".config/dprint.{json,jsonc}",
    "**/dprint.{json,jsonc}",
    "**/.dprint.{json,jsonc}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["dprint"];

define_plugin! {
    struct DprintPlugin => "dprint",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    script_config_binaries: ENABLERS,
    resolve_config(ast, _root) {
        let mut result = PluginResult::default();
        for key in ["plugins", "extends"] {
            result.referenced_dependencies.extend(
                ast.string_or_array(&[key])
                    .iter()
                    .filter_map(|entry| installed_package(entry)),
            );
        }
        result
    },
}

/// The installed package that a `plugins` or `extends` entry uses: a path into
/// `node_modules`, or an `npm:` specifier without a version. dprint downloads
/// a URL and an `npm:` specifier with a version.
fn installed_package(entry: &str) -> Option<String> {
    let Some(specifier) = entry.strip_prefix("npm:") else {
        return node_modules_package(entry);
    };
    let name = extract_package_name(specifier);
    let has_version = name
        .strip_prefix('@')
        .unwrap_or(name.as_str())
        .contains('@');
    (!name.is_empty() && !has_version).then_some(name)
}
