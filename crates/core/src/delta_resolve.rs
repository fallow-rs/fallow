//! Reusable prelude parts and delta import resolution for in-memory base
//! snapshots.

use std::path::{Path, PathBuf};
use std::time::Instant;

use fallow_config::{ResolvedConfig, WorkspaceInfo};

use crate::{
    AnalysisCoreSharedInput, AnalysisDiscovery, DeadCodeBackendPrelude, DeadCodeResolvedModules,
    LoadedWorkspacePackage, external_style_usage, extract, graph_cache_key, new_analysis_progress,
    plugins, record_unreadable_auto_import_reads, resolve,
};

/// Owned prelude data extracted from [`DeadCodeBackendPrelude`] so a follow-up
/// in-memory delta run can reuse discovery, workspace packages, and plugin
/// results without re-walking the filesystem or re-running plugins.
#[doc(hidden)]
pub struct OwnedDeadCodePreludeParts {
    discovery: AnalysisDiscovery,
    workspace_pkgs: Vec<LoadedWorkspacePackage>,
    plugin_result: plugins::AggregatedPluginResult,
    plugins_ms: f64,
    scripts_ms: f64,
}

impl OwnedDeadCodePreludeParts {
    /// Files that plugins or tool loaders inspect as configuration candidates.
    #[must_use]
    pub fn config_candidates(&self) -> &[PathBuf] {
        &self.discovery.config_candidates
    }

    /// Discovered source files from the head pass.
    #[must_use]
    pub fn files(&self) -> &[crate::discover::DiscoveredFile] {
        self.discovery.files()
    }

    /// True when any discovered symlink is or targets one of `paths`, or when
    /// discovery did not record exact symlink targets.
    #[must_use]
    pub fn has_symlink_for_paths(&self, paths: &[&Path]) -> bool {
        let fallow_types::discover::DiscoveredSymlinks::Known(targets) = &self.discovery.symlinks
        else {
            return true;
        };
        if targets.is_empty() {
            return false;
        }
        let mut canonical_paths = Vec::with_capacity(paths.len() * 2);
        for path in paths {
            canonical_paths.push(path.to_path_buf());
            if let Ok(canon) = dunce::canonicalize(path) {
                canonical_paths.push(canon);
            }
        }
        targets.iter().any(|(link_path, canonical_target)| {
            canonical_paths
                .iter()
                .any(|p| p == link_path || p == canonical_target || p.starts_with(canonical_target))
        })
    }

    /// True when `path` is a configuration file that any built-in or active
    /// plugin reads or matches.
    #[must_use]
    pub fn is_plugin_config_path(
        &self,
        path: &Path,
        root: &Path,
        workspaces: &[WorkspaceInfo],
    ) -> bool {
        if self.discovery.config_candidates.iter().any(|p| p == path)
            || self.plugin_result.resolved_config_files.contains(path)
            || self
                .plugin_result
                .setup_files
                .iter()
                .chain(&self.plugin_result.test_alias_files)
                .any(|(p, _)| p == path)
            || self
                .plugin_result
                .marked_files
                .iter()
                .any(|(rule, _)| rule.can_be_template(path))
            || self
                .plugin_result
                .jsx_package_credits
                .iter()
                .any(|c| c.config_path == path)
            || self
                .plugin_result
                .config_diagnostics
                .iter()
                .any(|d| d.config_path == path)
            || self
                .plugin_result
                .federation_sources
                .iter()
                .any(|f| f.config_path == path)
        {
            return true;
        }
        let mut rel_paths: Vec<&Path> = Vec::with_capacity(workspaces.len() + 1);
        if let Ok(rel) = path.strip_prefix(root) {
            rel_paths.push(rel);
        }
        for ws in workspaces {
            if let Ok(rel) = path.strip_prefix(&ws.root) {
                rel_paths.push(rel);
            }
        }
        if rel_paths.is_empty() {
            return false;
        }
        let patterns = self
            .plugin_result
            .config_patterns
            .iter()
            .map(String::as_str)
            .chain(plugins::registry::builtin_config_patterns())
            .chain(plugins::registry::builtin_always_used_patterns_of(
                &self.plugin_result.plugin_names_for_builtin_patterns(),
            ));
        for pattern in patterns {
            if matches_plugin_config_pattern(pattern, &rel_paths) {
                return true;
            }
        }
        false
    }

    /// Whether a tool uses `path` because of a call in `module`. The entry
    /// points of a run then depend on the text of the file.
    #[must_use]
    pub fn is_marked_by_call(&self, path: &Path, module: &extract::ModuleInfo) -> bool {
        self.plugin_result
            .marked_files
            .iter()
            .any(|(rule, _)| rule.selects_call(path, module))
    }

