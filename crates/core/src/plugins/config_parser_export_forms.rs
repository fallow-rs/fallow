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
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{
    binding_counts, clear_program_caches, drop_overridden_properties, holds_one_stable_object,
    mutated_receiver, node_count,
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

/// The maximum number of calls that one program resolves.
const MAX_CALLS: usize = 64;

/// Rewrite each export of a parsed config.
pub(super) fn normalize_exports<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    normalize_export_syntax(allocator, program);
    normalize_exported_value(allocator, program);
}

/// Rewrite the export syntax that has the same meaning as `export default` or
/// `module.exports =`:
///
/// - `export { config as default }`;
/// - `export = config`;
/// - `exports = module.exports = config` and `module.exports = exports = config`.
fn normalize_export_syntax<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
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
/// - `module.exports = make()` exports the value that the function `make`
///   returns, or the function itself when it has more statements, because each
///   reader reads the object or the list that an exported function returns;
/// - `Object.assign({}, base, { entry })` becomes `{ ...base, entry }`.
///
/// A call stays when the file does not show its value: an argument that holds
/// a config is not known, or a later statement changes a name that the call
/// uses.
fn normalize_exported_value<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    clear_program_caches();
    let assigns_objects = program.source_text.contains("assign") && !binds_object(program);
    let mut calls_left = MAX_CALLS;
    for index in 0..program.body.len() {
        // The exported value leaves the program while the program is read.
        let Some(mut value) =
            exported_value_mut(&mut program.body[index]).map(|value| value.take_in(&allocator))
        else {
            continue;
        };
        let mut rewriter = ExportRewriter {
            allocator,
            budget: program.source_text.len(),
            program,
            assigns_objects,
            calls_left,
        };
        let at = Position {
            statement: index,
            depth: MAX_CONFIG_WRAPPER_DEPTH,
            hops: MAX_NAME_HOPS,
        };
        rewriter.rewrite(&mut value, at);
        calls_left = rewriter.calls_left;
        if let Some(slot) = exported_value_mut(&mut program.body[index]) {
            *slot = value;
        }
    }
    clear_program_caches();
    if assigns_objects {
        ObjectFlattener { allocator }.visit_program(program);
    }
}

