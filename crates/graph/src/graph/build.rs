//! Phase 1 (populate_edges) and Phase 2 (populate_references) of graph construction.

use std::path::PathBuf;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::resolve::InlineLoaderRequest;
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{
    ExportName, ImportLoadKind, ImportedName, ModuleLoadMechanism, SemanticFact,
};

use super::entry_marks::untracked_load_targets;
use super::import_elision::{BindingUse, BindingUses};
use super::narrowing::{AttachContext, ReferenceDedup, attach_symbol_reference};
use super::types::{ExportSymbol, ReExportEdge};
use super::types::{ModuleNode, ReferencePathInterner};
use super::{EagerPackageImport, Edge, ImportedSymbol, ModuleGraph};

impl ModuleGraph {
    /// Build the effective export index and mark the entry points that
    /// `includeEntryExports` covers.
    ///
    /// An entry point that a dynamic import, an import pattern or a
    /// `require()` loads stays unmarked. The namespace re-export pass reads
    /// only static ES import bindings, so it cannot list the member reads of
    /// such a module object, and the entry keeps crediting its namespace
    /// re-exports in full.
    pub(super) fn index_exports(
        &mut self,
        resolved_modules: &[ResolvedModule],
        consumer_checked: &FxHashSet<FileId>,
    ) {
        self.effective_exports =
            super::effective_exports::EffectiveExportIndex::build(resolved_modules);
        if consumer_checked.is_empty() {
            return;
        }
        let untracked_loads = untracked_load_targets(resolved_modules);
        for file_id in consumer_checked {
            if untracked_loads.contains(file_id) {
                continue;
            }
            if let Some(module) = self.modules.get_mut(file_id.0 as usize) {
                module.set_consumer_checked();
            }
        }
    }
}

pub(super) struct PopulateEdgesInput<'a> {
    pub(super) files: &'a [DiscoveredFile],
    pub(super) module_by_id: &'a FxHashMap<FileId, &'a ResolvedModule>,
    pub(super) entry_point_ids: &'a FxHashSet<FileId>,
    pub(super) runtime_entry_point_ids: &'a FxHashSet<FileId>,
    pub(super) test_entry_point_ids: &'a FxHashSet<FileId>,
    pub(super) module_count: usize,
    pub(super) total_capacity: usize,
}

/// The one importable name that both `ExportName` and `ImportedName` can
/// spell either as their `Default` variant or as a `Named` string.
const DEFAULT_EXPORT_NAME: &str = "default";

#[derive(Clone, Copy, Default)]
pub(super) struct NamespaceFeatures {
    pub(super) has_aliases: bool,
    pub(super) has_re_exports: bool,
}

/// Mutable accumulator state shared across all files during edge population.
struct EdgeAccumulator<'a> {
    /// Discovered files, to read the path of an import target.
    files: &'a [DiscoveredFile],
    package_usage: FxHashMap<String, Vec<FileId>>,
    type_only_package_usage: FxHashMap<String, Vec<FileId>>,
    asset_package_usage: FxHashMap<String, Vec<FileId>>,
    eager_package_imports: FxHashMap<FileId, Vec<EagerPackageImport>>,
    external_files: FxHashMap<FileId, Vec<PathBuf>>,
    namespace_imported: fixedbitset::FixedBitSet,
    total_capacity: usize,
}

impl EdgeAccumulator<'_> {
    /// Records `target` of an import of `file_id` when it is a file on disk
    /// without a graph node, for example a JSON file.
    fn record_external_file(&mut self, file_id: FileId, target: &ResolveResult) {
        if let ResolveResult::ExternalFile(path) = target
            && path.is_absolute()
        {
            self.external_files
                .entry(file_id)
                .or_default()
                .push(path.clone());
        }
    }

    /// The inline loader request that `source` resolved through to `target`,
    /// or `None` when `source` resolved as a plain path.
    fn loader_request<'s>(
        &self,
        source: &'s str,
        target: &ResolveResult,
    ) -> Option<InlineLoaderRequest<'s>> {
        InlineLoaderRequest::resolved_to(source, target, |target_id| {
            file_path(self.files, target_id)
        })
    }
}

/// How a webpack inline loader changes an edge to its resource.
#[derive(Clone, Copy)]
struct LoaderEdge {
    /// Whether the edge goes through a loader. The loader replaces the
    /// exports of the resource, so the edge credits the whole resource.
    through_loader: bool,
    /// When the resource loads relative to the importer, and whether it runs.
    load_kind: ImportLoadKind,
}

impl LoaderEdge {
    /// The effect of `request` on an edge whose target loads as `load_kind`
    /// without a loader. A loader that reads its resource as an asset gives
    /// the edge [`ImportLoadKind::AssetReference`], also inside a thread
    /// loader, because the resource never runs. A loader that runs its
    /// resource in another thread gives the edge the same load kind as
    /// `new Worker(new URL(...))`.
    fn new(request: Option<&InlineLoaderRequest<'_>>, load_kind: ImportLoadKind) -> Self {
        let Some(request) = request else {
            return Self {
                through_loader: false,
                load_kind,
            };
        };
        let load_kind = if request.reads_resource_as_asset() {
            ImportLoadKind::AssetReference
        } else if request.runs_resource_in_another_thread() {
            ImportLoadKind::OutOfThread
        } else {
            load_kind
        };
        Self {
            through_loader: true,
            load_kind,
        }
    }
}

/// The path of a discovered file.
fn file_path(files: &[DiscoveredFile], file_id: FileId) -> Option<&std::path::Path> {
    files
        .get(file_id.0 as usize)
        .filter(|file| file.id == file_id)
        .or_else(|| files.iter().find(|file| file.id == file_id))
        .map(|file| file.path.as_path())
}

/// The webpack inline loader request that `source` resolved through to the
/// file `target_id`, or `None` when `source` resolved as a plain path.
fn loader_request<'s>(
    files: &[DiscoveredFile],
    source: &'s str,
    target_id: FileId,
) -> Option<InlineLoaderRequest<'s>> {
    InlineLoaderRequest::resolved(source, || file_path(files, target_id))
}

/// Insert into the namespace-imported bitset with bounds checking.
fn record_namespace_import(
    target_id: FileId,
    namespace_imported: &mut fixedbitset::FixedBitSet,
    total_capacity: usize,
) {
    let idx = target_id.0 as usize;
    if idx < total_capacity {
        namespace_imported.insert(idx);
    }
}

/// Track that a file uses an npm package, and optionally record type-only usage.
fn record_package_usage(
    acc: &mut EdgeAccumulator<'_>,
    name: &str,
    file_id: FileId,
    is_type_only: bool,
) {
    acc.package_usage
        .entry(name.to_owned())
        .or_default()
        .push(file_id);
    if is_type_only {
        acc.type_only_package_usage
            .entry(name.to_owned())
            .or_default()
            .push(file_id);
    }
}

/// Process a single resolved import (static or dynamic), adding it to the edge map.
///
/// Internal module imports create an `ImportedSymbol` entry grouped by target.
/// Namespace imports are also recorded in the namespace-imported bitset.
/// npm package imports are recorded in the package usage maps.
#[cfg(test)]
fn collect_import_edge(
    import: &ResolvedImport,
    file_id: FileId,
    edges_by_target: &mut FxHashMap<FileId, Vec<ImportedSymbol>>,
    acc: &mut EdgeAccumulator<'_>,
) {
    collect_import_edge_with_kind(
        import,
        file_id,
        ImportLoadKind::Static,
        &BindingUses::unknown(&FxHashSet::default()),
        edges_by_target,
        acc,
    );
}

