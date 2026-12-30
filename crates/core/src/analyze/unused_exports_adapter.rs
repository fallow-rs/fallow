//! Star re-export overlays in duplicate-export groups.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::graph::{EffectiveExportResolution, ImportedNameRef, ModuleGraph, ModuleNode};

use super::ExportEntry;

#[cfg(test)]
thread_local! {
    /// The re-exports, edges and symbols that this thread read, for the test of
    /// how the work grows with a barrel.
    pub(super) static WALK_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[inline]
fn walk_step() {
    #[cfg(test)]
    WALK_STEPS.with(|steps| steps.set(steps.get() + 1));
}

/// For each module and name, the modules that it imports the name from under
/// another local name and also star re-exports. Only these imports can make a
/// module an overlay.
///
/// One index serves each group. A walk over the imports and re-exports of a
/// module for each of its names costs work that grows with the cube of the size
/// of a barrel.
pub(super) struct AliasedStarImports<'g> {
    targets: FxHashMap<(FileId, &'g str), Vec<FileId>>,
}

impl<'g> AliasedStarImports<'g> {
    pub(super) fn collect(graph: &'g ModuleGraph) -> Self {
        let mut targets: FxHashMap<(FileId, &'g str), Vec<FileId>> = FxHashMap::default();
        for module in graph.modules() {
            let starred = star_re_export_sources(module);
            if starred.is_empty() {
                continue;
            }
            for (target, symbols) in graph.outgoing_edge_symbols(module.file_id) {
                walk_step();
                if !starred.contains(&target) {
                    continue;
                }
                for symbol in symbols {
                    walk_step();
                    if let ImportedNameRef::Named(imported) = symbol.imported_name
                        && symbol.local_name != imported
                        && !symbol.import_span.is_empty()
                    {
                        targets
                            .entry((module.file_id, imported))
                            .or_default()
                            .push(target);
                    }
                }
            }
        }
        Self { targets }
    }

    fn of<'n>(&'n self, module: FileId, name: &'n str) -> &'n [FileId] {
        self.targets.get(&(module, name)).map_or(&[], Vec::as_slice)
    }
}

/// The group files that are overlays of another group member.
///
/// An overlay imports `export_name` under another local name from a module
/// whose export resolves to another group member, declares its own
/// `export_name`, and also declares `export * from` that same module. An
/// example is `import { Package as NativePackage } from "../native.js"`,
/// `export * from "../native.js"` and
/// `export class Package extends NativePackage {}`. The overlay re-exports the
/// full surface of the origin and replaces one binding, as a re-export chain
/// member does. Thus it is not an independent origin. Only a static named
/// import counts. A re-export or a dynamic import pattern has an empty import
/// span. When a third module exports the same name independently, the finding
/// stays between the origin and that module.
///
/// A module that imports the name under an alias and declares its own export,
/// but does not star re-export the origin module, is a wrapper. Importers see
/// two exports with different behavior, so a wrapper stays in the group
/// (issue #4024).
///
/// A file is an overlay only when its overlay links reach a group member that
/// is not an overlay itself. Two modules that import the name from each other
/// form a cycle without an origin. Both stay in the group, so the finding is
/// not lost.
pub(super) fn star_re_export_overlays(
    entries: &[ExportEntry],
    export_name: &str,
    graph: &ModuleGraph,
    aliased_star_imports: &AliasedStarImports<'_>,
) -> FxHashSet<FileId> {
    let group_files: FxHashSet<FileId> = entries.iter().map(|e| e.file_id).collect();
    let mut wrapped: FxHashMap<FileId, FxHashSet<FileId>> = FxHashMap::default();
    for entry in entries {
        let targets = wrapped.entry(entry.file_id).or_default();
        targets.extend(wrapped_group_origins(
            entry,
            export_name,
            &group_files,
            graph,
            aliased_star_imports,
        ));
    }

    let mut grounded: FxHashSet<FileId> = wrapped
        .iter()
        .filter(|(_, targets)| targets.is_empty())
        .map(|(&file, _)| file)
        .collect();
    let origins = grounded.clone();
    loop {
        let reached: Vec<FileId> = wrapped
            .iter()
            .filter(|(file, targets)| {
                !grounded.contains(*file) && targets.iter().any(|t| grounded.contains(t))
            })
            .map(|(&file, _)| file)
            .collect();
        if reached.is_empty() {
            break;
        }
        grounded.extend(reached);
    }
    grounded.retain(|file| !origins.contains(file));
    grounded
}

/// The other group members whose `export_name` the module of `entry` imports
/// under another local name from a module that it also star re-exports.
fn wrapped_group_origins<'a>(
    entry: &'a ExportEntry,
    export_name: &'a str,
    group_files: &'a FxHashSet<FileId>,
    graph: &'a ModuleGraph,
    aliased_star_imports: &'a AliasedStarImports<'_>,
) -> impl Iterator<Item = FileId> + 'a {
    aliased_star_imports
        .of(entry.file_id, export_name)
        .iter()
        .flat_map(move |&target| {
            entry.namespaces().iter().filter_map(move |&namespace| {
                match graph.resolve_export(target, export_name, namespace) {
                    EffectiveExportResolution::Unique(binding)
                        if binding.origin_file() != entry.file_id
                            && group_files.contains(&binding.origin_file()) =>
                    {
                        Some(binding.origin_file())
                    }
                    _ => None,
                }
            })
        })
}

/// The modules that `module` declares `export * from`. A namespace re-export
/// (`export * as ns from`) does not re-export the full surface and does not
/// count. A star edge that the graph layer synthesizes has an empty span and
/// does not count.
fn star_re_export_sources(module: &ModuleNode) -> FxHashSet<FileId> {
    module
        .re_exports
        .iter()
        .inspect(|_| walk_step())
        .filter(|edge| edge.imports_star() && edge.exports_star() && !edge.span.is_empty())
        .map(|edge| edge.source_file)
        .collect()
}
