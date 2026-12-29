//! Facts about the names of a config program: where it declares them, which
//! statements change them, and which functions change their arguments.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::const_inline::mutated_receiver;
use super::super::is_module_exports_target;
use super::MAX_NAME_HOPS;

/// Where the top-level statements declare and extend the names of a program.
#[derive(Default)]
pub(super) struct Declarations {
    pub(super) functions: FxHashSet<String>,
    /// The statement of the first variable with each name, and its place in the
    /// declaration.
    pub(super) variables: FxHashMap<String, (usize, usize)>,
    /// The functions that change a parameter or a top-level variable.
    pub(super) mutators: FxHashSet<String>,
    /// The `name.push(...)` and `name.unshift(...)` statements of each name.
    pub(super) additions: FxHashMap<String, Vec<usize>>,
}

impl Declarations {
    pub(super) fn new(program: &Program<'_>) -> Self {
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
            for (place, declarator) in declaration.declarations.iter().enumerate() {
                if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                    let name = id.name.to_string();
                    found.variables.entry(name).or_insert((index, place));
                }
            }
        }
        found.mutators = found.find_mutators(program);
        found
    }

    pub(super) fn find_mutators(&self, program: &Program<'_>) -> FxHashSet<String> {
        let mut effects = FunctionEffects {
            variables: &self.variables,
            functions: Vec::new(),
        };
        effects.visit_program(program);
        let mut mutators: FxHashSet<String> = effects
            .functions
            .iter()
            .filter(|effect| effect.changes)
            .map(|effect| effect.name.clone())
            .collect();
        // A function that calls a mutator can pass its parameter on.
        for _ in 0..MAX_NAME_HOPS {
            let callers: Vec<_> = effects
                .functions
                .iter()
                .filter(|effect| !mutators.contains(&effect.name))
                .filter(|effect| !effect.references.is_disjoint(&mutators))
                .map(|effect| effect.name.clone())
                .collect();
            if callers.is_empty() {
                break;
            }
            mutators.extend(callers);
        }
        mutators
    }

    pub(super) fn add_function(&mut self, function: &Function<'_>) {
        if let Some(id) = &function.id {
            self.functions.insert(id.name.to_string());
        }
    }

    /// The init of the variable `name`.
    pub(super) fn init<'e, 'a>(
        &self,
        program: &'e Program<'a>,
        name: &str,
    ) -> Option<&'e Expression<'a>> {
        let (statement, place) = *self.variables.get(name)?;
        let declaration = match &program.body[statement] {
            Statement::VariableDeclaration(declaration) => declaration,
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(declaration) => declaration,
                _ => return None,
            },
            _ => return None,
        };
        declaration.declarations[place].init.as_ref()
    }

    pub(super) fn init_mut<'p, 'a>(
        &self,
        program: &'p mut Program<'a>,
        name: &str,
    ) -> Option<&'p mut Expression<'a>> {
        let (statement, place) = *self.variables.get(name)?;
        let declaration = match &mut program.body[statement] {
            Statement::VariableDeclaration(declaration) => declaration,
            Statement::ExportDeclaration(export) => match &mut export.declaration {
                Declaration::VariableDeclaration(declaration) => declaration,
                _ => return None,
            },
            _ => return None,
        };
        declaration.declarations[place].init.as_mut()
    }
}

/// What one top-level function does with the names outside its body.
pub(super) struct FunctionEffect {
    pub(super) name: String,
    /// Whether it changes a parameter or a top-level variable.
    pub(super) changes: bool,
    pub(super) references: FxHashSet<String>,
}

/// Collects the [`FunctionEffect`] of each named function.
pub(super) struct FunctionEffects<'d> {
    pub(super) variables: &'d FxHashMap<String, (usize, usize)>,
    pub(super) functions: Vec<FunctionEffect>,
}

impl FunctionEffects<'_> {
    pub(super) fn add<'a>(
        &mut self,
        name: &str,
        params: &FormalParameters<'a>,
        body: &FunctionBody<'a>,
    ) {
        let mut parameters = BoundNames::default();
        parameters.visit_formal_parameters(params);
        let mut locals = BoundNames::default();
        locals.visit_function_body(body);
        let mut changes = ChangedNames::default();
        changes.visit_function_body(body);
        let mut references = ReferencedNames::default();
        references.visit_function_body(body);
        self.push(name, &parameters, &locals, &changes, references);
    }

    pub(super) fn push(
        &mut self,
        name: &str,
        parameters: &BoundNames,
        locals: &BoundNames,
        changes: &ChangedNames,
        references: ReferencedNames,
    ) {
        let changes = changes.names.iter().any(|name| {
            parameters.0.contains(name)
                || (self.variables.contains_key(name) && !locals.0.contains(name))
        });
        self.functions.push(FunctionEffect {
            name: name.to_owned(),
            changes,
            references: references.0.into_keys().collect(),
        });
    }
}

