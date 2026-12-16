//! Svelte accessors that return a context value through a structural interface.

use fallow_types::extract::{ImportInfo, ImportedName, SvelteContextSite};
use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{NodeId, Semantic, SymbolId};

/// Only a call on an actual Svelte import can supply a context site. Keep
/// provider values module-local until the graph resolves the key's origin.
pub(super) fn collect(semantic: &Semantic<'_>, imports: &[ImportInfo]) -> Vec<SvelteContextSite> {
    let mut sites = Vec::new();
    let scoping = semantic.scoping();
    for import in imports {
        if import.source != "svelte" {
            continue;
        }
        let ImportedName::Named(api) = &import.imported_name else {
            continue;
        };
        if !matches!(api.as_str(), "getContext" | "setContext") {
            continue;
        }
        let Some(symbol) = crate::binding_references::admitted_import_symbol(semantic, import)
        else {
            continue;
        };
        for reference in scoping.get_resolved_references(symbol) {
            if let Some(site) = context_site(semantic, reference.node_id(), api) {
                sites.push(site);
            }
        }
    }
    sites
}

fn context_site(
    semantic: &Semantic<'_>,
    reference: NodeId,
    api: &str,
) -> Option<SvelteContextSite> {
    let nodes = semantic.nodes();
    let call_id = nodes.parent_id(reference);
    let AstKind::CallExpression(call) = nodes.kind(call_id) else {
        return None;
    };
    if !matches!(&call.callee, Expression::Identifier(id) if id.node_id.get() == reference) {
        return None;
    }
    let Argument::Identifier(key) = call.arguments.first()? else {
        return None;
    };
    let scoping = semantic.scoping();
    let key = scoping.symbol_name(root_symbol(semantic, key)?).to_string();
    if api == "setContext" {
        let class = provider(semantic, call).map(|id| scoping.symbol_name(id).to_string());
        Some(SvelteContextSite::Provider { key, class })
    } else {
        let name = accessor(semantic, call_id, call)?;
        Some(SvelteContextSite::Accessor { key, name })
    }
}

fn root_symbol(semantic: &Semantic<'_>, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    let scope = semantic.scoping();
    let symbol = scope.get_reference(id.reference_id.get()?).symbol_id()?;
    (scope.symbol_scope_id(symbol) == scope.root_scope_id() && !scope.symbol_is_mutated(symbol))
        .then_some(symbol)
}

fn type_symbol(semantic: &Semantic<'_>, ty: &TSType<'_>) -> Option<SymbolId> {
    let TSType::TSTypeReference(reference) = ty else {
        return None;
    };
    let TSTypeName::IdentifierReference(id) = &reference.type_name else {
        return None;
    };
    root_symbol(semantic, id)
}

fn provider(semantic: &Semantic<'_>, call: &CallExpression<'_>) -> Option<SymbolId> {
    let scope = semantic.scoping();
    match call.arguments.get(1)? {
        Argument::NewExpression(expr) => {
            let Expression::Identifier(id) = &expr.callee else {
                return None;
            };
            root_symbol(semantic, id)
        }
        Argument::Identifier(id) => {
            let symbol = scope.get_reference(id.reference_id.get()?).symbol_id()?;
            if scope.symbol_is_mutated(symbol) {
                return None;
            }
            let annotation = match semantic.nodes().kind(scope.symbol_declaration(symbol)) {
                AstKind::FormalParameter(param)
                    if matches!(param.pattern, BindingPattern::BindingIdentifier(_)) =>
                {
                    param.type_annotation.as_ref()?
                }
                AstKind::VariableDeclarator(decl)
                    if matches!(decl.id, BindingPattern::BindingIdentifier(_)) =>
                {
                    decl.type_annotation.as_ref()?
                }
                _ => return None,
            };
            type_symbol(semantic, &annotation.type_annotation)
        }
        _ => None,
    }
}

fn accessor(semantic: &Semantic<'_>, call: NodeId, expr: &CallExpression<'_>) -> Option<String> {
    let scope = semantic.scoping();
    let nodes = semantic.nodes();
    let ty = type_symbol(semantic, expr.type_arguments.as_ref()?.params.first()?)?;
    if !matches!(
        nodes.kind(scope.symbol_declaration(ty)),
        AstKind::TSInterfaceDeclaration(_)
    ) {
        return None;
    }
    let parent = nodes.parent_id(call);
    let owner = if matches!(nodes.kind(parent), AstKind::ReturnStatement(_)) {
        let body = nodes.parent_id(parent);
        if !matches!(nodes.kind(body), AstKind::FunctionBody(block) if block.statements.len() == 1)
        {
            return None;
        }
        nodes.parent_id(body)
    } else {
        parent
    };
    let binding = match nodes.kind(owner) {
        AstKind::Function(f) if !f.r#async && !f.generator && f.is_declaration() => {
            f.id.as_ref()?
        }
        AstKind::ArrowFunctionExpression(arrow) if !arrow.r#async => {
            let AstKind::VariableDeclarator(decl) = nodes.parent_kind(owner) else {
                return None;
            };
            decl.id.get_binding_identifier()?
        }
        _ => return None,
    };
    let symbol = binding.symbol_id.get()?;
    (scope.symbol_scope_id(symbol) == scope.root_scope_id() && !scope.symbol_is_mutated(symbol))
        .then(|| binding.name.to_string())
}
