//! Object literals and reads that qualify for `unused-return-key`.
//! A loader can tolerate a discarded result or an identity test. This rule
//! needs each use to identify a property, so it checks the use separately.

use std::cell::RefCell;
use std::rc::Rc;

use fallow_types::extract::{
    CallTarget, ImportInfo, ResultFlags, ReturnKey, ReturnKeyForward, ReturnKeyRead,
    ReturnKeyReads, SpreadLiteral, TypeQuery,
};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingIdentifier, BindingPattern, Expression, Function, IdentifierReference, ObjectExpression,
    ObjectMethodKind, ObjectPropertyKind, Program, PropertyKey, Statement, Super, ThisExpression,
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

    /// The returned literal, unless a type of the function can require a key.
    pub(super) fn untyped_object(
        &self,
        semantic: &Semantic<'_>,
        candidate: &Candidate<'_, '_>,
        symbol: SymbolId,
    ) -> Option<NodeId> {
        let Self::Object(id) = self else {
            return None;
        };
        let typed = match candidate.shape {
            FunctionShape::Function(function) => function.return_type.is_some(),
            FunctionShape::Arrow(arrow) => arrow.return_type.is_some(),
        };
        (!typed && !has_typed_binding(semantic, symbol)).then_some(*id)
    }
}

/// `true` when the variable that holds a function has a type annotation, or
/// when a type assertion or constraint applies to the function.
pub(super) fn has_typed_binding(semantic: &Semantic<'_>, symbol: SymbolId) -> bool {
    let declaration = semantic.scoping().symbol_declaration(symbol);
    matches!(
        semantic.nodes().kind(declaration),
        AstKind::VariableDeclarator(var)
            if var.type_annotation.is_some()
                || var.init.as_ref().is_some_and(|init| untyped(init).is_none())
    )
}

/// The keys of the returned literal, empty when the rule cannot read each one.
pub(super) fn keys(
    semantic: &Semantic<'_>,
    object: NodeId,
    declarations: &Declarations,
) -> Vec<ReturnKey> {
    let AstKind::ObjectExpression(object) = semantic.nodes().kind(object) else {
        return Vec::new();
    };
    object_keys(semantic, object, declarations).unwrap_or_default()
}

/// A type assertion or constraint can require a key. An `as const`
/// assertion only preserves the literal types of the properties.
pub(super) fn untyped<'s, 'a>(value: &'s Expression<'a>) -> Option<&'s Expression<'a>> {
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
    declarations: &Declarations,
) -> Option<Vec<ReturnKey>> {
    if object.properties.len() < 2 {
        return None;
    }
    let mut keys = Vec::with_capacity(object.properties.len());
    let mut methods = MethodReads::new(semantic.nodes(), declarations, false);
    let mut seen = FxHashSet::default();
    for property in &object.properties {
        let (key, opaque_method) = methods.property(semantic, property)?;
        let accessor = matches!(property, ObjectPropertyKind::MethodProperty(method) if method.kind != ObjectMethodKind::Method);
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
            used_by_copy: accessor,
            name: name.into_owned(),
            span_start: key.span().start,
            read_by_method: false,
        });
    }
    let names = methods.names?;
    // An inherited method, such as `valueOf`, can read the whole object.
    if names
        .iter()
        .any(|(name, invokes)| *invokes && !seen.contains(name.as_str()))
    {
        return None;
    }
    for key in &mut keys {
        if let Some(invokes) = names.get(&key.name) {
            if key.opaque_method && *invokes {
                return None;
            }
            key.read_by_method = true;
        }
    }
    if methods.open {
        for key in &mut keys {
            key.used_by_copy = true;
        }
    }
    Some(keys)
}

/// `true` for a value that is not a function, so no call can give it the
/// object as the receiver.
fn is_plain(value: &Expression<'_>) -> bool {
    matches!(
        unwrap_transparent(value),
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::TemplateLiteral(_)
            | Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
    )
}