/// Whether the program declares its own `Object`.
fn binds_object(program: &Program<'_>) -> bool {
    let mut names = BoundNames::default();
    names.visit_program(program);
    names.0.contains("Object")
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

/// Where the rewriter reads a value.
#[derive(Clone, Copy)]
struct Position {
    /// The index of the top-level statement that evaluates the value.
    statement: usize,
    /// The number of nested helper calls that can still follow.
    depth: u8,
    /// The number of names that can still follow.
    hops: u8,
}

struct ExportRewriter<'p, 'a> {
    allocator: &'a Allocator,
    program: &'p mut Program<'a>,
    /// Whether `Object` is the global of JavaScript.
    assigns_objects: bool,
    /// Each call reads the program, so the number of calls has a limit.
    calls_left: usize,
    /// The number of AST nodes that the copies can still have.
    budget: usize,
}

impl<'a> ExportRewriter<'_, 'a> {
    fn rewrite(&mut self, value: &mut Expression<'a>, at: Position) {
        let value = value.get_inner_expression_mut();
        match value {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if find_function_declaration(self.program, name).is_some() {
                    if self.called_names(value).is_empty()
                        && let Some(function) = self.take_declared_function(name)
                    {
                        *value = function;
                    }
                } else if at.hops > 0 {
                    self.rewrite_variable(name, at);
                }
            }
            Expression::AwaitExpression(awaited) => {
                self.rewrite(&mut awaited.argument, at);
                if !matches!(
                    awaited.argument.get_inner_expression(),
                    Expression::Identifier(_) | Expression::CallExpression(_)
                ) {
                    *value = awaited.argument.take_in(&self.allocator);
                }
            }
            Expression::ArrayExpression(array) => {
                for element in &mut array.elements {
                    if let Some(element) = element.as_expression_mut() {
                        self.rewrite_element(element, at.statement);
                    }
                }
            }
            Expression::CallExpression(call)
                if is_merge_config_callee(&call.callee)
                    || is_define_config_callee(&call.callee) =>
            {
                if let Some(depth) = at.depth.checked_sub(1) {
                    for argument in &mut call.arguments {
                        if let Some(argument) = argument.as_expression_mut() {
                            self.rewrite(argument, Position { depth, ..at });
                        }
                    }
                }
            }
            Expression::CallExpression(_) if is_object_assign_call(value) => {
                if self.assigns_objects && !self.changes_after(value, at.statement) {
                    self.add_new_target(value);
                }
            }
            Expression::CallExpression(_) => {
                if let Some(result) = self.called_value(value, at.statement, false) {
                    *value = result;
                    if is_object_assign_call(value) {
                        self.rewrite(value, at);
                    }
                }
            }
            _ => {}
        }
    }

    /// Rewrite a call in an exported list. A reader reads each literal of the
    /// list, so a call that gives a function stays.
    fn rewrite_element(&mut self, element: &mut Expression<'a>, statement: usize) {
        if matches!(element, Expression::CallExpression(_))
            && !is_object_assign_call(element)
            && let Some(result) = self.called_value(element, statement, true)
            && is_literal(&result)
        {
            *element = result;
            if self.assigns_objects && is_object_assign_call(element) {
                self.add_new_target(element);
            }
        }
    }

    /// Rewrite the value of the top-level variable `name` in its place, and
    /// the values that a statement adds to its list.
    fn rewrite_variable(&mut self, name: &str, at: Position) {
        let Some(statement) = self
            .program
            .body
            .iter_mut()
            .position(|statement| variable_init_in(statement, name).is_some())
        else {
            return;
        };
        let Some(mut init) = variable_init_in(&mut self.program.body[statement], name)
            .map(|init| init.take_in(&self.allocator))
        else {
            return;
        };
        let original = init.clone_in(self.allocator);
        let at = Position {
            statement,
            hops: at.hops - 1,
            ..at
        };
        self.rewrite(&mut init, at);
        // The readers apply later changes to a literal, but not to a function.
        if is_function(&init)
            && !is_function(&original)
            && changed_names_after(self.program, statement).contains(name)
        {
            init = original;
        }
        let is_list = matches!(init.get_inner_expression(), Expression::ArrayExpression(_));
        if let Some(slot) = variable_init_in(&mut self.program.body[statement], name) {
            *slot = init;
        }
        if is_list {
            self.rewrite_added_elements(name);
        }
    }

    /// Rewrite the calls in `name.push(...)` and `name.unshift(...)`.
    fn rewrite_added_elements(&mut self, name: &str) {
        for index in 0..self.program.body.len() {
            let Some(call) = adding_call(&mut self.program.body[index], name) else {
                continue;
            };
            let mut arguments = std::mem::replace(
                &mut call.arguments,
                oxc_allocator::Vec::new_in(&self.allocator),
            );
            for argument in &mut arguments {
                if let Some(argument) = argument.as_expression_mut() {
                    self.rewrite_element(argument, index);
                }
            }
            if let Some(call) = adding_call(&mut self.program.body[index], name) {
                call.arguments = arguments;
            }
        }
    }

    /// Change `Object.assign(base, source)` to `Object.assign({}, base, source)`.
    /// An existing target keeps its own keys, as a first source does.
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

    /// Whether a statement after `statement` changes a name in `value`.
    fn changes_after(&self, value: &Expression<'a>, statement: usize) -> bool {
        let changed = changed_names_after(self.program, statement);
        !changed.is_empty() && !referenced_names(value).is_disjoint(&changed)
    }

    /// The value of a call to a function of this file, with a copy of each
    /// argument in the place of its parameter: the returned literal, or the
    /// function when it has more statements. `needs_literal` is true when no
    /// reader follows a function in the place of the call.
    fn called_value(
        &mut self,
        value: &Expression<'a>,
        statement: usize,
        needs_literal: bool,
    ) -> Option<Expression<'a>> {
        self.calls_left = self.calls_left.checked_sub(1)?;
        let Expression::CallExpression(call) = value else {
            return None;
        };
        let name = match call.callee.get_inner_expression() {
            Expression::Identifier(id) => Some(id.name.as_str()),
            // The parameters of a function in the call are not in the program.
            callee if is_function(callee) && call.arguments.is_empty() => None,
            _ => return None,
        };
        let mut function = match name {
            Some(name) => self.function_copy(name)?,
            None => call.callee.get_inner_expression().clone_in(self.allocator),
        };
        let mut resolved = self.bind_arguments(name, call, &mut function)?;
        // The readers find the locals of a function when the program has one
        // copy of it.
        let is_only_copy =
            !needs_literal && name.is_none_or(|name| !self.called_names(value).contains_key(name));
        let mut result =
            returned_literal(&function).map(|literal| literal.clone_in(self.allocator));
        if result.is_none()
            && !is_only_copy
            && let Some((literal, has_all_locals)) = self.returned_with_locals(&function)
        {
            result = Some(literal);
            resolved &= has_all_locals;
        }
        // The arguments of the call are the config when the function does not
        // show what it does with them.
        if self.has_config_argument(value, call) && !(resolved && result.is_some()) {
            return None;
        }
        if self.changes_after(value, statement) || self.changes_after(&function, statement) {
            return None;
        }
        if result.is_some() {
            return result;
        }
        if is_only_copy && let Some(name) = name {
            self.remove_function(name);
        }
        Some(function)
    }

    /// The literal that a function returns after its `const` declarations, with
    /// a copy of each local in the place of its name, and whether each use of a
    /// local has its value.
    fn returned_with_locals(
        &mut self,
        function: &Expression<'a>,
    ) -> Option<(Expression<'a>, bool)> {
        let (Statement::ReturnStatement(returned), declarations) =
            function_statements(function)?.split_last()?
        else {
            return None;
        };
        let mut locals = Vec::new();
        for statement in declarations {
            let Statement::VariableDeclaration(declaration) = statement else {
                return None;
            };
            for declarator in &declaration.declarations {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                    return None;
                };
                locals.push((id.name.as_str(), declarator.init.as_ref()?));
            }
        }
        let counts = binding_counts(self.program, locals.iter().map(|(name, _)| *name), false);
        if counts.values().any(|count| !count.is_stable(false)) {
            return None;
        }
        let mut binder = ArgumentBinder {
            allocator: self.allocator,
            program: self.program,
            values: FxHashMap::default(),
            resolved: true,
            budget: &mut self.budget,
        };
        for (name, init) in locals {
            let mut init = init.clone_in(self.allocator);
            binder.visit_expression(&mut init);
            binder
                .values
                .insert(name.to_owned(), self.allocator.alloc(init));
        }
        let mut result = returned.argument.as_ref()?.clone_in(self.allocator);
        binder.visit_expression(&mut result);
        is_literal(&result).then_some((result, binder.resolved))
    }

    /// Whether the reader of a wrapper call finds a config in the arguments.
    fn has_config_argument(&self, value: &Expression<'a>, call: &CallExpression<'a>) -> bool {
        with_budget(|budget| resolve_call_config_object(self.program, value, budget)).is_some()
            || call
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .any(|argument| {
                    let argument = argument.get_inner_expression();
                    let named = match argument {
                        Expression::Identifier(id) => find_variable_init(self.program, &id.name),
                        _ => None,
                    };
                    matches!(
                        named.unwrap_or(argument).get_inner_expression(),
                        Expression::ArrayExpression(_)
                    )
                })
    }

    /// The number of calls of the function that `value` names or calls, in the
    /// rest of the program. The value itself is not in the program.
    fn called_names(&self, value: &Expression<'a>) -> FxHashMap<String, usize> {
        let mut counter = CallCounter {
            names: referenced_names(value),
            calls: FxHashMap::default(),
        };
        counter.visit_program(self.program);
        counter.calls
    }

    /// A copy of the only function with the name `name`.
    fn function_copy(&mut self, name: &str) -> Option<Expression<'a>> {
        if !self.is_unchanged_name(name) {
            return None;
        }
        let function = match find_function_declaration(self.program, name) {
            Some(function) if function.body.is_some() => {
                let mut function = function.clone_in(self.allocator);
                function.r#type = FunctionType::FunctionExpression;
                function.id = None;
                Expression::FunctionExpression(oxc_allocator::Box::new_in(
                    function,
                    &self.allocator,
                ))
            }
            Some(_) => return None,
            None => {
                let init = find_variable_init(self.program, name)?.get_inner_expression();
                if !is_function(init) {
                    return None;
                }
                init.clone_in(self.allocator)
            }
        };
        let is_generator =
            matches!(&function, Expression::FunctionExpression(function) if function.generator);
        self.budget = self.budget.checked_sub(node_count(&function))?;
        (!is_generator).then_some(function)
    }

    fn is_unchanged_name(&self, name: &str) -> bool {
        binding_counts(self.program, [name], false)
            .get(name)
            .is_some_and(|count| count.is_stable(true))
    }

    /// Put a copy of each argument in the place of its parameter. Returns
    /// whether each use of an argument has its value. `None` when the name of a
    /// parameter also names another value, because a reader can mix them up.
    fn bind_arguments(
        &mut self,
        name: Option<&str>,
        call: &CallExpression<'a>,
        function: &mut Expression<'a>,
    ) -> Option<bool> {
        let params = match function {
            Expression::ArrowFunctionExpression(arrow) => arrow.params.clone_in(self.allocator),
            Expression::FunctionExpression(function) => function.params.clone_in(self.allocator),
            _ => return None,
        };
        let mut names = BoundNames::default();
        names.visit_formal_parameters(&params);
        // The copy of a declared function adds no binding to the program.
        let bindings = usize::from(name.is_some());
        let counts = binding_counts(self.program, names.0.iter().map(String::as_str), false);
        if counts.values().any(|count| count.bindings() != bindings) {
            return None;
        }
        let mut binder = ArgumentBinder {
            allocator: self.allocator,
            program: self.program,
            values: FxHashMap::default(),
            resolved: params.rest.is_none() && !call.arguments.iter().any(Argument::is_spread),
            budget: &mut self.budget,
        };
        if binder.resolved {
            for (param, argument) in params.items.iter().zip(&call.arguments) {
                if let Some(argument) = argument.as_expression() {
                    binder.bind(&param.pattern, argument);
                }
            }
        }
        binder.values.retain(|name, _| {
            counts
                .get(name.as_str())
                .is_some_and(|count| count.is_stable(false))
        });
        let has_changed_parameter = counts.values().any(|count| !count.is_stable(false));
        binder.resolved &= !has_changed_parameter;
        binder.visit_expression(function);
        Some(binder.resolved)
    }

    /// Take the top-level `function name() {}` as a function expression.
    fn take_declared_function(&mut self, name: &str) -> Option<Expression<'a>> {
        let function = self.function_copy(name)?;
        self.remove_function(name);
        Some(function)
    }

    /// Remove the body of the function `name`. The name keeps its binding.
    fn remove_function(&mut self, name: &str) {
        for statement in &mut self.program.body {
            if let Some(init) = variable_init_in(statement, name) {
                let _ = init.take_in(&self.allocator);
                break;
            }
            let function = match statement {
                Statement::FunctionDeclaration(function) => function,
                Statement::ExportDeclaration(export) => match &mut export.declaration {
                    Declaration::FunctionDeclaration(function) => function,
                    _ => continue,
                },
                _ => continue,
            };
            if function.id.as_ref().is_some_and(|id| id.name == name) {
                function.body = None;
                function.params.items.clear();
                break;
            }
        }
        clear_program_caches();
    }
}

