//! Internal adapter over the current `fallow-core` backend.
//!
//! New engine code should call this module instead of reaching into
//! `fallow-core` directly. The goal is to keep core-backed orchestration
//! contained while the engine-owned contracts continue to stabilize.

use fallow_config::{
    ExternalPluginDef, PackageJson, ResolvedConfig, WorkspaceDiagnostic, WorkspaceInfo,
};
use fallow_types::cache_rejection::{CacheRejection, GraphCacheSkip};
use fallow_types::trace::{PipelineCounters, PipelineTimings};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::{
    EngineResult,
    discover::{AnalysisDiscovery, DiscoveredFile, EntryPoint, HiddenDirScope},
    engine_error,
    module_graph::RetainedModuleGraph,
    results::AnalysisResults,
    source::ModuleInfo,
};

// External-plugin dry-run primitives surfaced through the engine boundary for
// the CLI's `plugin-check` command (read-only; no analysis pipeline).
pub use fallow_core::plugins::manifest_entries::{
    CheckWarning, ManifestResult, RuleReport, WarningKind, check_manifest_entries,
};
pub use fallow_core::plugins::registry::builtin_config_lookup;
pub use fallow_core::plugins::registry::builtin_config_patterns;
pub use fallow_core::plugins::registry::builtin_plugin_names;
pub use fallow_core::plugins::registry::is_external_plugin_active;
pub use fallow_core::plugins::registry::workspace_activation_dependencies;
pub use fallow_core::plugins::types_package_target;
pub use fallow_core::plugins::{has_shared_tsconfig_packages, is_shared_config_candidate};

// Discovery vocabulary owned by the surviving core walk, re-exported so the
// engine boundary keeps one definition per constant.
pub use fallow_core::analyze::removed_member_exemptions;
pub use fallow_core::analyze::runtime_cycles;
pub use fallow_core::analyze::{EnumMemberTarget, enum_member_readers};
pub use fallow_core::discover::ALLOWED_HIDDEN_DIRS;
pub use fallow_core::discover::PRODUCTION_EXCLUDE_PATTERNS;
pub use fallow_core::discover::SOURCE_EXTENSIONS;
pub use fallow_core::test_side::TestSideMatcher;
pub use fallow_core::workflow_paths::read_workflow_files;
pub use fallow_core::workflow_paths::runtime_imports;

pub use fallow_core::ProgressReporter;
pub use fallow_core::discover::ListingScope;
pub use fallow_core::set_progress_factory;

/// Open a fresh directory-listing scope for one top-level CLI run.
pub fn open_listing_scope() -> ListingScope {
    ListingScope::open()
}

/// The caches of file system reads that one analysis run keeps open.
///
/// Each prelude function takes a reference to this value. A stage below the
/// prelude joins the listing scope that is open in the process, which can
/// belong to another analysis. Without a scope of its own, a run then reads a
/// file as absent that the user created after the other analysis started
/// (#6957).
pub struct AnalysisReadScopes {
    _manifests: fallow_config::ManifestReadPass,
    _listings: ListingScope,
    _canonical_dirs: fallow_io::canonical_cache::CanonicalDirPass,
}

/// Begin a manifest read pass, a directory-listing scope and a canonical
/// directory pass for an analysis run.
///
/// Inside a CLI snapshot pass this joins the active scopes. Outside a
/// snapshot pass it opens a fresh epoch so overlapping runs see fresh
/// listings and fresh symlink targets. It also clears the project scope
/// bases, and with them each path that a thread resolved for an earlier run.
///
/// A scope base comes from canonical directories, and a listing comes from a
/// scope base. So the caches start in that order, and no new entry holds a
/// result of an earlier run.
pub fn begin_analysis_read_scopes() -> AnalysisReadScopes {
    let canonical_dirs = fallow_config::begin_analysis_canonical_dirs();
    let listings = if fallow_config::is_snapshot_manifest_read_pass_active() {
        ListingScope::enter()
    } else {
        fallow_config::clear_project_scope_bases();
        ListingScope::open()
    };
    AnalysisReadScopes {
        _canonical_dirs: canonical_dirs,
        _listings: listings,
        _manifests: fallow_config::begin_manifest_read_pass(),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ParseMetrics {
    pub parse_ms: f64,
    pub cache_ms: f64,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub parse_cpu_ms: f64,
    /// Why the persisted parse cache was not reused, when it was not.
    pub cache_rejection: Option<CacheRejection>,
    /// Source files whose bytes the parse stage read.
    pub files_read: u64,
    /// Source bytes the parse stage read.
    pub source_bytes_read: u64,
    /// Parse cache bytes read from disk.
    pub parse_cache_bytes_read: u64,
    /// Source bytes that the CSS comment mask read during the parse.
    pub css_masked_bytes: u64,
    /// The part of `parse_ms` that reads and decodes the parse cache.
    pub parse_cache_load_ms: f64,
}

pub use fallow_core::OwnedDeadCodePreludeParts;
pub use fallow_graph::resolve::DeltaResolveState;

pub struct DeadCodeBackendPrelude<'a> {
    inner: fallow_core::DeadCodeBackendPrelude<'a>,
    root: &'a Path,
}

impl DeadCodeBackendPrelude<'_> {
    pub fn into_owned_parts(self) -> OwnedDeadCodePreludeParts {
        self.inner.into_owned_parts()
    }
}

