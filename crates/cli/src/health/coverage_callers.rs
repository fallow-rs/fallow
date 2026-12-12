//! Per-function importer counts for the runtime coverage request.
//!
//! `caller_count` of a function is the number of production files that import
//! that function. Fallow Cloud derives the same count from the `callerEdges`
//! of the inventory upload, so this module applies the same three rules:
//!
//! 1. An import edge counts only for the function that the imported name binds
//!    (see [`attribute_importers`]).
//! 2. A test, mock, story, fixture or benchmark importer does not count.
//! 3. An importer with no function does not count. Such a file has no
//!    inventory function and no runtime row, so the cloud classifies it as a
//!    file that does not run in production (a script or a build config).

use std::path::Path;

use fallow_cov_protocol::function_identity_id;
use fallow_engine::module_graph::RetainedModuleGraph;
use fallow_types::discover::FileId;
use fallow_types::extract::{FunctionComplexity, ModuleInfo, is_synthetic_module_unit};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::coverage::RuntimeCoverageAnalysisInput;
use crate::coverage::caller_attribution::{CalleeFunction, ImporterEdge, attribute_importers};
use crate::coverage::inventory_walks_extension;

/// The production importer counts of the functions of the request modules.
pub(super) struct CallerIndex {
    /// Per module, the count of each function keyed by its `stable_id`. A
    /// function with no entry has no production importer.
    counts: FxHashMap<FileId, FxHashMap<String, u32>>,
}

impl CallerIndex {
    /// Count the importers of the functions of each module that `eligible`
    /// accepts (the module, its path and its root-relative path). Each module
    /// reads and parses its own source, so the modules run in parallel.
    pub(super) fn new(
        input: &RuntimeCoverageAnalysisInput<'_>,
        eligible: impl Fn(&ModuleInfo, &Path, &Path) -> bool + Sync,
    ) -> Self {
        let Some(graph) = input.analysis_output.graph.as_ref() else {
            return Self {
                counts: FxHashMap::default(),
            };
        };
        let production_files = production_files(input);
        let counts = input
            .modules
            .par_iter()
            .filter_map(|module| {
                let path = input.file_paths.get(&module.file_id)?;
                let relative = path.strip_prefix(input.root).unwrap_or(path);
                if !eligible(module, path, relative) {
                    return None;
                }
                let counts = module_counts(
                    graph,
                    &production_files,
                    module.file_id,
                    path,
                    &posix(relative),
                );
                (!counts.is_empty()).then_some((module.file_id, counts))
            })
            .collect();
        Self { counts }
    }

    /// The `caller_count` of one function of a module.
    pub(super) fn caller_count(
        &self,
        file_id: FileId,
        relative_posix: &str,
        function: &FunctionComplexity,
    ) -> u32 {
        let Some(counts) = self.counts.get(&file_id) else {
            return 0;
        };
        let stable_id =
            function_identity_id(relative_posix, function.identity_name(), function.line);
        counts
            .get(&stable_id)
            .or_else(|| counts.get(FILE_LEVEL_KEY))
            .copied()
            .unwrap_or(0)
    }
}

/// Repo-relative posix path of each production importer file: a file that is
/// not a test file and holds at least one function.
fn production_files(input: &RuntimeCoverageAnalysisInput<'_>) -> FxHashMap<FileId, String> {
    let test_files = test_file_globs();
    input
        .modules
        .iter()
        .filter(|module| {
            module
                .complexity
                .iter()
                .any(|function| !is_synthetic_module_unit(&function.name))
        })
        .filter_map(|module| {
            let path = input.file_paths.get(&module.file_id)?;
            let relative = posix(path.strip_prefix(input.root).unwrap_or(path));
            (!test_files.is_match(&relative)).then_some((module.file_id, relative))
        })
        .collect()
}

/// The production importer count of each function of one module.
fn module_counts(
    graph: &RetainedModuleGraph,
    production_files: &FxHashMap<FileId, String>,
    file_id: FileId,
    path: &Path,
    relative_posix: &str,
) -> FxHashMap<String, u32> {
    let mut importers = FxHashSet::default();
    let mut edges = Vec::new();
    for summary in graph.direct_importer_summaries(file_id) {
        let Some(importer_file) = production_files.get(&summary.source) else {
            continue;
        };
        for symbol in summary.symbols.iter().filter(|symbol| !symbol.type_only) {
            importers.insert(summary.source);
            edges.push(ImporterEdge {
                callee_file: relative_posix.to_owned(),
                importer_file: importer_file.clone(),
                symbol: symbol.imported.clone(),
            });
        }
    }
    if edges.is_empty() {
        return FxHashMap::default();
    }
    if !inventory_walks_extension(path) {
        return FxHashMap::from_iter([(
            FILE_LEVEL_KEY.to_owned(),
            saturating_u32(importers.len()),
        )]);
    }
    let Ok(source) = std::fs::read_to_string(path) else {
        return FxHashMap::default();
    };
    let entries = fallow_engine::source::inventory::walk_source(path, &source);
    let stable_ids: Vec<String> = entries
        .iter()
        .map(|entry| function_identity_id(relative_posix, &entry.name, entry.line))
        .collect();
    let functions = entries
        .iter()
        .zip(&stable_ids)
        .map(|(entry, stable_id)| CalleeFunction {
            file: relative_posix,
            stable_id,
            name: &entry.name,
            module_binding: entry.module_binding.as_deref(),
            is_callback: entry.is_callback,
        });
    attribute_importers(functions, &edges)
        .into_iter()
        .map(|(stable_id, files)| (stable_id, saturating_u32(files.len())))
        .collect()
}

/// Key of the count for every function of a file that the inventory walker
/// cannot parse (for example a Vue or Svelte file). The cloud has no
/// inventory function for such a file, so the count stays at file level.
const FILE_LEVEL_KEY: &str = "";

fn test_file_globs() -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pattern in fallow_engine::discover::test_file_patterns() {
        if let Ok(glob) = GlobBuilder::new(pattern).literal_separator(true).build() {
            builder.add(glob);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

fn posix(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

fn saturating_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
#[path = "coverage_caller_tests.rs"]
mod tests;
