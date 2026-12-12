//! Attach optional facts while reusing the semantic pass.
use super::*;

pub fn compute_semantic_usage_for_extractor_with_mode(
    program: &Program<'_>,
    extractor: &mut ModuleInfoExtractor,
    template_used: &rustc_hash::FxHashSet<String>,
    gates: crate::module_parse::ExtractionGates,
) -> SemanticUsage {
    // Both candidate sets ask which spans resolve to a root-scope binding,
    // and each resolver below reads only its own spans.
    let mut module_binding_candidates = extractor.computed_enum_key_reference_spans();
    module_binding_candidates.extend(extractor.namespace_whole_object_use_candidates());
    module_binding_candidates.extend(extractor.proof_root_candidates().iter().copied());
    let subclass_candidates = extractor.subclass_reference_candidates();
    let callback_candidates = extractor.callback_capture_reference_candidates();
    let imported_call_candidates = extractor.imported_call_reference_candidates();
    let require_namespace_bindings = extractor.require_namespace_bindings();
    let opaque_loads = extractor.opaque_load_candidates();
    let mut semantic_usage = compute_semantic_usage_with_candidates(
        program,
        &extractor.imports,
        &extractor.exports,
        &require_namespace_bindings,
        template_used,
        SemanticReferenceCandidates {
            mode: gates.mode,
            call_facts: gates.call_facts,
            component_contracts: gates.component_contracts,
            module_bindings: &module_binding_candidates,
            subclass_bindings: &subclass_candidates,
            callback_captures: &callback_candidates,
            imported_calls: &imported_call_candidates,
            opaque_loads: &opaque_loads,
            template_reads_root: extractor.template_reads_root(),
            proof_roots: !extractor.proof_root_candidates().is_empty(),
            block_wrappers: extractor.sfc_script,
            sink_callee_roots: extractor.sink_callee_roots(),
        },
    );
    extractor.mark_local_sink_callees(&semantic_usage.local_sink_callee_roots);
    extractor.resolve_computed_enum_key_uses(&semantic_usage.module_binding_reference_spans);
    extractor.resolve_namespace_whole_object_uses(&semantic_usage.module_binding_reference_spans);
    extractor.retain_module_scope_proof_roots(
        &semantic_usage.module_binding_reference_spans,
        &semantic_usage.unresolved_reference_spans,
        std::mem::take(&mut semantic_usage.root_value_wrappers),
    );
    extractor.set_subclass_binding_provenance(
        std::mem::take(&mut semantic_usage.subclass_binding_reference_spans),
        std::mem::take(&mut semantic_usage.subclass_namespace_reference_spans),
        std::mem::take(&mut semantic_usage.subclass_immutable_reference_spans),
        std::mem::take(&mut semantic_usage.builtin_container_reference_spans),
        std::mem::take(&mut semantic_usage.subclass_binding_writes),
    );
    extractor.resolve_imported_call_sites(&semantic_usage.imported_call_reference_spans);
    extractor.set_import_binding_references(std::mem::take(
        &mut semantic_usage.import_binding_references,
    ));
    extractor.push_shared_state(std::mem::take(&mut semantic_usage.shared_state));
    extractor.set_function_contracts(std::mem::take(&mut semantic_usage.function_contracts));
    extractor.push_namespace_member_uses(std::mem::take(&mut semantic_usage.namespace_member_uses));
    report_unreferenced_import_equals_bindings(
        &mut semantic_usage,
        &extractor.exported_import_equals_names,
    );
    semantic_usage
}

/// The spans of `candidates` that reference a module-scope binding.
pub(super) fn module_binding_reference_spans(
    semantic: &oxc_semantic::Semantic<'_>,
    candidates: &rustc_hash::FxHashSet<Span>,
) -> rustc_hash::FxHashSet<Span> {
    let mut spans = rustc_hash::FxHashSet::default();
    if candidates.is_empty() {
        return spans;
    }
    let scoping = semantic.scoping();
    let root_scope = scoping.root_scope_id();
    for symbol_id in scoping.symbol_ids() {
        if scoping.symbol_scope_id(symbol_id) != root_scope {
            continue;
        }
        spans.extend(
            scoping
                .get_resolved_references(symbol_id)
                .filter_map(|reference| {
                    let AstKind::IdentifierReference(identifier) =
                        semantic.nodes().kind(reference.node_id())
                    else {
                        return None;
                    };
                    candidates
                        .contains(&identifier.span)
                        .then_some(identifier.span)
                }),
        );
    }
    spans
}

/// The spans of `candidates` that no binding of the program declares.
pub(super) fn unresolved_reference_spans(
    semantic: &oxc_semantic::Semantic<'_>,
    candidates: &rustc_hash::FxHashSet<Span>,
) -> rustc_hash::FxHashSet<Span> {
    if candidates.is_empty() {
        return rustc_hash::FxHashSet::default();
    }
    let scoping = semantic.scoping();
    scoping
        .root_unresolved_references()
        .values()
        .flatten()
        .filter_map(|reference_id| {
            let reference = scoping.get_reference(*reference_id);
            let AstKind::IdentifierReference(identifier) =
                semantic.nodes().kind(reference.node_id())
            else {
                return None;
            };
            candidates
                .contains(&identifier.span)
                .then_some(identifier.span)
        })
        .collect()
}

