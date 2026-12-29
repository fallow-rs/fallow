//! Which functions of a config program can change an object that they do not
//! make, and which calls of a value share an object with the rest of it.

use std::cell::Cell;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::merge_config::{is_define_config_callee, is_merge_config_callee};
use super::super::visitors::is_object_assign_call;
use super::facts::{BoundNames, ChangedNames, Declarations, ReferencedNames, referenced_names};

/// Methods that give a new value and keep their receiver and arguments.
const READING_METHODS: &[&str] = &[
    "concat",
    "endsWith",
    "every",
    "filter",
    "find",
    "flat",
    "flatMap",
    "includes",
    "join",
    "map",
    "replace",
    "slice",
    "some",
    "split",
    "startsWith",
    "toString",
    "trim",
];

/// Globals with functions that keep their arguments. The methods of `Object`
/// that change an object are changes of the program, not calls of this kind.
const READING_GLOBALS: &[&str] = &[
    "Array", "Boolean", "JSON", "Math", "Number", "Object", "String", "console", "parseInt",
    "process", "require",
];

/// The top-level functions with an effect on an object from outside.
#[derive(Default)]
pub(super) struct Effects {
    /// The functions that change a parameter or a top-level variable.
    pub(super) mutators: FxHashSet<String>,
    /// The functions that pass an object to a function that the file does not
    /// show, or that change an object of unknown origin.
    suspects: FxHashSet<String>,
    /// The names that each function reads.
    reads: FxHashMap<String, FxHashSet<String>>,
}

impl Effects {
    pub(super) fn new(program: &Program<'_>, declarations: &Declarations) -> Self {
        let mut found = FunctionEffects {
            declarations,
            program,
            functions: Vec::new(),
        };
        found.visit_program(program);
        let mut callers: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for function in &found.functions {
            for name in &function.references {
                callers.entry(name).or_default().push(&function.name);
            }
        }
        // A function that calls a mutator can pass its parameter on.
        let with_callers = |has_effect: fn(&FunctionEffect) -> bool| {
            let mut names = FxHashSet::default();
            let mut open: Vec<&str> = found
                .functions
                .iter()
                .filter(|function| has_effect(function))
                .map(|function| function.name.as_str())
                .collect();
            while let Some(name) = open.pop() {
                if names.insert(name.to_owned()) {
                    open.extend(callers.get(name).into_iter().flatten());
                }
            }
            names
        };
        let mutators = with_callers(|function| function.changes);
        let suspects = with_callers(|function| function.is_suspect);
        let mut reads: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
        for function in found.functions {
            reads
                .entry(function.name)
                .or_default()
                .extend(function.references);
        }
        Self {
            mutators,
            suspects,
            reads,
        }
    }

    /// Whether a call in `values` can change an object that another part of
    /// `values` also reads, as in `[helpers.change(base), make(base)]`. Each
    /// call that the file does not show takes one from `calls_left`.
    pub(super) fn shares_changed_object(
        &self,
        program: &Program<'_>,
        declarations: &Declarations,
        values: &[&Expression<'_>],
        calls_left: &Cell<usize>,
    ) -> bool {
        let mut finder = UnknownCalls {
            is_unknown: |callee: &Expression<'_>| match callee.get_inner_expression() {
                Expression::Identifier(id) if self.reads.contains_key(id.name.as_str()) => {
                    self.suspects.contains(id.name.as_str())
                }
                callee => !is_reading_callee(declarations, callee),
            },
            calls: Vec::new(),
        };
        for value in values {
            finder.visit_expression(value);
        }
        if finder.calls.is_empty() {
            return false;
        }
        let mut all = ReferencedNames::default();
        for value in values {
            all.visit_expression(value);
        }
        for inside in &finder.calls {
            let Some(left) = calls_left.get().checked_sub(1) else {
                return true;
            };
            calls_left.set(left);
            let outside = all
                .0
                .iter()
                .filter(|(name, count)| inside.0.get(*name).is_none_or(|own| own < *count))
                .map(|(name, _)| name.clone());
            let outside = self.reachable_objects(program, declarations, outside);
            if outside.is_empty() {
                continue;
            }
            let inside = inside.0.keys().cloned();
            let inside = self.reachable_objects(program, declarations, inside);
            if !inside.is_disjoint(&outside) {
                return true;
            }
        }
        false
    }

