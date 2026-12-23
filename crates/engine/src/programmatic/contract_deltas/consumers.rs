//! Consumer resolution (outside-diff and in-diff, barrel re-exports, deleted
//! files) and multi-hop type/value change propagation across unchanged modules.

use std::path::Path;

use fallow_graph::graph::{ImportedNameRef, ModuleGraph, ReferenceKind};
use fallow_io::read_guard::ReadRoot;
use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;
use fallow_types::output_dead_code::UnresolvedImportFinding;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::module_graph::relative_key_path;

use super::extract::{FileContracts, extract_file_contracts};

/// The contracts of modules that the change did not touch. Each module is read
/// at most once, and only when it resolves inside the project.
pub(super) struct UnchangedContracts {
    read_root: ReadRoot,
    contracts: FxHashMap<FileId, Option<FileContracts>>,
}

impl UnchangedContracts {
    pub(super) fn new(read_root: ReadRoot) -> Self {
        Self {
            read_root,
            contracts: FxHashMap::default(),
        }
    }

    fn get(&mut self, graph: &ModuleGraph, file_id: FileId) -> Option<&FileContracts> {
        let read_root = &self.read_root;
        self.contracts
            .entry(file_id)
            .or_insert_with(|| {
                let module = graph.module(file_id)?;
                let source = read_root.read_to_string(&module.path, u64::MAX).ok()?;
                extract_file_contracts(&module.path, &source).ok()
            })
            .as_ref()
    }
}

/// Consumers of an export partitioned into outside-diff and in-diff sets.
#[derive(Debug, Clone, Default)]
pub(super) struct ConsumerSplit {
    pub(super) outside_diff: Vec<String>,
    pub(super) in_diff: Vec<String>,
}

/// Collect all uncapped, sorted consumers of an export on `file_id`, splitting
/// non-diff consumers from consumers that are also in the diff.
pub(super) fn export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    if export_name.starts_with("*:") {
        return star_reexport_consumers(graph, root, file_id, in_diff_ids);
    }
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
            push_consumer_by_id(graph, root, reference.from_file, in_diff_ids, &mut split);
        }
    }
    if seen.is_empty() || !module.re_exports.is_empty() {
        let reexport_split =
            walk_named_reexport_consumers(graph, root, file_id, export_name, in_diff_ids);
        split.outside_diff.extend(reexport_split.outside_diff);
        split.in_diff.extend(reexport_split.in_diff);
    }
    sort_split(&mut split);
    split
}

/// Collect all uncapped, sorted consumers still importing a removed export
/// from `file_id` (directly or through barrel re-exports).
pub(super) fn removed_export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    if export_name.starts_with("*:") {
        return star_reexport_consumers(graph, root, file_id, in_diff_ids);
    }
    walk_named_reexport_consumers(graph, root, file_id, export_name, in_diff_ids)
}

fn walk_named_reexport_consumers(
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
            let forwards =
                push_forwarded_reexports(graph, importer_id, exposer_id, &exposed_name, &mut stack);
            let imports_symbol = graph
                .outgoing_symbol_edges(importer_id)
                .filter(|(target, _)| *target == exposer_id)
                .flat_map(|(_, syms)| syms)
                .any(|sym| matches_exported_name(sym.imported_name, &exposed_name));
            if imports_symbol && !forwards && seen_consumers.insert(importer_id) {
                push_consumer_by_id(graph, root, importer_id, in_diff_ids, &mut split);
            }
        }
    }

    sort_split(&mut split);
    split
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum StarScope {
    Any,
    Named(String),
}

impl StarScope {
    fn as_name(&self) -> Option<&str> {
        match self {
            Self::Any => None,
            Self::Named(name) => Some(name.as_str()),
        }
    }
}

fn star_reexport_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    in_diff_ids: &FxHashSet<FileId>,
) -> ConsumerSplit {
    let mut split = ConsumerSplit::default();
    let mut seen_consumers: FxHashSet<FileId> = FxHashSet::default();
    let mut visited: FxHashSet<(FileId, StarScope)> = FxHashSet::default();
    let mut stack: Vec<(FileId, StarScope)> = vec![(file_id, StarScope::Any)];

    while let Some((exposer_id, scope)) = stack.pop() {
        if !visited.insert((exposer_id, scope.clone())) {
            continue;
        }
        for &importer_id in graph.reverse_deps(exposer_id) {
            let forwards = push_star_forwarded_reexports(
                graph,
                importer_id,
                exposer_id,
                scope.as_name(),
                &mut stack,
            );
            let imports = importer_uses_star_export(
                graph,
                importer_id,
                exposer_id,
                scope.as_name(),
                forwards,
            );
            if imports && seen_consumers.insert(importer_id) {
                push_consumer_by_id(graph, root, importer_id, in_diff_ids, &mut split);
            }
        }
    }

    sort_split(&mut split);
    split
}

