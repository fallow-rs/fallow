//! Rewrite the equivalent export forms of a config file to the forms that the
//! config readers know.
//!
//! JavaScript has many ways to export one object: `export { config as default }`,
//! `module.exports = makeConfig()`, or `Object.assign({}, base, { entry })`.
//! Each reader looks for a default export, a `module.exports` assignment and an
//! object literal. This module changes the parsed program once, so no reader
//! needs its own code for the other forms. It never runs the code of the config.

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{
    binding_counts, clear_program_caches, drop_overridden_properties, last_static_property,
};
use super::merge_config::{is_define_config_callee, is_merge_config_callee};
use super::visitors::is_object_assign_call;
use super::wrapped_config::find_function_declaration;
use super::{
    MAX_CONFIG_WRAPPER_DEPTH, find_variable_init, is_module_exports_target,
    resolve_call_config_object, with_budget,
};

/// The maximum number of names that lead from the export to its value, as in
/// `const a = make(); const b = a; export default b`.
const MAX_NAME_HOPS: u8 = 4;

/// Rewrite the export syntax that has the same meaning as `export default` or
/// `module.exports =`:
///
/// - `export { config as default }`;
/// - `export = config`;
/// - `exports = module.exports = config` and `module.exports = exports = config`.
pub(super) fn normalize_export_syntax<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let builder = AstBuilder::new_fresh(allocator);
    let mut index = 0;
    while index < program.body.len() {
        let statement = &mut program.body[index];
        let default = match statement {
            Statement::ExportNamedDeclaration(export) => take_default_specifier(export)
                .map(|(span, name)| Expression::new_identifier(span, name, &builder)),
            Statement::TSExportAssignment(export) => Some(export.expression.take_in(&allocator)),
            Statement::ExpressionStatement(statement) => {
                unchain_module_exports(allocator, &mut statement.expression);
                None
            }
            _ => None,
        };
        if let Some(value) = default {
            let export = Statement::new_export_default_declaration(
                value.span(),
                ExportDefaultDeclarationKind::from(value),
                &builder,
            );
            let has_other_names = matches!(&program.body[index],
                Statement::ExportNamedDeclaration(export) if !export.specifiers.is_empty());
            if has_other_names {
                index += 1;
                program.body.insert(index, export);
            } else {
                program.body[index] = export;
            }
        }
        index += 1;
    }
}

/// Remove the `config as default` specifier and return the local name.
fn take_default_specifier<'a>(
    export: &mut ExportNamedDeclaration<'a>,
) -> Option<(oxc_span::Span, &'a str)> {
    if export.export_kind.is_type() {
        return None;
    }
    let index = export.specifiers.iter().position(|specifier| {
        !specifier.export_kind.is_type() && specifier.exported.name() == "default"
    })?;
    let ModuleExportName::IdentifierReference(local) = &export.specifiers[index].local else {
        return None;
    };
    let found = (local.span, local.name.as_str());
    export.specifiers.remove(index);
    Some(found)
}

/// Reduce a chain of assignments that includes `module.exports` to the one
/// assignment `module.exports = value`.
fn unchain_module_exports<'a>(allocator: &'a Allocator, expression: &mut Expression<'a>) {
    let mut current = &*expression;
    let mut sets_module_exports = false;
    let mut links = 0;
    while let Expression::AssignmentExpression(assign) = current {
        if assign.operator != AssignmentOperator::Assign {
            return;
        }
        sets_module_exports |= is_module_exports_target(&assign.left);
        links += 1;
        current = &assign.right;
    }
    if links < 2 || !sets_module_exports {
        return;
    }
    let mut target = None;
    while let Expression::AssignmentExpression(assign) = expression {
        if is_module_exports_target(&assign.left) {
            target = Some(assign.left.take_in(&allocator));
        }
        *expression = assign.right.take_in(&allocator);
    }
    if let Some(target) = target {
        let builder = AstBuilder::new_fresh(allocator);
        *expression = Expression::new_assignment_expression(
            expression.span(),
            AssignmentOperator::Assign,
            target,
            expression.take_in(&allocator),
            &builder,
        );
    }
}