pub fn prelude_from_owned_parts<'a>(
    _scopes: &AnalysisReadScopes,
    config: &'a ResolvedConfig,
    parts: OwnedDeadCodePreludeParts,
) -> DeadCodeBackendPrelude<'a> {
    DeadCodeBackendPrelude {
        inner: parts.into_prelude(config),
        root: &config.root,
    }
}

#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "timings are all milliseconds; the _ms suffix is the unit"
)]
pub struct DeadCodePreludeTimings {
    pub discover_ms: f64,
    pub workspaces_ms: f64,
    pub plugins_ms: f64,
    pub scripts_ms: f64,
}

pub struct DeadCodeEntryPoints {
    inner: fallow_core::DeadCodeEntryPoints,
    beside_resolve_imports: bool,
}

impl DeadCodeEntryPoints {
    pub fn count(&self) -> usize {
        self.inner.count()
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.inner.elapsed_ms()
    }

    pub fn spans(&self) -> fallow_types::trace::EntryPointSpans {
        fallow_types::trace::EntryPointSpans {
            beside_resolve_imports: self.beside_resolve_imports,
            ..self.inner.spans()
        }
    }

    /// Record that the discovery ran at the same time as the import
    /// resolution, so that the two stage times overlap.
    pub fn mark_beside_resolve_imports(&mut self) {
        self.beside_resolve_imports = true;
    }

    /// Every entry point the analysis uses, deduplicated.
    pub fn all(&self) -> &[EntryPoint] {
        self.inner.all()
    }

    /// Files excluded by production-mode support-only rules.
    pub fn production_excluded(&self) -> &[PathBuf] {
        self.inner.production_excluded()
    }
}

pub struct DeadCodeResolvedModules {
    pub project: fallow_graph::resolve::ResolvedProject,
    pub elapsed_ms: f64,
}

pub struct DeadCodeGraphRun {
    pub graph: RetainedModuleGraph,
    pub elapsed_ms: f64,
    /// Why this run stored no graph cache, when it did not.
    pub graph_skip: Option<GraphCacheSkip>,
}

pub struct DeadCodeDetectorRun {
    pub results: AnalysisResults,
    pub elapsed_ms: f64,
}

impl DeadCodeBackendPrelude<'_> {
    pub fn timings(&self) -> DeadCodePreludeTimings {
        let timings = self.inner.timings();
        DeadCodePreludeTimings {
            discover_ms: timings.discover_ms,
            workspaces_ms: timings.workspaces_ms,
            plugins_ms: timings.plugins_ms,
            scripts_ms: timings.scripts_ms,
        }
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.inner.elapsed_ms()
    }

    pub fn script_used_packages(&self) -> FxHashSet<String> {
        self.inner.script_used_packages()
    }

    pub fn has_virtual_module_providers(&self) -> bool {
        !self
            .inner
            .plugin_result()
            .virtual_module_providers
            .is_empty()
    }

    /// The trace provenance of the run, with the package.json script of each
    /// script entry point in `entry_points`.
    pub fn trace_provenance(
        &self,
        modules: &[fallow_types::extract::ModuleInfo],
        retain_graph: bool,
        entry_points: &DeadCodeEntryPoints,
    ) -> fallow_types::trace::TraceProvenance {
        let mut provenance = self.inner.trace_provenance(modules, retain_graph);
        provenance.push_entry_scripts(self.root, entry_points.all());
        provenance
    }

    /// Record the component and automatic JSX runtime credits using the same
    /// production exclusion set as the unused-dependency report (issue #5738).
    pub fn push_runtime_trace_credits(
        &self,
        provenance: &mut fallow_types::trace::TraceProvenance,
        modules: &[fallow_types::extract::ModuleInfo],
        entry_points: &DeadCodeEntryPoints,
        resolved: &[fallow_graph::resolve::ResolvedModule],
        graph: &DeadCodeGraphRun,
    ) {
        self.inner.push_runtime_trace_credits(
            provenance,
            modules,
            &entry_points.inner,
            resolved,
            graph.graph.as_graph(),
        );
    }

    /// Whether the entry points of the project depend on its parsed modules.
    pub fn entry_points_need_modules(&self) -> bool {
        !self.inner.plugin_result().marked_files.is_empty()
    }

    /// The plugin stage's result, as the analysis sees it.
    pub fn plugin_result(&self) -> BackendAggregatedPluginResult {
        BackendAggregatedPluginResult::from_core(self.inner.plugin_result().clone())
    }

    pub fn finish(&self) {
        self.inner.finish();
    }
}

