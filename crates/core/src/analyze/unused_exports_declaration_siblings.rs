//! Declaration files that type a JS module next to them.
//!
//! TypeScript types an import of `./x.mjs` with the sibling `x.d.mts`. The
//! same pairing applies to `x.js` with `x.d.ts`, and to `x.cjs` with
//! `x.d.cts`. The graph attaches the import edge only to the JS module, so
//! the exports of the declaration file get no references. Under
//! `includeEntryExports`, which checks the exports of the declaration file
//! (an entry point), each of these exports would report as unused.
//!
//! [`declaration_sibling_credit`] collects, for each such declaration file,
//! the export names that the importers of its JS sibling use. A member read on
//! a namespace import of the sibling (`ns.Opts`) uses the name of the member.
//! A `usedExports` rule on the path of the sibling also credits the
//! declaration file, through [`runtime_sibling_path`].

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::ModuleInfo;

use crate::discover::FileId;
use crate::graph::{ImportedNameRef, ModuleGraph, ModuleNode};

use super::{ReferenceView, export_has_reachable_reference, export_name_str};

/// Each declaration suffix with the extension of the JS module it types.
const DECLARATION_RUNTIME_PAIRS: &[(&str, &str)] =
    &[(".d.ts", "js"), (".d.mts", "mjs"), (".d.cts", "cjs")];

/// The used export names of each declaration file, keyed by its `FileId`.
pub(super) type DeclarationSiblingCredit = FxHashMap<FileId, FxHashSet<String>>;

/// Map each declaration file whose JS sibling is a graph module to the names
/// that the reachable importers of that sibling use.
///
/// A name counts when a reachable importer imports it from the sibling by
/// name or as the default, reads it as a member of a namespace import of the
/// sibling, or when the export of the sibling with that name has a reachable
/// reference.
///
/// `infos_by_id` is the `FileId` map of `modules` when the caller has one;
/// otherwise the function builds it, and only when a declaration pair exists.
pub(super) fn declaration_sibling_credit(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    infos_by_id: Option<&FxHashMap<FileId, &ModuleInfo>>,
) -> DeclarationSiblingCredit {
    let pairs: Vec<(FileId, PathBuf)> = graph
        .modules()
        .iter()
        .filter_map(|module| runtime_sibling_path(&module.path).map(|path| (module.file_id, path)))
        .collect();
    if pairs.is_empty() {
        return DeclarationSiblingCredit::default();
    }
    let by_path: FxHashMap<&Path, FileId> = graph
        .modules()
        .iter()
        .map(|module| (module.path.as_path(), module.file_id))
        .collect();
    let built: FxHashMap<FileId, &ModuleInfo>;
    let infos = if let Some(infos) = infos_by_id {
        infos
    } else {
        built = modules.iter().map(|info| (info.file_id, info)).collect();
        &built
    };
    pairs
        .into_iter()
        .filter_map(|(declaration, sibling)| {
            let runtime = *by_path.get(sibling.as_path())?;
            let names = used_names_of(graph, infos, runtime);
            (!names.is_empty()).then_some((declaration, names))
        })
        .collect()
}

/// The path of the JS module that the declaration file at `path` types, or
/// `None` when `path` is no declaration file.
pub(super) fn runtime_sibling_path(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    DECLARATION_RUNTIME_PAIRS.iter().find_map(|(suffix, ext)| {
        let stem = name.strip_suffix(suffix)?;
        (!stem.is_empty()).then(|| path.with_file_name(format!("{stem}.{ext}")))
    })
}

fn used_names_of(
    graph: &ModuleGraph,
    infos: &FxHashMap<FileId, &ModuleInfo>,
    runtime: FileId,
) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let mut seen_importers = FxHashSet::default();
    for &importer in graph.importers_of(runtime) {
        if !seen_importers.insert(importer) || !is_reachable_module(graph, importer) {
            continue;
        }
        for (target, symbols) in graph.outgoing_symbol_edges(importer) {
            if target != runtime {
                continue;
            }
            for symbol in symbols {
                match symbol.imported_name {
                    ImportedNameRef::Named(name) => {
                        names.insert(name.to_owned());
                    }
                    ImportedNameRef::Default => {
                        names.insert("default".to_string());
                    }
                    ImportedNameRef::Namespace => {
                        if let Some(info) = infos.get(&importer) {
                            names.extend(namespace_members_read(info, symbol.local_name));
                        }
                    }
                    ImportedNameRef::SideEffect => {}
                }
            }
        }
    }
    if let Some(module) = graph.module(runtime) {
        names.extend(
            module
                .exports
                .iter()
                .filter(|export| {
                    export_has_reachable_reference(graph, module, export, ReferenceView::All)
                })
                .map(|export| export_name_str(&export.name).to_string()),
        );
    }
    names
}

/// The members that `info` reads on the namespace local `local`
/// (`ns.Opts` reads `Opts`). An empty local is a whole-module edge with no
/// binding to read through.
fn namespace_members_read<'a>(
    info: &'a ModuleInfo,
    local: &'a str,
) -> impl Iterator<Item = String> + 'a {
    info.member_accesses
        .iter()
        .filter(move |access| !local.is_empty() && access.object == local)
        .map(|access| access.member.clone())
}

fn is_reachable_module(graph: &ModuleGraph, file_id: FileId) -> bool {
    graph
        .modules()
        .get(file_id.0 as usize)
        .is_some_and(ModuleNode::is_reachable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_sibling_path_pairs_each_declaration_suffix() {
        for (declaration, runtime) in [
            ("src/lib.d.ts", "src/lib.js"),
            ("src/lib.d.mts", "src/lib.mjs"),
            ("src/lib.d.cts", "src/lib.cjs"),
        ] {
            assert_eq!(
                runtime_sibling_path(Path::new(declaration)),
                Some(PathBuf::from(runtime)),
                "{declaration}"
            );
        }
    }

    #[test]
    fn runtime_sibling_path_ignores_other_files() {
        for path in ["src/lib.ts", "src/lib.mjs", "src/.d.ts"] {
            assert_eq!(runtime_sibling_path(Path::new(path)), None, "{path}");
        }
    }
}
