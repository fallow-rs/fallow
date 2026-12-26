//! Per-function importer counts for the runtime coverage request.
//!
//! `caller_count` of a function is the number of production files that import
//! that function. Fallow Cloud derives the same count from the `callerEdges`
//! of the inventory upload, so this module follows the same steps:
//!
//! 1. Attribute each import edge to the function that the imported name binds
//!    (see [`attribute_importers`]), on the inventory entries of the file.
//! 2. Keep the first [`MAX_CALLER_SITES_PER_FN`] importer files in path order,
//!    as the upload does.
//! 3. Count the production files among them. A test file (the test paths of
//!    Fallow Cloud) does not count. A file outside the inventory does not
//!    count: the cloud classifies it as a file that does not run in
//!    production, for example a script or a build config.

use std::path::Path;

use crate::module_graph::RetainedModuleGraph;
use fallow_types::discover::FileId;
use fallow_types::extract::{
    FunctionComplexity, ModuleInfo, is_synthetic_module_unit, is_synthetic_template_unit,
};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::RuntimeInventoryInput;
use super::caller_attribution::{
    CalleeFunction, ImporterEdge, MAX_CALLER_SITES_PER_FN, attribute_importers, merge_same_identity,
};
use super::extension_supported as inventory_walks_extension;

/// The production importer counts of the functions of the request modules.
pub(super) struct CallerIndex {
    modules: FxHashMap<FileId, ModuleCallers>,
}

/// The production importer counts of the functions of one module.
#[derive(Default)]
struct ModuleCallers {
    /// Count per inventory `local_key`. A function with no entry has no
    /// production importer.
    by_local_key: FxHashMap<String, u32>,
    /// Inventory `local_key` per (line, source hash). The inventory walker and
    /// the complexity walker can give one function different names (for
    /// example `exports.f = () => {}`), but they hash the same source. `None`
    /// when two inventory entries with different ids share the key.
    local_key_by_source: FxHashMap<(u32, String), Option<String>>,
    /// Count for every function of a file that the inventory walker cannot
    /// parse (for example an MDX file). The cloud has no inventory function
    /// for such a file, so its rows get no count from the cloud.
    file_level: Option<u32>,
}

/// The project files that import edges can name.
struct ImporterFiles {
    /// Repo-relative posix path of each module.
    paths: FxHashMap<FileId, String>,
    /// The production files: inventory files that are not test files.
    production: FxHashSet<String>,
}

impl CallerIndex {
    /// Count the importers of the functions of each module that `eligible`
    /// accepts (the module, its path and its root-relative path). Each module
    /// reads and parses its own source, so the modules run in parallel.
    pub(super) fn new(
        input: &RuntimeInventoryInput<'_>,
        eligible: impl Fn(&ModuleInfo, &Path, &Path) -> bool + Sync,
    ) -> Self {
        let Some(graph) = input.analysis_output.graph.as_ref() else {
            return Self {
                modules: FxHashMap::default(),
            };
        };
        let files = importer_files(input);
        let modules = input
            .modules
            .par_iter()
            .filter_map(|module| {
                let path = input.file_paths.get(&module.file_id)?;
                let relative = files.paths.get(&module.file_id)?;
                if !eligible(module, path, path.strip_prefix(input.root).unwrap_or(path)) {
                    return None;
                }
                let callers = module_callers(graph, &files, module.file_id, path, relative)?;
                Some((module.file_id, callers))
            })
            .collect();
        Self { modules }
    }

    /// The `caller_count` of one function of a module.
    pub(super) fn caller_count(&self, file_id: FileId, function: &FunctionComplexity) -> u32 {
        let Some(callers) = self.modules.get(&file_id) else {
            return 0;
        };
        if let Some(count) = callers.file_level {
            return count;
        }
        let by_source = function.source_hash.as_ref().and_then(|hash| {
            callers
                .local_key_by_source
                .get(&(function.line, hash.clone()))
                .and_then(Option::as_ref)
        });
        let local_key = by_source
            .cloned()
            .unwrap_or_else(|| format!("{}:{}", function.line, function.identity_name()));
        callers.by_local_key.get(&local_key).copied().unwrap_or(0)
    }
}

fn read_inventory_source(path: &Path) -> Option<String> {
    fallow_io::read_guard::read_to_string_bounded(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()
}

/// Whether the inventory has a function of the component at `path`. The
/// complexity units of a component also hold template functions and the
/// functions of an Astro client `<script>`, which are not in the inventory.
/// Each other file type gives `true`: its units are its inventory functions.
fn component_has_inventory_function(path: &Path) -> bool {
    let is_component = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "vue" | "svelte" | "astro"));
    !is_component
        || read_inventory_source(path)
            .is_some_and(|source| !crate::source::inventory::walk_source(path, &source).is_empty())
}