struct MethodReads<'s, 'a> {
    nodes: &'s AstNodes<'a>,
    declarations: &'s Declarations,
    names: Option<FxHashMap<String, bool>>,
    /// The methods belong to a literal that spreads a result, not to a
    /// returned literal.
    spreads: bool,
    /// A method has a typed receiver, so a copy can need a key that `names`
    /// does not hold.
    open: bool,
}

impl<'s, 'a> MethodReads<'s, 'a> {
    fn new(nodes: &'s AstNodes<'a>, declarations: &'s Declarations, spreads: bool) -> Self {
        Self {
            nodes,
            declarations,
            spreads,
            names: Some(FxHashMap::default()),
            open: false,
        }
    }

    fn method(&mut self, function: &Function<'a>) {
        // An ambient function has no body to inspect.
        self.open |= function.this_param.is_some() || function.body.is_none();
        walk::walk_function(self, function, ScopeFlags::Function);
    }

    /// The key of a property, and `true` when a call of its value can read
    /// any key of the receiver. `None` for a spread.
    fn property<'p>(
        &mut self,
        semantic: &Semantic<'a>,
        property: &'p ObjectPropertyKind<'a>,
    ) -> Option<(&'p PropertyKey<'a>, bool)> {
        match property {
            ObjectPropertyKind::SpreadProperty(_) => None,
            ObjectPropertyKind::MethodProperty(property) => {
                self.method(&property.value);
                // A getter can return a function that the caller then calls.
                Some((&property.key, property.kind != ObjectMethodKind::Method))
            }
            ObjectPropertyKind::ObjectProperty(property) => {
                Some((&property.key, !self.inspect(semantic, &property.value)))
            }
        }
    }

    /// Follow each possible method value. Arrows retain their original receiver.
    /// A caller can read an opaque value, but a call can expose the whole object.
    fn inspect(&mut self, semantic: &Semantic<'a>, value: &Expression<'a>) -> bool {
        let mut pending = vec![value];
        let mut visited = FxHashSet::default();
        let mut has_function = false;
        // A type can declare the receiver of a function. The initializer of a
        // pattern holds the value, but it is not the value.
        let mut unsafe_copy = false;
        while let Some(value) = pending.pop() {
            unsafe_copy |= untyped(value).is_none();
            if self.spreads && is_plain(value) {
                // A type can declare a receiver for `null`.
                if unsafe_copy {
                    return false;
                }
                continue;
            }
            match unwrap_transparent(value) {
                Expression::FunctionExpression(function) => {
                    has_function = true;
                    self.method(function);
                }
                Expression::ArrowFunctionExpression(_) => has_function = true,
                Expression::ConditionalExpression(cond) => {
                    pending.extend([&cond.consequent, &cond.alternate]);
                }
                Expression::LogicalExpression(logical) => {
                    pending.extend([&logical.left, &logical.right]);
                }
                Expression::Identifier(id) => {
                    let Some((symbol, declaration)) = self.declarations.get(semantic, id) else {
                        return false;
                    };
                    if !visited.insert(symbol) {
                        continue;
                    }
                    if self.spreads
                        && (declaration.hides_receiver || visited.len() > MAX_COPY_DEPTH)
                    {
                        return false;
                    }
                    unsafe_copy |= declaration.hides_receiver;
                    match semantic.nodes().kind(declaration.node) {
                        AstKind::Function(function) => {
                            has_function = true;
                            self.method(function);
                        }
                        AstKind::VariableDeclarator(var) if let Some(init) = &var.init => {
                            unsafe_copy |= var.type_annotation.is_some();
                            pending.push(init);
                        }
                        _ => return false,
                    }
                }
                _ => return false,
            }
        }
        self.open |= unsafe_copy && has_function;
        true
    }
}

/// A binding that always holds the value of its one declaration.
#[derive(Clone, Copy)]
struct Declaration {
    node: NodeId,
    /// The declaration does not show each receiver that the value can declare.
    hides_receiver: bool,
}

