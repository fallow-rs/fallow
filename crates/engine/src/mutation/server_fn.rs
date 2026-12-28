//! Cross-file resolution of TanStack Start server-function builders (#7854).
//!
//! Resolves top-level static imports and re-exports of `createServerFn`
//! factories and chained builders across project modules so mutation
//! instrumentation keeps their static call chains intact.

use std::collections::{BTreeMap, VecDeque};

use fallow_mutation::{ServerFnBinding, SourceKind, is_tanstack_start_package};
use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;
use oxc_span::Span;
use rustc_hash::{FxHashMap, FxHashSet};

use super::layout::Layout;
use crate::graph::{ImportedNameRef, ModuleGraph};

const BOM: char = '\u{feff}';

/// Maximum import/re-export hops followed from a candidate module.
const MAX_TRAVERSAL_DEPTH: usize = 32;

/// Maximum nesting depth when materializing namespace bindings.
const MAX_NAMESPACE_DEPTH: usize = 4;

/// Maximum total entries materialized across one namespace tree, preventing
/// exponential expansion on dense or cyclic namespace re-exports.
const MAX_NAMESPACE_NODES: usize = 128;

/// Resolved top-level imports for one module, keyed by `(module_specifier, local_name)`.
pub(super) type ImportedServerFns = BTreeMap<(String, String), ServerFnBinding>;

/// Compact export entry stored per module during fixed-point propagation.
/// Namespace re-exports store a `FileId` handle rather than cloning nested
/// trees, keeping propagation O(V + E) even across mutual namespace cycles.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedExport {
    Factory,
    Builder,
    PackageNamespace,
    ModuleNamespace(FileId),
    InlineNamespace(BTreeMap<String, ServerFnBinding>),
}

/// Resolves top-level imported TanStack Start bindings for each candidate file
/// that transitively depends on a Start package.
///
/// Returns an empty map with no disk reads when no module in the project
/// imports or re-exports a Start package, or when no candidate can reach one.
pub(super) fn resolve_imports(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    candidates: &[FileId],
) -> FxHashMap<FileId, ImportedServerFns> {
    if candidates.is_empty() {
        return FxHashMap::default();
    }
    let seed_files = find_seed_files(modules);
    if seed_files.is_empty() {
        return FxHashMap::default();
    }
    let relevant = forward_importers(graph, &seed_files);
    let relevant_candidates: Vec<FileId> = candidates
        .iter()
        .copied()
        .filter(|id| relevant.contains(id))
        .collect();
    if relevant_candidates.is_empty() {
        return FxHashMap::default();
    }
    let needed_deps = collect_needed_dependencies(graph, modules, &relevant, &relevant_candidates);
    if needed_deps.is_empty() {
        return FxHashMap::default();
    }
    let sources = read_sources(graph, &needed_deps);
    let exports_map = propagate_exports(graph, modules, &seed_files, &needed_deps, &sources);
    let mut resolved = FxHashMap::default();
    for candidate in relevant_candidates {
        let imports = compute_imports(graph, modules, candidate, &exports_map);
        if !imports.is_empty() {
            resolved.insert(candidate, imports);
        }
    }
    resolved
}

fn find_seed_files(modules: &FxHashMap<FileId, &ModuleInfo>) -> FxHashSet<FileId> {
    let mut seeds = FxHashSet::default();
    for (&file_id, module) in modules {
        let imports_start = module
            .imports
            .iter()
            .any(|import| !import.is_type_only && is_tanstack_start_package(&import.source));
        let re_exports_start = module.re_exports.iter().any(|re_export| {
            !re_export.is_type_only && is_tanstack_start_package(&re_export.source)
        });
        if imports_start || re_exports_start {
            seeds.insert(file_id);
        }
    }
    seeds
}

fn forward_importers(graph: &ModuleGraph, seeds: &FxHashSet<FileId>) -> FxHashSet<FileId> {
    let mut relevant = seeds.clone();
    let mut stack: Vec<FileId> = seeds.iter().copied().collect();
    while let Some(file_id) = stack.pop() {
        for &importer in graph.importers_of(file_id) {
            if relevant.insert(importer) {
                stack.push(importer);
            }
        }
    }
    relevant
}

