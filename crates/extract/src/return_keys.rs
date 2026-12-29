//! Object literals and reads that qualify for `unused-return-key`.
//! A loader can tolerate a discarded result or an identity test. This rule
//! needs each use to identify a property, so it checks the use separately.

use fallow_types::extract::{ReturnKey, ReturnKeyRead, ReturnKeyReads};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, Expression, Function, ObjectExpression, ObjectPropertyKind, ThisExpression,
    VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{operator::UnaryOperator, scope::ScopeFlags};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Candidate, FunctionShape, unwrap_transparent, unwrap_upward};
use crate::js_text::{JsText, static_name_text};

/// Only a single value return can describe the result of every call.
pub(super) enum Returned {
    None,
    Object(NodeId),
    Other,
}

impl Returned {
    pub(super) fn record(&mut self, value: &Expression<'_>) {
        *self = match (&*self, untyped(value)) {
            (Self::None, Some(Expression::ObjectExpression(object))) => {
                Self::Object(object.node_id.get())
            }
            _ => Self::Other,
        };
    }

    pub(super) fn keys(
        &self,
        semantic: &Semantic<'_>,
        candidate: &Candidate<'_, '_>,
        symbol: SymbolId,
    ) -> Vec<ReturnKey> {
        let Self::Object(id) = self else {
            return Vec::new();
        };
        let typed = match candidate.shape {
            FunctionShape::Function(function) => function.return_type.is_some(),
            FunctionShape::Arrow(arrow) => arrow.return_type.is_some(),
        };
        let nodes = semantic.nodes();
        let declaration = nodes.kind(semantic.scoping().symbol_declaration(symbol));
        if typed
            || matches!(declaration, AstKind::VariableDeclarator(var) if var.type_annotation.is_some() || var.init.as_ref().is_some_and(|init| untyped(init).is_none()))
        {
            return Vec::new();
        }
        let AstKind::ObjectExpression(object) = nodes.kind(*id) else {
            return Vec::new();
        };
        object_keys(semantic, object).unwrap_or_default()
    }
}

/// A type assertion or constraint can require a key. An `as const`
/// assertion only preserves the literal types of the properties.
fn untyped<'s, 'a>(value: &'s Expression<'a>) -> Option<&'s Expression<'a>> {
    let mut value = value;
    loop {
        value = match value.without_parentheses() {
            Expression::TSAsExpression(cast) if cast.type_annotation.is_const_type_reference() => {
                &cast.expression
            }
            Expression::TSTypeAssertion(cast) if cast.type_annotation.is_const_type_reference() => {
                &cast.expression
            }
            Expression::TSAsExpression(_)
            | Expression::TSTypeAssertion(_)
            | Expression::TSSatisfiesExpression(_) => return None,
            Expression::TSNonNullExpression(assertion) => &assertion.expression,
            other => return Some(other),
        };
    }
}

fn object_keys<'a>(
    semantic: &Semantic<'a>,
    object: &ObjectExpression<'a>,
) -> Option<Vec<ReturnKey>> {
    if object.properties.len() < 2 {
        return None;
    }
    let mut keys = Vec::with_capacity(object.properties.len());
    let mut methods = MethodReads {
        nodes: semantic.nodes(),
        names: Some(FxHashMap::default()),
    };
    let mut seen = FxHashSet::default();
    for property in &object.properties {
        let (key, opaque_method) = match property {
            ObjectPropertyKind::SpreadProperty(_) => return None,
            ObjectPropertyKind::MethodProperty(property) => {
                walk::walk_function(&mut methods, &property.value, ScopeFlags::Function);
                (&property.key, false)
            }
            ObjectPropertyKind::ObjectProperty(property) => {
                (&property.key, !methods.inspect(semantic, &property.value))
            }
        };
        let name = static_name_text(key.literal_name()?);
        // A prototype setter does not define a property. A thenable can
        // change the value that an async caller receives.
        if matches!(name.as_ref(), "__proto__" | "then") || !seen.insert(name.clone()) {
            return None;
        }
        let token = key.span().source_text(semantic.source_text());
        keys.push(ReturnKey {
            spelling: (token != name.as_ref()).then(|| token.into()),
            opaque_method,
            name: name.into_owned(),
            span_start: key.span().start,
            read_by_method: false,
        });
    }
    let names = methods.names?;
    for key in &mut keys {
        if let Some(invokes) = names.get(&key.name) {
            if key.opaque_method && *invokes {
                return None;
            }
            key.read_by_method = true;
        }
    }
    Some(keys)
}

