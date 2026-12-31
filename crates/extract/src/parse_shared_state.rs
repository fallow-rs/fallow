//! Attach optional facts while reusing the semantic pass.
use super::*;
use crate::parse::CandidateFlags;
use crate::visitor::VisitorFlags;

/// The reference sites and names that the semantic pass must classify.
#[derive(Clone, Copy)]
pub(super) struct SemanticReferenceCandidates<'a> {
    pub(super) mode: fallow_types::shared_state::ExtractionMode,
    pub(super) flags: CandidateFlags,
    pub(super) module_bindings: &'a rustc_hash::FxHashSet<Span>,
    pub(super) subclass_bindings: &'a rustc_hash::FxHashSet<Span>,
    pub(super) callback_captures: &'a rustc_hash::FxHashSet<Span>,
    pub(super) imported_calls: &'a rustc_hash::FxHashSet<Span>,
    pub(super) opaque_loads: &'a rustc_hash::FxHashSet<Span>,
    pub(super) requires: crate::component_contracts::RequireInput<'a>,
    /// The local names that `import()` and `require()` calls bind.
    pub(super) loaded_bindings: &'a rustc_hash::FxHashSet<String>,
    /// Whether the module is a route module whose loader data keys are checked.
    pub(super) checks_route_loader_keys: bool,
    pub(super) sink_callee_roots: &'a [crate::visitor::SinkCalleeRoot],
    pub(super) callee_uses: semantic_attachment::CalleeUseScope<'a>,
}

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
    let loaded_bindings = extractor.loaded_module_bindings();
    let mut semantic_usage = compute_semantic_usage_with_candidates(
        program,
        &extractor.imports,
        &extractor.exports,
        &require_namespace_bindings,
        template_used,
        SemanticReferenceCandidates {
            mode: gates.mode,
            flags: fallow_types::flag_set!(CandidateFlags {
                CALL_FACTS: gates.collects(crate::ParseNeeds::CALL_FACTS),
                COMPONENT_CONTRACTS: gates.collects(crate::ParseNeeds::COMPONENT_CONTRACTS),
                TEST_SIGNALS: gates.collects(crate::ParseNeeds::TEST_SIGNALS),
                TEMPLATE_READS_ROOT: extractor.template_reads_root(),
                PROOF_ROOTS: !extractor.proof_root_candidates().is_empty(),
                BLOCK_WRAPPERS: extractor.flags.contains(VisitorFlags::SFC_SCRIPT),
                TRANSACTION_CALLBACK: extractor
                    .flags
                    .contains(VisitorFlags::HAS_TRANSACTION_CALLBACK),
                CJS_ROOTS: extractor.has_cjs_facts()
                    && extractor.cjs_shadowed_root_spans.is_empty(),
            }),
            module_bindings: &module_binding_candidates,
            subclass_bindings: &subclass_candidates,
            callback_captures: &callback_candidates,
            imported_calls: &imported_call_candidates,
            opaque_loads: &opaque_loads,
            requires: extractor.require_input(),
            loaded_bindings: &loaded_bindings,
            checks_route_loader_keys: extractor.checks_route_loader_keys(),
            sink_callee_roots: extractor.sink_callee_roots(),
            callee_uses: CalleeUseScope {
                uses: extractor.callee_uses(),
                root_starts: extractor.callee_root_starts(),
                sfc_block: extractor.flags.contains(VisitorFlags::SFC_SHARES_IMPORTS),
            },
        },
    );
    crate::import_type_uses::apply(
        &mut extractor.imports,
        std::mem::take(&mut semantic_usage.import_type_uses),
    );
    extractor.svelte_context_sites = std::mem::take(&mut semantic_usage.svelte_context_sites);
    extractor.apply_route_loader_uses(std::mem::take(&mut semantic_usage.route_loader_uses));
    extractor.mark_local_sink_callees(&semantic_usage.local_sink_callee_roots);
    extractor.split_local_callee_uses(&semantic_usage.local_callee_use_sites);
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
    extractor.push_outer_client_writes(std::mem::take(&mut semantic_usage.outer_client_writes));
    extractor.set_function_contracts(std::mem::take(&mut semantic_usage.function_contracts));
    extractor.push_namespace_member_uses(std::mem::take(&mut semantic_usage.namespace_member_uses));
    report_unreferenced_import_equals_bindings(
        &mut semantic_usage,
        &extractor.exported_import_equals_names,
    );
    for (idx, keys) in std::mem::take(&mut semantic_usage.frozen_object_members) {
        if let Some(export) = extractor.exports.get_mut(idx) {
            export.set_members(
                keys.into_iter()
                    .map(crate::frozen_objects::FrozenObjectKey::into_member_info)
                    .collect(),
            );
        }
    }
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

