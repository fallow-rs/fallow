//! Propagation functions for re-export chain resolution.
//!
//! Handles both star (`export * from`) and named (`export { foo } from`) re-exports,
//! including entry-point special cases where exports are consumed externally.

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

#[cfg(test)]
use std::cell::Cell;

use fallow_types::discover::FileId;
use fallow_types::extract::{ExportName, ModuleLoadMechanism};

use crate::graph::effective_exports::{
    DeclarationSlotQuery, EffectiveExportBinding, EffectiveExportIndex, EffectiveExportResolution,
    ExportNameId, ExportNamespace,
};
use crate::graph::effective_re_exports::{
    InternedEffectiveDeclarationRoute, InternedEffectiveDeclarationRoutes,
};
use crate::graph::types::{
    ExportSymbol, ModuleNode, ReferenceKind, ReferencePathInterner, RoutedReference,
    RoutedReferenceKey, SymbolReference,
};
use crate::graph::{EdgeRef, EdgeTable, ImportedNameRef};
use crate::resolve::ResolvedModule;

#[cfg(test)]
thread_local! {
    static STAR_REFERENCE_SET_REBUILDS: Cell<usize> = const { Cell::new(0) };
    static STAR_NAME_CHECKS: Cell<usize> = const { Cell::new(0) };
    static STAR_SOURCE_FILTER_DISABLED: Cell<bool> = const { Cell::new(false) };
}

/// Run with the source-name filter off, so every name reaches
/// `resolves_through`. The differential check uses it as its oracle.
#[cfg(test)]
pub(super) fn without_star_source_filter<T>(run: impl FnOnce() -> T) -> T {
    let previous = STAR_SOURCE_FILTER_DISABLED.replace(true);
    let result = run();
    STAR_SOURCE_FILTER_DISABLED.set(previous);
    result
}

#[cfg(test)]
fn star_source_filter_disabled() -> bool {
    STAR_SOURCE_FILTER_DISABLED.get()
}

#[cfg(not(test))]
const fn star_source_filter_disabled() -> bool {
    false
}

/// Count the names that star propagation checks against a star source.
#[cfg(test)]
pub(super) fn count_star_name_checks<T>(run: impl FnOnce() -> T) -> (T, usize) {
    STAR_NAME_CHECKS.set(0);
    let result = run();
    let checks = STAR_NAME_CHECKS.get();
    (result, checks)
}

#[cfg(test)]
pub(super) fn count_star_reference_set_rebuilds<T>(run: impl FnOnce() -> T) -> (T, usize) {
    STAR_REFERENCE_SET_REBUILDS.set(0);
    let result = run();
    let rebuilds = STAR_REFERENCE_SET_REBUILDS.get();
    (result, rebuilds)
}

/// Handle `export * from './source'`: propagate named imports through to the source module.
///
/// Star re-exports don't create named `ExportSymbol` entries on the barrel. Instead we look
/// at which named imports other modules make from the barrel and propagate each to the
/// matching export in the source module.
///
/// Returns `true` if any new references were added.
pub(in crate::graph) struct StarReExportPropagation<'a> {
    pub(in crate::graph) modules: &'a mut [ModuleNode],
    pub(in crate::graph) edges: &'a EdgeTable,
    pub(in crate::graph) edges_by_target: &'a FxHashMap<FileId, Vec<usize>>,
    pub(in crate::graph) binding_usage: &'a ImportBindingUsageIndex<'a>,
    pub(in crate::graph) effective_exports: &'a EffectiveExportIndex,
    pub(in crate::graph) barrel_id: FileId,
    pub(in crate::graph) barrel_idx: usize,
    pub(in crate::graph) source_id: FileId,
    pub(in crate::graph) source_idx: usize,
    pub(in crate::graph) open_star_barrels: &'a FxHashSet<FileId>,
    pub(in crate::graph) triggering_is_type_only: bool,
    pub(in crate::graph) synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
    pub(in crate::graph) reference_paths: &'a mut ReferencePathInterner,
    pub(in crate::graph) named_star_refs: &'a mut NamedStarRefCache,
}

/// Named imports into one star barrel, grouped by name in first-seen order.
///
/// The import edges, the binding usage and the effective exports do not change
/// during propagation, and interning a direct reference path gives the same id
/// each time, so each barrel builds this once. Before, every `(barrel, source)`
/// tuple rebuilt it and then checked every name against its source, which cost
/// imports times star sources on a barrel-heavy monorepo.
#[derive(Default)]
pub(in crate::graph) struct BarrelNamedStarRefs {
    groups: Vec<(String, Vec<RoutedReference>)>,
    ids: Vec<Option<ExportNameId>>,
    by_name: FxHashMap<String, usize>,
    by_id: FxHashMap<ExportNameId, usize>,
}

pub(in crate::graph) type NamedStarRefCache = FxHashMap<FileId, BarrelNamedStarRefs>;

impl BarrelNamedStarRefs {
    fn build(
        named_refs: Vec<(&str, RoutedReference)>,
        effective_exports: &EffectiveExportIndex,
    ) -> Self {
        let mut refs = Self::default();
        for (name, reference) in named_refs {
            if let Some(&group) = refs.by_name.get(name) {
                refs.groups[group].1.push(reference);
                continue;
            }
            let group = refs.groups.len();
            let id = effective_exports.name_id(name);
            if let Some(id) = id {
                refs.by_id.insert(id, group);
            }
            refs.by_name.insert(name.to_owned(), group);
            refs.ids.push(id);
            refs.groups.push((name.to_owned(), vec![reference]));
        }
        refs
    }

    /// Groups whose name resolves on `source_id`, in first-seen order. A name
    /// that does not resolve on the source cannot pass `resolves_through`, so
    /// the walk covers the smaller of the two name sets.
    fn groups_on_source(
        &self,
        effective_exports: &EffectiveExportIndex,
        source_id: FileId,
    ) -> Vec<usize> {
        if star_source_filter_disabled() {
            return (0..self.groups.len()).collect();
        }
        let source_names = effective_exports.names_on(source_id);
        let mut groups: Vec<usize> = if source_names.len() < self.groups.len() {
            source_names
                .iter()
                .filter_map(|id| self.by_id.get(id).copied())
                .collect()
        } else {
            self.ids
                .iter()
                .enumerate()
                .filter(|(_, id)| id.is_some_and(|id| effective_exports.has_name(source_id, id)))
                .map(|(group, _)| group)
                .collect()
        };
        groups.sort_unstable();
        groups
    }
}