fn importer_files(input: &RuntimeInventoryInput<'_>) -> ImporterFiles {
    let mut paths = FxHashMap::default();
    let mut production = FxHashSet::default();
    for module in input.modules {
        let Some(path) = input.file_paths.get(&module.file_id) else {
            continue;
        };
        let relative = posix(path.strip_prefix(input.root).unwrap_or(path));
        let in_inventory = inventory_walks_extension(path)
            && module.complexity.iter().any(|function| {
                !is_synthetic_module_unit(&function.name)
                    && !is_synthetic_template_unit(&function.name)
            });
        if in_inventory && !is_cloud_test_path(&relative) && component_has_inventory_function(path)
        {
            production.insert(relative.clone());
        }
        paths.insert(module.file_id, relative);
    }
    ImporterFiles { paths, production }
}

/// The importer counts of one module, or `None` when no file imports a
/// symbol of it.
fn module_callers(
    graph: &RetainedModuleGraph,
    files: &ImporterFiles,
    file_id: FileId,
    path: &Path,
    relative_posix: &str,
) -> Option<ModuleCallers> {
    let mut edges = Vec::new();
    for summary in graph.direct_importer_summaries(file_id) {
        let Some(importer_file) = files.paths.get(&summary.source) else {
            continue;
        };
        for symbol in summary.symbols.iter().filter(|symbol| !symbol.type_only) {
            edges.push(ImporterEdge {
                callee_file: relative_posix.to_owned(),
                importer_file: importer_file.clone(),
                symbol: symbol.imported.clone(),
            });
        }
    }
    if edges.is_empty() {
        return None;
    }
    if !inventory_walks_extension(path) {
        let production: FxHashSet<&str> = edges
            .iter()
            .map(|edge| edge.importer_file.as_str())
            .filter(|file| files.production.contains(*file))
            .collect();
        return Some(ModuleCallers {
            file_level: Some(saturating_u32(production.len())),
            ..ModuleCallers::default()
        });
    }
    let source = read_inventory_source(path)?;
    let entries = crate::source::inventory::walk_source(path, &source);
    let mut local_key_by_source: FxHashMap<(u32, String), Option<String>> = FxHashMap::default();
    for entry in &entries {
        let Some(hash) = &entry.source_hash else {
            continue;
        };
        let local_key = format!("{}:{}", entry.line, entry.name);
        local_key_by_source
            .entry((entry.line, hash.clone()))
            .and_modify(|known| {
                if known.as_ref() != Some(&local_key) {
                    *known = None;
                }
            })
            .or_insert_with(|| Some(local_key.clone()));
    }
    let entries = merge_same_identity(entries);
    let local_keys: Vec<String> = entries
        .iter()
        .map(|entry| format!("{}:{}", entry.line, entry.name))
        .collect();
    let functions = entries
        .iter()
        .zip(&local_keys)
        .map(|(entry, local_key)| CalleeFunction {
            file: relative_posix,
            stable_id: local_key,
            name: &entry.name,
            module_binding: entry.module_binding.as_deref(),
            is_callback: entry.is_callback,
        });
    let by_local_key = attribute_importers(functions, &edges)
        .into_iter()
        .map(|(local_key, importers)| {
            let production = importers
                .keys()
                .take(MAX_CALLER_SITES_PER_FN)
                .filter(|file| files.production.contains(*file))
                .count();
            (local_key, saturating_u32(production))
        })
        .collect();
    Some(ModuleCallers {
        by_local_key,
        local_key_by_source,
        file_level: None,
    })
}

/// Whether Fallow Cloud calls a repo-relative path a test, mock or story
/// file: a folder `__tests__`, `__mocks__`, `test`, `tests` or `e2e`, or a
/// `.test`, `.spec` or `.stories` file with an extension `[cm]?[jt]sx?`.
fn is_cloud_test_path(relative_posix: &str) -> bool {
    let (folders, file) = relative_posix
        .rsplit_once('/')
        .unwrap_or(("", relative_posix));
    folders
        .split('/')
        .any(|folder| matches!(folder, "__tests__" | "__mocks__" | "test" | "tests" | "e2e"))
        || is_cloud_test_file(file)
}

fn is_cloud_test_file(file: &str) -> bool {
    let Some((stem, extension)) = file.rsplit_once('.') else {
        return false;
    };
    let extension = extension.strip_prefix(['c', 'm']).unwrap_or(extension);
    matches!(extension, "js" | "ts" | "jsx" | "tsx")
        && [".test", ".spec", ".stories"]
            .iter()
            .any(|suffix| stem.ends_with(suffix))
}

fn posix(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

fn saturating_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_has_inventory_function_rejects_oversized_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("Huge.vue");
        let prefix = b"<script setup>\nexport function f() { return 1; }\n</script>\n";
        let total = usize::try_from(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES).unwrap() + 1;
        let mut content = vec![b' '; total];
        content[..prefix.len()].copy_from_slice(prefix);
        std::fs::write(&path, &content).expect("write oversized vue file");
        assert!(
            !component_has_inventory_function(&path),
            "component_has_inventory_function must refuse files above DEFAULT_MAX_READ_BYTES"
        );
    }
}