impl<'a> Visit<'a> for FunctionEffects<'_> {
    fn visit_function(&mut self, function: &Function<'a>, _flags: ScopeFlags) {
        if let (Some(id), Some(body)) = (&function.id, &function.body) {
            self.add(&id.name, &function.params, body);
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let (BindingPattern::BindingIdentifier(id), Some(init)) =
            (&declarator.id, &declarator.init)
        else {
            return;
        };
        match init.get_inner_expression() {
            Expression::FunctionExpression(function) => {
                if let Some(body) = &function.body {
                    self.add(&id.name, &function.params, body);
                }
            }
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => self.add(&id.name, &arrow.params, body),
                body => {
                    let Some(value) = body.as_expression() else {
                        return;
                    };
                    let mut parameters = BoundNames::default();
                    parameters.visit_formal_parameters(&arrow.params);
                    let mut changes = ChangedNames::default();
                    changes.visit_expression(value);
                    let mut references = ReferencedNames::default();
                    references.visit_expression(value);
                    self.push(
                        &id.name,
                        &parameters,
                        &BoundNames::default(),
                        &changes,
                        references,
                    );
                }
            },
            _ => {}
        }
    }
}

/// The index of the last statement that changes each name.
pub(super) fn last_changes(program: &Program<'_>) -> FxHashMap<String, usize> {
    let mut last = FxHashMap::default();
    for (index, statement) in program.body.iter().enumerate() {
        let mut changes = ChangedNames::default();
        changes.visit_statement(statement);
        last.extend(changes.names.into_iter().map(|name| (name, index)));
    }
    last
}

/// The last top-level statement that names each name, and how often it does.
pub(super) fn last_references(program: &Program<'_>) -> FxHashMap<String, (usize, usize)> {
    let mut last = FxHashMap::default();
    for (index, statement) in program.body.iter().enumerate() {
        let mut references = ReferencedNames::default();
        references.visit_statement(statement);
        last.extend(
            references
                .0
                .into_iter()
                .map(|(name, count)| (name, (index, count))),
        );
    }
    last
}

/// Whether the program declares its own `Object`, or writes to the global one.
pub(super) fn changes_object(program: &Program<'_>) -> bool {
    let mut names = BoundNames::default();
    names.visit_program(program);
    let mut changes = ChangedNames::default();
    changes.visit_program(program);
    names.0.contains("Object") || changes.names.contains("Object") || changes.writes_assign
}

/// The list in a `name.push(...)` or `name.unshift(...)` statement.
pub(super) fn extended_list<'e>(statement: &'e Statement<'_>) -> Option<&'e str> {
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
pub(super) fn adding_call<'p, 'a>(
    statement: &'p mut Statement<'a>,
) -> Option<&'p mut CallExpression<'a>> {
    match statement {
        Statement::ExpressionStatement(statement) => match &mut statement.expression {
            Expression::CallExpression(call) => Some(call),
            _ => None,
        },
        _ => None,
    }
}

/// The names that `value` reads.
pub(super) fn referenced_names(value: &Expression<'_>) -> FxHashSet<String> {
    let mut names = ReferencedNames::default();
    names.visit_expression(value);
    names.0.into_keys().collect()
}

/// The number of references to each name.
#[derive(Default)]
pub(super) struct ReferencedNames(pub(super) FxHashMap<String, usize>);

impl<'a> Visit<'a> for ReferencedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        *self.0.entry(id.name.to_string()).or_default() += 1;
    }
}

#[derive(Default)]
pub(super) struct BoundNames(pub(super) FxHashSet<String>);

impl<'a> Visit<'a> for BoundNames {
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        self.0.insert(id.name.to_string());
    }
}

/// The names that `statement` and the later statements change, with a write or
/// a mutating call. The value that a caller took from `statement` does not count.
pub(super) fn changed_names_from(program: &Program<'_>, statement: usize) -> FxHashSet<String> {
    let mut changes = ChangedNames::default();
    for later in program.body.iter().skip(statement) {
        changes.visit_statement(later);
    }
    changes.names
}

#[derive(Default)]
pub(super) struct ChangedNames {
    pub(super) names: FxHashSet<String>,
    /// The names that an assignment gives a new value, and the names that lose
    /// a key through `delete`.
    pub(super) reassigned: FxHashSet<String>,
    /// The keys of `exports` and `module.exports` that a write changes.
    pub(super) export_keys: FxHashSet<String>,
    /// Whether a write or a mutating call changes another key of the exports.
    pub(super) has_unknown_export_key: bool,
    pub(super) is_delete: bool,
    /// Whether a write changes a key with the name `assign`, as in
    /// `globalThis.Object.assign = value`.
    pub(super) writes_assign: bool,
    pub(super) write_depth: usize,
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
        self.writes_assign |= self.write_depth > 0 && member.property.name == "assign";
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
pub(super) fn is_exports_target(target: &AssignmentTarget<'_>) -> bool {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => id.name == "exports",
        AssignmentTarget::StaticMemberExpression(member) => {
            is_module_exports_target(target) || is_exports(&member.object)
        }
        _ => false,
    }
}

pub(super) fn is_exports(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::Identifier(id) => id.name == "exports",
        Expression::StaticMemberExpression(member) => {
            member.property.name == "exports"
                && matches!(&member.object, Expression::Identifier(id) if id.name == "module")
        }
        _ => false,
    }
}