/// Rewrite the exported value, and each object that `Object.assign` builds:
///
/// - `module.exports = make()` exports the function `make`, because each reader
///   reads the object or the list that an exported function returns;
/// - `Object.assign({}, base, { entry })` becomes `{ ...base, entry }`.
pub(super) fn normalize_exported_value<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    for index in 0..program.body.len() {
        // The exported value leaves the program while the program is read.
        let Some(mut value) =
            exported_value_mut(&mut program.body[index]).map(|value| value.take_in(&allocator))
        else {
            continue;
        };
        ExportRewriter { allocator, program }.rewrite(
            &mut value,
            MAX_CONFIG_WRAPPER_DEPTH,
            MAX_NAME_HOPS,
        );
        if let Some(slot) = exported_value_mut(&mut program.body[index]) {
            *slot = value;
        }
    }
    clear_program_caches();
    ObjectFlattener { allocator }.visit_program(program);
}

/// The value of `export default value` or `module.exports = value`.
pub(super) fn exported_value_mut<'p, 'a>(
    statement: &'p mut Statement<'a>,
) -> Option<&'p mut Expression<'a>> {
    match statement {
        Statement::ExportDefaultDeclaration(export) => export.declaration.as_expression_mut(),
        Statement::ExpressionStatement(statement) => match &mut statement.expression {
            Expression::AssignmentExpression(assign) if is_module_exports_target(&assign.left) => {
                Some(&mut assign.right)
            }
            _ => None,
        },
        _ => None,
    }
}

struct ExportRewriter<'p, 'a> {
    allocator: &'a Allocator,
    program: &'p mut Program<'a>,
}