struct MethodReads<'s, 'a> {
    nodes: &'s AstNodes<'a>,
    names: Option<FxHashMap<String, bool>>,
}

impl<'a> MethodReads<'_, 'a> {
    /// Follow each possible method value. Arrows retain their original receiver.
    /// A caller can read an opaque value, but a call can expose the whole object.
    fn inspect(&mut self, semantic: &Semantic<'a>, value: &Expression<'a>) -> bool {
        let scoping = semantic.scoping();
        let mut pending = vec![value];
        let mut visited = FxHashSet::default();
        while let Some(value) = pending.pop() {
            match unwrap_transparent(value) {
                Expression::FunctionExpression(function) => {
                    walk::walk_function(self, function, ScopeFlags::Function);
                }
                Expression::ArrowFunctionExpression(_) => {}
                Expression::ConditionalExpression(cond) => {
                    pending.extend([&cond.consequent, &cond.alternate]);
                }
                Expression::LogicalExpression(logical) => {
                    pending.extend([&logical.left, &logical.right]);
                }
                Expression::Identifier(id) => {
                    let Some(symbol) = id
                        .reference_id
                        .get()
                        .and_then(|id| scoping.get_reference(id).symbol_id())
                    else {
                        return false;
                    };
                    if !visited.insert(symbol) {
                        continue;
                    }
                    if scoping.symbol_is_mutated(symbol)
                        || scoping.symbol_declarations(symbol).nth(1).is_some()
                    {
                        return false;
                    }
                    match self.nodes.kind(scoping.symbol_declaration(symbol)) {
                        AstKind::Function(function) => {
                            walk::walk_function(self, function, ScopeFlags::Function);
                        }
                        AstKind::VariableDeclarator(var) if let Some(init) = &var.init => {
                            pending.push(init);
                        }
                        _ => return false,
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl<'a> Visit<'a> for MethodReads<'_, 'a> {
    // Nested arrows share the receiver. Ordinary nested functions have their own.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class(&mut self, class: &oxc_ast::ast::Class<'a>) {
        super::visit_class_outer(self, class);
    }

    fn visit_this_expression(&mut self, expr: &ThisExpression) {
        let (node, span) = unwrap_upward(self.nodes, expr.node_id.get(), expr.span);
        if let Some(keys) = property_reads(self.nodes, node, span) {
            if let Some(names) = &mut self.names {
                for read in keys {
                    *names.entry(read.name).or_default() |= read.invokes;
                }
            }
        } else {
            // A dynamic read or a copy of the receiver can use any key.
            self.names = None;
        }
    }
}

/// Follow a call through an optional `await` and one immutable local binding.
pub fn reads(semantic: &Semantic<'_>, call: NodeId) -> Option<ReturnKeyReads> {
    let nodes = semantic.nodes();
    let (node, span, awaited) = through_await(nodes, call);
    let parent = nodes.parent_id(node);
    if let AstKind::VariableDeclarator(var) = nodes.kind(parent)
        && var.init.as_ref().map(GetSpan::span) == Some(span)
        && let BindingPattern::BindingIdentifier(binding) = &var.id
    {
        let declaration = nodes.parent_id(parent);
        if !matches!(nodes.kind(declaration), AstKind::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Const)
            || matches!(
                nodes.parent_kind(declaration),
                AstKind::ExportDeclaration(_) | AstKind::ExportNamedDeclaration(_)
            )
        {
            return None;
        }
        let mut reads = ReturnKeyReads::default();
        for reference in semantic
            .scoping()
            .get_resolved_references(binding.symbol_id.get()?)
        {
            if !reference.is_value() {
                continue;
            }
            if reference.is_write()
                || !matches!(
                    nodes.kind(reference.node_id()),
                    AstKind::IdentifierReference(_)
                )
            {
                return None;
            }
            let (use_id, use_span, local_await) = through_await(nodes, reference.node_id());
            reads.requires_sync |= !awaited && !local_await;
            reads.names.extend(property_reads(nodes, use_id, use_span)?);
        }
        return (!reads.names.is_empty()).then_some(reads);
    }
    Some(ReturnKeyReads {
        names: property_reads(nodes, node, span)?,
        requires_sync: !awaited,
    })
}

fn through_await(nodes: &AstNodes<'_>, node: NodeId) -> (NodeId, Span, bool) {
    let (node, span) = unwrap_upward(nodes, node, nodes.kind(node).span());
    let parent = nodes.parent_id(node);
    if let AstKind::AwaitExpression(expr) = nodes.kind(parent) {
        let (outer, span) = unwrap_upward(nodes, parent, expr.span);
        (outer, span, true)
    } else {
        (node, span, false)
    }
}

fn property_reads(nodes: &AstNodes<'_>, node: NodeId, span: Span) -> Option<Vec<ReturnKeyRead>> {
    let parent = nodes.parent_id(node);
    let name = match nodes.kind(parent) {
        AstKind::StaticMemberExpression(member) if member.object.span() == span => {
            member.property.name.to_string()
        }
        AstKind::ComputedMemberExpression(member) if member.object.span() == span => {
            let Expression::StringLiteral(key) = unwrap_transparent(&member.expression) else {
                return None;
            };
            key.value.text().into_owned()
        }
        AstKind::VariableDeclarator(var) if var.init.as_ref().map(GetSpan::span) == Some(span) => {
            let BindingPattern::ObjectPattern(pattern) = &var.id else {
                return None;
            };
            if pattern.rest.is_some() {
                return None;
            }
            return pattern
                .properties
                .iter()
                .map(|property| {
                    Some(ReturnKeyRead {
                        name: static_name_text(property.key.literal_name()?).into_owned(),
                        invokes: false,
                    })
                })
                .collect();
        }
        _ => return None,
    };
    let (outer, span) = unwrap_upward(nodes, parent, nodes.kind(parent).span());
    let invokes = match nodes.parent_kind(outer) {
        AstKind::CallExpression(call) => call.callee.span() == span,
        AstKind::TaggedTemplateExpression(tagged) => tagged.tag.span() == span,
        _ => false,
    };
    (!is_write(nodes, parent)).then(|| vec![ReturnKeyRead { name, invokes }])
}

fn is_write(nodes: &AstNodes<'_>, member: NodeId) -> bool {
    let (mut node, mut span) = unwrap_upward(nodes, member, nodes.kind(member).span());
    if let AstKind::ChainExpression(chain) = nodes.parent_kind(node) {
        (node, span) = unwrap_upward(nodes, nodes.parent_id(node), chain.span);
    }
    match nodes.parent_kind(node) {
        AstKind::AssignmentExpression(assign) => assign.left.span() == span,
        AstKind::ForInStatement(stmt) => stmt.left.span() == span,
        AstKind::ForOfStatement(stmt) => stmt.left.span() == span,
        AstKind::UnaryExpression(expr) => expr.operator == UnaryOperator::Delete,
        AstKind::UpdateExpression(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetPropertyProperty(_)
        | AstKind::AssignmentTargetRest(_)
        | AstKind::AssignmentTargetWithDefault(_) => true,
        _ => false,
    }
}