fallow_types::flag_set! {
    pub(super) struct BindingReferenceFlags {
        FOUND,
        HAS_REFERENCES,
        HAS_TYPE_REFERENCES,
        HAS_VALUE_REFERENCES,
        HAS_NON_EXPORT_SPECIFIER_REFERENCES,
        HAS_JSX_TAG_REFERENCES,
        HAS_NON_JSX_TAG_REFERENCES,
    }
}

impl BindingReferenceFlags {
    fn record(&mut self, reference: &oxc_semantic::Reference) {
        self.insert(fallow_types::flag_set!(BindingReferenceFlags {
            HAS_REFERENCES: true,
            HAS_TYPE_REFERENCES: reference.is_type(),
            HAS_VALUE_REFERENCES: reference.is_value(),
        }));
    }
}

/// Aggregate references for every wanted import or require binding name in one
/// pass over `scoping.symbol_ids()`, including namespace and ambient-module
/// scopes. Duplicate spellings fail closed: any live binding keeps the shared
/// edge classified instead of declaring it unused.
pub(super) fn collect_binding_reference_usage<'a>(
    semantic: &oxc_semantic::Semantic<'_>,
    imports: &'a [ImportInfo],
    require_namespace_bindings: &'a [String],
) -> rustc_hash::FxHashMap<&'a str, BindingReferenceFlags> {
    let mut usage: rustc_hash::FxHashMap<&'a str, BindingReferenceFlags> =
        rustc_hash::FxHashMap::default();
    for import in imports {
        if !import.local_name().is_empty() {
            usage.entry(import.local_name()).or_default();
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
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    for symbol_id in scoping.symbol_ids() {
        let Some(flags) = usage.get_mut(scoping.symbol_name(symbol_id)) else {
            continue;
        };
        flags.insert(BindingReferenceFlags::FOUND);
        for reference in scoping.get_resolved_references(symbol_id) {
            record_binding_reference(scoping, nodes, reference, flags);
        }
    }
    let unresolved = scoping.root_unresolved_references();
    if unresolved.is_empty() {
        return usage;
    }
    for (name, flags) in &mut usage {
        if !flags.contains(BindingReferenceFlags::FOUND) {
            continue;
        }
        let Some(reference_ids) = unresolved.get(*name) else {
            continue;
        };
        for reference_id in reference_ids {
            flags.record(scoping.get_reference(*reference_id));
            flags.insert(BindingReferenceFlags::HAS_NON_EXPORT_SPECIFIER_REFERENCES);
            flags.insert(BindingReferenceFlags::HAS_NON_JSX_TAG_REFERENCES);
        }
    }
    usage
}

fn record_binding_reference(
    scoping: &oxc_semantic::Scoping,
    nodes: &oxc_semantic::AstNodes<'_>,
    reference: &oxc_semantic::Reference,
    flags: &mut BindingReferenceFlags,
) {
    flags.record(reference);
    if is_import_alias_reference(nodes, reference.node_id()) {
        flags.insert(BindingReferenceFlags::HAS_TYPE_REFERENCES);
    }
    if !matches!(
        nodes.parent_kind(reference.node_id()),
        AstKind::ExportSpecifier(_)
    ) {
        flags.insert(BindingReferenceFlags::HAS_NON_EXPORT_SPECIFIER_REFERENCES);
    }
    if is_jsx_tag_reference(nodes, reference.node_id()) {
        flags.insert(BindingReferenceFlags::HAS_JSX_TAG_REFERENCES);
        if jsx_element_props_are_inspected(scoping, nodes, reference.node_id()) {
            flags.insert(BindingReferenceFlags::HAS_NON_JSX_TAG_REFERENCES);
        }
    } else {
        flags.insert(BindingReferenceFlags::HAS_NON_JSX_TAG_REFERENCES);
    }
}

/// Whether a JSX tag reference constructs an element whose `.props` are
/// inspected by the caller (for example `const el = <Card />; el.props.tone`
/// or `cloneElement(el, ...)`).
fn jsx_element_props_are_inspected(
    scoping: &oxc_semantic::Scoping,
    nodes: &oxc_semantic::AstNodes<'_>,
    reference: oxc_semantic::NodeId,
) -> bool {
    let mut opening_id = None;
    for ancestor in nodes.ancestors(reference) {
        match ancestor.kind() {
            AstKind::JSXMemberExpression(_) => {}
            AstKind::JSXOpeningElement(_) => {
                opening_id = Some(ancestor.id());
                break;
            }
            _ => return false,
        }
    }
    let Some(opening_id) = opening_id else {
        return false;
    };
    let jsx_element_id = nodes.parent_id(opening_id);
    if !matches!(nodes.kind(jsx_element_id), AstKind::JSXElement(_)) {
        return false;
    }
    if expr_props_or_clone_used(nodes, jsx_element_id) {
        return true;
    }
    let parent_id = unwrap_transparent_parent(nodes, jsx_element_id);
    if let AstKind::VariableDeclarator(decl) = nodes.kind(parent_id)
        && let oxc_ast::ast::BindingPattern::BindingIdentifier(ident) = &decl.id
        && let Some(symbol_id) = ident.symbol_id.get()
    {
        return scoping
            .get_resolved_references(symbol_id)
            .any(|el_ref| expr_props_or_clone_used(nodes, el_ref.node_id()));
    }
    false
}

/// Walk past parentheses and TypeScript type-assertion wrappers around `node_id`
/// and return the first enclosing non-wrapper node id.
fn unwrap_transparent_parent(
    nodes: &oxc_semantic::AstNodes<'_>,
    mut node_id: oxc_semantic::NodeId,
) -> oxc_semantic::NodeId {
    loop {
        let parent_id = nodes.parent_id(node_id);
        if parent_id == node_id {
            return node_id;
        }
        match nodes.kind(parent_id) {
            AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_) => {
                node_id = parent_id;
            }
            _ => return parent_id,
        }
    }
}