fn push_star_forwarded_reexports(
    graph: &ModuleGraph,
    importer_id: FileId,
    exposer_id: FileId,
    exposed_name: Option<&str>,
    stack: &mut Vec<(FileId, StarScope)>,
) -> bool {
    let Some(importer) = graph.module(importer_id) else {
        return false;
    };
    let mut forwards = false;
    for re in &importer.re_exports {
        if re.source_file != exposer_id {
            continue;
        }
        let imp = re.imported_name(graph);
        let exp = re.exported_name(graph);
        if let Some(target_scope) = forward_star_target(exposed_name, imp, exp) {
            forwards = true;
            stack.push((importer_id, target_scope));
        }
    }
    forwards
}

fn forward_star_target(exposed_name: Option<&str>, imp: &str, exp: &str) -> Option<StarScope> {
    match exposed_name {
        None if imp == "*" && exp == "*" => Some(StarScope::Any),
        None => Some(StarScope::Named(exp.to_string())),
        Some(name) if imp == name => Some(StarScope::Named(exp.to_string())),
        Some(name) if imp == "*" && exp == "*" => Some(StarScope::Named(name.to_string())),
        Some(_) if imp == "*" => Some(StarScope::Named(exp.to_string())),
        Some(_) => None,
    }
}

fn importer_uses_star_export(
    graph: &ModuleGraph,
    importer_id: FileId,
    exposer_id: FileId,
    exposed_name: Option<&str>,
    forwards: bool,
) -> bool {
    let mut has_any_edge = false;
    let mut matched = false;
    let exposer_mod = graph.module(exposer_id);
    for (_, syms) in graph
        .outgoing_symbol_edges(importer_id)
        .filter(|(target, _)| *target == exposer_id)
    {
        for sym in syms {
            has_any_edge = true;
            let hit = match exposed_name {
                Some(name) => matches_exported_name(sym.imported_name, name),
                None => symbol_comes_through_star(sym.imported_name, exposer_mod),
            };
            matched |= hit;
        }
    }
    matched || (!forwards && !has_any_edge)
}

fn symbol_comes_through_star(
    imported: ImportedNameRef<'_>,
    exposer: Option<&fallow_graph::graph::ModuleNode>,
) -> bool {
    let is_local =
        |name: &str| exposer.is_some_and(|m| m.exports.iter().any(|e| e.name.matches_str(name)));
    match imported {
        ImportedNameRef::Named(n) => !is_local(n),
        ImportedNameRef::Default => !is_local("default"),
        ImportedNameRef::Namespace => true,
        ImportedNameRef::SideEffect => false,
    }
}

/// Find consumers of a deleted file (`rel_path`) using the head run's
/// `unresolved_imports` (since a deleted file has no `FileId` in the head graph).
pub(super) fn deleted_file_consumers(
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
        collect_deleted_from_parsed_modules(
            graph,
            root,
            (deleted_rel, deleted_stem),
            modules,
            in_diff_paths,
            (&mut seen, &mut split),
        );
    }

    expand_deleted_barrel_consumers(graph, root, in_diff_paths, &mut seen, &mut split);
    sort_split(&mut split);
    split
}

fn collect_deleted_from_parsed_modules(
    graph: &ModuleGraph,
    root: &Path,
    deleted: (&str, &str),
    modules: &[ModuleInfo],
    in_diff_paths: &FxHashSet<String>,
    (seen, split): (&mut FxHashSet<String>, &mut ConsumerSplit),
) {
    let (deleted_rel, deleted_stem) = deleted;
    for info in modules {
        let Some(module) = graph.module(info.file_id) else {
            continue;
        };
        let matches_deleted = module_specifiers(info).any(|spec| {
            specifier_targets_deleted(root, &module.path, spec, deleted_rel, deleted_stem)
        });
        if matches_deleted {
            record_deleted_consumer(&module.path, root, in_diff_paths, seen, split);
        }
    }
}

fn module_specifiers(info: &ModuleInfo) -> impl Iterator<Item = &str> {
    info.imports
        .iter()
        .map(|i| i.source.as_str())
        .chain(info.re_exports.iter().map(|r| r.source.as_str()))
        .chain(info.dynamic_imports.iter().map(|d| d.source.as_str()))
        .chain(info.require_calls.iter().map(|r| r.source.as_str()))
}

