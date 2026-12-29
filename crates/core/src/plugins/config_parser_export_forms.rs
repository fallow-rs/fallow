//! Rewrite the equivalent export forms of a config file to the forms that the
//! config readers know.
//!
//! JavaScript has many ways to export one object: `export { config as default }`,
//! `module.exports = makeConfig()`, or `Object.assign({}, base, { entry })`.
//! Each reader looks for a default export, a `module.exports` assignment and an
//! object literal. This module changes the parsed program once, so no reader
//! needs its own code for the other forms. It never runs the code of the config.

use std::cell::Cell;
use std::rc::Rc;

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{binding_counts, clear_program_caches, mutated_receiver, node_count};
use super::merge_config::{is_define_config_callee, is_merge_config_callee};
use super::visitors::is_object_assign_call;
use super::wrapped_config::find_function_declaration;
use super::{
    MAX_CONFIG_WRAPPER_DEPTH, is_module_exports_target, resolve_call_config_object,
    top_level_variable_declarations, with_budget,
};

/// The maximum number of names that lead from the export to its value, as in
/// `const a = make(); const b = a; export default b`.
const MAX_NAME_HOPS: u8 = 4;

/// The maximum number of calls that one program resolves.
const MAX_CALLS: usize = 64;

/// The most object properties that one call reads to find the values of its
/// parameters.
const MAX_KEY_STEPS: usize = 16_384;

/// Which rewrites a pass can make.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// For the readers that accept only literal values: each object of the
    /// result has all its keys, and no spread.
    Literal,
    /// For the other readers, which also follow names, spreads and functions.
    Config,
}

/// Rewrite each export of a parsed config to a default export or a
/// `module.exports` assignment, with an object literal when the file shows it.
pub(super) fn normalize_exports<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    if !changes_exported_keys(program) {
        normalize_export_syntax(allocator, program);
        normalize_exported_value(allocator, program, Stage::Literal);
    }
}

/// Rewrite the exports that need a reader which follows names and functions.
pub(super) fn normalize_config_exports<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    if !changes_exported_keys(program) {
        normalize_exported_value(allocator, program, Stage::Config);
    }
}

/// Whether a statement such as `module.exports.entry = value` changes a key
/// that an object of the program has. No reader follows such a write, so the
/// exports of the program stay.
fn changes_exported_keys(program: &Program<'_>) -> bool {
    let mut changes = ChangedNames::default();
    changes.visit_program(program);
    if changes.has_unknown_export_key || changes.export_keys.is_empty() {
        return changes.has_unknown_export_key;
    }
    let mut finder = KeyFinder {
        keys: &changes.export_keys,
        found: false,
    };
    finder.visit_program(program);
    finder.found
}

struct KeyFinder<'k> {
    keys: &'k FxHashSet<String>,
    found: bool,
}

impl<'a> Visit<'a> for KeyFinder<'_> {
    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        self.found |= object
            .properties
            .iter()
            .filter_map(property_name)
            .any(|name| self.keys.contains(&name));
        walk::walk_object_expression(self, object);
    }
}