/// The declarations of the methods of one module. Many literals can use one
/// function, and each lookup reads all references of the function, so the
/// module looks up each symbol once.
#[derive(Default)]
pub struct Declarations(RefCell<FxHashMap<SymbolId, Option<Declaration>>>);

impl Declarations {
    fn get(
        &self,
        semantic: &Semantic<'_>,
        id: &IdentifierReference<'_>,
    ) -> Option<(SymbolId, Declaration)> {
        let scoping = semantic.scoping();
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        let mut known = self.0.borrow_mut();
        let declaration = known.entry(symbol).or_insert_with(|| {
            let is_fixed = !scoping.symbol_is_mutated(symbol)
                && scoping.symbol_declarations(symbol).nth(1).is_none();
            is_fixed.then(|| Declaration {
                node: scoping.symbol_declaration(symbol),
                hides_receiver: hides_receiver(semantic, symbol),
            })
        });
        Some((symbol, (*declaration)?))
    }
}

/// A pattern takes the value from another object. A module augmentation can add
/// an overload to an exported function.
fn hides_receiver(semantic: &Semantic<'_>, symbol: SymbolId) -> bool {
    let (nodes, scoping) = (semantic.nodes(), semantic.scoping());
    let declaration = scoping.symbol_declaration(symbol);
    match nodes.kind(declaration) {
        AstKind::VariableDeclarator(var) => !matches!(var.id, BindingPattern::BindingIdentifier(_)),
        AstKind::Function(_) => scoping
            .get_resolved_references(symbol)
            .map(oxc_semantic::Reference::node_id)
            .chain([declaration])
            .any(|node| {
                matches!(
                    nodes.parent_kind(node),
                    AstKind::ExportDeclaration(_)
                        | AstKind::ExportDefaultDeclaration(_)
                        | AstKind::ExportSpecifier(_)
                )
            }),
        _ => false,
    }
}

