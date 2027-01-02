//! Run-time uses of Angular component classes.
//!
//! `imports`, `declarations` and `exports` of Angular metadata only register a
//! class. They do not render it. Each other value reference, for example
//! `dialog.open(MyDialog)`, can render the class without a selector in a
//! template. The `unrendered-component` rule reads these facts.

use fallow_types::extract::ImportInfo;
use oxc_ast::AstKind;
use oxc_ast::ast::{CallExpression, Class, Decorator, Expression, VariableDeclarationKind};
use oxc_semantic::{NodeId, Semantic, SymbolId};
use oxc_span::GetSpan;

/// The number of `const` lists that one reference can pass through, for
/// example `const ALL = [...FORMS]`. A longer chain counts as a run-time use.
const MAX_LIST_DEPTH: u8 = 4;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct AngularValueUses {
    /// Local names of value imports without a run-time use, sorted.
    pub metadata_only_imports: Vec<String>,
    /// Start offsets of the component classes that this module uses at run time.
    pub used_component_starts: Vec<u32>,
}

/// Collect the facts of a module that imports `@angular/core`. Another module
/// has no Angular metadata, so each value import counts as a run-time use.
pub fn collect(semantic: &Semantic<'_>, imports: &[ImportInfo]) -> AngularValueUses {
    if !imports
        .iter()
        .any(|import| import.source == "@angular/core" && !import.is_type_only)
    {
        return AngularValueUses::default();
    }
    let mut metadata_only_imports: Vec<String> = imports
        .iter()
        .filter(|import| {
            crate::binding_references::admitted_import_symbol(semantic, import)
                .is_some_and(|symbol| !has_runtime_use(semantic, symbol, MAX_LIST_DEPTH))
        })
        .map(|import| import.local_name().to_owned())
        .collect();
    metadata_only_imports.sort_unstable();
    AngularValueUses {
        metadata_only_imports,
        used_component_starts: used_component_starts(semantic),
    }
}

fn used_component_starts(semantic: &Semantic<'_>) -> Vec<u32> {
    let scoping = semantic.scoping();
    scoping
        .symbol_ids()
        .filter(|symbol| scoping.symbol_flags(*symbol).is_class())
        .filter_map(|symbol| {
            let AstKind::Class(class) = semantic.nodes().kind(scoping.symbol_declaration(symbol))
            else {
                return None;
            };
            (is_component(class) && component_has_runtime_use(semantic, symbol, class))
                .then_some(class.span.start)
        })
        .collect()
}

fn is_component(class: &Class<'_>) -> bool {
    class
        .decorators
        .iter()
        .any(|decorator| metadata_call(decorator).is_some_and(|name| name == "Component"))
}

/// An export does not use the class: the graph follows the importers. A
/// component that names itself in its own metadata, for example as a
/// `useExisting` provider, does not use itself.
fn component_has_runtime_use(semantic: &Semantic<'_>, symbol: SymbolId, class: &Class<'_>) -> bool {
    let nodes = semantic.nodes();
    semantic
        .scoping()
        .get_resolved_references(symbol)
        .filter(|reference| reference.is_value())
        .map(oxc_semantic::Reference::node_id)
        .any(|node| {
            let span = nodes.kind(node).span();
            !matches!(
                nodes.parent_kind(node),
                AstKind::ExportSpecifier(_) | AstKind::ExportDefaultDeclaration(_)
            ) && !class
                .decorators
                .iter()
                .any(|decorator| decorator.span.contains_inclusive(span))
                && !only_registers(semantic, node, MAX_LIST_DEPTH)
        })
}

fn has_runtime_use(semantic: &Semantic<'_>, symbol: SymbolId, list_depth: u8) -> bool {
    semantic
        .scoping()
        .get_resolved_references(symbol)
        .any(|reference| {
            reference.is_value() && !only_registers(semantic, reference.node_id(), list_depth)
        })
}

/// Whether the reference at `node` only puts the class in `imports`,
/// `declarations` or `exports` of Angular metadata, directly or through a
/// local `const` list. An argument of a call in that metadata, for example
/// `ToastModule.forRoot({ toast: MyToast })`, is a run-time use.
fn only_registers(semantic: &Semantic<'_>, node: NodeId, list_depth: u8) -> bool {
    let nodes = semantic.nodes();
    let mut current = node;
    loop {
        let parent = nodes.parent_id(current);
        match nodes.kind(parent) {
            AstKind::ArrayExpression(_)
            | AstKind::SpreadElement(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::ParenthesizedExpression(_)
            | AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::FunctionBody(_)
            | AstKind::ExpressionStatement(_) => {}
            AstKind::CallExpression(call) if is_forward_ref(call) => {}
            AstKind::ObjectProperty(property) => {
                return property.key.static_name().is_some_and(|key| {
                    matches!(key.as_str(), Some("imports" | "declarations" | "exports"))
                }) && is_metadata_object(semantic, nodes.parent_id(parent));
            }
            AstKind::VariableDeclarator(declarator) => {
                let Some(list) = declarator.id.get_binding_identifier() else {
                    return false;
                };
                let declaration = nodes.parent_id(parent);
                return list_depth > 0
                    && matches!(
                        nodes.kind(declaration),
                        AstKind::VariableDeclaration(statement)
                            if statement.kind == VariableDeclarationKind::Const
                    )
                    && !matches!(
                        nodes.parent_kind(declaration),
                        AstKind::ExportDeclaration(_)
                    )
                    && list
                        .symbol_id
                        .get()
                        .is_some_and(|symbol| !has_runtime_use(semantic, symbol, list_depth - 1));
            }
            _ => return false,
        }
        current = parent;
    }
}

fn is_forward_ref(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::Identifier(callee) if callee.name == "forwardRef")
}

/// Whether the object at `node` is the argument of an Angular class decorator.
fn is_metadata_object(semantic: &Semantic<'_>, node: NodeId) -> bool {
    let nodes = semantic.nodes();
    let call = nodes.parent_id(node);
    matches!(nodes.parent_kind(call), AstKind::Decorator(decorator)
        if decorator.expression.span() == nodes.kind(call).span()
            && metadata_call(decorator).is_some())
}

/// The name of the Angular class decorator that `decorator` calls.
fn metadata_call<'a>(decorator: &'a Decorator<'_>) -> Option<&'a str> {
    let Expression::CallExpression(call) = &decorator.expression else {
        return None;
    };
    let Expression::Identifier(callee) = &call.callee else {
        return None;
    };
    let name = callee.name.as_str();
    matches!(name, "Component" | "NgModule" | "Directive" | "Pipe").then_some(name)
}
