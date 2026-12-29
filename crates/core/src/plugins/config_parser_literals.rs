//! The literal values that a config file keeps under a name: a constant, a
//! local of a function, and the value that a function of the file returns.
//!
//! A config can build a list in more than one step:
//! `const plugins = ["a"]; if (isProd) plugins.push("b")`, or
//! `function makePresets() { return ["c"] }`. The config walkers read literal
//! values only, so this module gives one literal for each name. It never runs
//! the code of the config.
//!
//! A list holds the entries of each run of the config: the entries that a
//! conditional `push` adds, and the entries of each `return` of a function.

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast::builder::AstBuilder;
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::local_inline::keep_stable;
use super::super::top_level_variable_declarations;
use super::value_changes::names_changed_elsewhere;
use super::{NameCount, binding_counts};
use crate::plugins::config_parser_array_pushes::{added_entries_by_binding, always_reaches_an_end};

/// The maximum number of names that one lookup follows, as in
/// `const a = makeA(); function makeA() { return b; }`.
const MAX_NAME_HOPS: u8 = 4;

/// The maximum nesting of the statements that [`Returns::collect`] reads. A
/// block and the `if` that holds it are two levels.
const MAX_RETURN_NESTING: u8 = 32;

/// The value that a call of a function gives.
enum Returned<'a> {
    /// The function has one `return`: a literal, a name, or a call to another
    /// function.
    One(Expression<'a>),
    /// Each `return` gives an array: one array with a spread for each of them.
    /// A config can use it as a list, or as one element of a list.
    Lists(Expression<'a>),
    /// Each `return` gives another value, such as a package name, in the same
    /// form. The function gives no list, so only an element of a list has the
    /// values.
    Elements(Expression<'a>),
}

/// The literal value of each stable name of one program.
#[derive(Default)]
pub struct Literals<'a> {
    /// By the name of a constant or a local. A value is a literal, or a call
    /// to a function in `returned`.
    values: FxHashMap<String, Expression<'a>>,
    /// By the name of a top-level function, the value that a call gives.
    returned: FxHashMap<String, Returned<'a>>,
    /// Stable bindings whose value comes from `push`/`unshift`,
    /// `.filter(Boolean)`, or a function call. Their entries can be partial or
    /// combine branches from different runs of the config.
    partial: FxHashSet<String>,
    /// Top-level functions that can fall off the end or have an empty `return;`.
    can_be_undefined: FxHashSet<String>,
}

impl<'a> Literals<'a> {
    /// The values of the top-level constants, the top-level functions, and the
    /// locals of these functions.
    ///
    /// A `const` or `let` qualifies when it is the only binding of its name in
    /// the program, no expression writes to it, and its value is an object,
    /// array or string literal. An array that only `push` and `unshift`
    /// statements change qualifies too, with the added entries.
    pub fn of_program(allocator: &'a Allocator, program: &Program<'a>) -> Self {
        let functions = top_level_functions(program);
        let names: FxHashSet<&str> = functions.iter().map(|function| function.name).collect();
        let mut candidates = Candidate::of_statements(allocator, &program.body, &names);
        for function in &functions {
            candidates.extend(Candidate::of_statements(
                allocator,
                function.statements,
                &names,
            ));
        }
        if candidates.is_empty() && functions.is_empty() {
            return Self::default();
        }
        let counts = binding_counts(
            program,
            candidates
                .iter()
                .map(|candidate| candidate.name.as_str())
                .chain(names),
            false,
        );
        let stable_functions: FxHashSet<&str> = functions
            .iter()
            .map(|function| function.name)
            .filter(|name| counts.get(name).is_some_and(|count| count.is_stable(true)))
            .collect();
        let stable = stable_names(program, &candidates, &counts);
        let partial = partial_names(&candidates, &stable);
        let can_be_undefined = functions
            .iter()
            .filter(|function| {
                function.can_be_undefined && stable_functions.contains(function.name)
            })
            .map(|function| function.name.to_string())
            .collect();
        let mut literals = Self {
            values: stable_values(candidates, &stable),
            partial,
            can_be_undefined,
            ..Self::default()
        };
        let mut open: Vec<_> = functions
            .iter()
            .filter(|function| stable_functions.contains(function.name))
            .collect();
        // A function can return a call to a function that comes later in the
        // file, so one round can give the value that the next round needs.
        for _ in 0..MAX_NAME_HOPS {
            let before = open.len();
            open.retain(|function| {
                let Some(value) = literals.returned_value(allocator, function) else {
                    return true;
                };
                literals.returned.insert(function.name.to_string(), value);
                false
            });
            if open.len() == before {
                break;
            }
        }
        literals
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.returned.is_empty()
    }

    /// The names of the functions whose returned value is known.
    pub fn function_names(&self) -> FxHashSet<&str> {
        self.returned.keys().map(String::as_str).collect()
    }

    /// Whether `name` already has a resolved literal value.
    pub fn contains_value(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// Add already-resolved literal values, marking `partial` names as partial.
    pub fn add_resolved(
        &mut self,
        values: FxHashMap<String, Expression<'a>>,
        partial: FxHashSet<String>,
    ) {
        self.partial.extend(partial);
        self.values.extend(values);
    }

    /// Add the stable `candidates`. A name that already has a value gets the
    /// value of the candidate.
    pub fn add_stable(&mut self, program: &Program<'a>, candidates: Vec<Candidate<'a>>) {
        let counts = binding_counts(
            program,
            candidates.iter().map(|candidate| candidate.name.as_str()),
            false,
        );
        let stable = stable_names(program, &candidates, &counts);
        self.partial.extend(partial_names(&candidates, &stable));
        self.values.extend(stable_values(candidates, &stable));
    }

    /// Whether `expr` resolves through a known local call, `.filter(Boolean)`,
    /// or a `push`/`unshift` mutation, so its entries can be incomplete or
    /// combine conditional branches.
    pub fn is_partial(&self, expr: &Expression<'a>) -> bool {
        self.is_partial_within(expr, MAX_NAME_HOPS)
    }

    /// The value of the constant or local `name`.
    pub fn value_of(&self, name: &str) -> Option<&Expression<'a>> {
        self.values.get(name)
    }

    /// Whether `name` holds a list that `push` or `unshift` extends, or that
    /// `.filter(Boolean)` reduces. The declaration does not show such a list.
    pub fn is_combined_list(&self, name: &str) -> bool {
        self.partial.contains(name) && self.values.get(name).is_some_and(is_array)
    }

    fn is_partial_within(&self, expr: &Expression<'a>, hops: u8) -> bool {
        let Some(next_hops) = hops.checked_sub(1) else {
            return false;
        };
        match expr.get_inner_expression() {
            Expression::CallExpression(call) => {
                boolean_filter_receiver(call).is_some()
                    || called_name(call).is_some_and(|name| self.returned.contains_key(name))
            }
            Expression::Identifier(id) => {
                self.partial.contains(id.name.as_str())
                    || self
                        .values
                        .get(id.name.as_str())
                        .is_some_and(|value| self.is_partial_within(value, next_hops))
            }
            Expression::ArrayExpression(array) => {
                array.elements.iter().any(|element| match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        self.is_partial_within(&spread.argument, next_hops)
                    }
                    _ => element
                        .as_expression()
                        .is_some_and(|item| self.is_partial_within(item, next_hops)),
                })
            }
            Expression::ConditionalExpression(conditional) => {
                self.is_partial_within(&conditional.consequent, next_hops)
                    || self.is_partial_within(&conditional.alternate, next_hops)
            }
            Expression::LogicalExpression(logical) => {
                self.is_partial_within(&logical.left, next_hops)
                    || self.is_partial_within(&logical.right, next_hops)
            }
            _ => false,
        }
    }

    /// The literal that `expr` names: a constant or a local, or a call to a
    /// function of the file.
    pub fn resolve(&self, expr: &Expression<'a>) -> Option<&Expression<'a>> {
        self.resolve_within(expr, MAX_NAME_HOPS)
    }

    fn resolve_within(&self, expr: &Expression<'a>, hops: u8) -> Option<&Expression<'a>> {
        let hops = hops.checked_sub(1)?;
        let value = match expr {
            Expression::Identifier(id) => self.values.get(id.name.as_str())?,
            Expression::CallExpression(call) => match self.returned.get(called_name(call)?)? {
                Returned::One(value) | Returned::Lists(value) => value,
                Returned::Elements(_) => return None,
            },
            _ => return None,
        };
        match value {
            Expression::Identifier(_) | Expression::CallExpression(_) => {
                self.resolve_within(value, hops)
            }
            _ => Some(value),
        }
    }

    /// The array literal that `expr` names.
    pub fn resolve_array(&self, expr: &Expression<'a>) -> Option<&Expression<'a>> {
        self.resolve(expr).filter(|value| is_array(value))
    }

    /// Whether `expr` can evaluate to `undefined`, through a local function
    /// that can fall off the end or has an empty `return;`.
    pub fn can_be_undefined(&self, expr: &Expression<'a>) -> bool {
        let mut value = expr.get_inner_expression();
        for _ in 0..MAX_NAME_HOPS {
            value = match value.get_inner_expression() {
                Expression::Identifier(id) => {
                    let Some(next) = self.values.get(id.name.as_str()) else {
                        return false;
                    };
                    next
                }
                Expression::CallExpression(call) => {
                    let Some(name) = called_name(call) else {
                        return false;
                    };
                    if self.can_be_undefined.contains(name) {
                        return true;
                    }
                    match self.returned.get(name) {
                        Some(Returned::One(next)) => next,
                        _ => return false,
                    }
                }
                _ => return false,
            };
        }
        false
    }

    /// The value of a call to a function with more than one `return`, when
    /// `expr` is or names such a call: an array with one spread for each
    /// `return`. In a list element, each `return` is an element of its own,
    /// because the function can return a `[name, options]` pair.
    pub fn alternatives(&self, expr: &Expression<'a>) -> Option<&Expression<'a>> {
        let mut value = expr.get_inner_expression();
        for _ in 0..MAX_NAME_HOPS {
            value = match value {
                Expression::Identifier(id) => self.values.get(id.name.as_str())?,
                Expression::CallExpression(call) => match self.returned.get(called_name(call)?)? {
                    Returned::Lists(values) | Returned::Elements(values) => {
                        return Some(values);
                    }
                    Returned::One(next) => next,
                },
                _ => return None,
            };
        }
        None
    }

    /// The value that a call to `function` gives. A function with more than
    /// one `return` gives a value only for arrays and strings, with the value
    /// of each `return`, because a config can reach each of them.
    fn returned_value(
        &self,
        allocator: &'a Allocator,
        function: &TopLevelFunction<'_, 'a>,
    ) -> Option<Returned<'a>> {
        if let [value] = function.returned.as_slice() {
            let value = value.get_inner_expression();
            return literal_value(value)
                .or_else(|| {
                    matches!(
                        value,
                        Expression::Identifier(_) | Expression::CallExpression(_)
                    )
                    .then_some(value)
                })
                .map(|value| Returned::One(value.clone_in(allocator)));
        }
        let literal = |value: &'_ Expression<'a>| {
            literal_value(value)
                .or_else(|| self.resolve(value.get_inner_expression()))
                .map(is_array)
        };
        let lists = function
            .returned
            .iter()
            .any(|value| literal(value) == Some(true));
        let elements = function
            .returned
            .iter()
            .any(|value| literal(value).is_some() || self.alternatives(value).is_some());
        if !lists && !elements {
            return None;
        }
        let first = function.returned.first()?;
        // Each `return` is a spread, so the inline pass follows a name or a
        // call here in the same way as in the source.
        let builder = AstBuilder::new_fresh(allocator);
        let entries = function.returned.iter().map(|value| {
            ArrayExpressionElement::new_spread_element(
                value.span(),
                value.clone_in(allocator),
                &builder,
            )
        });
        let values = Expression::new_array_expression(
            first.span(),
            oxc_allocator::Vec::from_iter_in(entries, &allocator),
            &builder,
        );
        Some(if lists {
            Returned::Lists(values)
        } else {
            Returned::Elements(values)
        })
    }
}

/// A `const` or `let` with a literal value.
pub struct Candidate<'a> {
    name: String,
    value: Expression<'a>,
    /// The number of `push` and `unshift` calls whose entries `value` holds.
    /// These calls do not make the name unstable.
    added_calls: usize,
    /// Whether `value` comes from `push`/`unshift`, `.filter(Boolean)`, or a
    /// local function call.
    partial: bool,
}

impl<'a> Candidate<'a> {
    /// The candidates that `statements` declare at their own level. A value
    /// can also be a call to one of `functions`.
    pub fn of_statements(
        allocator: &'a Allocator,
        statements: &[Statement<'a>],
        functions: &FxHashSet<&str>,
    ) -> Vec<Self> {
        let mut added = added_entries_by_binding(statements);
        let mut candidates = Vec::new();
        let declarations = statements.iter().filter_map(|statement| match statement {
            Statement::VariableDeclaration(declaration) => Some(&**declaration),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(declaration) => Some(&**declaration),
                _ => None,
            },
            _ => None,
        });
        for declaration in declarations {
            if !matches!(
                declaration.kind,
                VariableDeclarationKind::Const | VariableDeclarationKind::Let
            ) {
                continue;
            }
            for declarator in &declaration.declarations {
                let (BindingPattern::BindingIdentifier(id), Some(init)) =
                    (&declarator.id, &declarator.init)
                else {
                    continue;
                };
                let (value, from_partial) = if let Some(value) = literal_value(init) {
                    (value, has_boolean_filter(init))
                } else if let Some(value) = local_call(init, functions) {
                    (value, true)
                } else {
                    continue;
                };
                let mut value = value.clone_in(allocator);
                // The first declaration takes the entries. A second one makes
                // the name unstable, so it needs none.
                let added_calls = if let Expression::ArrayExpression(array) =
                    value.get_inner_expression_mut()
                    && let Some(added) = added.remove(id.name.as_str())
                {
                    let copy = |entry: &&Argument<'a>| array_element(allocator, entry);
                    let own = std::mem::replace(
                        &mut array.elements,
                        oxc_allocator::Vec::new_in(&allocator),
                    );
                    array.elements.extend(added.first.iter().map(copy));
                    array.elements.extend(own);
                    array.elements.extend(added.last.iter().map(copy));
                    added.calls
                } else {
                    0
                };
                candidates.push(Self {
                    name: id.name.to_string(),
                    value,
                    added_calls,
                    partial: from_partial || added_calls > 0,
                });
            }
        }
        candidates
    }

    fn is_stable(&self, counts: &FxHashMap<&str, NameCount>) -> bool {
        counts.get(self.name.as_str()).is_some_and(|count| {
            if self.added_calls == 0 {
                count.is_stable(false)
            } else {
                count.is_changed_only_by(self.added_calls)
            }
        })
    }
}

pub(super) fn array_element<'a>(
    allocator: &'a Allocator,
    argument: &Argument<'a>,
) -> ArrayExpressionElement<'a> {
    match argument {
        Argument::SpreadElement(spread) => {
            ArrayExpressionElement::SpreadElement(spread.clone_in(allocator))
        }
        argument => ArrayExpressionElement::from(argument.to_expression().clone_in(allocator)),
    }
}