/// Rewrite the export syntax that has the same meaning as `export default` or
/// `module.exports =`:
///
/// - `export { config as default }`;
/// - `export = config`;
/// - `exports = module.exports = config` and `module.exports = exports = config`.
///
/// `export { config as default }` stays when the file assigns a new value to
/// `config`, because the export has the last value.
fn normalize_export_syntax<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let builder = AstBuilder::new_fresh(allocator);
    let has_one_value = default_specifier_name(program)
        .is_none_or(|name| !reassigned_names(program).contains(name));
    let mut index = 0;
    while index < program.body.len() {
        let statement = &mut program.body[index];
        let default = match statement {
            Statement::ExportNamedDeclaration(export) if has_one_value => {
                take_default_specifier(export)
                    .map(|(span, name)| Expression::new_identifier(span, name, &builder))
            }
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

fn reassigned_names(program: &Program<'_>) -> FxHashSet<String> {
    let mut changes = ChangedNames::default();
    changes.visit_program(program);
    changes.reassigned
}

fn default_specifier_name<'a>(program: &Program<'a>) -> Option<&'a str> {
    program.body.iter().find_map(|statement| {
        let Statement::ExportNamedDeclaration(export) = statement else {
            return None;
        };
        export.specifiers.iter().find_map(|specifier| {
            let ModuleExportName::IdentifierReference(local) = &specifier.local else {
                return None;
            };
            (specifier.exported.name() == "default").then_some(local.name.as_str())
        })
    })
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
/// assignment `module.exports = value`. A chain that also sets another
/// name stays, because a later write to that name changes the exported object.
fn unchain_module_exports<'a>(allocator: &'a Allocator, expression: &mut Expression<'a>) {
    let mut current = &*expression;
    let mut sets_module_exports = false;
    let mut links = 0;
    while let Expression::AssignmentExpression(assign) = current {
        if assign.operator != AssignmentOperator::Assign {
            return;
        }
        if !is_exports_target(&assign.left) {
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
/// A call stays when the file does not show its value, so the readers use it in
/// the same way as a call to a function of another file.
fn normalize_exported_value<'a>(allocator: &'a Allocator, program: &mut Program<'a>, stage: Stage) {
    clear_program_caches();
    let assigns_objects = program.source_text.contains("assign") && !changes_object(program);
    let mut references = ReferencedNames::default();
    references.visit_program(program);
    let declarations = Rc::new(Declarations::new(program));
    let last_changes = assigns_objects.then(|| last_changes(program));
    let mut rewriter = ExportRewriter {
        allocator,
        budget: program.source_text.len(),
        // A reassigned variable keeps its first value.
        rewritten: reassigned_names(program),
        program,
        stage,
        assigns_objects,
        references: references.0,
        declarations,
        inner_changes: FxHashSet::default(),
        stable_names: None,
        calls_left: MAX_CALLS,
    };
    for index in 0..rewriter.program.body.len() {
        // The exported value leaves the program while the program is read.
        let Some(mut value) = exported_value_mut(&mut rewriter.program.body[index])
            .map(|value| value.take_in(&allocator))
        else {
            continue;
        };
        rewriter.inner_changes.clear();
        rewriter.enter(&value);
        let at = Position {
            statement: index,
            depth: MAX_CONFIG_WRAPPER_DEPTH,
            hops: MAX_NAME_HOPS,
            needs_literal: stage == Stage::Literal,
        };
        rewriter.rewrite(&mut value, at);
        if let Some(slot) = exported_value_mut(&mut rewriter.program.body[index]) {
            *slot = value;
        }
    }
    clear_program_caches();
    if let Some(last_changes) = last_changes {
        let mut flattener = ObjectFlattener {
            allocator,
            stage,
            last_changes,
            statement: 0,
        };
        for (index, statement) in program.body.iter_mut().enumerate() {
            flattener.statement = index;
            flattener.visit_statement(statement);
        }
    }
}

/// Where the top-level statements declare and extend the names of a program.
#[derive(Default)]
struct Declarations {
    functions: FxHashSet<String>,
    /// The statement of the first variable with each name.
    variables: FxHashMap<String, usize>,
    /// The `name.push(...)` and `name.unshift(...)` statements of each name.
    additions: FxHashMap<String, Vec<usize>>,
}

impl Declarations {
    fn new(program: &Program<'_>) -> Self {
        let mut found = Self::default();
        for (index, statement) in program.body.iter().enumerate() {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => declaration,
                Statement::FunctionDeclaration(function) => {
                    found.add_function(function);
                    continue;
                }
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => declaration,
                    Declaration::FunctionDeclaration(function) => {
                        found.add_function(function);
                        continue;
                    }
                    _ => continue,
                },
                statement => {
                    if let Some(name) = extended_list(statement) {
                        let additions = found.additions.entry(name.to_owned()).or_default();
                        additions.push(index);
                    }
                    continue;
                }
            };
            for declarator in &declaration.declarations {
                if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                    let name = id.name.to_string();
                    found.variables.entry(name).or_insert(index);
                }
            }
        }
        found
    }

    fn add_function(&mut self, function: &Function<'_>) {
        if let Some(id) = &function.id {
            self.functions.insert(id.name.to_string());
        }
    }

    /// The init of the variable `name`.
    fn init<'e, 'a>(&self, program: &'e Program<'a>, name: &str) -> Option<&'e Expression<'a>> {
        let declaration = match &program.body[*self.variables.get(name)?] {
            Statement::VariableDeclaration(declaration) => declaration,
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(declaration) => declaration,
                _ => return None,
            },
            _ => return None,
        };
        declaration
            .declarations
            .iter()
            .find(|declarator| {
                matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name == name)
            })?
            .init
            .as_ref()
    }
}

/// The index of the last statement that changes each name.
fn last_changes(program: &Program<'_>) -> FxHashMap<String, usize> {
    let mut last = FxHashMap::default();
    for (index, statement) in program.body.iter().enumerate() {
        let mut changes = ChangedNames::default();
        changes.visit_statement(statement);
        last.extend(changes.names.into_iter().map(|name| (name, index)));
    }
    last
}

/// Whether the program declares its own `Object`, or writes to the global one.
fn changes_object(program: &Program<'_>) -> bool {
    let mut names = BoundNames::default();
    names.visit_program(program);
    let mut changes = ChangedNames::default();
    changes.visit_program(program);
    names.0.contains("Object") || changes.names.contains("Object")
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
    /// Whether no reader follows a function in the place of the value.
    needs_literal: bool,
}

struct ExportRewriter<'p, 'a> {
    allocator: &'a Allocator,
    program: &'p mut Program<'a>,
    stage: Stage,
    /// Whether `Object` is the global of JavaScript.
    assigns_objects: bool,
    /// The number of references to each name in the whole program.
    references: FxHashMap<String, usize>,
    declarations: Rc<Declarations>,
    /// The names that the current export and its variables change themselves.
    inner_changes: FxHashSet<String>,
    /// The variables that already have their new value, or that must stay.
    rewritten: FxHashSet<String>,
    /// The result of [`Self::stable_names`] for the current export.
    stable_names: Option<Rc<FxHashSet<String>>>,
    /// Each call reads the program, so the number of calls has a limit.
    calls_left: usize,
    /// The number of AST nodes that the copies can still have.
    budget: usize,
}

