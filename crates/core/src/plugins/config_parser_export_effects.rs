//! Which functions of a config program can change an object that they do not
//! make, and which calls can change an object of their arguments.

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::const_inline::{mutated_receiver, mutated_target};
use super::super::visitors::is_object_assign_call;
use super::facts::{BoundNames, ChangedNames, Declarations, ReferencedNames};
use super::is_function;

/// Globals with functions that keep their arguments. The methods of `Object`
/// that change an object are changes of the program, not calls of this kind.
const READING_GLOBALS: &[&str] = &[
    "Boolean", "JSON", "Math", "Number", "Object", "String", "console", "parseInt", "process",
    "require",
];

/// Methods of an array or a string that call no function.
const METHODS_WITHOUT_CALLBACK: &[&str] = &[
    "concat", "flat", "includes", "indexOf", "join", "slice", "split", "toString", "trim",
];

/// The top-level functions with an effect on an object from outside.
#[derive(Default)]
pub(super) struct Effects {
    /// The functions that change a parameter or a top-level variable.
    pub(super) mutators: FxHashSet<String>,
    /// The functions with a write or a call that can change an object from
    /// outside. Each other function only reads its arguments.
    suspects: FxHashSet<String>,
    /// The names in each call that can change an object, anywhere in the program.
    pub(super) passed_names: FxHashSet<String>,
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
        let mut effects = Self {
            mutators,
            suspects,
            passed_names: FxHashSet::default(),
        };
        let mut calls = UnknownCalls::new(|call: &CallExpression<'_>| {
            effects.is_reading(program, declarations, call, |_| false)
        });
        calls.visit_program(program);
        effects.passed_names = calls.names;
        effects
    }

    /// Whether `call` cannot change an object of its arguments. `is_local` tells
    /// whether a name has another value in the current function.
    fn is_reading(
        &self,
        program: &Program<'_>,
        declarations: &Declarations,
        call: &CallExpression<'_>,
        is_local: impl Fn(&str) -> bool,
    ) -> bool {
        match call.callee.get_inner_expression() {
            Expression::Identifier(id)
                if !is_local(&id.name) && declarations.is_function(program, &id.name) =>
            {
                !self.suspects.contains(id.name.as_str())
            }
            _ => is_reading_call(declarations, call, is_local),
        }
    }

    /// Whether a call in `value` can change an object that one of `names` holds.
    pub(super) fn passes_name(
        &self,
        program: &Program<'_>,
        declarations: &Declarations,
        value: &Expression<'_>,
        names: &FxHashSet<String>,
    ) -> bool {
        let mut calls = UnknownCalls::new(|call: &CallExpression<'_>| {
            self.is_reading(program, declarations, call, |name| names.contains(name))
        });
        calls.visit_expression(value);
        !calls.names.is_disjoint(names)
    }

    /// How `function` uses names in the calls that can change an object. `names`
    /// are the names that it binds.
    pub(super) fn own_uses(
        &self,
        program: &Program<'_>,
        declarations: &Declarations,
        function: &Expression<'_>,
        names: &FxHashSet<String>,
    ) -> NameUses {
        let mut calls = UnknownCalls::new(|call: &CallExpression<'_>| {
            self.is_reading(program, declarations, call, |name| names.contains(name))
        });
        calls.visit_expression(function);
        calls.uses
    }
}