/// The names of the candidates that `counts` shows as stable. A list whose
/// entries a `push` statement adds is stable only when nothing else changes it,
/// because a reader takes the entries for the complete list.
fn stable_names(
    program: &Program<'_>,
    candidates: &[Candidate<'_>],
    counts: &FxHashMap<&str, NameCount>,
) -> FxHashSet<String> {
    let lists: FxHashSet<&str> = candidates
        .iter()
        .filter(|candidate| candidate.added_calls > 0)
        .map(|candidate| candidate.name.as_str())
        .collect();
    let changed = if lists.is_empty() {
        FxHashSet::default()
    } else {
        names_changed_elsewhere(program, &lists)
    };
    candidates
        .iter()
        .filter(|candidate| candidate.is_stable(counts) && !changed.contains(&candidate.name))
        .map(|candidate| candidate.name.clone())
        .collect()
}

fn partial_names(candidates: &[Candidate<'_>], stable: &FxHashSet<String>) -> FxHashSet<String> {
    candidates
        .iter()
        .filter(|candidate| candidate.partial && stable.contains(&candidate.name))
        .map(|candidate| candidate.name.clone())
        .collect()
}

fn stable_values<'a>(
    candidates: Vec<Candidate<'a>>,
    stable: &FxHashSet<String>,
) -> FxHashMap<String, Expression<'a>> {
    let candidates = candidates
        .into_iter()
        .map(|candidate| (candidate.name, candidate.value))
        .collect();
    keep_stable(candidates, stable)
}

