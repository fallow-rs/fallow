//! The properties that a function reads on an object parameter, for the
//! `unused-argument-key` rule.
//!
//! The reads are complete only when each use of the parameter is a static
//! property read, a destructuring with static keys and no rest, or a guard
//! that reads no property. The function must also own the type of the
//! parameter. A type that other code can name can require a property that this
//! function does not read.

use fallow_types::extract::{DeclaredKey, ObjectReads, ParamFact, ParamKind};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, Expression, FormalParameter, FormalParameters, ObjectPattern, PropertyKey,
    TSSignature, TSType, TSTypeName, TSTypeReference,
};
use oxc_semantic::{AstNodes, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use rustc_hash::FxHashSet;

use super::unwrap_transparent;
use super::{Candidate, FunctionShape, member_keys, object_pattern, return_keys, unwrap_upward};
use crate::js_text::JsText as _;

/// Add the reads of each object parameter to its fact. `binding` is the
/// function and the symbol that names it.
pub fn add_object_reads(
    semantic: &Semantic<'_>,
    (candidate, symbol): (&Candidate<'_, '_>, SymbolId),
    params: &FormalParameters<'_>,
    param_symbols: &[Option<SymbolId>],
    facts: &mut [ParamFact],
) {
    if !owns_parameter_types(semantic, candidate, symbol) {
        return;
    }
    for ((fact, symbol), param) in facts.iter_mut().zip(param_symbols).zip(&params.items) {
        if fact.kind == ParamKind::Object || !fact.written {
            fact.object_reads = object_reads(semantic, candidate, param, *symbol);
        }
    }
}

/// `true` when no type outside the parameter list can require a property: the
/// function has no type parameters, no type on its binding and no type
/// predicate as its return type.
fn owns_parameter_types(
    semantic: &Semantic<'_>,
    candidate: &Candidate<'_, '_>,
    symbol: SymbolId,
) -> bool {
    let (type_parameters, return_type) = match candidate.shape {
        FunctionShape::Function(function) => (&function.type_parameters, &function.return_type),
        FunctionShape::Arrow(arrow) => (&arrow.type_parameters, &arrow.return_type),
    };
    let has_predicate = return_type
        .as_ref()
        .is_some_and(|returned| matches!(returned.type_annotation, TSType::TSTypePredicate(_)));
    type_parameters.is_none() && !has_predicate && !return_keys::has_typed_binding(semantic, symbol)
}

/// The reads of one parameter of a function that owns its parameter types.
/// `None` when the reads are not complete, or when the function reads no
/// property. `symbol` is the binding of an identifier parameter.
fn object_reads(
    semantic: &Semantic<'_>,
    candidate: &Candidate<'_, '_>,
    param: &FormalParameter<'_>,
    symbol: Option<SymbolId>,
) -> Option<ObjectReads> {
    let declared = match &param.type_annotation {
        Some(annotation) => Some(declared_keys(semantic, &annotation.type_annotation)?),
        None if has_open_default(param) => return None,
        None => None,
    };
    let mut reads = FxHashSet::default();
    if let Some((pattern, _)) = object_pattern(&param.pattern) {
        add_pattern_keys(pattern, &mut reads)?;
    } else {
        add_reference_keys(semantic, symbol?, &mut reads)?;
    }
    if reads.is_empty() {
        return None;
    }
    let Some(mut declared) = declared else {
        if has_jsdoc_type(semantic, candidate, param) {
            return None;
        }
        let mut names: Vec<Box<str>> = reads.into_iter().collect();
        names.sort_unstable();
        return Some(ObjectReads::Untyped(names));
    };
    declared.retain(|key| !reads.contains(&key.name));
    (!declared.is_empty()).then_some(ObjectReads::UnreadDeclared(declared))
}

/// `true` for a default other than a plain `{}`. Its properties are part of the
/// inferred type of the parameter.
fn has_open_default(param: &FormalParameter<'_>) -> bool {
    let pattern_default = object_pattern(&param.pattern).and_then(|(_, default)| default);
    param
        .initializer
        .as_deref()
        .or(pattern_default)
        .is_some_and(|default| !is_empty_object(default))
}

/// `true` for `{}` without a type assertion, because the asserted type can
/// require a property.
fn is_empty_object(value: &Expression<'_>) -> bool {
    matches!(
        return_keys::untyped(value),
        Some(Expression::ObjectExpression(object)) if object.properties.is_empty()
    )
}

/// The properties of a type that only this parameter names. `None` for each
/// other type, for example an import, an export, a union or a generic type.
fn declared_keys(semantic: &Semantic<'_>, annotation: &TSType<'_>) -> Option<Vec<DeclaredKey>> {
    let mut current = annotation;
    loop {
        current = match current {
            TSType::TSParenthesizedType(inner) => &inner.type_annotation,
            // `T | undefined` and `T | null` add no property.
            TSType::TSUnionType(union) => {
                let mut objects = union.types.iter().filter(|member| {
                    !matches!(
                        member,
                        TSType::TSUndefinedKeyword(_) | TSType::TSNullKeyword(_)
                    )
                });
                let object = objects.next()?;
                if objects.next().is_some() {
                    return None;
                }
                object
            }
            TSType::TSTypeReference(reference) => match readonly_argument(semantic, reference) {
                Some(inner) => inner,
                None => return local_type_keys(semantic, reference),
            },
            TSType::TSTypeLiteral(literal) => return signature_keys(&literal.members),
            _ => return None,
        };
    }
}

/// `T` in the global utility type `Readonly<T>`.
fn readonly_argument<'t, 'a>(
    semantic: &Semantic<'_>,
    reference: &'t TSTypeReference<'a>,
) -> Option<&'t TSType<'a>> {
    let TSTypeName::IdentifierReference(name) = &reference.type_name else {
        return None;
    };
    let is_global = name.name == "Readonly"
        && semantic
            .scoping()
            .get_reference(name.reference_id.get()?)
            .symbol_id()
            .is_none();
    let arguments = &reference.type_arguments.as_ref()?.params;
    (is_global && arguments.len() == 1).then(|| arguments.first())?
}

/// The properties of an interface or a type alias of the module that is not
/// exported and that has no other reference.
fn local_type_keys(
    semantic: &Semantic<'_>,
    reference: &TSTypeReference<'_>,
) -> Option<Vec<DeclaredKey>> {
    let TSTypeName::IdentifierReference(name) = &reference.type_name else {
        return None;
    };
    if reference.type_arguments.is_some() {
        return None;
    }
    let scoping = semantic.scoping();
    let symbol = scoping
        .get_reference(name.reference_id.get()?)
        .symbol_id()?;
    let is_shared = !scoping.symbol_redeclarations(symbol).is_empty()
        || scoping.get_resolved_references(symbol).nth(1).is_some();
    let nodes = semantic.nodes();
    let declaration = scoping.symbol_declaration(symbol);
    // The parent of an exported declaration is the export statement.
    if is_shared || !matches!(nodes.parent_kind(declaration), AstKind::Program(_)) {
        return None;
    }
    match nodes.kind(declaration) {
        AstKind::TSInterfaceDeclaration(interface)
            if interface.type_parameters.is_none() && interface.extends.is_empty() =>
        {
            signature_keys(&interface.body.body)
        }
        AstKind::TSTypeAliasDeclaration(alias) if alias.type_parameters.is_none() => {
            match &alias.type_annotation {
                TSType::TSTypeLiteral(literal) => signature_keys(&literal.members),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `None` for a member with no static name, such as an index signature.
fn signature_keys(members: &[TSSignature<'_>]) -> Option<Vec<DeclaredKey>> {
    let mut keys: Vec<DeclaredKey> = Vec::with_capacity(members.len());
    for member in members {
        let key = match member {
            TSSignature::TSPropertySignature(property) => &property.key,
            TSSignature::TSMethodSignature(method) => &method.key,
            TSSignature::TSIndexSignature(_)
            | TSSignature::TSCallSignatureDeclaration(_)
            | TSSignature::TSConstructSignatureDeclaration(_) => return None,
        };
        let name = static_name(key)?;
        // The overloads of one method share a name.
        if keys.iter().all(|known| known.name != name) {
            keys.push(DeclaredKey {
                name,
                span_start: key.span().start,
            });
        }
    }
    Some(keys)
}

fn static_name(key: &PropertyKey<'_>) -> Option<Box<str>> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str().into()),
        PropertyKey::StaticStringLiteral(literal) => Some(literal.value.text().into()),
        _ => None,
    }
}

/// Add each key of the pattern. `None` when the pattern can read a key that
/// it does not name.
fn add_pattern_keys(pattern: &ObjectPattern<'_>, reads: &mut FxHashSet<Box<str>>) -> Option<()> {
    if pattern.rest.is_some() {
        return None;
    }
    for property in &pattern.properties {
        reads.insert(static_name(&property.key)?);
    }
    Some(())
}

/// Add the key of each property read of an identifier parameter. `None` when
/// a use can read another key.
fn add_reference_keys(
    semantic: &Semantic<'_>,
    symbol: SymbolId,
    reads: &mut FxHashSet<Box<str>>,
) -> Option<()> {
    let nodes = semantic.nodes();
    for reference in semantic.scoping().get_resolved_references(symbol) {
        let node_id = reference.node_id();
        let AstKind::IdentifierReference(identifier) = nodes.kind(node_id) else {
            return None;
        };
        // `typeof options` in a type names each property.
        if matches!(nodes.parent_kind(node_id), AstKind::TSTypeQuery(_)) {
            return None;
        }
        add_use(nodes, node_id, identifier.span, reads)?;
    }
    Some(())
}

fn add_use(
    nodes: &AstNodes<'_>,
    node_id: NodeId,
    span: Span,
    reads: &mut FxHashSet<Box<str>>,
) -> Option<()> {
    let (mut value, mut value_span) = unwrap_upward(nodes, node_id, span);
    // `options ?? {}` has the properties of `options`.
    if let AstKind::LogicalExpression(logical) = nodes.parent_kind(value)
        && matches!(
            logical.operator,
            LogicalOperator::Coalesce | LogicalOperator::Or
        )
        && logical.left.span() == value_span
        && is_empty_object(&logical.right)
    {
        let logical_id = nodes.parent_id(value);
        (value, value_span) = unwrap_upward(nodes, logical_id, logical.span);
    }
    let parent = nodes.parent_id(value);
    // A type around the parameter can require a property.
    if !return_keys::is_untyped_from(nodes, node_id, parent) {
        return None;
    }
    if let AstKind::VariableDeclarator(declarator) = nodes.kind(parent) {
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
            return None;
        };
        return add_pattern_keys(pattern, reads);
    }
    // The type of an asserted key can name another property.
    if let AstKind::ComputedMemberExpression(access) = nodes.kind(parent)
        && return_keys::untyped(&access.expression).is_none()
    {
        return None;
    }
    if let Some(read) = member_keys::property_read(nodes, value, value_span) {
        reads.insert(read.key);
        return Some(());
    }
    is_guard(nodes.kind(parent), value_span).then_some(())
}

/// `true` when the parent only tests the value at `span`, so it reads no
/// property and does not pass the object on.
fn is_guard(parent: AstKind<'_>, span: Span) -> bool {
    match parent {
        AstKind::UnaryExpression(unary) => matches!(
            unary.operator,
            UnaryOperator::LogicalNot | UnaryOperator::Typeof | UnaryOperator::Void
        ),
        AstKind::BinaryExpression(binary) => match binary.operator {
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
            // `options == 'text'` calls `toString` or `valueOf` on the object.
            BinaryOperator::Equality | BinaryOperator::Inequality => {
                is_nullish(&binary.left) || is_nullish(&binary.right)
            }
            _ => false,
        },
        // The value of `options && x` is `options` only when it is falsy.
        AstKind::LogicalExpression(logical) => {
            logical.operator == LogicalOperator::And && logical.left.span() == span
        }
        AstKind::IfStatement(statement) => statement.test.span() == span,
        AstKind::ConditionalExpression(expression) => expression.test.span() == span,
        AstKind::WhileStatement(statement) => statement.test.span() == span,
        AstKind::DoWhileStatement(statement) => statement.test.span() == span,
        _ => false,
    }
}

/// `true` for `null` and `void 0`. A shadowed `undefined` can hold any value.
fn is_nullish(value: &Expression<'_>) -> bool {
    let value = unwrap_transparent(value);
    value.is_null() || value.is_void_0()
}

/// `true` when a JSDoc comment on the function or on the parameter has a tag
/// and a braced type, such as `@param {Shared} options`.
fn has_jsdoc_type(
    semantic: &Semantic<'_>,
    candidate: &Candidate<'_, '_>,
    param: &FormalParameter<'_>,
) -> bool {
    let nodes = semantic.nodes();
    let node_id = match candidate.shape {
        FunctionShape::Function(function) => function.node_id.get(),
        FunctionShape::Arrow(arrow) => arrow.node_id.get(),
    };
    let function_start = candidate.shape.span().start;
    let statement_start = nodes
        .ancestors(node_id)
        .take_while(|ancestor| !matches!(ancestor.kind(), AstKind::Program(_)))
        .last()
        .map_or(function_start, |statement| {
            statement.kind().span().start.min(function_start)
        });
    let source = semantic.source_text();
    semantic
        .comments()
        .iter()
        .filter(|comment| {
            comment.is_jsdoc()
                && comment.attached_to >= statement_start
                && comment.span.start < param.span.end
        })
        .any(|comment| {
            source
                .get(comment.span.start as usize..comment.span.end as usize)
                .is_none_or(|text| text.contains('@') && text.contains('{'))
        })
}
