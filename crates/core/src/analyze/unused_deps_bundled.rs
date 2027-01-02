use std::borrow::Cow;
use std::path::Path;

use fallow_config::{PackageJson, ResolvedConfig};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{discover::FileId, graph::ModuleGraph};

use super::super::bundle_externalization::source_sets_packages_external;
use super::{
    SourceOverrides, WorkspaceManifest, WorkspaceOwnershipIndex, collect_build_files,
    is_production_module,
};

impl WorkspaceManifest<'_> {
    /// Whether a consumer can only use the source of this workspace, not a
    /// package that it installs from a registry.
    const fn is_inlined(&self) -> bool {
        self.is_source_only || self.is_unnamed
    }
}

/// Whether a package is private or has a TypeScript file as its runtime entry.
/// Node does not run TypeScript from `node_modules`, so a consumer has to bundle
/// such a package.
///
/// The `.` subpath of `exports` decides when there is one, because a package can
/// add compiled files for some subpaths. Without a `.` subpath, each subpath
/// must name TypeScript, because a consumer can import a compiled one. A
/// `publishConfig` that replaces the entry or the directory describes a
/// different, published package.
pub(super) fn is_source_only(pkg: &PackageJson) -> bool {
    if pkg.private == Some(true) {
        return true;
    }
    let replaces_entry = pkg.publish_config.as_ref().is_some_and(|publish| {
        ["main", "module", "exports", "directory"]
            .iter()
            .any(|field| publish.get(field).is_some())
    });
    if replaces_entry {
        return false;
    }
    let Some(exports) = &pkg.exports else {
        let entries: Vec<&str> = [&pkg.main, &pkg.module]
            .into_iter()
            .filter_map(Option::as_deref)
            .collect();
        return all_typescript(&entries);
    };
    let subpaths = exports
        .as_object()
        .filter(|map| map.keys().any(|key| key.starts_with('.')));
    match subpaths {
        Some(map) => match map.get(".") {
            Some(entry) => all_typescript(&runtime_targets(entry)),
            None => {
                let targets: Vec<&str> = map
                    .values()
                    .flat_map(runtime_targets)
                    .filter(|target| !has_suffix(target, ASSET_SUFFIXES))
                    .collect();
                all_typescript(&targets)
            }
        },
        None => all_typescript(&runtime_targets(exports)),
    }
}

/// The files that one `exports` entry names, without those of the `types`
/// conditions.
fn runtime_targets(entry: &serde_json::Value) -> Vec<&str> {
    match entry {
        serde_json::Value::String(target) => vec![target],
        serde_json::Value::Array(targets) => targets.iter().flat_map(runtime_targets).collect(),
        serde_json::Value::Object(conditions) => conditions
            .iter()
            .filter(|(condition, _)| !condition.starts_with("types"))
            .flat_map(|(_, target)| runtime_targets(target))
            .collect(),
        _ => Vec::new(),
    }
}

/// Files that a source-only package and a compiled package both export as they
/// are, such as `./package.json`.
const ASSET_SUFFIXES: &[&str] = &[".json", ".css", ".scss", ".sass", ".less"];

fn has_suffix(target: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| target.ends_with(suffix))
}

fn all_typescript(targets: &[&str]) -> bool {
    !targets.is_empty()
        && targets.iter().all(|target| {
            has_suffix(target, &[".ts", ".tsx", ".mts", ".cts"])
                && !has_suffix(target, &[".d.ts", ".d.mts", ".d.cts"])
        })
}

/// Build bundling signal derived from a workspace's `package.json` scripts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceBundleMode {
    /// No bundler script detected.
    None,
    /// A script invokes a bundler that can inline shared workspace source.
    Bundles,
    /// A script bundles with every package left external
    /// (`bun build --packages=external`, `esbuild --packages=external`).
    Externalizes,
}

pub(super) fn workspace_bundle_mode(pkg: &PackageJson) -> WorkspaceBundleMode {
    let Some(scripts) = pkg.scripts.as_ref() else {
        return WorkspaceBundleMode::None;
    };
    if scripts
        .values()
        .any(|script| crate::scripts::script_externalizes_packages(script))
    {
        WorkspaceBundleMode::Externalizes
    } else if scripts
        .values()
        .any(|script| crate::scripts::command_args::script_bundles_workspace(script))
    {
        WorkspaceBundleMode::Bundles
    } else {
        WorkspaceBundleMode::None
    }
}

