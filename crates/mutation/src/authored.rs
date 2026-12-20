//! Authored mutants: text edits that a person or a tool outside Fallow
//! writes, applied through the same mutation switch as the operator mutants.
//!
//! An authored edit replaces one byte region of the source. The switch needs
//! a host node that holds the region and that a switch can wrap without a
//! change of scope: an expression, or the statements of a function body or a
//! block (see `emit`). The mutated branch is the host text with the region
//! replaced and in parentheses.
//!
//! The host is the smallest such node whose patched text is a node of the
//! same kind in the parse of the patched source. Without that check, an edit
//! of `3` to `3 + 1` in `2 * 3` would run `2 * (3 + 1)`, not `2 * 3 + 1`.
//! With it, the host grows to `2 * 3`, and the active switch runs the program
//! of the patched source.
//!
//! A host never changes what the original branch does. The finder skips a
//! node where a wrap would change the meaning of the original code, also
//! inside parentheses and TypeScript wrappers (`as`, `satisfies`, `!`, `<T>`):
//!
//! - a member callee or a tag (`a.b()` and `(a.b)()` lose their `this`);
//! - the operand of `delete`, and an identifier operand of `typeof`;
//! - a direct `eval` callee, which would become an indirect `eval`;
//! - a member or a call on the spine of an optional chain, whose short
//!   circuit ends at a parenthesis;
//! - a function or class expression, whose name can come from its binding;
//! - the value of a shorthand property, and `super`.
//!
//! A region with no host, or whose host crosses an operator site, gives no
//! mutant. The caller then reports the edit as one that does not apply.

use std::collections::BTreeSet;

use oxc_ast::ast::{
    ArrowFunctionExpression, BlockStatement, CallExpression, ChainExpression, Expression, Function,
    FunctionBody, ObjectProperty, Program, Statement, StaticBlock, TaggedTemplateExpression,
    UnaryExpression, UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use xxhash_rust::xxh3::xxh3_64;

use crate::{FunctionRef, MutantId};

/// One authored edit for [`crate::MutationOptions::authored`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredEdit {
    /// The id that the author gives the edit. It is part of the mutant id.
    pub key: String,
    /// The original byte region that the edit replaces.
    pub region: (u32, u32),
    /// The text that replaces the region.
    pub replacement: String,
}

/// A node that a switch can wrap for an authored edit.
#[derive(Clone)]
pub struct Host {
    pub span: (u32, u32),
    /// True for a range of statements.
    pub statement: bool,
    pub function: Option<FunctionRef>,
}

/// The mutant id of an authored edit of `path`. The id hashes the path, the
/// key, the region, the original text of the region and the replacement, so
/// an edit with other text never reuses the cached result of an earlier one.
pub fn authored_mutant_id(path: &str, key: &str, original: &str, edit: &AuthoredEdit) -> MutantId {
    MutantId(format!("{:016x}", authored_hash(path, key, original, edit)))
}

pub fn authored_hash(path: &str, key: &str, original: &str, edit: &AuthoredEdit) -> u64 {
    let mut buffer =
        Vec::with_capacity(64 + path.len() + key.len() + original.len() + edit.replacement.len());
    for text in ["authored", path, key, original, edit.replacement.as_str()] {
        buffer.extend_from_slice(&(text.len() as u64).to_le_bytes());
        buffer.extend_from_slice(text.as_bytes());
    }
    buffer.extend_from_slice(&edit.region.0.to_le_bytes());
    buffer.extend_from_slice(&edit.region.1.to_le_bytes());
    xxh3_64(&buffer)
}

/// Each node of `program` that a switch can wrap, outer nodes first.
pub fn hosts(program: &Program<'_>) -> Vec<Host> {
    let mut finder = HostFinder {
        hosts: Vec::new(),
        frames: Vec::new(),
        protected: BTreeSet::new(),
        chain_depth: 0,
    };
    finder.visit_program(program);
    finder.hosts
}

/// The host of an edit of `region` to a text `delta` bytes longer: the
/// smallest host of `original` that holds the region and whose span, moved
/// by `delta`, is a host of the same kind in `patched`.
pub fn choose(
    original: &[Host],
    patched: &BTreeSet<((u32, u32), bool)>,
    region: (u32, u32),
    delta: i64,
) -> Option<Host> {
    original
        .iter()
        .filter(|host| host.span.0 <= region.0 && region.1 <= host.span.1)
        .filter(|host| {
            let end = i64::from(host.span.1) + delta;
            u32::try_from(end)
                .is_ok_and(|end| patched.contains(&((host.span.0, end), host.statement)))
        })
        .min_by_key(|host| (host.span.1 - host.span.0, !host.statement))
        .cloned()
}