/// Run the shared core discovery walk with engine-owned hidden-dir scopes.
///
/// The core walk is the single implementation: it derives the config-candidate
/// basename set live from the plugin registry, so discovery can never drift
/// behind a new plugin's config patterns.
pub fn discover_files_and_config_candidates(
    config: &ResolvedConfig,
    additional_hidden_dir_scopes: &[HiddenDirScope],
) -> (Vec<DiscoveredFile>, Vec<PathBuf>) {
    let discovered = discover_files_config_candidates_and_diagnostics(
        config,
        additional_hidden_dir_scopes,
        &BinScripts::default(),
    );
    (discovered.files, discovered.config_candidates)
}

/// Source files, config candidates, and the source-discovery diagnostics of
/// one walk, re-exported so engine modules never name the core type directly.
pub use fallow_core::discover::DiscoveredSources;
pub use fallow_core::discover::ProductionExcludedSources;
pub use fallow_core::discover::filter_production_excluded_sources;

/// Extensionless package `bin` scripts that source discovery admits.
pub use fallow_core::discover::BinScripts;

/// The same walk, keeping the source-discovery diagnostics it produced so a
/// session can carry its own snapshot instead of reading the run registry
/// a concurrent walk may already have replaced (issue #2366).
pub fn discover_files_config_candidates_and_diagnostics(
    config: &ResolvedConfig,
    additional_hidden_dir_scopes: &[HiddenDirScope],
    bin_scripts: &BinScripts,
) -> DiscoveredSources {
    let scopes = additional_hidden_dir_scopes
        .iter()
        .map(|scope| {
            fallow_core::discover::HiddenDirScope::with_match_mode(
                scope.root().to_path_buf(),
                scope.dirs().to_vec(),
                match scope.match_mode() {
                    crate::discover::HiddenDirMatch::AnyDepth => {
                        fallow_core::discover::HiddenDirMatch::AnyDepth
                    }
                    crate::discover::HiddenDirMatch::ExactPath => {
                        fallow_core::discover::HiddenDirMatch::ExactPath
                    }
                },
            )
        })
        .collect::<Vec<_>>();
    fallow_core::discover::discover_files_config_candidates_and_diagnostics(
        config,
        &scopes,
        bin_scripts,
    )
}

/// Whether a package name is a platform built-in (Node.js, Bun, Deno and
/// others), such as `node:fs` or `fs`.
pub fn is_builtin_module(name: &str) -> bool {
    fallow_core::analyze::is_builtin_module(name)
}

/// The used packages that list `package_name` as a peer dependency, required
/// or optional, via the shared unused-dependency implementation. The root
/// closure and each workspace closure run as in the unused-dependency check.
pub fn peer_dependency_hosts(
    graph: &crate::graph::ModuleGraph,
    root: &Path,
    workspace_roots: &[&Path],
    ignore_patterns: &fallow_config::IgnorePatternSet,
    package_name: &str,
    extra_seeds: &fallow_types::trace::PeerClosureSeeds,
) -> Vec<String> {
    fallow_core::analyze::peer_dependency_hosts(
        graph,
        root,
        workspace_roots,
        ignore_patterns,
        package_name,
        extra_seeds,
    )
}

