//! What a dead-code run of an [`AnalysisSession`] keeps of its module graph.

use fallow_config::ResolvedConfig;
use fallow_types::cache_rejection::CacheRejection;
use fallow_types::extract::ModuleInfo;

use crate::EngineResult;
use crate::core_backend;
use crate::module_graph::RetainedModuleGraph;
use crate::results::{DeadCodeAnalysisArtifacts, SharedDeadCodeAnalysisArtifacts};
use crate::run_beside::run_beside;
use crate::session::{AnalysisSession, SharedParsedModules};

/// What a dead-code run keeps of its module graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphChoice {
    /// Drop the graph after the analysis.
    Drop,
    /// Keep the graph, and collect the trace provenance (with the plugin
    /// export credits) and the pipeline timings.
    WithTrace,
    /// Keep the graph without the trace provenance and the timings.
    GraphOnly,
    /// Drop the graph, and collect the content hash of each parsed file.
    HashesOnly,
}

/// The choice of a caller that passes the `retain_graph` flag.
impl From<bool> for GraphChoice {
    fn from(retain_graph: bool) -> Self {
        if retain_graph {
            Self::WithTrace
        } else {
            Self::Drop
        }
    }
}

impl GraphChoice {
    pub const fn keeps_graph(self) -> bool {
        matches!(self, Self::WithTrace | Self::GraphOnly)
    }

    /// True when the run collects the trace provenance and the timings.
    pub const fn traces(self) -> bool {
        matches!(self, Self::WithTrace)
    }

    /// Record signature-backed types and analysis dependency credits into
    /// `trace_provenance` when traces are kept, and drain the internal vectors
    /// from `results`. The assumed signature-backed types stay: an audit reads
    /// them from its base.
    pub(crate) fn finalize_trace(
        self,
        root: &std::path::Path,
        trace_provenance: &mut fallow_types::trace::TraceProvenance,
        results: &mut fallow_types::results::AnalysisResults,
    ) {
        let assumed: Vec<_> = results
            .signature_backed_types
            .iter()
            .filter(|kept| kept.assumed)
            .cloned()
            .collect();
        if self.traces() {
            trace_provenance.take_analysis_facts(root, results);
        } else {
            results.analysis_dependency_credits.clear();
            results.unread_sources = fallow_types::trace::UnreadSources::default();
        }
        results.signature_backed_types = assumed;
    }

    /// Collect per-file content hashes when the module graph is kept, or
    /// when the caller asks for the hashes alone.
    pub(crate) fn collect_file_hashes(
        self,
        modules: &[ModuleInfo],
        files: &[fallow_types::discover::DiscoveredFile],
    ) -> rustc_hash::FxHashMap<std::path::PathBuf, u64> {
        if self.keeps_graph() || matches!(self, Self::HashesOnly) {
            collect_file_hashes(modules, files)
        } else {
            rustc_hash::FxHashMap::default()
        }
    }
}

impl AnalysisSession {
    /// Build a session from a config and already discovered workspace metadata.
    pub(crate) fn from_config_with_workspaces(
        config: ResolvedConfig,
        workspaces: Vec<fallow_config::WorkspaceInfo>,
    ) -> Self {
        Self::from_project_config(
            crate::project_config::ProjectConfig {
                config,
                path: None,
                workspaces,
                workspace_diagnostics: Vec::new(),
                workspace_discovery_ms: Some(0.0),
                duplication: crate::project_config::DuplicationScope::SameAsSession,
            },
            None,
        )
    }

    /// Run dead-code analysis and keep the module graph, without the trace
    /// provenance and pipeline timings that
    /// [`Self::analyze_dead_code_with_artifacts`] also collects when it keeps
    /// the graph. `fallow fix` reads graph facts such as the named
    /// re-exports and needs no trace data.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or analysis fails.
    #[cfg(test)]
    pub(crate) fn analyze_dead_code_keeping_graph(
        &self,
    ) -> EngineResult<DeadCodeAnalysisArtifacts> {
        self.analyze_dead_code_with_reuse_artifacts(false, GraphChoice::GraphOnly, false)
            .map(SharedDeadCodeAnalysisArtifacts::into_owned)
    }