/// Whether `expr_id` is read via `.props` / `["props"]`, destructured for
/// `props`, or passed to `cloneElement(...)` / `React.cloneElement(...)`.
fn expr_props_or_clone_used(
    nodes: &oxc_semantic::AstNodes<'_>,
    expr_id: oxc_semantic::NodeId,
) -> bool {
    let parent_id = unwrap_transparent_parent(nodes, expr_id);
    match nodes.kind(parent_id) {
        AstKind::StaticMemberExpression(member) => member.property.name == "props",
        AstKind::ComputedMemberExpression(member) => {
            matches!(
                &member.expression,
                oxc_ast::ast::Expression::StringLiteral(lit) if lit.value == "props"
            )
        }
        AstKind::CallExpression(call) => is_clone_element_callee(&call.callee),
        AstKind::VariableDeclarator(decl) => {
            if let oxc_ast::ast::BindingPattern::ObjectPattern(obj) = &decl.id {
                obj.properties
                    .iter()
                    .any(|prop| prop.key.is_specific_static_name("props"))
            } else {
                false
            }
        }
        _ => false,
    }
}

fn is_clone_element_callee(callee: &oxc_ast::ast::Expression<'_>) -> bool {
    match callee.without_parentheses() {
        oxc_ast::ast::Expression::Identifier(id) => id.name == "cloneElement",
        oxc_ast::ast::Expression::StaticMemberExpression(member) => {
            member.property.name == "cloneElement"
        }
        _ => false,
    }
}

/// Whether the reference is a JSX element tag name (`<Comp />` or `<NS.Comp />`).
fn is_jsx_tag_reference(
    nodes: &oxc_semantic::AstNodes<'_>,
    reference: oxc_semantic::NodeId,
) -> bool {
    let mut parents = nodes.ancestor_kinds(reference);
    matches!(
        parents.find(|kind| !matches!(kind, AstKind::JSXMemberExpression(_))),
        Some(AstKind::JSXOpeningElement(_) | AstKind::JSXClosingElement(_))
    )
}

/// Whether the reference is the root of `import T = ns.T`. The semantic model
/// marks it as a value reference, but the alias also names a type.
fn is_import_alias_reference(
    nodes: &oxc_semantic::AstNodes<'_>,
    reference: oxc_semantic::NodeId,
) -> bool {
    let mut parents = nodes.ancestor_kinds(reference);
    matches!(parents.next(), Some(AstKind::TSQualifiedName(_)))
        && matches!(
            parents.find(|kind| !matches!(kind, AstKind::TSQualifiedName(_))),
            Some(AstKind::TSImportEqualsDeclaration(_))
        )
}

