//! The proof that a name holds an array. See `ArrayBindings`.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::{
    BindingIdentifier, BindingPattern, CallExpression, Expression, FormalParameter,
    FormalParameterRest, Program, TSType, TSTypeAnnotation, TSTypeName, TSTypeOperatorOperator,
    VariableDeclaration, VariableDeclarationKind, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_syntax::reference::ReferenceId;

use super::{callee_without_wrappers, pair};

/// The global names that a known-array proof by constructor or type depends
/// on. A file that binds one of these names gets no known-array proof.
const ARRAY_GLOBALS: [&str; 2] = ["Array", "ReadonlyArray"];

/// How a binding proves that it holds an array.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrayProof {
    /// A `const` array value or a TypeScript array type. Each value that
    /// the binding can hold is an array.
    Fixed,
    /// A rest parameter without a type annotation. It starts as an array,
    /// so it qualifies only when no write to it exists.
    Unwritten,
}

/// Finds the identifier references that resolve to a binding that holds an
/// array, so that `name.length` is a non-negative integer. A binding
/// qualifies when it is:
///
/// - a `const` declarator with an array literal, `Array.from(...)` or
///   `Array.of(...)` initializer;
/// - a declarator or parameter with a TypeScript array type annotation:
///   `T[]`, `readonly T[]`, `Array<T>`, `ReadonlyArray<T>` or a tuple;
/// - a rest parameter, when no write to it exists or it has an array type.
///
/// Scope resolution decides which binding a reference uses, so a global or
/// a different binding with the same name gets no proof. A binding with a
/// redeclaration is not proven. A `with` statement or a direct `eval` call
/// can bind a name at run time, so they cancel every proof. A type
/// annotation is a type-level proof only: a cast such as `as any` can pass
/// another value. The rule accepts this, as the type checker does.
#[derive(Default)]
pub(super) struct ArrayBindings {
    qualifying: BTreeMap<(u32, u32), ArrayProof>,
    array_globals_bound: bool,
    dynamic_scope: bool,
}

impl ArrayBindings {
    /// The syntactic pass. It returns `None` when no binding can qualify,
    /// so that the caller can skip the semantic build.
    pub(super) fn scan(program: &Program<'_>) -> Option<Self> {
        let mut bindings = Self::default();
        bindings.visit_program(program);
        let usable = !bindings.qualifying.is_empty()
            && !bindings.dynamic_scope
            && !bindings.array_globals_bound;
        usable.then_some(bindings)
    }

    pub(super) fn references(&self, semantic: &Semantic<'_>) -> BTreeSet<ReferenceId> {
        let scoping = semantic.scoping();
        let mut references = BTreeSet::new();
        for symbol in scoping.symbol_ids() {
            let Some(proof) = self.qualifying.get(&pair(scoping.symbol_span(symbol))) else {
                continue;
            };
            if !scoping.symbol_redeclarations(symbol).is_empty() {
                continue;
            }
            if *proof == ArrayProof::Unwritten
                && scoping
                    .get_resolved_references(symbol)
                    .any(|reference| reference.is_write())
            {
                continue;
            }
            references.extend(scoping.get_resolved_reference_ids(symbol).iter().copied());
        }
        references
    }
}

fn is_array_type(annotation: Option<&TSTypeAnnotation<'_>>) -> bool {
    let Some(annotation) = annotation else {
        return false;
    };
    match &annotation.type_annotation {
        TSType::TSArrayType(_) | TSType::TSTupleType(_) => true,
        TSType::TSTypeOperatorType(operator) => {
            operator.operator == TSTypeOperatorOperator::Readonly
                && matches!(
                    operator.type_annotation,
                    TSType::TSArrayType(_) | TSType::TSTupleType(_)
                )
        }
        TSType::TSTypeReference(reference) => {
            reference.type_arguments.is_some()
                && matches!(&reference.type_name, TSTypeName::IdentifierReference(name) if ARRAY_GLOBALS.contains(&name.name.as_str()))
        }
        _ => false,
    }
}

/// True for an array literal, `Array.from(...)` or `Array.of(...)`.
fn is_array_value(init: &Expression<'_>) -> bool {
    match init {
        Expression::ArrayExpression(_) => true,
        Expression::CallExpression(call) => matches!(
            &call.callee,
            Expression::StaticMemberExpression(member)
                if member.object.is_specific_id("Array")
                    && matches!(member.property.name.as_str(), "from" | "of")
        ),
        _ => false,
    }
}

impl<'a> Visit<'a> for ArrayBindings {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for declarator in &it.declarations {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let constant = it.kind == VariableDeclarationKind::Const
                && declarator.init.as_ref().is_some_and(is_array_value);
            if constant || is_array_type(declarator.type_annotation.as_deref()) {
                self.qualifying.insert(pair(id.span), ArrayProof::Fixed);
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.pattern
            && is_array_type(it.type_annotation.as_deref())
        {
            self.qualifying.insert(pair(id.span), ArrayProof::Fixed);
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_formal_parameter_rest(&mut self, it: &FormalParameterRest<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.rest.argument {
            let proof = if is_array_type(it.type_annotation.as_deref()) {
                ArrayProof::Fixed
            } else {
                ArrayProof::Unwritten
            };
            self.qualifying.insert(pair(id.span), proof);
        }
        walk::walk_formal_parameter_rest(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.array_globals_bound |= ARRAY_GLOBALS.contains(&it.name.as_str());
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.dynamic_scope = true;
        walk::walk_with_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.dynamic_scope |= callee_without_wrappers(&it.callee).is_specific_id("eval");
        walk::walk_call_expression(self, it);
    }
}