fn expand_deleted_barrel_consumers(
    graph: &ModuleGraph,
    root: &Path,
    in_diff_paths: &FxHashSet<String>,
    seen: &mut FxHashSet<String>,
    split: &mut ConsumerSplit,
) {
    let mut extra_outside = Vec::new();
    let mut extra_in_diff = Vec::new();
    for module in graph.modules() {
        let rel = relative_key_path(&module.path, root);
        if !seen.contains(&rel) {
            continue;
        }
        for rev in graph
            .reverse_deps(module.file_id)
            .iter()
            .filter_map(|&id| graph.module(id))
        {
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
    split.outside_diff.extend(extra_outside);
    split.in_diff.extend(extra_in_diff);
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
pub(super) fn all_file_consumers(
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
pub(super) struct ChangedScope {
    pub(super) types: FxHashSet<String>,
    pub(super) values: FxHashSet<String>,
}

/// Collect every local or imported type and value name whose definition changed
/// in this diff, following multi-hop re-exports and intermediate unchanged files.
pub(super) fn collect_changed_scope(
    file_id: Option<FileId>,
    head: &FileContracts,
    base: &FileContracts,
    graph: &ModuleGraph,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut UnchangedContracts,
) -> ChangedScope {
    let mut scope = collect_local_changes(head, base);
    if let Some(fid) = file_id {
        collect_imported_changes(fid, graph, changed_exported, unchanged_cache, &mut scope);
    }
    propagate_local_type_changes(head, &mut scope);
    scope
}

fn collect_local_changes(head: &FileContracts, base: &FileContracts) -> ChangedScope {
    let mut types = FxHashSet::default();
    let mut values = FxHashSet::default();
    for (name, head_decl) in &head.local_types {
        if base
            .local_types
            .get(name)
            .is_none_or(|b| b.signature != head_decl.signature)
        {
            types.insert(name.clone());
        }
    }
    for (name, head_hash) in &head.local_value_hashes {
        if base.local_value_hashes.get(name) != Some(head_hash) {
            values.insert(name.clone());
        }
    }
    ChangedScope { types, values }
}

fn collect_imported_changes(
    file_id: FileId,
    graph: &ModuleGraph,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut UnchangedContracts,
    scope: &mut ChangedScope,
) {
    for (target_id, symbols) in graph.outgoing_symbol_edges(file_id) {
        for sym in symbols {
            let Some(imported) = imported_name_str(sym.imported_name) else {
                continue;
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
                scope.types.insert(local.to_string());
                scope.values.insert(local.to_string());
            }
        }
    }
}

fn propagate_local_type_changes(head: &FileContracts, scope: &mut ChangedScope) {
    loop {
        let mut added = false;
        for (name, decl) in &head.local_types {
            let refs_changed = decl.refs.types.iter().any(|t| scope.types.contains(t))
                || decl.refs.values.iter().any(|v| scope.values.contains(v));
            if !scope.types.contains(name) && refs_changed {
                scope.types.insert(name.clone());
                added = true;
            }
        }
        if !added {
            break;
        }
    }
}

const fn imported_name_str(name: ImportedNameRef<'_>) -> Option<&str> {
    match name {
        ImportedNameRef::Named(n) => Some(n),
        ImportedNameRef::Default => Some("default"),
        ImportedNameRef::Namespace => Some("*"),
        ImportedNameRef::SideEffect => None,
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
    unchanged_cache: &mut UnchangedContracts,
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
    unchanged_cache: &mut UnchangedContracts,
    depth: usize,
) -> bool {
    let Some(contracts) = unchanged_cache.get(graph, decl_file) else {
        return false;
    };
    let Some(exp) = contracts.exports.get(decl_name) else {
        return false;
    };
    let needed = expand_local_needed_refs(contracts, exp);
    outgoing_edges_reach_changed(
        graph,
        decl_file,
        &needed,
        changed_exported,
        unchanged_cache,
        depth,
    )
}

fn expand_local_needed_refs(
    contracts: &FileContracts,
    exp: &super::extract::ExportContract,
) -> FxHashSet<String> {
    let mut needed: FxHashSet<String> = exp
        .refs
        .types
        .iter()
        .chain(exp.refs.values.iter())
        .cloned()
        .collect();
    loop {
        let mut added = false;
        let snapshot: Vec<String> = needed.iter().cloned().collect();
        for name in snapshot {
            if let Some(local) = contracts.local_types.get(&name) {
                for r in local.refs.types.iter().chain(local.refs.values.iter()) {
                    added |= needed.insert(r.clone());
                }
            }
        }
        if !added {
            break;
        }
    }
    needed
}

fn outgoing_edges_reach_changed(
    graph: &ModuleGraph,
    decl_file: FileId,
    needed: &FxHashSet<String>,
    changed_exported: &FxHashSet<(FileId, String)>,
    unchanged_cache: &mut UnchangedContracts,
    depth: usize,
) -> bool {
    for (target_id, symbols) in graph.outgoing_symbol_edges(decl_file) {
        for sym in symbols {
            let Some(imp) = imported_name_str(sym.imported_name) else {
                continue;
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
pub(super) fn inline_import_targets_changed(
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
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            std::path::Component::CurDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {}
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