    /// The top-level variables with an object that `names` lead to.
    fn reachable_objects(
        &self,
        program: &Program<'_>,
        declarations: &Declarations,
        names: impl Iterator<Item = String>,
    ) -> FxHashSet<String> {
        let mut objects = FxHashSet::default();
        let mut seen = FxHashSet::default();
        let mut open: Vec<String> = names.collect();
        while let Some(name) = open.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(reads) = self.reads.get(&name) {
                open.extend(reads.iter().cloned());
            } else if let Some(init) = declarations.init(program, &name)
                && can_be_shared(init)
            {
                open.extend(referenced_names(init));
                objects.insert(name);
            }
        }
        objects
    }
}

/// Whether a variable with this value can hold an object that a call changes.
fn can_be_shared(init: &Expression<'_>) -> bool {
    match init.get_inner_expression() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::BinaryExpression(_)
        | Expression::UnaryExpression(_) => false,
        Expression::CallExpression(call) => {
            !matches!(&call.callee, Expression::Identifier(id) if id.name == "require")
        }
        _ => true,
    }
}

/// Whether a function from outside the file only reads its arguments.
fn is_reading_callee(declarations: &Declarations, callee: &Expression<'_>) -> bool {
    let reads = |name: &str| {
        declarations.reading_names.contains(name)
            || (READING_GLOBALS.contains(&name) && !declarations.variables.contains_key(name))
    };
    if is_merge_config_callee(callee) || is_define_config_callee(callee) {
        return true;
    }
    match callee {
        Expression::Identifier(id) => reads(&id.name),
        Expression::StaticMemberExpression(member) => {
            READING_METHODS.contains(&member.property.name.as_str())
                || matches!(member.object.get_inner_expression(),
                    Expression::Identifier(id) if reads(&id.name))
        }
        _ => false,
    }
}

/// Collects the names in each call of a function that can change its arguments.
struct UnknownCalls<F> {
    is_unknown: F,
    calls: Vec<ReferencedNames>,
}

impl<'a, F: Fn(&Expression<'a>) -> bool> Visit<'a> for UnknownCalls<F> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if !(self.is_unknown)(&call.callee) {
            walk::walk_call_expression(self, call);
            return;
        }
        let mut names = ReferencedNames::default();
        names.visit_call_expression(call);
        self.calls.push(names);
    }
}

/// What one top-level function does with the names outside its body.
struct FunctionEffect {
    name: String,
    /// Whether it changes a parameter or a top-level variable.
    changes: bool,
    is_suspect: bool,
    references: FxHashSet<String>,
}

/// The body of a function.
#[derive(Clone, Copy)]
enum Body<'e, 'a> {
    Statements(&'e FunctionBody<'a>),
    Value(&'e Expression<'a>),
}

impl<'a> Body<'_, 'a> {
    fn read<V: Visit<'a>>(self, mut visitor: V) -> V {
        match self {
            Self::Statements(body) => visitor.visit_function_body(body),
            Self::Value(value) => visitor.visit_expression(value),
        }
        visitor
    }
}

/// Collects the [`FunctionEffect`] of each named function.
struct FunctionEffects<'d, 'a> {
    declarations: &'d Declarations,
    program: &'d Program<'a>,
    functions: Vec<FunctionEffect>,
}

impl<'a> FunctionEffects<'_, 'a> {
    fn add(&mut self, name: &str, params: &FormalParameters<'a>, body: Body<'_, 'a>) {
        let mut parameters = BoundNames::default();
        parameters.visit_formal_parameters(params);
        let mut parameters = parameters.0;
        parameters.insert("arguments".to_owned());
        let locals = body.read(BoundNames::default()).0;
        let changes = body.read(ChangedNames::default());
        let origins = body.read(Origins::default());
        let is_outside = |name: &String| {
            parameters.contains(name)
                || (self.declarations.variables.contains_key(name) && !locals.contains(name))
        };
        let outside = origins.reached_from(origins.sources().filter(|name| is_outside(name)));
        let unknown = origins.reached_from(origins.unknown.iter());
        let calls = body.read(UnknownCalls {
            is_unknown: |callee: &Expression<'_>| match callee.get_inner_expression() {
                Expression::Identifier(id)
                    if locals.contains(id.name.as_str())
                        || parameters.contains(id.name.as_str()) =>
                {
                    true
                }
                Expression::Identifier(id)
                    if self.declarations.is_function(self.program, &id.name) =>
                {
                    false
                }
                callee => !is_reading_callee(self.declarations, callee),
            },
            calls: Vec::new(),
        });
        self.functions.push(FunctionEffect {
            name: name.to_owned(),
            changes: changes.names.iter().any(is_outside) || !changes.written.is_disjoint(&outside),
            is_suspect: !calls.calls.is_empty() || !changes.written.is_disjoint(&unknown),
            references: body
                .read(ReferencedNames::default())
                .0
                .into_keys()
                .collect(),
        });
    }
}