impl<'a> ExportRewriter<'_, 'a> {
    fn rewrite(&mut self, value: &mut Expression<'a>, at: Position) {
        let value = value.get_inner_expression_mut();
        match value {
            Expression::Identifier(_) => self.rewrite_name(value, at),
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
                        self.rewrite_element(element, at);
                    }
                }
            }
            Expression::CallExpression(_) => self.rewrite_call(value, at),
            _ => {}
        }
    }

    /// Rewrite the value that an exported name holds. A declared function takes
    /// the place of its only reference.
    fn rewrite_name(&mut self, value: &mut Expression<'a>, at: Position) {
        let Expression::Identifier(id) = value else {
            return;
        };
        let name = id.name.as_str();
        if !self.declarations.functions.contains(name) {
            self.rewrite_variable(name, at);
        } else if self.stage == Stage::Config
            && self.has_one_reference(name)
            && let Some(function) = self.take_declared_function(name)
        {
            *value = function;
        }
    }

    fn rewrite_call(&mut self, value: &mut Expression<'a>, at: Position) {
        let result = if is_object_assign_call(value) {
            self.assigned_value(value, at.statement)
        } else if let Expression::CallExpression(call) = value
            && (is_merge_config_callee(&call.callee) || is_define_config_callee(&call.callee))
            && !self.is_local_function(&call.callee)
        {
            let Some(depth) = at.depth.checked_sub(1) else {
                return;
            };
            for argument in &mut call.arguments {
                if let Some(argument) = argument.as_expression_mut() {
                    self.rewrite(argument, Position { depth, ..at });
                }
            }
            None
        } else {
            self.called_value(value, at.statement, at.needs_literal)
        };
        if let Some(result) = result {
            *value = result;
        }
    }

    /// Note the names that a value changes, when the value leaves the program.
    /// An `Object.assign` call that is the whole value can change its target.
    fn enter(&mut self, value: &Expression<'a>) {
        let mut changes = ChangedNames::default();
        match value.get_inner_expression() {
            Expression::CallExpression(call) if is_object_assign_call(value) => {
                changes.visit_arguments(&call.arguments);
            }
            value => changes.visit_expression(value),
        }
        self.enter_changes(changes);
    }

    fn enter_changes(&mut self, changes: ChangedNames) {
        self.inner_changes.extend(changes.names);
        self.stable_names = None;
    }

    /// The object that an exported `Object.assign` call gives.
    fn assigned_value(
        &mut self,
        value: &Expression<'a>,
        statement: usize,
    ) -> Option<Expression<'a>> {
        self.calls_left = self.calls_left.checked_sub(1)?;
        if self.changes_after(value, statement) {
            return None;
        }
        charge(&mut self.budget, value)?;
        self.complete_literal(value.clone_in(self.allocator))
    }

    fn is_local_function(&self, callee: &Expression<'a>) -> bool {
        matches!(callee, Expression::Identifier(id)
            if self.declarations.functions.contains(id.name.as_str())
                || self.variable_init(&id.name).is_some_and(is_function))
    }

    fn variable_init(&self, name: &str) -> Option<&Expression<'a>> {
        self.declarations.init(self.program, name)
    }

    fn has_one_reference(&self, name: &str) -> bool {
        self.references.get(name) == Some(&1)
    }

    /// The top-level constants that nothing changes. The exported value is not
    /// in the program, so its `Object.assign(base, ..)` does not change `base`.
    fn stable_names(&mut self) -> Rc<FxHashSet<String>> {
        if let Some(names) = &self.stable_names {
            return Rc::clone(names);
        }
        let mut constants = FxHashSet::default();
        for declaration in top_level_variable_declarations(self.program) {
            if matches!(
                declaration.kind,
                VariableDeclarationKind::Const | VariableDeclarationKind::Let
            ) {
                constants.extend(declaration.declarations.iter().filter_map(|declarator| {
                    match &declarator.id {
                        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                        _ => None,
                    }
                }));
            }
        }
        let names: FxHashSet<String> = binding_counts(self.program, constants, false)
            .into_iter()
            .filter(|(name, count)| count.is_stable(false) && !self.inner_changes.contains(*name))
            .map(|(name, _)| name.to_owned())
            .collect();
        let names = Rc::new(names);
        self.stable_names = Some(Rc::clone(&names));
        names
    }

    /// Make `value` a literal that shows each key one time, in the object or in
    /// each object of the list. `None` when the readers can get a wrong value
    /// for a key.
    fn complete_literal(&mut self, mut value: Expression<'a>) -> Option<Expression<'a>> {
        if is_object_assign_call(&value) {
            if !self.assigns_objects || !can_flatten(&value, true) {
                return None;
            }
            value = flattened_object(self.allocator, &mut value)?;
        }
        match value.get_inner_expression_mut() {
            Expression::ObjectExpression(object) => self.complete_object(object)?,
            Expression::ArrayExpression(array) => {
                for element in &mut array.elements {
                    let Some(element) = element.as_expression_mut() else {
                        continue;
                    };
                    let inner = element.get_inner_expression();
                    if is_object_assign_call(inner)
                        || matches!(inner, Expression::ObjectExpression(_))
                    {
                        *element = self.complete_literal(element.take_in(&self.allocator))?;
                    }
                }
            }
            _ => return None,
        }
        Some(value)
    }

    fn complete_object(&mut self, object: &mut ObjectExpression<'a>) -> Option<()> {
        if self.stage == Stage::Literal {
            let mut hops = MAX_NAME_HOPS;
            while object.properties.iter().any(ObjectPropertyKind::is_spread) {
                hops = hops.checked_sub(1)?;
                for property in &mut object.properties {
                    if let ObjectPropertyKind::SpreadProperty(spread) = property
                        && !matches!(
                            spread.argument.get_inner_expression(),
                            Expression::ObjectExpression(_)
                        )
                    {
                        spread.argument = self.named_object(&spread.argument)?;
                    }
                }
                splice_literal_spreads(self.allocator, object);
            }
        }
        if !has_known_keys(object) {
            return None;
        }
        keep_last_keys(object);
        Some(())
    }

    /// A copy of the object literal that the name `value` holds.
    fn named_object(&mut self, value: &Expression<'a>) -> Option<Expression<'a>> {
        let Expression::Identifier(id) = value.get_inner_expression() else {
            return None;
        };
        if !self.stable_names().contains(id.name.as_str()) {
            return None;
        }
        let init = self
            .declarations
            .init(self.program, &id.name)?
            .get_inner_expression();
        if !matches!(init, Expression::ObjectExpression(_)) {
            return None;
        }
        charge(&mut self.budget, init)?;
        Some(init.clone_in(self.allocator))
    }

    /// Rewrite a call in an exported list. A reader reads each literal of the
    /// list, so a call that gives a function stays.
    fn rewrite_element(&mut self, element: &mut Expression<'a>, at: Position) {
        if let Expression::Identifier(id) = element {
            let at = Position {
                needs_literal: true,
                ..at
            };
            self.rewrite_variable(&id.name, at);
        } else if matches!(element, Expression::CallExpression(_))
            && !is_object_assign_call(element)
            && let Some(result) = self.called_value(element, at.statement, true)
        {
            *element = result;
        }
    }

    /// Rewrite the value of the top-level variable `name` in its place, and
    /// the values that a statement adds to its list.
    fn rewrite_variable(&mut self, name: &str, at: Position) {
        if at.hops == 0 || !self.rewritten.insert(name.to_owned()) {
            return;
        }
        let Some(&statement) = self.declarations.variables.get(name) else {
            return;
        };
        let Some(mut init) = variable_init_in(&mut self.program.body[statement], name)
            .map(|init| init.take_in(&self.allocator))
        else {
            return;
        };
        self.enter(&init);
        let call = matches!(init.get_inner_expression(), Expression::CallExpression(_))
            .then(|| init.clone_in(self.allocator));
        let at = Position {
            statement,
            hops: at.hops - 1,
            ..at
        };
        self.rewrite(&mut init, at);
        // The readers apply later changes to a literal, but not to a function.
        if is_function(&init)
            && let Some(call) = call
            && changed_names_from(self.program, statement).contains(name)
        {
            init = call;
        }
        let is_list = matches!(init.get_inner_expression(), Expression::ArrayExpression(_));
        if let Some(slot) = variable_init_in(&mut self.program.body[statement], name) {
            *slot = init;
        }
        if is_list {
            self.rewrite_added_elements(name, at);
        }
    }

    /// Rewrite the calls in `name.push(...)` and `name.unshift(...)`.
    fn rewrite_added_elements(&mut self, name: &str, at: Position) {
        let declarations = Rc::clone(&self.declarations);
        for &index in declarations.additions.get(name).into_iter().flatten() {
            let Some(call) = adding_call(&mut self.program.body[index]) else {
                continue;
            };
            let mut arguments = std::mem::replace(
                &mut call.arguments,
                oxc_allocator::Vec::new_in(&self.allocator),
            );
            let mut changes = ChangedNames::default();
            changes.visit_arguments(&arguments);
            self.enter_changes(changes);
            for argument in &mut arguments {
                if let Some(argument) = argument.as_expression_mut() {
                    let at = Position {
                        statement: index,
                        ..at
                    };
                    self.rewrite_element(argument, at);
                }
            }
            if let Some(call) = adding_call(&mut self.program.body[index]) {
                call.arguments = arguments;
            }
        }
    }

    /// Whether `statement` or a later one changes a name in `value`.
    fn changes_after(&self, value: &Expression<'a>, statement: usize) -> bool {
        let mut changed = changed_names_from(self.program, statement);
        changed.extend(self.inner_changes.iter().cloned());
        !changed.is_empty() && !referenced_names(value).is_disjoint(&changed)
    }

    /// The value of a call to a function of this file, with a copy of each
    /// argument in the place of its parameter: the returned literal, or the
    /// function when it has more statements. `needs_literal` is true when no
    /// reader follows a function in the place of the call. `None` when the file
    /// does not show the value.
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
        let is_only_copy = !needs_literal && name.is_none_or(|name| self.has_one_reference(name));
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
        if let Some(result) = result {
            return self.complete_literal(result);
        }
        if needs_literal {
            return None;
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
            keys: KeyReader {
                stable_names: self.stable_names(),
                declarations: Rc::clone(&self.declarations),
                program: self.program,
                steps: Cell::new(0),
            },
            values: FxHashMap::default(),
            unknown: FxHashSet::default(),
            arguments: Vec::new(),
            outer_key: None,
            is_hidden: false,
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
                        Expression::Identifier(id) => self.variable_init(&id.name),
                        _ => None,
                    };
                    matches!(
                        named.unwrap_or(argument).get_inner_expression(),
                        Expression::ArrayExpression(_)
                    )
                })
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
                let init = self.variable_init(name)?.get_inner_expression();
                if !is_function(init) {
                    return None;
                }
                init.clone_in(self.allocator)
            }
        };
        let is_generator =
            matches!(&function, Expression::FunctionExpression(function) if function.generator);
        charge(&mut self.budget, &function)?;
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
            keys: KeyReader {
                stable_names: self.stable_names(),
                declarations: Rc::clone(&self.declarations),
                program: self.program,
                steps: Cell::new(0),
            },
            values: FxHashMap::default(),
            unknown: FxHashSet::default(),
            arguments: Vec::new(),
            outer_key: None,
            is_hidden: false,
            resolved: params.rest.is_none() && !call.arguments.iter().any(Argument::is_spread),
            budget: &mut self.budget,
        };
        if binder.resolved {
            binder.arguments = call
                .arguments
                .iter()
                .filter_map(Argument::as_expression)
                .collect();
            for (index, param) in params.items.iter().enumerate() {
                binder.bind_parameter(param, index, &names.0);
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

/// Take the size of a copy of `value` from `budget`. A copy that is too large
/// uses the rest of the budget, so nothing counts a large value two times.
fn charge(budget: &mut usize, value: &Expression<'_>) -> Option<()> {
    if *budget == 0 {
        return None;
    }
    let left = budget.checked_sub(node_count(value));
    *budget = left.unwrap_or(0);
    left.map(|_| ())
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

/// The list in a `name.push(...)` or `name.unshift(...)` statement.
fn extended_list<'e>(statement: &'e Statement<'_>) -> Option<&'e str> {
    let Statement::ExpressionStatement(statement) = statement else {
        return None;
    };
    let Expression::CallExpression(call) = &statement.expression else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    match &member.object {
        Expression::Identifier(id)
            if matches!(member.property.name.as_str(), "push" | "unshift") =>
        {
            Some(id.name.as_str())
        }
        _ => None,
    }
}

/// The call of a statement that [`extended_list`] accepts.
fn adding_call<'p, 'a>(statement: &'p mut Statement<'a>) -> Option<&'p mut CallExpression<'a>> {
    match statement {
        Statement::ExpressionStatement(statement) => match &mut statement.expression {
            Expression::CallExpression(call) => Some(call),
            _ => None,
        },
        _ => None,
    }
}

/// The names that `value` reads.
fn referenced_names(value: &Expression<'_>) -> FxHashSet<String> {
    let mut names = ReferencedNames::default();
    names.visit_expression(value);
    names.0.into_keys().collect()
}

/// The number of references to each name.
#[derive(Default)]
struct ReferencedNames(FxHashMap<String, usize>);

impl<'a> Visit<'a> for ReferencedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        *self.0.entry(id.name.to_string()).or_default() += 1;
    }
}

#[derive(Default)]
struct BoundNames(FxHashSet<String>);

impl<'a> Visit<'a> for BoundNames {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.0.insert(id.name.to_string());
    }
}