/// The import bindings whose every reference is a JSX tag name (`<Comp />` or
/// `<NS.Comp />`). A template that reads the binding excludes it.
pub(super) fn jsx_tag_only_bindings(
    imports: &[ImportInfo],
    binding_usage: &rustc_hash::FxHashMap<&str, BindingReferenceFlags>,
    template_used: &rustc_hash::FxHashSet<String>,
) -> Vec<String> {
    let mut names: Vec<String> = imports
        .iter()
        .filter(|import| {
            binding_usage.get(import.local_name()).is_some_and(|flags| {
                flags.contains(BindingReferenceFlags::FOUND)
                    && flags.contains(BindingReferenceFlags::HAS_JSX_TAG_REFERENCES)
                    && !flags.contains(BindingReferenceFlags::HAS_NON_JSX_TAG_REFERENCES)
            }) && !template_used.contains(import.local_name())
        })
        .map(|import| import.local_name().to_owned())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The import bindings whose every reference is the local name of an
/// `export { x }` specifier. A template that reads the binding excludes it.
pub(super) fn export_specifier_only_bindings(
    imports: &[ImportInfo],
    binding_usage: &rustc_hash::FxHashMap<&str, BindingReferenceFlags>,
    template_used: &rustc_hash::FxHashSet<String>,
) -> Vec<String> {
    imports
        .iter()
        .filter(|import| {
            binding_usage.get(import.local_name()).is_some_and(|flags| {
                flags.contains(BindingReferenceFlags::FOUND)
                    && flags.contains(BindingReferenceFlags::HAS_REFERENCES)
                    && !flags.contains(BindingReferenceFlags::HAS_NON_EXPORT_SPECIFIER_REFERENCES)
            }) && !template_used.contains(import.local_name())
        })
        .map(|import| import.local_name().to_owned())
        .collect()
}

/// Append a `ForwardOnlyImportBinding` fact for each import binding that the
/// module only re-exports.
///
/// `export_specifier_only` holds the bindings whose every reference is a
/// local `export { x }` specifier. A binding qualifies when the extractor
/// recorded a re-export of the same import, so the graph still reaches the
/// source export through the re-export edge.
pub(super) fn append_forward_only_import_binding_facts(
    info: &mut crate::ModuleInfo,
    export_specifier_only: &[String],
) {
    use fallow_types::extract::{ForwardOnlyImportBindingFact, ImportedName, SemanticFact};

    if export_specifier_only.is_empty() || info.re_exports.is_empty() {
        return;
    }
    let forwarded: rustc_hash::FxHashSet<(&str, &str)> = info
        .re_exports
        .iter()
        .map(|re_export| (re_export.source.as_str(), re_export.imported_name.as_str()))
        .collect();
    let names: rustc_hash::FxHashSet<&str> =
        export_specifier_only.iter().map(String::as_str).collect();
    let mut seen = rustc_hash::FxHashSet::default();
    let mut duplicated = rustc_hash::FxHashSet::default();
    for import in &info.imports {
        if names.contains(import.local_name()) && !seen.insert(import.local_name()) {
            duplicated.insert(import.local_name());
        }
    }
    let facts: Vec<SemanticFact> = info
        .imports
        .iter()
        .filter(|import| {
            names.contains(import.local_name()) && !duplicated.contains(import.local_name())
        })
        .filter_map(|import| {
            let imported_name = match import.imported_name() {
                ImportedName::Named(name) => name,
                ImportedName::Default => "default",
                ImportedName::Namespace | ImportedName::SideEffect => return None,
            };
            forwarded
                .contains(&(import.source.as_str(), imported_name))
                .then(|| {
                    SemanticFact::ForwardOnlyImportBinding(ForwardOnlyImportBindingFact {
                        local_name: import.local_name().to_owned(),
                    })
                })
        })
        .collect();
    if !facts.is_empty() {
        info.semantic_facts = info.semantic_facts.iter().cloned().chain(facts).collect();
    }
}

/// The facts that the proof type scope check reads: the candidate spans
/// that no binding declares, and the value wrapper names of the top-level
/// bindings of an SFC script block. A program without proof type name roots
/// and outside an SFC computes neither.
pub(super) fn proof_scope_facts(
    semantic: &oxc_semantic::Semantic<'_>,
    candidates: &SemanticReferenceCandidates<'_>,
) -> (rustc_hash::FxHashSet<Span>, Vec<&'static str>) {
    let unresolved = if candidates.flags.contains(CandidateFlags::PROOF_ROOTS) {
        unresolved_reference_spans(semantic, candidates.module_bindings)
    } else {
        rustc_hash::FxHashSet::default()
    };
    let wrappers = if candidates.flags.contains(CandidateFlags::BLOCK_WRAPPERS) {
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

/// The callee-use sites whose root identifier resolves to a declared binding
/// that hides a value import with the same name (issue #6108).
#[derive(Clone, Copy)]
pub(super) struct CalleeUseScope<'a> {
    pub(super) uses: &'a [fallow_types::extract::CalleeUse],
    /// `(site start, root start)` of each site that does not start with its
    /// root identifier.
    pub(super) root_starts: &'a [(u32, u32)],
    /// Whether the program is a script block of a component file with more
    /// than one script block. Another block of the file can then import a
    /// name that a binding of this block hides.
    pub(super) sfc_block: bool,
}

/// The callee-use sites whose root identifier resolves to a declared binding
/// that is not an import, while an import has the same name.
///
/// A site is a candidate when an import of this program binds its leading
/// identifier and the root is not a reference of that import. In a script
/// block of a component file, a leading identifier that no import of the
/// block binds is also a candidate, because another block can import it.
/// Most modules have no candidate, so the scan of the other symbols with the
/// name runs only for a candidate.
pub(super) fn local_callee_use_sites(
    semantic: &oxc_semantic::Semantic<'_>,
    imports: &[ImportInfo],
    scope: &CalleeUseScope<'_>,
) -> rustc_hash::FxHashSet<u32> {
    let value_imports: rustc_hash::FxHashSet<&str> = imports
        .iter()
        .filter(|import| !import.is_type_only)
        .map(|import| import.local_name())
        .collect();
    if scope.uses.is_empty() || (value_imports.is_empty() && !scope.sfc_block) {
        return rustc_hash::FxHashSet::default();
    }
    let root_starts: rustc_hash::FxHashMap<u32, u32> = scope.root_starts.iter().copied().collect();
    // The reference starts of the import that binds a leading identifier,
    // or `None` when no import of this program binds it.
    let mut import_references: rustc_hash::FxHashMap<&str, Option<rustc_hash::FxHashSet<u32>>> =
        rustc_hash::FxHashMap::default();
    // The root identifier start of each candidate site, and the site start.
    let mut candidates: rustc_hash::FxHashMap<u32, u32> = rustc_hash::FxHashMap::default();
    let mut names: rustc_hash::FxHashSet<&str> = rustc_hash::FxHashSet::default();
    for callee in scope.uses {
        let head = callee
            .callee_path
            .split_once('.')
            .map_or(callee.callee_path.as_str(), |(head, _)| head);
        if head == "this" {
            continue;
        }
        let references = import_references.entry(head).or_insert_with(|| {
            value_imports
                .contains(head)
                .then(|| import_reference_starts(semantic, head))
                .flatten()
        });
        if references.is_none() && (!scope.sfc_block || value_imports.contains(head)) {
            continue;
        }
        for &site in &callee.span_starts {
            let root = root_starts.get(&site).copied().unwrap_or(site);
            if references
                .as_ref()
                .is_none_or(|references| !references.contains(&root))
            {
                candidates.insert(root, site);
                names.insert(head);
            }
        }
    }
    local_candidate_sites(semantic, &names, &candidates)
}

/// The reference starts of the module-scope import binding named `name`, or
/// `None` when no import of this program declares it.
fn import_reference_starts(
    semantic: &oxc_semantic::Semantic<'_>,
    name: &str,
) -> Option<rustc_hash::FxHashSet<u32>> {
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    let symbol = scoping.get_binding(scoping.root_scope_id(), oxc_str::Ident::from(name))?;
    binds_import(semantic, symbol).then(|| {
        scoping
            .get_resolved_references(symbol)
            .filter_map(|reference| match nodes.kind(reference.node_id()) {
                AstKind::IdentifierReference(identifier) => Some(identifier.span.start),
                _ => None,
            })
            .collect()
    })
}

/// The sites of the candidates whose root resolves to a declared binding
/// with one of `names` that is not an import. `candidates` maps a root
/// identifier start to its site start.
fn local_candidate_sites(
    semantic: &oxc_semantic::Semantic<'_>,
    names: &rustc_hash::FxHashSet<&str>,
    candidates: &rustc_hash::FxHashMap<u32, u32>,
) -> rustc_hash::FxHashSet<u32> {
    let mut local = rustc_hash::FxHashSet::default();
    if candidates.is_empty() {
        return local;
    }
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    for symbol in scoping.symbol_ids() {
        if !names.contains(scoping.symbol_name(symbol)) || binds_import(semantic, symbol) {
            continue;
        }
        for reference in scoping.get_resolved_references(symbol) {
            if let AstKind::IdentifierReference(identifier) = nodes.kind(reference.node_id())
                && let Some(&site) = candidates.get(&identifier.span.start)
            {
                local.insert(site);
            }
        }
    }
    local
}
