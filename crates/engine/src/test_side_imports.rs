//! The imports of the files that production mode leaves out (issue #5251).
//!
//! A production run excludes test, story, fixture and bench files, the
//! `production.ignore` globs, and the files that only a support entry seeds.
//! Its graph has no edge from these files, so an export that only they import
//! reads as unused. The scan builds the graph of the same project without
//! production mode, and reads the references of the asked exports from the
//! test-side files of that graph. [`TestSideMatcher`] decides which files count
//! as test-side importers, including unseeded test files that match test
//! patterns when no test runner plugin is active.
//!
//! The scan gives the same answer for the unused enum members that a test-side
//! file reads and for the unused dependencies that it imports.
//!
//! The scan keeps its persisted caches in a subfolder of the cache directory.
//! The graph cache holds one graph, so with a shared folder each production
//! run would replace the graph of the other mode.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fallow_config::{ResolvedConfig, ResolvedConfigFlags};
use fallow_graph::graph::{ExportNamespace, ImportedNameRef, ModuleGraph, ModuleNode};
use fallow_graph::resolve::{ResolveResult, ResolvedModule, ResolvedProject, is_bare_specifier};
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::ModuleInfo;
use fallow_types::output_dead_code::TestImporters;
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::EngineResult;
use crate::core_backend::{self, EnumMemberTarget, TestSideMatcher};
use crate::discover::{AnalysisDiscovery, FullDiscoveryFromProduction};
use crate::run_beside::{run_beside, spawn_helper};
use crate::session::{AnalysisSession, parse_files_for_test_side_scan};
use crate::test_side_dependencies::dependency_importers;

/// The subfolder of the cache directory that the scan uses.
const SCAN_CACHE_DIR: &str = "test-side-scan";

/// One test-side file that references an export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestSideImporter {
    /// Absolute path of the referencing file.
    pub path: PathBuf,
    /// True when the file uses the export as a value, false for a type-only
    /// use.
    pub value: bool,
}

/// The findings that a scan looks up in the graph.
#[derive(Debug, Default)]
struct ScanTargets {
    /// The declaring file and the name of each export.
    exports: Vec<(PathBuf, String)>,
    /// The declaring file, the enum and the name of each enum member.
    enum_members: Vec<(PathBuf, String, String)>,
    /// The `package.json` and the package name of each dependency.
    dependencies: Vec<(PathBuf, String)>,
}

impl ScanTargets {
    fn of(results: &AnalysisResults) -> Self {
        let exports = results
            .unused_exports
            .iter()
            .map(|finding| &finding.export)
            .chain(results.unused_types.iter().map(|finding| &finding.export))
            .map(|export| (export.path.clone(), export.export_name.clone()))
            .collect();
        let enum_members = results
            .unused_enum_members
            .iter()
            .map(|finding| &finding.member)
            .map(|member| {
                (
                    member.path.clone(),
                    member.parent_name.clone(),
                    member.member_name.clone(),
                )
            })
            .collect();
        let dependencies = results
            .unused_dependencies
            .iter()
            .map(|finding| &finding.dep)
            .chain(
                results
                    .unused_dev_dependencies
                    .iter()
                    .map(|finding| &finding.dep),
            )
            .chain(
                results
                    .unused_optional_dependencies
                    .iter()
                    .map(|finding| &finding.dep),
            )
            .map(|dep| (dep.path.clone(), dep.package_name.clone()))
            .collect();
        Self {
            exports,
            enum_members,
            dependencies,
        }
    }

    fn is_empty(&self) -> bool {
        self.exports.is_empty() && self.enum_members.is_empty() && self.dependencies.is_empty()
    }
}

/// The test-side importers of the exports that a scan was asked about.
#[derive(Debug, Default)]
pub struct TestSideImports {
    importers: FxHashMap<(PathBuf, String), Vec<TestSideImporter>>,
    /// The readers of each enum member of the targets, in target order.
    enum_members: Vec<Vec<PathBuf>>,
    /// The importers of each dependency of the targets, in target order.
    dependencies: Vec<Vec<PathBuf>>,
}

impl TestSideImports {
    /// The importers of `export_name` in `path`, sorted by path. Empty when no
    /// test-side file references the export, or when the scan was not asked
    /// about it.
    #[must_use]
    pub(crate) fn importers(&self, path: &Path, export_name: &str) -> &[TestSideImporter] {
        self.importers
            .get(&(path.to_path_buf(), export_name.to_string()))
            .map_or(&[], Vec::as_slice)
    }
}

/// Production-pass artifacts reused by the test-side import scan so it avoids
/// repeating file discovery, production module parsing, and unchanged import
/// resolution.
pub(crate) struct ProductionScanContext<'a> {
    pub(crate) discovery: &'a AnalysisDiscovery,
    pub(crate) prelude: &'a core_backend::DeadCodeBackendPrelude<'a>,
    pub(crate) entry_points: &'a core_backend::DeadCodeEntryPoints,
    pub(crate) modules: &'a [ModuleInfo],
    pub(crate) resolved: &'a core_backend::DeadCodeResolvedModules,
    pub(crate) graph_skipped: bool,
}

impl<'a> ProductionScanContext<'a> {
    pub(crate) const fn new(
        discovery: &'a AnalysisDiscovery,
        prelude: &'a core_backend::DeadCodeBackendPrelude<'a>,
        entry_points: &'a core_backend::DeadCodeEntryPoints,
        modules: &'a [ModuleInfo],
        resolved: &'a core_backend::DeadCodeResolvedModules,
        graph_skipped: bool,
    ) -> Self {
        Self {
            discovery,
            prelude,
            entry_points,
            modules,
            resolved,
            graph_skipped,
        }
    }
}

/// Find the test-side importers of each export in `targets`, in a graph of
/// the project of `config` without production mode. Each target is the
/// absolute path of the declaring file and the export name.
///
/// # Errors
///
/// Returns an error when the scan analysis fails.
pub fn scan(
    config: &ResolvedConfig,
    targets: &[(PathBuf, String)],
) -> EngineResult<TestSideImports> {
    let targets = ScanTargets {
        exports: targets.to_vec(),
        ..ScanTargets::default()
    };
    scan_with_context(config, &targets, None)
}

fn scan_with_context(
    config: &ResolvedConfig,
    targets: &ScanTargets,
    ctx: Option<ProductionScanContext<'_>>,
) -> EngineResult<TestSideImports> {
    if targets.is_empty() {
        return Ok(TestSideImports::default());
    }
    // The thread that suppresses diagnostics must run only this scan.
    // A worker of the caller's pool can also take work from a parallel pass.
    let scan = || {
        fallow_types::diagnostic_scope::with_scratch_diagnostics(|| {
            tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
                scan_on_this_thread(config, targets, ctx)
            })
        })
    };
    // A plain helper sends parallel config reads to the global Rayon pool.
    // A child pool keeps those reads with the run that started the scan.
    if fallow_io::installed_reads::PoolId::current().is_some() {
        let threads = crate::thread_pool::resolve_worker_threads(Some(config.threads));
        let pool = crate::thread_pool::worker_pool_builder(threads)
            .build()
            .map_err(scan_start_error)?;
        return pool.install(scan);
    }
    std::thread::scope(|scope| {
        spawn_helper(scope, "fallow-test-side-scan", scan)
            .map_err(scan_start_error)?
            .join()
    })
}

fn scan_start_error(error: impl std::fmt::Display) -> crate::EngineError {
    crate::EngineError::new(format!(
        "failed to start the test-side import scan: {error}"
    ))
}

