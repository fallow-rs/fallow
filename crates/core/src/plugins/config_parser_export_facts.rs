//! Facts about the names of a config program: where it declares them, which
//! statements change them, and which functions change their arguments.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::const_inline::mutated_receiver;
use super::super::merge_config::is_merge_config_callee;
use super::super::{
    MAX_CONFIG_WRAPPER_DEPTH, is_module_exports_target, top_level_variable_declarations,
};
use super::is_function;

/// Where the top-level statements declare and extend the names of a program.
#[derive(Default)]
pub(super) struct Declarations {
    pub(super) functions: FxHashSet<String>,
    /// The statement of the first variable with each name, and its place in the
    /// declaration.
    pub(super) variables: FxHashMap<String, (usize, usize)>,
    /// The number of statements such as `name.key = value` for each name. They
    /// change the object, but nothing else can read the object through them.
    pub(super) own_changes: FxHashMap<String, usize>,
    /// The names of the imports.
    pub(super) imports: FxHashSet<String>,
    /// The names that always hold the `path` module.
    path_names: FxHashSet<String>,
    /// Whether `require` is the function of Node, also through `createRequire`.
    has_node_require: bool,
    /// The names that always hold a module with functions that keep their
    /// arguments, or a function of such a module.
    pub(super) reading_names: FxHashSet<String>,
    /// The `name.push(...)` and `name.unshift(...)` statements of each name.
    pub(super) additions: FxHashMap<String, Vec<usize>>,
}

