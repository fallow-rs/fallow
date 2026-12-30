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
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_inline::{
    CopySize, binding_counts, clear_program_caches, copy_size, inline_program,
};
use super::merge_config::{is_define_config_callee, is_merge_config_callee};
use super::visitors::is_object_assign_call;
use super::wrapped_config::find_function_declaration;
use super::{
    MAX_CONFIG_WRAPPER_DEPTH, is_module_exports_target, resolve_call_config_object,
    resolve_wrapped_config_object, top_level_variable_declarations, with_budget,
};

#[path = "config_parser_export_arguments.rs"]
mod arguments;
#[path = "config_parser_export_effects.rs"]
mod effects;
#[path = "config_parser_export_facts.rs"]
mod facts;
use arguments::{
    ArgumentBinder, KeyReader, OwnObjects, has_known_keys, keep_last_keys, property_name,
};
use effects::Effects;
use facts::{
    BoundNames, ChangedNames, Declarations, ReferencedNames, adding_call, changed_names_from,
    changes_object, is_exports_target, last_changes, referenced_names, required_module,
};

/// The maximum number of names that lead from the export to its value, as in
/// `const a = make(); const b = a; export default b`.
const MAX_NAME_HOPS: u8 = 4;

/// The maximum number of calls that one program resolves.
const MAX_CALLS: usize = 64;

/// The maximum number of values that the check of one export reads.
const MAX_CHECK_STEPS: u16 = 1024;

/// The maximum number of names in the arguments of one call.
const MAX_ARGUMENT_NAMES: usize = 64;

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
/// Returns the program before the changes, when it changed.
pub(super) fn normalize_exports<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
) -> Option<Program<'a>> {
    if changes_exported_keys(program) {
        return None;
    }
    let original = program.clone_in(allocator);
    let has_new_syntax = normalize_export_syntax(allocator, program);
    let has_new_value = normalize_exported_value(allocator, program, Stage::Literal);
    if has_new_syntax && exports_kept_call(program) {
        // A reader of literals takes the first argument of the call for the
        // whole config.
        *program = original;
        return None;
    }
    (has_new_syntax || has_new_value).then_some(original)
}

/// The program for the readers that follow names and functions, and whether the
/// exported value changed. `program` is the result of [`normalize_exports`].
pub(super) fn expand<'a>(
    allocator: &'a Allocator,
    program: &Program<'a>,
    source_len: usize,
) -> (Program<'a>, bool) {
    let mut expanded = program.clone_in(allocator);
    let mut is_changed = false;
    if !changes_exported_keys(program) {
        let has_new_syntax = normalize_export_syntax(allocator, &mut expanded);
        is_changed = normalize_exported_value(allocator, &mut expanded, Stage::Config);
        if has_new_syntax && exports_kept_call(&expanded) {
            expanded = program.clone_in(allocator);
            is_changed = false;
        } else {
            is_changed |= has_new_syntax;
        }
    }
    inline_program(allocator, &mut expanded, source_len);
    (expanded, is_changed)
}

/// Whether a reader can take an argument for the whole exported config. The
/// readers look through each call, so a call must come from another file or be a
/// global such as `defineNuxtConfig`. A local call or `Object.assign` that the
/// rewrite did not resolve can replace the keys of its argument.
fn exports_kept_call(program: &Program<'_>) -> bool {
    let check = ExportCheck {
        program,
        declarations: Declarations::new(program),
        local_names: LocalNames::new(program),
        steps: Cell::new(MAX_CHECK_STEPS),
    };
    !program
        .body
        .iter()
        .filter_map(exported_value)
        .all(|value| check.is_readable(value))
}

/// The top-level names that `Declarations` does not record.
#[derive(Default)]
struct LocalNames<'e, 'a> {
    classes: FxHashSet<&'e str>,
    /// The init of the pattern that binds each name, as in
    /// `const { withTheme } = require('./theme')`.
    destructured: FxHashMap<String, &'e Expression<'a>>,
}