/// Discover the root and workspace package entry points via the shared core
/// implementation.
///
/// Entry-point discovery has one implementation, in fallow-core, so the
/// analysis pipeline and list inventory can never drift apart.
pub fn discover_entry_points(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> Vec<EntryPoint> {
    fallow_core::discover::discover_entry_points(config, files, workspaces)
}

/// Discover plugin-derived entry points via the shared core implementation.
pub fn discover_plugin_entry_points(
    plugin_result: &BackendAggregatedPluginResult,
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> Vec<EntryPoint> {
    fallow_core::discover::discover_plugin_entry_points(
        &plugin_result.inner,
        config,
        files,
        workspaces,
    )
}

pub fn prepare_dead_code_backend_prelude<'a>(
    _scopes: &AnalysisReadScopes,
    config: &'a ResolvedConfig,
    discovery: &'a AnalysisDiscovery,
) -> EngineResult<DeadCodeBackendPrelude<'a>> {
    fallow_core::prepare_dead_code_backend_prelude(config, core_discovery(discovery))
        .map(|inner| finish_prelude(inner, config, discovery))
        .map_err(engine_error)
}

/// Prepare the same prelude as [`prepare_dead_code_backend_prelude`], with
/// the script stage beside plugin detection.
pub fn prepare_dead_code_backend_prelude_beside<'a>(
    _scopes: &AnalysisReadScopes,
    config: &'a ResolvedConfig,
    discovery: &'a AnalysisDiscovery,
) -> EngineResult<DeadCodeBackendPrelude<'a>> {
    fallow_core::prepare_dead_code_backend_prelude_beside(
        config,
        core_discovery(discovery),
        &|side, main| {
            crate::run_beside::run_beside(side, main);
        },
    )
    .map(|inner| finish_prelude(inner, config, discovery))
    .map_err(engine_error)
}

/// Adds the default test files of `mutation.runner` when the run asks for
/// them and the project has no file that a test runner executes. Production
/// mode excludes the tests on purpose, so it gets no default.
fn finish_prelude<'a>(
    mut inner: fallow_core::DeadCodeBackendPrelude<'a>,
    config: &'a ResolvedConfig,
    discovery: &AnalysisDiscovery,
) -> DeadCodeBackendPrelude<'a> {
    let wants_defaults = config
        .runtime
        .contains(fallow_config::ResolvedConfigFlags::DEFAULT_TEST_FILES)
        && config.mutation.runner != fallow_config::MutationRunner::Auto
        && !config.production();
    if wants_defaults {
        let includes = BackendTestIncludes {
            inner: inner.plugin_result().test_includes(),
        };
        let has_test_file = discovery.files().iter().any(|file| {
            let path = crate::module_graph::relative_key_path(&file.path, &config.root);
            includes.selects(&path) && crate::runner_entry::runs_as_test(&path)
        });
        if !has_test_file {
            inner.add_default_test_files();
        }
    }
    DeadCodeBackendPrelude {
        inner,
        root: &config.root,
    }
}

fn core_discovery(discovery: &AnalysisDiscovery) -> fallow_core::AnalysisDiscovery {
    fallow_core::AnalysisDiscovery::from_parts(
        discovery.files().to_vec(),
        discovery.workspaces().to_vec(),
        discovery.root_pkg().cloned(),
        discovery.config_candidates().to_vec(),
        discovery.discover_ms(),
        discovery.workspaces_ms(),
    )
    .with_symlinks(discovery.symlinks().clone())
    .with_source_diagnostics(discovery.source_diagnostics().to_vec())
}

pub fn discover_dead_code_entry_points(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[fallow_types::extract::ModuleInfo],
) -> DeadCodeEntryPoints {
    DeadCodeEntryPoints {
        inner: fallow_core::discover_dead_code_entry_points(&prelude.inner, modules),
        beside_resolve_imports: false,
    }
}

/// Try to reuse the persisted module graph, naming why it was refused.
///
/// # Errors
///
/// `Err(Some(reason))` is the refusal the perf table reports; `Err(None)` means
/// the run disabled caching, so there was nothing to refuse.
///
/// The third `Ok` element names why the persisted graph was not reused, for a
/// run that restored the resolver payload and built the graph again.
pub fn try_load_dead_code_graph_cache(
    prelude: &DeadCodeBackendPrelude<'_>,
    entry_points: &DeadCodeEntryPoints,
    modules: &[ModuleInfo],
) -> Result<
    (
        DeadCodeResolvedModules,
        DeadCodeGraphRun,
        Option<CacheRejection>,
    ),
    Option<CacheRejection>,
