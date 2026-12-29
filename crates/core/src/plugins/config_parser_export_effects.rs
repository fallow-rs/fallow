//! Which functions of a config program can change an object that they do not
//! make, and which calls of a value share an object with the rest of it.

use std::cell::Cell;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::merge_config::{is_define_config_callee, is_merge_config_callee};
use super::facts::{BoundNames, ChangedNames, Declarations, ReferencedNames, referenced_names};
use super::is_function;

/// Globals with functions that keep their arguments. The methods of `Object`
/// that change an object are changes of the program, not calls of this kind.
const READING_GLOBALS: &[&str] = &[
    "Boolean", "JSON", "Math", "Number", "Object", "String", "console", "parseInt", "process",
    "require",
];

/// The top-level functions with an effect on an object from outside.
#[derive(Default)]
pub(super) struct Effects {
    /// The functions that change a parameter or a top-level variable.
    pub(super) mutators: FxHashSet<String>,
    /// The functions with a write or a call that can change an object from
    /// outside. Each other function only reads its arguments.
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
            is_reading: |call: &CallExpression<'_>| match call.callee.get_inner_expression() {
                Expression::Identifier(id) if self.reads.contains_key(id.name.as_str()) => {
                    !self.suspects.contains(id.name.as_str())
                }
                _ => is_reading_call(declarations, call),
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

/// Whether `call` cannot change an object of its arguments. A name proves this
/// only for a global or an import that the file does not change, and a callback
/// can change each object that it gets.
fn is_reading_call(declarations: &Declarations, call: &CallExpression<'_>) -> bool {
    if call
        .arguments
        .iter()
        .any(|argument| argument.as_expression().is_none_or(is_function))
    {
        return false;
    }
    let reads = |name: &str| {
        declarations.reading_names.contains(name)
            || (READING_GLOBALS.contains(&name) && !declarations.is_declared(name))
    };
    match call.callee.get_inner_expression() {
        callee @ Expression::Identifier(id) => {
            reads(&id.name)
                || (declarations.imports.contains(id.name.as_str())
                    && (is_merge_config_callee(callee) || is_define_config_callee(callee)))
        }
        Expression::StaticMemberExpression(member) => match member.object.get_inner_expression() {
            Expression::Identifier(id) => reads(&id.name),
            // A method of a literal reads the literal.
            Expression::ArrayExpression(_)
            | Expression::StringLiteral(_)
            | Expression::TemplateLiteral(_) => true,
            _ => false,
        },
        _ => false,
    }
}

/// Collects the names in each call, `new` expression and tagged template that
/// can change an object of its arguments.
struct UnknownCalls<F> {
    is_reading: F,
    calls: Vec<ReferencedNames>,
}

impl<'a, F: Fn(&CallExpression<'a>) -> bool> Visit<'a> for UnknownCalls<F> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if (self.is_reading)(call) {
            walk::walk_call_expression(self, call);
            return;
        }
        let mut names = ReferencedNames::default();
        names.visit_call_expression(call);
        self.calls.push(names);
    }

    fn visit_new_expression(&mut self, new: &NewExpression<'a>) {
        let mut names = ReferencedNames::default();
        names.visit_new_expression(new);
        self.calls.push(names);
    }

    fn visit_tagged_template_expression(&mut self, template: &TaggedTemplateExpression<'a>) {
        let mut names = ReferencedNames::default();
        names.visit_tagged_template_expression(template);
        self.calls.push(names);
    }
}

/// What one top-level function does with the names outside its body.
struct FunctionEffect {
    name: String,
    /// Whether it changes a parameter, a top-level variable, or a local that
    /// can hold an object from outside.
    changes: bool,
    /// Whether it makes a change or a call that can reach an outside object.
    is_suspect: bool,
    references: FxHashSet<String>,
}

/// The parameters and the body of a function.
#[derive(Clone, Copy)]
struct Code<'e, 'a> {
    params: &'e FormalParameters<'a>,
    body: Body<'e, 'a>,
}

#[derive(Clone, Copy)]
enum Body<'e, 'a> {
    Statements(&'e FunctionBody<'a>),
    Value(&'e Expression<'a>),
}

impl<'a> Code<'_, 'a> {
    /// Visit the body, and the default values of the parameters.
    fn read<V: Visit<'a>>(self, mut visitor: V) -> V {
        visitor.visit_formal_parameters(self.params);
        match self.body {
            Body::Statements(body) => visitor.visit_function_body(body),
            Body::Value(value) => visitor.visit_expression(value),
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
    fn add(&mut self, name: &str, code: Code<'_, 'a>) {
        let locals = code.read(BoundNames::default()).0;
        let new_objects = code.read(NewObjects::default()).0;
        let changes = code.read(ChangedNames::default());
        let mut parameters = BoundNames::default();
        parameters.visit_formal_parameters(code.params);
        let parameters = parameters.0;
        let changes_outside = changes.names.iter().any(|name| {
            name == "arguments"
                || parameters.contains(name)
                || (self.declarations.variables.contains_key(name) && !locals.contains(name))
                || (changes.written.contains(name)
                    && locals.contains(name)
                    && !new_objects.contains(name))
        });
        let calls = code.read(UnknownCalls {
            is_reading: |call: &CallExpression<'_>| match call.callee.get_inner_expression() {
                Expression::Identifier(id) if locals.contains(id.name.as_str()) => false,
                Expression::Identifier(id)
                    if self.declarations.is_function(self.program, &id.name) =>
                {
                    true
                }
                _ => is_reading_call(self.declarations, call),
            },
            calls: Vec::new(),
        });
        self.functions.push(FunctionEffect {
            name: name.to_owned(),
            changes: changes_outside,
            is_suspect: changes_outside || !changes.written.is_empty() || !calls.calls.is_empty(),
            references: code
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
            self.add(
                &id.name,
                Code {
                    params: &function.params,
                    body: Body::Statements(body),
                },
            );
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        let (BindingPattern::BindingIdentifier(id), Some(init)) =
            (&declarator.id, &declarator.init)
        else {
            return;
        };
        let (params, body) = match init.get_inner_expression() {
            Expression::FunctionExpression(function) => {
                let Some(body) = &function.body else {
                    return;
                };
                (&function.params, Body::Statements(body))
            }
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => (&arrow.params, Body::Statements(body)),
                body => {
                    let Some(value) = body.as_expression() else {
                        return;
                    };
                    (&arrow.params, Body::Value(value))
                }
            },
            _ => return,
        };
        self.add(&id.name, Code { params, body });
    }
}

/// The local names that a declaration gives the result of a literal, a call or
/// `new`, so a write to the local does not change a name from outside.
#[derive(Default)]
struct NewObjects(FxHashSet<String>);

impl<'a> Visit<'a> for NewObjects {
    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) =
            (&declarator.id, &declarator.init)
            && matches!(
                init.get_inner_expression(),
                Expression::ObjectExpression(_)
                    | Expression::ArrayExpression(_)
                    | Expression::CallExpression(_)
                    | Expression::NewExpression(_)
            )
        {
            self.0.insert(id.name.to_string());
        }
        walk::walk_variable_declarator(self, declarator);
    }
}