/// The names that `statement` and the later statements change, with a write or
/// a mutating call. The value that a caller took from `statement` does not count.
fn changed_names_from(program: &Program<'_>, statement: usize) -> FxHashSet<String> {
    let mut changes = ChangedNames::default();
    for later in program.body.iter().skip(statement) {
        changes.visit_statement(later);
    }
    changes.names
}

#[derive(Default)]
struct ChangedNames {
    names: FxHashSet<String>,
    /// The names that an assignment gives a new value, and the names that lose
    /// a key through `delete`.
    reassigned: FxHashSet<String>,
    /// The keys of `exports` and `module.exports` that a write changes.
    export_keys: FxHashSet<String>,
    /// Whether a write or a mutating call changes another key of the exports.
    has_unknown_export_key: bool,
    is_delete: bool,
    write_depth: usize,
}

impl<'a> Visit<'a> for ChangedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_delete {
            self.reassigned.insert(id.name.to_string());
        }
        if self.write_depth > 0 {
            self.names.insert(id.name.to_string());
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if self.write_depth > 0 && is_exports(&member.object) {
            self.export_keys.insert(member.property.name.to_string());
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        self.has_unknown_export_key |= self.write_depth > 0 && is_exports(&member.object);
        walk::walk_computed_member_expression(self, member);
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = target {
            self.reassigned.insert(id.name.to_string());
        }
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
        let was_delete = std::mem::replace(&mut self.is_delete, writes > 0);
        walk::walk_unary_expression(self, expression);
        self.is_delete = was_delete;
        self.write_depth -= writes;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(name) = mutated_receiver(call) {
            self.has_unknown_export_key |= matches!(name, "exports" | "module");
            self.names.insert(name.to_owned());
        }
        walk::walk_call_expression(self, call);
    }
}