/// Whether `call` cannot change an object of its arguments. A name proves this
/// only for a global or an import that the file does not change, and a callback
/// can change each object that it gets. `is_local` tells whether a name has
/// another value in the current function.
fn is_reading_call(
    declarations: &Declarations,
    call: &CallExpression<'_>,
    is_local: impl Fn(&str) -> bool,
) -> bool {
    if call
        .arguments
        .iter()
        .any(|argument| argument.as_expression().is_none_or(is_function))
    {
        return false;
    }
    // A change of a value without a name, as in `Object.assign(o ?? {}, a)`.
    if mutated_receiver(call).is_none() && mutated_target(call).is_some_and(|value| !is_new(value))
    {
        return false;
    }
    let reads = |name: &str| {
        !is_local(name)
            && (declarations.reading_names.contains(name)
                || (READING_GLOBALS.contains(&name) && !declarations.is_declared(name)))
    };
    match call.callee.get_inner_expression() {
        Expression::Identifier(id) => reads(&id.name),
        Expression::StaticMemberExpression(member) => match member.object.get_inner_expression() {
            Expression::Identifier(id) => reads(&id.name),
            Expression::ArrayExpression(_)
            | Expression::StringLiteral(_)
            | Expression::TemplateLiteral(_) => {
                let has_boolean_callback = matches!(call.arguments.as_slice(),
                    [Argument::Identifier(callback)] if callback.name == "Boolean");
                has_boolean_callback
                    || METHODS_WITHOUT_CALLBACK.contains(&member.property.name.as_str())
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether `value` makes an object, so a change of it changes no other object.
fn is_new(value: &Expression<'_>) -> bool {
    let value = value.get_inner_expression();
    matches!(
        value,
        Expression::ObjectExpression(_) | Expression::ArrayExpression(_)
    ) || matches!(value, Expression::CallExpression(call)
        if is_object_assign_call(value)
            && call.arguments.first().and_then(Argument::as_expression).is_some_and(is_new))
}

/// Collects the names in each call, `new` expression and tagged template that
/// can change an object of its arguments.
struct UnknownCalls<F> {
    is_reading: F,
    /// The number of unknown calls around the current expression.
    depth: usize,
    /// Whether the code has such a call.
    has_call: bool,
    names: FxHashSet<String>,
    uses: NameUses,
}

impl<F> UnknownCalls<F> {
    fn new(is_reading: F) -> Self {
        Self {
            is_reading,
            depth: 0,
            has_call: false,
            names: FxHashSet::default(),
            uses: NameUses::default(),
        }
    }
}

impl<'a, F: Fn(&CallExpression<'a>) -> bool> Visit<'a> for UnknownCalls<F> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let unknown = usize::from(!(self.is_reading)(call));
        if unknown > self.depth {
            self.uses.visit_call_expression(call);
        }
        self.has_call |= unknown > 0;
        self.depth += unknown;
        walk::walk_call_expression(self, call);
        self.depth -= unknown;
    }

    fn visit_new_expression(&mut self, new: &NewExpression<'a>) {
        self.has_call = true;
        if self.depth == 0 {
            self.uses.visit_new_expression(new);
        }
        self.depth += 1;
        walk::walk_new_expression(self, new);
        self.depth -= 1;
    }

    fn visit_tagged_template_expression(&mut self, template: &TaggedTemplateExpression<'a>) {
        self.has_call = true;
        if self.depth == 0 {
            self.uses.visit_tagged_template_expression(template);
        }
        self.depth += 1;
        walk::walk_tagged_template_expression(self, template);
        self.depth -= 1;
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.depth > 0 {
            self.names.insert(id.name.to_string());
        }
    }
}

/// How a value uses its names: the names that it uses as a whole value, the
/// names that it only spreads, and the keys that it reads.
#[derive(Default)]
pub(super) struct NameUses {
    pub(super) whole: FxHashSet<String>,
    pub(super) spread: FxHashSet<String>,
    pub(super) keys: FxHashSet<(String, String)>,
}

impl NameUses {
    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        let keys = self.keys.iter().map(|(name, _)| name);
        self.whole.iter().chain(&self.spread).chain(keys)
    }

    /// A method gets its object as `this`.
    fn add_receiver(&mut self, callee: &Expression<'_>) {
        let object = match callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => &member.object,
                _ => return,
            },
            _ => return,
        };
        if let Expression::Identifier(id) = object.get_inner_expression() {
            self.whole.insert(id.name.to_string());
        }
    }
}

impl<'a> Visit<'a> for NameUses {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.add_receiver(&call.callee);
        walk::walk_call_expression(self, call);
    }

    fn visit_tagged_template_expression(&mut self, template: &TaggedTemplateExpression<'a>) {
        self.add_receiver(&template.tag);
        walk::walk_tagged_template_expression(self, template);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = member.object.get_inner_expression() {
            let key = member.property.name.to_string();
            self.keys.insert((id.name.to_string(), key));
        } else {
            walk::walk_static_member_expression(self, member);
        }
    }

    fn visit_spread_element(&mut self, spread: &SpreadElement<'a>) {
        if let Expression::Identifier(id) = spread.argument.get_inner_expression() {
            self.spread.insert(id.name.to_string());
        } else {
            walk::walk_spread_element(self, spread);
        }
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.whole.insert(id.name.to_string());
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
        let calls = code.read(UnknownCalls::new(|call: &CallExpression<'_>| {
            match call.callee.get_inner_expression() {
                Expression::Identifier(id) if locals.contains(id.name.as_str()) => false,
                Expression::Identifier(id)
                    if self.declarations.is_function(self.program, &id.name) =>
                {
                    true
                }
                _ => is_reading_call(self.declarations, call, |name| locals.contains(name)),
            }
        }));
        self.functions.push(FunctionEffect {
            name: name.to_owned(),
            changes: changes_outside,
            is_suspect: changes_outside || !changes.written.is_empty() || calls.has_call,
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