pub(in crate::graph) fn propagate_star_re_export(input: StarReExportPropagation<'_>) -> bool {
    let StarReExportPropagation {
        modules,
        edges,
        edges_by_target,
        binding_usage,
        effective_exports,
        barrel_id,
        barrel_idx,
        source_id,
        source_idx,
        open_star_barrels,
        triggering_is_type_only,
        synthetic_stubs,
        reference_paths,
        named_star_refs,
    } = input;

    if open_star_barrels.contains(&modules[barrel_idx].file_id) {
        return propagate_entry_point_star(EntryPointStarPropagation {
            modules,
            barrel_id,
            source_idx,
            source_id,
            effective_exports,
            triggering_is_type_only,
            reference_paths,
        });
    }

    let barrel_file_id = modules[barrel_idx].file_id;
    let named = named_star_refs.entry(barrel_file_id).or_insert_with(|| {
        BarrelNamedStarRefs::build(
            named_star_refs_for_barrel(
                edges,
                edges_by_target,
                binding_usage,
                effective_exports,
                barrel_file_id,
                reference_paths,
            ),
            effective_exports,
        )
    });
    let refs_by_name = star_refs_for_source(
        named,
        barrel_star_refs(&modules[barrel_idx]),
        effective_exports,
        source_id,
    );

    let source_has_star_re_exports = modules[source_idx]
        .re_exports
        .iter()
        .any(|re| re.exported_name == "*");

    let matching_exports_by_name = build_named_export_index(&modules[source_idx]);

    let mut changed = false;
    let mut existing_references: FxHashSet<RoutedReferenceKey> = FxHashSet::default();
    let source = &mut modules[source_idx];
    for (name, refs) in &refs_by_name {
        #[cfg(test)]
        if !star_source_filter_disabled() {
            STAR_NAME_CHECKS.set(STAR_NAME_CHECKS.get() + 1);
        }
        let type_resolves = star_forwards_binding(
            effective_exports,
            barrel_id,
            source_id,
            name,
            ExportNamespace::Type,
        );
        let value_resolves = star_forwards_binding(
            effective_exports,
            barrel_id,
            source_id,
            name,
            ExportNamespace::Value,
        );
        if !type_resolves && !value_resolves {
            continue;
        }
        let matching_exports: &[usize] = matching_exports_by_name
            .get(name.as_str())
            .map_or(&[], Vec::as_slice);
        changed |= apply_star_refs_to_source(ApplyStarRefs {
            source: &mut *source,
            name,
            refs,
            effective_exports,
            type_resolves,
            value_resolves,
            matching_exports,
            source_id,
            triggering_is_type_only,
            source_has_star_re_exports,
            existing_references: &mut existing_references,
            synthetic_stubs: &mut *synthetic_stubs,
            reference_paths,
        });
    }
    changed
}

/// Whether `export * from source` on the barrel supplies `name`. A declaration
/// the barrel owns shadows the star, even when the source reaches that same
/// declaration back through a re-export cycle (issue #6715).
fn star_forwards_binding(
    effective_exports: &EffectiveExportIndex,
    barrel_id: FileId,
    source_id: FileId,
    name: &str,
    namespace: ExportNamespace,
) -> bool {
    if let EffectiveExportResolution::Unique(binding) =
        effective_exports.resolve(barrel_id, name, namespace)
        && binding.origin_file() == barrel_id
        && binding.origin_slot().is_some()
    {
        return false;
    }
    effective_exports.resolves_through(barrel_id, name, source_id, name, namespace)
}

/// Index the source module's named exports by name so the per-re-exported-name
/// star propagation can look up matching exports in O(1) instead of rescanning
/// `source.exports` once per name.
///
/// Issue #1843 follow-up: the removed per-name scan was O(names x source_exports)
/// and re-ran on every fixpoint visit, dominating wide-barrel re-export
/// resolution. The map is built once over the module's pre-existing exports;
/// synthetic exports appended during propagation are always named after the name
/// currently being processed (each name is visited exactly once), so they never
/// need to appear in a later name's lookup. The result is therefore byte-identical
/// to the exact-`ExportName::Named`-match, ascending-index scan it replaces.
///
/// Unlike `ExportNameIndex` (issue #2374), this map keeps a `"default"` key
/// rather than folding it into a default slot. Star propagation never forwards
/// `default`, and the `name == "default"` early returns in
/// `named_refs_for_edge` and `apply_star_refs_to_source` mean the entry
/// is never read, so the two indexes cannot disagree in practice.
fn build_named_export_index(source: &ModuleNode) -> FxHashMap<String, Vec<usize>> {
    let mut index: FxHashMap<String, Vec<usize>> =
        FxHashMap::with_capacity_and_hasher(source.exports.len(), FxBuildHasher);
    for (idx, export) in source.exports.iter().enumerate() {
        if let ExportName::Named(name) = &export.name {
            index.entry(name.clone()).or_default().push(idx);
        }
    }
    index
}

/// The per-name references that must propagate from a star barrel to one
/// source: named imports made directly from the barrel plus any references
/// already attached to the barrel's own exports. Names that do not resolve on
/// the source are left out, because no reference can pass through for them.
fn star_refs_for_source(
    named: &BarrelNamedStarRefs,
    barrel_refs: Vec<(String, Vec<RoutedReference>)>,
    effective_exports: &EffectiveExportIndex,
    source_id: FileId,
) -> Vec<(String, Vec<RoutedReference>)> {
    let selected = named.groups_on_source(effective_exports, source_id);
    let mut refs_by_name: Vec<(String, Vec<RoutedReference>)> = selected
        .iter()
        .map(|&group| named.groups[group].clone())
        .collect();
    let mut barrel_only: FxHashMap<String, usize> = FxHashMap::default();
    for (name, refs) in barrel_refs {
        if let Some(&group) = named.by_name.get(&name) {
            if let Ok(position) = selected.binary_search(&group) {
                refs_by_name[position].1.extend(refs);
            }
            continue;
        }
        if let Some(&position) = barrel_only.get(&name) {
            refs_by_name[position].1.extend(refs);
            continue;
        }
        let resolves_on_source = star_source_filter_disabled()
            || effective_exports
                .name_id(&name)
                .is_some_and(|id| effective_exports.has_name(source_id, id));
        if resolves_on_source {
            barrel_only.insert(name.clone(), refs_by_name.len());
            refs_by_name.push((name, refs));
        }
    }
    refs_by_name
}