/// Whether `target` is `exports`, `module.exports` or one key of them.
fn is_exports_target(target: &AssignmentTarget<'_>) -> bool {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => id.name == "exports",
        AssignmentTarget::StaticMemberExpression(member) => {
            is_module_exports_target(target) || is_exports(&member.object)
        }
        _ => false,
    }
}

fn is_exports(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::Identifier(id) => id.name == "exports",
        Expression::StaticMemberExpression(member) => {
            member.property.name == "exports"
                && matches!(&member.object, Expression::Identifier(id) if id.name == "module")
        }
        _ => false,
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

/// Reads the keys of an object through the constants of the program.
struct KeyReader<'e, 'a> {
    program: &'e Program<'a>,
    declarations: Rc<Declarations>,
    stable_names: Rc<FxHashSet<String>>,
    /// The number of properties read so far, with [`MAX_KEY_STEPS`] as limit.
    steps: Cell<usize>,
}

impl<'e, 'a> KeyReader<'e, 'a> {
    /// The value of `key` in `value`, also through the spreads of the object.
    fn value(&self, value: &'e Expression<'a>, key: &str, hops: u8) -> KeyValue<'e, 'a> {
        let Some(hops) = hops.checked_sub(1) else {
            return KeyValue::Unknown;
        };
        let object = match value.get_inner_expression() {
            Expression::ObjectExpression(object) => object,
            Expression::Identifier(id) if self.stable_names.contains(id.name.as_str()) => {
                return match self.declarations.init(self.program, &id.name) {
                    Some(init) => self.value(init, key, hops),
                    None => KeyValue::Unknown,
                };
            }
            _ => return KeyValue::Unknown,
        };
        for property in object.properties.iter().rev() {
            self.steps.set(self.steps.get() + 1);
            if self.steps.get() > MAX_KEY_STEPS {
                return KeyValue::Unknown;
            }
            if let ObjectPropertyKind::SpreadProperty(spread) = property {
                match self.value(&spread.argument, key, hops) {
                    KeyValue::Absent => continue,
                    found => return found,
                }
            }
            match (property_name(property), property) {
                (Some(name), _) if name != key => {}
                (Some(_), ObjectPropertyKind::ObjectProperty(property)) => {
                    return KeyValue::Value(&property.value);
                }
                _ => return KeyValue::Unknown,
            }
        }
        KeyValue::Absent
    }
}

/// The static key of a property, or `None` for a spread and a computed key.
fn property_name(property: &ObjectPropertyKind<'_>) -> Option<String> {
    match property {
        ObjectPropertyKind::ObjectProperty(property) => static_property_name(&property.key),
        ObjectPropertyKind::MethodProperty(property) => static_property_name(&property.key),
        ObjectPropertyKind::SpreadProperty(_) => None,
    }
}

/// Whether the readers can see each key of `object`. A getter gives a value
/// that they do not read, and a computed key can replace each other key.
fn has_known_keys(object: &ObjectExpression<'_>) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(property) => {
            static_property_name(&property.key).is_some()
        }
        ObjectPropertyKind::MethodProperty(property) => {
            property.kind == ObjectMethodKind::Method
                && static_property_name(&property.key).is_some()
        }
    })
}