fn scan_on_this_thread(
    config: &ResolvedConfig,
    targets: &ScanTargets,
    ctx: Option<ProductionScanContext<'_>>,
) -> EngineResult<TestSideImports> {
    let mut scan_config = config.clone();
    scan_config.runtime = scan_config.runtime.without(ResolvedConfigFlags::PRODUCTION);
    scan_config.runtime = scan_config.runtime.with(ResolvedConfigFlags::QUIET);
    scan_config.cache_dir = config.cache_dir.join(SCAN_CACHE_DIR);
    let ScanGraph { graph, resolved } = if let Some(ctx) = ctx
        && let Some(full) = ctx.discovery.to_non_production_discovery(&scan_config)
    {
        build_graph_reusing_production(&scan_config, full, &ctx)?
    } else {
        let session = AnalysisSession::from_config_without_run(scan_config)?;
        let artifacts = session.build_query_artifacts(false)?;
        ScanGraph {
            graph: artifacts.graph,
            resolved: artifacts.resolved,
        }
    };
    let graph = graph.as_graph();
    let matcher = TestSideMatcher::for_production_safety(config, graph);
    let test_side_ids = collect_test_side_ids(graph, &matcher);
    Ok(TestSideImports {
        importers: collect_importers(graph, &test_side_ids, &targets.exports),
        enum_members: collect_enum_readers(graph, &resolved, &test_side_ids, &targets.enum_members),
        dependencies: dependency_importers(
            graph,
            &test_side_ids,
            &config.root,
            &targets.dependencies,
        ),
    })
}

/// The graph of the project without production mode, and the resolved modules
/// that built it.
struct ScanGraph {
    graph: crate::module_graph::RetainedModuleGraph,
    resolved: Vec<ResolvedModule>,
}

/// The test-side files that read each enum member of `targets`, in the order
/// of `targets`.
fn collect_enum_readers(
    graph: &ModuleGraph,
    resolved: &[ResolvedModule],
    test_side_ids: &FxHashSet<FileId>,
    targets: &[(PathBuf, String, String)],
) -> Vec<Vec<PathBuf>> {
    if targets.is_empty() {
        return Vec::new();
    }
    let ids: FxHashMap<&Path, FileId> = graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module.file_id))
        .collect();
    let mut found = vec![Vec::new(); targets.len()];
    let (indexes, members): (Vec<usize>, Vec<EnumMemberTarget<'_>>) = targets
        .iter()
        .enumerate()
        .filter_map(|(index, (path, export_name, member_name))| {
            let target = EnumMemberTarget {
                file_id: *ids.get(path.as_path())?,
                export_name,
                member_name,
            };
            Some((index, target))
        })
        .unzip();
    let readers = core_backend::enum_member_readers(
        graph,
        resolved,
        |file_id| test_side_ids.contains(&file_id),
        &members,
    );
    for (index, files) in indexes.into_iter().zip(readers) {
        found[index] = files
            .into_iter()
            .filter_map(|file_id| graph.module(file_id))
            .map(|module| module.path.clone())
            .collect();
    }
    found
}

fn build_graph_reusing_production(
    scan_config: &ResolvedConfig,
    full: FullDiscoveryFromProduction,
    ctx: &ProductionScanContext<'_>,
) -> EngineResult<ScanGraph> {
    let FullDiscoveryFromProduction {
        discovery: full_discovery,
        prod_to_full,
        extra_files,
        extra_to_full,
    } = full;

    let read_scopes = core_backend::begin_analysis_read_scopes();
    let parse_and_merge = || {
        let extra_modules = parse_files_for_test_side_scan(scan_config, &extra_files);
        merge_parsed_modules(ctx.modules, &prod_to_full, extra_modules, &extra_to_full)
    };
    let (parsed, scan_prelude) = run_beside(parse_and_merge, || {
        core_backend::prepare_dead_code_backend_prelude_beside(
            &read_scopes,
            scan_config,
            &full_discovery,
        )
    });
    let full_modules = parsed.unwrap_or_else(parse_and_merge);
    let scan_prelude = scan_prelude?;

    let scan_resolve = ScanResolveInput {
        scan_config,
        full_discovery: &full_discovery,
        scan_prelude: &scan_prelude,
        full_modules: &full_modules,
        extra_files: &extra_files,
        prod_to_full: &prod_to_full,
        ctx,
    };

    let (graph, resolved) = if scan_config.no_cache() {
        let (entry_side, mut resolved) = run_beside(
            || core_backend::discover_dead_code_entry_points(&scan_prelude, &full_modules),
            || resolve_for_scan(&scan_resolve),
        );
        let entry_points = entry_side.unwrap_or_else(|| {
            core_backend::discover_dead_code_entry_points(&scan_prelude, &full_modules)
        });
        let graph = core_backend::build_dead_code_graph(
            &scan_prelude,
            &mut resolved.project,
            &entry_points,
            &full_modules,
        )
        .graph;
        (graph, resolved)
    } else {
        let entry_points =
            core_backend::discover_dead_code_entry_points(&scan_prelude, &full_modules);
        match core_backend::try_load_dead_code_graph_cache(
            &scan_prelude,
            &entry_points,
            &full_modules,
        ) {
            Ok((resolved, graph, _rejection)) => (graph.graph, resolved),
            Err(_) => {
                if ctx.graph_skipped {
                    let mut resolved = resolve_for_scan(&scan_resolve);
                    // Partial resolution omits reused modules' cache probes and
                    // tsconfig reads, so never persist a graph cache from it.
                    let graph = core_backend::build_dead_code_graph_without_cache(
                        &scan_prelude,
                        &mut resolved.project,
                        &entry_points,
                        &full_modules,
                    )
                    .graph;
                    (graph, resolved)
                } else {
                    // Populate full cache probes when the graph cache can be persisted.
                    let mut resolved =
                        core_backend::resolve_dead_code_imports(&scan_prelude, &full_modules);
                    let graph = core_backend::build_dead_code_graph(
                        &scan_prelude,
                        &mut resolved.project,
                        &entry_points,
                        &full_modules,
                    )
                    .graph;
                    (graph, resolved)
                }
            }
        }
    };
    scan_prelude.finish();
    Ok(ScanGraph {
        graph,
        resolved: resolved.project.modules,
    })
}

fn merge_parsed_modules(
    prod_modules: &[ModuleInfo],
    prod_to_full: &[FileId],
    mut extra_modules: Vec<ModuleInfo>,
    extra_to_full: &[FileId],
) -> Vec<ModuleInfo> {
    for module in &mut extra_modules {
        module.file_id = extra_to_full[module.file_id.0 as usize];
    }
    let mut merged = Vec::with_capacity(prod_modules.len() + extra_modules.len());
    let mut p = 0;
    let mut e = 0;
    while p < prod_modules.len() || e < extra_modules.len() {
        let take_prod = match (prod_modules.get(p), extra_modules.get(e)) {
            (Some(pm), Some(em)) => prod_to_full[pm.file_id.0 as usize].0 <= em.file_id.0,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if take_prod {
            let mut module = prod_modules[p].clone();
            module.file_id = prod_to_full[module.file_id.0 as usize];
            merged.push(module);
            p += 1;
        } else {
            merged.push(std::mem::replace(
                &mut extra_modules[e],
                ModuleInfo::empty(FileId(0)),
            ));
            e += 1;
        }
    }
    merged
}

struct ScanResolveInput<'a> {
    scan_config: &'a ResolvedConfig,
    full_discovery: &'a AnalysisDiscovery,
    scan_prelude: &'a core_backend::DeadCodeBackendPrelude<'a>,
    full_modules: &'a [ModuleInfo],
    extra_files: &'a [DiscoveredFile],
    prod_to_full: &'a [FileId],
    ctx: &'a ProductionScanContext<'a>,
}

