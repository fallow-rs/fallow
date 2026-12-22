//! Consumer resolution (outside-diff and in-diff, barrel re-exports, deleted
//! files) and multi-hop type/value change propagation across unchanged modules.

use std::path::Path;

use fallow_graph::graph::{ImportedNameRef, ModuleGraph, ReferenceKind};
use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;
use fallow_types::output_dead_code::UnresolvedImportFinding;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::module_graph::relative_key_path;

use super::extract::{FileContracts, extract_file_contracts};

/// Consumers of an export partitioned into outside-diff and in-diff sets.
#[derive(Debug, Clone, Default)]
pub(crate) struct ConsumerSplit {
    pub(crate) outside_diff: Vec<String>,
    pub(crate) in_diff: Vec<String>,
}

/// Collect all uncapped, sorted consumers of an export on `file_id`, splitting
/// non-diff consumers from consumers that are also in the diff.
pub(crate) fn export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    let Some(module) = graph.module(file_id) else {
        return ConsumerSplit::default();
    };
    let mut split = ConsumerSplit::default();
    let mut seen: FxHashSet<FileId> = FxHashSet::default();
    for export in &module.exports {
        if !export.name.matches_str(export_name) {
            continue;
        }
        for reference in &export.references {
            if reference.kind == ReferenceKind::ReExport || !seen.insert(reference.from_file) {
                continue;
            }
            if let Some(consumer_mod) = graph.module(reference.from_file) {
                let rel = relative_key_path(&consumer_mod.path, root);
                if in_diff_ids.contains(&reference.from_file) {
                    split.in_diff.push(rel);
                } else {
                    split.outside_diff.push(rel);
                }
            }
        }
    }
    sort_split(&mut split);
    split
}

/// Collect all uncapped, sorted consumers still importing a removed export
/// from `file_id` (directly or through barrel re-exports).
pub(crate) fn removed_export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    let mut split = ConsumerSplit::default();
    let mut seen_consumers: FxHashSet<FileId> = FxHashSet::default();
    let mut visited_exposers: FxHashSet<(FileId, String)> = FxHashSet::default();
    let mut stack = vec![(file_id, export_name.to_string())];

    while let Some((exposer_id, exposed_name)) = stack.pop() {
        if !visited_exposers.insert((exposer_id, exposed_name.clone())) {
            continue;
        }
        for &importer_id in graph.reverse_deps(exposer_id) {
            let Some(importer) = graph.module(importer_id) else {
                continue;
            };
            let forwards =
                push_forwarded_reexports(graph, importer_id, exposer_id, &exposed_name, &mut stack);
            let imports_symbol = graph
                .outgoing_symbol_edges(importer_id)
                .filter(|(target, _)| *target == exposer_id)
                .flat_map(|(_, syms)| syms)
                .any(|sym| matches_exported_name(sym.imported_name, &exposed_name));
            if imports_symbol && !forwards && seen_consumers.insert(importer_id) {
                let rel = relative_key_path(&importer.path, root);
                if in_diff_ids.contains(&importer_id) {
                    split.in_diff.push(rel);
                } else {
                    split.outside_diff.push(rel);
                }
            }
        }
    }

    sort_split(&mut split);
    split
}

/// Find consumers of a deleted file (`rel_path`) using the head run's
/// `unresolved_imports` (since a deleted file has no `FileId` in the head graph).
pub(crate) fn deleted_file_consumers(
    graph: &ModuleGraph,
    root: &Path,
    deleted_rel: &str,
    unresolved: &[UnresolvedImportFinding],
    parsed_modules: Option<&[ModuleInfo]>,
    in_diff_paths: &FxHashSet<String>,
) -> ConsumerSplit {
    let deleted_stem = strip_source_ext(deleted_rel);
    let mut split = ConsumerSplit::default();
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for imp in unresolved {
        if specifier_targets_deleted(
            root,
            &imp.import.path,
            &imp.import.specifier,
            deleted_rel,
            deleted_stem,
        ) {
            record_deleted_consumer(&imp.import.path, root, in_diff_paths, &mut seen, &mut split);
        }
    }

    if let Some(modules) = parsed_modules {
        for info in modules {
            let Some(module) = graph.module(info.file_id) else {
                continue;
            };
            let matches_deleted = info
                .imports
                .iter()
                .map(|i| i.source.as_str())
                .chain(info.re_exports.iter().map(|r| r.source.as_str()))
                .chain(info.dynamic_imports.iter().map(|d| d.source.as_str()))
                .chain(info.require_calls.iter().map(|r| r.source.as_str()))
                .any(|spec| {
                    specifier_targets_deleted(root, &module.path, spec, deleted_rel, deleted_stem)
                });
            if matches_deleted {
                record_deleted_consumer(&module.path, root, in_diff_paths, &mut seen, &mut split);
            }
        }
    }

    // If a barrel had the unresolved import, include its reverse-deps too.
    let mut extra_outside = Vec::new();
    let mut extra_in_diff = Vec::new();
    for module in graph.modules() {
        let rel = relative_key_path(&module.path, root);
        if !seen.contains(&rel) {
            continue;
        }
        for &rev_id in graph.reverse_deps(module.file_id) {
            if let Some(rev) = graph.module(rev_id) {
                let rev_rel = relative_key_path(&rev.path, root);
                if seen.insert(rev_rel.clone()) {
                    if in_diff_paths.contains(&rev_rel) {
                        extra_in_diff.push(rev_rel);
                    } else {
                        extra_outside.push(rev_rel);
                    }
                }
            }
        }
    }
    split.outside_diff.extend(extra_outside);
    split.in_diff.extend(extra_in_diff);
    sort_split(&mut split);
    split
}

