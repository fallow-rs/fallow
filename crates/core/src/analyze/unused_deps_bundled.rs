use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{discover::FileId, graph::ModuleGraph};

use super::{WorkspaceManifest, WorkspaceOwnershipIndex};

/// Reverse index: workspace root -> third-party packages that workspace inherits
/// from the private or unnamed siblings its build inlines.
///
/// A private or unnamed sibling is never installed from a registry, so a
/// consumer that depends on it or imports its source directly bundles that
/// source. The package manager then has to resolve the sibling's own packages
/// from the consumer's manifest, which is why declaring them in the consumer is
/// correct rather than dead weight. See discussion #2244.
///
/// Credit flows through two paths, both restricted to private or unnamed
/// workspaces because a published sibling brings its own dependency tree:
/// 1. Declared private siblings (transitively by manifest name), crediting
///    packages the sibling both imports and declares in a shipped category.
/// 2. Resolved runtime source edges (such as TypeScript path aliases or
///    relative imports) into private or unnamed workspace files, crediting
///    packages imported by the reached files unless the owning workspace
///    declares them only as `devDependencies`.
///
/// A consumer in `externalizing` leaves every package out of its bundle, so it
/// does not inline a sibling and gets no credit.
pub(super) fn collect_bundled_workspace_usage<'a>(
    graph: &'a ModuleGraph,
    manifests: &[WorkspaceManifest<'a>],
    ownership: &WorkspaceOwnershipIndex,
    workspace_used_packages: &FxHashMap<&'a Path, FxHashSet<&'a str>>,
    externalizing: &FxHashSet<usize>,
) -> FxHashMap<&'a Path, FxHashSet<&'a str>> {
    if !manifests
        .iter()
        .any(WorkspaceManifest::is_private_or_unnamed)
    {
        return FxHashMap::default();
    }

    let private_by_name: FxHashMap<&str, usize> = manifests
        .iter()
        .enumerate()
        .filter(|(_, manifest)| manifest.is_private && !manifest.is_unnamed)
        .map(|(index, manifest)| (manifest.name.as_str(), index))
        .collect();
    let source_index = PrivateSourceBundleIndex::new(graph, manifests, ownership);

    use rayon::prelude::*;
    manifests
        .par_iter()
        .enumerate()
        .filter(|(index, _)| !externalizing.contains(index))
        .map(|(index, consumer)| {
            let mut bundled = bundled_packages_for(
                index,
                consumer,
                manifests,
                &private_by_name,
                workspace_used_packages,
            );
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

/// Precomputed per-workspace file lists and per-file package usage for private
/// or unnamed workspaces, used to credit packages imported by shared source
/// files that a consumer bundles through resolved runtime source edges.
struct PrivateSourceBundleIndex<'a, 'm> {
    graph: &'a ModuleGraph,
    manifests: &'m [WorkspaceManifest<'a>],
    ownership: &'m WorkspaceOwnershipIndex,
    files_by_workspace: Vec<Vec<FileId>>,
    packages_by_private_file: FxHashMap<FileId, Vec<&'a str>>,
}

impl<'a, 'm> PrivateSourceBundleIndex<'a, 'm> {
    fn new(
        graph: &'a ModuleGraph,
        manifests: &'m [WorkspaceManifest<'a>],
        ownership: &'m WorkspaceOwnershipIndex,
    ) -> Self {
        let mut files_by_workspace = vec![Vec::new(); manifests.len()];
        for module in graph.modules() {
            if let Some(ws_index) = ownership.workspace_index_for_file(module.file_id) {
                files_by_workspace[ws_index].push(module.file_id);
            }
        }

        let mut packages_by_private_file: FxHashMap<FileId, Vec<&'a str>> = FxHashMap::default();
        for (package_name, file_ids) in &graph.package_usage {
            for id in file_ids {
                let Some(ws_index) = ownership.workspace_index_for_file(*id) else {
                    continue;
                };
                let manifest = &manifests[ws_index];
                if !manifest.is_private_or_unnamed() {
                    continue;
                }
                if manifest.shipped.contains(package_name.as_str())
                    || !manifest.declared.contains(package_name.as_str())
                {
                    packages_by_private_file
                        .entry(*id)
                        .or_default()
                        .push(package_name.as_str());
                }
            }
        }

        Self {
            graph,
            manifests,
            ownership,
            files_by_workspace,
            packages_by_private_file,
        }
    }

    fn extend_bundled_packages_for(&self, consumer_index: usize, bundled: &mut FxHashSet<&'a str>) {
        if self.packages_by_private_file.is_empty() {
            return;
        }
        let Some(consumer_files) = self.files_by_workspace.get(consumer_index) else {
            return;
        };

        let mut visited: FxHashSet<FileId> = FxHashSet::default();
        let mut pending: Vec<FileId> = Vec::new();
        for &source in consumer_files {
            self.enqueue_private_targets(source, consumer_index, &mut visited, &mut pending);
        }

        while let Some(file_id) = pending.pop() {
            if let Some(packages) = self.packages_by_private_file.get(&file_id) {
                bundled.extend(packages.iter().copied());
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
                || symbols
                    .iter()
                    .any(|symbol| !symbol.is_type_only && symbol.loads_target());
            if !runs_target {
                continue;
            }
            let Some(target_ws) = self.ownership.workspace_index_for_file(target) else {
                continue;
            };
            if target_ws != consumer_index
                && self.manifests[target_ws].is_private_or_unnamed()
                && visited.insert(target)
            {
                pending.push(target);
            }
        }
    }
}