fn named_star_refs_for_barrel<'a>(
    edges: &'a EdgeTable,
    edges_by_target: &FxHashMap<FileId, Vec<usize>>,
    binding_usage: &ImportBindingUsageIndex<'_>,
    effective_exports: &EffectiveExportIndex,
    barrel_file_id: FileId,
    reference_paths: &mut ReferencePathInterner,
) -> Vec<(&'a str, RoutedReference)> {
    edges_by_target
        .get(&barrel_file_id)
        .map(|indices| {
            indices
                .iter()
                .flat_map(|&idx| {
                    named_refs_for_edge(
                        &edges.at(idx),
                        binding_usage,
                        effective_exports,
                        reference_paths,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn named_refs_for_edge<'a>(
    edge: &EdgeRef<'a>,
    binding_usage: &ImportBindingUsageIndex<'_>,
    effective_exports: &EffectiveExportIndex,
    reference_paths: &mut ReferencePathInterner,
) -> Vec<(&'a str, RoutedReference)> {
    let mut references = Vec::new();
    for symbol in edge.symbols {
        let ImportedNameRef::Named(name) = symbol.imported_name else {
            continue;
        };
        if name == "default" {
            continue;
        }
        // The re-export edge of the importing module carries this credit.
        if binding_usage
            .forward_only
            .contains(edge.source, symbol.local_name)
        {
            continue;
        }

        let uses_type =
            symbol.is_type_only || binding_usage.has_type_usage(edge.source, symbol.local_name);
        let uses_value =
            !symbol.is_type_only && binding_usage.has_value_usage(edge.source, symbol.local_name);
        // A binding with no recorded usage keeps the value-space fallback unless
        // the name exists only as a type on the barrel, in which case the value
        // guess would attach nothing and drop the type export's only reference.
        // Unused-import analysis still owns whether that site is reported.
        let namespaces: &[ExportNamespace] = match (uses_type, uses_value) {
            (true, true) => &[ExportNamespace::Type, ExportNamespace::Value],
            (true, false) => &[ExportNamespace::Type],
            (false, true) => &[ExportNamespace::Value],
            (false, false) => unclassified_binding_namespaces(effective_exports, edge.target, name),
        };
        let path = reference_paths.direct(edge.target, symbol.mechanism);
        for &namespace in namespaces {
            references.push((
                name,
                RoutedReference {
                    reference: SymbolReference {
                        from_file: edge.source,
                        kind: ReferenceKind::NamedImport,
                        namespace,
                        import_span: symbol.import_span,
                        decorator_metadata: symbol
                            .decorator_metadata()
                            .filter(|_| namespace == ExportNamespace::Type),
                    },
                    path,
                },
            ));
        }
    }
    references
}

/// Keep an unclassified binding on the only namespace that resolves, so a
/// type-only name reached through the barrel still credits its export.
fn unclassified_binding_namespaces(
    effective_exports: &EffectiveExportIndex,
    barrel: FileId,
    name: &str,
) -> &'static [ExportNamespace] {
    if !resolves_uniquely(effective_exports, barrel, name, ExportNamespace::Value)
        && resolves_uniquely(effective_exports, barrel, name, ExportNamespace::Type)
    {
        return &[ExportNamespace::Type];
    }
    &[ExportNamespace::Value]
}

fn resolves_uniquely(
    effective_exports: &EffectiveExportIndex,
    file_id: FileId,
    name: &str,
    namespace: ExportNamespace,
) -> bool {
    matches!(
        effective_exports.resolve(file_id, name, namespace),
        EffectiveExportResolution::Unique(_)
    )
}

fn barrel_star_refs(module: &ModuleNode) -> Vec<(String, Vec<RoutedReference>)> {
    module
        .exports
        .iter()
        .filter(|export| !export.references.is_empty())
        .map(|export| {
            let name = export.name.to_string();
            let refs = export.routed_references().collect();
            (name, refs)
        })
        .collect()
}

struct ApplyStarRefs<'a> {
    source: &'a mut ModuleNode,
    name: &'a str,
    refs: &'a [RoutedReference],
    effective_exports: &'a EffectiveExportIndex,
    type_resolves: bool,
    value_resolves: bool,
    /// Indices into `source.exports` whose name exactly matches `name`, prebuilt
    /// once per source module by `build_named_export_index` (issue #1843 follow-up).
    matching_exports: &'a [usize],
    source_id: FileId,
    triggering_is_type_only: bool,
    source_has_star_re_exports: bool,
    existing_references: &'a mut FxHashSet<RoutedReferenceKey>,
    synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
    reference_paths: &'a mut ReferencePathInterner,
}

/// Attach the collected references for one re-exported name to the source
/// module, creating a synthetic stub when the source forwards via its own
/// `export *`. Returns `true` if any reference or stub was added.
fn apply_star_refs_to_source(input: ApplyStarRefs<'_>) -> bool {
    let ApplyStarRefs {
        source,
        name,
        refs,
        effective_exports,
        type_resolves,
        value_resolves,
        matching_exports,
        source_id,
        triggering_is_type_only,
        source_has_star_re_exports,
        existing_references,
        synthetic_stubs,
        reference_paths,
    } = input;

    if name == "default" {
        return false;
    }

    if !matching_exports.is_empty() {
        apply_star_refs_to_matching_exports(ApplyMatchingStarRefs {
            source,
            name,
            refs,
            effective_exports,
            type_resolves,
            value_resolves,
            source_id,
            triggering_is_type_only,
            source_has_star_re_exports,
            matching_exports,
            existing_references,
            synthetic_stubs,
            reference_paths,
        })
    } else if source_has_star_re_exports {
        create_synthetic_exports_for_refs(CreateSyntheticExports {
            source,
            name,
            export_name: ExportName::Named(name.to_string()),
            refs,
            type_resolves,
            value_resolves,
            source_id,
            triggering_is_type_only,
            synthetic_stubs,
            reference_paths,
        })
    } else {
        false
    }
}

struct ApplyMatchingStarRefs<'a> {
    source: &'a mut ModuleNode,
    name: &'a str,
    refs: &'a [RoutedReference],
    effective_exports: &'a EffectiveExportIndex,
    type_resolves: bool,
    value_resolves: bool,
    source_id: FileId,
    triggering_is_type_only: bool,
    source_has_star_re_exports: bool,
    matching_exports: &'a [usize],
    existing_references: &'a mut FxHashSet<RoutedReferenceKey>,
    synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
    reference_paths: &'a mut ReferencePathInterner,
}

struct MatchingStarExports {
    type_indices: Vec<usize>,
    value_indices: Vec<usize>,
}

#[derive(Clone, Copy)]
struct StarExportTargets {
    has_type: bool,
    has_value: bool,
    type_resolves: bool,
    value_resolves: bool,
}

fn apply_star_refs_to_matching_exports(input: ApplyMatchingStarRefs<'_>) -> bool {
    let ApplyMatchingStarRefs {
        source,
        name,
        refs,
        effective_exports,
        type_resolves,
        value_resolves,
        source_id,
        triggering_is_type_only,
        source_has_star_re_exports,
        matching_exports,
        existing_references,
        synthetic_stubs,
        reference_paths,
    } = input;

    let can_synthesize = source_has_star_re_exports;
    let mut exports =
        matching_star_exports(source, matching_exports, effective_exports, source_id, name);
    let (needs_type_export, needs_value_export) = required_matching_star_exports(
        refs,
        type_resolves && (!exports.type_indices.is_empty() || can_synthesize),
        value_resolves
            && (!exports.value_indices.is_empty() || (can_synthesize && !triggering_is_type_only)),
        triggering_is_type_only,
    );

    let mut changed = ensure_matching_star_exports(EnsureMatchingStarExports {
        source,
        name,
        source_id,
        needs_type_export,
        needs_value_export,
        can_synthesize,
        exports: &mut exports,
        synthetic_stubs,
    });
    changed |= attach_matching_star_refs(AttachMatchingStarRefs {
        source,
        refs,
        triggering_is_type_only,
        type_resolves,
        value_resolves,
        exports: &exports,
        existing_references,
        source_id,
        reference_paths,
    });
    changed
}

fn matching_star_exports(
    source: &ModuleNode,
    matching_exports: &[usize],
    effective_exports: &EffectiveExportIndex,
    source_id: FileId,
    name: &str,
) -> MatchingStarExports {
    MatchingStarExports {
        type_indices: effective_exports.declaration_slots(
            &source.exports,
            matching_exports,
            source_id,
            name,
            ExportNamespace::Type,
        ),
        value_indices: effective_exports.declaration_slots(
            &source.exports,
            matching_exports,
            source_id,
            name,
            ExportNamespace::Value,
        ),
    }
}

fn required_matching_star_exports(
    refs: &[RoutedReference],
    effective_has_type_exports: bool,
    effective_has_value_exports: bool,
    triggering_is_type_only: bool,
) -> (bool, bool) {
    let mut needs_type_export = false;
    let mut needs_value_export = false;
    for routed in refs {
        let (attach_type_exports, attach_value_exports) = star_reference_attach_targets(
            routed.reference.namespace,
            StarExportTargets {
                has_type: effective_has_type_exports,
                has_value: effective_has_value_exports,
                type_resolves: effective_has_type_exports,
                value_resolves: effective_has_value_exports,
            },
            triggering_is_type_only,
        );
        needs_type_export |= attach_type_exports;
        needs_value_export |= attach_value_exports;
    }
    (needs_type_export, needs_value_export)
}

struct EnsureMatchingStarExports<'a> {
    source: &'a mut ModuleNode,
    name: &'a str,
    source_id: FileId,
    needs_type_export: bool,
    needs_value_export: bool,
    can_synthesize: bool,
    exports: &'a mut MatchingStarExports,
    synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
}

fn ensure_matching_star_exports(input: EnsureMatchingStarExports<'_>) -> bool {
    let EnsureMatchingStarExports {
        source,
        name,
        source_id,
        needs_type_export,
        needs_value_export,
        can_synthesize,
        exports,
        synthetic_stubs,
    } = input;

    let mut changed = false;
    if needs_type_export
        && exports.type_indices.is_empty()
        && can_synthesize
        && let Some(idx) = synthesize_and_locate_star_export(
            source,
            source_id,
            name,
            true,
            synthetic_stubs,
            &mut changed,
        )
    {
        exports.type_indices.push(idx);
    }
    if needs_value_export
        && exports.value_indices.is_empty()
        && can_synthesize
        && let Some(idx) = synthesize_and_locate_star_export(
            source,
            source_id,
            name,
            false,
            synthetic_stubs,
            &mut changed,
        )
    {
        exports.value_indices.push(idx);
    }
    changed
}

/// Synthesize the star-re-export stub for `name`/`is_type_only` (if not already
/// present) and return the index star references should attach to, preserving the
/// exact first-match semantics of the positional [`matching_synthetic_export_index`]
/// scan it replaces.
///
/// Fast path: a freshly appended stub lands at `exports.len() - 1`, and reaching this
/// branch guarantees that stub is the sole match, so the O(source_exports) `.position()`
/// scan is elided (issue #1916, follow-up to the #1914 main-path index). The branch only
/// runs when `exports.{type,value}_indices` is empty, i.e. the source carries no earlier
/// `Named(name)` export of that type-ness (otherwise `build_named_export_index` would have
/// populated the index and this branch would have been skipped, which also means an
/// already-synthesized stub from a prior fixpoint visit cannot re-enter it, so `create`
/// always appends here). `name` is likewise never `"default"` on this path: the caller
/// `apply_star_refs_to_source` returns early for `"default"` before ever calling into the
/// matching-exports synthesis.
///
/// The positional [`matching_synthetic_export_index`] fallback is retained as a defensive
/// exact-semantics preserver should either upstream invariant ever change (a `"default"`
/// name, whose exports are not keyed into the named index, or a non-appending `create`).
fn synthesize_and_locate_star_export(
    source: &mut ModuleNode,
    source_id: FileId,
    name: &str,
    is_type_only: bool,
    synthetic_stubs: &mut FxHashSet<(FileId, String, bool)>,
    changed: &mut bool,
) -> Option<usize> {
    let appended =
        create_empty_synthetic_export(source, source_id, name, is_type_only, synthetic_stubs);
    *changed |= appended;
    if appended && name != "default" {
        return Some(source.exports.len() - 1);
    }
    matching_synthetic_export_index(source, name, is_type_only)
}

fn matching_synthetic_export_index(
    source: &ModuleNode,
    name: &str,
    is_type_only: bool,
) -> Option<usize> {
    source
        .exports
        .iter()
        .position(|export| export.name.matches_str(name) && export.is_type_only == is_type_only)
}

struct AttachMatchingStarRefs<'a> {
    source: &'a mut ModuleNode,
    refs: &'a [RoutedReference],
    triggering_is_type_only: bool,
    type_resolves: bool,
    value_resolves: bool,
    exports: &'a MatchingStarExports,
    existing_references: &'a mut FxHashSet<RoutedReferenceKey>,
    source_id: FileId,
    reference_paths: &'a mut ReferencePathInterner,
}