    /// True when a change between the text `source` and the text on disk of
    /// `path` can change which Tailwind config files are in use.
    #[must_use]
    pub fn can_change_tailwind_config_use(&self, path: &Path, source: &str) -> bool {
        use plugins::tailwind_config_use::{can_name_a_config, is_tailwind_config};
        self.discovery
            .files()
            .iter()
            .any(|file| is_tailwind_config(&file.path))
            && (is_tailwind_config(path)
                || can_name_a_config(path, source)
                || std::fs::read_to_string(path).is_ok_and(|text| can_name_a_config(path, &text)))
    }

    /// True when `source` at `path` would be excluded by discovery size or
    /// minified-file filters.
    #[must_use]
    pub fn is_skipped_by_discovery_filters(
        path: &Path,
        source: &str,
        max_file_size_bytes: Option<u64>,
    ) -> bool {
        let Some(limit) = max_file_size_bytes else {
            return false;
        };
        if is_declaration_file(path) {
            return false;
        }
        let size = source.len() as u64;
        if size > limit {
            return true;
        }
        size >= MINIFIED_FILE_SKIP_BYTES
            && is_plain_js_file(path)
            && has_minified_line_shape_bytes(source.as_bytes())
    }

    /// Rebuild a borrowed [`DeadCodeBackendPrelude`] backed by `config`.
    #[must_use]
    pub fn into_prelude(self, config: &ResolvedConfig) -> DeadCodeBackendPrelude<'_> {
        DeadCodeBackendPrelude {
            config,
            pipeline_start: Instant::now(),
            progress: new_analysis_progress(config),
            discovery: self.discovery,
            workspace_pkgs: self.workspace_pkgs,
            plugin_result: self.plugin_result,
            plugins_ms: self.plugins_ms,
            scripts_ms: self.scripts_ms,
            _canonical_dir_pass: fallow_io::canonical_cache::join_canonical_dir_pass(),
        }
    }
}

impl DeadCodeBackendPrelude<'_> {
    /// Extract the owned discovery, workspace, and plugin state for an
    /// in-memory delta pass.
    #[must_use]
    pub fn into_owned_parts(self) -> OwnedDeadCodePreludeParts {
        OwnedDeadCodePreludeParts {
            discovery: self.discovery,
            workspace_pkgs: self.workspace_pkgs,
            plugin_result: self.plugin_result,
            plugins_ms: self.plugins_ms,
            scripts_ms: self.scripts_ms,
        }
    }
}

fn build_resolve_input<'a>(
    input: &'a AnalysisCoreSharedInput<'a>,
    modules: &'a [extract::ModuleInfo],
) -> resolve::ResolveAllImportsInput<'a> {
    resolve::ResolveAllImportsInput {
        modules,
        files: input.files,
        workspaces: input.workspaces,
        discovered_symlinks: input.discovered_symlinks,
        record_cache_probes: !input.config.no_cache(),
        ..graph_cache_key::plugin_resolve_input(
            input.plugin_result,
            &input.config.root,
            &input.config.resolve.conditions,
        )
    }
}

fn finalize_resolved_project(
    input: &AnalysisCoreSharedInput<'_>,
    mut project: resolve::ResolvedProject,
) -> resolve::ResolvedProject {
    external_style_usage::augment_external_style_package_usage(
        &mut project,
        input.config,
        input.workspaces,
        input.plugin_result,
    );
    project.log_tsconfig_errors();
    record_unreadable_auto_import_reads(&project, input.files, input.plugin_result, input.config);
    project
}

pub fn resolve_analysis_imports_shared(
    input: &AnalysisCoreSharedInput<'_>,
    modules: &[extract::ModuleInfo],
) -> resolve::ResolvedProject {
    let project = resolve::resolve_all_imports(&build_resolve_input(input, modules));
    finalize_resolved_project(input, project)
}

/// Resolve imports for an engine-owned dead-code pipeline while retaining
/// [`resolve::DeltaResolveState`] for an in-memory delta base pass.
#[must_use]
pub fn resolve_dead_code_imports_capturing_delta(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[extract::ModuleInfo],
) -> (DeadCodeResolvedModules, resolve::DeltaResolveState) {
    let shared = prelude.shared_input();
    let t = Instant::now();
    shared.progress.set_stage("resolving imports...");
    let resolve_input = build_resolve_input(&shared, modules);
    let (project, delta) = resolve::resolve_all_imports_capturing_delta(&resolve_input);
    let project = finalize_resolved_project(&shared, project);
    (
        DeadCodeResolvedModules {
            project,
            elapsed_ms: t.elapsed().as_secs_f64() * 1000.0,
        },
        delta,
    )
}