impl<'a> Visit<'a> for MethodReads<'_, 'a> {
    // Nested arrows share the receiver. Ordinary nested functions have their own.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class(&mut self, class: &oxc_ast::ast::Class<'a>) {
        // The types and decorators of a class can also read the receiver.
        self.open = true;
        super::visit_class_outer(self, class);
    }

    // An inherited method gets the whole receiver.
    fn visit_super(&mut self, _: &Super) {
        self.names = None;
    }

    fn visit_this_expression(&mut self, expr: &ThisExpression) {
        let (node, span) = unwrap_upward(self.nodes, expr.node_id.get(), expr.span);
        let parent = self.nodes.parent_id(node);
        self.open |= !is_untyped_from(self.nodes, expr.node_id.get(), parent)
            || has_unsafe_access(self.nodes, parent);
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

/// The longest chain of local copies that the reads of one call result
/// follow, and the most bindings that one method value of a copy can pass
/// through. A longer chain is an unsupported use, which can only hide a finding.
const MAX_COPY_DEPTH: usize = 32;

/// The most keys that the code reads on one local copy.
const MAX_COPY_READS: usize = 512;

/// The most properties of a literal that spreads a result. Each spread reads
/// all properties of its literal, so the limit bounds the cost.
const MAX_SPREAD_PROPERTIES: usize = 64;

/// The object literals of one module that can copy the result of a call.
pub struct Copies {
    /// The literals that a function returns, with the index of its contract.
    returned: FxHashMap<NodeId, u32>,
    /// The reads of each literal that the reader followed. Many results can
    /// share one literal, so each literal is read once.
    reads: RefCell<FxHashMap<NodeId, Option<Rc<ReturnKeyReads>>>>,
    /// The bindings of [`type_exports`].
    type_exports: FxHashSet<SymbolId>,
    declarations: Declarations,
}

impl Copies {
    pub(super) fn new(returned: FxHashMap<NodeId, u32>, type_exports: FxHashSet<SymbolId>) -> Self {
        Self {
            returned,
            type_exports,
            reads: RefCell::default(),
            declarations: Declarations::default(),
        }
    }
}

/// Follow a call through an optional `await`, immutable local bindings, and
/// object literals that spread the result.
pub fn reads(semantic: &Semantic<'_>, call: NodeId, copies: &Copies) -> Option<ReturnKeyReads> {
    let mut reader = ResultReader {
        semantic,
        copies,
        depth: 0,
    };
    let mut reads = reader.value(call)?;
    // A type of the callee can require a key of its result.
    if matches!(semantic.nodes().kind(call), AstKind::CallExpression(call) if is_typed_callee(&call.callee))
    {
        reads.flags.insert(ResultFlags::UNSAFE_COPY);
    }
    Some(reads)
}

/// `true` when a type assertion or constraint applies to a callee or to the
/// object that holds it: `(f satisfies Factory<T>)<U>()`.
fn is_typed_callee(callee: &Expression<'_>) -> bool {
    let mut callee = callee;
    loop {
        callee = match untyped(callee) {
            None => return true,
            Some(Expression::TSInstantiationExpression(generic)) => &generic.expression,
            Some(Expression::StaticMemberExpression(member)) => &member.object,
            Some(Expression::ComputedMemberExpression(member)) => &member.object,
            Some(_) => return false,
        };
    }
}

struct ResultReader<'s, 'a> {
    semantic: &'s Semantic<'a>,
    copies: &'s Copies,
    /// The count of local copies that the reader is inside of.
    depth: usize,
}

impl ResultReader<'_, '_> {
    /// The reads of the value at `value`, directly or through a `const`.
    fn value(&mut self, value: NodeId) -> Option<ReturnKeyReads> {
        let semantic = self.semantic;
        let nodes = semantic.nodes();
        let (node, span, awaited) = through_await(nodes, value);
        let parent = nodes.parent_id(node);
        let AstKind::VariableDeclarator(var) = nodes.kind(parent) else {
            return self.use_of(value);
        };
        let BindingPattern::BindingIdentifier(binding) = &var.id else {
            return self.use_of(value);
        };
        let declaration = nodes.parent_id(parent);
        if var.init.as_ref().map(GetSpan::span) != Some(span)
            || !matches!(nodes.kind(declaration), AstKind::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Const)
            || matches!(
                nodes.parent_kind(declaration),
                AstKind::ExportDeclaration(_) | AstKind::ExportNamedDeclaration(_)
            )
        {
            return None;
        }
        let symbol = binding.symbol_id.get()?;
        let references = || semantic.scoping().get_resolved_references(symbol);
        let mut reads = ReturnKeyReads {
            flags: fallow_types::flag_set!(ResultFlags {
                AWAITED: awaited,
                UNSAFE_COPY: !is_untyped_from(nodes, value, parent)
                    || self.copies.type_exports.contains(&symbol)
                    || references().any(|reference| !reference.is_value()),
            }),
            ..ReturnKeyReads::default()
        };
        for reference in references().filter(|reference| reference.is_value()) {
            let id = reference.node_id();
            if reference.is_write() || !matches!(nodes.kind(id), AstKind::IdentifierReference(_)) {
                return None;
            }
            let next = self.use_of(id)?;
            reads.names.extend(next.names);
            reads.forwards.extend(next.forwards);
            reads.requires_sync |= next.requires_sync;
            reads.flags.insert(next.flags);
        }
        reads.requires_sync &= !awaited;
        // A name without a read, for example in `const {} = result`, is an
        // unsupported use.
        let used = !reads.names.is_empty()
            || !reads.forwards.is_empty()
            || reads.flags.contains(ResultFlags::COPIED);
        used.then_some(reads)
    }

    /// The reads of the new object at `object`.
    fn copy(&mut self, object: NodeId) -> Option<Rc<ReturnKeyReads>> {
        if let Some(known) = self.copies.reads.borrow().get(&object) {
            return known.clone();
        }
        // The entry is `None` while the reader follows the object, so a cycle
        // of copies has an unsupported use.
        self.copies.reads.borrow_mut().insert(object, None);
        self.depth += 1;
        let reads = (self.depth <= MAX_COPY_DEPTH)
            .then(|| self.value(object))
            .flatten()
            .and_then(|mut reads| {
                reads.names.sort_unstable();
                reads.names.dedup();
                (reads.names.len() <= MAX_COPY_READS).then(|| Rc::new(reads))
            });
        self.depth -= 1;
        self.copies.reads.borrow_mut().insert(object, reads.clone());
        reads
    }

    /// The reads of one use of a value: a property read, or a spread into a
    /// new object whose own reads the rule can see.
    fn use_of(&mut self, value: NodeId) -> Option<ReturnKeyReads> {
        let nodes = self.semantic.nodes();
        let (node, span, awaited) = through_await(nodes, value);
        let parent = nodes.parent_id(node);
        let mut reads = ReturnKeyReads {
            requires_sync: !awaited,
            flags: fallow_types::flag_set!(ResultFlags {
                AWAITED: awaited,
                UNSAFE_COPY: !is_untyped_from(nodes, value, parent),
            }),
            ..ReturnKeyReads::default()
        };
        if !matches!(nodes.kind(parent), AstKind::SpreadElement(_)) {
            reads.names = property_reads(nodes, node, span)?;
            if has_unsafe_access(nodes, parent) {
                reads.flags.insert(ResultFlags::UNSAFE_COPY);
            }
            return Some(reads);
        }
        reads.flags.insert(ResultFlags::COPIED);
        let object_id = nodes.parent_id(parent);
        let AstKind::ObjectExpression(object) = nodes.kind(object_id) else {
            return None;
        };
        let (literal, method_reads) =
            spread_literal(self.semantic, object, parent, &self.copies.declarations)?;
        let mut names = method_reads;
        if let Some(&contract) = self.copies.returned.get(&object_id) {
            reads.forwards.push(ReturnKeyForward {
                contract,
                literal: literal.clone(),
            });
        } else {
            let copy = self.copy(object_id)?;
            // A forward holds one literal, so it cannot describe two copies.
            let awaited = copy.flags.contains(ResultFlags::AWAITED);
            if copy.flags.contains(ResultFlags::UNSAFE_COPY)
                || !copy.forwards.is_empty()
                || awaited && !literal.can_await()
            {
                return None;
            }
            if awaited {
                reads.flags.insert(ResultFlags::AWAITED);
            }
            names.extend(copy.names.iter().cloned());
        }
        for read in names {
            if literal.reaches(&read.name, read.invokes)? {
                reads.names.push(read);
            }
        }
        Some(reads)
    }
}

/// `true` when no type assertion or constraint between `value` and its
/// ancestor `outer`, and no annotation of the declarator `outer`, can require
/// a key.
pub(super) fn is_untyped_from(nodes: &AstNodes<'_>, value: NodeId, outer: NodeId) -> bool {
    if matches!(nodes.kind(outer), AstKind::VariableDeclarator(var) if var.type_annotation.is_some())
    {
        return false;
    }
    nodes
        .ancestors(value)
        .take_while(|ancestor| ancestor.id() != outer)
        .all(|ancestor| match ancestor.kind() {
            AstKind::TSAsExpression(cast) => cast.type_annotation.is_const_type_reference(),
            AstKind::TSTypeAssertion(cast) => cast.type_annotation.is_const_type_reference(),
            AstKind::TSSatisfiesExpression(_) => false,
            _ => true,
        })
}

/// What `object` does with the keys that `spread` copies, and the reads of
/// its own methods through `this`. `None` for a literal with a key that the
/// rule cannot follow.
fn spread_literal<'a>(
    semantic: &Semantic<'a>,
    object: &ObjectExpression<'a>,
    spread: NodeId,
    declarations: &Declarations,
) -> Option<(SpreadLiteral, Vec<ReturnKeyRead>)> {
    if object.properties.len() > MAX_SPREAD_PROPERTIES {
        return None;
    }
    let mut literal = SpreadLiteral::default();
    let mut methods = MethodReads::new(semantic.nodes(), declarations, true);
    let mut later = false;
    for property in &object.properties {
        if let ObjectPropertyKind::SpreadProperty(element) = property {
            let found = element.node_id.get() == spread;
            later |= found;
            literal.other_spreads |= !found;
            continue;
        }
        let (key, opaque) = methods.property(semantic, property)?;
        let name = static_name_text(key.literal_name()?);
        // The text of a lone surrogate equals the text of its escape.
        if matches!(name.as_ref(), "__proto__" | "then") || name.contains('\\') {
            return None;
        }
        literal.opaque_values |= opaque;
        if later {
            literal.later_keys.push(ReturnKeyRead {
                name: name.into_owned(),
                invokes: opaque,
            });
        }
    }
    if methods.open {
        return None;
    }
    // The last property with a name gives the value.
    literal.later_keys.reverse();
    let reads = methods
        .names?
        .into_iter()
        .map(|(name, invokes)| ReturnKeyRead { name, invokes })
        .collect();
    Some((literal, reads))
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
    (!is_write(nodes, parent)).then(|| {
        let invokes = is_invoked(nodes, parent);
        vec![ReturnKeyRead { name, invokes }]
    })
}