fn attach_matching_star_refs(input: AttachMatchingStarRefs<'_>) -> bool {
    let AttachMatchingStarRefs {
        source,
        refs,
        triggering_is_type_only,
        type_resolves,
        value_resolves,
        exports,
        existing_references,
        source_id,
        reference_paths,
    } = input;

    let mut type_refs = Vec::new();
    let mut value_refs = Vec::new();
    for routed in refs {
        let (attach_type_exports, attach_value_exports) = star_reference_attach_targets(
            routed.reference.namespace,
            StarExportTargets {
                has_type: !exports.type_indices.is_empty(),
                has_value: !exports.value_indices.is_empty(),
                type_resolves,
                value_resolves,
            },
            triggering_is_type_only,
        );
        let routed = through_re_export(*routed, source_id, reference_paths);
        if attach_type_exports {
            let mut typed = routed;
            typed.reference.namespace = ExportNamespace::Type;
            type_refs.push(typed);
        }
        if attach_value_exports {
            let mut valued = routed;
            valued.reference.namespace = ExportNamespace::Value;
            value_refs.push(valued);
        }
    }

    let mut changed = false;
    if !type_refs.is_empty() {
        changed |= attach_star_refs_to_exports(
            source,
            &exports.type_indices,
            &type_refs,
            existing_references,
        );
    }
    if !value_refs.is_empty() {
        changed |= attach_star_refs_to_exports(
            source,
            &exports.value_indices,
            &value_refs,
            existing_references,
        );
    }
    changed
}

struct CreateSyntheticExports<'a> {
    source: &'a mut ModuleNode,
    name: &'a str,
    export_name: ExportName,
    refs: &'a [RoutedReference],
    type_resolves: bool,
    value_resolves: bool,
    source_id: FileId,
    triggering_is_type_only: bool,
    synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
    reference_paths: &'a mut ReferencePathInterner,
}

fn create_synthetic_exports_for_refs(input: CreateSyntheticExports<'_>) -> bool {
    let CreateSyntheticExports {
        source,
        name,
        export_name,
        refs,
        type_resolves,
        value_resolves,
        source_id,
        triggering_is_type_only,
        synthetic_stubs,
        reference_paths,
    } = input;

    let mut type_refs = Vec::new();
    let mut value_refs = Vec::new();
    for routed in refs {
        let (attach_type_exports, attach_value_exports) = star_reference_attach_targets(
            routed.reference.namespace,
            StarExportTargets {
                has_type: true,
                has_value: !triggering_is_type_only,
                type_resolves,
                value_resolves,
            },
            triggering_is_type_only,
        );
        let routed = through_re_export(*routed, source_id, reference_paths);
        if attach_type_exports {
            let mut typed = routed;
            typed.reference.namespace = ExportNamespace::Type;
            type_refs.push(typed);
        }
        if attach_value_exports {
            let mut valued = routed;
            valued.reference.namespace = ExportNamespace::Value;
            value_refs.push(valued);
        }
    }

    let mut changed = false;
    if !type_refs.is_empty() {
        changed |= create_synthetic_export(CreateSyntheticExport {
            source,
            source_id,
            name,
            export_name: export_name.clone(),
            is_type_only: true,
            references: type_refs,
            synthetic_stubs,
        });
    }
    if !value_refs.is_empty() {
        changed |= create_synthetic_export(CreateSyntheticExport {
            source,
            source_id,
            name,
            export_name,
            is_type_only: false,
            references: value_refs,
            synthetic_stubs,
        });
    }
    changed
}