impl Declarations {
    pub(super) fn new(program: &Program<'_>) -> Self {
        let mut found = Self::default();
        for (index, statement) in program.body.iter().enumerate() {
            let declaration = match statement {
                Statement::VariableDeclaration(declaration) => declaration,
                Statement::ImportDeclaration(import) => {
                    let mut names = BoundNames::default();
                    names.visit_import_declaration(import);
                    found.imports.extend(names.0.iter().cloned());
                    let is_whole = import.specifiers.iter().flatten().all(|specifier| {
                        !matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_))
                    });
                    found.add_module(&import.source, names, is_whole);
                    continue;
                }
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
                    if let Some(name) = changed_object(statement) {
                        *found.own_changes.entry(name).or_default() += 1;
                    }
                    continue;
                }
            };
            for (place, declarator) in declaration.declarations.iter().enumerate() {
                if let Some(module) = declarator.init.as_ref().and_then(required_module) {
                    let mut names = BoundNames::default();
                    names.visit_binding_pattern(&declarator.id);
                    let is_whole = matches!(&declarator.id, BindingPattern::BindingIdentifier(_));
                    found.add_module(module, names, is_whole);
                }
                if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                    let name = id.name.to_string();
                    found.variables.entry(name).or_insert((index, place));
                }
            }
        }
        found.keep_unchanged_modules(program);
        found
    }

    /// Record the names that the file takes from `module`. `is_whole` is true
    /// when each name holds the module itself.
    fn add_module(&mut self, module: &StringLiteral<'_>, names: BoundNames, is_whole: bool) {
        match module.value.as_str() {
            Some("path" | "node:path") => {
                if is_whole {
                    self.path_names.extend(names.0.iter().cloned());
                }
                self.reading_names.extend(names.0);
            }
            Some("webpack-merge") => self.reading_names.extend(names.0),
            _ => {}
        }
    }

    /// Forget the modules in names that the file changes, and the modules that
    /// another `require` gives.
    fn keep_unchanged_modules(&mut self, program: &Program<'_>) {
        let mut changes = ChangedNames::default();
        changes.visit_program(program);
        let has_node_require =
            !changes.names.contains("require") && self.takes_node_require(program);
        self.has_node_require = has_node_require;
        let imports = std::mem::take(&mut self.imports);
        let is_kept = |name: &String| {
            !changes.names.contains(name) && (has_node_require || imports.contains(name))
        };
        self.path_names.retain(is_kept);
        self.reading_names.retain(is_kept);
        self.imports = imports;
    }

    /// Whether a top-level statement declares `name`.
    pub(super) fn is_declared(&self, name: &str) -> bool {
        self.functions.contains(name)
            || self.variables.contains_key(name)
            || self.imports.contains(name)
    }

    /// Whether `name` is a top-level function.
    pub(super) fn is_function(&self, program: &Program<'_>, name: &str) -> bool {
        self.functions.contains(name) || self.init(program, name).is_some_and(is_function)
    }

    /// Whether the file declares no other `require` than that of `createRequire`.
    fn takes_node_require(&self, program: &Program<'_>) -> bool {
        !self.functions.contains("require")
            && (!self.variables.contains_key("require")
                || self.init(program, "require").is_some_and(|init| {
                    matches!(init.get_inner_expression(), Expression::CallExpression(call)
                        if matches!(&call.callee,
                            Expression::Identifier(id) if id.name == "createRequire"))
                }))
    }

    /// Whether `callee` always gives a string: `path.resolve`, `path.join`,
    /// or `require.resolve`.
    pub(super) fn gives_string(&self, callee: &Expression<'_>) -> bool {
        let Expression::StaticMemberExpression(member) = callee.get_inner_expression() else {
            return false;
        };
        let is_path = |name: &str| self.path_names.contains(name);
        match (
            member.property.name.as_str(),
            member.object.get_inner_expression(),
        ) {
            ("resolve", Expression::Identifier(id)) if id.name == "require" => {
                self.has_node_require
            }
            ("resolve" | "join", Expression::Identifier(id)) => is_path(&id.name),
            ("resolve" | "join", Expression::StaticMemberExpression(flavor)) => {
                matches!(flavor.property.name.as_str(), "posix" | "win32")
                    && matches!(&flavor.object, Expression::Identifier(id) if is_path(&id.name))
            }
            _ => false,
        }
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

/// The name with the only object that a statement such as `name.key = value` or
/// `name.list.push(value)` changes. `None` when the statement names it again.
fn changed_object(statement: &Statement<'_>) -> Option<String> {
    let Statement::ExpressionStatement(statement) = statement else {
        return None;
    };
    let mut changes = ChangedNames::default();
    match &statement.expression {
        Expression::AssignmentExpression(assign) => changes.visit_assignment_target(&assign.left),
        Expression::CallExpression(call) => changes
            .written
            .extend(mutated_receiver(call).into_iter().map(str::to_owned)),
        _ => return None,
    }
    let references = {
        let mut names = ReferencedNames::default();
        names.visit_expression(&statement.expression);
        names.0
    };
    let mut names = changes.written.into_iter();
    let name = names.next().filter(|_| names.next().is_none())?;
    (references.get(&name) == Some(&1)).then_some(name)
}

/// The module of a `require('module')` call.
pub(super) fn required_module<'e, 'a>(value: &'e Expression<'a>) -> Option<&'e StringLiteral<'a>> {
    let Expression::CallExpression(call) = value.get_inner_expression() else {
        return None;
    };
    match (&call.callee, call.arguments.first()) {
        (Expression::Identifier(id), Some(Argument::StringLiteral(module)))
            if id.name == "require" =>
        {
            Some(module)
        }
        _ => None,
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

/// Finds a second name for the global `Object`, as in `const O = Object`.
#[derive(Default)]
struct ObjectAlias(bool);

impl<'a> Visit<'a> for ObjectAlias {
    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        self.0 |= matches!(&declarator.id, BindingPattern::BindingIdentifier(_))
            && matches!(declarator.init.as_ref().map(Expression::get_inner_expression),
                Some(Expression::Identifier(id)) if id.name == "Object");
        walk::walk_variable_declarator(self, declarator);
    }
}

/// Whether the program declares its own `Object`, or can write to the global one.
pub(super) fn changes_object(program: &Program<'_>) -> bool {
    let mut names = BoundNames::default();
    names.visit_program(program);
    let mut changes = ChangedNames::default();
    changes.visit_program(program);
    let mut alias = ObjectAlias::default();
    alias.visit_program(program);
    alias.0
        || names.0.contains("Object")
        || changes.names.contains("Object")
        || changes.writes_assign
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
    /// The names with an object that a write or a mutating call changes.
    pub(super) written: FxHashSet<String>,
    /// The names that an assignment gives a new value, and the names that lose
    /// a key through `delete`.
    pub(super) reassigned: FxHashSet<String>,
    /// The keys of `exports` and `module.exports` that a write changes.
    pub(super) export_keys: FxHashSet<String>,
    /// Whether a write or a mutating call changes another key of the exports.
    pub(super) has_unknown_export_key: bool,
    pub(super) is_delete: bool,
    /// Whether a write changes a key that [`is_assign_key`] accepts.
    pub(super) writes_assign: bool,
    pub(super) write_depth: usize,
    /// The number of member expressions around the current name.
    member_depth: usize,
}

/// Whether a write to a key with this name can replace the global
/// `Object.assign`, as in `globalThis.Object.assign = value`.
fn is_assign_key(name: &str) -> bool {
    matches!(name, "assign" | "Object")
}

impl<'a> Visit<'a> for ChangedNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_delete {
            self.reassigned.insert(id.name.to_string());
        }
        if self.write_depth > 0 {
            self.names.insert(id.name.to_string());
            if self.member_depth > 0 {
                self.written.insert(id.name.to_string());
            }
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        self.writes_assign |= self.write_depth > 0 && is_assign_key(member.property.name.as_str());
        if self.write_depth > 0 && is_exports(&member.object) {
            self.export_keys.insert(member.property.name.to_string());
        }
        self.member_depth += 1;
        walk::walk_static_member_expression(self, member);
        self.member_depth -= 1;
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        let is_write = self.write_depth > 0;
        self.has_unknown_export_key |= is_write && is_exports(&member.object);
        self.writes_assign |= is_write
            && matches!(member.expression.get_inner_expression(),
                Expression::StringLiteral(key) if key.value.as_str().is_some_and(is_assign_key));
        self.member_depth += 1;
        walk::walk_computed_member_expression(self, member);
        self.member_depth -= 1;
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
            self.written.insert(name.to_owned());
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

/// The variables whose value a `mergeConfig` call gives. The reader of a merge
/// follows call arguments and names to that call, but not a spread.
#[derive(Default)]
pub(super) struct MergeNames {
    names: FxHashSet<String>,
    /// Whether the file can have such a call.
    has_merges: bool,
}

impl MergeNames {
    pub(super) fn new(program: &Program<'_>) -> Self {
        let mut merges = Self {
            names: FxHashSet::default(),
            has_merges: program.source_text.contains("mergeConfig"),
        };
        if !merges.has_merges {
            return merges;
        }
        for _ in 0..MAX_CONFIG_WRAPPER_DEPTH {
            let found: Vec<_> = top_level_variable_declarations(program)
                .flat_map(|declaration| &declaration.declarations)
                .filter_map(|declarator| {
                    let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                        return None;
                    };
                    merges
                        .is_in(declarator.init.as_ref()?)
                        .then(|| id.name.to_string())
                })
                .collect();
            merges.names.extend(found);
        }
        merges
    }

    /// Whether `value` has a merge outside of an object literal.
    pub(super) fn is_in(&self, value: &Expression<'_>) -> bool {
        let mut finder = MergeFinder {
            names: &self.names,
            is_found: false,
        };
        if self.has_merges {
            finder.visit_expression(value);
        }
        finder.is_found
    }
}

struct MergeFinder<'n> {
    names: &'n FxHashSet<String>,
    is_found: bool,
}

impl<'a> Visit<'a> for MergeFinder<'_> {
    fn visit_expression(&mut self, value: &Expression<'a>) {
        match value {
            Expression::ObjectExpression(_) => {}
            Expression::CallExpression(call) if is_merge_config_callee(&call.callee) => {
                self.is_found = true;
            }
            Expression::Identifier(id) => self.is_found |= self.names.contains(id.name.as_str()),
            _ => walk::walk_expression(self, value),
        }
    }
}