struct EdgeChangeContext<'a> {
    extra_paths: FxHashSet<&'a Path>,
    extra_rel_paths: FxHashSet<&'a Path>,
    root: &'a Path,
    canonical_root: Option<PathBuf>,
    root_is_canonical: bool,
    has_symlinks: bool,
}

impl<'a> EdgeChangeContext<'a> {
    fn new(
        scan_config: &'a ResolvedConfig,
        full_discovery: &AnalysisDiscovery,
        extra_files: &'a [DiscoveredFile],
    ) -> Self {
        let extra_paths = extra_files.iter().map(|f| f.path.as_path()).collect();
        let canonical_root = dunce::canonicalize(&scan_config.root).ok();
        let root_is_canonical = canonical_root.as_deref() == Some(scan_config.root.as_path());
        let has_symlinks = full_discovery.symlinks().has_symlinks();
        let extra_rel_paths = if root_is_canonical {
            FxHashSet::default()
        } else {
            extra_files
                .iter()
                .filter_map(|f| f.path.strip_prefix(&scan_config.root).ok())
                .collect()
        };
        Self {
            extra_paths,
            extra_rel_paths,
            root: &scan_config.root,
            canonical_root,
            root_is_canonical,
            has_symlinks,
        }
    }

    fn edge_may_change(
        &self,
        specifier: &str,
        target: &ResolveResult,
        symlink_prod_old_ids: &FxHashSet<FileId>,
    ) -> bool {
        if specifier.starts_with('#')
            || target
                .internal_file_id()
                .is_some_and(|id| symlink_prod_old_ids.contains(&id))
        {
            return true;
        }
        match target {
            ResolveResult::Unresolvable(_) => true,
            ResolveResult::ExternalFile(path) => {
                if self.extra_paths.contains(path.as_path()) {
                    return true;
                }
                if !self.root_is_canonical
                    && let Some(canon_root) = self.canonical_root.as_deref()
                    && let Ok(rel) = path.strip_prefix(canon_root)
                    && self.extra_rel_paths.contains(rel)
                {
                    return true;
                }
                if self.has_symlinks {
                    let inside_root = path.starts_with(self.root)
                        || self
                            .canonical_root
                            .as_deref()
                            .is_some_and(|canon| path.starts_with(canon));
                    if inside_root
                        && !path
                            .components()
                            .any(|c| c.as_os_str() == std::ffi::OsStr::new("node_modules"))
                    {
                        return true;
                    }
                }
                false
            }
            ResolveResult::InternalModule(_)
            | ResolveResult::CommonJsInternalModule(_)
            | ResolveResult::SyntheticAutoImport(_)
            | ResolveResult::InternalPackageModule { .. }
            | ResolveResult::CommonJsInternalPackageModule { .. }
            | ResolveResult::NpmPackage(_)
            | ResolveResult::CommonJsNpmPackage(_)
            | ResolveResult::BuildTimeNpmPackage(_) => false,
        }
    }

    fn module_needs_re_resolution(
        &self,
        module: &ModuleInfo,
        prod_resolved: &ResolvedModule,
        prod_excluded_paths: &FxHashSet<&Path>,
        symlink_prod_old_ids: &FxHashSet<FileId>,
        replaced_sources: &FxHashSet<FileId>,
    ) -> bool {
        prod_excluded_paths.contains(prod_resolved.path.as_path())
            || symlink_prod_old_ids.contains(&prod_resolved.file_id)
            || !module.dynamic_import_patterns.is_empty()
            || !module.command_invocations().is_empty()
            || replaced_sources.contains(&prod_resolved.file_id)
            || prod_resolved.all_resolved_source_edges().any(|edge| {
                self.edge_may_change(edge.source_specifier(), edge.target(), symlink_prod_old_ids)
            })
            || prod_resolved.resolved_augmentations.iter().any(|aug| {
                self.edge_may_change(&aug.info.source, &aug.target, symlink_prod_old_ids)
            })
    }
}

fn has_worker_script_url(modules: &[ModuleInfo]) -> bool {
    modules.iter().any(|module| {
        module.semantic_facts.iter().any(|fact| {
            matches!(
                fact,
                fallow_types::extract::SemanticFact::WorkerScriptUrl(_)
            )
        })
    })
}

fn resolve_for_scan(input: &ScanResolveInput<'_>) -> core_backend::DeadCodeResolvedModules {
    let ScanResolveInput {
        scan_config,
        full_discovery,
        scan_prelude,
        full_modules,
        extra_files,
        prod_to_full,
        ctx,
    } = *input;
    if !core_backend::can_reuse_production_resolutions(ctx.prelude, scan_prelude, extra_files)
        || matches!(
            full_discovery.symlinks(),
            fallow_types::discover::DiscoveredSymlinks::Unknown
        )
        || has_worker_script_url(full_modules)
    {
        return core_backend::resolve_dead_code_imports(scan_prelude, full_modules);
    }

    let prod_excluded_paths: FxHashSet<&Path> = ctx
        .entry_points
        .production_excluded()
        .iter()
        .map(PathBuf::as_path)
        .collect();
    let edge_ctx = EdgeChangeContext::new(scan_config, full_discovery, extra_files);
    let symlink_prod_old_ids =
        collect_symlink_prod_ids(full_discovery.symlinks(), &ctx.resolved.project.modules);
    let replaced_sources: FxHashSet<FileId> = ctx
        .resolved
        .project
        .replaced_module_targets
        .iter()
        .map(|target| target.source_file)
        .collect();

    let prod_resolved_by_full_id: FxHashMap<FileId, &ResolvedModule> = ctx
        .resolved
        .project
        .modules
        .iter()
        .map(|module| (prod_to_full[module.file_id.0 as usize], module))
        .collect();

    let mut reused: Vec<ResolvedModule> = Vec::with_capacity(ctx.resolved.project.modules.len());
    let mut to_resolve: Vec<ModuleInfo> = Vec::with_capacity(extra_files.len());

    for module in full_modules {
        let Some(&prod_resolved) = prod_resolved_by_full_id.get(&module.file_id) else {
            to_resolve.push(module.clone());
            continue;
        };
        if edge_ctx.module_needs_re_resolution(
            module,
            prod_resolved,
            &prod_excluded_paths,
            &symlink_prod_old_ids,
            &replaced_sources,
        ) {
            to_resolve.push(module.clone());
        } else {
            reused.push(remap_resolved_module(prod_resolved, prod_to_full));
        }
    }

    let subset = if to_resolve.is_empty() {
        core_backend::DeadCodeResolvedModules {
            project: ResolvedProject::default(),
            elapsed_ms: 0.0,
        }
    } else {
        core_backend::resolve_dead_code_subset_imports(scan_prelude, &to_resolve)
    };

    let mut merged = merge_resolved_modules(reused, subset.project.modules);
    if has_conflicting_bare_specifier_targets(&merged) {
        return core_backend::resolve_dead_code_imports(scan_prelude, full_modules);
    }
    apply_merged_specifier_upgrades(&mut merged);

    core_backend::DeadCodeResolvedModules {
        project: ResolvedProject {
            modules: merged,
            replaced_module_targets: subset.project.replaced_module_targets,
            work: subset.project.work,
            missed_probes: subset.project.missed_probes,
            package_manifests: subset.project.package_manifests,
            tsconfig_errors: subset.project.tsconfig_errors,
            tsconfig_reads: subset.project.tsconfig_reads,
        },
        elapsed_ms: subset.elapsed_ms,
    }
}