fn record_deleted_consumer(
    importer_path: &Path,
    root: &Path,
    in_diff_paths: &FxHashSet<String>,
    seen: &mut FxHashSet<String>,
    split: &mut ConsumerSplit,
) {
    let importer_rel = relative_key_path(importer_path, root);
    if !seen.insert(importer_rel.clone()) {
        return;
    }
    if in_diff_paths.contains(&importer_rel) {
        split.in_diff.push(importer_rel);
    } else {
        split.outside_diff.push(importer_rel);
    }
}

/// Fallback consumer list for file-level incomplete entries (parse error, CJS,
/// or SFC/Astro fallback): all modules referencing any export or importing
/// `file_id`.
pub(crate) fn all_file_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    let mut split = ConsumerSplit::default();
    let mut seen: FxHashSet<FileId> = FxHashSet::default();
    if let Some(module) = graph.module(file_id) {
        for export in &module.exports {
            for reference in &export.references {
                if reference.kind == ReferenceKind::ReExport || !seen.insert(reference.from_file) {
                    continue;
                }
                push_consumer_by_id(graph, root, reference.from_file, in_diff_ids, &mut split);
            }
        }
    }
    for &importer_id in graph.reverse_deps(file_id) {
        if seen.insert(importer_id) {
            push_consumer_by_id(graph, root, importer_id, in_diff_ids, &mut split);
        }
    }
    sort_split(&mut split);
    split
}

/// Scope of changed types and values visible inside one changed file, including
/// multi-hop type changes through unchanged intermediate files.
pub(crate) struct ChangedScope {
    pub(crate) types: FxHashSet<String>,
    pub(crate) values: FxHashSet<String>,
}

/// Collect every local or imported type and value name whose definition changed
/// in this diff, following multi-hop re-exports and intermediate unchanged files.
pub(crate) fn collect_changed_scope(
    file_id: Option<FileId>,
    head: &FileContracts,
    base: &FileContracts,
    graph: &ModuleGraph,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut FxHashMap<FileId, Option<FileContracts>>,
) -> ChangedScope {
    let mut changed_types: FxHashSet<String> = FxHashSet::default();
    let mut changed_values: FxHashSet<String> = FxHashSet::default();

    // 1. Local types and values whose declaration changed in this file.
    for (name, head_decl) in &head.local_types {
        if base
            .local_types
            .get(name)
            .is_none_or(|b| b.signature != head_decl.signature)
        {
            changed_types.insert(name.clone());
        }
    }
    for (name, head_hash) in &head.local_value_hashes {
        if base.local_value_hashes.get(name) != Some(head_hash) {
            changed_values.insert(name.clone());
        }
    }

    // 2. Imported symbols resolved through the module graph (including multi-hop
    // through unchanged intermediate files).
    if let Some(fid) = file_id {
        for (target_id, symbols) in graph.outgoing_symbol_edges(fid) {
            for sym in symbols {
                let imported = match sym.imported_name {
                    ImportedNameRef::Named(name) => name,
                    ImportedNameRef::Default => "default",
                    ImportedNameRef::Namespace => "*",
                    ImportedNameRef::SideEffect => continue,
                };
                if symbol_reaches_changed(
                    graph,
                    target_id,
                    imported,
                    changed_exported,
                    unchanged_cache,
                    0,
                ) {
                    let local = if sym.local_name.is_empty() {
                        imported
                    } else {
                        sym.local_name
                    };
                    changed_types.insert(local.to_string());
                    changed_values.insert(local.to_string());
                }
            }
        }
    }

    // 3. Fixed-point propagation through local type declarations.
    loop {
        let mut added = false;
        for (name, decl) in &head.local_types {
            if !changed_types.contains(name)
                && (decl.refs.types.iter().any(|t| changed_types.contains(t))
                    || decl.refs.values.iter().any(|v| changed_values.contains(v)))
            {
                changed_types.insert(name.clone());
                added = true;
            }
        }
        if !added {
            break;
        }
    }

    ChangedScope {
        types: changed_types,
        values: changed_values,
    }
}

