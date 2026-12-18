//! The warm path that loads the persisted analysis graph.

use super::*;

/// Try to reuse the persisted module graph.
///
/// # Errors
///
/// `Err(Some(reason))` names why persisted work was refused. Two of these
/// branches are decided AFTER a full decode of a multi-megabyte blob, so they
/// are the most expensive refusals in the pipeline; leaving them silent made a
/// fully paid, fully wasted load indistinguishable from a first run.
/// `Err(None)` means there was nothing to refuse: the run disabled caching.
///
/// An `Ok` hit can still reuse less than the graph. When each file kept its
/// resolver inputs, the resolver payload is restored and the graph is built
/// again; [`GraphCacheHit::graph_rejection`] then names why the persisted
/// graph was not reused.
pub fn try_load_analysis_graph_cache(
    input: &AnalysisCoreSharedInput<'_>,
    entry_points: &TimedEntryPoints,
    modules: &[extract::ModuleInfo],
) -> Result<GraphCacheHit, Option<CacheRejection>> {
    if input.config.no_cache() {
        return Err(None);
    }

    let t = Instant::now();
    input.progress.set_stage("loading module graph cache...");
    let graph_cache::GraphCacheStore {
        manifest: cached_manifest,
        mut graph,
        resolved_project,
        resolution_inputs,
        ..
    } = graph_cache::GraphCacheStore::load(input.config.cache_target()).map_err(Some)?;
    let declaration_seeding = declaration_seeding(input, modules);
    let built = build_graph_cache_manifest_with_cache(
        &GraphCacheManifestInput {
            config: input.config,
            plugin_result: input.plugin_result,
            entry_points: &entry_points.entry_points,
            files: input.files,
            discovered_symlinks: input.discovered_symlinks,
            workspaces: input.workspaces,
            modules,
            declaration_seeding: &declaration_seeding,
        },
        Some(&resolution_inputs),
    );
    drop(resolution_inputs);
    let current = built.manifest;
    let dir_listings = built.dir_listings;
    if cached_manifest.matches_inputs(&current) && graph.describes_files(input.files) {
        drop(cached_manifest);
        drop(current);
        let mut project =
            restore_cached_resolved_project(input, modules, resolved_project, Some(dir_listings))?;
        tracing::debug!("Graph cache hit: skipping import resolution and graph build");
        let excluded = production_scope::excluded_file_ids(
            &entry_points.entry_points,
            input.files,
            &project.modules,
        );
        production_scope::neutralize(&mut project.modules, &excluded);
        command_credits::synthesize_command_script_edges(
            &mut project.modules,
            modules,
            input.config,
            input.files,
            input.workspaces,
            &excluded,
        );
        let bins = &input.plugin_result.dependency_binaries;
        credit_runtime_binary_uses(&mut graph, modules, bins, input.workspaces, &excluded);
        crate::graph_build::import_elision_configs::read_decorator_metadata_options(
            &mut graph,
            &input.config.root,
        );
        graph.set_no_discovered_symlinks(!input.discovered_symlinks.has_symlinks());

        return Ok(GraphCacheHit {
            graph,
            project,
            elapsed_ms: t.elapsed().as_secs_f64() * 1000.0,
            graph_rejection: None,
        });
    }
    drop(graph);

    if let Some(rejection) = cached_manifest.classify_resolution_mismatch(&current) {
        // The level is the rejection's own judgement of whether the reader can
        // act on it. Content drift is what a cache is for, so it stays off
        // stderr; doctor and the performance table show it.
        if rejection.discarded_existing_work() {
            tracing::warn!(
                target: fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET,
                "Graph cache decoded but not reused: {}",
                rejection.describe()
            );
        } else {
            tracing::debug!(
                "Graph cache decoded but not reused: {}",
                rejection.describe()
            );
        }
        return Err(Some(rejection));
    }

    let graph_rejection = cached_manifest
        .content_differs(&current)
        .then_some(CacheRejection::FingerprintChanged);
    drop(cached_manifest);
    drop(current);
    let mut project =
        restore_cached_resolved_project(input, modules, resolved_project, Some(dir_listings))?;
    tracing::debug!("Graph resolver cache hit: skipping import resolution and rebuilding graph");
    let graph = build_analysis_graph_timed(input, &mut project, entry_points, modules);

    Ok(GraphCacheHit {
        graph: graph.graph,
        project,
        elapsed_ms: t.elapsed().as_secs_f64() * 1000.0,
        graph_rejection,
    })
}

/// Remap a decoded resolver payload onto the current `FileId`s.
fn restore_cached_resolved_project(
    input: &AnalysisCoreSharedInput<'_>,
    modules: &[extract::ModuleInfo],
    resolved_project: graph_cache::CachedResolvedProject,
    dir_listings: Option<rustc_hash::FxHashMap<std::path::PathBuf, graph_cache::DirEntries>>,
) -> Result<resolve::ResolvedProject, Option<CacheRejection>> {
    graph_cache::restore_resolved_project_owned(
        &input.config.root,
        modules,
        input.files,
        resolved_project,
        dir_listings,
    )
    .inspect(|project| {
        record_unreadable_auto_import_reads(
            project,
            input.files,
            input.plugin_result,
            input.config,
        );
    })
    .map_err(|error| {
        use graph_cache::CacheRestoreError;
        let rejection = match error {
            CacheRestoreError::MalformedPath | CacheRestoreError::PatternArity => {
                CacheRejection::Undecodable
            }
            CacheRestoreError::ProbeChanged | CacheRestoreError::InstalledVersionChanged => {
                CacheRejection::FingerprintChanged
            }
            CacheRestoreError::MissingModule | CacheRestoreError::UnknownKey => {
                CacheRejection::FileSetChanged
            }
        };
        tracing::debug!(
            ?error,
            reason = rejection.id(),
            "Could not restore the graph cache resolver output"
        );
        Some(rejection)
    })
}