fn remap_resolved_module(module: &ResolvedModule, prod_to_full: &[FileId]) -> ResolvedModule {
    let mut remapped = module.clone();
    remapped.file_id = prod_to_full[module.file_id.0 as usize];
    for re_export in &mut remapped.re_exports {
        remap_resolve_result(&mut re_export.target, prod_to_full);
    }
    for import in &mut remapped.resolved_imports {
        remap_resolve_result(&mut import.target, prod_to_full);
    }
    for import in &mut remapped.resolved_dynamic_imports {
        remap_resolve_result(&mut import.target, prod_to_full);
    }
    for import in &mut remapped.resolved_augmentations {
        remap_resolve_result(&mut import.target, prod_to_full);
    }
    for (_, targets) in &mut remapped.resolved_dynamic_patterns {
        for id in targets {
            *id = prod_to_full[id.0 as usize];
        }
    }
    remapped
}

fn remap_resolve_result(target: &mut ResolveResult, prod_to_full: &[FileId]) {
    match target {
        ResolveResult::InternalModule(id)
        | ResolveResult::CommonJsInternalModule(id)
        | ResolveResult::SyntheticAutoImport(id)
        | ResolveResult::InternalPackageModule { file_id: id, .. }
        | ResolveResult::CommonJsInternalPackageModule { file_id: id, .. } => {
            *id = prod_to_full[id.0 as usize];
        }
        ResolveResult::ExternalFile(_)
        | ResolveResult::NpmPackage(_)
        | ResolveResult::CommonJsNpmPackage(_)
        | ResolveResult::BuildTimeNpmPackage(_)
        | ResolveResult::Unresolvable(_) => {}
    }
}

fn merge_resolved_modules(
    reused: Vec<ResolvedModule>,
    fresh: Vec<ResolvedModule>,
) -> Vec<ResolvedModule> {
    let mut merged = Vec::with_capacity(reused.len() + fresh.len());
    let mut left = reused.into_iter().peekable();
    let mut right = fresh.into_iter().peekable();
    loop {
        match (left.peek(), right.peek()) {
            (Some(a), Some(b)) if a.file_id.0 <= b.file_id.0 => {
                if let Some(item) = left.next() {
                    merged.push(item);
                }
            }
            (Some(_), Some(_)) => {
                if let Some(item) = right.next() {
                    merged.push(item);
                }
            }
            (Some(_), None) => {
                merged.extend(left);
                break;
            }
            (None, Some(_)) => {
                merged.extend(right);
                break;
            }
            (None, None) => break,
        }
    }
    merged
}

/// Collect production `FileId`s whose discovered path is a symlink. An import
/// targeting a newly unexcluded real file could have resolved to such a symlink
/// via `CanonicalFallback` in production mode, so edges hitting these ids must
/// be re-resolved against the full file set.
fn collect_symlink_prod_ids(
    symlinks: &fallow_types::discover::DiscoveredSymlinks,
    prod_resolved: &[ResolvedModule],
) -> FxHashSet<FileId> {
    let fallow_types::discover::DiscoveredSymlinks::Known(targets) = symlinks else {
        return FxHashSet::default();
    };
    if targets.is_empty() {
        return FxHashSet::default();
    }
    let link_paths: FxHashSet<&Path> = targets.iter().map(|(link, _)| link.as_path()).collect();
    prod_resolved
        .iter()
        .filter(|module| link_paths.contains(module.path.as_path()))
        .map(|module| module.file_id)
        .collect()
}

/// True when any bare specifier resolves to more than one distinct internal
/// `FileId` across `resolved`. Conflicting tsconfig aliases across production
/// and test files require a full resolution pass so `apply_specifier_upgrades`
/// runs once on raw resolutions.
fn has_conflicting_bare_specifier_targets(resolved: &[ResolvedModule]) -> bool {
    let mut targets: FxHashMap<&str, FileId> = FxHashMap::default();
    for module in resolved {
        for edge in module.all_resolved_source_edges() {
            let source = edge.source_specifier();
            if is_bare_specifier(source)
                && let Some(file_id) = edge.target().internal_file_id()
            {
                match targets.get(source) {
                    Some(&existing) if existing != file_id => return true,
                    None => {
                        targets.insert(source, file_id);
                    }
                    Some(_) => {}
                }
            }
        }
    }
    false
}

/// Mirror `apply_specifier_upgrades` across reused and freshly resolved modules
/// so bare specifiers resolved internally by either side upgrade bare-package
/// edges in the other.
fn apply_merged_specifier_upgrades(resolved: &mut [ResolvedModule]) {
    let mut upgrades: FxHashMap<String, FileId> = FxHashMap::default();
    for module in resolved.iter() {
        for imp in module
            .resolved_imports
            .iter()
            .chain(module.resolved_dynamic_imports.iter())
        {
            if is_bare_specifier(&imp.info.source)
                && let Some(file_id) = imp.target.internal_file_id()
            {
                upgrades.entry(imp.info.source.clone()).or_insert(file_id);
            }
        }
        for re in &module.re_exports {
            if is_bare_specifier(&re.info.source)
                && let Some(file_id) = re.target.internal_file_id()
            {
                upgrades.entry(re.info.source.clone()).or_insert(file_id);
            }
        }
    }
    if upgrades.is_empty() {
        return;
    }
    for module in resolved.iter_mut() {
        for imp in module
            .resolved_imports
            .iter_mut()
            .chain(module.resolved_dynamic_imports.iter_mut())
        {
            upgrade_bare_target(&imp.info.source, &mut imp.target, &upgrades);
        }
        for re in &mut module.re_exports {
            upgrade_bare_target(&re.info.source, &mut re.target, &upgrades);
        }
    }
}

fn upgrade_bare_target(
    source_specifier: &str,
    target: &mut ResolveResult,
    upgrades: &FxHashMap<String, FileId>,
) {
    if !target.is_bare_package() {
        return;
    }
    let Some(&file_id) = upgrades.get(source_specifier) else {
        return;
    };
    let (package_name, is_cjs) = match target {
        ResolveResult::NpmPackage(name) => (std::mem::take(name), false),
        ResolveResult::CommonJsNpmPackage(name) => (std::mem::take(name), true),
        _ => return,
    };
    *target = if is_cjs {
        ResolveResult::CommonJsInternalPackageModule {
            file_id,
            package_name,
        }
    } else {
        ResolveResult::InternalPackageModule {
            file_id,
            package_name,
        }
    };
}

/// Collect all test-side module ids for the production safety scan, including
/// non-runtime-reachable helpers reached from test roots via resolved edges.
fn collect_test_side_ids(graph: &ModuleGraph, matcher: &TestSideMatcher) -> FxHashSet<FileId> {
    let mut test_side = FxHashSet::default();
    let mut queue = VecDeque::new();
    for module in graph.modules() {
        if matcher.is_production_test_importer(module) && test_side.insert(module.file_id) {
            queue.push_back(module.file_id);
        }
    }
    while let Some(current) = queue.pop_front() {
        let Some(module) = graph.module(current) else {
            continue;
        };
        let neighbors = graph
            .edges_for(current)
            .into_iter()
            .chain(module.re_exports.iter().map(|re| re.source_file));
        for target_id in neighbors {
            if test_side.contains(&target_id) {
                continue;
            }
            let Some(target) = graph.module(target_id) else {
                continue;
            };
            if target.is_runtime_reachable() {
                continue;
            }
            if test_side.insert(target_id) {
                queue.push_back(target_id);
            }
        }
    }
    test_side
}