fn create_empty_synthetic_export(
    source: &mut ModuleNode,
    source_id: FileId,
    name: &str,
    is_type_only: bool,
    synthetic_stubs: &mut FxHashSet<(FileId, String, bool)>,
) -> bool {
    let export_name = if name == "default" {
        ExportName::Default
    } else {
        ExportName::Named(name.to_string())
    };
    create_synthetic_export(CreateSyntheticExport {
        source,
        source_id,
        name,
        export_name,
        is_type_only,
        references: Vec::new(),
        synthetic_stubs,
    })
}

struct CreateSyntheticExport<'a> {
    source: &'a mut ModuleNode,
    source_id: FileId,
    name: &'a str,
    export_name: ExportName,
    is_type_only: bool,
    references: Vec<RoutedReference>,
    synthetic_stubs: &'a mut FxHashSet<(FileId, String, bool)>,
}

fn create_synthetic_export(input: CreateSyntheticExport<'_>) -> bool {
    let CreateSyntheticExport {
        source,
        source_id,
        name,
        export_name,
        is_type_only,
        references,
        synthetic_stubs,
    } = input;

    if !synthetic_stubs.insert((source_id, name.to_string(), is_type_only)) {
        return false;
    }

    let mut export = ExportSymbol::new(export_name, is_type_only, oxc_span::Span::new(0, 0));
    for routed in references {
        export.push_reference(routed.reference, routed.path);
    }
    source.exports.push(export);
    true
}

fn attach_star_refs_to_exports(
    source: &mut ModuleNode,
    export_indices: &[usize],
    references: &[RoutedReference],
    existing_references: &mut FxHashSet<RoutedReferenceKey>,
) -> bool {
    let mut changed = false;
    for export_idx in export_indices {
        #[cfg(test)]
        STAR_REFERENCE_SET_REBUILDS.set(STAR_REFERENCE_SET_REBUILDS.get() + 1);

        existing_references.clear();
        existing_references.extend(
            source.exports[*export_idx]
                .routed_references()
                .map(RoutedReference::key),
        );
        for routed in references {
            if existing_references.insert(routed.key()) {
                source.exports[*export_idx].push_reference(routed.reference, routed.path);
                changed = true;
            }
        }
    }
    changed
}

fn through_re_export(
    routed: RoutedReference,
    target: FileId,
    reference_paths: &mut ReferencePathInterner,
) -> RoutedReference {
    RoutedReference {
        reference: routed.reference,
        path: reference_paths.extend(routed.path, target, ModuleLoadMechanism::EsModule),
    }
}

const fn star_reference_attach_targets(
    namespace: ExportNamespace,
    targets: StarExportTargets,
    triggering_is_type_only: bool,
) -> (bool, bool) {
    if triggering_is_type_only || matches!(namespace, ExportNamespace::Type) {
        return type_attach_targets(targets);
    }
    (false, targets.value_resolves && targets.has_value)
}

const fn type_attach_targets(targets: StarExportTargets) -> (bool, bool) {
    if !targets.type_resolves {
        return (false, false);
    }
    (targets.has_type, !targets.has_type && targets.has_value)
}

/// Per-module lookup for the import bindings the extractor classified as type
/// or value usage.
///
/// The propagation fixpoint revisits a star entry once per observed change, and
/// every visit reclassifies each named symbol on every edge into the barrel.
/// Reading the `Vec<String>` fields directly made that a linear string scan per
/// symbol per visit (issue #1843 shape), so the sets are built once per run.
#[derive(Default)]
pub(in crate::graph) struct ImportBindingUsageIndex<'a> {
    by_module: FxHashMap<FileId, ModuleBindingUsage>,
    forward_only: crate::graph::narrowing::ForwardOnlyImportBindings<'a>,
}

#[derive(Default)]
struct ModuleBindingUsage {
    r#type: FxHashSet<Box<str>>,
    value: FxHashSet<Box<str>>,
}

impl<'a> ImportBindingUsageIndex<'a> {
    /// See [`ForwardOnlyImportBindings::forwarded_import`].
    ///
    /// [`ForwardOnlyImportBindings::forwarded_import`]: crate::graph::narrowing::ForwardOnlyImportBindings::forwarded_import
    pub(in crate::graph) fn forwarded_import(
        &self,
        forwarder: FileId,
        source: FileId,
        imported_name: &str,
    ) -> Option<(oxc_span::Span, ReferenceKind)> {
        self.forward_only
            .forwarded_import(forwarder, source, imported_name)
    }

    pub(in crate::graph) fn build(module_by_id: &FxHashMap<FileId, &'a ResolvedModule>) -> Self {
        let by_module = module_by_id
            .iter()
            .filter(|(_, module)| {
                !module.type_referenced_import_bindings.is_empty()
                    || !module.value_referenced_import_bindings.is_empty()
            })
            .map(|(file_id, module)| {
                let usage = ModuleBindingUsage {
                    r#type: module
                        .type_referenced_import_bindings
                        .iter()
                        .map(|binding| Box::from(binding.as_str()))
                        .collect(),
                    value: module
                        .value_referenced_import_bindings
                        .iter()
                        .map(|binding| Box::from(binding.as_str()))
                        .collect(),
                };
                (*file_id, usage)
            })
            .collect();
        Self {
            by_module,
            forward_only: crate::graph::narrowing::ForwardOnlyImportBindings::build(module_by_id),
        }
    }

    fn has_type_usage(&self, file_id: FileId, local_name: &str) -> bool {
        !local_name.is_empty()
            && self
                .by_module
                .get(&file_id)
                .is_some_and(|usage| usage.r#type.contains(local_name))
    }

    fn has_value_usage(&self, file_id: FileId, local_name: &str) -> bool {
        !local_name.is_empty()
            && self
                .by_module
                .get(&file_id)
                .is_some_and(|usage| usage.value.contains(local_name))
    }
}

/// Entry point barrel with `export *`: mark all non-default source exports as used.
struct EntryPointStarPropagation<'a> {
    modules: &'a mut [ModuleNode],
    barrel_id: FileId,
    source_idx: usize,
    source_id: FileId,
    effective_exports: &'a EffectiveExportIndex,
    triggering_is_type_only: bool,
    reference_paths: &'a mut ReferencePathInterner,
}

fn propagate_entry_point_star(input: EntryPointStarPropagation<'_>) -> bool {
    let EntryPointStarPropagation {
        modules,
        barrel_id,
        source_idx,
        source_id,
        effective_exports,
        triggering_is_type_only,
        reference_paths,
    } = input;
    let path = reference_paths.direct(source_id, ModuleLoadMechanism::EsModule);
    let mut changed = false;
    for export in &mut modules[source_idx].exports {
        if matches!(export.name, ExportName::Default) {
            continue;
        }
        let name = match &export.name {
            ExportName::Named(name) => name.as_str(),
            ExportName::Default => unreachable!(),
        };
        let resolves_type = effective_exports.resolves_through(
            barrel_id,
            name,
            source_id,
            name,
            ExportNamespace::Type,
        );
        let resolves_value = !export.is_type_only
            && !triggering_is_type_only
            && effective_exports.resolves_through(
                barrel_id,
                name,
                source_id,
                name,
                ExportNamespace::Value,
            );
        for (namespace, resolves) in [
            (ExportNamespace::Type, resolves_type),
            (ExportNamespace::Value, resolves_value),
        ] {
            if resolves
                && !export.has_reference_from(barrel_id, oxc_span::Span::new(0, 0), path, namespace)
            {
                export.push_reference(
                    SymbolReference {
                        from_file: barrel_id,
                        kind: ReferenceKind::ReExport,
                        namespace,
                        import_span: oxc_span::Span::new(0, 0),
                        decorator_metadata: None,
                    },
                    path,
                );
                changed = true;
            }
        }
    }
    changed
}