impl<'e, 'a> LocalNames<'e, 'a> {
    fn new(program: &'e Program<'a>) -> Self {
        let mut found = Self::default();
        for statement in &program.body {
            match statement {
                Statement::VariableDeclaration(declaration) => found.add_patterns(declaration),
                Statement::ClassDeclaration(class) => found.add_class(class),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => {
                        found.add_patterns(declaration);
                    }
                    Declaration::ClassDeclaration(class) => found.add_class(class),
                    _ => {}
                },
                _ => {}
            }
        }
        found
    }

    fn add_class(&mut self, class: &'e Class<'a>) {
        self.classes
            .extend(class.id.as_ref().map(|id| id.name.as_str()));
    }

    fn add_patterns(&mut self, declaration: &'e VariableDeclaration<'a>) {
        for declarator in &declaration.declarations {
            if matches!(declarator.id, BindingPattern::BindingIdentifier(_)) {
                continue;
            }
            let Some(init) = &declarator.init else {
                continue;
            };
            let mut names = BoundNames::default();
            names.visit_binding_pattern(&declarator.id);
            self.destructured
                .extend(names.0.into_iter().map(|name| (name, init)));
        }
    }
}

struct ExportCheck<'e, 'a> {
    program: &'e Program<'a>,
    declarations: Declarations,
    local_names: LocalNames<'e, 'a>,
    steps: Cell<u16>,
}

impl ExportCheck<'_, '_> {
    /// A value that needs too many steps is not readable. The limit also stops a
    /// cycle of names.
    fn takes_step(&self) -> bool {
        let left = self.steps.get();
        self.steps.set(left.saturating_sub(1));
        left > 0
    }

    fn is_readable(&self, value: &Expression<'_>) -> bool {
        if !self.takes_step() {
            return false;
        }
        match value.get_inner_expression() {
            Expression::Identifier(id) => self
                .declarations
                .init(self.program, &id.name)
                .is_none_or(|init| self.is_readable(init)),
            Expression::ArrayExpression(array) => array
                .elements
                .iter()
                .filter_map(ArrayExpressionElement::as_expression)
                .all(|element| self.is_readable(element)),
            Expression::AwaitExpression(awaited) => self.is_readable(&awaited.argument),
            Expression::ConditionalExpression(conditional) => {
                self.is_readable(&conditional.consequent)
                    && self.is_readable(&conditional.alternate)
            }
            Expression::LogicalExpression(logical) => {
                self.is_readable(&logical.left) && self.is_readable(&logical.right)
            }
            inner @ Expression::CallExpression(call) => {
                !is_object_assign_call(inner)
                    && self.is_external(&call.callee)
                    && call
                        .arguments
                        .iter()
                        .filter_map(Argument::as_expression)
                        .all(|argument| self.is_readable(argument))
            }
            _ => true,
        }
    }

    /// Whether a function comes from another file or is a global, also as the
    /// result of such a function, as in `withAnalyzer({ enabled })`.
    fn is_external(&self, callee: &Expression<'_>) -> bool {
        if !self.takes_step() {
            return false;
        }
        match callee.get_inner_expression() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if self.declarations.variables.contains_key(name) {
                    self.declarations
                        .init(self.program, name)
                        .is_some_and(|init| self.is_external(init))
                } else if let Some(init) = self.local_names.destructured.get(name) {
                    !is_object_global(init) && self.is_external(init)
                } else {
                    !self.declarations.functions.contains(name)
                        && !self.local_names.classes.contains(name)
                }
            }
            Expression::StaticMemberExpression(member) => {
                member.property.name != "assign" && self.is_external(&member.object)
            }
            Expression::CallExpression(call) => {
                // `Object.freeze(tools)` gives the functions of `tools`.
                let is_object_helper = matches!(call.callee.get_inner_expression(),
                    Expression::StaticMemberExpression(member)
                        if is_object_global(&member.object));
                !is_object_helper && self.is_external(&call.callee)
            }
            Expression::AwaitExpression(awaited) => self.is_external(&awaited.argument),
            Expression::ImportExpression(_) => true,
            _ => false,
        }
    }
}

