//! Attribution of import edges to the functions that an import names.
//!
//! `coverage upload-inventory` sends the result as `callerEdges`, and the
//! local runtime coverage report counts the importer files of each function
//! from it. One attribution for both keeps the local `caller_count` equal to
//! the count that Fallow Cloud derives from `callerEdges`.

use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::FxHashMap;

/// A raw importer edge from the module graph: `importer_file` imports
/// `symbol` from `callee_file`. Both paths are repo-relative posix paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImporterEdge {
    pub callee_file: String,
    pub importer_file: String,
    pub symbol: String,
}

/// The facts of one callee function that the attribution reads.
#[derive(Debug, Clone, Copy)]
pub struct CalleeFunction<'a> {
    /// Repo-relative posix path, the shape of [`ImporterEdge::callee_file`].
    pub file: &'a str,
    pub stable_id: &'a str,
    /// The name of the function that the inventory walker gives.
    pub name: &'a str,
    /// The module-scope binding that an export of the function can name.
    pub module_binding: Option<&'a str>,
    /// The walker named the function after the call that receives it.
    pub is_callback: bool,
}

/// Importer files per callee `stable_id`, with the symbols that each file
/// imports. Both levels are sorted, so the output is deterministic.
pub type AttributedImporters = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// Attribute raw importer edges to callee functions.
///
/// An imported symbol first matches the module-scope binding of a function in
/// the callee file (`export function f`, `export const f = () => {}`,
/// `export default function`). A function name can differ from its binding
/// (`const f = function inner() {}`), and a nested function or a callback can
/// have the same name as an export, so the binding is the exact match.
///
/// When no binding matches, the symbol matches the name of a function that
/// has no binding and is not a callback, for example a method of an exported
/// object. A callback that the walker names after its callee never matches:
/// no other file can import it.
///
/// `*` imports, side-effect imports and a symbol that names no function give
/// no attribution.
pub fn attribute_importers<'a>(
    functions: impl IntoIterator<Item = CalleeFunction<'a>>,
    edges: &[ImporterEdge],
) -> AttributedImporters {
    let mut by_binding: FxHashMap<(&str, &str), Vec<&str>> = FxHashMap::default();
    let mut by_name: FxHashMap<(&str, &str), Vec<&str>> = FxHashMap::default();
    for func in functions {
        if let Some(binding) = func.module_binding {
            by_binding
                .entry((func.file, binding))
                .or_default()
                .push(func.stable_id);
        } else if !func.is_callback {
            by_name
                .entry((func.file, func.name))
                .or_default()
                .push(func.stable_id);
        }
    }

    let mut acc = AttributedImporters::new();
    for edge in edges {
        let key = (edge.callee_file.as_str(), edge.symbol.as_str());
        let Some(stable_ids) = by_binding.get(&key).or_else(|| by_name.get(&key)) else {
            continue;
        };
        for stable_id in stable_ids {
            acc.entry((*stable_id).to_owned())
                .or_default()
                .entry(edge.importer_file.clone())
                .or_default()
                .insert(edge.symbol.clone());
        }
    }
    acc
}