/// Indices of the workspaces whose build leaves every package external.
///
/// The signal is explicit: a package script that runs
/// `bun build --packages=external` or `esbuild --packages=external`, or a build
/// file that imports `esbuild` and sets `packages: 'external'`. A build file is
/// a program file that a package script of the workspace runs with a node
/// runner outside test mode and that does not look like a test, or a module of
/// the same workspace that a build file imports (statically or dynamically).
/// Other files, such as a test that calls esbuild, do not change how the
/// workspace is built. Without a signal, a private sibling is assumed to be
/// bundled.
pub(super) fn collect_externalizing_workspaces(
    graph: &ModuleGraph,
    manifests: &[WorkspaceManifest<'_>],
    ownership: &WorkspaceOwnershipIndex,
    source_overrides: Option<&SourceOverrides>,
) -> FxHashSet<usize> {
    let mut externalizing: FxHashSet<usize> = manifests
        .iter()
        .enumerate()
        .filter(|(_, manifest)| manifest.bundle_mode == WorkspaceBundleMode::Externalizes)
        .map(|(index, _)| index)
        .collect();
    let Some(file_ids) = graph.package_usage.get("esbuild") else {
        return externalizing;
    };
    let candidates: FxHashSet<usize> = file_ids
        .iter()
        .filter_map(|id| ownership.workspace_index_for_file(*id))
        .filter(|index| !externalizing.contains(index))
        .collect();
    if candidates.is_empty() {
        return externalizing;
    }
    let build_files = collect_build_files(graph, manifests, ownership, &candidates);
    let mut checked: FxHashSet<FileId> = FxHashSet::default();
    for id in file_ids {
        let Some(index) = ownership.workspace_index_for_file(*id) else {
            continue;
        };
        if externalizing.contains(&index) || !checked.insert(*id) {
            continue;
        }
        if !build_files.contains(id) {
            continue;
        }
        let Some(module) = graph.module(*id) else {
            continue;
        };
        let source = match source_overrides.and_then(|sources| sources.get(&module.path)) {
            Some(text) => Some(Cow::Borrowed(text.as_str())),
            None => std::fs::read_to_string(&module.path).ok().map(Cow::Owned),
        };
        if source.is_some_and(|source| source_sets_packages_external(&source, &module.path)) {
            externalizing.insert(index);
        }
    }
    externalizing
}

/// Config file prefixes at a workspace root that indicate the workspace bundles
/// its output.
const BUNDLER_CONFIG_PREFIXES: &[&str] = &[
    "tsdown.config.",
    "rolldown.config.",
    "tsup.config.",
    "vite.config.",
    "rollup.config.",
    "webpack.config.",
    "rspack.config.",
    "rsbuild.config.",
    "rslib.config.",
    "build.config.",
];

/// Packages a consumer workspace inherits from bundled private or unnamed
/// workspaces, separated by dependency category.
#[derive(Default)]
pub(super) struct BundledWorkspacePackages<'a> {
    /// Credited to `dependencies`, `optionalDependencies`, and
    /// `devDependencies`: declared private siblings plus private/unnamed
    /// workspace source reached from runtime-reachable production files.
    pub(super) production: FxHashSet<&'a str>,
    /// Credited only to `devDependencies`: private/unnamed workspace source
    /// reached from non-production reachable files (such as test or config
    /// files).
    pub(super) dev_only: FxHashSet<&'a str>,
}

impl BundledWorkspacePackages<'_> {
    fn is_empty(&self) -> bool {
        self.production.is_empty() && self.dev_only.is_empty()
    }
}

/// Reverse index: workspace root -> third-party packages that workspace inherits
/// from the private or unnamed siblings its build inlines.
///
/// A private or unnamed sibling is never installed from a registry, so a
/// consumer that depends on it or bundles its source directly needs the
/// sibling's third-party packages resolvable from the consumer's manifest. See
/// discussion #2244. A sibling with a TypeScript entry (`is_source_only`) counts
/// as private here, because its author can leave out `"private": true` (issue
/// #8046).
///
/// Credit flows through two paths, both restricted to private or unnamed
/// workspaces because a published sibling brings its own dependency tree:
/// 1. Declared private siblings (transitively by manifest name), crediting
///    packages the sibling both imports and declares in a shipped category.
/// 2. Resolved runtime source edges (such as TypeScript path aliases or
///    relative imports) from a consumer with positive bundle evidence into
///    private or unnamed workspace files, crediting runtime value package
///    imports in the reached files unless the owning workspace declares them
///    only in `devDependencies`. Production seeds credit shipped dependencies;
///    non-production reachable seeds credit only `devDependencies`.
///
/// A consumer in `externalizing` leaves every package out of its bundle, so it
/// does not inline a sibling and gets no credit.
pub(super) fn collect_bundled_workspace_usage<'a>(
    graph: &'a ModuleGraph,
    config: &ResolvedConfig,
    manifests: &[WorkspaceManifest<'a>],
    ownership: &WorkspaceOwnershipIndex,
    workspace_used_packages: &FxHashMap<&'a Path, FxHashSet<&'a str>>,
    externalizing: &FxHashSet<usize>,
) -> FxHashMap<&'a Path, BundledWorkspacePackages<'a>> {
    if !manifests.iter().any(WorkspaceManifest::is_inlined) {
        return FxHashMap::default();
    }

    let private_by_name: FxHashMap<&str, usize> = manifests
        .iter()
        .enumerate()
        .filter(|(_, manifest)| manifest.is_source_only && !manifest.is_unnamed)
        .map(|(index, manifest)| (manifest.name.as_str(), index))
        .collect();
    let source_index = PrivateSourceBundleIndex::new(graph, config, manifests, ownership);

    use rayon::prelude::*;
    manifests
        .par_iter()
        .enumerate()
        .filter(|(index, _)| !externalizing.contains(index))
        .map(|(index, consumer)| {
            let mut bundled = BundledWorkspacePackages {
                production: bundled_packages_for(
                    index,
                    consumer,
                    manifests,
                    &private_by_name,
                    workspace_used_packages,
                ),
                dev_only: FxHashSet::default(),
            };
            source_index.extend_bundled_packages_for(index, &mut bundled);
            (consumer.root, bundled)
        })
        .filter(|(_, bundled)| !bundled.is_empty())
        .collect()
}

