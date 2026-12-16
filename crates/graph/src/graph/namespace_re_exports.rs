//! Phase 2c: namespace re-export propagation.
//!
//! Handles the `export * as Foo from './bar'` pattern. The barrel records a
//! `ReExportEdge { source_file: ./bar, imported_name: "*", exported_name: "Foo" }`
//! plus a synthesised stub `ExportSymbol` named `"Foo"` (see `build_module_node`).
//! A downstream consumer that does `import { Foo } from './barrel'` and
//! accesses `Foo.member` records the access in its own `member_accesses` as
//! `{ object: "Foo", member: "member" }`, but neither the barrel's stub nor
//! `./bar`'s real exports get a reference because:
//!
//! 1. `attach_symbol_reference` (Phase 2) only narrows namespace member
//!    accesses for `ImportedName::Namespace` imports, not for `ImportedName::Named`.
//! 2. `propagate_named_re_export` (Phase 4) looks for a source export matching
//!    the edge's `imported_name`, which here is the literal `"*"` and never
//!    matches a real export name.
//!
//! This pass walks every namespace re-export edge, enumerates the consumer
//! files that import the re-exported name (directly or through outer named
//! re-export barrels), collects each consumer's member accesses on its local
//! binding, and credits accessed members on the namespace target file via the
//! same `mark_member_exports_referenced` plus `create_synthetic_exports_for_star_re_exports`
//! pair that `narrow_namespace_references` uses for direct namespace imports.
//! Whole-object uses (`Object.values(Foo)`, spread, destructure-with-rest)
//! credit every target export. Barrels that expose the namespace through an
//! entry point also credit every target export, mirroring the entry-point
//! semantics of `propagate_entry_point_star`, as does every member of the
//! exposed namespace closure (`ModuleGraph::collect_exposed_namespace_targets`,
//! issues #2357, #2372, #2373): a barrel whose whole namespace object reaches
//! consumers the graph cannot enumerate, through an ambient-module star, a
//! dynamic-import pattern, a whole-object namespace use, or an `export * as`
//! chain on the entry-point surface.
//!
//! Runs after Phase 2b (cross-package alias propagation) and before Phase 3
//! (reachability) so credits attached here participate in reachability and
//! Phase 4 chain propagation downstream. See issue #324.

use rustc_hash::{FxHashMap, FxHashSet};

use super::build::re_exports_class_map;
use super::namespace_indexes::{
    NamespacePropagationIndexes, NamespaceReferenceRoutes, ReachableNamespaceExports,
};
use super::narrowing::{
    NamespaceMarkContext, ReferenceDedup, ReferenceSite,
    create_synthetic_exports_for_star_re_exports_at_site, mark_all_exports_referenced_at_site,
    mark_member_exports_referenced_at_site,
};
use super::re_exports::ExposedNamespaceTargets;
use super::types::{ReferenceKind, ReferencePathId, ReferencePathInterner};
use super::{EffectiveExportResolution, ExportNamespace, ModuleGraph};
use fallow_types::discover::FileId;
use fallow_types::extract::{
    ExportName, ModuleLoadMechanism, NamespaceMemberUseFact, SemanticFact,
};

use super::namespace_indexes::ConsumerImport;
use crate::resolve::ResolvedModule;

use super::namespace_escapes::{NamespaceEscape, NamespaceEscapeReason};

/// Either credit a specific member on the target, or credit every export
/// (whole-object use, or entry-point exposure where the external accesses
/// are unknown).
enum CreditKind {
    Member(String),
    AllExports,
    /// Record a namespace escape for a binding that gets the full credit of
    /// the target. Credits nothing by itself: the full credit follows as
    /// `AllExports` entries.
    Escape {
        local_name: String,
        read_members: Vec<String>,
    },
}

struct PendingCredit {
    /// Index into `ModuleGraph::modules` of the namespace target file.
    target_module_idx: usize,
    namespace: ExportNamespace,
    /// What to credit on the target.
    kind: CreditKind,
    /// File whose code produced the access (used as `from_file` on the
    /// resulting `SymbolReference`).
    consumer_file_id: FileId,
    /// Span of the consumer's import that brought the re-exported binding
    /// into scope; used as `import_span` on the resulting reference.
    import_span: oxc_span::Span,
    /// Exact consumer-to-target path, including every named/star barrel.
    path: Option<ReferencePathId>,
}

/// Phase 2c: credit `export * as Foo from './bar'` member accesses onto `./bar`.
///
/// `exposed_namespace_targets` is the exposed namespace closure
/// (`ModuleGraph::collect_exposed_namespace_targets`), computed once per build
/// and shared with Phase 4.
pub(super) fn propagate_namespace_re_exports(
    graph: &mut ModuleGraph,
    indexes: &NamespacePropagationIndexes<'_>,
    exposed_namespace_targets: &ExposedNamespaceTargets,
    reference_paths: &mut ReferencePathInterner,
) {
    let modules = &graph.modules;
    let ns_edges: Vec<(FileId, FileId, String, bool)> = modules
        .iter()
        .flat_map(|m| {
            let barrel_file = m.file_id;
            m.re_exports.iter().filter_map(move |re| {
                if (re.imported_name == "*" && re.exported_name != "*")
                    || forwards_class_map(modules, re)
                {
                    Some((
                        barrel_file,
                        re.source_file,
                        re.exported_name.clone(),
                        re.is_type_only,
                    ))
                } else {
                    None
                }
            })
        })
        .collect();

    if ns_edges.is_empty() {
        return;
    }

    let mut pending: Vec<PendingCredit> = Vec::new();
    let credits_unseen_consumers = !exposed_namespace_targets.is_empty()
        || graph
            .modules
            .iter()
            .any(super::types::ModuleNode::is_entry_point);

    for (barrel_file_id, source_file_id, exported_name, is_type_only) in &ns_edges {
        let Some(target_module_idx) = module_index_for_file(graph, *source_file_id) else {
            continue;
        };

        let namespaces: &[ExportNamespace] = if *is_type_only {
            &[ExportNamespace::Type]
        } else {
            &[ExportNamespace::Type, ExportNamespace::Value]
        };
        for &namespace in namespaces {
            if !credits_unseen_consumers && !indexes.has_consumers_in(namespace) {
                continue;
            }
            let reachable = indexes.enumerate_reachable_barrels(
                graph,
                *barrel_file_id,
                exported_name,
                namespace,
            );
            let routes = reachable.intern_routes(
                *source_file_id,
                ModuleLoadMechanism::EsModule,
                reference_paths,
            );

            for export in reachable.iter().filter(|export| {
                exposes_namespace_object(
                    graph,
                    exposed_namespace_targets,
                    export.file_id,
                    &export.exported_name,
                )
            }) {
                let path = routes.entry_path(export, reference_paths);
                pending.push(PendingCredit {
                    target_module_idx,
                    namespace,
                    kind: CreditKind::AllExports,
                    consumer_file_id: export.file_id,
                    import_span: oxc_span::Span::default(),
                    path,
                });
            }

            let context = ConsumerCreditContext {
                graph,
                indexes,
                seed_barrel_file: *barrel_file_id,
                target_module_idx,
                namespace,
            };
            collect_consumer_credits(&context, &reachable, &routes, &mut pending, reference_paths);
        }
    }

    apply_pending_credits(graph, &pending);
}

