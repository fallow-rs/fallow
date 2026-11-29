//! The files that a test file, a runner setup file or a runner config module
//! reaches through static imports. The result cache of a mutation run keys
//! on their content.
//!
//! The traversal follows each graph edge and ignores `vi.mock`. The result is
//! a superset of the files that a test loads, so a change to a replaced
//! module also changes the key. Dynamic imports that the graph does not
//! resolve, and files that a test reads, are not in the result.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use rustc_hash::FxHashMap;

use super::RUNNER_CONFIG_MODULES;
use crate::graph::{ImportedSymbol, ModuleGraph};
use crate::module_graph::relative_key_path;
use crate::source::ModuleInfo;

/// The reach of the test files of a plan. Each test file maps to indices
/// into one shared, sorted file list, so a large project does not repeat
/// each path for each test file.
#[derive(Debug, Default)]
pub(super) struct TestReach {
    pub(super) files: Vec<String>,
    pub(super) reach: BTreeMap<String, Vec<u32>>,
}

/// The graph indices that `starts` reach, including `starts`. `seen` must
/// have one `false` slot for each module, and is `false` again on return.
fn reached(graph: &ModuleGraph, starts: &[FileId], seen: &mut [bool]) -> Vec<usize> {
    reached_through(starts, seen, |file| graph.edges_for(file))
}

/// The graph indices that `starts` reach through the targets that `edges`
/// gives for each file, including `starts`. See [`reached`] for `seen`.
fn reached_through(
    starts: &[FileId],
    seen: &mut [bool],
    edges: impl Fn(FileId) -> Vec<FileId>,
) -> Vec<usize> {
    let mut visited: Vec<usize> = Vec::new();
    for &start in starts {
        let index = start.0 as usize;
        if index < seen.len() && !seen[index] {
            seen[index] = true;
            visited.push(index);
        }
    }
    let mut next = 0;
    while next < visited.len() {
        let file = FileId(u32::try_from(visited[next]).unwrap_or(u32::MAX));
        next += 1;
        for target in edges(file) {
            let index = target.0 as usize;
            if index < seen.len() && !seen[index] {
                seen[index] = true;
                visited.push(index);
            }
        }
    }
    for &index in &visited {
        seen[index] = false;
    }
    visited
}

/// The root-relative path of each graph module, by graph index.
fn relative_paths(graph: &ModuleGraph, root: &Path) -> Vec<String> {
    graph
        .modules()
        .iter()
        .map(|node| relative_key_path(&node.path, root))
        .collect()
}

/// The reach of each test file of `test_files`, without the test file.
pub(super) fn test_reach(graph: &ModuleGraph, root: &Path, test_files: &[String]) -> TestReach {
    if test_files.is_empty() {
        return TestReach::default();
    }
    let paths = relative_paths(graph, root);
    let wanted: BTreeSet<&str> = test_files.iter().map(String::as_str).collect();
    let ids: FxHashMap<&str, usize> = paths
        .iter()
        .enumerate()
        .filter(|(_, path)| wanted.contains(path.as_str()))
        .map(|(index, path)| (path.as_str(), index))
        .collect();
    let mut seen = vec![false; graph.module_count()];
    let per_test: Vec<(&String, Vec<usize>)> = test_files
        .iter()
        .map(|test| {
            let reach = ids.get(test.as_str()).map_or_else(Vec::new, |&index| {
                let start = FileId(u32::try_from(index).unwrap_or(u32::MAX));
                let mut reach = reached(graph, &[start], &mut seen);
                reach.retain(|&other| other != index);
                reach
            });
            (test, reach)
        })
        .collect();
    let union: BTreeSet<&str> = per_test
        .iter()
        .flat_map(|(_, reach)| reach.iter().map(|&index| paths[index].as_str()))
        .collect();
    let files: Vec<String> = union.iter().map(|&path| path.to_owned()).collect();
    let position: FxHashMap<&str, u32> = union
        .iter()
        .enumerate()
        .map(|(position, &path)| (path, u32::try_from(position).unwrap_or(u32::MAX)))
        .collect();
    let reach = per_test
        .into_iter()
        .map(|(test, indices)| {
            let mut positions: Vec<u32> = indices
                .iter()
                .filter_map(|&index| position.get(paths[index].as_str()).copied())
                .collect();
            positions.sort_unstable();
            (test.clone(), positions)
        })
        .collect();
    TestReach { files, reach }
}

/// The graph file of a setup path: the same path, or the same path with a
/// source extension.
fn setup_module(graph: &ModuleGraph, resolved: &Path) -> Option<FileId> {
    graph
        .modules()
        .iter()
        .find(|node| node.path == resolved || node.path.with_extension("") == resolved)
        .map(|node| node.file_id)
}