impl<'a> ExportRewriter<'_, 'a> {
    fn rewrite(&mut self, value: &mut Expression<'a>, depth: u8, hops: u8) {
        let value = value.get_inner_expression_mut();
        match value {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(function) = self.take_declared_function(name) {
                    *value = function;
                } else if hops > 0 {
                    self.rewrite_variable(name, depth, hops - 1);
                }
            }
            Expression::AwaitExpression(awaited) => {
                self.rewrite(&mut awaited.argument, depth, hops);
                if is_function(&awaited.argument) {
                    *value = awaited.argument.take_in(&self.allocator);
                }
            }
            Expression::CallExpression(call)
                if is_merge_config_callee(&call.callee)
                    || is_define_config_callee(&call.callee) =>
            {
                if depth > 0 {
                    for argument in &mut call.arguments {
                        if let Some(argument) = argument.as_expression_mut() {
                            self.rewrite(argument, depth - 1, hops);
                        }
                    }
                }
            }
            Expression::CallExpression(_) if is_object_assign_call(value) => {
                // An existing target keeps its own keys, as a first source does.
                if hops == MAX_NAME_HOPS {
                    self.add_new_target(value);
                }
            }
            Expression::CallExpression(_) => {
                if let Some(function) = self.called_function(value) {
                    *value = function;
                }
            }
            _ => {}
        }
    }

    /// Rewrite the value of the top-level variable `name` in its place.
    fn rewrite_variable(&mut self, name: &str, depth: u8, hops: u8) {
        let Some(mut init) = self.take_init(name) else {
            return;
        };
        self.rewrite(&mut init, depth, hops);
        if let Some(slot) = variable_init_mut(self.program, name) {
            *slot = init;
        }
    }

    fn take_init(&mut self, name: &str) -> Option<Expression<'a>> {
        variable_init_mut(self.program, name).map(|init| init.take_in(&self.allocator))
    }

    /// Change `Object.assign(base, source)` to `Object.assign({}, base, source)`.
    fn add_new_target(&self, value: &mut Expression<'a>) {
        let Expression::CallExpression(call) = value else {
            return;
        };
        let has_name = call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(|target| {
                matches!(target.get_inner_expression(), Expression::Identifier(_))
            });
        if has_name {
            let builder = AstBuilder::new_fresh(self.allocator);
            let properties = oxc_allocator::Vec::new_in(&self.allocator);
            let target = Expression::new_object_expression(call.span, properties, &builder);
            call.arguments.insert(0, Argument::from(target));
        }
    }

    /// The function that `call` calls, with the arguments in the place of the
    /// parameters. `None` when the function is not in this file, or when an
    /// argument holds the config and the returned value does not show its use.
    fn called_function(&mut self, value: &mut Expression<'a>) -> Option<Expression<'a>> {
        let has_config_argument =
            with_budget(|budget| resolve_call_config_object(self.program, value, budget)).is_some();
        let Expression::CallExpression(call) = value else {
            return None;
        };
        let name = match call.callee.get_inner_expression() {
            Expression::Identifier(id) => Some(id.name.as_str()),
            callee if is_function(callee) => None,
            _ => return None,
        };
        let arguments = {
            let callee = match name {
                Some(name) => Callee::of_name(self.program, name)?,
                None => Callee::of_expression(&call.callee)?,
            };
            let arguments = self.bound_arguments(name, callee, call)?;
            if has_config_argument && !(arguments.complete && callee.returns_literal()) {
                return None;
            }
            arguments.values
        };
        let mut function = match name {
            Some(name) => self
                .take_declared_function(name)
                .or_else(|| self.take_init(name))?,
            None => call.callee.take_in(&self.allocator),
        };
        if !arguments.is_empty() {
            let mut binder = ArgumentBinder {
                allocator: self.allocator,
                values: arguments,
                budget: self.program.source_text.len(),
            };
            binder.visit_expression(&mut function);
        }
        // The function moved, so the facts of the old program do not apply.
        clear_program_caches();
        Some(function)
    }

    /// The argument that each parameter name stands for. `None` when the name
    /// of the function can stand for another value.
    fn bound_arguments(
        &self,
        name: Option<&str>,
        callee: Callee<'_, 'a>,
        call: &CallExpression<'a>,
    ) -> Option<BoundArguments<'a>> {
        let mut bound = BoundArguments {
            values: FxHashMap::default(),
            complete: !call.arguments.iter().any(Argument::is_spread)
                && callee.params.items.len() >= call.arguments.len(),
        };
        for (param, argument) in callee.params.items.iter().zip(&call.arguments) {
            let Some(argument) = argument.as_expression() else {
                break;
            };
            bound.bind(self.allocator, &param.pattern, argument);
        }
        let stable: FxHashSet<String> = {
            let names = bound.values.keys().map(String::as_str).chain(name);
            binding_counts(self.program, names, false)
                .into_iter()
                .filter(|(key, count)| {
                    count.is_stable(false) || (name == Some(*key) && count.is_stable(true))
                })
                .map(|(key, _)| key.to_owned())
                .collect()
        };
        if name.is_some_and(|name| !stable.contains(name)) {
            return None;
        }
        let count = bound.values.len();
        // The parameters of a function in the call are not in the program.
        if name.is_some() {
            bound.values.retain(|key, _| stable.contains(key));
        } else {
            bound.values.clear();
        }
        bound.complete &= bound.values.len() == count;
        Some(bound)
    }

    /// Take the top-level `function name() {}` as a function expression. The
    /// declaration stays without a body, so `name` keeps its binding.
    fn take_declared_function(&mut self, name: &str) -> Option<Expression<'a>> {
        find_function_declaration(self.program, name)?;
        let function = self.program.body.iter_mut().find_map(|statement| {
            let function = match statement {
                Statement::FunctionDeclaration(function) => function,
                Statement::ExportDeclaration(export) => match &mut export.declaration {
                    Declaration::FunctionDeclaration(function) => function,
                    _ => return None,
                },
                _ => return None,
            };
            let is_named = function.id.as_ref().is_some_and(|id| id.name == name);
            (is_named && function.body.is_some()).then_some(function)
        })?;
        let builder = AstBuilder::new_fresh(self.allocator);
        Some(Expression::new_function_expression(
            function.span,
            FunctionType::FunctionExpression,
            None,
            function.generator,
            function.r#async,
            false,
            None,
            None,
            oxc_allocator::Box::new_in(function.params.take_in(&self.allocator), &self.allocator),
            None,
            function.body.take(),
            &builder,
        ))
    }
}