/// Whether a barrel hands the namespace re-export it exports under
/// `exported_name` to consumers the graph cannot enumerate: an entry point
/// that `includeEntryExports` does not cover, a barrel export with a
/// visibility tag such as `@public`, or a member of the exposed namespace
/// closure (issues #2357, #2372, #2373) whose whole namespace object some
/// consumer observes. Both credit every
/// export of the namespace target, `default` included, because the namespace
/// object exposes it.
///
/// The name matters for a closure member reached through a plain `export *`:
/// that star never forwarded the member's `default`, so an
/// `export * as default` on it reaches nobody.
fn exposes_namespace_object(
    graph: &ModuleGraph,
    exposed_namespace_targets: &ExposedNamespaceTargets,
    file_id: FileId,
    exported_name: &str,
) -> bool {
    exposed_namespace_targets.exposes_name(file_id, exported_name)
        || graph.modules.get(file_id.0 as usize).is_some_and(|module| {
            module.exposes_entry_surface() || module.export_is_public(exported_name)
        })
}

/// Credit every export of the namespace object of `module_idx`, and the
/// exports that its `export *` and `export * as` lines expose.
///
/// The code that receives the object can read any of those names, also
/// through a nested namespace (`value.Inner.member`). A plain `export *`
/// never forwards `default`, so a module behind one exposes only its named
/// exports, and its own `export * as default` exposes nothing. This is the
/// exposure rule of the exposed namespace closure.
fn credit_namespace_object(
    graph: &ModuleGraph,
    module_idx: usize,
    credit: &mut impl FnMut(usize, CreditKind),
) {
    let mut visits = NamespaceObjectVisits::default();
    let mut stack = vec![(module_idx, true)];
    while let Some((idx, whole_object)) = stack.pop() {
        if !visits.first_visit(idx, whole_object) {
            continue;
        }
        let Some(module) = graph.modules.get(idx) else {
            continue;
        };
        if whole_object {
            credit(idx, CreditKind::AllExports);
        } else {
            credit_named_exports(module, idx, credit);
        }
        stack.extend(
            exposed_star_sources(graph, module, whole_object).filter_map(|(source, next_whole)| {
                module_index_for_file(graph, source).map(|source| (source, next_whole))
            }),
        );
    }
}

/// Record `value` as a namespace escape of the namespace object at
/// `module_idx`, then credit that whole namespace object.
fn credit_escaped_object(
    graph: &ModuleGraph,
    module_idx: usize,
    value: String,
    credit: &mut impl FnMut(usize, CreditKind),
) {
    credit(
        module_idx,
        CreditKind::Escape {
            local_name: value,
            read_members: Vec::new(),
        },
    );
    credit_namespace_object(graph, module_idx, credit);
}

/// The modules that the namespace object walk has visited, as a whole
/// namespace object or as the named exports behind a plain `export *`.
#[derive(Default)]
struct NamespaceObjectVisits {
    whole: FxHashSet<usize>,
    named_only: FxHashSet<usize>,
}

impl NamespaceObjectVisits {
    /// Whether the walk must visit `idx` with this exposure. A whole visit
    /// covers a later named-only visit.
    fn first_visit(&mut self, idx: usize, whole_object: bool) -> bool {
        if whole_object {
            self.whole.insert(idx)
        } else {
            !self.whole.contains(&idx) && self.named_only.insert(idx)
        }
    }
}

fn credit_named_exports(
    module: &super::types::ModuleNode,
    idx: usize,
    credit: &mut impl FnMut(usize, CreditKind),
) {
    for export in &module.exports {
        if let ExportName::Named(name) = &export.name {
            credit(idx, CreditKind::Member(name.clone()));
        }
    }
}

/// The modules whose exports `module` exposes, with whether each one is
/// exposed as a whole namespace object. A plain `export *` exposes only named
/// exports. An `export * as` line exposes the whole object of its source, and
/// so does a named re-export that forwards such a namespace from another
/// module (`export { deep } from './m'`, where `./m` has
/// `export * as deep from './target'`). A name `default` reaches nobody when
/// `module` itself is only behind a plain `export *`.
fn exposed_star_sources<'a>(
    graph: &'a ModuleGraph,
    module: &'a super::types::ModuleNode,
    whole_object: bool,
) -> impl Iterator<Item = (FileId, bool)> + 'a {
    module.re_exports.iter().filter_map(move |re| {
        if re.exported_name == "*" {
            return (re.imported_name == "*").then_some((re.source_file, false));
        }
        if !whole_object && re.exported_name == "default" {
            return None;
        }
        if re.imported_name == "*" {
            return Some((re.source_file, true));
        }
        forwarded_namespace_source(graph, module.file_id, &re.exported_name)
            .map(|source| (source, true))
    })
}

/// The target module of the namespace object that `file_id` exports as
/// `exported_name`, when that export resolves to an `export * as` line.
fn forwarded_namespace_source(
    graph: &ModuleGraph,
    file_id: FileId,
    exported_name: &str,
) -> Option<FileId> {
    [ExportNamespace::Value, ExportNamespace::Type]
        .into_iter()
        .find_map(
            |namespace| match graph.resolve_export(file_id, exported_name, namespace) {
                EffectiveExportResolution::Unique(binding) => binding.namespace_source(),
                _ => None,
            },
        )
}