/// True when `(target_id, imported_name)` is directly in `changed_exported`,
/// re-exported from a changed export, or defined in an unchanged intermediate
/// file whose type/value definition references a changed export (up to depth 6).
fn symbol_reaches_changed(
    graph: &ModuleGraph,
    target_id: FileId,
    imported_name: &str,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut FxHashMap<FileId, Option<FileContracts>>,
    depth: usize,
) -> bool {
    if depth > 6 {
        return false;
    }
    if imported_name == "*" {
        return changed_exported.iter().any(|(f, _)| *f == target_id);
    }
    for origin in resolve_export_origin(graph, target_id, imported_name) {
        if changed_exported.contains(&origin) {
            return true;
        }
        let (decl_file, decl_name) = origin;
        if module_reaches_any_changed(graph, decl_file, changed_exported)
            && unchanged_export_references_changed(
                graph,
                decl_file,
                &decl_name,
                changed_exported,
                unchanged_cache,
                depth + 1,
            )
        {
            return true;
        }
    }
    false
}

/// Fast graph pre-filter: true if `file_id` has an outgoing path to any module
/// present in `changed_exported`.
fn module_reaches_any_changed(
    graph: &ModuleGraph,
    start: FileId,
    changed_exported: &FxHashSet<(FileId, String)>,
) -> bool {
    let changed_files: FxHashSet<FileId> = changed_exported.iter().map(|(f, _)| *f).collect();
    if changed_files.is_empty() {
        return false;
    }
    let mut visited = FxHashSet::default();
    let mut stack = vec![start];
    while let Some(fid) = stack.pop() {
        if !visited.insert(fid) {
            continue;
        }
        for (target, _) in graph.outgoing_symbol_edges(fid) {
            if changed_files.contains(&target) {
                return true;
            }
            if visited.len() < 64 {
                stack.push(target);
            }
        }
    }
    false
}

