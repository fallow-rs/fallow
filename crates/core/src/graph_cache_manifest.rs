//! The manifest that keys the persisted analysis graph.

use super::*;

/// The run state that keys the persisted graph cache.
pub struct GraphCacheManifestInput<'a> {
    pub config: &'a ResolvedConfig,
    pub plugin_result: &'a plugins::AggregatedPluginResult,
    pub entry_points: &'a discover::CategorizedEntryPoints,
    pub files: &'a [discover::DiscoveredFile],
    pub discovered_symlinks: &'a fallow_types::discover::DiscoveredSymlinks,
    pub workspaces: &'a [fallow_config::WorkspaceInfo],
    pub modules: &'a [extract::ModuleInfo],
    pub declaration_seeding: &'a graph::DeclarationSeeding,
    pub extra_consumer_checked: &'a FxHashSet<discover::FileId>,
}

/// Build the current `GraphCacheManifest` from the run's discovered files and
/// graph-affecting option hashes.
///
/// The second value holds the resolver input files that the manifest covers.
pub fn build_graph_cache_manifest(
    input: &GraphCacheManifestInput<'_>,
) -> (
    graph_cache::GraphCacheManifest,
    FxHashSet<std::path::PathBuf>,
) {
    let GraphCacheManifestInput {
        config,
        plugin_result,
        entry_points,
        files,
        discovered_symlinks,
        workspaces,
        modules,
        declaration_seeding,
        extra_consumer_checked,
    } = *input;
    let (resolver_options, input_files) =
        graph_cache_key::resolver_options_hash(config, workspaces, files, discovered_symlinks);
    let mut consumer_checked =
        graph_build::consumer_checked_entries(config, entry_points, files, workspaces);
    consumer_checked.extend(extra_consumer_checked.iter().copied());
    let mode = graph_cache::GraphCacheMode::new(
        fallow_extract::cache::CACHE_VERSION,
        resolver_options,
        graph_cache_key::entry_points_hash(
            entry_points,
            files,
            declaration_seeding,
            &consumer_checked,
            &config.root,
        ),
        graph_cache_key::plugin_config_hash(plugin_result, &config.root),
    );
    let hashes = graph_cache_file_hashes(plugin_result, modules, files.len());
    let manifest =
        graph_cache::GraphCacheManifest::from_discovered_files(&config.root, files, mode, |file| {
            hashes
                .get(file.id.0 as usize)
                .copied()
                .unwrap_or(graph_cache::GraphCacheFileHashes::NO_MODULE)
        });
    (manifest, input_files)
}

/// The resolver payload of `project` for the graph cache, or the reason
/// why the cache cannot hold it.
///
/// `input_files` are the resolver input files that the manifest covers. When
/// the resolver read another tsconfig file, a stored graph would outlive an
/// edit to that file. So this removes the old cache and gives no payload.
pub fn payload(
    config: &ResolvedConfig,
    files: &[discover::DiscoveredFile],
    input_files: &FxHashSet<std::path::PathBuf>,
    project: &resolve::ResolvedProject,
) -> Result<graph_cache::CachedResolvedProject, GraphCacheSkip> {
    if let Some(path) = resolution_inputs::first_uncovered(input_files, &project.tsconfig_reads) {
        tracing::debug!(
            "Skipped graph cache write because the cache key does not cover {}",
            path.display()
        );
        graph_cache::GraphCacheStore::remove(config.cache_target());
        return Err(GraphCacheSkip::UncoveredTsconfig {
            path: resolution_inputs::display_path(&config.root, path),
        });
    }
    graph_cache::cache_resolved_project(&config.root, files, project)
        .ok_or(GraphCacheSkip::UnkeyedPath)
}

/// Persist `graph` with the resolver payload of [`payload`]. Give the graph
/// back, and the reason when the run stored no cache.
pub fn store(
    config: &ResolvedConfig,
    manifest: graph_cache::GraphCacheManifest,
    graph: graph::ModuleGraph,
    payload: Result<graph_cache::CachedResolvedProject, GraphCacheSkip>,
) -> (graph::ModuleGraph, Option<GraphCacheSkip>) {
    let resolved_project = match payload {
        Ok(resolved_project) => resolved_project,
        Err(skip) => return (graph, Some(skip)),
    };
    let store = graph_cache::GraphCacheStore {
        version: graph_cache::GRAPH_CACHE_VERSION,
        manifest,
        graph,
        resolved_project,
    };
    let saved = store.save(config.cache_target());
    // `save` borrows the store, so the built graph moves back out. The warm
    // path loads an identical graph from the same blob (the cold-vs-warm
    // correctness gate proves this).
    (store.graph, (!saved).then_some(GraphCacheSkip::WriteFailed))
}

/// The manifest hashes of each file, indexed by `FileId`.
///
/// The parse stage already hashed every file it read, so keying the manifest
/// on content costs nothing and does not inherit mtime's blind spot for a
/// same-size rewrite. A file with no module (unreadable) hashes to 0, which
/// compares equal only against another run that also failed to read it.
///
/// The auto-import pass of the resolver reads the exports and the body facts
/// of every module, which the resolve hash does not cover. With an
/// auto-import rule, each content change therefore counts as a resolution
/// change.
fn graph_cache_file_hashes(
    plugin_result: &plugins::AggregatedPluginResult,
    modules: &[extract::ModuleInfo],
    file_count: usize,
) -> Vec<graph_cache::GraphCacheFileHashes> {
    let resolution_reads_content = !plugin_result.auto_imports.is_empty();
    let mut hashes = vec![graph_cache::GraphCacheFileHashes::NO_MODULE; file_count];
    for module in modules {
        if let Some(slot) = hashes.get_mut(module.file_id.0 as usize) {
            *slot = if resolution_reads_content {
                graph_cache::GraphCacheFileHashes::content_only(module.content_hash)
            } else {
                graph_cache::GraphCacheFileHashes::of_module(module)
            };
        }
    }
    hashes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_auto_import_rule_makes_each_content_change_a_resolution_change() {
        let mut module = extract::ModuleInfo::empty(crate::discover::FileId(1));
        module.content_hash = 42;

        let without_rule = crate::plugins::AggregatedPluginResult::default();
        let hashes = graph_cache_file_hashes(&without_rule, std::slice::from_ref(&module), 2);
        assert_eq!(
            hashes[0],
            crate::graph_cache::GraphCacheFileHashes::NO_MODULE
        );
        assert_eq!(hashes[1].content_hash, 42);
        assert_ne!(
            hashes[1].resolve_hash, 42,
            "without a rule, the resolve hash does not follow the content"
        );

        let mut with_rule = crate::plugins::AggregatedPluginResult::default();
        with_rule
            .auto_imports
            .push(fallow_config::AutoImportRule::new(
                "useThing".to_string(),
                std::path::PathBuf::from("/project/composables/useThing.ts"),
                fallow_config::AutoImportKind::Named,
            ));
        let hashes = graph_cache_file_hashes(&with_rule, std::slice::from_ref(&module), 2);
        assert_eq!(
            hashes[1],
            crate::graph_cache::GraphCacheFileHashes::content_only(42),
            "the auto-import pass reads body facts that the resolve hash does not cover"
        );
    }
}
