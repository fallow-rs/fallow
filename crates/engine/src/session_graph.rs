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
}

impl AnalysisSession {
    /// Run dead-code analysis and keep the module graph, without the trace
    /// provenance and pipeline timings that
    /// [`Self::analyze_dead_code_with_artifacts`] also collects when it keeps
    /// the graph. `fallow fix` reads graph facts such as the named
    /// re-exports and needs no trace data.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or analysis fails.
    pub fn analyze_dead_code_keeping_graph(&self) -> EngineResult<DeadCodeAnalysisArtifacts> {
        self.analyze_dead_code_with_reuse_artifacts(false, GraphChoice::GraphOnly, false)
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
        self.ensure_not_cancelled("parsing")?;
        let SharedParsedModules { modules, .. } =
            self.parse_modules(false, self.cancellation.as_deref());
        self.ensure_not_cancelled("the module graph")?;
        let prelude =
            core_backend::prepare_dead_code_backend_prelude(&self.config, &self.discovery)?;
        let entry_points = core_backend::discover_dead_code_entry_points(&prelude);
        let (_resolved, graph, _rejection) =
            resolve_or_build_dead_code_graph(&prelude, &entry_points, &modules);
        prelude.finish();
        Ok(graph.graph)
    }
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
) -> (
    core_backend::DeadCodeResolvedModules,
    core_backend::DeadCodeGraphRun,
    Option<CacheRejection>,
) {
    let rejection =
        match core_backend::try_load_dead_code_graph_cache(prelude, entry_points, modules) {
            Ok(reused) => return reused,
            Err(rejection) => rejection,
        };

    let mut resolved = core_backend::resolve_dead_code_imports(prelude, modules);
    let graph =
        core_backend::build_dead_code_graph(prelude, &mut resolved.project, entry_points, modules);
    (resolved, graph, rejection)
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
    let provenance = |entry_points: &core_backend::DeadCodeEntryPoints| {
        prelude.trace_provenance(modules, retain_traces, entry_points)
    };
    let mut out = if config.no_cache {
        let entry_side = || {
            let entry_points = core_backend::discover_dead_code_entry_points(prelude);
            let trace_provenance = provenance(&entry_points);
            (entry_points, trace_provenance)
        };
        let (side, mut resolved) = run_beside(entry_side, || {
            core_backend::resolve_dead_code_imports(prelude, modules)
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
        EntryPointsAndGraph {
            entry_points,
            trace_provenance,
            resolved,
            graph,
            graph_cache_rejection: None,
        }
    } else {
        let entry_points = core_backend::discover_dead_code_entry_points(prelude);
        stopped("import resolution and graph construction")?;
        // The trace provenance reads only the prelude, the modules and the entry
        // points, so it runs beside the import resolution.
        let (trace_provenance, (resolved, graph, graph_cache_rejection)) = run_beside(
            || provenance(&entry_points),
            || resolve_or_build_dead_code_graph(prelude, &entry_points, modules),
        );
        EntryPointsAndGraph {
            trace_provenance: trace_provenance.unwrap_or_else(|| provenance(&entry_points)),
            entry_points,
            resolved,
            graph,
            graph_cache_rejection,
        }
    };
    // Only a dependency trace reads these credits.
    if retain_traces {
        prelude.push_jsx_runtime_trace_credits(
            &mut out.trace_provenance,
            modules,
            &out.entry_points,
            &out.resolved.project.modules,
        );
    }
    Ok(out)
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

#[cfg(test)]
mod tests {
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
        let prelude =
            core_backend::prepare_dead_code_backend_prelude(&session.config, &session.discovery)
                .expect("prelude");

        for (no_cache, expected_stage) in [
            (true, "graph construction"),
            (false, "import resolution and graph construction"),
        ] {
            let mut config = session.config.clone();
            config.no_cache = no_cache;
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
        let prelude =
            core_backend::prepare_dead_code_backend_prelude(&session.config, &session.discovery)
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
        let prelude =
            core_backend::prepare_dead_code_backend_prelude(&session.config, &session.discovery)
                .expect("prelude");

        for no_cache in [true, false] {
            let mut config = session.config.clone();
            config.no_cache = no_cache;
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
}