/// Collect one resolved import whose target loads as `load_kind`. Internal
/// module imports create an `ImportedSymbol` entry grouped by target, and npm
/// package imports are recorded in the package usage maps. `uses` tells how
/// the importer uses each import binding.
fn collect_import_edge_with_kind(
    import: &ResolvedImport,
    file_id: FileId,
    load_kind: ImportLoadKind,
    uses: &BindingUses<'_>,
    edges_by_target: &mut FxHashMap<FileId, Vec<ImportedSymbol>>,
    acc: &mut EdgeAccumulator<'_>,
) {
    let loader = LoaderEdge::new(
        acc.loader_request(&import.info.source, &import.target)
            .as_ref(),
        load_kind,
    );
    acc.record_external_file(file_id, &import.target);
    if let Some(package_name) = import.target.package_usage_name() {
        record_package_import(
            acc,
            package_name,
            &import.info.source,
            file_id,
            import.info.is_type_only,
            loader,
        );
    }

    if let Some(target_id) = import.target.internal_file_id() {
        // A webpack inline loader replaces the exports of its resource, so the
        // imported bindings name loader output, not resource exports. Credit
        // the whole resource, like a dynamic import pattern match.
        let (imported_name, local_name) = if loader.through_loader {
            (ImportedName::Namespace, String::new())
        } else {
            (
                import.info.imported_name.clone(),
                import.info.local_name.clone(),
            )
        };
        if matches!(imported_name, ImportedName::Namespace) {
            record_namespace_import(target_id, &mut acc.namespace_imported, acc.total_capacity);
        }
        let binding_use = uses.of_binding(&local_name);
        edges_by_target
            .entry(target_id)
            .or_default()
            .push(ImportedSymbol {
                imported_name,
                local_name,
                import_span: import.info.span,
                is_type_only: import.info.is_type_only,
                is_type_only_star: import.info.is_type_only_star,
                mechanism: if import.target.is_commonjs_require() {
                    ModuleLoadMechanism::CommonJsRequire
                } else {
                    ModuleLoadMechanism::EsModule
                },
                load_kind: loader.load_kind,
                binding_use,
            });
    }
}

/// Record the package side of an import or a re-export of `specifier`.
///
/// Every import uses the package. An import through an asset loader reads a
/// file of the package at build time, and a macro import runs the package at
/// build time, so both are also recorded as a build-time use.
/// A static value import that runs the package is startup weight.
fn record_package_import(
    acc: &mut EdgeAccumulator<'_>,
    package_name: &str,
    specifier: &str,
    file_id: FileId,
    is_type_only: bool,
    loader: LoaderEdge,
) {
    record_package_usage(acc, package_name, file_id, is_type_only);
    let build_time = matches!(
        loader.load_kind,
        ImportLoadKind::AssetReference | ImportLoadKind::BuildTime
    );
    if build_time && !is_type_only {
        acc.asset_package_usage
            .entry(package_name.to_owned())
            .or_default()
            .push(file_id);
    }
    if loader.load_kind.is_eager_value(is_type_only) {
        record_eager_package_import(acc, package_name, specifier, file_id);
    }
}

/// Record a static, value-carrying package import or re-export for the
/// startup weight report.
fn record_eager_package_import(
    acc: &mut EdgeAccumulator<'_>,
    package_name: &str,
    specifier: &str,
    file_id: FileId,
) {
    let imports = acc.eager_package_imports.entry(file_id).or_default();
    if imports
        .iter()
        .any(|existing| existing.specifier == specifier)
    {
        return;
    }
    imports.push(EagerPackageImport {
        package: package_name.to_owned(),
        specifier: specifier.to_owned(),
    });
}

/// The load kinds that extraction recorded for imports and patterns whose
/// kind differs from the default of their list, keyed by span start.
fn import_load_kind_overrides(resolved: &ResolvedModule) -> FxHashMap<u32, ImportLoadKind> {
    resolved
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::ImportLoadKindOverride(fact) => Some((fact.span_start, fact.kind)),
            _ => None,
        })
        .collect()
}

/// The load kind of the matches of one dynamic import pattern.
///
/// `require.context` bundles its matches with the importer, so it is static.
/// An `import.meta.glob(..., { eager: true })` has a `Static` override from
/// extraction. Every other pattern loads its matches on demand.
fn pattern_load_kind(
    pattern: &fallow_types::extract::DynamicImportPattern,
    overrides: &FxHashMap<u32, ImportLoadKind>,
) -> ImportLoadKind {
    if matches!(pattern.mechanism, ModuleLoadMechanism::CommonJsRequire) {
        return ImportLoadKind::Static;
    }
    overrides
        .get(&pattern.span.start)
        .copied()
        .unwrap_or(ImportLoadKind::DynamicPattern)
}

/// Collect edges from a resolved module's static imports, re-exports, dynamic imports,
/// and dynamic import patterns into a grouped edge map.
///
/// Returns the grouped edges sorted by target `FileId` for deterministic ordering.
fn collect_edges_for_module(
    resolved: &ResolvedModule,
    file_id: FileId,
    acc: &mut EdgeAccumulator<'_>,
) -> Vec<(FileId, Vec<ImportedSymbol>)> {
    let mut edges_by_target: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
    let load_kind_overrides = import_load_kind_overrides(resolved);
    let reads = &BindingUses::of(resolved);

    for import in &resolved.resolved_imports {
        let load_kind = load_kind_overrides
            .get(&import.info.span.start)
            .copied()
            .unwrap_or(ImportLoadKind::Static);
        collect_import_edge_with_kind(import, file_id, load_kind, reads, &mut edges_by_target, acc);
    }

    for re_export in &resolved.re_exports {
        let loader = LoaderEdge::new(
            acc.loader_request(&re_export.info.source, &re_export.target)
                .as_ref(),
            ImportLoadKind::Static,
        );
        acc.record_external_file(file_id, &re_export.target);
        if let Some(package_name) = re_export.target.package_usage_name() {
            record_package_import(
                acc,
                package_name,
                &re_export.info.source,
                file_id,
                re_export.info.is_type_only,
                loader,
            );
        }
        if let Some(target_id) = re_export.target.internal_file_id() {
            // A re-export through an inline loader re-exports loader output,
            // not resource exports. `build_re_export_edges` drops it, and this
            // edge credits the whole resource, the same as a loader import.
            let imported_name = if loader.through_loader {
                record_namespace_import(target_id, &mut acc.namespace_imported, acc.total_capacity);
                ImportedName::Namespace
            } else {
                ImportedName::SideEffect
            };
            edges_by_target
                .entry(target_id)
                .or_default()
                .push(ImportedSymbol {
                    imported_name,
                    local_name: String::new(),
                    import_span: oxc_span::Span::new(0, 0),
                    is_type_only: re_export.info.is_type_only,
                    is_type_only_star: false,
                    mechanism: ModuleLoadMechanism::EsModule,
                    load_kind: loader.load_kind,
                    binding_use: BindingUse::Value,
                });
        }
    }

    for import in &resolved.resolved_dynamic_imports {
        let load_kind = load_kind_overrides
            .get(&import.info.span.start)
            .copied()
            .unwrap_or(ImportLoadKind::Dynamic);
        collect_import_edge_with_kind(import, file_id, load_kind, reads, &mut edges_by_target, acc);
    }

    // Patterns from `import()`, `import.meta.glob`, and `require.context` each
    // resolve to a set of target files. A single importer can hold many patterns
    // whose match sets overlap heavily, so duplicate matches would otherwise add
    // redundant namespace symbols and references. Deduplicate by target and load
    // mechanism: matches with the same mechanism carry no additional information,
    // while ESM and CommonJS matches must remain distinct for mock-aware coverage.
    // The set is per-file, so different importers still create their own edges.
    //
    // The load kind is part of the key too: an eager `import.meta.glob` and a
    // lazy template `import()` that match the same file must both stay, so the
    // eager match keeps the target on the startup path. The imported name is
    // part of the key because a raw glob and a module glob of the same file
    // credit different exports.
    let mut credited_pattern_targets: FxHashSet<(
        FileId,
        ModuleLoadMechanism,
        ImportLoadKind,
        &ImportedName,
    )> = FxHashSet::default();
    for (pattern, matched_ids) in &resolved.resolved_dynamic_patterns {
        let load_kind = pattern_load_kind(pattern, &load_kind_overrides);
        for target_id in matched_ids {
            if !credited_pattern_targets.insert((
                *target_id,
                pattern.mechanism,
                load_kind,
                &pattern.imported_name,
            )) {
                continue;
            }
            if matches!(pattern.imported_name, ImportedName::Namespace) {
                record_namespace_import(
                    *target_id,
                    &mut acc.namespace_imported,
                    acc.total_capacity,
                );
            }
            edges_by_target
                .entry(*target_id)
                .or_default()
                .push(ImportedSymbol {
                    imported_name: pattern.imported_name.clone(),
                    local_name: String::new(),
                    import_span: oxc_span::Span::new(0, 0),
                    is_type_only: false,
                    is_type_only_star: false,
                    mechanism: pattern.mechanism,
                    load_kind,
                    binding_use: BindingUse::Value,
                });
        }
    }

    let mut sorted: Vec<_> = edges_by_target.into_iter().collect();
    sorted.sort_by_key(|(target_id, _)| target_id.0);
    sorted
}