/// Whether `re` forwards the default of a CSS Module. That default is the
/// class map object, so its consumers read classes as namespace members.
fn forwards_class_map(
    modules: &[super::types::ModuleNode],
    re: &super::types::ReExportEdge,
) -> bool {
    modules
        .get(re.source_file.0 as usize)
        .is_some_and(|source| re_exports_class_map(&re.imported_name, &source.path))
}

/// Map a `FileId` to its index in `graph.modules`. Returns `None` if the id
/// is out of range (defensive: should not happen for FileIds emitted by the
/// build pipeline).
fn module_index_for_file(graph: &ModuleGraph, file_id: FileId) -> Option<usize> {
    let idx = file_id.0 as usize;
    (idx < graph.modules.len()).then_some(idx)
}

/// For every consumer in `module_by_id` that imports a name reachable from
/// the seed namespace re-export, collect a `PendingCredit` per
/// `<local>.<member>` access and per whole-object use.
struct ConsumerCreditContext<'indexes, 'modules> {
    graph: &'indexes ModuleGraph,
    indexes: &'indexes NamespacePropagationIndexes<'modules>,
    seed_barrel_file: FileId,
    target_module_idx: usize,
    namespace: ExportNamespace,
}

fn collect_consumer_credits(
    context: &ConsumerCreditContext<'_, '_>,
    reachable: &ReachableNamespaceExports,
    routes: &NamespaceReferenceRoutes,
    pending: &mut Vec<PendingCredit>,
    reference_paths: &mut ReferencePathInterner,
) {
    for export in reachable.iter() {
        let named = context
            .indexes
            .consumers_for(export.file_id, &export.exported_name);
        for indexed in named
            .iter()
            .filter(|indexed| takes_part(context, export.file_id, indexed))
        {
            let path = routes.consumer_path(export, indexed, reference_paths);
            let mut credit = credit_sink(context, indexed, path, pending);
            credit_named_consumer(context, indexed, &mut credit);
        }

        // `import * as Root from './barrel'` reads the namespace re-export as
        // `Root.<exported name>.<member>`.
        let namespace_importers = context.indexes.namespace_consumers_for(export.file_id);
        for indexed in namespace_importers
            .iter()
            .filter(|indexed| takes_part(context, export.file_id, indexed))
        {
            let path = routes.consumer_path(export, indexed, reference_paths);
            let mut credit = credit_sink(context, indexed, path, pending);
            for chain in chain_uses(indexed.consumer, indexed.import.info.local_name.as_str()) {
                let (head, rest) = chain.path.split_once('.').unwrap_or((chain.path, ""));
                if head == export.exported_name {
                    let binding = format!(
                        "{}.{}",
                        indexed.import.info.local_name, export.exported_name
                    );
                    credit_chain(context, &binding, rest, chain.whole, &mut credit);
                }
            }
        }
    }
}

/// A sink that records each credit of one consumer import as a
/// `PendingCredit`.
fn credit_sink<'a>(
    context: &'a ConsumerCreditContext<'_, '_>,
    indexed: &'a ConsumerImport<'_>,
    path: Option<ReferencePathId>,
    pending: &'a mut Vec<PendingCredit>,
) -> impl FnMut(usize, CreditKind) + 'a {
    move |target_module_idx, kind| {
        pending.push(PendingCredit {
            target_module_idx,
            namespace: context.namespace,
            kind,
            consumer_file_id: indexed.consumer.file_id,
            import_span: indexed.import.info.span,
            path,
        });
    }
}

/// Credit the reads of a binding that imports the namespace re-export by
/// name: each member access, each static chain, or every export when the
/// code uses the binding as a whole object.
fn credit_named_consumer(
    context: &ConsumerCreditContext<'_, '_>,
    indexed: &ConsumerImport<'_>,
    credit: &mut impl FnMut(usize, CreditKind),
) {
    let consumer = indexed.consumer;
    let local = indexed.import.info.local_name.as_str();
    if consumer.whole_object_uses.iter().any(|name| name == local) {
        let read_members = consumer
            .member_accesses
            .iter()
            .filter(|access| access.object == local)
            .map(|access| access.member.clone())
            .collect();
        credit(
            context.target_module_idx,
            CreditKind::Escape {
                local_name: local.to_string(),
                read_members,
            },
        );
        credit_namespace_object(context.graph, context.target_module_idx, credit);
        return;
    }
    for access in consumer
        .member_accesses
        .iter()
        .filter(|access| access.object == local)
    {
        credit(
            context.target_module_idx,
            CreditKind::Member(access.member.clone()),
        );
    }
    for chain in chain_uses(consumer, local) {
        credit_chain(context, local, chain.path, chain.whole, credit);
    }
}

/// Whether the import of `indexed` from the barrel `imported_from` can read
/// the namespace re-export of the seed barrel in the namespace of `context`.
///
/// The seed barrel does not read its own `export * as` line through an import
/// of itself. It does read it through an import of another barrel that
/// forwards the name back to it, as in a re-export cycle.
fn takes_part(
    context: &ConsumerCreditContext<'_, '_>,
    imported_from: FileId,
    indexed: &ConsumerImport<'_>,
) -> bool {
    (indexed.consumer.file_id != context.seed_barrel_file
        || imported_from != context.seed_barrel_file)
        && indexed.namespaces.contains(context.namespace)
}

/// A static member chain below a local binding, from the namespace member
/// uses of the semantic pass.
struct ChainUse<'a> {
    /// The dotted member path after the binding. Empty for the bare binding.
    path: &'a str,
    /// The code hands the value at `path` on, so each member below it can be
    /// read.
    whole: bool,
}

fn chain_uses<'a>(
    consumer: &'a ResolvedModule,
    local: &'a str,
) -> impl Iterator<Item = ChainUse<'a>> {
    consumer.semantic_facts.iter().filter_map(move |fact| {
        let SemanticFact::NamespaceMemberUse(use_fact) = fact else {
            return None;
        };
        (use_fact.object == local).then_some(ChainUse {
            path: use_fact.path.as_str(),
            whole: use_fact.whole || use_fact.class_field,
        })
    })
}