> {
    fallow_core::try_load_dead_code_graph_cache(&prelude.inner, &entry_points.inner, modules).map(
        |(resolved, graph)| {
            (
                DeadCodeResolvedModules {
                    project: resolved.project,
                    elapsed_ms: resolved.elapsed_ms,
                },
                DeadCodeGraphRun {
                    graph: RetainedModuleGraph::from(graph.graph),
                    elapsed_ms: graph.elapsed_ms,
                    graph_skip: graph.graph_skip,
                },
                graph.graph_rejection,
            )
        },
    )
}

pub fn resolve_dead_code_imports(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
) -> DeadCodeResolvedModules {
    let resolved = fallow_core::resolve_dead_code_imports(&prelude.inner, modules);
    DeadCodeResolvedModules {
        project: resolved.project,
        elapsed_ms: resolved.elapsed_ms,
    }
}

pub fn resolve_dead_code_subset_imports(
    prelude: &DeadCodeBackendPrelude<'_>,
    subset_modules: &[ModuleInfo],
) -> DeadCodeResolvedModules {
    let resolved = fallow_core::resolve_dead_code_subset_imports(&prelude.inner, subset_modules);
    DeadCodeResolvedModules {
        project: resolved.project,
        elapsed_ms: resolved.elapsed_ms,
    }
}

pub fn can_reuse_production_resolutions(
    prod: &DeadCodeBackendPrelude<'_>,
    scan: &DeadCodeBackendPrelude<'_>,
    extra_files: &[DiscoveredFile],
) -> bool {
    fallow_core::can_reuse_production_resolutions(&prod.inner, &scan.inner, extra_files)
}

pub fn resolve_dead_code_imports_capturing_delta(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
) -> (DeadCodeResolvedModules, DeltaResolveState) {
    let (resolved, delta) =
        fallow_core::resolve_dead_code_imports_capturing_delta(&prelude.inner, modules);
    (
        DeadCodeResolvedModules {
            project: resolved.project,
            elapsed_ms: resolved.elapsed_ms,
        },
        delta,
    )
}

pub fn resolve_dead_code_delta_imports(
    prelude: &DeadCodeBackendPrelude<'_>,
    modules: &[ModuleInfo],
    delta: DeltaResolveState,
    changed_indices: &[usize],
) -> DeadCodeResolvedModules {
    let resolved = fallow_core::resolve_dead_code_delta_imports(
        &prelude.inner,
        modules,
        delta,
        changed_indices,
    );
    DeadCodeResolvedModules {
        project: resolved.project,
        elapsed_ms: resolved.elapsed_ms,
    }
}

pub fn build_dead_code_graph(
    prelude: &DeadCodeBackendPrelude<'_>,
    project: &mut fallow_graph::resolve::ResolvedProject,
    entry_points: &DeadCodeEntryPoints,
    modules: &[ModuleInfo],
) -> DeadCodeGraphRun {
    let graph =
        fallow_core::build_dead_code_graph(&prelude.inner, project, &entry_points.inner, modules);
    DeadCodeGraphRun {
        graph: RetainedModuleGraph::from(graph.graph),
        elapsed_ms: graph.elapsed_ms,
        graph_skip: graph.graph_skip,
    }
}

pub fn build_dead_code_graph_without_cache(
    prelude: &DeadCodeBackendPrelude<'_>,
    project: &mut fallow_graph::resolve::ResolvedProject,
    entry_points: &DeadCodeEntryPoints,
    modules: &[ModuleInfo],
) -> DeadCodeGraphRun {
    let graph = fallow_core::build_dead_code_graph_without_cache(
        &prelude.inner,
        project,
        &entry_points.inner,
        modules,
    );
    DeadCodeGraphRun {
        graph: RetainedModuleGraph::from(graph.graph),
        elapsed_ms: graph.elapsed_ms,
        graph_skip: graph.graph_skip,
    }
}

pub use fallow_core::RawCustomPolicyFinding;

#[derive(Default)]
pub struct DetectorRunOptions<'a> {
    pub collect_usages: bool,
    pub cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Source text by absolute path that replaces the file on disk.
    pub source_overrides: Option<&'a FxHashMap<PathBuf, String>>,
}

