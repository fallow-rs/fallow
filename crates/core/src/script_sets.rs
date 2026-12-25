//! The analysis of one set of scripts that run from the same directory: the
//! scripts of a workspace package, or the commands of an Nx project.

use fallow_config::ResolvedConfig;

use crate::{ScriptDependencyContext, plugins, script_entries, scripts};

/// The used packages, the always-used config files, the entry patterns and the
/// config result of one script set. Each path starts at the project root.
pub type WsScriptOut = (
    Vec<String>,
    Vec<(String, String)>,
    Vec<(plugins::PathRule, String)>,
    plugins::AggregatedPluginResult,
);

/// Add the output of one script set to the plugin result.
pub fn merge_script_output(
    plugin_result: &mut plugins::AggregatedPluginResult,
    (used_packages, discovered_always_used, entry_patterns, config_result): WsScriptOut,
) {
    plugin_result.script_used_packages.extend(used_packages);
    plugin_result.merge_into(config_result);
    plugin_result
        .discovered_always_used
        .extend(discovered_always_used);
    plugin_result.entry_patterns.extend(entry_patterns);
}

/// Analyze scripts that run from `dir`, whose path relative to the project
/// root is `prefix`. A script can call each of the `callable` scripts by name.
#[expect(
    clippy::disallowed_types,
    reason = "takes the std HashMap of package.json scripts"
)]
pub fn analyze_script_set(
    config: &ResolvedConfig,
    dir: &std::path::Path,
    prefix: &str,
    callable: &std::collections::HashMap<String, String>,
    scripts_to_analyze: &std::collections::HashMap<String, String>,
    deps: &ScriptDependencyContext<'_>,
) -> WsScriptOut {
    if scripts_to_analyze.is_empty() {
        return Default::default();
    }
    let mut used_packages = Vec::new();
    let mut discovered_always_used: Vec<(String, String)> = Vec::new();
    let mut entry_patterns: Vec<(plugins::PathRule, String)> = Vec::new();
    let catalog = scripts::ScriptCatalog::from_scripts_with_bodies(callable, scripts_to_analyze)
        .with_workspaces(std::sync::Arc::clone(deps.workspace_packages), prefix);
    let mut analysis = scripts::analyze_scripts_with_dependency_context(
        scripts_to_analyze,
        dir,
        deps.bin_map,
        deps.all_dep_set,
        &catalog,
        scripts::IgnoredCommandEntries::new(&config.ignore_command_entries),
    );
    used_packages.extend(std::mem::take(&mut analysis.used_packages));
    let resolve_input = plugins::registry::ScriptConfigResolveInput::for_package(
        &analysis.binary_config_files,
        dir,
        prefix,
        config,
        deps.all_dep_set,
    );
    let config_result = deps.registry.resolve_script_config_files(&resolve_input);

    for config_file in &analysis.config_files {
        if let Some(path) = scripts::normalize_script_entry_pattern(prefix, config_file) {
            discovered_always_used.push((path, "scripts".to_string()));
        }
    }
    script_entries::push_script_entry_patterns(
        &mut entry_patterns,
        &config.root,
        prefix,
        script_entries::ScriptEntryFiles::of(&analysis),
        None,
    );
    (
        used_packages,
        discovered_always_used,
        entry_patterns,
        config_result,
    )
}