/// Credit a chain `path` below the namespace binding of the seed target.
///
/// Each segment credits the member of the namespace object that it reads. A
/// segment that names a nested namespace object (`export * as Inner` on the
/// target, directly or through re-exports) moves the rest of the chain to the
/// source of that namespace object. A computed key, or a value that the code
/// hands on, credits every export of the namespace object at that point.
///
/// `binding` names the value at the start of `path` in the consumer. A full
/// credit records the value at that point as a namespace escape.
fn credit_chain(
    context: &ConsumerCreditContext<'_, '_>,
    binding: &str,
    path: &str,
    whole: bool,
    credit: &mut impl FnMut(usize, CreditKind),
) {
    let mut module_idx = context.target_module_idx;
    let mut value = binding.to_string();
    let mut segments = path.split('.').filter(|segment| !segment.is_empty());
    loop {
        let Some(segment) = segments.next() else {
            if whole {
                credit_escaped_object(context.graph, module_idx, value, credit);
            }
            return;
        };
        if segment == NamespaceMemberUseFact::ANY_KEY {
            credit_escaped_object(context.graph, module_idx, value, credit);
            return;
        }
        credit(module_idx, CreditKind::Member(segment.to_string()));
        value.push('.');
        value.push_str(segment);
        let Some(module) = context.graph.modules.get(module_idx) else {
            return;
        };
        let EffectiveExportResolution::Unique(binding) =
            context
                .graph
                .resolve_export(module.file_id, segment, ExportNamespace::Value)
        else {
            return;
        };
        let Some(source) = binding
            .namespace_source()
            .and_then(|source| module_index_for_file(context.graph, source))
        else {
            return;
        };
        module_idx = source;
    }
}

/// Apply the collected credits, grouping by the exact reference site so each
/// `(consumer file, namespace target, import site, path)` runs through the
/// same `mark_member_exports_referenced` plus `create_synthetic_exports_for_star_re_exports`
/// pipeline that `narrow_namespace_references` uses for direct namespace
/// imports. `AllExports` credits short-circuit to `mark_all_exports_referenced`
/// for the whole-object and entry-point cases.
fn apply_pending_credits(graph: &mut ModuleGraph, pending: &[PendingCredit]) {
    type GroupKey = (
        usize,
        FileId,
        oxc_span::Span,
        Option<ReferencePathId>,
        ExportNamespace,
    );

    let mut groups: FxHashMap<GroupKey, GroupState> = FxHashMap::default();
    let mut escapes = Vec::new();
    for credit in pending {
        if let CreditKind::Escape {
            local_name,
            read_members,
        } = &credit.kind
        {
            escapes.push(NamespaceEscape {
                consumer: credit.consumer_file_id,
                import_span: credit.import_span,
                local_name: local_name.clone(),
                target: FileId(credit.target_module_idx as u32),
                reason: NamespaceEscapeReason::WholeObjectUse,
                read_members: read_members.clone(),
            });
            continue;
        }
        let key = (
            credit.target_module_idx,
            credit.consumer_file_id,
            credit.import_span,
            credit.path,
            credit.namespace,
        );
        let entry = groups.entry(key).or_default();
        match &credit.kind {
            CreditKind::Member(name) => {
                if !entry.whole_object {
                    entry.members.push(name.clone());
                }
            }
            CreditKind::AllExports => {
                entry.whole_object = true;
                entry.members.clear();
            }
            CreditKind::Escape { .. } => {}
        }
    }

    graph.namespace_escapes.extend(escapes);

    let mut dedup = ReferenceDedup::default();
    let effective_exports = &graph.effective_exports;
    let modules = &mut graph.modules;
    for ((target_module_idx, consumer_file_id, import_span, path, namespace), state) in groups {
        let module = &mut modules[target_module_idx];
        let site = ReferenceSite::exact(consumer_file_id, import_span, path);
        let mut mark = NamespaceMarkContext {
            module_id: module.file_id,
            site,
            kind: ReferenceKind::NamespaceImport,
            namespace,
            effective_exports,
            dedup: &mut dedup,
        };
        if state.whole_object {
            mark_all_exports_referenced_at_site(&mut module.exports, &mut mark);
        } else {
            let found = mark_member_exports_referenced_at_site(
                &mut module.exports,
                &state.members,
                &mut mark,
            );
            create_synthetic_exports_for_star_re_exports_at_site(
                &mut module.exports,
                &module.re_exports,
                site,
                &state.members,
                &found,
                namespace,
            );
        }
    }
}

#[derive(Default)]
struct GroupState {
    members: Vec<String>,
    whole_object: bool,
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashSet;