/// Build a `ModuleNode` for a file, including exports, re-export edges, and metadata.
fn build_module_node(
    files: &[DiscoveredFile],
    file: &DiscoveredFile,
    module_by_id: &FxHashMap<FileId, &ResolvedModule>,
    entry_point_ids: &FxHashSet<FileId>,
    edge_range: std::ops::Range<usize>,
) -> (ModuleNode, NamespaceFeatures) {
    let resolved = module_by_id.get(&file.id).copied();

    let mut exports = build_export_symbols(resolved);
    if let Some(resolved) = resolved {
        append_named_re_export_stubs(&mut exports, resolved);
    }

    let has_cjs_exports = resolved.is_some_and(|m| m.has_cjs_exports);
    let (re_export_edges, has_namespace_re_exports) = build_re_export_edges(files, resolved);
    let has_namespace_aliases = resolved.is_some_and(|m| !m.namespace_object_aliases.is_empty());

    let mut node = ModuleNode {
        file_id: file.id,
        path: file.path.clone(),
        edge_range,
        exports,
        re_exports: re_export_edges,
        flags: ModuleNode::flags_from(entry_point_ids.contains(&file.id), false, has_cjs_exports),
    };
    if resolved.is_some_and(|m| {
        m.semantic_facts
            .iter()
            .any(|fact| matches!(fact, SemanticFact::DecoratorMetadataReference(_)))
    }) {
        node.set_has_decorator_metadata();
    }
    (
        node,
        NamespaceFeatures {
            has_aliases: has_namespace_aliases,
            has_re_exports: has_namespace_re_exports,
        },
    )
}