/// Remove each property that a later property with the same key replaces.
fn keep_last_keys(object: &mut ObjectExpression<'_>) {
    let mut later_keys = FxHashSet::default();
    let mut keep: Vec<bool> = object
        .properties
        .iter()
        .rev()
        .map(|property| property_name(property).is_none_or(|name| later_keys.insert(name)))
        .collect();
    object.properties.retain(|_| keep.pop().unwrap_or(true));
}

/// The static name of a key. `__proto__` is no key, because it sets the
/// prototype, which can have each other key.
fn static_property_name(key: &PropertyKey<'_>) -> Option<String> {
    let name = key.static_name()?;
    name.as_str()
        .filter(|name| *name != "__proto__")
        .map(str::to_owned)
}

/// Puts a copy of the argument in the place of each parameter name, and a copy
/// of the value of `argument.key` in the place of `parameter.key`. The copies
/// take their number of nodes from `budget`.
struct ArgumentBinder<'e, 'a> {
    allocator: &'a Allocator,
    keys: KeyReader<'e, 'a>,
    values: FxHashMap<String, &'e Expression<'a>>,
    /// The parameters with a value that is not known.
    unknown: FxHashSet<String>,
    /// Whether each use of an argument has its value, in a place that a reader
    /// can read.
    resolved: bool,
    /// The objects that the call passes.
    arguments: Vec<&'e Expression<'a>>,
    /// The key of the outer object that has the current value.
    outer_key: Option<String>,
    /// Whether an expression such as `[o.entry].flat()` hides the current value.
    is_hidden: bool,
    budget: &'e mut usize,
}

