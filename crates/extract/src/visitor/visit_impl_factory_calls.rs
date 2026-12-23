//! Calls whose result can be a class instance, and the places that hold such a
//! result without a plain `const local = make()` declaration: a class field and
//! a `let` that an assignment fills later.
//!
//! The walk records the callee names. Finalization resolves each name to a
//! factory of this module or leaves it to the analysis of the module that
//! declares the factory.

use fallow_types::extract::FactoryCallee;
use oxc_ast::ast::*;

use super::super::{ImportedName, ModuleInfoExtractor, ScopedFactoryLocal, join_dot};
use super::visit_di::{INJECT_READ, USE_CONTEXT_READ, context_read_callee, is_context_read};
use super::visit_factory_returns::{
    const_declarator_init, first_return_arg_in_statements, formal_params_bind_identifier,
    statements_declare_identifier,
};
use super::{MAX_FACTORY_RETURN_CANDIDATES, unwrap_static_expr};
use crate::function_body::BodyRef;

impl ModuleInfoExtractor {
    /// The factory call that gives `expr` its value: `make()`, `await load()`,
    /// `Store.create()`, or one of these in a Svelte rune.
    pub(super) fn held_factory_call(&self, expr: &Expression<'_>) -> Option<FactoryCallee> {
        let value = rune_value(unwrap_static_expr(expr));
        let (call, awaited) = split_await(value);
        let call = self.class_carrying_init(call);
        let name = self
            .factory_call_callee_name(call)
            .or_else(|| self.static_factory_callee_name(call))?;
        // Every factory of this module is at the top level, so a nested
        // declaration of the name is another function.
        let is_hidden = !name.contains('.') && self.nested_binding_shadows(&name);
        (!is_hidden).then_some(FactoryCallee { name, awaited })
    }

    /// `Store.create` for a call on an unshadowed name.
    fn static_factory_callee_name(&self, call: &Expression<'_>) -> Option<String> {
        let (object, method) = static_call_parts(call)?;
        (!is_context_read(method) && !self.nested_binding_shadows(object))
            .then(|| join_dot(object, method))
    }

    /// Record a class field that holds a factory result. The reads on the
    /// field resolve at finalization, because a method can precede the
    /// constructor that assigns the field.
    pub(super) fn record_factory_field(&mut self, field: &str, value: &Expression<'_>) {
        if self.class_scope_stack.is_empty()
            || self.independent_this_depth > 0
            || self.factory_fields.len() >= MAX_FACTORY_RETURN_CANDIDATES
        {
            return;
        }
        if let Some(callee) = self.held_factory_call(value) {
            self.factory_fields
                .push((self.this_member_key(field), callee));
        }
    }

    /// Record `local = make()` for a `let` that has no value of its own.
    pub(super) fn record_factory_assignment(&mut self, expr: &AssignmentExpression<'_>) {
        let AssignmentTarget::AssignmentTargetIdentifier(target) = &expr.left else {
            return;
        };
        if !matches!(
            expr.operator,
            AssignmentOperator::Assign
                | AssignmentOperator::LogicalNullish
                | AssignmentOperator::LogicalOr
        ) {
            return;
        }
        let Some(&ScopedFactoryLocal::Assigned { slot, .. }) =
            self.lexical_factory_local(target.name.as_str())
        else {
            return;
        };
        if let Some(callee) = self.held_factory_call(&expr.right)
            && let Some(callees) = self.assigned_factories.get_mut(slot)
            && !callees.contains(&callee)
        {
            callees.push(callee);
        }
    }

    /// The call that a function returns, or that it gives to a property of the
    /// object it returns. A `const` of the function body that holds the call
    /// counts as the call. `None` when a parameter or a local of the function
    /// has the name of the callee.
    pub(super) fn returned_factory_call(
        &self,
        returned: &Expression<'_>,
        body: BodyRef<'_, '_>,
        params: &FormalParameters<'_>,
    ) -> Option<FactoryCallee> {
        let is_bound = |name: &str| {
            formal_params_bind_identifier(params, name)
                || statements_declare_identifier(body.statements(), name)
        };
        let mut returned = unwrap_static_expr(returned);
        if let Expression::Identifier(local) = returned
            && !formal_params_bind_identifier(params, local.name.as_str())
        {
            returned = const_declarator_init(body.statements(), local.name.as_str())?;
        }
        let (call, awaited) = split_await(returned);
        let Expression::CallExpression(call_expr) = call else {
            return None;
        };
        if call_expr.optional {
            return None;
        }
        let name = match unwrap_static_expr(&call_expr.callee) {
            Expression::Identifier(callee) if is_bound(callee.name.as_str()) => return None,
            _ => self
                .factory_call_callee_name(call)
                .or_else(|| context_read_callee(call_expr))
                .or_else(|| self.static_factory_callee_name(call))?,
        };
        let root = name.split_once('.').map_or(name.as_str(), |(root, _)| root);
        (!is_bound(root)).then_some(FactoryCallee { name, awaited })
    }