    /// Both combined and dead-code-only project runs use the same retention policy.
    pub(crate) fn project_dead_code(
        &self,
        options: &crate::project_analysis::ProjectAnalysisArtifactOptions,
    ) -> EngineResult<DeadCodeAnalysisArtifacts> {
        let graph = if options.retain_graph {
            GraphChoice::WithTrace
        } else if options.source_hashes == crate::project_analysis::SourceHashes::Always {
            GraphChoice::HashesOnly
        } else {
            GraphChoice::Drop
        };
        self.analyze_dead_code_with_reuse_artifacts(
            options.retain_complexity_artifacts,
            graph,
            options.retain_complexity_artifacts,
        )
        .map(SharedDeadCodeAnalysisArtifacts::into_owned)
    }

    /// Build the module graph of this session without the dead-code
    /// detectors. The graph has the reachability flags and the export
    /// references, and it uses the persisted graph cache of the session.
    ///
    /// # Errors
    ///
    /// Returns an error when the prelude fails or the caller cancels.
    pub(crate) fn build_module_graph(&self) -> EngineResult<RetainedModuleGraph> {
        Ok(self.build_query_artifacts(false)?.graph)
    }

    /// Build the module graph, resolved modules, and extracted module facts
    /// without running dead-code detectors or custom rules. Reuses the warm
    /// parse store and persisted graph cache.
    ///
    /// # Errors
    ///
    /// Returns an error when the prelude fails or the caller cancels.
    pub(crate) fn build_query_artifacts(
        &self,
        need_complexity: bool,
    ) -> EngineResult<QueryArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let SharedParsedModules { modules, .. } =
            self.parse_modules(need_complexity, self.cancellation.as_deref());
        self.ensure_not_cancelled("the module graph")?;
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude = core_backend::prepare_dead_code_backend_prelude(
            &read_scopes,
            &self.config,
            &self.discovery,
        )?;
        let entry_points = core_backend::discover_dead_code_entry_points(&prelude, &modules);
        let (resolved, graph, _rejection, _delta) =
            resolve_or_build_dead_code_graph(&prelude, &entry_points, &modules, false);
        prelude.finish();
        Ok(QueryArtifacts {
            graph: graph.graph,
            resolved: resolved.project.modules,
            modules,
        })
    }
}

/// Graph, resolution, and extraction artifacts retained for one read-only
/// [`crate::graph_queries::QueryIndex`] batch.
pub struct QueryArtifacts {
    pub graph: RetainedModuleGraph,
    pub resolved: Vec<fallow_graph::resolve::ResolvedModule>,
    pub modules: std::sync::Arc<[ModuleInfo]>,
}

/// Reuse the persisted module graph, or rebuild it and carry the reason the
/// persisted one was refused.
///
/// The reason is the third element rather than a discarded `Option`: a warm run
/// that paid for a multi-megabyte decode and reused none of it is the case the
/// perf table exists to explain, and every engine-backed command reaches the
/// pipeline through here.
fn resolve_or_build_dead_code_graph(
    prelude: &core_backend::DeadCodeBackendPrelude,
    entry_points: &core_backend::DeadCodeEntryPoints,
    modules: &[ModuleInfo],
    capture_delta: bool,
) -> (
    core_backend::DeadCodeResolvedModules,
    core_backend::DeadCodeGraphRun,
    Option<CacheRejection>,
    Option<core_backend::DeltaResolveState>,
) {
    let rejection =
        match core_backend::try_load_dead_code_graph_cache(prelude, entry_points, modules) {
            Ok((resolved, graph, graph_rejection)) => {
                return (resolved, graph, graph_rejection, None);
            }
            Err(rejection) => rejection,
        };

    let (mut resolved, delta) = if capture_delta {
        let (resolved, delta) =
            core_backend::resolve_dead_code_imports_capturing_delta(prelude, modules);
        (resolved, Some(delta))
    } else {
        (
            core_backend::resolve_dead_code_imports(prelude, modules),
            None,
        )
    };
    let graph =
        core_backend::build_dead_code_graph(prelude, &mut resolved.project, entry_points, modules);
    (resolved, graph, rejection, delta)
}