/// Walk the private-sibling closure reachable from one consumer workspace and
/// return the packages those siblings actually import.
///
/// A package is credited only when the sibling both imports it and declares it
/// in a shipped category, so a sibling's own unused declaration cannot mask a
/// finding in the consumer, and a sibling's `devDependencies` stay out.
fn bundled_packages_for<'a>(
    consumer_index: usize,
    consumer: &WorkspaceManifest<'a>,
    manifests: &[WorkspaceManifest<'a>],
    private_by_name: &FxHashMap<&str, usize>,
    workspace_used_packages: &FxHashMap<&'a Path, FxHashSet<&'a str>>,
) -> FxHashSet<&'a str> {
    let private_siblings = |manifest: &WorkspaceManifest<'a>| -> Vec<usize> {
        manifest
            .declared
            .iter()
            .filter_map(|dep| private_by_name.get(dep.as_str()).copied())
            .collect()
    };

    let mut bundled: FxHashSet<&str> = FxHashSet::default();
    let mut visited: FxHashSet<usize> = FxHashSet::default();
    visited.insert(consumer_index);
    let mut pending = private_siblings(consumer);

    while let Some(index) = pending.pop() {
        if !visited.insert(index) {
            continue;
        }
        let sibling = &manifests[index];
        if let Some(imported) = workspace_used_packages.get(&sibling.root) {
            bundled.extend(
                imported
                    .iter()
                    .copied()
                    .filter(|package| sibling.shipped.contains(*package)),
            );
        }
        pending.extend(private_siblings(sibling));
    }

    bundled
}

/// Precomputed per-workspace seed lists, bundle evidence, and per-file runtime
/// package usage for private or unnamed workspaces.
struct PrivateSourceBundleIndex<'a, 'm> {
    graph: &'a ModuleGraph,
    manifests: &'m [WorkspaceManifest<'a>],
    ownership: &'m WorkspaceOwnershipIndex,
    production_files_by_workspace: Vec<Vec<FileId>>,
    non_production_files_by_workspace: Vec<Vec<FileId>>,
    has_bundler_config: Vec<bool>,
    runtime_packages_by_private_file: FxHashMap<FileId, Vec<&'a str>>,
}