fn is_function(value: &Expression<'_>) -> bool {
    matches!(
        value.get_inner_expression(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    )
}

/// Whether `value` is an object or array literal, also through `Object.assign`.
fn is_literal(value: &Expression<'_>) -> bool {
    let value = value.get_inner_expression();
    matches!(
        value,
        Expression::ObjectExpression(_) | Expression::ArrayExpression(_)
    ) || is_object_assign_call(value)
}

fn function_statements<'e, 'a>(function: &'e Expression<'a>) -> Option<&'e [Statement<'a>]> {
    match function {
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => Some(&body.statements),
            _ => None,
        },
        Expression::FunctionExpression(function) => Some(&function.body.as_ref()?.statements),
        _ => None,
    }
}

/// The literal that a function returns in its only statement.
fn returned_literal<'e, 'a>(function: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    if let Expression::ArrowFunctionExpression(arrow) = function
        && let Some(value) = arrow.body.as_expression()
    {
        return Some(value).filter(|value| is_literal(value));
    }
    match function_statements(function)? {
        [Statement::ReturnStatement(returned)] => {
            returned.argument.as_ref().filter(|value| is_literal(value))
        }
        _ => None,
    }
}

/// The init of the variable `name` that `statement` declares.
fn variable_init_in<'p, 'a>(
    statement: &'p mut Statement<'a>,
    name: &str,
) -> Option<&'p mut Expression<'a>> {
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
}