/// Record `importer` against each target `(file_id, export_name)` reached
/// directly or through barrel re-exports from `start`.
fn record_retained_binding<'g>(
    graph: &'g ModuleGraph,
    target_file_ids: &FxHashSet<FileId>,
    start: (FileId, &'g str),
    importer: (&'g Path, bool),
    retained: &mut FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>>,
) {
    let (from_path, is_value) = importer;
    let mut visited: FxHashSet<(FileId, &'g str)> = FxHashSet::default();
    let mut stack = vec![start];
    while let Some((file_id, export_name)) = stack.pop() {
        if !visited.insert((file_id, export_name)) {
            continue;
        }
        if target_file_ids.contains(&file_id) {
            *retained
                .entry((file_id, export_name))
                .or_default()
                .entry(from_path)
                .or_default() |= is_value;
        }
        let Some(module) = graph.module(file_id) else {
            continue;
        };
        for re_export in &module.re_exports {
            if re_export.exports_star() {
                stack.push((re_export.source_file, export_name));
            } else if re_export.exported_name(graph) == export_name {
                let source_name = re_export.imported_name(graph);
                if source_name != "*" {
                    stack.push((re_export.source_file, source_name));
                }
            }
        }
    }
}

/// Collect retained named/default imports and named re-exports from test-side
/// modules so unread bindings and re-exports still protect ESM linkage.
fn collect_retained_test_importers<'g>(
    graph: &'g ModuleGraph,
    test_side_ids: &FxHashSet<FileId>,
    target_file_ids: &FxHashSet<FileId>,
) -> FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>> {
    let mut retained: FxHashMap<(FileId, &'g str), FxHashMap<&'g Path, bool>> =
        FxHashMap::default();
    for &test_id in test_side_ids {
        let Some(from_module) = graph.module(test_id) else {
            continue;
        };
        let from_path = from_module.path.as_path();
        for (target_id, symbols) in graph.outgoing_symbol_edges(test_id) {
            for sym in symbols {
                let imported_name = match sym.imported_name {
                    ImportedNameRef::Named(name) => name,
                    ImportedNameRef::Default => "default",
                    ImportedNameRef::Namespace | ImportedNameRef::SideEffect => continue,
                };
                record_retained_binding(
                    graph,
                    target_file_ids,
                    (target_id, imported_name),
                    (from_path, !sym.is_type_only),
                    &mut retained,
                );
            }
        }
        for re_export in &from_module.re_exports {
            if re_export.imports_star() {
                continue;
            }
            record_retained_binding(
                graph,
                target_file_ids,
                (re_export.source_file, re_export.imported_name(graph)),
                (from_path, !re_export.is_type_only),
                &mut retained,
            );
        }
    }
    retained
}

/// Read the test-side references of each target export from `graph`, a
/// graph that has the test edges.
#[must_use]
fn collect_importers(
    graph: &ModuleGraph,
    test_side_ids: &FxHashSet<FileId>,
    targets: &[(PathBuf, String)],
) -> FxHashMap<(PathBuf, String), Vec<TestSideImporter>> {
    let modules: FxHashMap<&Path, &ModuleNode> = graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module))
        .collect();
    let target_file_ids: FxHashSet<FileId> = targets
        .iter()
        .filter_map(|(path, _)| modules.get(path.as_path()).map(|module| module.file_id))
        .collect();
    let retained = collect_retained_test_importers(graph, test_side_ids, &target_file_ids);

    let mut importers: FxHashMap<(PathBuf, String), Vec<TestSideImporter>> = FxHashMap::default();
    for (path, export_name) in targets {
        let Some(module) = modules.get(path.as_path()) else {
            continue;
        };
        let Some(export) = module
            .exports
            .iter()
            .find(|export| export.name.matches_str(export_name))
        else {
            continue;
        };
        let mut found: FxHashMap<&Path, bool> = FxHashMap::default();
        for reference in &export.references {
            if !test_side_ids.contains(&reference.from_file) {
                continue;
            }
            let Some(from) = graph.module(reference.from_file) else {
                continue;
            };
            *found.entry(from.path.as_path()).or_default() |=
                reference.namespace == ExportNamespace::Value;
        }
        if let Some(retained_for_export) = retained.get(&(module.file_id, export_name.as_str())) {
            for (&from_path, &is_value) in retained_for_export {
                *found.entry(from_path).or_default() |= is_value;
            }
        }
        if found.is_empty() {
            continue;
        }
        let mut list: Vec<TestSideImporter> = found
            .into_iter()
            .map(|(path, value)| TestSideImporter {
                path: path.to_path_buf(),
                value,
            })
            .collect();
        list.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        importers.insert((path.clone(), export_name.clone()), list);
    }
    importers
}

/// Set `test_importers` on each unused export, type, enum member and
/// dependency finding of a production run that a test-side file uses. Does
/// nothing outside production mode or when the run has no such finding.
/// Returns the elapsed scan time in milliseconds when the scan ran.
///
/// # Errors
///
/// Returns an error when the scan analysis fails.
pub(crate) fn attach_test_importers(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
    ctx: Option<ProductionScanContext<'_>>,
) -> EngineResult<Option<f64>> {
    if !config.production() {
        return Ok(None);
    }
    let targets = ScanTargets::of(results);
    if targets.is_empty() {
        return Ok(None);
    }
    let start = Instant::now();
    let mut imports = scan_with_context(config, &targets, ctx)?;
    let readers = std::mem::take(&mut imports.enum_members);
    for (finding, files) in results.unused_enum_members.iter_mut().zip(readers) {
        finding.test_importers = TestImporters::from_files(files);
    }
    let dependency_findings = results
        .unused_dependencies
        .iter_mut()
        .map(|finding| &mut finding.test_importers)
        .chain(
            results
                .unused_dev_dependencies
                .iter_mut()
                .map(|finding| &mut finding.test_importers),
        )
        .chain(
            results
                .unused_optional_dependencies
                .iter_mut()
                .map(|finding| &mut finding.test_importers),
        );
    let importers = std::mem::take(&mut imports.dependencies);
    for (test_importers, files) in dependency_findings.zip(importers) {
        *test_importers = TestImporters::from_files(files);
    }
    let importers_of = |export: &fallow_types::results::UnusedExport| {
        TestImporters::from_files(
            imports
                .importers(&export.path, &export.export_name)
                .iter()
                .map(|importer| importer.path.clone())
                .collect(),
        )
    };
    for finding in &mut results.unused_exports {
        finding.test_importers = importers_of(&finding.export);
    }
    for finding in &mut results.unused_types {
        finding.test_importers = importers_of(&finding.export);
    }
    Ok(Some(start.elapsed().as_secs_f64() * 1000.0))
}