/// Resolve imports for a subset of `modules` against the full discovered file
/// list of `prelude`.
#[must_use]
pub fn resolve_dead_code_subset_imports(
    prelude: &DeadCodeBackendPrelude<'_>,
    subset_modules: &[extract::ModuleInfo],
) -> DeadCodeResolvedModules {
    let shared = prelude.shared_input();
    let t = Instant::now();
    let project = resolve_analysis_imports_shared(&shared, subset_modules);
    DeadCodeResolvedModules {
        project,
        elapsed_ms: t.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Build the module graph without writing to the persisted graph cache.
/// Used after partial import resolution whose probe set does not cover every
/// module in the project.
#[must_use]
pub fn build_dead_code_graph_without_cache(
    prelude: &DeadCodeBackendPrelude<'_>,
    project: &mut resolve::ResolvedProject,
    entry_points: &crate::DeadCodeEntryPoints,
    modules: &[extract::ModuleInfo],
) -> crate::DeadCodeGraphRun {
    let shared = prelude.shared_input();
    let graph =
        crate::build_analysis_graph_timed(&shared, project, &entry_points.inner, modules, false);
    crate::DeadCodeGraphRun {
        graph: graph.graph,
        elapsed_ms: graph.elapsed_ms,
        graph_rejection: None,
        graph_skip: graph.graph_skip,
    }
}

/// True when two preludes supply identical plugin resolver inputs and adding
/// `extra_files` cannot alter React Native platform families, wildcard aliases,
/// or auto-import targets for unchanged production modules.
#[must_use]
pub fn can_reuse_production_resolutions(
    prod: &DeadCodeBackendPrelude<'_>,
    scan: &DeadCodeBackendPrelude<'_>,
    extra_files: &[crate::discover::DiscoveredFile],
) -> bool {
    let a = prod.plugin_result();
    let b = scan.plugin_result();
    let prod_rn = resolve::has_react_native_plugin(&a.active_plugins);
    let scan_rn = resolve::has_react_native_plugin(&b.active_plugins);
    if prod_rn != scan_rn
        || !b.wildcard_aliases.is_empty()
        || a.path_aliases != b.path_aliases
        || a.scoped_path_aliases != b.scoped_path_aliases
        || a.wildcard_aliases != b.wildcard_aliases
        || a.auto_imports != b.auto_imports
        || a.jsx_import_sources != b.jsx_import_sources
        || a.scss_include_paths != b.scss_include_paths
        || a.style_load_paths != b.style_load_paths
        || a.static_dir_mappings != b.static_dir_mappings
        || a.framework_static_dir_mappings != b.framework_static_dir_mappings
    {
        return false;
    }
    if scan_rn
        && extra_files
            .iter()
            .any(|file| resolve::platform_family_key(&file.path).is_some())
    {
        return false;
    }
    if !b.auto_imports.is_empty() {
        let extra_paths: rustc_hash::FxHashSet<&Path> =
            extra_files.iter().map(|file| file.path.as_path()).collect();
        if b.auto_imports
            .iter()
            .any(|rule| extra_paths.contains(rule.source.as_path()))
        {
            return false;
        }
    }
    true
}

/// Re-resolve only `changed_indices` against `delta`, reusing every unchanged
/// module's pre-upgrade resolution output.
#[must_use]
pub fn resolve_dead_code_delta_imports(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[extract::ModuleInfo],
    delta: resolve::DeltaResolveState,
    changed_indices: &[usize],
) -> DeadCodeResolvedModules {
    let shared = prelude.shared_input();
    let t = Instant::now();
    let resolve_input = build_resolve_input(&shared, modules);
    let project = resolve::resolve_delta_imports(&resolve_input, delta, changed_indices);
    let project = finalize_resolved_project(&shared, project);
    DeadCodeResolvedModules {
        project,
        elapsed_ms: t.elapsed().as_secs_f64() * 1000.0,
    }
}

const MINIFIED_FILE_SKIP_BYTES: u64 = 1024 * 1024;
const MINIFIED_SAMPLE_BYTES: usize = 256 * 1024;
const MINIFIED_LONG_LINE_BYTES: usize = 128 * 1024;

fn is_declaration_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

fn is_plain_js_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "mjs" | "cjs")
    )
}

fn has_minified_line_shape_bytes(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(MINIFIED_SAMPLE_BYTES)];
    let mut current_line = 0usize;
    for &byte in sample {
        if byte == b'\n' || byte == b'\r' {
            current_line = 0;
            continue;
        }
        current_line += 1;
        if current_line >= MINIFIED_LONG_LINE_BYTES {
            return true;
        }
    }
    false
}

fn matches_plugin_config_pattern(pattern: &str, rel_paths: &[&Path]) -> bool {
    let direct = fallow_config::compile_path_glob(pattern)
        .ok()
        .and_then(|g| fallow_config::try_compile_matcher(&g).ok());
    let nested = (!pattern.starts_with("**/"))
        .then(|| {
            fallow_config::compile_path_glob(&format!("**/{pattern}"))
                .ok()
                .and_then(|g| fallow_config::try_compile_matcher(&g).ok())
        })
        .flatten();
    rel_paths.iter().any(|rel| {
        direct.as_ref().is_some_and(|m| m.is_match(rel))
            || nested.as_ref().is_some_and(|m| m.is_match(rel))
    })
}