impl<'a> DetectorRunOptions<'a> {
    #[must_use]
    pub const fn new(
        collect_usages: bool,
        cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Self {
        Self {
            collect_usages,
            cancellation,
            source_overrides: None,
        }
    }

    /// Give the detectors `overrides` instead of the files on disk.
    #[must_use]
    pub const fn with_source_overrides(
        mut self,
        overrides: &'a FxHashMap<PathBuf, String>,
    ) -> Self {
        self.source_overrides = Some(overrides);
        self
    }
}

pub fn run_dead_code_detectors(
    prelude: &DeadCodeBackendPrelude<'_>,
    graph: &RetainedModuleGraph,
    resolved: &[fallow_graph::resolve::ResolvedModule],
    modules: &[ModuleInfo],
    entry_points: &DeadCodeEntryPoints,
    options: DetectorRunOptions<'_>,
) -> crate::EngineResult<DeadCodeDetectorRun> {
    let custom_findings = crate::custom_rules::run_custom_rules(
        prelude.inner.config(),
        graph.as_graph(),
        resolved,
        modules,
        prelude.inner.workspaces(),
        options.cancellation,
    )?;
    let detector = fallow_core::run_dead_code_detectors(
        &prelude.inner,
        graph.as_graph(),
        resolved,
        modules,
        &entry_points.inner,
        fallow_core::DeadCodeDetectorOptions {
            collect_usages: options.collect_usages,
            custom_findings: &custom_findings,
            source_overrides: options.source_overrides,
        },
    );
    Ok(DeadCodeDetectorRun {
        results: detector.results,
        elapsed_ms: detector.elapsed_ms,
    })
}

pub struct EngineDeadCodePipelineProfile {
    pub timings: Option<PipelineTimings>,
}

#[derive(Clone, Copy)]
pub struct DeadCodePipelineProfileInput<'a> {
    pub retain_timings: bool,
    pub prelude: &'a DeadCodeBackendPrelude<'a>,
    pub prelude_timings: DeadCodePreludeTimings,
    pub parse_metrics: ParseMetrics,
    pub module_count: usize,
    pub entry_points: &'a DeadCodeEntryPoints,
    pub resolved: &'a DeadCodeResolvedModules,
    pub graph: &'a DeadCodeGraphRun,
    pub detector: &'a DeadCodeDetectorRun,
    pub file_count: usize,
    pub workspace_count: usize,
    /// Why the persisted module graph was not reused, when it was not.
    pub graph_cache_rejection: Option<CacheRejection>,
    /// Time spent running the production test-side import scan, when it ran.
    pub test_side_scan_ms: Option<f64>,
}

pub fn dead_code_pipeline_profile(
    input: DeadCodePipelineProfileInput<'_>,
) -> EngineDeadCodePipelineProfile {
    let DeadCodePipelineProfileInput {
        retain_timings,
        prelude,
        prelude_timings,
        parse_metrics,
        module_count,
        entry_points,
        resolved,
        graph,
        detector,
        file_count,
        workspace_count,
        graph_cache_rejection,
        test_side_scan_ms,
    } = input;
    EngineDeadCodePipelineProfile {
        timings: retain_timings.then_some(PipelineTimings {
            discover_files_ms: prelude_timings.discover_ms,
            file_count,
            workspaces_ms: prelude_timings.workspaces_ms,
            workspace_count,
            plugins_ms: prelude_timings.plugins_ms,
            script_analysis_ms: prelude_timings.scripts_ms,
            parse_extract_ms: parse_metrics.parse_ms,
            parse_cpu_ms: parse_metrics.parse_cpu_ms,
            parse_cache_load_ms: parse_metrics.parse_cache_load_ms,
            module_count,
            cache_hits: parse_metrics.cache_hits,
            cache_misses: parse_metrics.cache_misses,
            cache_rejection: parse_metrics.cache_rejection,
            graph_cache_rejection,
            graph_cache_skip: graph.graph_skip.clone(),
            cache_update_ms: parse_metrics.cache_ms,
            entry_points_ms: entry_points.elapsed_ms(),
            entry_point_spans: entry_points.spans(),
            entry_point_count: entry_points.count(),
            resolve_imports_ms: resolved.elapsed_ms,
            build_graph_ms: graph.elapsed_ms,
            analyze_ms: detector.elapsed_ms,
            test_side_scan_ms,
            duplication_ms: None,
            total_ms: prelude.elapsed_ms(),
            counters: pipeline_counters(&parse_metrics, &resolved.project.work),
        }),
    }
}

