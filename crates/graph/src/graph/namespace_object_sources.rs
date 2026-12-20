//! The modules that a namespace object exposes through the re-exports of its
//! module. The namespace object walk of Phase 2c
//! (`namespace_re_exports::credit_namespace_object`) follows them.

use fallow_types::discover::FileId;

use super::types::ModuleNode;
use super::{EffectiveExportResolution, ExportNamespace, ModuleGraph};

/// The modules whose exports `module` exposes, with whether each one is
/// exposed as a whole namespace object. A plain `export *` exposes only named
/// exports. An `export * as` line exposes the whole object of its source, and
/// so does a named re-export that forwards such a namespace from another
/// module (`export { deep } from './m'`, where `./m` has
/// `export * as deep from './target'`). A name `default` reaches nobody when
/// `module` itself is only behind a plain `export *`.
pub(super) fn exposed_star_sources<'a>(
    graph: &'a ModuleGraph,
    module: &'a ModuleNode,
    whole_object: bool,
) -> impl Iterator<Item = (FileId, bool)> + 'a {
    module.re_exports.iter().filter_map(move |re| {
        if re.exports_star() {
            return (re.imports_star()).then_some((re.source_file, false));
        }
        if !whole_object && re.exported_name == super::symbols::SymId::DEFAULT {
            return None;
        }
        if re.imports_star() {
            return Some((re.source_file, true));
        }
        forwarded_namespace_source(
            graph,
            module.file_id,
            graph.edges.arena.get(re.exported_name),
        )
        .map(|source| (source, true))
    })
}

/// The target module of the namespace object that `file_id` exports as
/// `exported_name`, when that export resolves to an `export * as` line.
fn forwarded_namespace_source(
    graph: &ModuleGraph,
    file_id: FileId,
    exported_name: &str,
) -> Option<FileId> {
    [ExportNamespace::Value, ExportNamespace::Type]
        .into_iter()
        .find_map(
            |namespace| match graph.resolve_export(file_id, exported_name, namespace) {
                EffectiveExportResolution::Unique(binding) => binding.namespace_source(),
                _ => None,
            },
        )
}