/// Maps each top-level static value `import` binding span in `file_id` to its
/// module specifier string. Dynamic `import()` and `require()` calls are absent
/// from `ModuleInfo::imports` and are therefore excluded.
fn static_import_sources<'a>(
    modules: &FxHashMap<FileId, &'a ModuleInfo>,
    file_id: FileId,
) -> FxHashMap<Span, &'a str> {
    let Some(module) = modules.get(&file_id) else {
        return FxHashMap::default();
    };
    module
        .imports
        .iter()
        .filter(|import| !import.is_type_only)
        .map(|import| (import.span, import.source.as_str()))
        .collect()
}

fn value_dependency_targets(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    file_id: FileId,
) -> Vec<FileId> {
    let mut targets = Vec::new();
    let static_spans = static_import_sources(modules, file_id);
    if !static_spans.is_empty() {
        for (target, symbols) in graph.outgoing_symbol_edges(file_id) {
            if symbols.iter().any(|symbol| {
                !symbol.is_type_only
                    && !matches!(symbol.imported_name, ImportedNameRef::SideEffect)
                    && static_spans.contains_key(&symbol.import_span)
            }) {
                targets.push(target);
            }
        }
    }
    if let Some(node) = graph.modules().get(file_id.0 as usize) {
        for re_export in &node.re_exports {
            if !re_export.is_type_only {
                targets.push(re_export.source_file);
            }
        }
    }
    targets
}

fn collect_needed_dependencies(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    relevant: &FxHashSet<FileId>,
    candidates: &[FileId],
) -> Vec<FileId> {
    let mut visited = FxHashSet::default();
    let mut needed = FxHashSet::default();
    let mut queue = VecDeque::new();
    for &candidate in candidates {
        if visited.insert(candidate) {
            queue.push_back((candidate, 0));
        }
    }
    while let Some((file_id, depth)) = queue.pop_front() {
        if depth >= MAX_TRAVERSAL_DEPTH {
            continue;
        }
        for target in value_dependency_targets(graph, modules, file_id) {
            if !relevant.contains(&target) {
                continue;
            }
            needed.insert(target);
            if visited.insert(target) {
                queue.push_back((target, depth + 1));
            }
        }
    }
    let mut deps: Vec<FileId> = needed.into_iter().collect();
    deps.sort_unstable_by_key(|id| id.0);
    deps
}

fn read_sources(graph: &ModuleGraph, deps: &[FileId]) -> FxHashMap<FileId, (String, SourceKind)> {
    let mut sources = FxHashMap::default();
    for &file_id in deps {
        let Some(node) = graph.modules().get(file_id.0 as usize) else {
            continue;
        };
        let Some(path_str) = node.path.to_str() else {
            continue;
        };
        let Some(layout) = Layout::from_path(path_str) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&node.path) else {
            continue;
        };
        let Ok(raw) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let source = raw.strip_prefix(BOM).unwrap_or(raw);
        let (view, kind) = layout.parse_view(source);
        sources.insert(file_id, (view.into_owned(), kind));
    }
    sources
}

fn propagate_exports(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    seed_files: &FxHashSet<FileId>,
    needed_deps: &[FileId],
    sources: &FxHashMap<FileId, (String, SourceKind)>,
) -> FxHashMap<FileId, BTreeMap<String, ResolvedExport>> {
    let mut exports_map: FxHashMap<FileId, BTreeMap<String, ResolvedExport>> = FxHashMap::default();
    let needed_set: FxHashSet<FileId> = needed_deps.iter().copied().collect();
    let mut frontier: Vec<FileId> = needed_deps
        .iter()
        .copied()
        .filter(|id| seed_files.contains(id))
        .collect();
    let mut round = 0;
    while !frontier.is_empty() && round < MAX_TRAVERSAL_DEPTH {
        round += 1;
        let mut next_set = FxHashSet::default();
        for file_id in frontier {
            let next_exports =
                compute_exports(graph, modules, file_id, sources.get(&file_id), &exports_map);
            let changed = match exports_map.get(&file_id) {
                Some(existing) => existing != &next_exports,
                None => !next_exports.is_empty(),
            };
            if changed {
                if next_exports.is_empty() {
                    exports_map.remove(&file_id);
                } else {
                    exports_map.insert(file_id, next_exports);
                }
                for &importer in graph.importers_of(file_id) {
                    if needed_set.contains(&importer) {
                        next_set.insert(importer);
                    }
                }
            }
        }
        frontier = next_set.into_iter().collect();
        frontier.sort_unstable_by_key(|id| id.0);
    }
    exports_map
}