/// The entry points, the trace provenance and the module graph of one run.
pub struct EntryPointsAndGraph {
    pub entry_points: core_backend::DeadCodeEntryPoints,
    pub trace_provenance: fallow_types::trace::TraceProvenance,
    pub resolved: core_backend::DeadCodeResolvedModules,
    pub graph: core_backend::DeadCodeGraphRun,
    pub graph_cache_rejection: Option<CacheRejection>,
}

/// Discover the entry points, resolve the imports and build the module graph.
///
/// The import resolution does not read the entry points, and the entry-point
/// discovery does not read the resolved imports. Without a graph cache, the
/// two stages therefore run at the same time. The graph cache manifest
/// includes the entry points, so a run with a cache discovers them first.
///
/// The import resolution stays on the calling thread, because it records
/// workspace diagnostics.
///
/// # Errors
///
/// Returns the error of `stopped` when the caller cancels the run before the
/// module graph is built.
pub fn discover_entry_points_and_graph(
    config: &ResolvedConfig,
    prelude: &core_backend::DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
    retain_traces: bool,
    stopped: &dyn Fn(&str) -> EngineResult<()>,
) -> EngineResult<EntryPointsAndGraph> {
    discover_entry_points_and_graph_inner(config, prelude, modules, retain_traces, false, stopped)
        .map(|(out, _)| out)
}

/// Like [`discover_entry_points_and_graph`], also retaining
/// [`core_backend::DeltaResolveState`] when imports are resolved fresh.
pub fn discover_entry_points_and_graph_for_delta(
    config: &ResolvedConfig,
    prelude: &core_backend::DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
    retain_traces: bool,
    stopped: &dyn Fn(&str) -> EngineResult<()>,
) -> EngineResult<(EntryPointsAndGraph, Option<core_backend::DeltaResolveState>)> {
    discover_entry_points_and_graph_inner(config, prelude, modules, retain_traces, true, stopped)
}

fn discover_entry_points_and_graph_inner(
    config: &ResolvedConfig,
    prelude: &core_backend::DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
    retain_traces: bool,
    capture_delta: bool,
    stopped: &dyn Fn(&str) -> EngineResult<()>,
) -> EngineResult<(EntryPointsAndGraph, Option<core_backend::DeltaResolveState>)> {
    let provenance = |entry_points: &core_backend::DeadCodeEntryPoints| {
        if retain_traces {
            prelude.trace_provenance(modules, true, entry_points)
        } else {
            fallow_types::trace::TraceProvenance::default()
        }
    };
    let (mut out, delta_resolve) = if config.no_cache() {
        let entry_side = || {
            let entry_points = core_backend::discover_dead_code_entry_points(prelude, modules);
            let trace_provenance = provenance(&entry_points);
            (entry_points, trace_provenance)
        };
        let (side, (mut resolved, delta_resolve)) = run_beside(entry_side, || {
            if capture_delta {
                let (resolved, delta) =
                    core_backend::resolve_dead_code_imports_capturing_delta(prelude, modules);
                (resolved, Some(delta))
            } else {
                (
                    core_backend::resolve_dead_code_imports(prelude, modules),
                    None,
                )
            }
        });
        let (mut entry_points, trace_provenance) = side.unwrap_or_else(entry_side);
        entry_points.mark_beside_resolve_imports();
        stopped("graph construction")?;
        let graph = core_backend::build_dead_code_graph(
            prelude,
            &mut resolved.project,
            &entry_points,
            modules,
        );
        (
            EntryPointsAndGraph {
                entry_points,
                trace_provenance,
                resolved,
                graph,
                graph_cache_rejection: None,
            },
            delta_resolve,
        )
    } else {
        let entry_points = core_backend::discover_dead_code_entry_points(prelude, modules);
        stopped("import resolution and graph construction")?;
        let (trace_provenance, (resolved, graph, graph_cache_rejection, delta_resolve)) =
            if retain_traces {
                // The trace provenance reads only the prelude, the modules and the entry
                // points, so it runs beside the import resolution.
                let (trace_provenance, graph_run) = run_beside(
                    || provenance(&entry_points),
                    || {
                        resolve_or_build_dead_code_graph(
                            prelude,
                            &entry_points,
                            modules,
                            capture_delta,
                        )
                    },
                );
                (
                    trace_provenance.unwrap_or_else(|| provenance(&entry_points)),
                    graph_run,
                )
            } else {
                (
                    fallow_types::trace::TraceProvenance::default(),
                    resolve_or_build_dead_code_graph(
                        prelude,
                        &entry_points,
                        modules,
                        capture_delta,
                    ),
                )
            };
        (
            EntryPointsAndGraph {
                entry_points,
                trace_provenance,
                resolved,
                graph,
                graph_cache_rejection,
            },
            delta_resolve,
        )
    };
    // Only a dependency trace reads these credits.
    if retain_traces {
        prelude.push_runtime_trace_credits(
            &mut out.trace_provenance,
            modules,
            &out.entry_points,
            &out.resolved.project.modules,
            &out.graph,
        );
    }
    Ok((out, delta_resolve))
}

