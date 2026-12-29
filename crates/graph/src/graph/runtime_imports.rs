//! The imports of each module that load their target at runtime.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportLoadKind, ModuleLoadMechanism};

use super::import_elision::{BindingUse, ImporterElision};
use super::types::ModuleNode;
use super::{ImportElision, ImportedNameRef, ImportedSymbolRef, ModuleGraph};

/// The runtime import targets of each module. See
/// [`ModuleGraph::runtime_imports`].
#[derive(Debug)]
pub struct RuntimeImports {
    /// The sorted targets of each module, by the index of the module.
    targets: Vec<Vec<FileId>>,
}

impl RuntimeImports {
    /// The modules that `file` loads at runtime, in ascending order. Empty
    /// for a file that is not in the graph.
    #[must_use]
    pub fn of(&self, file: FileId) -> &[FileId] {
        self.targets
            .get(file.0 as usize)
            .map_or(&[][..], Vec::as_slice)
    }
}

impl ModuleGraph {
    /// The runtime import targets of every module.
    ///
    /// A type-only import, an import that TypeScript removes and a reference
    /// that does not load its target do not count. A lazy `import()` counts.
    /// The rule removes more than cycle detection does: also a namespace
    /// import that the file uses only in type positions, and a re-export that
    /// names only types. `elision_of` has the contract of
    /// [`ModuleGraph::find_cycles_accepting`].
    #[must_use]
    pub fn runtime_imports(
        &self,
        elision_of: &mut dyn FnMut(&Path) -> ImportElision,
    ) -> RuntimeImports {
        let targets = self
            .modules
            .iter()
            .map(|module| {
                let mut elision = ImporterElision::new(&module.path);
                let mut targets: Vec<FileId> = self
                    .edges
                    .range(module.edge_range())
                    .filter(|edge| {
                        edge.symbols.iter().any(|symbol| {
                            !symbol.is_type_only && symbol.loads_target() && {
                                let elision = elision.get(&module.path, elision_of);
                                !self.is_removed_import(edge.target, &symbol, module, elision)
                                    && !self.is_removed_whole_module(
                                        edge.target,
                                        &symbol,
                                        module,
                                        elision,
                                    )
                            }
                        })
                    })
                    .map(|edge| edge.target)
                    .collect();
                targets.sort_unstable_by_key(|id| id.0);
                targets.dedup();
                targets
            })
            .collect();
        RuntimeImports { targets }
    }

    /// Whether TypeScript removes `symbol`, a namespace import that `importer`
    /// never reads as a value or a re-export of names that are only types.
    fn is_removed_whole_module(
        &self,
        target: FileId,
        symbol: &ImportedSymbolRef<'_>,
        importer: &ModuleNode,
        elision: ImportElision,
    ) -> bool {
        if matches!(elision, ImportElision::Keep(_))
            || symbol.mechanism != ModuleLoadMechanism::EsModule
            || symbol.load_kind != ImportLoadKind::Static
        {
            return false;
        }
        match symbol.imported_name {
            // In a `.tsx` file the namespace can be the JSX factory of the
            // classic runtime (`import * as React`).
            ImportedNameRef::Namespace => {
                matches!(
                    symbol.binding_use,
                    BindingUse::TypeOnly | BindingUse::Unread
                ) && importer.path.extension().is_none_or(|it| it != "tsx")
            }
            // The edge of a re-export has no span. `import './x'` has one.
            ImportedNameRef::SideEffect if symbol.import_span.end == 0 => {
                let mut names = importer
                    .re_exports
                    .iter()
                    .filter(|re_export| re_export.source_file == target && !re_export.is_type_only)
                    .peekable();
                names.peek().is_some()
                    && names.all(|re_export| {
                        re_export.imported_name(self) != "*"
                            && self.names_only_a_type(target, re_export.imported_name(self))
                    })
            }
            _ => false,
        }
    }
}