fn package_namespace_binding() -> ServerFnBinding {
    ServerFnBinding::Namespace(BTreeMap::from([(
        "createServerFn".to_owned(),
        ServerFnBinding::Factory,
    )]))
}

fn clamp_inline_binding(
    binding: &ServerFnBinding,
    depth: usize,
    budget: &mut usize,
) -> Option<ServerFnBinding> {
    match binding {
        ServerFnBinding::Factory => Some(ServerFnBinding::Factory),
        ServerFnBinding::Builder => Some(ServerFnBinding::Builder),
        ServerFnBinding::Namespace(members) => {
            if depth == 0 || *budget == 0 {
                return None;
            }
            let mut clamped = BTreeMap::new();
            for (name, member) in members {
                if *budget == 0 {
                    break;
                }
                if let Some(child) = clamp_inline_binding(member, depth - 1, budget) {
                    *budget = budget.saturating_sub(1);
                    clamped.insert(name.clone(), child);
                }
            }
            (!clamped.is_empty()).then_some(ServerFnBinding::Namespace(clamped))
        }
    }
}

fn materialize_export(
    export: &ResolvedExport,
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
    active: &mut FxHashSet<FileId>,
    depth: usize,
    budget: &mut usize,
) -> Option<ServerFnBinding> {
    match export {
        ResolvedExport::Factory => Some(ServerFnBinding::Factory),
        ResolvedExport::Builder => Some(ServerFnBinding::Builder),
        ResolvedExport::PackageNamespace => {
            if depth == 0 || *budget == 0 {
                return None;
            }
            *budget = budget.saturating_sub(1);
            Some(package_namespace_binding())
        }
        ResolvedExport::ModuleNamespace(target) => {
            materialize_module_namespace(*target, exports_map, active, depth, budget)
        }
        ResolvedExport::InlineNamespace(members) => {
            clamp_inline_binding(&ServerFnBinding::Namespace(members.clone()), depth, budget)
        }
    }
}

fn materialize_module_namespace(
    target: FileId,
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
    active: &mut FxHashSet<FileId>,
    depth: usize,
    budget: &mut usize,
) -> Option<ServerFnBinding> {
    if depth == 0 || *budget == 0 || !active.insert(target) {
        return None;
    }
    let Some(target_exports) = exports_map.get(&target) else {
        active.remove(&target);
        return None;
    };
    let mut members = BTreeMap::new();
    for (name, export) in target_exports {
        if *budget == 0 {
            break;
        }
        if let Some(binding) = materialize_export(export, exports_map, active, depth - 1, budget) {
            *budget = budget.saturating_sub(1);
            members.insert(name.clone(), binding);
        }
    }
    active.remove(&target);
    (!members.is_empty()).then_some(ServerFnBinding::Namespace(members))
}

fn binding_to_export(binding: ServerFnBinding) -> Option<ResolvedExport> {
    match binding {
        ServerFnBinding::Factory => Some(ResolvedExport::Factory),
        ServerFnBinding::Builder => Some(ResolvedExport::Builder),
        ServerFnBinding::Namespace(members) => {
            if members.len() == 1
                && members.get("createServerFn") == Some(&ServerFnBinding::Factory)
            {
                return Some(ResolvedExport::PackageNamespace);
            }
            let mut budget = MAX_NAMESPACE_NODES;
            match clamp_inline_binding(
                &ServerFnBinding::Namespace(members),
                MAX_NAMESPACE_DEPTH,
                &mut budget,
            )? {
                ServerFnBinding::Namespace(clamped) => {
                    Some(ResolvedExport::InlineNamespace(clamped))
                }
                _ => None,
            }
        }
    }
}

