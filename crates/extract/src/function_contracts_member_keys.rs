//! The option keys that a function reads as static properties of a named
//! parameter: `tint` in `options.tint`.
//!
//! The keys are complete only when each use of the parameter is such a read.
//! Each other use can read a key that the facts do not hold, or can set a key
//! that no caller passes, so it leaves the parameter with no keys.

use fallow_types::extract::OptionKeyFact;
use oxc_ast::AstKind;
use oxc_ast::ast::{BindingPattern, Expression, FormalParameter};
use oxc_semantic::{AstNodes, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;
use rustc_hash::FxHashMap;

use super::{return_keys, unwrap_transparent, unwrap_upward, values};
use crate::js_text::JsText as _;

/// The keys of an identifier parameter that the module never writes, in the
/// order of the first read.
pub fn member_keys(
    semantic: &Semantic<'_>,
    param: &FormalParameter<'_>,
    symbol: SymbolId,
) -> Vec<OptionKeyFact> {
    // A default other than `{}` can set a key that no caller passes.
    let has_open_default = param.initializer.as_deref().is_some_and(|default| {
        !matches!(
            unwrap_transparent(default),
            Expression::ObjectExpression(object) if object.properties.is_empty()
        )
    });
    if has_open_default || !matches!(param.pattern, BindingPattern::BindingIdentifier(_)) {
        return Vec::new();
    }
    collect(semantic, symbol).unwrap_or_default()
}

/// `None` when a use of the parameter is not a static property read.
fn collect(semantic: &Semantic<'_>, symbol: SymbolId) -> Option<Vec<OptionKeyFact>> {
    let nodes = semantic.nodes();
    let mut keys: Vec<OptionKeyFact> = Vec::new();
    let mut positions: FxHashMap<Box<str>, usize> = FxHashMap::default();
    for reference in semantic.scoping().get_resolved_references(symbol) {
        let node_id = reference.node_id();
        // `typeof options` in a type has no effect at run time.
        if matches!(nodes.parent_kind(node_id), AstKind::TSTypeQuery(_)) {
            continue;
        }
        let AstKind::IdentifierReference(identifier) = nodes.kind(node_id) else {
            return None;
        };
        let (object, object_span) = unwrap_upward(nodes, node_id, identifier.span);
        let read = property_read(nodes, object, object_span)?;
        if values::PROTOTYPE_KEYS.contains(&&*read.key) {
            return None;
        }
        if read.key.len() > values::MAX_KEY_BYTES {
            continue;
        }
        let condition_reads = u32::from(is_condition(nodes, read.outer));
        if let Some(&position) = positions.get(&read.key) {
            let known = &mut keys[position];
            known.span_start = known.span_start.min(read.span_start);
            known.condition_reads += condition_reads;
            continue;
        }
        positions.insert(read.key.clone(), keys.len());
        keys.push(OptionKeyFact {
            binding: read.key.clone(),
            key: read.key,
            span_start: read.span_start,
            has_default: false,
            condition_reads,
            written: false,
        });
    }
    keys.sort_by_key(|key| key.span_start);
    Some(keys)
}

/// One read of a static property.
pub(super) struct PropertyRead {
    pub(super) key: Box<str>,
    /// Start byte of the property name.
    span_start: u32,
    /// The expression around the member, past the end of an optional chain.
    outer: (NodeId, Span),
}

/// The property that the member around `object` reads.
pub(super) fn property_read(
    nodes: &AstNodes<'_>,
    object: NodeId,
    object_span: Span,
) -> Option<PropertyRead> {
    let member = nodes.parent_id(object);
    let (key, span_start): (Box<str>, u32) = match nodes.kind(member) {
        AstKind::StaticMemberExpression(access) if access.object.span() == object_span => (
            access.property.name.as_str().into(),
            access.property.span.start,
        ),
        AstKind::ComputedMemberExpression(access) if access.object.span() == object_span => {
            let Expression::StringLiteral(key) = unwrap_transparent(&access.expression) else {
                return None;
            };
            // The name starts after the quote.
            (key.value.text().into(), key.span.start + 1)
        }
        _ => return None,
    };
    let outer = return_keys::through_chain(nodes, member);
    let exposes_object = match nodes.parent_kind(outer.0) {
        // A call gives the object to the called function as `this`. A
        // decorator is a call too.
        AstKind::CallExpression(call) => call.callee.span() == outer.1,
        AstKind::TaggedTemplateExpression(tagged) => tagged.tag.span() == outer.1,
        // An angle-bracket assertion can hide a write or a call.
        AstKind::Decorator(_) | AstKind::TSTypeAssertion(_) => true,
        _ => return_keys::is_write(nodes, member),
    };
    // `options?.run()` holds the call inside the chain.
    let (inner, inner_span) = unwrap_upward(nodes, member, nodes.kind(member).span());
    let is_called = matches!(
        nodes.parent_kind(inner),
        AstKind::CallExpression(call) if call.callee.span() == inner_span
    );
    (!exposes_object && !is_called).then_some(PropertyRead {
        key,
        span_start,
        outer,
    })
}

/// `true` when the expression, or its negation, is the test of an `if`, a
/// `?:` or a loop.
fn is_condition(nodes: &AstNodes<'_>, (mut node, mut span): (NodeId, Span)) -> bool {
    loop {
        let parent = nodes.parent_id(node);
        let test = match nodes.kind(parent) {
            AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                (node, span) = unwrap_upward(nodes, parent, unary.span);
                continue;
            }
            AstKind::IfStatement(statement) => statement.test.span(),
            AstKind::ConditionalExpression(expression) => expression.test.span(),
            AstKind::WhileStatement(statement) => statement.test.span(),
            AstKind::DoWhileStatement(statement) => statement.test.span(),
            AstKind::ForStatement(statement) => match &statement.test {
                Some(test) => test.span(),
                None => return false,
            },
            _ => return false,
        };
        return test == span;
    }
}
