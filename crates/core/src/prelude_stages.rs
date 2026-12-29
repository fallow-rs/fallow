//! The plugin and script stages of the engine-owned dead-code prelude.

use std::time::Instant;

use fallow_config::ResolvedConfig;

use crate::{
    AnalysisDiscovery, DeadCodeBackendPrelude, FallowError, PluginScriptInput, analyze_all_scripts,
    load_workspace_packages, new_analysis_progress, plugin_cache, plugins,
    publish_cached_plugin_diagnostics, run_plugins, run_plugins_and_scripts,
};

/// The engine schedules the first job and runs the second on the caller's
/// thread. If the engine cannot start a helper, the caller runs the first job.
pub type RunBeside<'r> =
    dyn for<'job> Fn(Box<dyn FnOnce() + Send + 'job>, Box<dyn FnOnce() + 'job>) + 'r;

/// Prepare plugin and script context for engine-owned dead-code orchestration.
///
/// # Errors
///
/// Returns an error if plugin detection fails.
pub fn prepare_dead_code_backend_prelude(
    config: &ResolvedConfig,
    discovery: AnalysisDiscovery,
) -> Result<DeadCodeBackendPrelude<'_>, FallowError> {
    let canonical_dir_pass = fallow_io::canonical_cache::join_canonical_dir_pass();
    let progress = new_analysis_progress(config);
    let pipeline_start = Instant::now();
    let workspace_pkgs = load_workspace_packages(&discovery.workspaces);
    let (plugin_result, plugins_ms, scripts_ms) = run_plugins_and_scripts(&PluginScriptInput {
        config,
        progress: &progress,
        files: discovery.files(),
        workspaces: &discovery.workspaces,
        root_pkg: discovery.root_pkg.as_ref(),
        workspace_pkgs: &workspace_pkgs,
        config_candidates: &discovery.config_candidates,
    })?;

    Ok(DeadCodeBackendPrelude {
        config,
        pipeline_start,
        progress,
        discovery,
        workspace_pkgs,
        plugin_result,
        plugins_ms,
        scripts_ms,
        _canonical_dir_pass: canonical_dir_pass,
    })
}

/// Prepare the same context as [`prepare_dead_code_backend_prelude`], with
/// the script stage beside plugin detection.
///
/// The script stage reads no output of plugin detection, and it only adds
/// to the plugin result. It runs on an empty plugin result, and the prelude
/// then adds that result to the result of plugin detection. Plugin detection
/// stays on the calling thread, because it records workspace diagnostics.
///
/// # Errors
///
/// Returns an error if plugin detection fails.
pub fn prepare_dead_code_backend_prelude_beside<'a>(
    config: &'a ResolvedConfig,
    discovery: AnalysisDiscovery,
    run_beside: &RunBeside<'_>,
) -> Result<DeadCodeBackendPrelude<'a>, FallowError> {
    let canonical_dir_pass = fallow_io::canonical_cache::join_canonical_dir_pass();
    let progress = new_analysis_progress(config);
    let pipeline_start = Instant::now();
    let workspace_pkgs = load_workspace_packages(&discovery.workspaces);
    let plugin_input = PluginScriptInput {
        config,
        progress: &progress,
        files: discovery.files(),
        workspaces: &discovery.workspaces,
        root_pkg: discovery.root_pkg.as_ref(),
        workspace_pkgs: &workspace_pkgs,
        config_candidates: &discovery.config_candidates,
    };
    if let Some((plugin_result, plugins_ms)) = plugin_cache::try_load(&plugin_input) {
        publish_cached_plugin_diagnostics(&plugin_result, config);
        return Ok(DeadCodeBackendPrelude {
            config,
            pipeline_start,
            progress,
            discovery,
            workspace_pkgs,
            plugin_result,
            plugins_ms,
            scripts_ms: 0.0,
            _canonical_dir_pass: canonical_dir_pass,
        });
    }

    let cache_enabled = !config.no_cache()
        && !plugin_cache::cache_dir_contains_root(&config.cache_dir, &config.root);
    if cache_enabled {
        let _ = config.cache_target().write_gitignore();
    }
    let read_started_ns = cache_enabled.then(fallow_types::source_fingerprint::now_ns);
    let trace_scope =
        cache_enabled.then(|| crate::discover::project_read::ReadTraceScope::open(&config.root));
    let script_stage = || {
        let t = Instant::now();
        let mut scripts = plugins::AggregatedPluginResult::default();
        analyze_all_scripts(
            config,
            &discovery.workspaces,
            discovery.root_pkg.as_ref(),
            &workspace_pkgs,
            &discovery.config_candidates,
            &mut scripts,
        );
        (scripts, t.elapsed().as_secs_f64() * 1000.0)
    };
    let (plugin_result, plugins_ms, scripts_ms) = {
        let _listings = crate::discover::project_read::ListingScope::enter();
        let _bins = crate::scripts::BinScanGuard::default();
        let mut scripts = None;
        let mut plugins = None;
        run_beside(
            Box::new(|| scripts = Some(script_stage())),
            Box::new(|| plugins = Some(run_plugin_stage_in_scope(&plugin_input))),
        );
        let (scripts, scripts_ms) = scripts.unwrap_or_else(script_stage);
        let plugins = plugins.unwrap_or_else(|| run_plugin_stage_in_scope(&plugin_input));
        let (mut plugin_result, plugins_ms) = plugins?;
        plugin_result.absorb_script_stage(scripts);
        finalize_tsconfig_import_helpers(&mut plugin_result, &config.root, &discovery.workspaces);
        (plugin_result, plugins_ms, scripts_ms)
    };
    if let (Some(scope), Some(started_ns)) = (trace_scope, read_started_ns) {
        plugin_cache::save(&plugin_input, &plugin_result, scope.finish(), started_ns);
    }

    Ok(DeadCodeBackendPrelude {
        config,
        pipeline_start,
        progress,
        discovery,
        workspace_pkgs,
        plugin_result,
        plugins_ms,
        scripts_ms,
        _canonical_dir_pass: canonical_dir_pass,
    })
}