fn compute_imports(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    file_id: FileId,
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
) -> ImportedServerFns {
    let span_to_source = static_import_sources(modules, file_id);
    if span_to_source.is_empty() {
        return BTreeMap::new();
    }
    let mut imported = BTreeMap::new();
    for (target, symbols) in graph.outgoing_symbol_edges(file_id) {
        let Some(target_exports) = exports_map.get(&target) else {
            continue;
        };
        if target_exports.is_empty() {
            continue;
        }
        for symbol in symbols {
            if symbol.is_type_only || symbol.local_name.is_empty() {
                continue;
            }
            let Some(&specifier) = span_to_source.get(&symbol.import_span) else {
                continue;
            };
            let mut active = FxHashSet::from_iter([file_id]);
            let mut budget = MAX_NAMESPACE_NODES;
            let binding = match symbol.imported_name {
                ImportedNameRef::Named(name) => target_exports.get(name).and_then(|export| {
                    materialize_export(
                        export,
                        exports_map,
                        &mut active,
                        MAX_NAMESPACE_DEPTH,
                        &mut budget,
                    )
                }),
                ImportedNameRef::Default => target_exports.get("default").and_then(|export| {
                    materialize_export(
                        export,
                        exports_map,
                        &mut active,
                        MAX_NAMESPACE_DEPTH,
                        &mut budget,
                    )
                }),
                ImportedNameRef::Namespace => materialize_module_namespace(
                    target,
                    exports_map,
                    &mut active,
                    MAX_NAMESPACE_DEPTH,
                    &mut budget,
                ),
                ImportedNameRef::SideEffect => None,
            };
            if let Some(binding) = binding {
                imported.insert(
                    (specifier.to_owned(), symbol.local_name.to_owned()),
                    binding,
                );
            }
        }
    }
    imported
}

fn compute_exports(
    graph: &ModuleGraph,
    modules: &FxHashMap<FileId, &ModuleInfo>,
    file_id: FileId,
    source: Option<&(String, SourceKind)>,
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
) -> BTreeMap<String, ResolvedExport> {
    let imported = compute_imports(graph, modules, file_id, exports_map);
    let local = source
        .and_then(|(text, kind)| {
            fallow_extract::parse_bounded(text, || {
                fallow_mutation::server_fn_exports(text, *kind, &imported)
            })
            .flatten()
        })
        .unwrap_or_default();
    let mut result: BTreeMap<String, ResolvedExport> = local
        .bindings
        .into_iter()
        .filter_map(|(name, binding)| Some((name, binding_to_export(binding)?)))
        .collect();
    let mut explicit_names = local.declared_exports;
    let Some(node) = graph.modules().get(file_id.0 as usize) else {
        return result;
    };

    // Named and namespace re-exports take precedence over `export *`.
    apply_named_re_exports(
        graph,
        &node.re_exports,
        exports_map,
        &mut explicit_names,
        &mut result,
    );
    apply_star_re_exports(&node.re_exports, exports_map, &explicit_names, &mut result);

    result
}

fn apply_named_re_exports(
    graph: &ModuleGraph,
    re_exports: &[crate::graph::ReExportEdge],
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
    explicit_names: &mut std::collections::BTreeSet<String>,
    result: &mut BTreeMap<String, ResolvedExport>,
) {
    for re_export in re_exports {
        if re_export.is_type_only || re_export.exports_star() {
            continue;
        }
        let exported_name = re_export.exported_name(graph);
        explicit_names.insert(exported_name.to_owned());
        let Some(source_exports) = exports_map.get(&re_export.source_file) else {
            continue;
        };
        if source_exports.is_empty() {
            continue;
        }
        let binding = if re_export.imports_star() {
            Some(ResolvedExport::ModuleNamespace(re_export.source_file))
        } else {
            source_exports.get(re_export.imported_name(graph)).cloned()
        };
        if let Some(binding) = binding {
            result.insert(exported_name.to_owned(), binding);
        }
    }
}

fn apply_star_re_exports(
    re_exports: &[crate::graph::ReExportEdge],
    exports_map: &FxHashMap<FileId, BTreeMap<String, ResolvedExport>>,
    explicit_names: &std::collections::BTreeSet<String>,
    result: &mut BTreeMap<String, ResolvedExport>,
) {
    for re_export in re_exports {
        if re_export.is_type_only || !re_export.exports_star() {
            continue;
        }
        let Some(source_exports) = exports_map.get(&re_export.source_file) else {
            continue;
        };
        for (name, binding) in source_exports {
            if name == "default" || explicit_names.contains(name) {
                continue;
            }
            result
                .entry(name.clone())
                .or_insert_with(|| binding.clone());
        }
    }
}