/// The graph files of the runner config modules at `root`.
fn config_modules(graph: &ModuleGraph, root: &Path) -> Vec<FileId> {
    let configs: Vec<PathBuf> = RUNNER_CONFIG_MODULES
        .iter()
        .map(|name| root.join(name))
        .collect();
    graph
        .modules()
        .iter()
        .filter(|node| configs.contains(&node.path))
        .map(|node| node.file_id)
        .collect()
}

/// The setup files, the runner config modules at the root, and their
/// reach, sorted. A setup path that matches no graph file adds nothing.
pub(super) fn support_files(
    graph: &ModuleGraph,
    root: &Path,
    setup_files: &[PathBuf],
) -> Vec<String> {
    let mut starts: Vec<FileId> = setup_files
        .iter()
        .map(|path| {
            if path.is_absolute() {
                path.clone()
            } else {
                root.join(path)
            }
        })
        .filter_map(|resolved| setup_module(graph, &resolved))
        .collect();
    starts.extend(config_modules(graph, root));
    if starts.is_empty() {
        return Vec::new();
    }
    let mut seen = vec![false; graph.module_count()];
    let files: BTreeSet<String> = reached(graph, &starts, &mut seen)
        .into_iter()
        .filter_map(|index| graph.modules().get(index))
        .map(|node| relative_key_path(&node.path, root))
        .collect();
    files.into_iter().collect()
}

/// The runner config modules at `root` and the files that they load when
/// the runner loads the config, sorted.
///
/// The walk follows each import except one that the TypeScript transform
/// always removes: an `import type` or `export type` declaration, and an
/// `import()` type. An import with inline `type` names (`import { type A }`)
/// can keep its module under `verbatimModuleSyntax`, so the walk follows it.
/// A file that the config reaches only through removed imports never runs
/// in the main process of the runner.
pub(super) fn config_files(
    graph: &ModuleGraph,
    root: &Path,
    modules: &[ModuleInfo],
) -> Vec<String> {
    let starts = config_modules(graph, root);
    if starts.is_empty() {
        return Vec::new();
    }
    let infos: FxHashMap<FileId, &ModuleInfo> = modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    let loads = |file: FileId| -> Vec<FileId> {
        let Some(node) = graph.modules().get(file.0 as usize) else {
            return Vec::new();
        };
        let text = std::fs::read_to_string(&node.path).unwrap_or_default();
        // The extracted spans count from the text after the byte order mark.
        let source = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let info = infos.get(&file).copied();
        graph
            .outgoing_symbol_edges(file)
            .filter(|(_, symbols)| {
                symbols.is_empty()
                    || symbols
                        .iter()
                        .any(|symbol| !is_removed_type_import(symbol, source, info))
            })
            .map(|(target, _)| target)
            .collect()
    };
    let mut seen = vec![false; graph.module_count()];
    let files: BTreeSet<String> = reached_through(&starts, &mut seen, loads)
        .into_iter()
        .filter_map(|index| graph.modules().get(index))
        .map(|node| relative_key_path(&node.path, root))
        .collect();
    files.into_iter().collect()
}

/// True for a symbol of an import that the TypeScript transform always
/// removes. `source` is the text of the importing file and `info` its
/// extracted facts.
///
/// A symbol of an import declaration has the span of its specifier: an
/// inline `type` name starts with `type`. A symbol of a re-export has no
/// span, so a type-only re-export counts as removed only when the file has
/// no re-export with an inline `type` name. A span that does not hold the
/// local name (the text moved) counts as kept.
fn is_removed_type_import(
    symbol: &ImportedSymbol,
    source: &str,
    info: Option<&ModuleInfo>,
) -> bool {
    if !symbol.is_type_only {
        return false;
    }
    let span = symbol.import_span;
    if span.start == 0 && span.end == 0 {
        return info.is_some_and(|info| {
            !info
                .re_exports
                .iter()
                .any(|re_export| re_export.is_type_only && is_inline_type(source, re_export.span))
        });
    }
    let Some(text) = source.get(span.start as usize..span.end as usize) else {
        return false;
    };
    if symbol.local_name.is_empty() || !text.ends_with(symbol.local_name.as_str()) {
        // An `import()` type has no local name and no specifier.
        return symbol.local_name.is_empty() && text.trim_start().starts_with("import");
    }
    !is_inline_type(source, span)
}

/// True when the specifier at `span` of `source` starts with an inline
/// `type` keyword, or when the span is outside the text.
fn is_inline_type(source: &str, span: oxc_span::Span) -> bool {
    source
        .get(span.start as usize..span.end as usize)
        .is_none_or(|text| {
            text.strip_prefix("type")
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
}