    use super::*;
    use crate::graph::ModuleGraph;
    use crate::resolve::{
        ResolveResult, ResolvedImport, ResolvedModule, ResolvedReExport,
        ResolvedReplacedModuleTarget,
    };
    use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
    use fallow_types::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, MemberAccess, ReExportInfo, VisibilityTag,
    };
    use std::path::PathBuf;

    fn discovered_file(id: u32, path: &str, size: u64) -> DiscoveredFile {
        DiscoveredFile {
            id: FileId(id),
            path: PathBuf::from(path),
            size_bytes: size,
        }
    }

    fn named_export(name: &str) -> ExportInfo {
        ExportInfo {
            name: ExportName::Named(name.to_string()),
            local_name: Some(name.to_string()),
            is_type_only: false,
            visibility: VisibilityTag::None,
            expected_unused_reason: None,
            span: oxc_span::Span::new(0, 10),
            members: vec![],
            is_side_effect_used: false,
            super_class: None,
            deprecated: false,
            deprecated_reason: None,
        }
    }

    fn named_import_from(source: &str, name: &str, target: FileId) -> ResolvedImport {
        named_import_with_mechanism(source, name, target, false)
    }

    fn named_import_with_mechanism(
        source: &str,
        name: &str,
        target: FileId,
        commonjs: bool,
    ) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo {
                source: source.to_string(),
                imported_name: ImportedName::Named(name.to_string()),
                local_name: name.to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: if commonjs {
                ResolveResult::CommonJsInternalModule(target)
            } else {
                ResolveResult::InternalModule(target)
            },
        }
    }

    fn side_effect_import(source: &str, target: FileId, span: oxc_span::Span) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo {
                source: source.to_string(),
                imported_name: ImportedName::SideEffect,
                local_name: String::new(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span,
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn ns_re_export(source: &str, alias: &str, target: FileId) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: source.to_string(),
                imported_name: "*".to_string(),
                exported_name: alias.to_string(),
                is_type_only: false,
                span: oxc_span::Span::new(0, 10),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn named_re_export(source: &str, name: &str, target: FileId) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: source.to_string(),
                imported_name: name.to_string(),
                exported_name: name.to_string(),
                is_type_only: false,
                span: oxc_span::Span::new(0, 10),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn star_re_export(source: &str, target: FileId) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: source.to_string(),
                imported_name: "*".to_string(),
                exported_name: "*".to_string(),
                is_type_only: false,
                span: oxc_span::Span::new(0, 10),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn namespace_coverage_graph(commonjs_consumer: bool) -> ModuleGraph {
        let files = vec![
            discovered_file(0, "/project/consumer.test.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
            discovered_file(3, "/project/alternate.ts", 50),
        ];
        let modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![
                    named_import_with_mechanism("./barrel", "Ns", FileId(1), commonjs_consumer),
                    side_effect_import("./alternate", FileId(3), oxc_span::Span::new(20, 30)),
                ],
                member_accesses: vec![MemberAccess {
                    object: "Ns".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: files[3].path.clone(),
                resolved_imports: vec![side_effect_import(
                    "./source",
                    FileId(2),
                    oxc_span::Span::new(0, 10),
                )],
                ..Default::default()
            },
        ];
        let test_entries = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::TestFile,
        }];

        ModuleGraph::build_with_reachability_roots_and_replacements(
            &modules,
            &[ResolvedReplacedModuleTarget {
                source_file: FileId(0),
                target_file: FileId(1),
            }],
            &test_entries,
            &[],
            &test_entries,
            &files,
        )
    }

    fn namespace_diamond_graph(mask_both_branches: bool) -> ModuleGraph {
        let files: Vec<_> = (0..7)
            .map(|id| discovered_file(id, &format!("/project/file-{id}.ts"), 50))
            .collect();
        let modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![
                    named_import_from("./outer", "Ns", FileId(1)),
                    side_effect_import("./alternate", FileId(6), oxc_span::Span::new(20, 30)),
                ],
                member_accesses: vec![MemberAccess {
                    object: "Ns".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![
                    star_re_export("./left", FileId(2)),
                    star_re_export("./right", FileId(3)),
                ],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                re_exports: vec![star_re_export("./namespace", FileId(4))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: files[3].path.clone(),
                re_exports: vec![star_re_export("./namespace", FileId(4))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(4),
                path: files[4].path.clone(),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(5))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(5),
                path: files[5].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(6),
                path: files[6].path.clone(),
                resolved_imports: vec![side_effect_import(
                    "./source",
                    FileId(5),
                    oxc_span::Span::new(0, 10),
                )],
                ..Default::default()
            },
        ];
        let test_entries = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::TestFile,
        }];
        let mut replacements = vec![ResolvedReplacedModuleTarget {
            source_file: FileId(0),
            target_file: FileId(2),
        }];
        if mask_both_branches {
            replacements.push(ResolvedReplacedModuleTarget {
                source_file: FileId(0),
                target_file: FileId(3),
            });
        }

        ModuleGraph::build_with_reachability_roots_and_replacements(
            &modules,
            &replacements,
            &test_entries,
            &[],
            &test_entries,
            &files,
        )
    }

    #[test]
    fn mocked_namespace_barrel_stays_uncovered_when_target_has_an_alternate_route() {
        let graph = namespace_coverage_graph(false);
        let export = &graph.modules[2].exports[0];

        assert!(graph.modules[2].is_test_reachable());
        assert_eq!(
            graph.reference_path_hops(export, 0),
            vec![
                (FileId(2), ModuleLoadMechanism::EsModule),
                (FileId(1), ModuleLoadMechanism::EsModule),
            ]
        );
        assert!(!graph.is_test_reference_covered(export, 0));
    }

    #[test]
    fn commonjs_namespace_consumer_retains_its_exact_load_path() {
        let graph = namespace_coverage_graph(true);
        let export = &graph.modules[2].exports[0];

        assert_eq!(
            graph.reference_path_hops(export, 0),
            vec![
                (FileId(2), ModuleLoadMechanism::EsModule),
                (FileId(1), ModuleLoadMechanism::CommonJsRequire),
            ]
        );
        assert!(graph.is_test_reference_covered(export, 0));
    }

    #[test]
    fn compact_namespace_routes_survive_graph_cache_roundtrip() {
        let graph = namespace_coverage_graph(false);
        let encoded = postcard::to_allocvec(&graph).expect("encode namespace route graph");
        let decoded: ModuleGraph =
            postcard::from_bytes(&encoded).expect("decode namespace route graph");
        let export = &decoded.modules[2].exports[0];

        assert_eq!(
            decoded.reference_path_hops(export, 0),
            vec![
                (FileId(2), ModuleLoadMechanism::EsModule),
                (FileId(1), ModuleLoadMechanism::EsModule),
            ]
        );
        assert!(!decoded.is_test_reference_covered(export, 0));
        assert_eq!(decoded.reference_routes.graphs.len(), 1);
        assert_eq!(decoded.reference_routes.nodes.len(), 2);
    }

    #[test]
    fn namespace_diamond_is_covered_when_one_route_remains_active() {
        let graph = namespace_diamond_graph(false);
        let export = &graph.modules[5].exports[0];

        assert_eq!(export.references.len(), 1);
        assert!(graph.is_test_reference_covered(export, 0));
    }

    #[test]
    fn namespace_diamond_is_uncovered_when_every_route_is_masked() {
        let graph = namespace_diamond_graph(true);
        let export = &graph.modules[5].exports[0];

        assert!(graph.modules[5].is_test_reachable());
        assert_eq!(export.references.len(), 1);
        assert!(!graph.is_test_reference_covered(export, 0));
    }

    /// The diamond with a star re-export cycle between `outer` and `left`.
    fn namespace_cycle_graph() -> ModuleGraph {
        let files: Vec<_> = (0..7)
            .map(|id| discovered_file(id, &format!("/project/file-{id}.ts"), 50))
            .collect();
        let modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![
                    named_import_from("./outer", "Ns", FileId(1)),
                    side_effect_import("./alternate", FileId(6), oxc_span::Span::new(20, 30)),
                ],
                member_accesses: vec![MemberAccess {
                    object: "Ns".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![
                    star_re_export("./left", FileId(2)),
                    star_re_export("./right", FileId(3)),
                ],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                re_exports: vec![
                    star_re_export("./namespace", FileId(4)),
                    star_re_export("./outer", FileId(1)),
                ],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: files[3].path.clone(),
                re_exports: vec![star_re_export("./namespace", FileId(4))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(4),
                path: files[4].path.clone(),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(5))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(5),
                path: files[5].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(6),
                path: files[6].path.clone(),
                resolved_imports: vec![side_effect_import(
                    "./source",
                    FileId(5),
                    oxc_span::Span::new(0, 10),
                )],
                ..Default::default()
            },
        ];
        let test_entries = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::TestFile,
        }];
        let replacements = [2, 3].map(|target| ResolvedReplacedModuleTarget {
            source_file: FileId(0),
            target_file: FileId(target),
        });

        ModuleGraph::build_with_reachability_roots_and_replacements(
            &modules,
            &replacements,
            &test_entries,
            &[],
            &test_entries,
            &files,
        )
    }

    fn reach_of(graph: &ModuleGraph, file: u32) -> crate::graph::ExportTestReachResult {
        let module = &graph.modules[file as usize];
        graph.export_test_reach(module.file_id, &module.exports[0], &|id| id == FileId(0))
    }

    #[test]
    fn test_reach_names_both_masked_namespace_routes() {
        let graph = namespace_diamond_graph(true);
        let reach = reach_of(&graph, 5);

        assert!(!graph.reference_routes.graphs.is_empty());
        assert_eq!(reach.reach, crate::graph::ExportTestReach::MockedOnly);
        assert_eq!(reach.tests, vec![FileId(0)]);
        assert_eq!(reach.mocked_targets, vec![FileId(2), FileId(3)]);
    }

    #[test]
    fn test_reach_with_one_open_namespace_route_is_direct() {
        let graph = namespace_diamond_graph(false);

        assert_eq!(
            reach_of(&graph, 5).reach,
            crate::graph::ExportTestReach::Direct
        );
    }

    #[test]
    fn test_reach_through_a_namespace_route_cycle_terminates() {
        let graph = namespace_cycle_graph();
        let export = &graph.modules[5].exports[0];
        let reach = reach_of(&graph, 5);

        assert!(!graph.reference_routes.graphs.is_empty());
        assert!(!graph.is_any_test_reference_covered(export));
        assert_eq!(reach.reach, crate::graph::ExportTestReach::MockedOnly);
        assert_eq!(reach.mocked_targets, vec![FileId(2), FileId(3)]);
    }

    /// An entry barrel exposes `Ns`, so its own route starts without a load
    /// mechanism. The test reaches the barrel through `require()`, which
    /// ignores the mock, and the test mocks both the barrel and the source.
    fn namespace_entry_route_graph() -> ModuleGraph {
        let files = vec![
            discovered_file(0, "/project/consumer.test.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![named_import_with_mechanism(
                    "./barrel",
                    "unrelated",
                    FileId(1),
                    true,
                )],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
        ];
        let test_entries = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::TestFile,
        }];
        let entry_points = vec![
            test_entries[0].clone(),
            EntryPoint {
                path: files[1].path.clone(),
                source: EntryPointSource::PackageJsonMain,
            },
        ];
        let replacements = [1, 2].map(|target| ResolvedReplacedModuleTarget {
            source_file: FileId(0),
            target_file: FileId(target),
        });

        ModuleGraph::build_with_reachability_roots_and_replacements(
            &modules,
            &replacements,
            &entry_points,
            &[],
            &test_entries,
            &files,
        )
    }

    #[test]
    fn test_reach_does_not_mask_the_start_of_an_entry_route() {
        let graph = namespace_entry_route_graph();
        let export = &graph.modules[2].exports[0];
        let barrel_reference = export
            .references
            .iter()
            .position(|reference| reference.from_file == FileId(1))
            .expect("the entry barrel credits the namespace member");
        let path = export
            .reference_path(barrel_reference)
            .expect("the barrel credit records its route");
        assert!(matches!(
            graph.reference_paths[path.index()],
            crate::graph::types::ReferencePathNode::Route {
                start_mechanism: None,
                ..
            }
        ));

        let reach = reach_of(&graph, 2);

        assert_eq!(reach.reach, crate::graph::ExportTestReach::MockedOnly);
        assert_eq!(reach.mocked_targets, vec![FileId(2)]);
    }

    #[test]
    fn test_reach_with_a_commonjs_namespace_consumer_is_direct() {
        let graph = namespace_coverage_graph(true);

        assert_eq!(
            reach_of(&graph, 2).reach,
            crate::graph::ExportTestReach::Direct
        );
        let esm = namespace_coverage_graph(false);
        let reach = reach_of(&esm, 2);
        assert_eq!(reach.reach, crate::graph::ExportTestReach::MockedOnly);
        assert_eq!(reach.mocked_targets, vec![FileId(1)]);
    }

    #[test]
    fn issue_324_simple_namespace_re_export_credits_target_members() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source-module.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./barrel", "MyNamespace", FileId(1))],
                member_accesses: vec![MemberAccess {
                    object: "MyNamespace".to_string(),
                    member: "someExportedSymbol".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ns_re_export("./source-module", "MyNamespace", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source-module.ts"),
                exports: vec![
                    named_export("someExportedSymbol"),
                    named_export("anotherSymbol"),
                ]
                .into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);

        let someexp = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "someExportedSymbol")
            .unwrap();
        assert!(
            !someexp.references.is_empty(),
            "someExportedSymbol should be credited via namespace re-export"
        );

        let unused = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "anotherSymbol")
            .unwrap();
        assert!(
            unused.references.is_empty(),
            "anotherSymbol stays unreferenced when only someExportedSymbol is accessed"
        );
    }

    #[test]
    fn explicit_export_shadows_namespace_object_forwarded_by_star() {
        let files: Vec<_> = ["main", "namespace", "source", "explicit", "outer"]
            .iter()
            .enumerate()
            .map(|(id, name)| discovered_file(id as u32, &format!("/project/{name}.ts"), 50))
            .collect();
        let entry_points = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![named_import_from("./outer", "N", FileId(4))],
                member_accesses: vec![MemberAccess {
                    object: "N".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![ns_re_export("./source", "N", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: files[3].path.clone(),
                exports: vec![named_export("N")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(4),
                path: files[4].path.clone(),
                re_exports: vec![
                    star_re_export("./namespace", FileId(1)),
                    named_re_export("./explicit", "N", FileId(3)),
                ],
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let target = graph.modules[2]
            .exports
            .iter()
            .find(|export| export.name.to_string() == "used")
            .expect("namespace target export");

        assert!(
            target.references.is_empty(),
            "shadowed namespace object must not receive consumer member credit"
        );
    }

    #[test]
    fn type_only_consumer_credits_namespace_member_in_type_space() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: files[0].path.clone(),
            source: EntryPointSource::PackageJsonMain,
        }];
        let mut import = named_import_from("./barrel", "N", FileId(1));
        import.info.is_type_only = true;
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: files[0].path.clone(),
                resolved_imports: vec![import],
                member_accesses: vec![MemberAccess {
                    object: "N".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: files[1].path.clone(),
                re_exports: vec![ns_re_export("./source", "N", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: files[2].path.clone(),
                exports: vec![named_export("used")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);

        let references = &graph.modules[2].exports[0].references;
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].namespace, ExportNamespace::Type);
    }

    #[test]
    fn type_only_namespace_consumer_credits_type_and_value_backed_members() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let mut import = named_import_from("./barrel", "N", FileId(1));
        import.info.is_type_only = true;
        let mut interface = named_export("Foo");
        interface.is_type_only = true;
        let graph = ModuleGraph::build(
            &[
                ResolvedModule {
                    file_id: FileId(0),
                    path: files[0].path.clone(),
                    resolved_imports: vec![import],
                    member_accesses: vec![
                        MemberAccess {
                            object: "N".to_string(),
                            member: "Foo".to_string(),
                        },
                        MemberAccess {
                            object: "N".to_string(),
                            member: "bar".to_string(),
                        },
                    ]
                    .into(),
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(1),
                    path: files[1].path.clone(),
                    re_exports: vec![ns_re_export("./source", "N", FileId(2))],
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(2),
                    path: files[2].path.clone(),
                    exports: vec![interface, named_export("bar")].into(),
                    ..Default::default()
                },
            ],
            &[EntryPoint {
                path: files[0].path.clone(),
                source: EntryPointSource::PackageJsonMain,
            }],
            &files,
        );

        for export in &graph.modules[2].exports {
            assert_eq!(export.references.len(), 1);
            assert_eq!(export.references[0].namespace, ExportNamespace::Type);
        }
    }

    #[test]
    fn issue_324_multi_hop_named_re_export_chain_credits_target() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/outer-barrel.ts", 50),
            discovered_file(2, "/project/inner-barrel.ts", 50),
            discovered_file(3, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./outer-barrel", "Ns", FileId(1))],
                member_accesses: vec![MemberAccess {
                    object: "Ns".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/outer-barrel.ts"),
                re_exports: vec![named_re_export("./inner-barrel", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/inner-barrel.ts"),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(3))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("used"), named_export("unused")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);

        let used = graph.modules[3]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "used")
            .unwrap();
        assert!(
            !used.references.is_empty(),
            "used should be credited through two-hop barrel chain"
        );
        let still_unused = graph.modules[3]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "unused")
            .unwrap();
        assert!(
            still_unused.references.is_empty(),
            "unused stays flagged across the chain"
        );
    }

    #[test]
    fn issue_324_whole_object_use_credits_all_target_exports() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./barrel", "Ns", FileId(1))],
                whole_object_uses: vec!["Ns".to_string()].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("a"), named_export("b"), named_export("c")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        for export in &graph.modules[2].exports {
            assert!(
                !export.references.is_empty(),
                "{} should be credited under whole-object use",
                export.name
            );
        }
    }

    #[test]
    fn issue_324_entry_point_barrel_credits_all_target_exports() {
        let files = vec![
            discovered_file(0, "/project/index.ts", 100),
            discovered_file(1, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/index.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/index.ts"),
                re_exports: vec![ns_re_export("./source", "Public", FileId(1))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("apiOne"), named_export("apiTwo")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        for export in &graph.modules[1].exports {
            assert!(
                !export.references.is_empty(),
                "{} should be credited because the namespace re-export is exposed externally",
                export.name
            );
        }
    }

    #[test]
    fn issue_324_synthetic_export_propagates_through_star_chain_on_target() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source-barrel.ts", 50),
            discovered_file(3, "/project/impl.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./barrel", "Ns", FileId(1))],
                member_accesses: vec![MemberAccess {
                    object: "Ns".to_string(),
                    member: "deepMember".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ns_re_export("./source-barrel", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source-barrel.ts"),
                re_exports: vec![ResolvedReExport {
                    info: ReExportInfo {
                        source: "./impl".to_string(),
                        imported_name: "*".to_string(),
                        exported_name: "*".to_string(),
                        is_type_only: false,
                        span: oxc_span::Span::new(0, 10),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(FileId(3)),
                }],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: PathBuf::from("/project/impl.ts"),
                exports: vec![named_export("deepMember"), named_export("unused")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let deep = graph.modules[3]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "deepMember")
            .unwrap();
        assert!(
            !deep.references.is_empty(),
            "deepMember should be credited via synthetic stub plus Phase 4 star chain"
        );
        let unused = graph.modules[3]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "unused")
            .unwrap();
        assert!(
            unused.references.is_empty(),
            "non-accessed members in the chain target stay flagged"
        );
    }

    #[test]
    fn issue_324_unused_binding_skipped() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let mut consumer_unused = FxHashSet::default();
        consumer_unused.insert("Ns".to_string());
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./barrel", "Ns", FileId(1))],
                unused_import_bindings: consumer_unused,
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ns_re_export("./source", "Ns", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("a")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let a = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "a")
            .unwrap();
        assert!(
            a.references.is_empty(),
            "unused namespace binding should not credit any target export"
        );
    }

    #[test]
    fn issue_324_renamed_local_binding_still_credits_members() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let renamed_import = ResolvedImport {
            info: ImportInfo {
                source: "./barrel".to_string(),
                imported_name: ImportedName::Named("Foo".to_string()),
                local_name: "MyFoo".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 10),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::InternalModule(FileId(1)),
        };
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![renamed_import],
                member_accesses: vec![MemberAccess {
                    object: "MyFoo".to_string(),
                    member: "used".to_string(),
                }]
                .into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ns_re_export("./source", "Foo", FileId(2))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("used"), named_export("unused")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let used = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "used")
            .unwrap();
        assert!(
            !used.references.is_empty(),
            "used credited via the renamed local binding MyFoo.used"
        );
        let unused = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "unused")
            .unwrap();
        assert!(
            unused.references.is_empty(),
            "unused stays flagged; renamed-local narrowing is precise"
        );
    }

    #[test]
    fn issue_324_plain_export_star_not_credited_by_this_pass() {
        let files = vec![
            discovered_file(0, "/project/main.ts", 100),
            discovered_file(1, "/project/barrel.ts", 50),
            discovered_file(2, "/project/source.ts", 50),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/project/main.ts"),
            source: EntryPointSource::PackageJsonMain,
        }];
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/project/main.ts"),
                resolved_imports: vec![named_import_from("./barrel", "fromSource", FileId(1))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/project/barrel.ts"),
                re_exports: vec![ResolvedReExport {
                    info: ReExportInfo {
                        source: "./source".to_string(),
                        imported_name: "*".to_string(),
                        exported_name: "*".to_string(),
                        is_type_only: false,
                        span: oxc_span::Span::new(0, 10),
                        statement_span: oxc_span::Span::new(0, 0),
                        source_span: oxc_span::Span::new(0, 0),
                        visibility: VisibilityTag::None,
                        expected_unused_reason: None,
                    },
                    target: ResolveResult::InternalModule(FileId(2)),
                }],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/project/source.ts"),
                exports: vec![named_export("fromSource"), named_export("untouched")].into(),
                ..Default::default()
            },
        ];

        let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
        let from_source = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "fromSource")
            .unwrap();
        assert!(
            !from_source.references.is_empty(),
            "fromSource credited via existing Phase 4 star-re-export path"
        );
        let untouched = graph.modules[2]
            .exports
            .iter()
            .find(|e| e.name.to_string() == "untouched")
            .unwrap();
        assert!(
            untouched.references.is_empty(),
            "Phase 2c does not over-credit unrelated exports under plain export-star"
        );
    }

    /// shim.ts (reachable, not an entry point) carries
    /// `declare module 'pkg' { export * from './barrel' }`; barrel.ts has
    /// `export * as sub from './sub'`; sub.ts has `export * from './deep'`.
    fn ambient_star_namespace_chain_graph() -> ModuleGraph {
        let paths = [
            "/project/main.ts",
            "/project/shim.ts",
            "/project/barrel.ts",
            "/project/sub.ts",
            "/project/deep.ts",
        ];
        let files: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(id, path)| discovered_file(id as u32, path, 50))
            .collect();
        let entry_points = vec![EntryPoint {
            path: PathBuf::from(paths[0]),
            source: EntryPointSource::PackageJsonMain,
        }];
        let default_export = || ExportInfo {
            name: ExportName::Default,
            ..named_export("default")
        };
        let resolved_modules = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from(paths[0]),
                resolved_imports: vec![side_effect_import(
                    "./shim",
                    FileId(1),
                    oxc_span::Span::new(0, 10),
                )],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from(paths[1]),
                resolved_imports: vec![ResolvedImport {
                    info: ImportInfo {
                        source: "./barrel".to_string(),
                        imported_name: ImportedName::Namespace,
                        local_name: String::new(),
                        is_type_only: true,
                        is_type_only_star: false,
                        from_style: false,
                        span: oxc_span::Span::new(0, 10),
                        source_span: oxc_span::Span::default(),
                        statement_span: oxc_span::Span::default(),
                    },
                    target: ResolveResult::InternalModule(FileId(2)),
                }],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from(paths[2]),
                re_exports: vec![ns_re_export("./sub", "sub", FileId(3))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: PathBuf::from(paths[3]),
                re_exports: vec![star_re_export("./deep", FileId(4))],
                exports: vec![named_export("subOne"), default_export()].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(4),
                path: PathBuf::from(paths[4]),
                exports: vec![named_export("deepOne"), default_export()].into(),
                ..Default::default()
            },
        ];

        ModuleGraph::build(&resolved_modules, &entry_points, &files)
    }

    #[test]
    fn issue_2357_ambient_star_target_exposes_its_namespace_re_exports() {
        // The ambient star reaches the namespace object, so every export of
        // sub.ts (`default` included) is credited, and the star chain below
        // it credits deep.ts's named exports but never its default.
        let graph = ambient_star_namespace_chain_graph();
        let export = |module: usize, name: &str| {
            graph.modules[module]
                .exports
                .iter()
                .find(|e| e.name.to_string() == name)
                .unwrap_or_else(|| panic!("module {module} must export `{name}`"))
        };
        for name in ["subOne", "default"] {
            let shapes: Vec<_> = export(3, name)
                .references
                .iter()
                .map(|r| (r.kind, r.namespace, r.from_file))
                .collect();
            assert!(
                shapes.contains(&(
                    ReferenceKind::NamespaceImport,
                    ExportNamespace::Value,
                    FileId(2)
                )),
                "sub.ts:{name} is exposed through barrel.ts's namespace object, found {shapes:?}"
            );
        }
        assert!(
            export(4, "deepOne")
                .references
                .iter()
                .any(|r| r.kind == ReferenceKind::ReExport && r.from_file == FileId(3)),
            "deep.ts:deepOne is credited through sub.ts's `export *` chain"
        );
        assert!(
            export(4, "default").references.is_empty(),
            "sub.ts's plain `export *` never forwards deep.ts's default"
        );
    }
}
