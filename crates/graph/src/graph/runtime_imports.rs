//! The imports of each module that load their target at runtime.

use std::path::Path;

use fallow_types::discover::FileId;

use super::import_elision::RuntimeSymbols;
use super::{ImportElision, ModuleGraph};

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
    /// Cycle detection uses the same rule. `elision_of` has the contract of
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
                let mut runtime = RuntimeSymbols::new(self, module);
                let mut targets: Vec<FileId> = self
                    .edges
                    .range(module.edge_range())
                    .filter(|edge| {
                        edge.symbols
                            .iter()
                            .any(|symbol| runtime.loads(edge.target, &symbol, elision_of))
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
}