impl<'a> Visit<'a> for FunctionEffects<'_, 'a> {
    fn visit_function(&mut self, function: &Function<'a>, _flags: ScopeFlags) {
        if let (Some(id), Some(body)) = (&function.id, &function.body) {
            self.add(&id.name, &function.params, Body::Statements(body));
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
                    self.add(&id.name, &function.params, Body::Statements(body));
                }
            }
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    self.add(&id.name, &arrow.params, Body::Statements(body));
                }
                body => {
                    if let Some(value) = body.as_expression() {
                        self.add(&id.name, &arrow.params, Body::Value(value));
                    }
                }
            },
            _ => {}
        }
    }
}

/// Where the objects in the local names of a function come from.
#[derive(Default)]
struct Origins {
    /// The local names that can hold the same object as each name.
    aliases: FxHashMap<String, Vec<String>>,
    /// The local names with an object that the function does not show.
    unknown: FxHashSet<String>,
}

impl Origins {
    fn sources(&self) -> impl Iterator<Item = &String> {
        self.aliases.keys()
    }

    /// Each local name that can hold the object of one of `names`.
    fn reached_from<'n>(&'n self, names: impl Iterator<Item = &'n String>) -> FxHashSet<String> {
        let mut reached = FxHashSet::default();
        let mut open: Vec<&String> = names.collect();
        while let Some(name) = open.pop() {
            if reached.insert(name.clone()) {
                open.extend(self.aliases.get(name).into_iter().flatten());
            }
        }
        reached
    }

    /// Record that each of `names` takes `value`.
    fn add(&mut self, names: &FxHashSet<String>, value: &Expression<'_>) {
        let mut roots = Vec::new();
        if !collect_roots(value, &mut roots) {
            self.unknown.extend(names.iter().cloned());
        }
        for root in roots {
            let aliases = self.aliases.entry(root.to_owned()).or_default();
            aliases.extend(names.iter().cloned());
        }
    }
}

/// Collect the names that can hold the same object as `value`. Returns false
/// when `value` can also hold another object from outside.
fn collect_roots<'e>(value: &'e Expression<'_>, roots: &mut Vec<&'e str>) -> bool {
    match value.get_inner_expression() {
        Expression::Identifier(id) => {
            roots.push(id.name.as_str());
            true
        }
        Expression::StaticMemberExpression(member) => collect_roots(&member.object, roots),
        Expression::ComputedMemberExpression(member) => collect_roots(&member.object, roots),
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => collect_roots(&member.object, roots),
            ChainElement::ComputedMemberExpression(member) => collect_roots(&member.object, roots),
            _ => false,
        },
        Expression::ConditionalExpression(choice) => {
            let is_known = collect_roots(&choice.consequent, roots);
            collect_roots(&choice.alternate, roots) && is_known
        }
        Expression::LogicalExpression(choice) => {
            let is_known = collect_roots(&choice.left, roots);
            collect_roots(&choice.right, roots) && is_known
        }
        Expression::AssignmentExpression(assign) => collect_roots(&assign.right, roots),
        Expression::AwaitExpression(awaited) => collect_roots(&awaited.argument, roots),
        call @ Expression::CallExpression(assign) if is_object_assign_call(call) => assign
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(|target| collect_roots(target, roots)),
        value => referenced_names(value).is_empty(),
    }
}

impl<'a> Visit<'a> for Origins {
    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let Some(init) = &declarator.init {
            let mut names = BoundNames::default();
            names.visit_binding_pattern(&declarator.id);
            self.add(&names.0, init);
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        let mut targets = ChangedNames::default();
        targets.visit_assignment_target(&assign.left);
        targets.names.retain(|name| !targets.written.contains(name));
        self.add(&targets.names, &assign.right);
        walk::walk_assignment_expression(self, assign);
    }

    fn visit_for_of_statement(&mut self, statement: &ForOfStatement<'a>) {
        let mut names = BoundNames::default();
        names.visit_for_statement_left(&statement.left);
        self.add(&names.0, &statement.right);
        walk::walk_for_of_statement(self, statement);
    }

    fn visit_formal_parameters(&mut self, params: &FormalParameters<'a>) {
        let mut names = BoundNames::default();
        names.visit_formal_parameters(params);
        self.unknown.extend(names.0);
        walk::walk_formal_parameters(self, params);
    }
}