/// Reusable buffers for one run of the named re-export fixpoint.
///
/// The worklist revisits each named re-export entry once per observed change,
/// and every visit rebuilt the same short vectors. Reusing the allocations
/// keeps the visit allocation-free without changing what it computes.
#[derive(Default)]
pub(in crate::graph) struct NamedPropagationScratch {
    candidates: Vec<usize>,
    indices: Vec<usize>,
    type_refs: Vec<RoutedReference>,
    value_refs: Vec<RoutedReference>,
    /// The modules, other than the source of the entry, whose export slots
    /// received references in this visit. The scheduler must visit their
    /// re-export entries again.
    credited_forwarders: Vec<FileId>,
}

impl NamedPropagationScratch {
    pub(in crate::graph) fn drain_credited_forwarders(
        &mut self,
    ) -> impl Iterator<Item = FileId> + '_ {
        self.credited_forwarders.drain(..)
    }
}

/// Buffers reused by one export-slot lookup.
struct SlotBuffers<'a> {
    candidates: &'a mut Vec<usize>,
    indices: &'a mut Vec<usize>,
}

fn collect_namespace_export_indices(
    module: &ModuleNode,
    effective_exports: &EffectiveExportIndex,
    file_id: FileId,
    name: &str,
    namespace: ExportNamespace,
    buffers: SlotBuffers<'_>,
) {
    let SlotBuffers {
        candidates,
        indices,
    } = buffers;
    candidates.clear();
    candidates.extend(
        module
            .exports
            .iter()
            .enumerate()
            .filter_map(|(index, export)| export.name.matches_str(name).then_some(index)),
    );
    indices.clear();
    effective_exports.extend_declaration_slots(
        DeclarationSlotQuery {
            exports: &module.exports,
            candidates,
            file_id,
            name,
            namespace,
        },
        indices,
    );
}

fn collect_namespace_references(
    module: &ModuleNode,
    name: &str,
    namespace: ExportNamespace,
    references: &mut Vec<RoutedReference>,
) {
    references.clear();
    references.extend(
        module
            .exports
            .iter()
            .filter(|export| export.name.matches_str(name))
            .flat_map(ExportSymbol::routed_references)
            .filter(|routed| routed.reference.namespace == namespace),
    );
}

/// Memoized declaration routes for the propagation fixpoint.
///
/// `effective_declaration_route` runs a BFS over re-export topology, and the
/// worklist re-processes each named re-export entry once per observed change.
/// Neither module re-export edges nor the effective export index change during
/// propagation, so a route is computed and interned at most once per
/// module/name/namespace. Interning is content-addressed, so reusing the
/// interned route yields the same ids a repeated call would.
#[derive(Default)]
pub(in crate::graph) struct EffectiveDeclarationRouteCache {
    routes: FxHashMap<(FileId, ExportNamespace), FxHashMap<Box<str>, Option<CachedRoute>>>,
}

struct CachedRoute {
    binding: EffectiveExportBinding,
    routes: InternedEffectiveDeclarationRoutes,
}

struct EffectiveOriginPropagation<'a> {
    modules: &'a mut [ModuleNode],
    effective_exports: &'a EffectiveExportIndex,
    source_id: FileId,
    imported_name: &'a str,
    namespace: ExportNamespace,
    references: &'a [RoutedReference],
    existing_refs: &'a mut FxHashSet<RoutedReferenceKey>,
    declaration_routes: &'a mut EffectiveDeclarationRouteCache,
    credited_forwarders: &'a mut Vec<FileId>,
    reference_paths: &'a mut ReferencePathInterner,
}

fn cached_declaration_route<'c>(
    cache: &'c mut EffectiveDeclarationRouteCache,
    modules: &[ModuleNode],
    effective_exports: &EffectiveExportIndex,
    key: (FileId, &str, ExportNamespace),
    reference_paths: &mut ReferencePathInterner,
) -> Option<&'c CachedRoute> {
    let (file_id, name, namespace) = key;
    let by_name = cache.routes.entry((file_id, namespace)).or_default();
    if !by_name.contains_key(name) {
        let route = super::super::effective_re_exports::effective_declaration_route(
            modules,
            effective_exports,
            file_id,
            name,
            namespace,
        )
        .map(|route| CachedRoute {
            binding: route.binding,
            routes: route.intern(reference_paths),
        });
        by_name.insert(Box::from(name), route);
    }
    by_name.get(name).and_then(Option::as_ref)
}

/// Route the references of a name that `source_id` only forwards through
/// `export *`. They go to the origin declaration when star hops alone reach
/// it, and to each named re-export that the star hops reach first.
///
/// A named re-export behind a star barrel must receive the references
/// itself. Otherwise it is reported as unused although the import resolves
/// through it (issue #6691).
fn propagate_to_effective_origin(input: EffectiveOriginPropagation<'_>) -> bool {
    let EffectiveOriginPropagation {
        modules,
        effective_exports,
        source_id,
        imported_name,
        namespace,
        references,
        existing_refs,
        declaration_routes,
        credited_forwarders,
        reference_paths,
    } = input;
    let Some(cached) = cached_declaration_route(
        declaration_routes,
        modules,
        effective_exports,
        (source_id, imported_name, namespace),
        reference_paths,
    ) else {
        return false;
    };
    let mut changed = false;
    let mut indices = Vec::new();
    for forwarder in &cached.routes.forwarders {
        let Some(module) = modules.get_mut(forwarder.file.0 as usize) else {
            continue;
        };
        collect_namespace_export_indices(
            module,
            effective_exports,
            forwarder.file,
            &forwarder.name,
            namespace,
            SlotBuffers {
                candidates: &mut Vec::new(),
                indices: &mut indices,
            },
        );
        let mut credited = false;
        for &slot in &indices {
            credited |= attach_routed_references(
                &mut module.exports[slot],
                references,
                forwarder.route,
                existing_refs,
                reference_paths,
            );
        }
        if credited {
            credited_forwarders.push(forwarder.file);
            changed = true;
        }
    }

    let (Some(route), Some(origin_slot)) = (cached.routes.origin, cached.binding.origin_slot())
    else {
        return changed;
    };
    let origin_file = cached.binding.origin_file();
    let mut origin_slots: Vec<usize> = if namespace == ExportNamespace::Type {
        effective_exports
            .declaration_group_slots(cached.binding)
            .to_vec()
    } else {
        Vec::new()
    };
    if origin_slots.is_empty() {
        origin_slots.push(origin_slot);
    }
    let Some(origin) = modules.get_mut(origin_file.0 as usize) else {
        return changed;
    };
    for origin_slot in origin_slots {
        changed |= attach_routed_references(
            &mut origin.exports[origin_slot],
            references,
            route,
            existing_refs,
            reference_paths,
        );
    }
    changed
}