/// The call in a `name.push(...)` or `name.unshift(...)` statement.
fn adding_call<'p, 'a>(
    statement: &'p mut Statement<'a>,
    name: &str,
) -> Option<&'p mut CallExpression<'a>> {
    let Statement::ExpressionStatement(statement) = statement else {
        return None;
    };
    let Expression::CallExpression(call) = &mut statement.expression else {
        return None;
    };
    let adds = matches!(&call.callee, Expression::StaticMemberExpression(member)
        if matches!(member.property.name.as_str(), "push" | "unshift")
            && matches!(&member.object, Expression::Identifier(id) if id.name == name));
    adds.then_some(call)
}

/// The names that `value` reads.
fn referenced_names(value: &Expression<'_>) -> FxHashSet<String> {
    let mut names = ReferencedNames::default();
    names.visit_expression(value);
    names.0
}

#[derive(Default)]
struct ReferencedNames(FxHashSet<String>);

impl<'a> Visit<'a> for ReferencedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.0.insert(id.name.to_string());
    }
}

#[derive(Default)]
struct BoundNames(FxHashSet<String>);

impl<'a> Visit<'a> for BoundNames {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.0.insert(id.name.to_string());
    }
}

/// Counts the calls of each name in `names`.
struct CallCounter {
    names: FxHashSet<String>,
    calls: FxHashMap<String, usize>,
}