struct HostFinder {
    hosts: Vec<Host>,
    frames: Vec<FunctionRef>,
    /// The spans of expressions that the finder must not offer.
    protected: BTreeSet<(u32, u32)>,
    /// The depth of optional chains around the current node.
    chain_depth: u32,
}

/// The expression inside parentheses and TypeScript wrappers, and the span
/// of each wrapper on the way.
fn unwrap<'e, 'a>(
    mut expression: &'e Expression<'a>,
    spans: &mut Vec<(u32, u32)>,
) -> &'e Expression<'a> {
    loop {
        let span = expression.span();
        spans.push((span.start, span.end));
        expression = match expression {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            Expression::TSInstantiationExpression(inner) => &inner.expression,
            _ => return expression,
        };
    }
}

impl HostFinder {
    fn offer(&mut self, span: (u32, u32), statement: bool) {
        self.hosts.push(Host {
            span,
            statement,
            function: self.frames.last().cloned(),
        });
    }

    fn offer_statements(&mut self, statements: &[Statement<'_>]) {
        if let (Some(first), Some(last)) = (statements.first(), statements.last()) {
            self.offer((first.span().start, last.span().end), true);
        }
    }

    /// Protects `expression` and each wrapper inside it when `keep` holds
    /// for the innermost expression.
    fn protect(&mut self, expression: &Expression<'_>, keep: impl Fn(&Expression<'_>) -> bool) {
        let mut spans = Vec::new();
        if keep(unwrap(expression, &mut spans)) {
            self.protected.extend(spans);
        }
    }
}

impl<'a> Visit<'a> for HostFinder {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        let span = it.span();
        let span = (span.start, span.end);
        let skipped = self.protected.contains(&span);
        let chain_spine = self.chain_depth > 0
            && (it.is_member_expression() || matches!(it, Expression::CallExpression(_)));
        let excluded = matches!(
            it,
            Expression::Super(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::ClassExpression(_)
        );
        if !skipped && !chain_spine && !excluded {
            self.offer(span, false);
        }
        oxc_ast_visit::walk::walk_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.protect(&it.callee, |inner| {
            inner.is_member_expression()
                || matches!(inner, Expression::Identifier(id) if id.name == "eval")
        });
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.protect(&it.tag, |_| true);
        oxc_ast_visit::walk::walk_tagged_template_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::Delete => self.protect(&it.argument, |_| true),
            UnaryOperator::Typeof => self.protect(&it.argument, |inner| {
                matches!(inner, Expression::Identifier(_))
            }),
            _ => {}
        }
        oxc_ast_visit::walk::walk_unary_expression(self, it);
    }

    fn visit_chain_expression(&mut self, it: &ChainExpression<'a>) {
        self.chain_depth += 1;
        oxc_ast_visit::walk::walk_chain_expression(self, it);
        self.chain_depth -= 1;
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        // The value of a shorthand property `{ a }` has the span of its key.
        // A switch there gives `{ (...) }`, which does not parse.
        if it.shorthand {
            return;
        }
        oxc_ast_visit::walk::walk_object_property(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.frames.push(FunctionRef {
            name: it.id.as_ref().map(|id| id.name.to_string()),
            span: (it.span.start, it.span.end),
        });
        let chain_depth = std::mem::take(&mut self.chain_depth);
        oxc_ast_visit::walk::walk_function(self, it, flags);
        self.chain_depth = chain_depth;
        self.frames.pop();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.frames.push(FunctionRef {
            name: None,
            span: (it.span.start, it.span.end),
        });
        // A function body starts a new chain context: its nodes are not on
        // the spine of a chain around the function.
        let chain_depth = std::mem::take(&mut self.chain_depth);
        oxc_ast_visit::walk::walk_arrow_function_expression(self, it);
        self.chain_depth = chain_depth;
        self.frames.pop();
    }

    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        self.offer_statements(&it.statements);
        oxc_ast_visit::walk::walk_function_body(self, it);
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.offer_statements(&it.body);
        oxc_ast_visit::walk::walk_block_statement(self, it);
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.offer_statements(&it.body);
        oxc_ast_visit::walk::walk_static_block(self, it);
    }
}