fn pipeline_counters(
    parse: &ParseMetrics,
    resolve: &fallow_graph::resolve::ResolveWork,
) -> PipelineCounters {
    PipelineCounters {
        files_read: parse.files_read,
        source_bytes_read: parse.source_bytes_read,
        parse_cache_bytes_read: parse.parse_cache_bytes_read,
        css_masked_bytes: parse.css_masked_bytes,
        resolve_specifier_calls: resolve.specifier_calls,
        unique_specifiers: resolve.unique_specifiers,
        oxc_resolve_calls: resolve.oxc_resolve_calls,
        canonicalize_calls: resolve.canonicalize_calls,
    }
}

/// How Mocha reads a file in its test directories.
pub enum MochaSelection {
    /// The test file declares tests with calls.
    Calls,
    /// The test file exports a suite.
    Exports,
    /// All applicable configs exclude the file.
    Excluded,
}

#[derive(Debug, Clone, Default)]
pub struct BackendAggregatedPluginResult {
    inner: fallow_core::plugins::AggregatedPluginResult,
}

impl BackendAggregatedPluginResult {
    fn from_core(inner: fallow_core::plugins::AggregatedPluginResult) -> Self {
        Self { inner }
    }

    pub fn active_plugins(&self) -> &[String] {
        &self.inner.active_plugins
    }

    /// The config file globs of the active plugins, sorted and without
    /// duplicates. A workspace run keeps its active plugins but not its
    /// config globs, so the built-in globs come from the plugin names. The
    /// globs of an external plugin are here only when the plugin is active
    /// at the root. A glob is relative to the directory that the plugin
    /// searches.
    pub fn config_patterns(&self) -> Vec<String> {
        let mut patterns: Vec<String> = fallow_core::plugins::registry::builtin_config_patterns_of(
            &self.inner.plugin_names_for_builtin_patterns(),
        )
        .into_iter()
        .map(str::to_owned)
        .chain(self.inner.config_patterns.iter().cloned())
        .collect();
        patterns.sort_unstable();
        patterns.dedup();
        patterns
    }

    /// The always-used globs of the active built-in plugins, sorted and
    /// without duplicates. A plugin can list its config file here instead
    /// of in its config globs.
    pub fn always_used_patterns(&self) -> Vec<String> {
        let mut patterns: Vec<String> =
            fallow_core::plugins::registry::builtin_always_used_patterns_of(
                &self.inner.plugin_names_for_builtin_patterns(),
            )
            .into_iter()
            .map(str::to_owned)
            .collect();
        patterns.sort_unstable();
        patterns.dedup();
        patterns
    }