impl<'a> Visit<'a> for CallCounter {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &call.callee
            && self.names.contains(id.name.as_str())
        {
            *self.calls.entry(id.name.to_string()).or_default() += 1;
        }
        walk::walk_call_expression(self, call);
    }
}

/// The names that the statements after `statement` change, with a write or a
/// mutating call.
fn changed_names_after(program: &Program<'_>, statement: usize) -> FxHashSet<String> {
    let mut changes = ChangedNames::default();
    for later in program.body.iter().skip(statement + 1) {
        changes.visit_statement(later);
    }
    changes.names
}

#[derive(Default)]
struct ChangedNames {
    names: FxHashSet<String>,
    write_depth: usize,
}

impl<'a> Visit<'a> for ChangedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.write_depth > 0 {
            self.names.insert(id.name.to_string());
        }
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        self.write_depth += 1;
        walk::walk_assignment_target(self, target);
        self.write_depth -= 1;
    }

    fn visit_update_expression(&mut self, expression: &UpdateExpression<'a>) {
        self.write_depth += 1;
        walk::walk_update_expression(self, expression);
        self.write_depth -= 1;
    }

    fn visit_unary_expression(&mut self, expression: &UnaryExpression<'a>) {
        let writes = usize::from(expression.operator == UnaryOperator::Delete);
        self.write_depth += writes;
        walk::walk_unary_expression(self, expression);
        self.write_depth -= writes;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(name) = mutated_receiver(call) {
            self.names.insert(name.to_owned());
        }
        walk::walk_call_expression(self, call);
    }
}

/// The value of one key of an argument.
enum KeyValue<'e, 'a> {
    Value(&'e Expression<'a>),
    /// The object does not have the key.
    Absent,
    /// The file does not show the value.
    Unknown,
}