/// `true` when the code calls the value of `member` with the object as the
/// receiver. Parentheses, an optional chain and a type assertion keep the
/// receiver: `(value?.method)()`.
fn is_invoked(nodes: &AstNodes<'_>, member: NodeId) -> bool {
    let (mut node, mut span) = unwrap_upward(nodes, member, nodes.kind(member).span());
    loop {
        let parent = nodes.parent_id(node);
        let wrapper = match nodes.kind(parent) {
            AstKind::ChainExpression(chain) => chain.span,
            AstKind::TSTypeAssertion(cast) => cast.span,
            AstKind::CallExpression(call) => return call.callee.span() == span,
            AstKind::TaggedTemplateExpression(tagged) => return tagged.tag.span() == span,
            AstKind::Decorator(_) => return true,
            _ => return false,
        };
        (node, span) = unwrap_upward(nodes, parent, wrapper);
    }
}

/// The expression around a member, past the end of an optional chain.
pub(super) fn through_chain(nodes: &AstNodes<'_>, member: NodeId) -> (NodeId, Span) {
    let (node, span) = unwrap_upward(nodes, member, nodes.kind(member).span());
    if let AstKind::ChainExpression(chain) = nodes.parent_kind(node) {
        unwrap_upward(nodes, nodes.parent_id(node), chain.span)
    } else {
        (node, span)
    }
}