    /// The setup files that the plugins found in tool configs, such as
    /// Vitest `setupFiles`, absolute or relative to the root.
    pub fn setup_files(&self) -> Vec<PathBuf> {
        self.inner
            .setup_files
            .iter()
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub(crate) fn mocha_in_package(&self, package: &str) -> bool {
        self.inner
            .active_plugin_scopes
            .iter()
            .any(|(name, scope)| name == "mocha" && scope == package)
    }

    pub fn is_mocha_ordered_file(&self, path: &Path) -> bool {
        self.inner
            .mocha_files
            .iter()
            .any(|files| files.ordered.iter().any(|file| file == path))
    }

    pub fn mocha_selection(&self, path: &Path) -> MochaSelection {
        let mut selection = None;
        for files in &self.inner.mocha_files {
            match files.selects(path) {
                Some(true) if files.exports => return MochaSelection::Exports,
                Some(true) => selection = Some(MochaSelection::Calls),
                Some(false) if selection.is_none() => selection = Some(MochaSelection::Excluded),
                _ => {}
            }
        }
        selection.unwrap_or(MochaSelection::Calls)
    }

    /// The source files that a test runner alias names as its replacement,
    /// absolute or relative to the root.
    pub fn test_alias_files(&self) -> Vec<PathBuf> {
        self.inner
            .test_alias_files
            .iter()
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The test entry patterns that a test runner reads, compiled for path
    /// lookups.
    pub fn test_includes(&self) -> BackendTestIncludes {
        BackendTestIncludes {
            inner: self.inner.test_includes(),
        }
    }

    /// The plugin used-export rules, compiled for path lookups.
    pub fn used_export_names(&self) -> BackendUsedExportNames {
        BackendUsedExportNames {
            inner: self.inner.used_export_names(),
        }
    }

    /// The plugin stage's advisories (`plugin-config-unreadable`,
    /// `plugin-effect-not-modeled`), rendered against the project root.
    pub fn plugin_diagnostics(&self, root: &Path) -> Vec<WorkspaceDiagnostic> {
        self.inner
            .config_diagnostics
            .iter()
            .cloned()
            .map(|diagnostic| diagnostic.into_workspace_diagnostic(root))
            .collect()
    }
}

/// The test entry patterns of one plugin run, compiled for path lookups.
pub struct BackendTestIncludes {
    inner: fallow_core::plugins::TestIncludes,
}

impl BackendTestIncludes {
    /// True when a test pattern selects the project-root-relative
    /// `rel_path`.
    pub fn selects(&self, rel_path: &str) -> bool {
        self.inner.selects(rel_path)
    }

    /// How the patterns of the end-to-end runners select the
    /// project-root-relative `rel_path`.
    #[cfg(feature = "mutation")]
    pub fn end_to_end_match(&self, rel_path: &str) -> fallow_types::discover::EndToEndMatch {
        self.inner.end_to_end_match(rel_path)
    }
}

/// The plugin used-export rules of one plugin run, compiled for path lookups.
pub struct BackendUsedExportNames {
    inner: fallow_core::plugins::UsedExportNames,
}

impl BackendUsedExportNames {
    /// The export names that a plugin marks as used in the file at the
    /// project-root-relative `rel_path`. The name `*` means each export.
    pub fn names_for(&self, rel_path: &str) -> BTreeSet<&str> {
        self.inner.names_for(rel_path)
    }
}

pub fn panda_postcss_layers(root: &Path, stylesheet: &Path) -> Option<[String; 5]> {
    fallow_core::plugins::PluginRegistry::panda_postcss_layers(root, stylesheet)
}

/// The preload files of the root `bunfig.toml`. Bun runs them before the
/// tests, also when no package enables the Bun plugin.
pub fn bun_preload_files(root: &Path) -> Vec<PathBuf> {
    let _scopes = begin_analysis_read_scopes();
    fallow_core::plugins::PluginRegistry::bun_preload_files(root)
}

/// Extract Vitest `globalSetup` paths from a config source file.
#[cfg(feature = "mutation")]
pub fn vitest_global_setup_files(source: &str, config_path: &Path, run_dir: &Path) -> Vec<PathBuf> {
    fallow_core::plugins::PluginRegistry::vitest_global_setup_files(source, config_path, run_dir)
}

/// Extract Vitest `setupFiles` paths from a config source file.
#[cfg(feature = "mutation")]
pub fn vitest_setup_files(source: &str, config_path: &Path, run_dir: &Path) -> Vec<PathBuf> {
    fallow_core::plugins::PluginRegistry::vitest_setup_files(source, config_path, run_dir)
}

/// Extract non-default Vite `.env*` file paths from a config source file.
#[cfg(feature = "mutation")]
pub fn vitest_env_files(source: &str, config_path: &Path, run_dir: &Path) -> Vec<PathBuf> {
    fallow_core::plugins::PluginRegistry::vitest_env_files(source, config_path, run_dir)
}

/// Resolve Markdown declarations in the same package scopes as the walk.
pub fn configure_markdown_sources(config: &mut ResolvedConfig, workspaces: &[WorkspaceInfo]) {
    let _scopes = begin_analysis_read_scopes();
    fallow_core::plugins::PluginRegistry::new(Vec::new())
        .configure_markdown_sources(config, workspaces);
}

pub struct BackendPluginRegistry {
    inner: fallow_core::plugins::PluginRegistry,
}

impl BackendPluginRegistry {
    pub fn new(external: Vec<ExternalPluginDef>) -> Self {
        Self {
            inner: fallow_core::plugins::PluginRegistry::new(external),
        }
    }

    pub fn discovery_hidden_dirs(&self, pkg: &PackageJson, root: &Path) -> Vec<String> {
        self.inner.discovery_hidden_dirs(pkg, root)
    }
}

/// The built-in test, spec, story, fixture and benchmark file patterns, the
/// same set that the analyzers of fallow-core call test files.
pub fn test_file_patterns() -> impl Iterator<Item = &'static str> {
    fallow_core::discover::test_file_patterns()
}

/// The `pnpm-workspace.yaml` files whose catalogs an analysis of `config`
/// reads.
pub fn pnpm_catalog_files(
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<PathBuf> {
    let _scopes = begin_analysis_read_scopes();
    fallow_core::analyze::pnpm_catalog_files(config, workspaces)
}