fn has_boolean_filter(init: &Expression<'_>) -> bool {
    match init {
        Expression::ParenthesizedExpression(paren) => has_boolean_filter(&paren.expression),
        Expression::TSAsExpression(ts_as) => has_boolean_filter(&ts_as.expression),
        Expression::TSSatisfiesExpression(ts_sat) => has_boolean_filter(&ts_sat.expression),
        Expression::CallExpression(call) => boolean_filter_receiver(call).is_some(),
        _ => false,
    }
}

/// The literal value of an initializer or a returned value, through
/// parentheses, type assertions and `.filter(Boolean)`.
///
/// The value can hold functions and writes. A copy of one adds a binding or a
/// write only for a name that the source already binds or writes inside it, so
/// a later stable-binding check of the same program gives the same answer.
pub(super) fn literal_value<'e, 'a>(init: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    match init {
        Expression::ParenthesizedExpression(paren) => literal_value(&paren.expression),
        Expression::TSAsExpression(ts_as) => literal_value(&ts_as.expression),
        Expression::TSSatisfiesExpression(ts_sat) => literal_value(&ts_sat.expression),
        Expression::StringLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_) => Some(init),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => Some(init),
        Expression::CallExpression(call) => {
            literal_value(boolean_filter_receiver(call)?).filter(|value| is_array(value))
        }
        _ => None,
    }
}