/// `true` when the access at `member` can need a key of the object that
/// [`property_reads`] does not show. An assertion or a constraint can declare
/// the receiver, as in `(value.method as (this: Pair) => void)()`, or more
/// names for the property, as in `value["a" as "a" | "b"]`. A call behind an
/// optional chain or in a decorator also counts, which can only hide a finding.
fn has_unsafe_access(nodes: &AstNodes<'_>, member: NodeId) -> bool {
    if matches!(nodes.kind(member), AstKind::ComputedMemberExpression(access) if untyped(&access.expression).is_none())
    {
        return true;
    }
    let (node, _) = unwrap_upward(nodes, member, nodes.kind(member).span());
    let is_chain = matches!(nodes.parent_kind(node), AstKind::ChainExpression(_));
    let (outer, span) = through_chain(nodes, member);
    let parent = nodes.parent_id(outer);
    let is_called = match nodes.kind(parent) {
        // A decorator calls the value with the object as the receiver.
        AstKind::TSTypeAssertion(_) | AstKind::Decorator(_) => return true,
        AstKind::CallExpression(call) => call.callee.span() == span,
        AstKind::TaggedTemplateExpression(tagged) => tagged.tag.span() == span,
        _ => false,
    };
    is_called && (is_chain || !is_untyped_from(nodes, member, parent))
}