/// The value of `key` in `value`, through the constants of the program and the
/// spreads of the object.
fn key_value<'e, 'a>(
    program: &'e Program<'a>,
    value: &'e Expression<'a>,
    key: &str,
    hops: u8,
) -> KeyValue<'e, 'a> {
    let Some(hops) = hops.checked_sub(1) else {
        return KeyValue::Unknown;
    };
    let object = match value.get_inner_expression() {
        Expression::ObjectExpression(object) => object,
        Expression::Identifier(id) if holds_one_stable_object(program, &id.name, false) => {
            return match find_variable_init(program, &id.name) {
                Some(init) => key_value(program, init, key, hops),
                None => KeyValue::Unknown,
            };
        }
        _ => return KeyValue::Unknown,
    };
    for property in object.properties.iter().rev() {
        match property {
            ObjectPropertyKind::SpreadProperty(spread) => {
                match key_value(program, &spread.argument, key, hops) {
                    KeyValue::Absent => {}
                    found => return found,
                }
            }
            ObjectPropertyKind::ObjectProperty(property) => {
                match static_property_name(&property.key) {
                    Some(name) if name == key => return KeyValue::Value(&property.value),
                    Some(_) => {}
                    None => return KeyValue::Unknown,
                }
            }
            ObjectPropertyKind::MethodProperty(property) => {
                if static_property_name(&property.key).is_none_or(|name| name == key) {
                    return KeyValue::Unknown;
                }
            }
        }
    }
    KeyValue::Absent
}

fn static_property_name(key: &PropertyKey<'_>) -> Option<String> {
    key.static_name()?.as_str().map(str::to_owned)
}

/// Puts a copy of the argument in the place of each parameter name, and a copy
/// of the value of `argument.key` in the place of `parameter.key`. The copies
/// take their number of nodes from `budget`.
struct ArgumentBinder<'e, 'a> {
    allocator: &'a Allocator,
    program: &'e Program<'a>,
    values: FxHashMap<String, &'e Expression<'a>>,
    /// Whether each use of an argument has its value.
    resolved: bool,
    budget: &'e mut usize,
}

impl<'e, 'a> ArgumentBinder<'e, 'a> {
    fn bind(&mut self, pattern: &'e BindingPattern<'a>, argument: &'e Expression<'a>) {
        let pattern = match pattern {
            BindingPattern::BindingIdentifier(id) => {
                self.values.insert(id.name.to_string(), argument);
                return;
            }
            BindingPattern::ObjectPattern(pattern) if pattern.rest.is_none() => pattern,
            _ => {
                self.resolved = false;
                return;
            }
        };
        for property in &pattern.properties {
            let (local, default) = match &property.value {
                BindingPattern::AssignmentPattern(value) => (&value.left, Some(&value.right)),
                value => (value, None),
            };
            let value = match static_property_name(&property.key) {
                Some(key) => key_value(self.program, argument, &key, MAX_NAME_HOPS),
                None => KeyValue::Unknown,
            };
            let value = match value {
                KeyValue::Value(value) if !is_undefined(value) => Some(value),
                KeyValue::Value(_) | KeyValue::Absent => default,
                KeyValue::Unknown => {
                    self.resolved = false;
                    continue;
                }
            };
            match (local, value) {
                (BindingPattern::BindingIdentifier(id), Some(value)) => {
                    self.values.insert(id.name.to_string(), value);
                }
                (BindingPattern::BindingIdentifier(_), None) => {}
                _ => self.resolved = false,
            }
        }
    }

    /// The argument value that `value` reads.
    fn argument_for(&mut self, value: &Expression<'a>) -> Option<&'e Expression<'a>> {
        match value {
            Expression::Identifier(id) => self.values.get(id.name.as_str()).copied(),
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(id) = &member.object else {
                    return None;
                };
                let argument = *self.values.get(id.name.as_str())?;
                match key_value(
                    self.program,
                    argument,
                    member.property.name.as_str(),
                    MAX_NAME_HOPS,
                ) {
                    KeyValue::Value(value) => Some(value),
                    KeyValue::Absent => None,
                    KeyValue::Unknown => {
                        self.resolved = false;
                        None
                    }
                }
            }
            _ => None,
        }
    }
}

fn is_undefined(value: &Expression<'_>) -> bool {
    matches!(value.get_inner_expression(), Expression::Identifier(id) if id.name == "undefined")
}

impl<'a> VisitMut<'a> for ArgumentBinder<'_, 'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        let Some(argument) = self.argument_for(value) else {
            if matches!(value, Expression::Identifier(id) if id.name == "arguments") {
                self.resolved = false;
            }
            walk_mut::walk_expression(self, value);
            return;
        };
        if let Some(left) = self.budget.checked_sub(node_count(argument)) {
            *self.budget = left;
            *value = argument.clone_in(self.allocator);
        } else {
            self.resolved = false;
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