fn is_function(value: &Expression<'_>) -> bool {
    matches!(
        value.get_inner_expression(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

fn variable_init_mut<'p, 'a>(
    program: &'p mut Program<'a>,
    name: &str,
) -> Option<&'p mut Expression<'a>> {
    program.body.iter_mut().find_map(|statement| {
        let declaration = match statement {
            Statement::VariableDeclaration(declaration) => declaration,
            Statement::ExportDeclaration(export) => match &mut export.declaration {
                Declaration::VariableDeclaration(declaration) => declaration,
                _ => return None,
            },
            _ => return None,
        };
        declaration.declarations.iter_mut().find_map(|declarator| {
            let is_named = matches!(&declarator.id,
                BindingPattern::BindingIdentifier(id) if id.name == name);
            is_named.then_some(declarator.init.as_mut()).flatten()
        })
    })
}

/// A function of the config file that the exported call runs.
#[derive(Clone, Copy)]
struct Callee<'e, 'a> {
    params: &'e FormalParameters<'a>,
    body: CalleeBody<'e, 'a>,
}

#[derive(Clone, Copy)]
enum CalleeBody<'e, 'a> {
    Statements(&'e [Statement<'a>]),
    Value(&'e Expression<'a>),
}

impl<'e, 'a> Callee<'e, 'a> {
    fn of_name(program: &'e Program<'a>, name: &str) -> Option<Self> {
        match find_function_declaration(program, name) {
            Some(function) => Self::of_function(function),
            None => Self::of_expression(find_variable_init(program, name)?),
        }
    }

    fn of_expression(value: &'e Expression<'a>) -> Option<Self> {
        match value.get_inner_expression() {
            Expression::FunctionExpression(function) => Self::of_function(function),
            Expression::ArrowFunctionExpression(arrow) => Some(Self {
                params: &arrow.params,
                body: match &arrow.body {
                    ArrowFunctionBody::FunctionBody(body) => {
                        CalleeBody::Statements(&body.statements)
                    }
                    body => CalleeBody::Value(body.as_expression()?),
                },
            }),
            _ => None,
        }
    }

    fn of_function(function: &'e Function<'a>) -> Option<Self> {
        if function.generator {
            return None;
        }
        Some(Self {
            params: &function.params,
            body: CalleeBody::Statements(&function.body.as_ref()?.statements),
        })
    }

    /// Whether the function returns an object or array literal, also through
    /// `Object.assign` or one variable of the function.
    fn returns_literal(self) -> bool {
        let statements = match self.body {
            CalleeBody::Value(value) => return is_literal(value),
            CalleeBody::Statements(statements) => statements,
        };
        let returned = statements.iter().find_map(|statement| match statement {
            Statement::ReturnStatement(returned) => returned.argument.as_ref(),
            _ => None,
        });
        let Some(returned) = returned else {
            return false;
        };
        let Expression::Identifier(id) = returned.get_inner_expression() else {
            return is_literal(returned);
        };
        statements
            .iter()
            .filter_map(|statement| match statement {
                Statement::VariableDeclaration(declaration) => Some(&declaration.declarations),
                _ => None,
            })
            .flatten()
            .any(|declarator| {
                matches!(&declarator.id,
                    BindingPattern::BindingIdentifier(local) if local.name == id.name)
                    && declarator.init.as_ref().is_some_and(is_literal)
            })
    }
}

fn is_literal(value: &Expression<'_>) -> bool {
    let value = value.get_inner_expression();
    matches!(
        value,
        Expression::ObjectExpression(_) | Expression::ArrayExpression(_)
    ) || is_object_assign_call(value)
}

/// The arguments of one call, by parameter name.
struct BoundArguments<'a> {
    values: FxHashMap<String, Expression<'a>>,
    /// Whether each argument has a parameter name for each part of its value.
    complete: bool,
}

impl<'a> BoundArguments<'a> {
    fn bind(
        &mut self,
        allocator: &'a Allocator,
        pattern: &BindingPattern<'a>,
        argument: &Expression<'a>,
    ) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.values
                    .insert(id.name.to_string(), argument.clone_in(allocator));
            }
            BindingPattern::ObjectPattern(pattern) => {
                let Expression::ObjectExpression(object) = argument.get_inner_expression() else {
                    self.complete = false;
                    return;
                };
                self.complete &= pattern.rest.is_none();
                for property in &pattern.properties {
                    let (local, default) = match &property.value {
                        BindingPattern::AssignmentPattern(value) => {
                            (&value.left, Some(&value.right))
                        }
                        value => (value, None),
                    };
                    let key = property.key.static_name();
                    let value = key
                        .as_ref()
                        .and_then(|key| last_static_property(object, key.as_str()?))
                        .or(default);
                    match (local, value) {
                        (BindingPattern::BindingIdentifier(id), Some(value)) => {
                            self.values
                                .insert(id.name.to_string(), value.clone_in(allocator));
                        }
                        (BindingPattern::BindingIdentifier(_), None) => {}
                        _ => self.complete = false,
                    }
                }
            }
            _ => self.complete = false,
        }
    }
}

/// Puts a copy of the argument in the place of each parameter name, and a copy
/// of `argument.key` in the place of `parameter.key`. The copies have at most
/// `budget` bytes of source text, so the program grows by a fixed factor.
struct ArgumentBinder<'a> {
    allocator: &'a Allocator,
    values: FxHashMap<String, Expression<'a>>,
    budget: usize,
}