impl<'a, 'm> PrivateSourceBundleIndex<'a, 'm> {
    fn new(
        graph: &'a ModuleGraph,
        config: &ResolvedConfig,
        manifests: &'m [WorkspaceManifest<'a>],
        ownership: &'m WorkspaceOwnershipIndex,
    ) -> Self {
        let mut production_files_by_workspace = vec![Vec::new(); manifests.len()];
        let mut non_production_files_by_workspace = vec![Vec::new(); manifests.len()];
        let mut has_bundler_config = vec![false; manifests.len()];

        for module in graph.modules() {
            let Some(ws_index) = ownership.workspace_index_for_file(module.file_id) else {
                continue;
            };
            if !has_bundler_config[ws_index]
                && is_workspace_bundler_config(&module.path, manifests[ws_index].root)
            {
                has_bundler_config[ws_index] = true;
            }
            if is_production_module(module, config) {
                production_files_by_workspace[ws_index].push(module.file_id);
            } else if module.is_reachable() {
                non_production_files_by_workspace[ws_index].push(module.file_id);
            }
        }

        let runtime_packages_by_private_file =
            collect_private_file_runtime_packages(graph, manifests, ownership);

        Self {
            graph,
            manifests,
            ownership,
            production_files_by_workspace,
            non_production_files_by_workspace,
            has_bundler_config,
            runtime_packages_by_private_file,
        }
    }

    fn has_bundle_evidence(&self, consumer_index: usize) -> bool {
        self.manifests[consumer_index].bundle_mode == WorkspaceBundleMode::Bundles
            || self.has_bundler_config[consumer_index]
    }

    fn extend_bundled_packages_for(
        &self,
        consumer_index: usize,
        bundled: &mut BundledWorkspacePackages<'a>,
    ) {
        if self.runtime_packages_by_private_file.is_empty()
            || !self.has_bundle_evidence(consumer_index)
        {
            return;
        }
        if let Some(prod_seeds) = self.production_files_by_workspace.get(consumer_index) {
            self.collect_reached_packages(consumer_index, prod_seeds, &mut bundled.production);
        }
        if let Some(dev_seeds) = self.non_production_files_by_workspace.get(consumer_index) {
            self.collect_reached_packages(consumer_index, dev_seeds, &mut bundled.dev_only);
        }
    }

    fn collect_reached_packages(
        &self,
        consumer_index: usize,
        seeds: &[FileId],
        out: &mut FxHashSet<&'a str>,
    ) {
        if seeds.is_empty() {
            return;
        }
        let mut visited: FxHashSet<FileId> = FxHashSet::default();
        let mut pending: Vec<FileId> = Vec::new();
        for &source in seeds {
            self.enqueue_private_targets(source, consumer_index, &mut visited, &mut pending);
        }

        while let Some(file_id) = pending.pop() {
            if let Some(packages) = self.runtime_packages_by_private_file.get(&file_id) {
                out.extend(packages.iter().copied());
            }
            self.enqueue_private_targets(file_id, consumer_index, &mut visited, &mut pending);
        }
    }

    fn enqueue_private_targets(
        &self,
        source: FileId,
        consumer_index: usize,
        visited: &mut FxHashSet<FileId>,
        pending: &mut Vec<FileId>,
    ) {
        for (target, symbols) in self.graph.outgoing_edge_symbols(source) {
            let runs_target = symbols.is_empty()
                || symbols.iter().any(|symbol| {
                    !symbol.is_type_only
                        && symbol.loads_target()
                        && symbol.load_kind().runs_at_runtime()
                });
            if !runs_target {
                continue;
            }
            let Some(target_ws) = self.ownership.workspace_index_for_file(target) else {
                continue;
            };
            if target_ws != consumer_index
                && self.manifests[target_ws].is_inlined()
                && visited.insert(target)
            {
                pending.push(target);
            }
        }
    }
}

/// Return `true` when `path` is a bundler config file at `workspace_root`.
fn is_workspace_bundler_config(path: &Path, workspace_root: &Path) -> bool {
    if path.parent() != Some(workspace_root) {
        return false;
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    BUNDLER_CONFIG_PREFIXES
        .iter()
        .any(|prefix| file_name.starts_with(prefix))
}

/// Map each file in a private or unnamed workspace to the third-party packages
/// it imports as runtime values (excluding type-only, asset-loader, and
/// build-time macro-only imports), while skipping explicit dev-only
/// declarations of the owning workspace.
fn collect_private_file_runtime_packages<'a>(
    graph: &'a ModuleGraph,
    manifests: &[WorkspaceManifest<'a>],
    ownership: &WorkspaceOwnershipIndex,
) -> FxHashMap<FileId, Vec<&'a str>> {
    let mut packages_by_private_file: FxHashMap<FileId, Vec<&'a str>> = FxHashMap::default();
    let mut per_file_counts: FxHashMap<FileId, (u32, u32)> = FxHashMap::default();

    for (package_name, file_ids) in &graph.package_usage {
        per_file_counts.clear();
        for id in file_ids {
            let Some(ws_index) = ownership.workspace_index_for_file(*id) else {
                continue;
            };
            let manifest = &manifests[ws_index];
            if !manifest.is_inlined() {
                continue;
            }
            if manifest.shipped.contains(package_name.as_str())
                || !manifest.declared.contains(package_name.as_str())
            {
                per_file_counts.entry(*id).or_default().0 += 1;
            }
        }
        if per_file_counts.is_empty() {
            continue;
        }

        let build_time_ids = graph
            .type_only_package_usage
            .get(package_name.as_str())
            .into_iter()
            .chain(graph.asset_package_usage.get(package_name.as_str()))
            .flatten();
        for id in build_time_ids {
            if let Some(counts) = per_file_counts.get_mut(id) {
                counts.1 += 1;
            }
        }

        for (&file_id, &(total, build_time)) in &per_file_counts {
            if total > build_time {
                packages_by_private_file
                    .entry(file_id)
                    .or_default()
                    .push(package_name.as_str());
            }
        }
    }

    packages_by_private_file
}