/// Run plugin detection and package.json/CI script analysis under one shared
/// directory-listing scope.
pub fn run_plugins_and_scripts_staged(
    input: &PluginScriptInput<'_>,
) -> Result<(plugins::AggregatedPluginResult, f64, f64), FallowError> {
    if let Some((plugin_result, plugins_ms)) = plugin_cache::try_load(input) {
        publish_cached_plugin_diagnostics(&plugin_result, input.config);
        return Ok((plugin_result, plugins_ms, 0.0));
    }

    let cache_enabled = !input.config.no_cache()
        && !plugin_cache::cache_dir_contains_root(&input.config.cache_dir, &input.config.root);
    if cache_enabled {
        let _ = input.config.cache_target().write_gitignore();
    }
    let read_started_ns = cache_enabled.then(fallow_types::source_fingerprint::now_ns);
    let trace_scope = cache_enabled
        .then(|| crate::discover::project_read::ReadTraceScope::open(&input.config.root));
    let (plugin_result, plugins_ms, scripts_ms) = {
        let _listings = crate::discover::project_read::ListingScope::enter();
        let _bins = crate::scripts::BinScanGuard::default();
        let (mut plugin_result, plugins_ms) = run_plugin_stage_in_scope(input)?;
        let t = Instant::now();
        analyze_all_scripts(
            input.config,
            input.workspaces,
            input.root_pkg,
            input.workspace_pkgs,
            input.config_candidates,
            &mut plugin_result,
        );
        finalize_tsconfig_import_helpers(&mut plugin_result, &input.config.root, input.workspaces);
        let scripts_ms = t.elapsed().as_secs_f64() * 1000.0;
        (plugin_result, plugins_ms, scripts_ms)
    };
    if let (Some(scope), Some(started_ns)) = (trace_scope, read_started_ns) {
        plugin_cache::save(input, &plugin_result, scope.finish(), started_ns);
    }
    Ok((plugin_result, plugins_ms, scripts_ms))
}

fn finalize_tsconfig_import_helpers(
    plugin_result: &mut plugins::AggregatedPluginResult,
    project_root: &std::path::Path,
    workspaces: &[fallow_config::WorkspaceInfo],
) {
    let workspace_roots: Vec<&std::path::Path> =
        workspaces.iter().map(|ws| ws.root.as_path()).collect();
    plugins::registry::scope_tsconfig_import_helpers(plugin_result, project_root, &workspace_roots);
}

fn run_plugin_stage_in_scope(
    input: &PluginScriptInput<'_>,
) -> Result<(plugins::AggregatedPluginResult, f64), FallowError> {
    let t = Instant::now();
    input.progress.set_stage("detecting plugins...");
    let plugin_result = run_plugins(
        input.config,
        input.files,
        input.workspaces,
        input.root_pkg,
        input.workspace_pkgs,
        input.config_candidates,
    )?;
    Ok((plugin_result, t.elapsed().as_secs_f64() * 1000.0))
}