    /// The read of a typed key: `Ctx.useContext` for `useContext(Ctx)` and
    /// `use(Ctx)` of React, `Key.inject` for `inject(Key)` of Vue. The key names
    /// the class, so another function with the name `useContext` does not count.
    pub(super) fn context_key_read(&self, call: &CallExpression<'_>) -> Option<String> {
        let read = if self.is_library_callee(&call.callee, "react", &["useContext", "use"]) {
            USE_CONTEXT_READ
        } else if self.is_library_callee(&call.callee, "vue", &["inject"]) {
            INJECT_READ
        } else {
            return None;
        };
        let Expression::Identifier(key) = call
            .arguments
            .first()?
            .as_expression()?
            .get_inner_expression()
        else {
            return None;
        };
        let key = key.name.as_str();
        (!self.nested_binding_shadows(key)).then(|| join_dot(key, read))
    }

    /// Whether `callee` is one of the functions `names` of the package
    /// `source`: a named import, or a member of its default or namespace
    /// import.
    pub(super) fn is_library_callee(
        &self,
        callee: &Expression<'_>,
        source: &str,
        names: &[&str],
    ) -> bool {
        let (root, member) = match unwrap_static_expr(callee) {
            Expression::Identifier(id) => (id.name.as_str(), None),
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::Identifier(id) => {
                    (id.name.as_str(), Some(member.property.name.as_str()))
                }
                _ => return false,
            },
            _ => return false,
        };
        self.imports_for_local(root).any(|import| {
            !import.is_type_only
                && import.source == source
                && match (import.imported_name(), member) {
                    (ImportedName::Named(name), None) => names.contains(&name),
                    (ImportedName::Default | ImportedName::Namespace, Some(member)) => {
                        names.contains(&member)
                    }
                    _ => false,
                }
        }) && !self.nested_binding_shadows(root)
    }

    /// Whether `name` holds the namespace of a module here: `import * as name`,
    /// `const name = await import()` or `const name = require()`. A promise of a
    /// namespace is not the namespace.
    pub(super) fn is_module_namespace(&self, name: &str) -> bool {
        self.holds_module_namespace(name) && !self.namespace_like_binding_is_shadowed(name)
    }

    pub(in crate::visitor) fn holds_module_namespace(&self, name: &str) -> bool {
        self.namespace_import_locals.contains(name)
            || (!self.promise_import_bindings.contains(name)
                && self.namespace_binding_names.contains(name))
    }
}

/// The value of a Svelte rune: `make()` for `$derived(make())`,
/// `$derived.by(() => make())`, `$state(make())` and `$state.raw(make())`.
/// Any other expression is its own value.
pub(super) fn rune_value<'b, 'a>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    let Expression::CallExpression(call) = expr else {
        return expr;
    };
    let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else {
        return expr;
    };
    match &call.callee {
        Expression::Identifier(rune) if matches!(rune.name.as_str(), "$derived" | "$state") => {
            unwrap_static_expr(argument)
        }
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(rune)
                if rune.name == "$state" && member.property.name == "raw" =>
            {
                unwrap_static_expr(argument)
            }
            Expression::Identifier(rune)
                if rune.name == "$derived" && member.property.name == "by" =>
            {
                callback_result(argument).map_or(expr, unwrap_static_expr)
            }
            _ => expr,
        },
        _ => expr,
    }
}

/// The single result of a callback without parameters.
fn callback_result<'b, 'a>(callback: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let body = match unwrap_static_expr(callback) {
        Expression::ArrowFunctionExpression(arrow) if !arrow.r#async => BodyRef::arrow(&arrow.body),
        Expression::FunctionExpression(function) if !function.r#async && !function.generator => {
            BodyRef::Block(function.body.as_deref()?)
        }
        _ => return None,
    };
    match body {
        BodyRef::Concise(expression) => Some(expression),
        BodyRef::Block(block) => {
            (super::visit_factory_returns::count_returns_in_statements(&block.statements) == 1)
                .then(|| first_return_arg_in_statements(&block.statements))
                .flatten()
        }
    }
}

fn split_await<'b, 'a>(expr: &'b Expression<'a>) -> (&'b Expression<'a>, bool) {
    match expr {
        Expression::AwaitExpression(awaited) => (unwrap_static_expr(&awaited.argument), true),
        _ => (expr, false),
    }
}

/// `Store` and `create` of `Store.create()`.
fn static_call_parts<'b>(call: &'b Expression<'_>) -> Option<(&'b str, &'b str)> {
    let Expression::CallExpression(call) = call.get_inner_expression() else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let Expression::Identifier(object) = &member.object else {
        return None;
    };
    Some((object.name.as_str(), member.property.name.as_str()))
}