/// The receiver of `receiver.filter(Boolean)`, which removes the entries of
/// conditions that are off.
fn boolean_filter_receiver<'e, 'a>(call: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let is_boolean_filter = member.property.name == "filter"
        && matches!(
            call.arguments.as_slice(),
            [Argument::Identifier(predicate)] if predicate.name == "Boolean"
        );
    is_boolean_filter.then_some(&member.object)
}

/// Replace `[...].filter(Boolean)` with the array.
pub fn unwrap_boolean_filter<'a>(allocator: &'a Allocator, expr: &mut Expression<'a>) {
    let Expression::CallExpression(call) = expr else {
        return;
    };
    if !boolean_filter_receiver(call).is_some_and(is_array) {
        return;
    }
    if let Expression::StaticMemberExpression(member) = &mut call.callee {
        *expr = member.object.take_in(&allocator);
    }
}

fn is_array(expr: &Expression<'_>) -> bool {
    matches!(expr.get_inner_expression(), Expression::ArrayExpression(_))
}

/// The name that a plain call such as `makePresets()` calls.
fn called_name<'e>(call: &'e CallExpression<'_>) -> Option<&'e str> {
    match &call.callee {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// `init` when it is a call to one of `functions`.
fn local_call<'e, 'a>(
    init: &'e Expression<'a>,
    functions: &FxHashSet<&str>,
) -> Option<&'e Expression<'a>> {
    let init = init.get_inner_expression();
    match init {
        Expression::CallExpression(call) if functions.contains(called_name(call)?) => Some(init),
        _ => None,
    }
}

/// A plain function that a config declares at its top level.
struct TopLevelFunction<'e, 'a> {
    name: &'e str,
    statements: &'e [Statement<'a>],
    /// The value of each `return`, or the expression body of an arrow.
    returned: Vec<&'e Expression<'a>>,
    can_be_undefined: bool,
}

impl<'e, 'a> TopLevelFunction<'e, 'a> {
    fn of_body(name: &'e str, body: &'e FunctionBody<'a>) -> Self {
        let mut returns = Returns::default();
        let always_ends = returns.collect(&body.statements, MAX_RETURN_NESTING);
        // Without each `return`, a reader would take a part of the entries for
        // the complete list.
        if returns.incomplete {
            returns.values.clear();
        }
        Self {
            name,
            statements: &body.statements,
            returned: returns.values,
            can_be_undefined: !always_ends || returns.has_empty_return,
        }
    }

    fn of_function(name: &'e str, function: &'e Function<'a>) -> Option<Self> {
        if function.r#async || function.generator {
            return None;
        }
        Some(Self::of_body(name, function.body.as_ref()?))
    }

    fn of_value(name: &'e str, value: &'e Expression<'a>) -> Option<Self> {
        match value.get_inner_expression() {
            Expression::FunctionExpression(function) => Self::of_function(name, function),
            Expression::ArrowFunctionExpression(arrow) if !arrow.r#async => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => Some(Self::of_body(name, body)),
                body => Some(Self {
                    name,
                    statements: &[],
                    returned: vec![body.as_expression()?],
                    can_be_undefined: false,
                }),
            },
            _ => None,
        }
    }
}

