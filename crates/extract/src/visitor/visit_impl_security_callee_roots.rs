//! The identifier root of each sink callee, for the scope check of the
//! semantic pass.
//!
//! A catalogue row with an import provenance compares the leading identifier
//! of the callee path with the local name of an import. A parameter, a local
//! `const` or a function of an inner scope can have the same name. The walk
//! records the identifier root of each call that captured a sink, and the
//! semantic pass marks the sinks whose root resolves to a declared binding
//! that is not an import (issue #6102).

use oxc_ast::ast::{ChainElement, Expression};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashSet;

use super::super::ModuleInfoExtractor;
use super::unwrap_static_expr;

/// The identifier root of the callee of one call that captured a sink.
pub struct SinkCalleeRoot {
    /// The span of the call or `new` expression, which is the span of each
    /// sink that the call captured.
    pub call: Span,
    /// The span of the identifier reference at the root of the callee.
    pub root: Span,
    /// The name of that identifier.
    pub name: String,
}

/// The identifier at the root of a static callee chain: `go` in `go(x)`,
/// `cp` in `cp.exec(x)`, in `cp?.exec(x)` and in `(0, go)(x)`. `None` for a
/// callee whose root is `this`, a call result or another expression.
fn callee_root_identifier<'e>(
    callee: &'e Expression<'e>,
) -> Option<&'e oxc_ast::ast::IdentifierReference<'e>> {
    // The canonical call admits the indirect call sequence only as the
    // outermost callee.
    let mut expr = match unwrap_static_expr(callee) {
        Expression::SequenceExpression(sequence) => sequence.expressions.last()?,
        _ => callee,
    };
    loop {
        crate::cost::walk_step();
        expr = match unwrap_static_expr(expr) {
            Expression::Identifier(ident) => return Some(ident),
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::ComputedMemberExpression(member) => &member.object,
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => &member.object,
                ChainElement::ComputedMemberExpression(member) => &member.object,
                ChainElement::TSNonNullExpression(non_null) => &non_null.expression,
                _ => return None,
            },
            _ => return None,
        };
    }
}

impl ModuleInfoExtractor {
    /// Record the identifier root of `callee` when the call at `call` added
    /// sinks after the index `sinks_before`.
    pub(super) fn record_sink_callee_root(
        &mut self,
        callee: &Expression<'_>,
        call: Span,
        sinks_before: usize,
    ) {
        if self.security_sinks.len() == sinks_before {
            return;
        }
        if let Some(root) = callee_root_identifier(callee) {
            self.sink_aliases.callee_roots.push(SinkCalleeRoot {
                call,
                root: root.span(),
                name: root.name.to_string(),
            });
        }
    }

    /// The callee roots that the semantic pass resolves. The roots of the
    /// sinks that the inert-callee pass dropped stay in the list, so a
    /// module without sinks gives none.
    pub fn sink_callee_roots(&self) -> &[SinkCalleeRoot] {
        if self.security_sinks.is_empty() {
            return &[];
        }
        &self.sink_aliases.callee_roots
    }

    /// Mark each sink of a call whose callee root is in `local`.
    pub fn mark_local_sink_callees(&mut self, local: &FxHashSet<Span>) {
        if local.is_empty() {
            return;
        }
        let calls: FxHashSet<Span> = self
            .sink_aliases
            .callee_roots
            .iter()
            .filter(|root| local.contains(&root.root))
            .map(|root| root.call)
            .collect();
        for sink in &mut self.security_sinks {
            if calls.contains(&sink.span()) {
                sink.callee_root_local = true;
            }
        }
    }
}
