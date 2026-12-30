//! Tool configs in a key of `package.json`.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;

use super::helpers::{config_files_of, process_config_result};
use super::{
    AggregatedPluginResult, ConfigMatchers, Plugin, PluginRegexValidationError, PluginResult,
    config_scope,
};
use crate::plugins::config_parser::{ParsedConfigAst, read_forms};

/// Phase 4 of `PluginRegistry::run_with_search_roots`, and the last phase of
/// the workspace run: for any active plugin that supports inline package.json
/// configuration via [`Plugin::package_json_config_key`] and has no config
/// file in `relative_files` that belongs to the package of `root`, take the
/// value of that key from `pkg`, the manifest of `root`, and resolve it like a
/// config file in `root`.
///
/// A package that the root manifest names counts as used in every package.
/// A package that a workspace manifest names counts as used only for the
/// manifests that the tool resolves the package from: the workspace manifest
/// and each manifest above it, up to the root manifest. A sibling workspace
/// that declares the same package gets no credit.
pub(super) fn process_package_json_inline_configs(
    input: &InlineConfigInput<'_>,
    result: &mut AggregatedPluginResult,
    regex_errors: &mut Vec<PluginRegexValidationError>,
) {
    let pkg_path = input.root.join("package.json");
    for plugin in input.active {
        let Some(key) = plugin.package_json_config_key() else {
            continue;
        };
        let Some(config_value) = input.pkg.inline_tool_config(key) else {
            continue;
        };
        // A config file of a nested package says nothing about this manifest.
        let mut config_files =
            config_files_of(*plugin, input.config_matchers, input.relative_files).peekable();
        let has_nested_config = config_files.peek().is_some();
        if config_files.any(|path| config_scope::nearest_package_dir(path, input.root).is_none()) {
            continue;
        }
        let config_json = serde_json::to_string(config_value).unwrap_or_default();
        let fake_path = input.root.join(format!("{key}.config.json"));
        let mut plugin_result =
            crate::discover::project_read::with_project_root(input.project_root, || {
                ParsedConfigAst::with(&config_json, &fake_path, |ast| {
                    read_forms(
                        || plugin.resolve_config_in_project(ast, input.root, input.project_root),
                        PluginResult::add_original,
                    )
                })
            });
        if plugin_result.is_empty() {
            continue;
        }
        // The nested package keeps the default entry patterns.
        plugin_result.replace_entry_patterns &= !has_nested_config;
        tracing::debug!(
            plugin = plugin.name(),
            key = key,
            "resolved inline package.json config"
        );
        config_scope::scope_package_dependencies(
            &mut plugin_result,
            input.root,
            input.project_root,
        );
        if let Err(mut errors) =
            process_config_result(plugin.name(), plugin_result, result, Some(&pkg_path))
        {
            regex_errors.append(&mut errors);
        }
    }
}

/// The inputs of [`process_package_json_inline_configs`] for one manifest.
pub(super) struct InlineConfigInput<'a> {
    pub(super) active: &'a [&'a dyn Plugin],
    pub(super) config_matchers: &'a [(&'a dyn Plugin, ConfigMatchers)],
    pub(super) relative_files: &'a [(PathBuf, String)],
    pub(super) pkg: &'a PackageJson,
    pub(super) root: &'a Path,
    pub(super) project_root: &'a Path,
}
