//! A named re-export can read an export through `export *` barrels. The module
//! that it names then declares nothing, so without the modules behind the
//! barrel a kept-export check misses the declaration.

use std::path::Path;

use fallow_graph::graph::{ModuleGraph, ModuleNode};
use fallow_types::discover::FileId;
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::module_graph::{NamedReExport, RetainedModuleGraph};

/// For each re-export that reaches an unused export through `export *`, add a
/// copy that reads the module of that export. The copy has the same statement,
/// so it stays or goes with the original.
///
/// `ModuleGraph::resolve_export` gives only the origin of a name. A named
/// re-export between two stars must stay too, so this walks each step.
pub(super) fn follow_star_forwards(
    graph: &RetainedModuleGraph,
    results: &AnalysisResults,
    re_exports: &mut Vec<NamedReExport>,
) {
    let stars = StarGraph::new(graph.as_graph());
    let unused = stars.unused_by_module(results);
    let mut names_by_source: FxHashMap<&Path, FxHashSet<&str>> = FxHashMap::default();
    for re_export in re_exports.iter() {
        names_by_source
            .entry(&re_export.source_path)
            .or_default()
            .insert(&re_export.imported_name);
    }

    let mut forwards: FxHashMap<(&Path, &str), Vec<&Path>> = FxHashMap::default();
    for (source, names) in names_by_source {
        let Some(&start) = stars.ids.get(source) else {
            continue;
        };
        // One walk for each source, and not for each name that it gives.
        let reachable = stars.reachable_from(start);
        for export in reachable.iter().filter_map(|id| unused.get(id)).flatten() {
            if names.contains(export.name) && stars.forwards(start, export, &reachable) {
                forwards
                    .entry((source, export.name))
                    .or_default()
                    .push(export.path);
            }
        }
    }

    let copies: Vec<NamedReExport> = re_exports
        .iter()
        .flat_map(|re_export| {
            forwards
                .get(&(
                    re_export.source_path.as_path(),
                    re_export.imported_name.as_str(),
                ))
                .into_iter()
                .flatten()
                .map(|source| NamedReExport {
                    source_path: source.to_path_buf(),
                    ..re_export.clone()
                })
        })
        .collect();
    re_exports.extend(copies);
}

/// An unused export, in the module that declares it or forwards it by name.
struct UnusedName<'a> {
    module: FileId,
    path: &'a Path,
    name: &'a str,
    is_type: bool,
}

/// The `export * from` edges, in both directions.
pub(super) struct StarGraph<'a> {
    graph: &'a ModuleGraph,
    ids: FxHashMap<&'a Path, FileId>,
    barrels: FxHashMap<FileId, Vec<FileId>>,
}

impl<'a> StarGraph<'a> {
    pub(super) fn new(graph: &'a ModuleGraph) -> Self {
        let mut ids = FxHashMap::default();
        let mut barrels: FxHashMap<FileId, Vec<FileId>> = FxHashMap::default();
        for node in graph.modules() {
            ids.insert(node.path.as_path(), node.file_id);
            for source in star_sources(node) {
                barrels.entry(source).or_default().push(node.file_id);
            }
        }
        Self {
            graph,
            ids,
            barrels,
        }
    }

    pub(super) fn module_at(&self, path: &Path) -> Option<&'a ModuleNode> {
        self.graph.module(*self.ids.get(path)?)
    }

    /// The modules that forward the export `name` of `module` through
    /// `export *`, on one level. `export *` does not forward `default`.
    pub(super) fn star_barrels(
        &self,
        module: FileId,
        name: &str,
        is_type: bool,
    ) -> impl Iterator<Item = FileId> {
        self.barrels
            .get(&module)
            .filter(|_| name != "default")
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&barrel| {
                self.graph
                    .module(barrel)
                    .is_some_and(|node| !hides(node, name, is_type))
            })
    }

    fn unused_by_module<'r>(
        &self,
        results: &'r AnalysisResults,
    ) -> FxHashMap<FileId, Vec<UnusedName<'r>>> {
        let values = results.unused_exports.iter().map(|f| (&f.export, false));
        let types = results.unused_types.iter().map(|f| (&f.export, true));
        let mut unused: FxHashMap<FileId, Vec<UnusedName<'_>>> = FxHashMap::default();
        for (export, is_type) in values.chain(types) {
            // `export *` does not forward `default`.
            if export.export_name != "default"
                && let Some(&module) = self.ids.get(export.path.as_path())
            {
                unused.entry(module).or_default().push(UnusedName {
                    module,
                    path: &export.path,
                    name: &export.export_name,
                    is_type,
                });
            }
        }
        unused
    }

    /// The modules that `start` reads through `export *`, on one or more levels.
    fn reachable_from(&self, start: FileId) -> FxHashSet<FileId> {
        let mut reachable = FxHashSet::default();
        let mut pending = vec![start];
        while let Some(module) = pending.pop() {
            let sources = self.graph.module(module).into_iter().flat_map(star_sources);
            pending.extend(sources.filter(|&source| reachable.insert(source)));
        }
        reachable
    }

    /// Whether `start` forwards `export`: no module on the way, `start`
    /// included, exports the name itself.
    fn forwards(
        &self,
        start: FileId,
        export: &UnusedName<'_>,
        reachable: &FxHashSet<FileId>,
    ) -> bool {
        let mut seen = FxHashSet::from_iter([export.module]);
        let mut pending = vec![export.module];
        while let Some(module) = pending.pop() {
            for &barrel in self.barrels.get(&module).into_iter().flatten() {
                if (barrel != start && !reachable.contains(&barrel))
                    || !seen.insert(barrel)
                    || self
                        .graph
                        .module(barrel)
                        .is_none_or(|node| hides(node, export.name, export.is_type))
                {
                    continue;
                }
                if barrel == start {
                    return true;
                }
                pending.push(barrel);
            }
        }
        false
    }
}

fn star_sources(node: &ModuleNode) -> impl Iterator<Item = FileId> + '_ {
    node.re_exports
        .iter()
        .filter(|edge| edge.exports_star())
        .map(|edge| edge.source_file)
}

/// Whether the module exports `name` itself, which hides the `name` of its
/// `export *` sources. A type does not hide a value.
fn hides(node: &ModuleNode, name: &str, is_type: bool) -> bool {
    node.exports.iter().any(|export| {
        (is_type || !export.is_type_only)
            // An empty span marks a placeholder that the graph adds for a star.
            && export.span != oxc_span::Span::default()
            && export.name.matches_str(name)
    })
}
