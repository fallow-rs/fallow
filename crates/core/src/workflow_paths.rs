//! Backend reads of the workflow path filter check
//! (`fallow project info --workflow-paths`).

use std::path::Path;

use crate::graph::{ModuleGraph, RuntimeImports};
use crate::graph_build::import_elision_configs::ImportElisionConfigs;

pub use crate::scripts::ci::read_workflow_files;

/// The runtime import targets of every module of `graph`. The compiler
/// options of the project decide which plain imports TypeScript removes.
#[must_use]
pub fn runtime_imports(graph: &ModuleGraph, root: &Path) -> RuntimeImports {
    let mut configs = ImportElisionConfigs::new(root);
    graph.runtime_imports(&mut |file| configs.elision_of(file))
}