fn is_object_global(value: &Expression<'_>) -> bool {
    matches!(value.get_inner_expression(), Expression::Identifier(id) if id.name == "Object")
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
/// `config`, because the export has the last value. Returns whether the program
/// changed.
fn normalize_export_syntax<'a>(allocator: &'a Allocator, program: &mut Program<'a>) -> bool {
    let builder = AstBuilder::new_fresh(allocator);
    let has_one_value = default_specifier_name(program)
        .is_none_or(|name| !reassigned_names(program).contains(name));
    let mut is_changed = false;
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
                is_changed |= unchain_module_exports(allocator, &mut statement.expression);
                None
            }
            _ => None,
        };
        if let Some(value) = default {
            is_changed = true;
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
    is_changed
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
fn take_default_specifier<'a>(export: &mut ExportNamedDeclaration<'a>) -> Option<(Span, &'a str)> {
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
/// Returns whether the expression changed.
fn unchain_module_exports<'a>(allocator: &'a Allocator, expression: &mut Expression<'a>) -> bool {
    let mut current = &*expression;
    let mut sets_module_exports = false;
    let mut links = 0;
    while let Expression::AssignmentExpression(assign) = current {
        if assign.operator != AssignmentOperator::Assign || !is_exports_target(&assign.left) {
            return false;
        }
        sets_module_exports |= is_module_exports_target(&assign.left);
        links += 1;
        current = &assign.right;
    }
    if links < 2 || !sets_module_exports {
        return false;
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
    true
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
/// Rewrite each exported value. Returns whether the program changed.
fn normalize_exported_value<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    stage: Stage,
) -> bool {
    clear_program_caches();
    let assigns_objects = program.source_text.contains("assign") && !changes_object(program);
    let mut references = ReferencedNames::default();
    references.visit_program(program);
    let declarations = Rc::new(Declarations::new(program));
    let effects = Effects::new(program, &declarations);
    let last_changes = assigns_objects.then(|| last_changes(program));
    let mut rewriter = ExportRewriter {
        allocator,
        budget: CopySize::budget(program.source_text.len()),
        // A reassigned variable keeps its first value.
        rewritten: reassigned_names(program),
        program,
        stage,
        assigns_objects,
        references: references.0,
        declarations,
        effects,
        stable_names: None,
        is_changed: false,
        calls_left: MAX_CALLS,
    };
    for index in 0..rewriter.program.body.len() {
        // The exported value leaves the program while the program is read.
        let Some(mut value) = exported_value_mut(&mut rewriter.program.body[index])
            .map(|value| value.take_in(&allocator))
        else {
            continue;
        };
        rewriter.stable_names = None;
        let at = Position {
            statement: index,
            depth: MAX_CONFIG_WRAPPER_DEPTH,
            hops: MAX_NAME_HOPS,
            needs_literal: stage == Stage::Literal,
        };
        if !rewriter.has_side_effect(&value) {
            rewriter.rewrite(&mut value, at);
        }
        if let Some(slot) = exported_value_mut(&mut rewriter.program.body[index]) {
            *slot = value;
        }
    }
    let mut is_changed = rewriter.is_changed;
    clear_program_caches();
    if let Some(last_changes) = last_changes {
        let mut flattener = ObjectFlattener {
            allocator,
            stage,
            last_changes,
            statement: 0,
            count: 0,
        };
        for (index, statement) in program.body.iter_mut().enumerate() {
            flattener.statement = index;
            flattener.visit_statement(statement);
        }
        is_changed |= flattener.count > 0;
    }
    is_changed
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

fn exported_value<'p, 'a>(statement: &'p Statement<'a>) -> Option<&'p Expression<'a>> {
    match statement {
        Statement::ExportDefaultDeclaration(export) => export.declaration.as_expression(),
        Statement::ExpressionStatement(statement) => match &statement.expression {
            Expression::AssignmentExpression(assign) if is_module_exports_target(&assign.left) => {
                Some(&assign.right)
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
    effects: Effects,
    /// The variables that already have their new value, or that must stay.
    rewritten: FxHashSet<String>,
    /// The result of [`Self::stable_names`] for the current export.
    stable_names: Option<Rc<FxHashSet<String>>>,
    is_changed: bool,
    /// Each call reads the program, so the number of calls has a limit.
    calls_left: usize,
    /// What the copies can still take.
    budget: CopySize,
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
            self.is_changed = true;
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
            self.is_changed = true;
        }
    }

    /// Whether a value changes a top-level variable while JavaScript evaluates
    /// it. An `Object.assign` call that is the whole value can change its target.
    fn has_side_effect(&self, value: &Expression<'a>) -> bool {
        let mut changes = ChangedNames::default();
        let mut references = ReferencedNames::default();
        match value.get_inner_expression() {
            Expression::CallExpression(call) if is_object_assign_call(value) => {
                changes.visit_arguments(&call.arguments);
                references.visit_arguments(&call.arguments);
            }
            value => {
                changes.visit_expression(value);
                references.visit_expression(value);
            }
        }
        self.has_effect_on_variables(&changes, &references)
    }

    fn has_effect_on_variables(
        &self,
        changes: &ChangedNames,
        references: &ReferencedNames,
    ) -> bool {
        changes
            .names
            .iter()
            .any(|name| self.declarations.variables.contains_key(name))
            || references
                .0
                .keys()
                .any(|name| self.effects.mutators.contains(name))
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
        if !self.can_change_target(value) {
            return None;
        }
        charge(&mut self.budget, value)?;
        self.complete_literal(value.clone_in(self.allocator))
    }

    /// Whether nothing else names the target of an `Object.assign` call. The new
    /// form of the call does not change the target, and an earlier function or
    /// object can read the target later. A statement such as `target.key = value`
    /// is no such reader. The target must be an object literal or a module, because
    /// another value can be a second name for an object of the file.
    fn can_change_target(&self, value: &Expression<'a>) -> bool {
        let Expression::CallExpression(call) = value else {
            return false;
        };
        let Some(target) = call.arguments.first().and_then(Argument::as_expression) else {
            return false;
        };
        let Expression::Identifier(id) = target.get_inner_expression() else {
            return true;
        };
        let name = id.name.as_str();
        let is_new = match self
            .variable_init(name)
            .map(Expression::get_inner_expression)
        {
            Some(Expression::ObjectExpression(_)) => true,
            Some(init) => required_module(init).is_some(),
            None => self.declarations.imports.contains(name),
        };
        let changes = self.declarations.own_changes.get(name).copied();
        is_new && self.references.get(name) == Some(&(1 + changes.unwrap_or(0)))
    }

    fn is_local_function(&self, callee: &Expression<'a>) -> bool {
        matches!(callee, Expression::Identifier(id)
            if self.declarations.is_function(self.program, &id.name))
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
            .filter(|(_, count)| count.is_stable(false))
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
        if !self.stable_names().contains(id.name.as_str())
            || self.effects.passed_names.contains(id.name.as_str())
        {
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
            self.is_changed = true;
        }
    }

    /// Rewrite the value of the top-level variable `name` in its place, and
    /// the values that a statement adds to its list.
    fn rewrite_variable(&mut self, name: &str, at: Position) {
        if at.hops == 0 || !self.rewritten.insert(name.to_owned()) {
            return;
        }
        let declarations = Rc::clone(&self.declarations);
        let Some(&(statement, _)) = declarations.variables.get(name) else {
            return;
        };
        let init = declarations.init(self.program, name);
        if init.is_none_or(|init| self.has_side_effect(init)) {
            return;
        }
        let Some(mut init) = declarations
            .init_mut(self.program, name)
            .map(|init| init.take_in(&self.allocator))
        else {
            return;
        };
        self.stable_names = None;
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
        if let Some(slot) = declarations.init_mut(self.program, name) {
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
            let mut references = ReferencedNames::default();
            references.visit_arguments(&arguments);
            let has_side_effect = self.has_effect_on_variables(&changes, &references);
            self.stable_names = None;
            for argument in &mut arguments {
                if let Some(argument) = argument.as_expression_mut()
                    && !has_side_effect
                {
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
        let changed = changed_names_from(self.program, statement);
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
        let arguments = self.flat_arguments(call)?;
        let mut function = match name {
            Some(name) => self.function_copy(name)?,
            None => call.callee.get_inner_expression().clone_in(self.allocator),
        };
        // The readers find the locals of a function when the program has one
        // copy of it.
        let is_only_copy = !needs_literal && name.is_none_or(|name| self.has_one_reference(name));
        let mut resolved =
            self.bind_arguments(name, call, arguments, &mut function, is_only_copy)?;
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
        if !(resolved && result.is_some()) && self.has_config_argument(value, call) {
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

    /// The arguments of a call, with an object literal in the place of each
    /// `Object.assign({}, a, { b })`.
    fn flat_arguments(&mut self, call: &CallExpression<'a>) -> Option<Vec<&'a Expression<'a>>> {
        let mut arguments = Vec::with_capacity(call.arguments.len());
        for argument in call.arguments.iter().filter_map(Argument::as_expression) {
            charge(&mut self.budget, argument)?;
            let mut argument = argument.clone_in(self.allocator);
            if self.assigns_objects && can_flatten(argument.get_inner_expression(), false) {
                ObjectFlattener {
                    allocator: self.allocator,
                    stage: Stage::Config,
                    // The caller checks the later changes of each name.
                    last_changes: FxHashMap::default(),
                    statement: 0,
                    count: 0,
                }
                .visit_expression(&mut argument);
            }
            arguments.push(&*self.allocator.alloc(argument));
        }
        Some(arguments)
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
        // The result has no place for a local that no other code reads, so a call
        // in it would not run before the later code.
        let names = locals.iter().map(|(name, _)| (*name).to_owned()).collect();
        let effects = &self.effects;
        if locals
            .iter()
            .any(|(_, init)| effects.passes_name(self.program, &self.declarations, init, &names))
        {
            return None;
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
                follows_names: self.stage == Stage::Config,
                steps: Cell::new(0),
            },
            values: FxHashMap::default(),
            unknown: FxHashSet::default(),
            omitted: FxHashSet::default(),
            arguments: Vec::new(),
            outer_key: None,
            is_hidden: false,
            copies: 0,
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

    /// Whether the reader of a wrapper call finds a config in the arguments, or
    /// has too many names to look up. The reader searches the program for each.
    fn has_config_argument(&self, value: &Expression<'a>, call: &CallExpression<'a>) -> bool {
        let mut names = ReferencedNames::default();
        names.visit_arguments(&call.arguments);
        if names.0.values().sum::<usize>() > MAX_ARGUMENT_NAMES {
            return true;
        }
        with_budget(|budget| resolve_call_config_object(self.program, value, budget)).is_some()
            || with_budget(|budget| resolve_wrapped_config_object(self.program, value, budget))
                .is_some()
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
    /// parameter also names another value, because a reader can mix them up, or
    /// when a call can change an object before the function reads it.
    fn bind_arguments(
        &mut self,
        name: Option<&str>,
        call: &CallExpression<'a>,
        arguments: Vec<&'a Expression<'a>>,
        function: &mut Expression<'a>,
        is_only_copy: bool,
    ) -> Option<bool> {
        let params = match function {
            Expression::ArrowFunctionExpression(arrow) => arrow.params.clone_in(self.allocator),
            Expression::FunctionExpression(function) => function.params.clone_in(self.allocator),
            _ => return None,
        };
        // A local of the function would hide the name in a copy of the argument.
        let mut references = ReferencedNames::default();
        references.visit_arguments(&call.arguments);
        let mut names = BoundNames::default();
        names.visit_expression(function);
        if names.0.iter().any(|name| references.0.contains_key(name)) {
            return None;
        }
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
                follows_names: self.stage == Stage::Config,
                steps: Cell::new(0),
            },
            values: FxHashMap::default(),
            unknown: FxHashSet::default(),
            omitted: FxHashSet::default(),
            arguments: Vec::new(),
            outer_key: None,
            is_hidden: false,
            copies: 0,
            resolved: params.rest.is_none() && !call.arguments.iter().any(Argument::is_spread),
            budget: &mut self.budget,
        };
        if binder.resolved {
            binder.arguments = arguments;
            for (index, param) in params.items.iter().enumerate() {
                binder.bind_parameter(param, index, &names.0);
            }
        }
        binder.values.retain(|name, _| {
            counts
                .get(name.as_str())
                .is_some_and(|count| count.is_stable(false))
        });
        // No reader finds the value of a parameter that stays in the result.
        let mut references = ReferencedNames::default();
        references.visit_expression(function);
        let is_missing = |name: &String| {
            references.0.contains_key(name)
                && !binder.values.contains_key(name)
                && !binder.omitted.contains(name)
                && !binder.unknown.contains(name)
        };
        if names.0.iter().any(is_missing) || references.0.contains_key("arguments") {
            return None;
        }
        let has_changed_parameter = counts.values().any(|count| !count.is_stable(false));
        binder.resolved &= !has_changed_parameter;
        // An only copy without parameters stays as it is, also its locals.
        let is_moved = is_only_copy && params.items.is_empty();
        if !is_moved
            && OwnObjects::can_change(
                &binder,
                &self.effects,
                self.allocator.alloc(function.clone_in(self.allocator)),
            )
        {
            return None;
        }
        binder.visit_expression(function);
        Some(binder.resolved)
    }

    /// Take the top-level `function name() {}` as a function expression.
    fn take_declared_function(&mut self, name: &str) -> Option<Expression<'a>> {
        self.calls_left = self.calls_left.checked_sub(1)?;
        let function = self.function_copy(name)?;
        self.remove_function(name);
        Some(function)
    }

    /// Remove the body of the function `name`. The name keeps its binding.
    fn remove_function(&mut self, name: &str) {
        if let Some(init) = self.declarations.init_mut(self.program, name) {
            let _ = init.take_in(&self.allocator);
        }
        for statement in &mut self.program.body {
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
fn charge(budget: &mut CopySize, value: &Expression<'_>) -> Option<()> {
    if budget.is_used_up() {
        return None;
    }
    let left = budget.checked_sub(copy_size(value));
    *budget = left.unwrap_or_default();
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

/// Changes each `Object.assign({}, a, { b })` to `{ ...a, b }`.
struct ObjectFlattener<'a> {
    allocator: &'a Allocator,
    stage: Stage,
    last_changes: FxHashMap<String, usize>,
    /// The index of the current top-level statement.
    statement: usize,
    /// The number of new objects.
    count: usize,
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
    fn visit_object_expression(&mut self, object: &mut ObjectExpression<'a>) {
        let count = self.count;
        walk_mut::walk_object_expression(self, object);
        if self.count > count {
            splice_literal_spreads(self.allocator, object);
        }
    }

    fn visit_expression(&mut self, value: &mut Expression<'a>) {
        // The inner calls first, so a nested call is a new object too.
        walk_mut::walk_expression(self, value);
        if can_flatten(value, false)
            && (self.stage == Stage::Config || has_only_literal_sources(value))
            && !self.has_changed_source(value)
            && let Some(object) = flattened_object(self.allocator, value)
        {
            *value = object;
            self.count += 1;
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