impl<'e, 'a> ArgumentBinder<'e, 'a> {
    /// Bind the parameter to its argument, or to its default value.
    fn bind_parameter(
        &mut self,
        param: &'e FormalParameter<'a>,
        index: usize,
        parameters: &FxHashSet<String>,
    ) {
        let argument = self.arguments.get(index).copied();
        let default = param.initializer.as_deref();
        let value = match (argument, default) {
            (Some(argument), Some(_)) if is_undefined(argument) => None,
            (Some(argument), _) => Some(argument),
            // JavaScript gives `undefined`, and a pattern then throws.
            (None, None) => return,
            (None, Some(default)) => Some(default).filter(|value| reads_no_name(value, parameters)),
        };
        if let Some(value) = value {
            self.bind(&param.pattern, value, parameters);
        } else {
            let mut names = BoundNames::default();
            names.visit_binding_pattern(&param.pattern);
            self.unknown.extend(names.0);
        }
    }

    fn bind(
        &mut self,
        pattern: &'e BindingPattern<'a>,
        argument: &'e Expression<'a>,
        parameters: &FxHashSet<String>,
    ) {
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
                Some(key) => self.keys.value(argument, &key, MAX_NAME_HOPS),
                None => KeyValue::Unknown,
            };
            let value = match value {
                KeyValue::Value(value) if !is_undefined(value) => Some(value),
                // A default can read another parameter.
                KeyValue::Absent
                    if default.is_none_or(|default| reads_no_name(default, parameters)) =>
                {
                    default
                }
                _ => {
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

    /// What `value` reads from an argument, or `None` when it reads no argument.
    fn argument_value(&self, value: &Expression<'a>) -> Option<KeyValue<'e, 'a>> {
        match value.get_inner_expression() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if self.unknown.contains(name) {
                    return Some(KeyValue::Unknown);
                }
                self.values.get(name).copied().map(KeyValue::Value)
            }
            Expression::StaticMemberExpression(member) => {
                self.key_of(&member.object, Some(member.property.name.as_str()))
            }
            Expression::ComputedMemberExpression(member) => self.computed_key(member),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    self.key_of(&member.object, Some(member.property.name.as_str()))
                }
                ChainElement::ComputedMemberExpression(member) => self.computed_key(member),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the readers lose a value that they find in the argument itself.
    /// The function hides the value, and the argument has it at the same key.
    fn loses_value(&self) -> bool {
        self.is_hidden
            && self.outer_key.as_ref().is_none_or(|key| {
                self.arguments.iter().any(|argument| {
                    !matches!(
                        self.keys.value(argument, key, MAX_NAME_HOPS),
                        KeyValue::Absent
                    )
                })
            })
    }

    fn computed_key(&self, member: &ComputedMemberExpression<'a>) -> Option<KeyValue<'e, 'a>> {
        let key = match member.expression.get_inner_expression() {
            Expression::StringLiteral(key) => key.value.as_str(),
            _ => None,
        };
        self.key_of(&member.object, key)
    }

    fn key_of(&self, object: &Expression<'a>, key: Option<&str>) -> Option<KeyValue<'e, 'a>> {
        Some(match (self.argument_value(object)?, key) {
            (KeyValue::Value(object), Some(key)) => self.keys.value(object, key, MAX_NAME_HOPS),
            _ => KeyValue::Unknown,
        })
    }
}

fn reads_no_name(value: &Expression<'_>, names: &FxHashSet<String>) -> bool {
    referenced_names(value).is_disjoint(names)
}

fn is_undefined(value: &Expression<'_>) -> bool {
    matches!(value.get_inner_expression(), Expression::Identifier(id) if id.name == "undefined")
}

impl<'a> VisitMut<'a> for ArgumentBinder<'_, 'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        let argument = match self.argument_value(value) {
            Some(KeyValue::Value(argument)) => argument,
            found => {
                let is_unknown = matches!(found, Some(KeyValue::Unknown))
                    || matches!(value, Expression::Identifier(id) if id.name == "arguments");
                self.resolved &= !is_unknown;
                let was_hidden = self.is_hidden;
                self.is_hidden |= hides_values(value);
                walk_mut::walk_expression(self, value);
                self.is_hidden = was_hidden;
                fold_choice(self.allocator, value);
                return;
            }
        };
        self.resolved &= !self.loses_value();
        if charge(self.budget, argument).is_some() {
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
        let is_outer = self.outer_key.is_none();
        if is_outer {
            self.outer_key = static_property_name(&property.key);
        }
        walk_mut::walk_object_property(self, property);
        if is_outer {
            self.outer_key = None;
        }
        property.shorthand &= matches!(property.value, Expression::Identifier(_));
    }
}

/// Whether no reader finds a value inside `value`. A condition does not give
/// its operands as a value, so it hides nothing.
fn hides_values(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ConditionalExpression(_)
        | Expression::LogicalExpression(_)
        | Expression::UnaryExpression(_) => false,
        Expression::BinaryExpression(binary) => !binary.operator.is_equality(),
        value => !is_object_assign_call(value),
    }
}