/// The content hash of each parsed file, by path.
pub fn collect_file_hashes(
    modules: &[ModuleInfo],
    files: &[fallow_types::discover::DiscoveredFile],
) -> rustc_hash::FxHashMap<std::path::PathBuf, u64> {
    modules
        .iter()
        .filter_map(|module| {
            files
                .get(module.file_id.0 as usize)
                .map(|file| (file.path.clone(), module.content_hash))
        })
        .collect()
}

pub fn finalize_pipeline_results(
    config: &ResolvedConfig,
    discovery: &crate::discover::AnalysisDiscovery,
    modules: &[ModuleInfo],
    resolved: &[fallow_graph::resolve::ResolvedModule],
    graph: &RetainedModuleGraph,
    results: &mut fallow_types::results::AnalysisResults,
) {
    results.shared_state =
        crate::shared_state::inventory(config, modules, resolved, graph.as_graph());
    if let Some(inventory) = &mut results.shared_state {
        inventory.complete &= modules.len() == discovery.files().len()
            && crate::shared_state::sources_complete(config, discovery);
    }
    // Stamp ids on the full set, before any filter removes a finding.
    crate::dead_code::stamp_finding_ids(results, &config.root);
    // Security ids too, so every surface reads the id this pipeline set.
    crate::security::stamp_security_finding_ids(results, &config.root);
    crate::dead_code::filter_configured_ignored_findings(results, config);
}

pub fn analyze_dead_code_with_parse_result_from_config(
    config: &ResolvedConfig,
    modules: &[ModuleInfo],
) -> EngineResult<DeadCodeAnalysisArtifacts> {
    let (workspaces, _diagnostics, workspaces_ms) =
        crate::project_config::collect_workspace_metadata(config)?;
    let discovery = crate::discover::prepare_analysis_discovery_with_workspaces(
        config,
        &workspaces,
        workspaces_ms,
    );
    let read_scopes = core_backend::begin_analysis_read_scopes();
    crate::session::run_engine_owned_dead_code_pipeline(
        crate::session::EngineDeadCodePipelineInput {
            read_scopes: &read_scopes,
            config,
            discovery: &discovery,
            prelude: None,
            modules: std::sync::Arc::from(modules),
            metrics: crate::session::reused_parse_metrics(),
            collect_usages: true,
            graph: GraphChoice::WithTrace,
            retain_modules: false,
            retain_files: false,
            cancellation: None,
        },
    )
    .map(SharedDeadCodeAnalysisArtifacts::into_owned)
}