impl<'a> ArgumentBinder<'a> {
    fn argument_for(&mut self, value: &Expression<'a>) -> Option<Expression<'a>> {
        let argument = match value {
            Expression::Identifier(id) => self.values.get(id.name.as_str())?,
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(id) = &member.object else {
                    return None;
                };
                match self.values.get(id.name.as_str())?.get_inner_expression() {
                    Expression::ObjectExpression(object) => {
                        last_static_property(object, member.property.name.as_str())?
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        self.budget = self
            .budget
            .checked_sub(argument.span().size() as usize + 1)?;
        Some(argument.clone_in(self.allocator))
    }
}

impl<'a> VisitMut<'a> for ArgumentBinder<'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        if let Some(argument) = self.argument_for(value) {
            *value = argument;
        } else {
            walk_mut::walk_expression(self, value);
        }
    }

    fn visit_object_expression(&mut self, object: &mut ObjectExpression<'a>) {
        let has_argument = object.properties.iter().any(|property| {
            matches!(property, ObjectPropertyKind::SpreadProperty(spread)
                if matches!(&spread.argument, Expression::Identifier(id)
                    if self.values.contains_key(id.name.as_str())))
        });
        walk_mut::walk_object_expression(self, object);
        if has_argument {
            splice_literal_spreads(self.allocator, object);
        }
    }

    fn visit_object_property(&mut self, property: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, property);
        property.shorthand &= matches!(property.value, Expression::Identifier(_));
    }
}

/// Changes each `Object.assign({}, a, { b })` to `{ ...a, b }`.
struct ObjectFlattener<'a> {
    allocator: &'a Allocator,
}

impl<'a> VisitMut<'a> for ObjectFlattener<'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        // The inner calls first, so a nested call is a new object too.
        walk_mut::walk_expression(self, value);
        if let Some(object) = self.assigned_object(value) {
            *value = object;
        }
    }
}

impl<'a> ObjectFlattener<'a> {
    /// The object with a spread for each argument of an `Object.assign` call
    /// that has a new object as its target.
    fn assigned_object(&self, value: &mut Expression<'a>) -> Option<Expression<'a>> {
        if !is_object_assign_call(value) {
            return None;
        }
        let Expression::CallExpression(call) = value else {
            return None;
        };
        let target = call.arguments.first()?.as_expression()?;
        let has_new_target = matches!(
            target.get_inner_expression(),
            Expression::ObjectExpression(_)
        );
        if !has_new_target || call.arguments.iter().any(Argument::is_spread) {
            return None;
        }
        let builder = AstBuilder::new_fresh(self.allocator);
        let arguments = std::mem::replace(
            &mut call.arguments,
            oxc_allocator::Vec::new_in(&self.allocator),
        );
        let properties = arguments.into_iter().map(|argument| {
            let argument = argument.into_expression();
            ObjectPropertyKind::new_spread_property(argument.span(), argument, &builder)
        });
        let mut object = Expression::new_object_expression(
            call.span,
            oxc_allocator::Vec::from_iter_in(properties, &self.allocator),
            &builder,
        );
        if let Expression::ObjectExpression(object) = &mut object {
            splice_literal_spreads(self.allocator, object);
        }
        Some(object)
    }
}

/// Put the properties of each `...{ a }` in the object that holds the spread.
fn splice_literal_spreads<'a>(allocator: &'a Allocator, object: &mut ObjectExpression<'a>) {
    let is_literal_spread = |property: &ObjectPropertyKind<'a>| {
        matches!(property, ObjectPropertyKind::SpreadProperty(spread)
                if matches!(spread.argument.get_inner_expression(), Expression::ObjectExpression(_)))
    };
    if !object.properties.iter().any(is_literal_spread) {
        return;
    }
    let old = std::mem::replace(
        &mut object.properties,
        oxc_allocator::Vec::new_in(&allocator),
    );
    for mut property in old {
        if let ObjectPropertyKind::SpreadProperty(spread) = &mut property
            && let Expression::ObjectExpression(literal) =
                spread.argument.get_inner_expression_mut()
        {
            object.properties.append(&mut literal.properties);
        } else {
            object.properties.push(property);
        }
    }
    let mut copied = vec![true; object.properties.len()];
    drop_overridden_properties(object, &mut copied);
}

#[cfg(test)]
#[path = "config_parser_export_forms_tests.rs"]
mod tests;