/// Reduce `'./a' || './b'` and `'./a' ? './a' : './b'` to the operand that
/// JavaScript selects.
fn fold_choice<'a>(allocator: &'a Allocator, value: &mut Expression<'a>) {
    let operand = match value {
        Expression::LogicalExpression(logical) => {
            let Some(condition) = Condition::of(&logical.left) else {
                return;
            };
            let takes_left = match logical.operator {
                LogicalOperator::Or => condition == Condition::Truthy,
                LogicalOperator::And => condition != Condition::Truthy,
                LogicalOperator::Coalesce => condition != Condition::Nullish,
            };
            if takes_left {
                &mut logical.left
            } else {
                &mut logical.right
            }
        }
        Expression::ConditionalExpression(conditional) => match Condition::of(&conditional.test) {
            Some(Condition::Truthy) => &mut conditional.consequent,
            Some(_) => &mut conditional.alternate,
            None => return,
        },
        _ => return,
    };
    *value = operand.take_in(&allocator);
}

/// What a literal is as a condition.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Condition {
    Truthy,
    Falsy,
    Nullish,
}

impl Condition {
    fn of(value: &Expression<'_>) -> Option<Self> {
        let is_truthy = match value.get_inner_expression() {
            Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => true,
            Expression::StringLiteral(text) => !text.value.is_empty(),
            Expression::BooleanLiteral(flag) => flag.value,
            Expression::NullLiteral(_) => return Some(Self::Nullish),
            _ => return None,
        };
        Some(if is_truthy { Self::Truthy } else { Self::Falsy })
    }
}

/// Changes each `Object.assign({}, a, { b })` to `{ ...a, b }`.
struct ObjectFlattener<'a> {
    allocator: &'a Allocator,
    stage: Stage,
    last_changes: FxHashMap<String, usize>,
    /// The index of the current top-level statement.
    statement: usize,
}

impl ObjectFlattener<'_> {
    /// Whether this statement or a later one changes a source of the call. The
    /// call can copy the value from before that change.
    fn has_changed_source(&self, value: &Expression<'_>) -> bool {
        matches!(value, Expression::CallExpression(call)
        if call.arguments.iter().any(|source| {
            matches!(source.as_expression().map(Expression::get_inner_expression),
                Some(Expression::Identifier(id))
                    if self.last_changes.get(id.name.as_str())
                        .is_some_and(|last| *last >= self.statement))
        }))
    }
}

impl<'a> VisitMut<'a> for ObjectFlattener<'a> {
    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        // The inner calls first, so a nested call is a new object too.
        walk_mut::walk_expression(self, value);
        if can_flatten(value, false)
            && (self.stage == Stage::Config || has_only_literal_sources(value))
            && !self.has_changed_source(value)
            && let Some(object) = flattened_object(self.allocator, value)
        {
            *value = object;
        }
    }
}

/// Whether the object of an `Object.assign` call has known keys. A named target
/// is only possible for an exported call, because the call also changes it.
fn can_flatten(value: &Expression<'_>, allows_named_target: bool) -> bool {
    let Expression::CallExpression(call) = value else {
        return false;
    };
    if !is_object_assign_call(value) || call.arguments.iter().any(Argument::is_spread) {
        return false;
    }
    let mut sources = call.arguments.iter().filter_map(Argument::as_expression);
    let has_target = sources
        .next()
        .is_some_and(|target| match target.get_inner_expression() {
            Expression::ObjectExpression(object) => has_known_keys(object),
            Expression::Identifier(_) => allows_named_target,
            _ => false,
        });
    has_target
        && sources.all(|source| match source.get_inner_expression() {
            Expression::ObjectExpression(object) => has_known_keys(object),
            _ => true,
        })
}

/// Whether each source is an object literal without a spread.
fn has_only_literal_sources(value: &Expression<'_>) -> bool {
    matches!(value, Expression::CallExpression(call)
    if call.arguments.iter().filter_map(Argument::as_expression).all(|source| {
        matches!(source.get_inner_expression(), Expression::ObjectExpression(object)
            if !object.properties.iter().any(ObjectPropertyKind::is_spread))
    }))
}

/// The object with a spread for each argument of an `Object.assign` call that
/// [`can_flatten`] accepts, and with the properties of each literal argument.
fn flattened_object<'a>(
    allocator: &'a Allocator,
    value: &mut Expression<'a>,
) -> Option<Expression<'a>> {
    let Expression::CallExpression(call) = value else {
        return None;
    };
    let builder = AstBuilder::new_fresh(allocator);
    let arguments = std::mem::replace(&mut call.arguments, oxc_allocator::Vec::new_in(&allocator));
    let properties = arguments.into_iter().map(|argument| {
        let argument = argument.into_expression();
        ObjectPropertyKind::new_spread_property(argument.span(), argument, &builder)
    });
    let mut object = Expression::new_object_expression(
        call.span,
        oxc_allocator::Vec::from_iter_in(properties, &allocator),
        &builder,
    );
    if let Expression::ObjectExpression(object) = &mut object {
        splice_literal_spreads(allocator, object);
    }
    Some(object)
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
    keep_last_keys(object);
}

#[cfg(test)]
#[path = "config_parser_export_forms_tests.rs"]
mod tests;