/// Admit only value references to one actual runtime ESM import declaration.
pub(super) fn imported_call_reference_spans(
    semantic: &oxc_semantic::Semantic<'_>,
    imports: &[ImportInfo],
    candidates: &rustc_hash::FxHashSet<Span>,
) -> rustc_hash::FxHashSet<Span> {
    let mut spans = rustc_hash::FxHashSet::default();
    if candidates.is_empty() {
        return spans;
    }
    let scoping = semantic.scoping();
    for import in imports {
        let Some(symbol) = crate::binding_references::admitted_import_symbol(semantic, import)
        else {
            continue;
        };
        spans.extend(
            scoping
                .get_resolved_references(symbol)
                .filter_map(|reference| {
                    if !reference.is_value() {
                        return None;
                    }
                    let AstKind::IdentifierReference(identifier) =
                        semantic.nodes().kind(reference.node_id())
                    else {
                        return None;
                    };
                    candidates
                        .contains(&identifier.span)
                        .then_some(identifier.span)
                }),
        );
    }
    spans
}

#[derive(Default, Clone, Copy)]
pub(super) struct BindingReferenceFlags {
    pub(super) found: bool,
    pub(super) has_references: bool,
    pub(super) has_type_references: bool,
    pub(super) has_value_references: bool,
}

/// Aggregate references for every wanted import or require binding name in one
/// pass over `scoping.symbol_ids()`, including namespace and ambient-module
/// scopes. Duplicate spellings fail closed: any live binding keeps the shared
/// edge classified instead of declaring it unused.
pub(super) fn collect_binding_reference_usage<'a>(
    scoping: &oxc_semantic::Scoping,
    imports: &'a [ImportInfo],
    require_namespace_bindings: &'a [String],
) -> rustc_hash::FxHashMap<&'a str, BindingReferenceFlags> {
    let mut usage: rustc_hash::FxHashMap<&'a str, BindingReferenceFlags> =
        rustc_hash::FxHashMap::default();
    for import in imports {
        if !import.local_name.is_empty() {
            usage.entry(import.local_name.as_str()).or_default();
        }
    }
    for local_name in require_namespace_bindings {
        if !local_name.is_empty() {
            usage.entry(local_name.as_str()).or_default();
        }
    }
    if usage.is_empty() {
        return usage;
    }
    for symbol_id in scoping.symbol_ids() {
        let Some(flags) = usage.get_mut(scoping.symbol_name(symbol_id)) else {
            continue;
        };
        flags.found = true;
        for reference in scoping.get_resolved_references(symbol_id) {
            flags.has_references = true;
            flags.has_type_references |= reference.is_type();
            flags.has_value_references |= reference.is_value();
        }
    }
    let unresolved = scoping.root_unresolved_references();
    if !unresolved.is_empty() {
        for (name, flags) in &mut usage {
            if !flags.found {
                continue;
            }
            if let Some(reference_ids) = unresolved.get(*name) {
                for reference_id in reference_ids {
                    let reference = scoping.get_reference(*reference_id);
                    flags.has_references = true;
                    flags.has_type_references |= reference.is_type();
                    flags.has_value_references |= reference.is_value();
                }
            }
        }
    }
    usage
}

/// The facts that the proof type scope check reads: the candidate spans
/// that no binding declares, and the value wrapper names of the top-level
/// bindings of an SFC script block. A program without proof type name roots
/// and outside an SFC computes neither.
pub(super) fn proof_scope_facts(
    semantic: &oxc_semantic::Semantic<'_>,
    candidates: &SemanticReferenceCandidates<'_>,
) -> (rustc_hash::FxHashSet<Span>, Vec<&'static str>) {
    let unresolved = if candidates.proof_roots {
        unresolved_reference_spans(semantic, candidates.module_bindings)
    } else {
        rustc_hash::FxHashSet::default()
    };
    let wrappers = if candidates.block_wrappers {
        crate::visitor::root_value_wrapper_bindings(semantic.scoping())
    } else {
        Vec::new()
    };
    (unresolved, wrappers)
}

/// The sink callee roots that resolve to a declared binding other than an
/// import: a parameter, a variable, a function, a class or a `catch`
/// parameter, in any scope. Such a root is not the binding of a module
/// import, also of an import in another script block of the same file. A
/// root that no binding of the program declares is not in the set.
pub(super) fn local_callee_roots(
    semantic: &oxc_semantic::Semantic<'_>,
    roots: &[crate::visitor::SinkCalleeRoot],
) -> rustc_hash::FxHashSet<Span> {
    let mut local = rustc_hash::FxHashSet::default();
    if roots.is_empty() {
        return local;
    }
    let names: rustc_hash::FxHashSet<&str> = roots.iter().map(|root| root.name.as_str()).collect();
    let spans: rustc_hash::FxHashSet<Span> = roots.iter().map(|root| root.root).collect();
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    for symbol in scoping.symbol_ids() {
        if !names.contains(scoping.symbol_name(symbol)) {
            continue;
        }
        if binds_import(semantic, symbol) {
            continue;
        }
        local.extend(
            scoping
                .get_resolved_references(symbol)
                .filter_map(|reference| match nodes.kind(reference.node_id()) {
                    AstKind::IdentifierReference(identifier)
                        if spans.contains(&identifier.span) =>
                    {
                        Some(identifier.span)
                    }
                    _ => None,
                }),
        );
    }
    local
}

/// Whether an import declaration declares the symbol. A TypeScript
/// declaration merge can add a declaration to an import binding, and the
/// binding stays the import.
fn binds_import(semantic: &oxc_semantic::Semantic<'_>, symbol: oxc_semantic::SymbolId) -> bool {
    let nodes = semantic.nodes();
    semantic
        .scoping()
        .symbol_declarations(symbol)
        .any(|declaration| {
            matches!(
                nodes.kind(declaration),
                AstKind::ImportSpecifier(_)
                    | AstKind::ImportDefaultSpecifier(_)
                    | AstKind::ImportNamespaceSpecifier(_)
                    | AstKind::TSImportEqualsDeclaration(_)
            )
        })
}