/// Attach `references` to `export`, each with its path extended along `route`.
fn attach_routed_references(
    export: &mut ExportSymbol,
    references: &[RoutedReference],
    route: InternedEffectiveDeclarationRoute,
    existing_refs: &mut FxHashSet<RoutedReferenceKey>,
    reference_paths: &mut ReferencePathInterner,
) -> bool {
    existing_refs.clear();
    existing_refs.extend(export.routed_references().map(RoutedReference::key));
    let mut changed = false;
    for reference in references {
        let routed = RoutedReference {
            reference: reference.reference,
            path: route.extend_path(reference.path, reference_paths),
        };
        if existing_refs.insert(routed.key()) {
            export.push_reference(routed.reference, routed.path);
            changed = true;
        }
    }
    changed
}

fn same_effective_binding(
    effective_exports: &EffectiveExportIndex,
    barrel: (FileId, &str),
    source: (FileId, &str),
    namespace: ExportNamespace,
) -> bool {
    matches!(
        (
            effective_exports.resolve(barrel.0, barrel.1, namespace),
            effective_exports.resolve(source.0, source.1, namespace),
        ),
        (
            EffectiveExportResolution::Unique(barrel_binding),
            EffectiveExportResolution::Unique(source_binding),
        ) if barrel_binding == source_binding
    )
}

/// Handle named re-exports (`export { foo } from './source'`) — propagate barrel references
/// to the source module's matching export.
///
/// Returns `true` if any new references were added.
pub(in crate::graph) struct NamedReExportPropagation<'a> {
    pub(in crate::graph) modules: &'a mut [ModuleNode],
    pub(in crate::graph) effective_exports: &'a EffectiveExportIndex,
    pub(in crate::graph) barrel_id: FileId,
    pub(in crate::graph) barrel_idx: usize,
    pub(in crate::graph) source_id: FileId,
    pub(in crate::graph) source_idx: usize,
    pub(in crate::graph) imported_name: &'a str,
    pub(in crate::graph) exported_name: &'a str,
    pub(in crate::graph) is_type_only: bool,
    /// The import that this re-export forwards, when the barrel spells the
    /// re-export as `import { x } from './source'; export { x };` and reads
    /// `x` nowhere else.
    pub(in crate::graph) forwarded_import: Option<ForwardedImport>,
    pub(in crate::graph) existing_refs: &'a mut FxHashSet<RoutedReferenceKey>,
    pub(in crate::graph) declaration_routes: &'a mut EffectiveDeclarationRouteCache,
    pub(in crate::graph) scratch: &'a mut NamedPropagationScratch,
    pub(in crate::graph) reference_paths: &'a mut ReferencePathInterner,
}

/// Fill the per-namespace reference buffers the source module will receive:
/// the references of the barrel export, and the forwarded import of a used
/// forward.
fn collect_barrel_namespace_references(
    barrel: &ModuleNode,
    exported_name: &str,
    resolves: (bool, bool),
    forwarded_import: Option<ForwardedImport>,
    buffers: (&mut Vec<RoutedReference>, &mut Vec<RoutedReference>),
) {
    let ((type_resolves, value_resolves), (type_refs, value_refs)) = (resolves, buffers);
    type_refs.clear();
    value_refs.clear();
    if type_resolves {
        collect_namespace_references(barrel, exported_name, ExportNamespace::Type, type_refs);
    }
    if value_resolves {
        collect_namespace_references(barrel, exported_name, ExportNamespace::Value, value_refs);
    }
    add_forwarded_import_reference(barrel.file_id, forwarded_import, type_refs, value_refs);
}

/// The import that a forwarding barrel passes on with a local `export { x }`.
#[derive(Clone, Copy)]
pub(in crate::graph) struct ForwardedImport {
    pub(in crate::graph) import_span: oxc_span::Span,
    pub(in crate::graph) kind: ReferenceKind,
    /// The direct path from the barrel to the source. The hop that the
    /// propagation adds for the source is already on it, so the reference
    /// keeps the path of a plain import.
    pub(in crate::graph) path: Option<crate::graph::types::ReferencePathId>,
}

/// Add the import of a forwarding barrel to the references that its
/// re-export passes to the source.
///
/// A used forward is a consumer of the source too: the forwarding file must
/// change when the source export changes. An unused forward adds nothing, so
/// the source export stays unused with it (issue #6694).
fn add_forwarded_import_reference(
    barrel_id: FileId,
    forwarded_import: Option<ForwardedImport>,
    type_refs: &mut Vec<RoutedReference>,
    value_refs: &mut Vec<RoutedReference>,
) {
    let Some(forwarded) = forwarded_import else {
        return;
    };
    for (namespace, refs) in [
        (ExportNamespace::Type, type_refs),
        (ExportNamespace::Value, value_refs),
    ] {
        if !refs.is_empty() {
            refs.push(RoutedReference {
                reference: SymbolReference {
                    from_file: barrel_id,
                    kind: forwarded.kind,
                    namespace,
                    import_span: forwarded.import_span,
                    decorator_metadata: None,
                },
                path: forwarded.path,
            });
        }
    }
}

/// Whether the barrel export credits its source without a consumer.
///
/// A JSDoc visibility tag such as `@public` on the barrel export marks it as
/// public API, so it credits its source like an entry-point export does.
fn credits_like_an_entry_point(barrel: &ModuleNode, exported_name: &str) -> bool {
    barrel.is_entry_point() || barrel.export_is_public(exported_name)
}

pub(in crate::graph) fn propagate_named_re_export(input: NamedReExportPropagation<'_>) -> bool {
    let NamedReExportPropagation {
        modules,
        effective_exports,
        barrel_id,
        barrel_idx,
        source_id,
        source_idx,
        imported_name,
        exported_name,
        is_type_only,
        forwarded_import,
        existing_refs,
        declaration_routes,
        scratch,
        reference_paths,
    } = input;

    let type_resolves = same_effective_binding(
        effective_exports,
        (barrel_id, exported_name),
        (source_id, imported_name),
        ExportNamespace::Type,
    );
    let value_resolves = !is_type_only
        && same_effective_binding(
            effective_exports,
            (barrel_id, exported_name),
            (source_id, imported_name),
            ExportNamespace::Value,
        );
    if !type_resolves && !value_resolves {
        return false;
    }

    let NamedPropagationScratch {
        candidates,
        indices,
        type_refs,
        value_refs,
        credited_forwarders,
    } = scratch;
    collect_barrel_namespace_references(
        &modules[barrel_idx],
        exported_name,
        (type_resolves, value_resolves),
        forwarded_import,
        (type_refs, value_refs),
    );

    let is_entry_point = credits_like_an_entry_point(&modules[barrel_idx], exported_name);
    let mut changed = false;
    for (namespace, resolves, refs) in [
        (ExportNamespace::Type, type_resolves, type_refs.as_slice()),
        (
            ExportNamespace::Value,
            value_resolves,
            value_refs.as_slice(),
        ),
    ] {
        if !resolves {
            continue;
        }
        if refs.is_empty() {
            if is_entry_point {
                changed |= propagate_entry_point_named_namespace(EntryPointNamedPropagation {
                    modules,
                    effective_exports,
                    barrel_id,
                    source_id,
                    source_idx,
                    imported_name,
                    namespace,
                    existing_refs,
                    declaration_routes,
                    buffers: SlotBuffers {
                        candidates,
                        indices,
                    },
                    credited_forwarders,
                    reference_paths,
                });
            }
            continue;
        }
        changed |= attach_named_refs_for_namespace(NamedNamespacePropagation {
            modules,
            effective_exports,
            source_id,
            source_idx,
            imported_name,
            namespace,
            refs,
            existing_refs,
            declaration_routes,
            buffers: SlotBuffers {
                candidates,
                indices,
            },
            credited_forwarders,
            reference_paths,
        });
    }
    changed
}