/// Copy a resolved module's own exports into fresh `ExportSymbol` entries
/// (references start empty; they are populated in Phase 2).
fn build_export_symbols(resolved: Option<&ResolvedModule>) -> Vec<ExportSymbol> {
    resolved
        .map(|m| {
            m.exports
                .iter()
                .map(|e| ExportSymbol {
                    name: e.name.clone(),
                    is_type_only: e.is_type_only,
                    is_side_effect_used: e.is_side_effect_used,
                    visibility: e.visibility,
                    expected_unused_reason: e.expected_unused_reason.clone(),
                    deprecated: e.deprecated,
                    deprecated_reason: e.deprecated_reason.clone(),
                    span: e.span,
                    references: Vec::new(),
                    reference_paths: Vec::new(),
                    members: e.members.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Add a synthetic `ExportSymbol` for each named re-export that does not already
/// have a same-named local export. Star re-exports are skipped.
fn append_named_re_export_stubs(exports: &mut Vec<ExportSymbol>, resolved: &ResolvedModule) {
    const LINEAR_SCAN_LIMIT: usize = 8;
    if resolved.re_exports.len() <= LINEAR_SCAN_LIMIT {
        append_named_re_export_stubs_linear(exports, resolved);
        return;
    }

    let named_re_export_count = resolved
        .re_exports
        .iter()
        .filter(|re_export| re_export.info.exported_name != "*")
        .count();
    exports.reserve(named_re_export_count);

    let mut named_exports: FxHashSet<&str> = FxHashSet::default();
    named_exports.reserve(resolved.exports.len().saturating_add(named_re_export_count));
    let mut has_default = false;
    for export in resolved.exports.iter() {
        match &export.name {
            ExportName::Named(name) => {
                named_exports.insert(name.as_str());
            }
            ExportName::Default => has_default = true,
        }
    }

    for re in &resolved.re_exports {
        if re.info.exported_name == "*" {
            continue;
        }
        let export_name = if re.info.exported_name == "default" {
            if std::mem::replace(&mut has_default, true) {
                continue;
            }
            ExportName::Default
        } else {
            if !named_exports.insert(re.info.exported_name.as_str()) {
                continue;
            }
            ExportName::Named(re.info.exported_name.clone())
        };

        push_re_export_stub(exports, export_name, re);
    }
}

fn append_named_re_export_stubs_linear(exports: &mut Vec<ExportSymbol>, resolved: &ResolvedModule) {
    for re in &resolved.re_exports {
        if re.info.exported_name == "*" {
            continue;
        }
        let export_name = if re.info.exported_name == "default" {
            ExportName::Default
        } else {
            ExportName::Named(re.info.exported_name.clone())
        };
        if exports.iter().any(|export| export.name == export_name) {
            continue;
        }
        push_re_export_stub(exports, export_name, re);
    }
}

fn push_re_export_stub(
    exports: &mut Vec<ExportSymbol>,
    name: ExportName,
    re_export: &crate::resolve::ResolvedReExport,
) {
    exports.push(ExportSymbol {
        name,
        is_type_only: re_export.info.is_type_only,
        is_side_effect_used: false,
        visibility: re_export.info.visibility,
        expected_unused_reason: re_export.info.expected_unused_reason.clone(),
        span: re_export.info.span,
        references: Vec::new(),
        reference_paths: Vec::new(),
        members: Vec::new(),
        deprecated: false,
        deprecated_reason: None,
    });
}

/// Build the internal re-export edge list for a module (external re-export
/// targets are dropped here; they are handled via package usage).
///
/// A re-export through a webpack inline loader is dropped too. The loader
/// replaces the exports of its resource, so the re-exported names do not name
/// resource exports. The module edge credits the whole resource instead.
fn build_re_export_edges(
    files: &[DiscoveredFile],
    resolved: Option<&ResolvedModule>,
) -> (Vec<ReExportEdge>, bool) {
    let Some(resolved) = resolved else {
        return (Vec::new(), false);
    };
    let mut has_namespace_re_exports = false;
    let edges = resolved
        .re_exports
        .iter()
        .filter_map(|re| {
            let target_id = re.target.internal_file_id();
            if target_id.is_some_and(|id| loader_request(files, &re.info.source, id).is_some()) {
                return None;
            }
            has_namespace_re_exports |= (re.info.imported_name == "*"
                && re.info.exported_name != "*")
                || target_id
                    .and_then(|id| file_path(files, id))
                    .is_some_and(|target| re_exports_class_map(&re.info.imported_name, target));
            target_id.map(|target_id| ReExportEdge {
                source_file: target_id,
                imported_name: re.info.imported_name.clone(),
                exported_name: re.info.exported_name.clone(),
                is_type_only: re.info.is_type_only,
                span: re.info.span,
            })
        })
        .collect();
    (edges, has_namespace_re_exports)
}

impl ModuleGraph {
    /// Build flat edge storage from resolved modules.
    ///
    /// Creates `ModuleNode` entries, flat `Edge` storage, reverse dependency
    /// indices, package usage maps, and the namespace-imported bitset.
    pub(super) fn populate_edges(input: &PopulateEdgesInput<'_>) -> (Self, NamespaceFeatures) {
        let files = input.files;
        let module_by_id = input.module_by_id;
        let entry_point_ids = input.entry_point_ids;
        let runtime_entry_point_ids = input.runtime_entry_point_ids;
        let test_entry_point_ids = input.test_entry_point_ids;
        let module_count = input.module_count;
        let total_capacity = input.total_capacity;
        let mut all_edges = Vec::new();
        let mut modules = Vec::with_capacity(module_count);
        let mut reverse_deps = vec![Vec::new(); total_capacity];
        let mut namespace_features = NamespaceFeatures::default();
        let mut acc = EdgeAccumulator {
            files,
            package_usage: FxHashMap::default(),
            type_only_package_usage: FxHashMap::default(),
            asset_package_usage: FxHashMap::default(),
            eager_package_imports: FxHashMap::default(),
            external_files: FxHashMap::default(),
            namespace_imported: fixedbitset::FixedBitSet::with_capacity(total_capacity),
            total_capacity,
        };

        for file in files {
            let edge_start = all_edges.len();

            if let Some(resolved) = module_by_id.get(&file.id) {
                let sorted_edges = collect_edges_for_module(resolved, file.id, &mut acc);

                for (target_id, symbols) in sorted_edges {
                    all_edges.push(Edge {
                        source: file.id,
                        target: target_id,
                        symbols,
                    });

                    if (target_id.0 as usize) < reverse_deps.len() {
                        reverse_deps[target_id.0 as usize].push(file.id);
                    }
                }
            }

            let edge_end = all_edges.len();

            let (module, features) = build_module_node(
                files,
                file,
                module_by_id,
                entry_point_ids,
                edge_start..edge_end,
            );
            namespace_features.has_aliases |= features.has_aliases;
            namespace_features.has_re_exports |= features.has_re_exports;
            modules.push(module);
        }

        (
            Self {
                modules,
                edges: all_edges,
                package_usage: acc.package_usage,
                type_only_package_usage: acc.type_only_package_usage,
                asset_package_usage: acc.asset_package_usage,
                eager_package_imports: acc.eager_package_imports,
                external_files: acc.external_files,
                entry_points: entry_point_ids.clone(),
                runtime_entry_points: runtime_entry_point_ids.clone(),
                test_entry_points: test_entry_point_ids.clone(),
                support_entry_points: FxHashSet::default(),
                test_reachability_index: super::TestReachabilityIndex::default(),
                reference_paths: Vec::new(),
                reference_routes: super::types::ReferenceRoutes::default(),
                reverse_deps,
                namespace_imported: acc.namespace_imported,
                re_export_cycles: Vec::new(),
                namespace_escapes: Vec::new(),
                effective_exports: super::effective_exports::EffectiveExportIndex::default(),
                decorator_metadata_elision: FxHashMap::default(),
            },
            namespace_features,
        )
    }

    /// Record which files reference which exports from edges.
    ///
    /// Walks every edge and attaches `SymbolReference` entries to the target
    /// module's exports. Includes namespace import narrowing (member access
    /// tracking) and CSS Module default-import narrowing.
    ///
    /// Returns the targets whose whole namespace object a consumer observed
    /// (the seeds of `ModuleGraph::collect_exposed_namespace_targets`), so the
    /// namespace re-export and star propagation phases can credit the names
    /// those targets only expose through their own re-export chains.
    pub(super) fn populate_references(
        &mut self,
        module_by_id: &FxHashMap<FileId, &ResolvedModule>,
        entry_point_ids: &FxHashSet<FileId>,
        reference_paths: &mut ReferencePathInterner,
    ) -> super::re_exports::WholeModuleObservations {
        // Both maps are transient acceleration state for this pass: the name
        // index gives O(1) export lookup per imported symbol instead of a scan
        // over all target exports, and the dedup index keeps duplicate-
        // reference checks O(1) for high-fan-in exports. Dropping them here
        // keeps `references` as the only durable storage.
        let mut dedup = ReferenceDedup::default();
        let mut export_indices: FxHashMap<usize, ExportNameIndex> = FxHashMap::default();
        let mut whole_module_targets = super::re_exports::WholeModuleObservations::default();
        for edge_idx in 0..self.edges.len() {
            let source_id = self.edges[edge_idx].source;
            let target_id = self.edges[edge_idx].target;
            let target_idx = target_id.0 as usize;
            if target_idx >= self.modules.len() {
                continue;
            }
            for sym_idx in 0..self.edges[edge_idx].symbols.len() {
                let sym = &self.edges[edge_idx].symbols[sym_idx];
                if matches!(sym.imported_name, ImportedName::SideEffect) {
                    // Preserve the direct path interned by `attach_symbol_reference`.
                    // Side-effect imports affect reachability but never reference an
                    // export, so building the target's name index cannot change output.
                    let _ = reference_paths.direct(target_id, sym.mechanism);
                    continue;
                }
                let module = &mut self.modules[target_idx];
                let export_index = export_indices
                    .entry(target_idx)
                    .and_modify(|index| index.sync(&module.exports))
                    .or_insert_with(|| {
                        ExportNameIndex::build(
                            &module.exports,
                            NamedDefaultSpelling::for_target(&module.path),
                        )
                    });
                attach_symbol_reference(
                    module,
                    source_id,
                    sym,
                    reference_paths,
                    AttachContext {
                        module_by_id,
                        entry_point_ids,
                        export_index,
                        effective_exports: &self.effective_exports,
                        dedup: &mut dedup,
                        whole_module_targets: &mut whole_module_targets,
                    },
                );
            }
        }
        whole_module_targets
    }
}

/// Whether a path carries the `.module` stem every CSS Module convention uses.
fn has_css_module_stem(path: &std::path::Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.ends_with(".module"))
}

/// Check if a path is a CSS Module file in any syntax the extractor supports.
pub(super) fn is_css_module_path(path: &std::path::Path) -> bool {
    has_css_module_stem(path)
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass" | "less"))
}

/// Whether a re-export of `imported_name` from `source` forwards the class
/// map of a CSS Module: `export { default as ui } from './ui.module.css'`.
///
/// The default of a CSS Module is the class map object, so the namespace
/// re-export pass credits the classes that consumers of the re-exported name
/// read, as it does for `export * as ui` (issue #5162).
pub(super) fn re_exports_class_map(imported_name: &str, source: &std::path::Path) -> bool {
    imported_name == DEFAULT_EXPORT_NAME && is_css_module_stylesheet(source)
}

/// Check if a path is a CSS Module stylesheet in any syntax the extractor
/// treats as one: `.module.css`, `.module.scss`, `.module.sass` or
/// `.module.less`. This mirrors `fallow_extract`'s own `is_css_module_file`,
/// which decides where the class-name export list comes from, so it answers
/// "are this module's exports a class map?".
///
fn is_css_module_stylesheet(path: &std::path::Path) -> bool {
    is_css_module_path(path)
}

/// Per-module index of exports by importable name: `ExportName::Named`
/// matches `ImportedName::Named` with the same string, the default slot
/// matches a default import, and namespace or side-effect imports match
/// nothing.
///
/// `default` is one importable name spelled two ways on each side, so both
/// spellings share the default slot (issue #2374). An export declares it as
/// `ExportName::Default` (`export default x`) or as `ExportName::Named`
/// (`export { x as default }`, which the extractor keeps under its written
/// name); an import names it as `ImportedName::Default` (`import x from`) or
/// as `ImportedName::Named` (`import { default as x } from`, and the ambient
/// `declare module '<specifier>' { export { default } from './impl' }` form,
/// which records one named type-space import per specifier). Keying those on
/// the spelling left every mixed pairing uncredited, so the target's default
/// export reported as unused.
///
/// That collapse holds only where a named `default` really is the module's
/// default export, so `NamedDefaultSpelling` turns it off per target module.
///
/// Built once per target module in `populate_references` and reused across
/// all of that module's incoming edge symbols, so wide barrels stop paying a
/// full export scan per imported symbol (same shape as the star-propagation
/// index from the issue #1843 follow-up). Per-name lists are appended in
/// ascending export order, so lookups return exactly what the removed
/// enumerate-and-filter scan produced.
pub(super) struct ExportNameIndex {
    named: FxHashMap<String, Vec<usize>>,
    default: Vec<usize>,
    indexed_len: usize,
    named_default: NamedDefaultSpelling,
}

/// Whether a target module's `Named("default")` spells its default export.
///
/// It does for a JavaScript or TypeScript module: `export { x as default }`
/// and `exports.default = x` both declare the binding `import x from './m'`
/// reads, and the extractor keeps both under the written name.
///
/// It does not for a CSS Module, whose every export is a class name
/// (`crates/extract/src/css.rs` emits one `ExportName::Named(class)` per rule
/// and never an `ExportName::Default`). A class happens to be spelled
/// `.default` no more meaningfully than it is spelled `.primary`, and a plain
/// `import styles from './x.module.css'` binds the whole class map rather than
/// any one class, so folding there credited a `.default` class unconditionally
/// and silently dropped a real unused-class finding. Crediting for that import
/// belongs to `narrow_css_module_references`, which reads the member accesses
/// the consumer actually writes.
///
/// The stylesheet side is decided by [`is_css_module_stylesheet`], which
/// tracks the extractor's own extension set (`.module.css`, `.module.scss`,
/// `.module.sass`, `.module.less`), so every syntax that produces a class map
/// is covered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NamedDefaultSpelling {
    /// `Named("default")` and `Default` share the default slot.
    IsDefaultExport,
    /// `Named("default")` stays an ordinary name in the string map.
    IsOrdinaryName,
}

impl NamedDefaultSpelling {
    /// Pick the rule for a target module from its path.
    fn for_target(path: &std::path::Path) -> Self {
        if is_css_module_stylesheet(path) {
            Self::IsOrdinaryName
        } else {
            Self::IsDefaultExport
        }
    }

    const fn folds(self) -> bool {
        matches!(self, Self::IsDefaultExport)
    }
}

impl ExportNameIndex {
    pub(super) fn build(exports: &[ExportSymbol], named_default: NamedDefaultSpelling) -> Self {
        let mut index = Self {
            named: FxHashMap::default(),
            default: Vec::new(),
            indexed_len: 0,
            named_default,
        };
        index.sync(exports);
        index
    }

    /// Index exports appended since the last sync. Namespace narrowing pushes
    /// synthetic star re-export stubs mid-pass; exports are append-only, so
    /// picking up the tail keeps every per-name list complete and ascending.
    ///
    /// Under `NamedDefaultSpelling::IsDefaultExport`, `export { x as default }`
    /// and `exports.default = x` land in the default slot rather than under the
    /// string key, so the slot holds every export that declares the default in
    /// ascending order and the named map never carries a `"default"` key.
    /// Under `IsOrdinaryName` the name keeps its string key and the slot stays
    /// empty, which is what a CSS Module target needs.
    fn sync(&mut self, exports: &[ExportSymbol]) {
        let folds = self.named_default.folds();
        for (idx, export) in exports.iter().enumerate().skip(self.indexed_len) {
            match &export.name {
                ExportName::Named(name) if folds && name == DEFAULT_EXPORT_NAME => {
                    self.default.push(idx);
                }
                ExportName::Named(name) => self.named.entry(name.clone()).or_default().push(idx),
                ExportName::Default => self.default.push(idx),
            }
        }
        self.indexed_len = exports.len();
    }

    /// Indices of exports matching `import`, in ascending export order.
    ///
    /// A named import of `default` is a default import (`import { default as
    /// x } from './m'` binds the same export as `import x from './m'`), so it
    /// reads the default slot, unless the target spells `default` as an
    /// ordinary name.
    pub(super) fn matches(&self, import: &ImportedName) -> &[usize] {
        match import {
            ImportedName::Named(name)
                if self.named_default.folds() && name == DEFAULT_EXPORT_NAME =>
            {
                &self.default
            }
            ImportedName::Named(name) => self.named.get(name).map_or(&[], Vec::as_slice),
            ImportedName::Default => &self.default,
            ImportedName::Namespace | ImportedName::SideEffect => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
    use fallow_types::discover::{DiscoveredFile, FileId};
    use fallow_types::extract::{ImportedName, VisibilityTag};

    fn make_export(name: ExportName) -> ExportSymbol {
        ExportSymbol {
            name,
            is_type_only: false,
            is_side_effect_used: false,
            visibility: VisibilityTag::None,
            expected_unused_reason: None,
            span: oxc_span::Span::new(0, 0),
            references: Vec::new(),
            reference_paths: Vec::new(),
            members: Vec::new(),
            deprecated: false,
            deprecated_reason: None,
        }
    }

    #[test]
    fn export_name_index_matches_named_and_default() {
        let exports = vec![
            make_export(ExportName::Named("foo".to_string())),
            make_export(ExportName::Default),
            make_export(ExportName::Named("foo".to_string())),
            make_export(ExportName::Named("bar".to_string())),
        ];
        let index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsDefaultExport);

        assert_eq!(
            index.matches(&ImportedName::Named("foo".to_string())),
            &[0, 2]
        );
        assert_eq!(index.matches(&ImportedName::Named("bar".to_string())), &[3]);
        assert_eq!(index.matches(&ImportedName::Default), &[1]);
        assert!(
            index
                .matches(&ImportedName::Named("missing".to_string()))
                .is_empty()
        );
    }

    /// Issue #2374: `default` is one importable name however each side spells
    /// it, so both spellings read the same slot and that slot holds both
    /// declaration forms in ascending export order.
    #[test]
    fn export_name_index_matches_default_under_both_spellings() {
        let exports = vec![
            make_export(ExportName::Named("foo".to_string())),
            make_export(ExportName::Default),
            make_export(ExportName::Named("default".to_string())),
            make_export(ExportName::Named("bar".to_string())),
        ];
        let index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsDefaultExport);

        assert_eq!(index.matches(&ImportedName::Default), &[1, 2]);
        assert_eq!(
            index.matches(&ImportedName::Named("default".to_string())),
            &[1, 2]
        );
        // The default slot never leaks into an unrelated name lookup.
        assert_eq!(index.matches(&ImportedName::Named("foo".to_string())), &[0]);
        assert_eq!(index.matches(&ImportedName::Named("bar".to_string())), &[3]);
    }

    /// A module that only declares `export { x as default }` still answers a
    /// plain `import x from './m'`.
    #[test]
    fn export_name_index_matches_default_declared_only_as_a_named_export() {
        let exports = vec![make_export(ExportName::Named("default".to_string()))];
        let index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsDefaultExport);

        assert_eq!(index.matches(&ImportedName::Default), &[0]);
        assert_eq!(
            index.matches(&ImportedName::Named("default".to_string())),
            &[0]
        );
    }

    /// Issue #2374 review: a CSS Module exports class names, so a class
    /// spelled `default` must stay an ordinary name. Folding it would let a
    /// plain `import styles from './x.module.css'` credit that class without
    /// the consumer ever writing `styles.default`, silently dropping a real
    /// unused-class finding.
    #[test]
    fn export_name_index_keeps_a_named_default_ordinary_for_a_css_module() {
        let exports = vec![
            make_export(ExportName::Named("default".to_string())),
            make_export(ExportName::Named("primary".to_string())),
        ];
        let index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsOrdinaryName);

        assert!(
            index.matches(&ImportedName::Default).is_empty(),
            "a plain default import of a class map names no single class"
        );
        assert_eq!(
            index.matches(&ImportedName::Named("default".to_string())),
            &[0],
            "the class keeps its own string key"
        );
        assert_eq!(
            index.matches(&ImportedName::Named("primary".to_string())),
            &[1]
        );
    }

    /// Issue #2374 review round 2: the exception must cover every stylesheet
    /// syntax the extractor treats as a CSS Module. A `.module.less` or
    /// `.module.sass` class map is built by the same extractor branch, so a
    /// class spelled `.default` there is an ordinary class too.
    #[test]
    fn named_default_spelling_follows_the_target_path() {
        for css in [
            "Button.module.css",
            "theme.module.scss",
            "theme.module.sass",
            "Button.module.less",
        ] {
            assert_eq!(
                NamedDefaultSpelling::for_target(std::path::Path::new(css)),
                NamedDefaultSpelling::IsOrdinaryName,
                "{css}"
            );
        }
        for code in [
            "impl.ts",
            "impl.js",
            "Button.css",
            "Button.less",
            "theme.sass",
            "styles.module.ts",
        ] {
            assert_eq!(
                NamedDefaultSpelling::for_target(std::path::Path::new(code)),
                NamedDefaultSpelling::IsDefaultExport,
                "{code}"
            );
        }
    }

    #[test]
    fn css_module_stylesheet_covers_every_extractor_extension() {
        for stylesheet in [
            "Button.module.css",
            "Button.module.scss",
            "Button.module.sass",
            "Button.module.less",
            "/project/src/components/Button.module.less",
        ] {
            assert!(
                is_css_module_stylesheet(std::path::Path::new(stylesheet)),
                "{stylesheet}"
            );
        }
        for other in [
            "Button.css",
            "Button.less",
            "Button.module.ts",
            "Button.module",
            "Button.module.json",
        ] {
            assert!(
                !is_css_module_stylesheet(std::path::Path::new(other)),
                "{other}"
            );
        }
    }

    #[test]
    fn css_module_narrowing_covers_every_extractor_extension() {
        for stylesheet in ["Button.module.less", "Button.module.sass"] {
            let path = std::path::Path::new(stylesheet);
            assert!(is_css_module_stylesheet(path), "{stylesheet}");
            assert!(is_css_module_path(path), "{stylesheet}");
        }
    }

    #[test]
    fn export_name_index_namespace_and_side_effect_match_nothing() {
        let exports = vec![
            make_export(ExportName::Named("foo".to_string())),
            make_export(ExportName::Default),
        ];
        let index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsDefaultExport);

        assert!(index.matches(&ImportedName::Namespace).is_empty());
        assert!(index.matches(&ImportedName::SideEffect).is_empty());
    }

    #[test]
    fn export_name_index_sync_picks_up_appended_exports() {
        let mut exports = vec![make_export(ExportName::Named("foo".to_string()))];
        let mut index = ExportNameIndex::build(&exports, NamedDefaultSpelling::IsDefaultExport);

        exports.push(make_export(ExportName::Named("foo".to_string())));
        exports.push(make_export(ExportName::Default));
        index.sync(&exports);

        assert_eq!(
            index.matches(&ImportedName::Named("foo".to_string())),
            &[0, 1]
        );
        assert_eq!(index.matches(&ImportedName::Default), &[2]);
    }

    #[test]
    fn css_module_path_matches_module_stylesheets_only() {
        for (path, expected) in [
            ("Button.module.css", true),
            ("Button.module.scss", true),
            ("Button.css", false),
            ("Button.module.ts", false),
            ("Button.module.less", true),
            ("/project/src/components/Button.module.css", true),
            ("Button.module", false),
            ("Button.module.module.css", true),
        ] {
            assert_eq!(
                is_css_module_path(std::path::Path::new(path)),
                expected,
                "{path}"
            );
        }
    }

    #[test]
    fn record_namespace_import_within_bounds() {
        let mut bitset = fixedbitset::FixedBitSet::with_capacity(4);
        record_namespace_import(FileId(2), &mut bitset, 4);
        assert!(bitset.contains(2));
    }

    #[test]
    fn record_namespace_import_out_of_bounds() {
        let mut bitset = fixedbitset::FixedBitSet::with_capacity(4);
        record_namespace_import(FileId(10), &mut bitset, 4);
        assert!(!bitset.contains(3));
    }

    #[test]
    fn record_package_usage_non_type_only() {
        let mut acc = make_acc(4);
        record_package_usage(&mut acc, "react", FileId(0), false);
        assert_eq!(acc.package_usage["react"], vec![FileId(0)]);
        assert!(!acc.type_only_package_usage.contains_key("react"));
    }

    #[test]
    fn record_package_usage_type_only() {
        let mut acc = make_acc(4);
        record_package_usage(&mut acc, "react", FileId(1), true);
        assert_eq!(acc.package_usage["react"], vec![FileId(1)]);
        assert_eq!(acc.type_only_package_usage["react"], vec![FileId(1)]);
    }

    #[test]
    fn record_package_usage_multiple_files() {
        let mut acc = make_acc(4);
        record_package_usage(&mut acc, "lodash", FileId(0), false);
        record_package_usage(&mut acc, "lodash", FileId(1), true);
        assert_eq!(acc.package_usage["lodash"], vec![FileId(0), FileId(1)]);
        assert_eq!(acc.type_only_package_usage["lodash"], vec![FileId(1)]);
    }

    fn make_acc(cap: usize) -> EdgeAccumulator<'static> {
        EdgeAccumulator {
            files: &[],
            package_usage: FxHashMap::default(),
            type_only_package_usage: FxHashMap::default(),
            asset_package_usage: FxHashMap::default(),
            eager_package_imports: FxHashMap::default(),
            external_files: FxHashMap::default(),
            namespace_imported: fixedbitset::FixedBitSet::with_capacity(cap),
            total_capacity: cap,
        }
    }

    fn make_import(imported_name: ImportedName, target: ResolveResult) -> ResolvedImport {
        ResolvedImport {
            info: fallow_types::extract::ImportInfo {
                source: "./target".to_string(),
                imported_name,
                local_name: "localVar".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::default(),
            },
            target,
        }
    }

    #[test]
    fn collect_import_edge_named_internal() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Named("foo".to_string()),
            ResolveResult::InternalModule(FileId(2)),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert_eq!(edges.len(), 1);
        assert_eq!(edges[&FileId(2)].len(), 1);
        assert!(matches!(
            edges[&FileId(2)][0].imported_name,
            ImportedName::Named(ref n) if n == "foo"
        ));
        assert!(!acc.namespace_imported.contains(2));
        assert_eq!(
            edges[&FileId(2)][0].mechanism,
            ModuleLoadMechanism::EsModule
        );
    }

    #[test]
    fn collect_import_edge_retains_commonjs_mechanism() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Namespace,
            ResolveResult::CommonJsInternalModule(FileId(2)),
        );

        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert_eq!(
            edges[&FileId(2)][0].mechanism,
            ModuleLoadMechanism::CommonJsRequire
        );
    }

    #[test]
    fn collect_import_edge_default_internal() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Default,
            ResolveResult::InternalModule(FileId(1)),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert_eq!(edges[&FileId(1)].len(), 1);
        assert!(matches!(
            edges[&FileId(1)][0].imported_name,
            ImportedName::Default
        ));
    }

    #[test]
    fn collect_import_edge_namespace_sets_bitset() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Namespace,
            ResolveResult::InternalModule(FileId(3)),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert!(acc.namespace_imported.contains(3));
        assert_eq!(edges[&FileId(3)].len(), 1);
    }

    #[test]
    fn collect_import_edge_side_effect_internal() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::SideEffect,
            ResolveResult::InternalModule(FileId(1)),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert_eq!(edges[&FileId(1)].len(), 1);
        assert!(matches!(
            edges[&FileId(1)][0].imported_name,
            ImportedName::SideEffect
        ));
        assert!(!acc.namespace_imported.contains(1));
    }

    #[test]
    fn collect_import_edge_npm_package() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Named("merge".to_string()),
            ResolveResult::NpmPackage("lodash".to_string()),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert!(edges.is_empty(), "npm packages should not create edges");
        assert_eq!(acc.package_usage["lodash"], vec![FileId(0)]);
    }

    #[test]
    fn collect_import_edge_npm_type_only() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = ResolvedImport {
            info: fallow_types::extract::ImportInfo {
                source: "react".to_string(),
                imported_name: ImportedName::Named("FC".to_string()),
                local_name: "FC".to_string(),
                is_type_only: true,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::default(),
            },
            target: ResolveResult::NpmPackage("react".to_string()),
        };
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert_eq!(acc.package_usage["react"], vec![FileId(0)]);
        assert_eq!(acc.type_only_package_usage["react"], vec![FileId(0)]);
    }

    #[test]
    fn collect_import_edge_external_file_ignored() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Named("x".to_string()),
            ResolveResult::ExternalFile(std::path::PathBuf::from("/node_modules/foo/index.js")),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert!(edges.is_empty());
        assert!(acc.package_usage.is_empty());
    }

    #[test]
    fn an_import_of_a_file_without_a_node_records_its_path() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let data = std::env::temp_dir().join("project/src/data.json");
        for target in [
            data.clone(),
            PathBuf::from("https://cdn.example.com/lib.js"),
        ] {
            let import = make_import(ImportedName::Default, ResolveResult::ExternalFile(target));
            collect_import_edge(&import, FileId(1), &mut edges, &mut acc);
        }

        assert_eq!(
            acc.external_files[&FileId(1)],
            vec![data],
            "a URL is not a file on disk"
        );
    }

    #[test]
    fn collect_import_edge_unresolvable_ignored() {
        let mut acc = make_acc(4);
        let mut edges: FxHashMap<FileId, Vec<ImportedSymbol>> = FxHashMap::default();
        let import = make_import(
            ImportedName::Named("x".to_string()),
            ResolveResult::Unresolvable("./missing".to_string()),
        );
        collect_import_edge(&import, FileId(0), &mut edges, &mut acc);

        assert!(edges.is_empty());
    }

    #[test]
    fn collect_edges_sorted_by_target_id() {
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/entry.ts"),
            resolved_imports: vec![
                ResolvedImport {
                    info: fallow_types::extract::ImportInfo {
                        source: "./c".to_string(),
                        imported_name: ImportedName::Named("c".to_string()),
                        local_name: "c".to_string(),
                        is_type_only: false,
                        is_type_only_star: false,
                        from_style: false,
                        span: oxc_span::Span::new(0, 5),
                        source_span: oxc_span::Span::default(),
                    },
                    target: ResolveResult::InternalModule(FileId(3)),
                },
                ResolvedImport {
                    info: fallow_types::extract::ImportInfo {
                        source: "./a".to_string(),
                        imported_name: ImportedName::Named("a".to_string()),
                        local_name: "a".to_string(),
                        is_type_only: false,
                        is_type_only_star: false,
                        from_style: false,
                        span: oxc_span::Span::new(10, 15),
                        source_span: oxc_span::Span::default(),
                    },
                    target: ResolveResult::InternalModule(FileId(1)),
                },
            ],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let sorted = collect_edges_for_module(&resolved, FileId(0), &mut acc);

        assert_eq!(sorted.len(), 2);
        assert_eq!(sorted[0].0, FileId(1));
        assert_eq!(sorted[1].0, FileId(3));
    }

    #[test]
    fn collect_edges_re_exports_use_side_effect() {
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            re_exports: vec![crate::resolve::ResolvedReExport {
                info: fallow_types::extract::ReExportInfo {
                    source: "./utils".to_string(),
                    imported_name: "foo".to_string(),
                    exported_name: "foo".to_string(),
                    is_type_only: false,
                    span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::new(0, 0),
                    source_span: oxc_span::Span::new(0, 0),
                    visibility: VisibilityTag::None,
                    expected_unused_reason: None,
                },
                target: ResolveResult::InternalModule(FileId(1)),
            }],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let sorted = collect_edges_for_module(&resolved, FileId(0), &mut acc);

        assert_eq!(sorted.len(), 1);
        assert_eq!(sorted[0].0, FileId(1));
        assert!(matches!(
            sorted[0].1[0].imported_name,
            ImportedName::SideEffect
        ));
    }

    #[test]
    fn collect_edges_re_export_npm_records_usage() {
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            re_exports: vec![crate::resolve::ResolvedReExport {
                info: fallow_types::extract::ReExportInfo {
                    source: "react".to_string(),
                    imported_name: "useState".to_string(),
                    exported_name: "useState".to_string(),
                    is_type_only: false,
                    span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::new(0, 0),
                    source_span: oxc_span::Span::new(0, 0),
                    visibility: VisibilityTag::None,
                    expected_unused_reason: None,
                },
                target: ResolveResult::NpmPackage("react".to_string()),
            }],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let sorted = collect_edges_for_module(&resolved, FileId(0), &mut acc);

        assert!(sorted.is_empty(), "npm re-exports should not create edges");
        assert_eq!(acc.package_usage["react"], vec![FileId(0)]);
    }

    fn package_re_export(
        source: &str,
        imported_name: &str,
        is_type_only: bool,
    ) -> crate::resolve::ResolvedReExport {
        crate::resolve::ResolvedReExport {
            info: fallow_types::extract::ReExportInfo {
                source: source.to_string(),
                imported_name: imported_name.to_string(),
                exported_name: imported_name.to_string(),
                is_type_only,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::NpmPackage(source.to_string()),
        }
    }

    #[test]
    fn collect_edges_value_package_re_exports_load_eagerly() {
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            re_exports: vec![
                package_re_export("pkg-a", "x", false),
                package_re_export("pkg-b", "*", false),
                package_re_export("pkg-types", "Shape", true),
            ],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        collect_edges_for_module(&resolved, FileId(0), &mut acc);

        let eager: Vec<&str> = acc.eager_package_imports[&FileId(0)]
            .iter()
            .map(|import| import.specifier.as_str())
            .collect();
        assert_eq!(
            eager,
            ["pkg-a", "pkg-b"],
            "a type-only re-export does not load its package"
        );
    }

    #[test]
    fn collect_edges_dynamic_patterns_set_namespace() {
        let pattern = fallow_types::extract::DynamicImportPattern {
            prefix: "./locales/".to_string(),
            suffix: Some(".json".to_string()),
            span: oxc_span::Span::new(0, 10),
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name: fallow_types::extract::ImportedName::Namespace,
        };
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/i18n.ts"),
            resolved_dynamic_patterns: vec![(pattern, vec![FileId(1), FileId(2)])],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let sorted = collect_edges_for_module(&resolved, FileId(0), &mut acc);

        assert_eq!(sorted.len(), 2);
        assert!(acc.namespace_imported.contains(1));
        assert!(acc.namespace_imported.contains(2));
    }

    #[test]
    fn collect_edges_dynamic_patterns_credit_each_target_once() {
        // One importing file holding three dynamic-import patterns whose match sets
        // all overlap on FileId(1). Without per-file dedup, FileId(1) would accrue one
        // Namespace symbol per matching pattern (the O(patterns * files) blow-up of
        // issue #963). With dedup it is credited exactly once.
        let mk = |prefix: &str| fallow_types::extract::DynamicImportPattern {
            prefix: prefix.to_string(),
            suffix: None,
            span: oxc_span::Span::new(0, 1),
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name: fallow_types::extract::ImportedName::Namespace,
        };
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/loader.ts"),
            resolved_dynamic_patterns: vec![
                (mk("./a/"), vec![FileId(1), FileId(2)]),
                (mk("./b/"), vec![FileId(1)]),
                (mk("./c/"), vec![FileId(1)]),
            ],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let sorted = collect_edges_for_module(&resolved, FileId(0), &mut acc);

        assert_eq!(sorted.len(), 2, "two distinct targets (FileId 1 and 2)");
        let target_one = sorted
            .iter()
            .find(|(t, _)| *t == FileId(1))
            .expect("target 1 present");
        assert_eq!(
            target_one.1.len(),
            1,
            "FileId(1) credited once despite three matching patterns"
        );
        assert!(acc.namespace_imported.contains(1));
        assert!(acc.namespace_imported.contains(2));
    }

    #[test]
    fn collect_edges_dynamic_patterns_dedup_is_per_importing_file() {
        // Two different importing files both pattern-match the same target FileId(2).
        // The dedup set is per-file (rebuilt per `collect_edges_for_module` call), so
        // each importer independently creates its own edge to FileId(2). A global
        // dedup would silently drop the second importer's reachability contribution.
        let mk = || fallow_types::extract::DynamicImportPattern {
            prefix: "./x/".to_string(),
            suffix: None,
            span: oxc_span::Span::new(0, 1),
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name: fallow_types::extract::ImportedName::Namespace,
        };
        let importer_a = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/a.ts"),
            resolved_dynamic_patterns: vec![(mk(), vec![FileId(2)])],
            ..Default::default()
        };
        let importer_b = ResolvedModule {
            file_id: FileId(1),
            path: std::path::PathBuf::from("/project/b.ts"),
            resolved_dynamic_patterns: vec![(mk(), vec![FileId(2)])],
            ..Default::default()
        };
        let mut acc = make_acc(4);
        let edges_a = collect_edges_for_module(&importer_a, FileId(0), &mut acc);
        let edges_b = collect_edges_for_module(&importer_b, FileId(1), &mut acc);

        assert_eq!(
            edges_a.len(),
            1,
            "importer A creates its own edge to target 2"
        );
        assert_eq!(
            edges_b.len(),
            1,
            "importer B independently creates its own edge to target 2"
        );
        assert_eq!(edges_a[0].0, FileId(2));
        assert_eq!(edges_b[0].0, FileId(2));
    }

    #[test]
    fn collect_edges_dynamic_patterns_dedup_by_target_and_mechanism() {
        let pattern = |mechanism| fallow_types::extract::DynamicImportPattern {
            prefix: "./modules/".to_string(),
            suffix: None,
            span: oxc_span::Span::new(0, 1),
            mechanism,
            excludes: Vec::new(),
            imported_name: fallow_types::extract::ImportedName::Namespace,
        };
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/loader.ts"),
            resolved_dynamic_patterns: vec![
                (pattern(ModuleLoadMechanism::EsModule), vec![FileId(1)]),
                (
                    pattern(ModuleLoadMechanism::CommonJsRequire),
                    vec![FileId(1)],
                ),
            ],
            ..Default::default()
        };
        let mut acc = make_acc(2);

        let edges = collect_edges_for_module(&resolved, FileId(0), &mut acc);
        let mechanisms: FxHashSet<_> = edges[0].1.iter().map(|symbol| symbol.mechanism).collect();

        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].1.len(), 2);
        assert_eq!(
            mechanisms,
            FxHashSet::from_iter([
                ModuleLoadMechanism::EsModule,
                ModuleLoadMechanism::CommonJsRequire,
            ])
        );
    }

    #[test]
    fn collect_edges_dynamic_patterns_keep_each_imported_name() {
        let pattern = |imported_name| fallow_types::extract::DynamicImportPattern {
            prefix: "./modules/".to_string(),
            suffix: None,
            span: oxc_span::Span::new(0, 1),
            mechanism: ModuleLoadMechanism::EsModule,
            excludes: Vec::new(),
            imported_name,
        };
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/loader.ts"),
            resolved_dynamic_patterns: vec![
                (pattern(ImportedName::SideEffect), vec![FileId(1)]),
                (pattern(ImportedName::Namespace), vec![FileId(1)]),
                (pattern(ImportedName::SideEffect), vec![FileId(2)]),
            ],
            ..Default::default()
        };
        let mut acc = make_acc(3);

        let edges = collect_edges_for_module(&resolved, FileId(0), &mut acc);
        let names: Vec<Vec<ImportedName>> = edges
            .iter()
            .map(|(_, symbols)| {
                symbols
                    .iter()
                    .map(|symbol| symbol.imported_name.clone())
                    .collect()
            })
            .collect();

        assert_eq!(
            names,
            vec![
                vec![ImportedName::SideEffect, ImportedName::Namespace],
                vec![ImportedName::SideEffect],
            ]
        );
        assert!(acc.namespace_imported.contains(1));
        assert!(!acc.namespace_imported.contains(2));
    }

    #[test]
    fn star_re_export_does_not_create_named_export_symbol() {
        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: std::path::PathBuf::from("/project/barrel.ts"),
                size_bytes: 50,
            },
            DiscoveredFile {
                id: FileId(1),
                path: std::path::PathBuf::from("/project/source.ts"),
                size_bytes: 50,
            },
        ];
        let entry_points = vec![fallow_types::discover::EntryPoint {
            path: std::path::PathBuf::from("/project/barrel.ts"),
            source: fallow_types::discover::EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: std::path::PathBuf::from("/project/barrel.ts"),
                re_exports: vec![crate::resolve::ResolvedReExport {
                    info: fallow_types::extract::ReExportInfo {
                        source: "./source".to_string(),
                        imported_name: "*".to_string(),
                        exported_name: "*".to_string(),
                        is_type_only: false,
                        span: oxc_span::Span::default(),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(FileId(1)),
                }],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: std::path::PathBuf::from("/project/source.ts"),
                exports: vec![fallow_types::extract::ExportInfo {
                    name: ExportName::Named("helper".to_string()),
                    local_name: Some("helper".to_string()),
                    is_type_only: false,
                    visibility: VisibilityTag::None,
                    expected_unused_reason: None,
                    span: oxc_span::Span::new(0, 20),
                    members: vec![],
                    is_side_effect_used: false,
                    super_class: None,
                    deprecated: false,
                    deprecated_reason: None,
                }]
                .into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let barrel = &graph.modules[0];
        assert!(
            barrel.exports.is_empty(),
            "star re-export should not create named export symbols on barrel"
        );
    }

    #[test]
    fn re_export_skips_duplicate_export_name() {
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            size_bytes: 50,
        }];
        let entry_points = vec![fallow_types::discover::EntryPoint {
            path: std::path::PathBuf::from("/project/barrel.ts"),
            source: fallow_types::discover::EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            exports: vec![fallow_types::extract::ExportInfo {
                name: ExportName::Named("foo".to_string()),
                local_name: Some("foo".to_string()),
                is_type_only: false,
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
                span: oxc_span::Span::new(0, 20),
                members: vec![],
                is_side_effect_used: false,
                super_class: None,
                deprecated: false,
                deprecated_reason: None,
            }]
            .into(),
            re_exports: vec![crate::resolve::ResolvedReExport {
                info: fallow_types::extract::ReExportInfo {
                    source: "./source".to_string(),
                    imported_name: "foo".to_string(),
                    exported_name: "foo".to_string(),
                    is_type_only: false,
                    span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::new(0, 0),
                    source_span: oxc_span::Span::new(0, 0),
                    visibility: VisibilityTag::None,
                    expected_unused_reason: None,
                },
                target: ResolveResult::InternalModule(FileId(1)),
            }],
            ..Default::default()
        }];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let barrel = &graph.modules[0];
        assert_eq!(
            barrel
                .exports
                .iter()
                .filter(|e| e.name.to_string() == "foo")
                .count(),
            1,
            "duplicate export name from re-export should be skipped"
        );
    }

    #[test]
    fn duplicate_named_re_exports_keep_first_metadata_and_source_order() {
        let make_re_export =
            |name: &str, is_type_only: bool, start: u32| crate::resolve::ResolvedReExport {
                info: fallow_types::extract::ReExportInfo {
                    source: "./source".to_string(),
                    imported_name: name.to_string(),
                    exported_name: name.to_string(),
                    is_type_only,
                    span: oxc_span::Span::new(start, start + 1),
                    statement_span: oxc_span::Span::new(0, 0),
                    source_span: oxc_span::Span::new(0, 0),
                    visibility: VisibilityTag::None,
                    expected_unused_reason: None,
                },
                target: ResolveResult::Unresolvable("./source".to_string()),
            };
        let resolved = ResolvedModule {
            file_id: FileId(0),
            path: std::path::PathBuf::from("/project/barrel.ts"),
            re_exports: vec![
                make_re_export("first", true, 10),
                make_re_export("first", false, 20),
                make_re_export("second", false, 30),
                make_re_export("third", false, 40),
                make_re_export("fourth", false, 50),
                make_re_export("fifth", false, 60),
                make_re_export("sixth", false, 70),
                make_re_export("seventh", false, 80),
                make_re_export("eighth", false, 90),
            ],
            ..Default::default()
        };
        let mut exports = Vec::new();

        append_named_re_export_stubs(&mut exports, &resolved);

        assert_eq!(exports.len(), 8);
        assert_eq!(exports[0].name, ExportName::Named("first".to_string()));
        assert!(exports[0].is_type_only);
        assert_eq!(exports[0].span, oxc_span::Span::new(10, 11));
        assert_eq!(exports[1].name, ExportName::Named("second".to_string()));
    }
}