pub(super) fn is_write(nodes: &AstNodes<'_>, member: NodeId) -> bool {
    let (node, span) = through_chain(nodes, member);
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

/// The bindings that a type-only export names: `export type { getTax }`.
/// Another module can read the type of such a binding.
pub(super) fn type_exports(semantic: &Semantic<'_>, program: &Program<'_>) -> FxHashSet<SymbolId> {
    let scoping = semantic.scoping();
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ExportNamedDeclaration(export) => Some(export),
            _ => None,
        })
        .flat_map(|export| {
            export
                .specifiers
                .iter()
                .filter(|specifier| export.export_kind.is_type() || specifier.export_kind.is_type())
        })
        .filter_map(|specifier| {
            let name = oxc_str::Ident::from(specifier.local.name().as_str());
            scoping.get_binding(scoping.root_scope_id(), name)
        })
        .collect()
}

/// The names that the module augmentations of a program use or declare. A name
/// there can also stand for an export of the augmented module.
pub(super) fn augmentation_names(program: &Program<'_>) -> Vec<Box<str>> {
    struct Names(FxHashSet<Box<str>>);
    impl<'a> Visit<'a> for Names {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            self.0.insert(id.name.as_str().into());
        }

        // An overload in the augmentation constrains the returned object.
        fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
            self.0.insert(id.name.as_str().into());
        }
    }
    let mut names = Names(FxHashSet::default());
    for statement in &program.body {
        if let Statement::TSExternalModuleDeclaration(module) = statement {
            names.visit_ts_external_module_declaration(module);
        }
    }
    let mut names: Vec<_> = names.0.into_iter().collect();
    names.sort_unstable();
    names
}

/// Each `typeof` type, import alias and type-only export of a function in
/// `bindings` or of an import binding.
pub(super) fn type_queries(
    semantic: &Semantic<'_>,
    type_exports: &FxHashSet<SymbolId>,
    bindings: &[(SymbolId, u32)],
    imports: &[ImportInfo],
) -> Vec<TypeQuery> {
    let scoping = semantic.scoping();
    let locals = bindings
        .iter()
        .map(|&(symbol, index)| (symbol, CallTarget::Local(index)));
    let imported = imports.iter().enumerate().filter_map(|(index, import)| {
        let name = oxc_str::Ident::from(import.local_name());
        let symbol = scoping.get_binding(scoping.root_scope_id(), name)?;
        Some((symbol, CallTarget::Import(u32::try_from(index).ok()?)))
    });
    let mut seen = FxHashSet::default();
    let mut queries = Vec::new();
    for (symbol, target) in locals.chain(imported) {
        if type_exports.contains(&symbol) {
            queries.push(TypeQuery {
                target,
                member_path: Box::default(),
                is_alias: false,
            });
        }
        for reference in scoping.get_resolved_references(symbol) {
            if let Some((member_path, is_alias)) =
                type_query_path(semantic.nodes(), reference.node_id())
                && seen.insert((target, member_path.clone(), is_alias))
            {
                queries.push(TypeQuery {
                    target,
                    member_path,
                    is_alias,
                });
            }
        }
    }
    queries
}

/// The names after the identifier at `node` when it is the root of a `typeof`
/// type or of an import alias, and `true` for an import alias.
fn type_query_path(nodes: &AstNodes<'_>, node: NodeId) -> Option<(Box<str>, bool)> {
    let mut path = String::new();
    for ancestor in nodes.ancestors(node) {
        match ancestor.kind() {
            AstKind::TSQualifiedName(name) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(name.right.name.as_str());
            }
            AstKind::TSTypeQuery(_) => return Some((path.into(), false)),
            AstKind::TSImportEqualsDeclaration(_) => return Some((path.into(), true)),
            _ => return None,
        }
    }
    None
}