fn top_level_functions<'e, 'a>(program: &'e Program<'a>) -> Vec<TopLevelFunction<'e, 'a>> {
    let mut functions: Vec<_> = program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::FunctionDeclaration(function) => Some(&**function),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::FunctionDeclaration(function) => Some(&**function),
                _ => None,
            },
            _ => None,
        })
        .filter_map(|function| {
            TopLevelFunction::of_function(function.id.as_ref()?.name.as_str(), function)
        })
        .collect();
    functions.extend(
        top_level_variable_declarations(program)
            .flat_map(|declaration| &declaration.declarations)
            .filter_map(|declarator| {
                let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                    return None;
                };
                TopLevelFunction::of_value(id.name.as_str(), declarator.init.as_ref()?)
            }),
    );
    functions
}

/// The argument of each `return` of one function.
#[derive(Default)]
struct Returns<'e, 'a> {
    values: Vec<&'e Expression<'a>>,
    /// Whether the statements are nested too deep to read each `return`.
    incomplete: bool,
    has_empty_return: bool,
}

impl<'e, 'a> Returns<'e, 'a> {
    /// Collect the returned values in `statements`, through control flow but
    /// not in nested functions. Returns whether `statements` always end the
    /// function, because a statement after that point never runs.
    fn collect(&mut self, statements: &'e [Statement<'a>], nesting: u8) -> bool {
        let Some(nesting) = nesting.checked_sub(1) else {
            self.incomplete = true;
            return false;
        };
        statements
            .iter()
            .any(|statement| self.collect_one(statement, nesting))
    }

    fn collect_one(&mut self, statement: &'e Statement<'a>, nesting: u8) -> bool {
        let one = std::slice::from_ref;
        match statement {
            Statement::ReturnStatement(ret) => {
                if ret.argument.is_none() {
                    self.has_empty_return = true;
                }
                self.values.extend(&ret.argument);
                true
            }
            Statement::ThrowStatement(_) => true,
            Statement::BlockStatement(block) => self.collect(&block.body, nesting),
            Statement::IfStatement(branch) => {
                let consequent = self.collect(one(&branch.consequent), nesting);
                let alternate = branch
                    .alternate
                    .as_ref()
                    .is_some_and(|alternate| self.collect(one(alternate), nesting));
                consequent && alternate
            }
            Statement::TryStatement(attempt) => {
                let start = self.values.len();
                let block = self.collect(&attempt.block.body, nesting);
                let handler = attempt
                    .handler
                    .as_ref()
                    .is_none_or(|handler| self.collect(&handler.body.body, nesting));
                let end = self.values.len();
                let finalizer = attempt
                    .finalizer
                    .as_ref()
                    .is_some_and(|finalizer| self.collect(&finalizer.body, nesting));
                if finalizer {
                    // A `return` in `finally` replaces the earlier one.
                    self.values.drain(start..end);
                }
                (block && handler) || finalizer
            }
            Statement::SwitchStatement(switch) => {
                let mut last = false;
                for case in &switch.cases {
                    last = self.collect(&case.consequent, nesting);
                }
                last && always_reaches_an_end(switch)
            }
            Statement::LabeledStatement(labeled) => {
                self.collect(one(&labeled.body), nesting);
                false
            }
            Statement::ForStatement(each) => self.collect_loop(&each.body, nesting),
            Statement::ForInStatement(each) => self.collect_loop(&each.body, nesting),
            Statement::ForOfStatement(each) => self.collect_loop(&each.body, nesting),
            Statement::WhileStatement(each) => self.collect_loop(&each.body, nesting),
            Statement::DoWhileStatement(each) => self.collect_loop(&each.body, nesting),
            _ => false,
        }
    }

    /// A loop body can run zero times, so it never ends the function.
    fn collect_loop(&mut self, body: &'e Statement<'a>, nesting: u8) -> bool {
        self.collect(std::slice::from_ref(body), nesting);
        false
    }
}