struct NamedNamespacePropagation<'a> {
    modules: &'a mut [ModuleNode],
    effective_exports: &'a EffectiveExportIndex,
    source_id: FileId,
    source_idx: usize,
    imported_name: &'a str,
    namespace: ExportNamespace,
    refs: &'a [RoutedReference],
    existing_refs: &'a mut FxHashSet<RoutedReferenceKey>,
    declaration_routes: &'a mut EffectiveDeclarationRouteCache,
    buffers: SlotBuffers<'a>,
    credited_forwarders: &'a mut Vec<FileId>,
    reference_paths: &'a mut ReferencePathInterner,
}

/// Attach one namespace's barrel references to the source module's matching
/// declaration slots, or route them to the effective origin when the source
/// only forwards the name.
fn attach_named_refs_for_namespace(input: NamedNamespacePropagation<'_>) -> bool {
    let NamedNamespacePropagation {
        modules,
        effective_exports,
        source_id,
        source_idx,
        imported_name,
        namespace,
        refs,
        existing_refs,
        declaration_routes,
        buffers,
        credited_forwarders,
        reference_paths,
    } = input;
    let SlotBuffers {
        candidates,
        indices,
    } = buffers;
    collect_namespace_export_indices(
        &modules[source_idx],
        effective_exports,
        source_id,
        imported_name,
        namespace,
        SlotBuffers {
            candidates,
            indices: &mut *indices,
        },
    );
    if indices.is_empty() && !refs.is_empty() {
        return propagate_to_effective_origin(EffectiveOriginPropagation {
            modules,
            effective_exports,
            source_id,
            imported_name,
            namespace,
            references: refs,
            existing_refs,
            declaration_routes,
            credited_forwarders,
            reference_paths,
        });
    }
    let mut changed = false;
    for &export_idx in &*indices {
        let source = &mut modules[source_idx];
        existing_refs.clear();
        existing_refs.extend(
            source.exports[export_idx]
                .routed_references()
                .map(RoutedReference::key),
        );
        for ref_item in refs {
            let routed = through_re_export(*ref_item, source.file_id, reference_paths);
            if existing_refs.insert(routed.key()) {
                source.exports[export_idx].push_reference(routed.reference, routed.path);
                changed = true;
            }
        }
    }
    changed
}

/// Entry-point barrel with a named re-export and no in-graph consumers in one
/// namespace: synthesize a `ReExport` reference on the source module's
/// declaration slot, or route it to the effective origin when the source
/// forwards the name through `export *`.
struct EntryPointNamedPropagation<'a> {
    modules: &'a mut [ModuleNode],
    effective_exports: &'a EffectiveExportIndex,
    barrel_id: FileId,
    source_id: FileId,
    source_idx: usize,
    imported_name: &'a str,
    namespace: ExportNamespace,
    existing_refs: &'a mut FxHashSet<RoutedReferenceKey>,
    declaration_routes: &'a mut EffectiveDeclarationRouteCache,
    buffers: SlotBuffers<'a>,
    credited_forwarders: &'a mut Vec<FileId>,
    reference_paths: &'a mut ReferencePathInterner,
}

fn propagate_entry_point_named_namespace(input: EntryPointNamedPropagation<'_>) -> bool {
    let EntryPointNamedPropagation {
        modules,
        effective_exports,
        barrel_id,
        source_id,
        source_idx,
        imported_name,
        namespace,
        existing_refs,
        declaration_routes,
        buffers,
        credited_forwarders,
        reference_paths,
    } = input;
    let SlotBuffers {
        candidates,
        indices,
    } = buffers;
    collect_namespace_export_indices(
        &modules[source_idx],
        effective_exports,
        source_id,
        imported_name,
        namespace,
        SlotBuffers {
            candidates,
            indices: &mut *indices,
        },
    );
    if indices.is_empty() {
        let synthetic_ref = [RoutedReference {
            reference: SymbolReference {
                from_file: barrel_id,
                kind: ReferenceKind::ReExport,
                namespace,
                import_span: oxc_span::Span::new(0, 0),
                decorator_metadata: None,
            },
            path: None,
        }];
        return propagate_to_effective_origin(EffectiveOriginPropagation {
            modules,
            effective_exports,
            source_id,
            imported_name,
            namespace,
            references: &synthetic_ref,
            existing_refs,
            declaration_routes,
            credited_forwarders,
            reference_paths,
        });
    }
    let synthetic_path = reference_paths.direct(source_id, ModuleLoadMechanism::EsModule);
    let source = &mut modules[source_idx];
    let mut changed = false;
    for &export_idx in &*indices {
        if !source.exports[export_idx].has_reference_from(
            barrel_id,
            oxc_span::Span::new(0, 0),
            synthetic_path,
            namespace,
        ) {
            source.exports[export_idx].push_reference(
                SymbolReference {
                    from_file: barrel_id,
                    kind: ReferenceKind::ReExport,
                    namespace,
                    import_span: oxc_span::Span::new(0, 0),
                    decorator_metadata: None,
                },
                synthetic_path,
            );
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod star_index_tests {
    use super::*;
    use std::path::PathBuf;

    fn named(name: &str) -> ExportSymbol {
        export_symbol(ExportName::Named(name.to_string()))
    }

    fn export_symbol(name: ExportName) -> ExportSymbol {
        ExportSymbol::new(name, false, oxc_span::Span::new(0, 0))
    }

    fn module_with(exports: Vec<ExportSymbol>) -> ModuleNode {
        ModuleNode {
            file_id: FileId(0),
            path: PathBuf::from("/project/source.ts"),
            edge_start: 0,
            edge_end: 0,
            exports,
            re_exports: Vec::new(),
            flags: 0,
        }
    }

    /// The prebuilt name -> indices map must reproduce, byte-for-byte, the indices
    /// the removed per-name `source.exports` scan produced: exact
    /// `ExportName::Named` matching, ascending index order, `Default` excluded.
    /// This pins the behavior-preserving contract for a wide-barrel source module.
    #[test]
    fn named_export_index_matches_reference_scan() {
        // A wide barrel source: many named exports, a duplicate name, and a
        // Default export interleaved to prove index alignment survives it.
        let module = module_with(vec![
            named("a"),
            named("b"),
            export_symbol(ExportName::Default),
            named("c"),
            named("b"), // duplicate name at a later index
            named("d"),
        ]);

        let index = build_named_export_index(&module);

        // Reference computation mirrors the old inline scan for each candidate name.
        let reference = |name: &str| -> Vec<usize> {
            let export_name = ExportName::Named(name.to_string());
            module
                .exports
                .iter()
                .enumerate()
                .filter_map(|(idx, export)| (export.name == export_name).then_some(idx))
                .collect()
        };

        for name in ["a", "b", "c", "d"] {
            let looked_up = index.get(name).cloned().unwrap_or_default();
            assert_eq!(looked_up, reference(name), "index mismatch for `{name}`");
        }

        // A repeated name keeps both indices in ascending order (the `Default`
        // export at index 2 is skipped, so the second `b` lands at index 4).
        assert_eq!(index.get("b").map(Vec::as_slice), Some(&[1usize, 4][..]));

        // Default is never keyed as a named export, and an absent name is empty.
        assert!(!index.contains_key("default"));
        assert!(!index.contains_key("missing"));
    }
}