/// Run the production test-side import scan with cancellation checks and return
/// its elapsed time in milliseconds, or `Ok(None)` when skipped.
pub(crate) fn attach_for_pipeline(
    results: &mut AnalysisResults,
    config: &ResolvedConfig,
    ctx: ProductionScanContext<'_>,
    stopped: &dyn Fn(&str) -> EngineResult<()>,
) -> EngineResult<Option<f64>> {
    if !config.production() {
        return Ok(None);
    }
    stopped("the test-side import scan")?;
    attach_test_importers(results, config, Some(ctx))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::{FallowConfig, OutputFormat};

    use super::{TestSideImporter, scan};

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent directory");
        }
        std::fs::write(path, content).expect("write fixture file");
    }

    fn write_runnerless_fixture(root: &Path) {
        write_file(
            root,
            "package.json",
            r#"{"name":"runnerless-scan","type":"module","main":"src/index.js"}"#,
        );
        write_file(
            root,
            "src/index.js",
            "import { usedInProd } from \"./lib.js\";\nconsole.log(usedInProd());\n",
        );
        write_file(
            root,
            "src/lib.js",
            "export const usedInProd = () => 1;\n\
             export const usedInTest = () => 2;\n\
             export const unreadImport = () => 3;\n\
             export const reExported = () => 4;\n\
             export const fromTestDir = () => 5;\n\
             export const viaHelper = () => 6;\n\
             export const orphanOnly = () => 7;\n\
             export const toolsOnly = () => 8;\n\
             export const dead = () => 9;\n",
        );
        write_file(
            root,
            "src/lib.test.js",
            "import test from \"node:test\";\n\
             import { usedInTest, unreadImport } from \"./lib.js\";\n\
             import { helper } from \"../tests/helper.js\";\n\
             export { reExported } from \"./lib.js\";\n\
             test(\"ok\", () => { usedInTest(); helper(); });\n",
        );
        write_file(
            root,
            "test/foo.js",
            "import test from \"node:test\";\n\
             import { fromTestDir } from \"../src/lib.js\";\n\
             test(\"dir\", () => { fromTestDir(); });\n",
        );
        write_file(
            root,
            "tests/helper.js",
            "import { viaHelper as value } from \"../src/lib.js\";\n\
             export const helper = () => value();\n",
        );
        write_file(
            root,
            "tests/orphan-helper.js",
            "import { orphanOnly } from \"../src/lib.js\";\nexport const h = () => orphanOnly();\n",
        );
        write_file(
            root,
            "tools/unused-helper.js",
            "import { toolsOnly } from \"../src/lib.js\";\nexport const t = () => toolsOnly();\n",
        );
    }

    #[test]
    fn scan_finds_importers_from_unseeded_test_files_and_skips_orphan_helpers() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        write_runnerless_fixture(root);

        let config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let lib_path = root.join("src/lib.js");
        let imports = scan(
            &config,
            &[
                (lib_path.clone(), "usedInTest".to_string()),
                (lib_path.clone(), "unreadImport".to_string()),
                (lib_path.clone(), "reExported".to_string()),
                (lib_path.clone(), "fromTestDir".to_string()),
                (lib_path.clone(), "viaHelper".to_string()),
                (lib_path.clone(), "orphanOnly".to_string()),
                (lib_path.clone(), "toolsOnly".to_string()),
                (lib_path.clone(), "dead".to_string()),
            ],
        )
        .expect("test-side import scan succeeds");

        let lib_test = vec![TestSideImporter {
            path: root.join("src/lib.test.js"),
            value: true,
        }];
        assert_eq!(imports.importers(&lib_path, "usedInTest"), lib_test);
        assert_eq!(imports.importers(&lib_path, "unreadImport"), lib_test);
        assert_eq!(imports.importers(&lib_path, "reExported"), lib_test);
        assert_eq!(
            imports.importers(&lib_path, "fromTestDir"),
            &[TestSideImporter {
                path: root.join("test/foo.js"),
                value: true,
            }]
        );
        assert_eq!(
            imports.importers(&lib_path, "viaHelper"),
            &[TestSideImporter {
                path: root.join("tests/helper.js"),
                value: true,
            }]
        );
        assert!(imports.importers(&lib_path, "orphanOnly").is_empty());
        assert!(imports.importers(&lib_path, "toolsOnly").is_empty());
        assert!(imports.importers(&lib_path, "dead").is_empty());
    }

    fn write_reused_scan_fixture(root: &Path) {
        write_file(
            root,
            "package.json",
            r#"{"name":"reused-scan","type":"module","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
        );
        write_file(
            root,
            "src/index.ts",
            "import { usedInProd } from \"./lib\";\n\
             import { barrelProd } from \"./barrel\";\n\
             console.log(usedInProd(), barrelProd());\n",
        );
        write_file(
            root,
            "src/lib.ts",
            "export const usedInProd = () => 1;\n\
             export const usedInTest = () => 2;\n\
             export const viaBarrel = () => 3;\n\
             export const viaHelper = () => 4;\n\
             export const deadExport = () => 5;\n\
             export type TestOnlyType = { id: string };\n\
             export type DeadType = { unused: boolean };\n",
        );
        write_file(
            root,
            "src/barrel.ts",
            "export const barrelProd = () => 10;\n\
             export { viaBarrel } from \"./lib\";\n",
        );
        write_file(
            root,
            "src/lib.test.ts",
            "import { usedInTest, type TestOnlyType } from \"./lib\";\n\
             import { viaBarrel } from \"./barrel\";\n\
             import { helper } from \"../tests/helper\";\n\
             const item: TestOnlyType = { id: \"a\" };\n\
             console.log(usedInTest(), viaBarrel(), helper(), item);\n",
        );
        write_file(
            root,
            "tests/helper.ts",
            "import { viaHelper } from \"../src/lib\";\n\
             export const helper = () => viaHelper();\n",
        );
    }

    fn collect_test_importers_map(
        results: &fallow_types::results::AnalysisResults,
    ) -> rustc_hash::FxHashMap<(std::path::PathBuf, String), Vec<std::path::PathBuf>> {
        results
            .unused_exports
            .iter()
            .map(|finding| (&finding.export, finding.test_importers.as_ref()))
            .chain(
                results
                    .unused_types
                    .iter()
                    .map(|finding| (&finding.export, finding.test_importers.as_ref())),
            )
            .map(|(export, importers)| {
                let files: Vec<std::path::PathBuf> =
                    importers.map_or_else(Vec::new, |ti| ti.files.clone());
                ((export.path.clone(), export.export_name.clone()), files)
            })
            .collect()
    }

    #[test]
    fn production_reused_scan_matches_standalone_scan_and_records_timing() {
        use fallow_config::ResolvedConfigFlags;

        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        write_reused_scan_fixture(root);

        for no_cache in [true, false] {
            let cache_dir = tempfile::tempdir().expect("cache dir");
            let mut config = FallowConfig::default().resolve(
                root.to_path_buf(),
                OutputFormat::Json,
                1,
                no_cache,
                true,
                None,
            );
            config.cache_dir = cache_dir.path().to_path_buf();
            config.runtime = config.runtime.with(ResolvedConfigFlags::PRODUCTION);

            let session = crate::session::AnalysisSession::from_config_without_run(config.clone())
                .expect("production session");
            let analysis = session
                .analyze_dead_code_with_artifacts(false, true)
                .expect("production analysis");

            let timings = analysis.timings.as_ref().expect("timings retained");
            assert!(
                timings.test_side_scan_ms.is_some_and(|ms| ms >= 0.0),
                "production run with unused exports must time test_side_scan_ms (no_cache={no_cache})"
            );

            let targets: Vec<(std::path::PathBuf, String)> = analysis
                .results
                .unused_exports
                .iter()
                .map(|finding| &finding.export)
                .chain(
                    analysis
                        .results
                        .unused_types
                        .iter()
                        .map(|finding| &finding.export),
                )
                .map(|export| (export.path.clone(), export.export_name.clone()))
                .collect();
            let standalone_cache_dir = tempfile::tempdir().expect("standalone cache dir");
            let mut standalone_config = config;
            standalone_config.cache_dir = standalone_cache_dir.path().to_path_buf();
            standalone_config.runtime = standalone_config
                .runtime
                .with(ResolvedConfigFlags::NO_CACHE);
            let standalone = scan(&standalone_config, &targets).expect("standalone scan");
            let actual = collect_test_importers_map(&analysis.results);

            for (path, name) in &targets {
                let expected_files: Vec<std::path::PathBuf> = standalone
                    .importers(path, name)
                    .iter()
                    .map(|importer| importer.path.clone())
                    .collect();
                assert_eq!(
                    actual.get(&(path.clone(), name.clone())),
                    Some(&expected_files),
                    "mismatch for {name} (no_cache={no_cache})"
                );
            }

            let lib_path = root.join("src/lib.ts");
            assert_eq!(
                actual.get(&(lib_path.clone(), "usedInTest".to_string())),
                Some(&vec![root.join("src/lib.test.ts")])
            );
            assert_eq!(
                actual.get(&(lib_path.clone(), "viaBarrel".to_string())),
                Some(&vec![root.join("src/lib.test.ts")])
            );
            assert_eq!(
                actual.get(&(lib_path.clone(), "viaHelper".to_string())),
                Some(&vec![root.join("tests/helper.ts")])
            );
            assert_eq!(
                actual.get(&(lib_path.clone(), "TestOnlyType".to_string())),
                Some(&vec![root.join("src/lib.test.ts")])
            );
            assert_eq!(
                actual.get(&(lib_path.clone(), "deadExport".to_string())),
                Some(&Vec::new())
            );
            assert_eq!(
                actual.get(&(lib_path, "DeadType".to_string())),
                Some(&Vec::new())
            );
        }
    }

    #[test]
    fn non_production_run_omits_test_side_scan_timing() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        write_reused_scan_fixture(root);

        let non_prod_config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let non_prod_session =
            crate::session::AnalysisSession::from_config_without_run(non_prod_config)
                .expect("non-prod session");
        let non_prod_analysis = non_prod_session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("non-prod analysis");
        assert!(
            non_prod_analysis
                .timings
                .as_ref()
                .expect("timings retained")
                .test_side_scan_ms
                .is_none(),
            "non-production run must not set test_side_scan_ms"
        );
    }

    #[test]
    fn production_scan_preserves_cache_isolation_and_tracks_test_edits() {
        use fallow_config::ResolvedConfigFlags;

        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        write_reused_scan_fixture(root);

        let cache_dir = tempfile::tempdir().expect("cache dir");
        let make_config = |production: bool| {
            let mut config = FallowConfig::default().resolve(
                root.to_path_buf(),
                OutputFormat::Json,
                1,
                false,
                true,
                None,
            );
            config.cache_dir = cache_dir.path().to_path_buf();
            config.runtime = config
                .runtime
                .with_value(ResolvedConfigFlags::PRODUCTION, production);
            config
        };

        // Cold production run populates both the production cache and the
        // isolated test-side-scan subfolder cache.
        let prod_first =
            crate::session::AnalysisSession::from_config_without_run(make_config(true))
                .expect("prod session 1")
                .analyze_dead_code_with_artifacts(false, true)
                .expect("prod run 1");
        assert!(cache_dir.path().join("cache.bin").is_file());
        assert!(
            cache_dir
                .path()
                .join(super::SCAN_CACHE_DIR)
                .join("cache.bin")
                .is_file()
        );
        let lib_path = root.join("src/lib.ts");
        let first_map = collect_test_importers_map(&prod_first.results);
        assert_eq!(
            first_map.get(&(lib_path.clone(), "usedInTest".to_string())),
            Some(&vec![root.join("src/lib.test.ts")])
        );

        // A default (non-production) run sharing the same cache root must not
        // report exports used by tests as unused.
        let default_run =
            crate::session::AnalysisSession::from_config_without_run(make_config(false))
                .expect("default session")
                .analyze_dead_code_with_artifacts(false, true)
                .expect("default run");
        assert!(
            default_run
                .results
                .unused_exports
                .iter()
                .all(|finding| finding.export.export_name != "usedInTest"),
            "default run must keep test-used export live"
        );

        // Editing the test file to stop importing `usedInTest` must invalidate
        // the isolated test-side-scan cache on the next production run.
        write_file(
            root,
            "src/lib.test.ts",
            "import { type TestOnlyType } from \"./lib\";\n\
             const item: TestOnlyType = { id: \"b\" };\n\
             console.log(item);\n",
        );
        let prod_second =
            crate::session::AnalysisSession::from_config_without_run(make_config(true))
                .expect("prod session 2")
                .analyze_dead_code_with_artifacts(false, true)
                .expect("prod run 2");
        let second_map = collect_test_importers_map(&prod_second.results);
        assert_eq!(
            second_map.get(&(lib_path.clone(), "usedInTest".to_string())),
            Some(&Vec::new()),
            "removed test import must disappear after test edit"
        );
        assert_eq!(
            second_map.get(&(lib_path, "TestOnlyType".to_string())),
            Some(&vec![root.join("src/lib.test.ts")])
        );
    }

    fn assert_reused_matches_standalone(root: &Path) {
        use fallow_config::ResolvedConfigFlags;

        let prod_cache = tempfile::tempdir().expect("prod cache");
        let mut config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        config.cache_dir = prod_cache.path().to_path_buf();
        config.runtime = config.runtime.with(ResolvedConfigFlags::PRODUCTION);

        let analysis = crate::session::AnalysisSession::from_config_without_run(config.clone())
            .expect("prod session")
            .analyze_dead_code_with_artifacts(false, true)
            .expect("prod analysis");

        let targets: Vec<(std::path::PathBuf, String)> = analysis
            .results
            .unused_exports
            .iter()
            .map(|finding| &finding.export)
            .chain(
                analysis
                    .results
                    .unused_types
                    .iter()
                    .map(|finding| &finding.export),
            )
            .map(|export| (export.path.clone(), export.export_name.clone()))
            .collect();
        assert!(!targets.is_empty(), "fixture must produce unused exports");

        let standalone_cache = tempfile::tempdir().expect("standalone cache");
        let mut standalone_config = config;
        standalone_config.cache_dir = standalone_cache.path().to_path_buf();
        let standalone = scan(&standalone_config, &targets).expect("standalone scan");
        let actual = collect_test_importers_map(&analysis.results);

        for (path, name) in &targets {
            let expected: Vec<std::path::PathBuf> = standalone
                .importers(path, name)
                .iter()
                .map(|importer| importer.path.clone())
                .collect();
            assert_eq!(
                actual.get(&(path.clone(), name.clone())),
                Some(&expected),
                "reused scan diverged from standalone scan for {}::{name}",
                path.display()
            );
        }
    }

    #[test]
    fn reused_scan_preserves_conditional_package_import_targets_to_excluded_fixtures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write_file(
            root,
            "package.json",
            r##"{
                "name": "cond-imports",
                "type": "module",
                "main": "src/index.ts",
                "devDependencies": {"vitest": "^3.0.0"},
                "imports": {
                    "#service": {
                        "default": "./src/service.ts",
                        "browser": "./src/mock.fixture.ts"
                    }
                }
            }"##,
        );
        write_file(
            root,
            "src/index.ts",
            "import { live } from './lib';\nconsole.log(live());\n",
        );
        write_file(
            root,
            "src/lib.ts",
            "export const live = () => 1;\nexport const fixtureOnly = () => 2;\n",
        );
        write_file(root, "src/service.ts", "export const service = () => 1;\n");
        write_file(
            root,
            "src/mock.fixture.ts",
            "import { fixtureOnly } from './lib';\nexport const service = () => fixtureOnly();\n",
        );
        write_file(
            root,
            "src/helper.ts",
            "import { service } from '#service';\nexport const runHelper = () => service();\n",
        );
        write_file(
            root,
            "src/helper.test.ts",
            "import { runHelper } from './helper';\nconsole.log(runHelper());\n",
        );

        assert_reused_matches_standalone(root);

        let mut config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        config.runtime = config
            .runtime
            .with(fallow_config::ResolvedConfigFlags::PRODUCTION);
        let analysis = crate::session::AnalysisSession::from_config_without_run(config)
            .expect("prod session")
            .analyze_dead_code_with_artifacts(false, true)
            .expect("prod analysis");
        let map = collect_test_importers_map(&analysis.results);
        assert_eq!(
            map.get(&(root.join("src/lib.ts"), "fixtureOnly".to_string())),
            Some(&vec![root.join("src/mock.fixture.ts")])
        );
    }

    #[test]
    fn reused_scan_matches_standalone_when_tsconfig_aliases_conflict_across_prod_and_tests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write_file(
            root,
            "package.json",
            r#"{"name":"alias-conflict","type":"module","main":"src/a/entry.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
        );
        write_file(
            root,
            "src/a/tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"shared":["./target_a.ts"]}}}"#,
        );
        write_file(
            root,
            "src/a/target_a.ts",
            "export const fromA = () => 1;\nexport const usedInA = () => 2;\n",
        );
        write_file(
            root,
            "src/a/entry.ts",
            "import { usedInA } from 'shared';\nconsole.log(usedInA());\n",
        );
        write_file(
            root,
            "src/b/tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"shared":["./target_b.ts"]}}}"#,
        );
        write_file(root, "src/b/target_b.ts", "export const fromB = () => 3;\n");
        write_file(
            root,
            "src/b/first.test.ts",
            "import { fromB } from 'shared';\nconsole.log(fromB());\n",
        );
        write_file(
            root,
            "src/c/second.test.ts",
            "import { fromA } from 'shared';\nconsole.log(fromA());\n",
        );

        assert_reused_matches_standalone(root);
    }

    #[cfg(unix)]
    #[test]
    fn reused_scan_matches_standalone_when_production_file_symlinks_to_excluded_fixture() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical tempdir");
        write_file(
            &root,
            "package.json",
            r#"{"name":"symlink-fixture","type":"module","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
        );
        write_file(
            &root,
            "src/lib.ts",
            "export const live = () => 1;\nexport const fixtureUsed = () => 2;\n",
        );
        write_file(
            &root,
            "src/z.fixture.ts",
            "import { fixtureUsed } from './lib';\nexport const run = () => fixtureUsed();\n",
        );
        std::os::unix::fs::symlink(root.join("src/z.fixture.ts"), root.join("src/a.ts"))
            .expect("create symlink");
        write_file(
            &root,
            "src/index.ts",
            "import { live } from './lib';\nconsole.log(live());\n",
        );
        write_file(
            &root,
            "src/helper.ts",
            "import { run } from './z.fixture';\nexport const callFixture = () => run();\n",
        );
        write_file(
            &root,
            "src/helper.test.ts",
            "import { callFixture } from './helper';\nconsole.log(callFixture());\n",
        );

        assert_reused_matches_standalone(&root);
    }

    #[test]
    fn partial_scan_after_graph_cache_skip_does_not_persist_incomplete_graph_cache() {
        use crate::installed_reads::InstalledReadRecording;
        use crate::thread_pool::in_audit_pool;

        // Keep a sibling recording open across both scans and the preset edit.
        let other = in_audit_pool(InstalledReadRecording::start);
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical tempdir");
        let own = in_audit_pool(|| {
            let recording = InstalledReadRecording::start();
            scan_after_skip(&root);
            recording.reads()
        });
        for (reads, expected) in [(own, true), (other.reads(), false)] {
            assert_eq!(
                reads.files.keys().any(|path| path.starts_with(&root)),
                expected
            );
            assert_eq!(reads.lookups.keys().any(|(dir, _)| dir == &root), expected);
        }
    }

    fn scan_after_skip(root: &Path) {
        use fallow_config::ResolvedConfigFlags;

        write_file(
            root,
            "package.json",
            r#"{"name":"skip-cache","type":"module","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
        );
        // A tsconfig preset resolved through a package `main` file that is not
        // covered by the graph cache key triggers `graph_cache_skip`
        // (`uncovered-tsconfig`).
        write_file(
            root,
            "node_modules/preset/package.json",
            r#"{"name":"preset","main":"other.json"}"#,
        );
        write_file(
            root,
            "node_modules/preset/other.json",
            r#"{"compilerOptions":{"baseUrl":"../..","paths":{"@target":["src/lib.ts"]}}}"#,
        );
        write_file(root, "tsconfig.json", r#"{"extends":"preset"}"#);
        write_file(
            root,
            "src/index.ts",
            "import { live } from './lib';\nconsole.log(live());\n",
        );
        write_file(
            root,
            "src/lib.ts",
            "export const live = () => 1;\nexport const testOnly = () => 2;\n",
        );
        write_file(root, "src/alt.ts", "export const testOnly = () => 3;\n");
        write_file(
            root,
            "src/lib.test.ts",
            "import { testOnly } from '@target';\nconsole.log(testOnly());\n",
        );

        let cache_dir = tempfile::tempdir().expect("cache dir");
        let make_config = || {
            let mut config = FallowConfig::default().resolve(
                root.to_path_buf(),
                OutputFormat::Json,
                1,
                false,
                true,
                None,
            );
            config.cache_dir = cache_dir.path().to_path_buf();
            config.runtime = config.runtime.with(ResolvedConfigFlags::PRODUCTION);
            config
        };

        let first = crate::session::AnalysisSession::from_config_without_run(make_config())
            .expect("prod session 1")
            .analyze_dead_code_with_artifacts(false, true)
            .expect("prod analysis 1");
        let timings = first.timings.as_ref().expect("timings retained");
        assert!(
            timings.graph_cache_skip.is_some(),
            "fixture must trigger production graph_cache_skip"
        );
        assert!(
            !cache_dir
                .path()
                .join(super::SCAN_CACHE_DIR)
                .join("graph-cache.bin")
                .exists(),
            "partial resolution must never persist an incomplete test-side-scan graph cache"
        );
        let first_map = collect_test_importers_map(&first.results);
        assert_eq!(
            first_map.get(&(root.join("src/lib.ts"), "testOnly".to_string())),
            Some(&vec![root.join("src/lib.test.ts")])
        );

        // Retarget the uncovered preset to `src/alt.ts` and confirm the next
        // cached production run picks up the new resolution instead of stale
        // test-side attribution.
        write_file(
            root,
            "node_modules/preset/other.json",
            r#"{"compilerOptions":{"baseUrl":"../..","paths":{"@target":["src/alt.ts"]}}}"#,
        );
        let second = crate::session::AnalysisSession::from_config_without_run(make_config())
            .expect("prod session 2")
            .analyze_dead_code_with_artifacts(false, true)
            .expect("prod analysis 2");
        let second_map = collect_test_importers_map(&second.results);
        assert_eq!(
            second_map.get(&(root.join("src/lib.ts"), "testOnly".to_string())),
            Some(&Vec::new())
        );
    }
}
