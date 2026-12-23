//! The dependencies that a plugin, a script or an install setting uses by
//! name, without a source import.

use std::path::PathBuf;

use fallow_config::ResolvedConfig;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::plugins::AggregatedPluginResult;

/// The package name and the declared dependencies of the root manifest.
#[derive(Clone, Copy)]
pub(super) struct RootManifest<'a> {
    pub(super) name: Option<&'a str>,
    pub(super) declared: &'a [String],
}

pub(super) fn script_used_set(plugin_result: Option<&AggregatedPluginResult>) -> FxHashSet<&str> {
    plugin_result
        .map(|pr| pr.script_used_packages.iter().map(String::as_str).collect())
        .unwrap_or_default()
}

/// The dependencies that an override value names, as in `"ms": "$ms"`, for each
/// manifest. The override takes its version from the declaration beside it, so
/// a manifest without the declaration makes pnpm stop and makes npm ignore the
/// pin. A package manager reads the overrides of the root only, so a workspace
/// package counts when it is a project of its own.
pub(super) fn override_references(
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<(PathBuf, Vec<String>)> {
    std::iter::once(&config.root)
        .chain(
            workspaces
                .iter()
                .map(|workspace| &workspace.root)
                .filter(|dir| fallow_config::is_nested_project(dir)),
        )
        .map(|dir| {
            let names = fallow_config::InstallReferences::read(dir).override_values;
            (dir.join("package.json"), names)
        })
        .filter(|(_, names)| !names.is_empty())
        .collect()
}

/// The names that each manifest refers to: the dependencies that a plugin finds
/// in `package.json`, and `override_references`.
pub(super) fn manifest_references<'a>(
    plugin_result: Option<&'a AggregatedPluginResult>,
    override_references: &'a [(PathBuf, Vec<String>)],
) -> FxHashMap<PathBuf, FxHashSet<&'a str>> {
    let mut by_path: FxHashMap<PathBuf, FxHashSet<&str>> = FxHashMap::default();
    let from_plugins = plugin_result.map_or(&[][..], |result| {
        result.package_referenced_dependencies.as_slice()
    });
    for (manifest, name) in from_plugins {
        by_path
            .entry(manifest.clone())
            .or_default()
            .insert(name.as_str());
    }
    for (manifest, names) in override_references {
        by_path
            .entry(manifest.clone())
            .or_default()
            .extend(names.iter().map(String::as_str));
    }
    by_path
}