fn unchanged_export_references_changed(
    graph: &ModuleGraph,
    decl_file: FileId,
    decl_name: &str,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut FxHashMap<FileId, Option<FileContracts>>,
    depth: usize,
) -> bool {
    if !unchanged_cache.contains_key(&decl_file) {
        let parsed = graph.module(decl_file).and_then(|m| {
            let src = std::fs::read_to_string(&m.path).ok()?;
            extract_file_contracts(&m.path, &src).ok()
        });
        unchanged_cache.insert(decl_file, parsed);
    }
    let Some(contracts) = unchanged_cache.get(&decl_file).and_then(Option::as_ref) else {
        return false;
    };
    let Some(exp) = contracts.exports.get(decl_name) else {
        return false;
    };
    let mut needed: FxHashSet<String> = exp
        .refs
        .types
        .iter()
        .chain(exp.refs.values.iter())
        .cloned()
        .collect();
    // Expand through local types in the unchanged intermediate file.
    loop {
        let mut added = false;
        let snapshot: Vec<String> = needed.iter().cloned().collect();
        for name in snapshot {
            if let Some(local) = contracts.local_types.get(&name) {
                for r in local.refs.types.iter().chain(local.refs.values.iter()) {
                    if needed.insert(r.clone()) {
                        added = true;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }

    for (target_id, symbols) in graph.outgoing_symbol_edges(decl_file) {
        for sym in symbols {
            let imp = match sym.imported_name {
                ImportedNameRef::Named(n) => n,
                ImportedNameRef::Default => "default",
                ImportedNameRef::Namespace => "*",
                ImportedNameRef::SideEffect => continue,
            };
            let local = if sym.local_name.is_empty() {
                imp
            } else {
                sym.local_name
            };
            if needed.contains(local)
                && symbol_reaches_changed(
                    graph,
                    target_id,
                    imp,
                    changed_exported,
                    unchanged_cache,
                    depth,
                )
            {
                return true;
            }
        }
    }
    false
}

/// Resolve an inline `import("./t").T` specifier relative to `rel_path` and
/// check whether the target is in `changed_rel_paths`.
pub(crate) fn inline_import_targets_changed(
    rel_path: &str,
    specifier: &str,
    changed_rel_paths: &FxHashSet<String>,
) -> bool {
    if !specifier.starts_with('.') {
        return false;
    }
    let base_dir = Path::new(rel_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = normalize_rel_path(&base_dir.join(specifier));
    let stem = strip_source_ext(&joined);
    changed_rel_paths.iter().any(|p| {
        p == &joined
            || strip_source_ext(p) == stem
            || strip_source_ext(p) == format!("{stem}/index")
    })
}

fn resolve_export_origin(
    graph: &ModuleGraph,
    start_file: FileId,
    start_name: &str,
) -> Vec<(FileId, String)> {
    let mut results = Vec::new();
    let mut visited: FxHashSet<(FileId, String)> = FxHashSet::default();
    let mut stack = vec![(start_file, start_name.to_string())];
    let mut steps = 0usize;

    while let Some((fid, name)) = stack.pop() {
        steps += 1;
        if steps > 64 || !visited.insert((fid, name.clone())) {
            continue;
        }
        results.push((fid, name.clone()));
        let Some(module) = graph.module(fid) else {
            continue;
        };
        for re in &module.re_exports {
            let exported = re.exported_name(graph);
            let imported = re.imported_name(graph);
            if exported == name {
                stack.push((re.source_file, imported.to_string()));
            } else if imported == "*" {
                stack.push((re.source_file, name.clone()));
            }
        }
    }
    results
}

fn push_forwarded_reexports(
    graph: &ModuleGraph,
    importer_id: FileId,
    exposer_id: FileId,
    exposed_name: &str,
    stack: &mut Vec<(FileId, String)>,
) -> bool {
    let Some(importer) = graph.module(importer_id) else {
        return false;
    };
    let mut forwards = false;
    for re in &importer.re_exports {
        if re.source_file != exposer_id {
            continue;
        }
        let imp_name = re.imported_name(graph);
        if imp_name == exposed_name {
            forwards = true;
            stack.push((importer_id, re.exported_name(graph).to_string()));
        } else if imp_name == "*" {
            forwards = true;
            stack.push((importer_id, exposed_name.to_string()));
        }
    }
    forwards
}

fn matches_exported_name(imported: ImportedNameRef<'_>, exposed_name: &str) -> bool {
    match imported {
        ImportedNameRef::Named(n) => n == exposed_name,
        ImportedNameRef::Default => exposed_name == "default",
        ImportedNameRef::Namespace => true,
        ImportedNameRef::SideEffect => false,
    }
}

fn push_consumer_by_id(
    graph: &ModuleGraph,
    root: &Path,
    consumer_id: FileId,
    in_diff_ids: &FxHashSet<FileId>,
    split: &mut ConsumerSplit,
) {
    if let Some(consumer_mod) = graph.module(consumer_id) {
        let rel = relative_key_path(&consumer_mod.path, root);
        if in_diff_ids.contains(&consumer_id) {
            split.in_diff.push(rel);
        } else {
            split.outside_diff.push(rel);
        }
    }
}

fn sort_split(split: &mut ConsumerSplit) {
    split.outside_diff.sort_unstable();
    split.outside_diff.dedup();
    split.in_diff.sort_unstable();
    split.in_diff.dedup();
}

fn specifier_targets_deleted(
    root: &Path,
    importer_path: &Path,
    specifier: &str,
    deleted_rel: &str,
    deleted_stem: &str,
) -> bool {
    if !specifier.starts_with('.') {
        return false;
    }
    let importer_rel = relative_key_path(importer_path, root);
    let base_dir = Path::new(&importer_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let resolved = normalize_rel_path(&base_dir.join(specifier));
    let resolved_stem = strip_source_ext(&resolved);
    resolved == deleted_rel
        || resolved_stem == deleted_stem
        || format!("{resolved_stem}/index") == deleted_stem
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

fn strip_source_ext(path: &str) -> &str {
    for ext in [
        ".d.ts", ".d.mts", ".d.cts", ".tsx", ".ts", ".mts", ".cts", ".jsx", ".js", ".mjs", ".cjs",
        ".vue", ".svelte", ".astro",
    ] {
        if let Some(stripped) = path.strip_suffix(ext) {
            return stripped;
        }
    }
    path
}