#[cfg(test)]
mod tests {
    use fallow_config::ResolvedConfigFlags;
    use std::cell::RefCell;

    use super::discover_entry_points_and_graph;
    use crate::core_backend;
    use crate::session::{AnalysisSession, SharedParsedModules};

    /// A cancellation during the entry-point discovery stops the run before
    /// the module graph is built, with and without a graph cache. The stage
    /// name tells the caller where the run stopped.
    #[test]
    fn a_cancellation_stops_the_run_before_the_graph() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir(root.join("src")).expect("create source directory");
        std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n").expect("entry");
        let session = AnalysisSession::load_default(root);
        let SharedParsedModules { modules, .. } = session.parse_modules(false, None);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude = core_backend::prepare_dead_code_backend_prelude(
            &read_scopes,
            &session.config,
            &session.discovery,
        )
        .expect("prelude");

        for (no_cache, expected_stage) in [
            (true, "graph construction"),
            (false, "import resolution and graph construction"),
        ] {
            let mut config = session.config.clone();
            config.runtime = config
                .runtime
                .with_value(ResolvedConfigFlags::NO_CACHE, no_cache);
            let reached = RefCell::new(Vec::new());
            let stopped = |stage: &str| {
                reached.borrow_mut().push(stage.to_owned());
                Err(crate::EngineError::cancelled(stage))
            };
            let Err(error) =
                discover_entry_points_and_graph(&config, &prelude, &modules, false, &stopped)
            else {
                panic!("a cancelled run must not build the graph (no_cache: {no_cache})");
            };
            assert!(error.is_cancelled(), "unexpected error: {error}");
            assert_eq!(
                reached.into_inner(),
                [expected_stage],
                "no_cache: {no_cache}"
            );
        }
    }

    /// A run with a trace records the automatic JSX runtime credit. A run
    /// without a trace skips that step, because only the trace reads it.
    #[test]
    fn the_jsx_runtime_trace_credit_needs_a_trace_run() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir_all(root.join("src/app")).expect("create source directory");
        std::fs::write(
            root.join("package.json"),
            r#"{ "name": "probe", "private": true, "dependencies": { "next": "^15.0.0", "react": "^19.0.0" } }"#,
        )
        .expect("manifest");
        std::fs::write(
            root.join("src/app/page.tsx"),
            "export default function Page() { return <div/>; }\n",
        )
        .expect("page");
        let session = AnalysisSession::load_default(root);
        let SharedParsedModules { modules, .. } = session.parse_modules(false, None);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude = core_backend::prepare_dead_code_backend_prelude(
            &read_scopes,
            &session.config,
            &session.discovery,
        )
        .expect("prelude");

        for retain_traces in [true, false] {
            let run = discover_entry_points_and_graph(
                &session.config,
                &prelude,
                &modules,
                retain_traces,
                &|_| Ok(()),
            )
            .expect("an uncancelled run builds the graph");
            let credit = run
                .trace_provenance
                .tooling_credit("react")
                .map(|credit| credit.reason);
            let expected = retain_traces.then(|| "jsx-runtime".to_owned());
            assert_eq!(credit, expected, "retain_traces: {retain_traces}");
        }
    }

    /// Without a graph cache, the entry-point stage runs beside the import
    /// resolution, and the timings say so. With a cache, it runs first.
    #[test]
    fn the_entry_point_spans_say_when_the_stage_ran_beside_the_resolution() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir(root.join("src")).expect("create source directory");
        std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n").expect("entry");
        let session = AnalysisSession::load_default(root);
        let SharedParsedModules { modules, .. } = session.parse_modules(false, None);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude = core_backend::prepare_dead_code_backend_prelude(
            &read_scopes,
            &session.config,
            &session.discovery,
        )
        .expect("prelude");

        for no_cache in [true, false] {
            let mut config = session.config.clone();
            config.runtime = config
                .runtime
                .with_value(ResolvedConfigFlags::NO_CACHE, no_cache);
            let run =
                discover_entry_points_and_graph(&config, &prelude, &modules, false, &|_| Ok(()))
                    .expect("an uncancelled run builds the graph");
            assert_eq!(
                run.entry_points.spans().beside_resolve_imports,
                no_cache,
                "no_cache: {no_cache}"
            );
        }
    }

    /// A run without traces skips trace provenance collection, including
    /// config export provenance and entry scripts, in both cached and
    /// uncached modes.
    #[test]
    fn non_trace_runs_skip_trace_provenance() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir_all(root.join("src")).expect("create source directory");
        std::fs::write(
            root.join("package.json"),
            r#"{ "name": "probe", "private": true, "scripts": { "start": "node src/index.ts" }, "devDependencies": { "vitest": "^3.0.0" } }"#,
        )
        .expect("manifest");
        std::fs::write(root.join("vitest.config.ts"), "export default {};\n").expect("config");
        std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n").expect("entry");
        let session = AnalysisSession::load_default(root);
        let SharedParsedModules { modules, .. } = session.parse_modules(false, None);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let prelude = core_backend::prepare_dead_code_backend_prelude(
            &read_scopes,
            &session.config,
            &session.discovery,
        )
        .expect("prelude");
        let config_rel = std::path::Path::new("vitest.config.ts");
        let entry_rel = std::path::Path::new("src/index.ts");

        for no_cache in [true, false] {
            let mut config = session.config.clone();
            config.runtime = config
                .runtime
                .with_value(ResolvedConfigFlags::NO_CACHE, no_cache);
            let without_trace =
                discover_entry_points_and_graph(&config, &prelude, &modules, false, &|_| Ok(()))
                    .expect("non-trace run succeeds");
            assert!(
                without_trace
                    .trace_provenance
                    .export_credits(config_rel, "default")
                    .is_empty(),
                "non-trace run must not build export credit provenance (no_cache: {no_cache})"
            );
            assert!(
                without_trace
                    .trace_provenance
                    .entry_script(entry_rel)
                    .is_none(),
                "non-trace run must not record entry scripts (no_cache: {no_cache})"
            );

            let with_trace =
                discover_entry_points_and_graph(&config, &prelude, &modules, true, &|_| Ok(()))
                    .expect("trace run succeeds");
            assert!(
                !with_trace
                    .trace_provenance
                    .export_credits(config_rel, "default")
                    .is_empty(),
                "trace run must record export credit provenance (no_cache: {no_cache})"
            );
            assert_eq!(
                with_trace.trace_provenance.entry_script(entry_rel),
                Some("start"),
                "trace run must record entry script (no_cache: {no_cache})"
            );
        }
    }

    /// Dropping the graph also skips collecting per-file hashes, while
    /// keeping the graph (`GraphChoice::GraphOnly`) still collects them.
    #[test]
    fn graph_retention_collects_hashes_by_default() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::create_dir_all(root.join("src")).expect("create source directory");
        std::fs::write(
            root.join("package.json"),
            r#"{ "name": "probe", "private": true, "scripts": { "start": "node src/index.ts" } }"#,
        )
        .expect("manifest");
        std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n").expect("entry");
        let session = AnalysisSession::load_default(root);
        let entry_rel = std::path::Path::new("src/index.ts");

        let dropped = session
            .analyze_dead_code_with_artifacts(false, false)
            .expect("drop run succeeds");
        assert!(dropped.file_hashes.is_empty());
        assert!(dropped.trace_provenance.entry_script(entry_rel).is_none());
        assert!(dropped.results.signature_backed_types.is_empty());

        let graph_only = session
            .analyze_dead_code_keeping_graph()
            .expect("graph-only run succeeds");
        assert!(
            graph_only
                .file_hashes
                .keys()
                .any(|path| path.ends_with("src/index.ts"))
        );
        assert!(
            graph_only
                .trace_provenance
                .entry_script(entry_rel)
                .is_none()
        );
        assert!(graph_only.results.signature_backed_types.is_empty());
    }
}
