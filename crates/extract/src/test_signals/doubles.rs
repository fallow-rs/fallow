//! The function doubles of a test file and the names that code receives.
//! The `mock-call-mirror` category of the low-signal-test classifier uses
//! these facts: a call assertion on a function double that the code under
//! test receives checks an output of that code, not a mirror of the calls of
//! the test.

use oxc_ast::ast::{
    Argument, ArrowFunctionBody, ArrowFunctionExpression, AssignmentExpression, AssignmentTarget,
    BinaryExpression, BindingPattern, CallExpression, ComputedMemberExpression,
    ConditionalExpression, Expression, Function, IdentifierReference, IfStatement,
    LogicalExpression, LogicalOperator, NewExpression, Program, Statement, StaticMemberExpression,
    TSType, TaggedTemplateExpression, TemplateLiteral, UnaryExpression, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    CallbackBody, TestOrSuiteKind, classify_call_kind, collect_member_chain, is_expect_root_callee,
};

/// A function double that the test file makes itself: `vi.fn()`,
/// `jest.fn()`, `sinon.fake()`, `sinon.spy()` / `sinon.stub()` with no
/// argument, or a call of a same-file factory in `factories`. Configuration
/// calls can follow, as in `vi.fn().mockReturnValue(1)`. A spy on an
/// existing object (`vi.spyOn`) is not a function double of the test.
pub(super) fn is_function_double(expr: &Expression<'_>, factories: &FxHashSet<String>) -> bool {
    let mut current = expr.get_inner_expression();
    while let Expression::CallExpression(call) = current {
        if let Expression::Identifier(callee) = call.callee.get_inner_expression() {
            return factories.contains(callee.name.as_str());
        }
        if let Some(chain) = collect_member_chain(&call.callee) {
            match chain.as_slice() {
                ["vi" | "jest", "fn"] | ["sinon", "fake"] => return true,
                ["sinon", "spy" | "stub"] => return call.arguments.is_empty(),
                _ => {}
            }
        }
        let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
            return false;
        };
        current = member.object.get_inner_expression();
    }
    false
}

/// The names of the same-file functions that return a function double:
/// `function makeDouble() { return vi.fn() }`,
/// `const makeDouble = () => vi.fn()`, or a function that returns a local
/// binding to a double. A name that the file also binds to a function that
/// returns no double is not a factory, because a syntactic check cannot tell
/// which of the two bindings a call reaches.
pub(super) fn double_factory_names(program: &Program<'_>) -> FxHashSet<String> {
    let mut finder = DoubleFactoryFinder::default();
    finder.visit_program(program);
    finder
        .factories
        .retain(|name| !finder.other_functions.contains(name));
    finder.factories
}

#[derive(Default)]
struct DoubleFactoryFinder {
    factories: FxHashSet<String>,
    other_functions: FxHashSet<String>,
}

impl DoubleFactoryFinder {
    fn record(&mut self, name: &str, body: CallbackBody<'_, '_>) {
        if returns_double(body) {
            self.factories.insert(name.to_string());
        } else {
            self.other_functions.insert(name.to_string());
        }
    }
}

fn is_factory_double_expr(
    expr: &Expression<'_>,
    local_doubles: &FxHashSet<&str>,
    no_factories: &FxHashSet<String>,
) -> bool {
    match expr.get_inner_expression() {
        Expression::Identifier(id) => local_doubles.contains(id.name.as_str()),
        Expression::ConditionalExpression(cond) => {
            is_factory_double_expr(&cond.consequent, local_doubles, no_factories)
                && is_factory_double_expr(&cond.alternate, local_doubles, no_factories)
        }
        Expression::LogicalExpression(logic)
            if matches!(
                logic.operator,
                LogicalOperator::Coalesce | LogicalOperator::Or
            ) =>
        {
            is_factory_double_expr(&logic.right, local_doubles, no_factories)
        }
        inner => is_function_double(inner, no_factories),
    }
}

fn returns_double(body: CallbackBody<'_, '_>) -> bool {
    let no_factories = FxHashSet::default();
    let empty_locals = FxHashSet::default();
    let statements = match body {
        CallbackBody::Arrow(arrow) => match arrow.as_function_body() {
            Some(block) => &block.statements,
            None => {
                return arrow.as_expression().is_some_and(|expr| {
                    is_factory_double_expr(expr, &empty_locals, &no_factories)
                });
            }
        },
        CallbackBody::Function(function) => &function.statements,
    };
    let mut local_doubles: FxHashSet<&str> = FxHashSet::default();
    for statement in statements {
        match statement {
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id
                        && declarator.init.as_ref().is_some_and(|init| {
                            is_factory_double_expr(init, &local_doubles, &no_factories)
                        })
                    {
                        local_doubles.insert(id.name.as_str());
                    }
                }
            }
            Statement::ReturnStatement(ret) => {
                let Some(argument) = &ret.argument else {
                    continue;
                };
                if is_factory_double_expr(argument, &local_doubles, &no_factories) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

impl<'a> Visit<'a> for DoubleFactoryFinder {
    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &func.id
            && let Some(body) = &func.body
        {
            self.record(&id.name, CallbackBody::Function(body));
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && let Some(init) = &decl.init
        {
            match init.get_inner_expression() {
                Expression::ArrowFunctionExpression(arrow) => {
                    self.record(&id.name, CallbackBody::Arrow(&arrow.body));
                }
                Expression::FunctionExpression(func) => {
                    if let Some(body) = &func.body {
                        self.record(&id.name, CallbackBody::Function(body));
                    }
                }
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, decl);
    }
}

/// The names that some code in the file receives, outside the bodies of the
/// tests. Each test adds the names that its own body hands over, see
/// [`received_in_body`].
pub(super) fn received_in_program(program: &Program<'_>) -> FxHashSet<String> {
    let mut received = ReceivedNames {
        skip_tests: true,
        ..ReceivedNames::default()
    };
    received.visit_program(program);
    received.finish()
}

/// The names that some code in one test body receives.
pub(super) fn received_in_body(body: CallbackBody<'_, '_>) -> FxHashSet<String> {
    let mut received = ReceivedNames::default();
    match body {
        CallbackBody::Function(f) => received.visit_function_body(f),
        CallbackBody::Arrow(a) => received.visit_callback_body(a),
    }
    received.finish()
}

/// Collects the names that some code receives: a name that the scanned code
/// uses as a value, for example as a call argument, a property value, an
/// array element, a JSX attribute or the right side of an assignment.
///
/// These uses do not hand the name to other code:
/// - a direct call or a `new` call, when the test makes it itself;
/// - a member access such as `onSave.mockClear()`;
/// - the subject of `expect(onSave)`, or the argument of `vi.mocked(onSave)`;
/// - a test of the value, as in `if (onSave)`, `typeof onSave` or
///   `` `${onSave}` ``, and a type such as `typeof onSave`;
/// - the target of an assignment such as `onSave = vi.fn()`.
///
/// A direct call inside a nested function counts as received: the test hands
/// that function to the code, as in `render({ onSave: (v) => onSave(v) })`.
/// A direct call inside a named helper, such as `function arrange() {
/// onSave() }`, counts only when some code receives the helper. The callbacks
/// of tests, suites and hooks are not nested functions.
///
/// The names are not scoped: a name that one block hands over also counts
/// for another binding of the same name in the same scan.
#[derive(Default)]
struct ReceivedNames {
    names: FxHashSet<String>,
    /// Skip the bodies of tests, for the file-wide scan.
    skip_tests: bool,
    /// The depth of nested functions below the callback of a test, a suite
    /// or a hook.
    function_depth: u32,
    /// The named helper whose own body the scan is in, with the depth of
    /// that body.
    helper: Option<(String, u32)>,
    /// The name of the binding whose function the scan enters next.
    next_helper: Option<String>,
    /// The names that each named helper calls directly.
    helper_calls: FxHashMap<String, FxHashSet<String>>,
}

impl ReceivedNames {
    /// Adds the direct calls of each received helper, until no name changes.
    fn finish(mut self) -> FxHashSet<String> {
        loop {
            let mut added = Vec::new();
            for (helper, calls) in &self.helper_calls {
                if self.names.contains(helper) {
                    added.extend(
                        calls
                            .iter()
                            .filter(|name| !self.names.contains(*name))
                            .cloned(),
                    );
                }
            }
            if added.is_empty() {
                return self.names;
            }
            self.names.extend(added);
        }
    }

    fn record_direct_call(&mut self, name: &str) {
        match &self.helper {
            Some((helper, depth)) if *depth == self.function_depth => {
                self.helper_calls
                    .entry(helper.clone())
                    .or_default()
                    .insert(name.to_string());
            }
            _ if self.function_depth > 0 => {
                self.names.insert(name.to_string());
            }
            _ => {}
        }
    }

    /// Visits the body of a test, suite or hook callback. An expression body
    /// gives its value to the test framework, which discards it.
    fn visit_callback_body(&mut self, body: &ArrowFunctionBody<'_>) {
        match body.as_expression() {
            Some(expr) => self.visit_discarded_value(expr),
            None => walk::walk_arrow_function_body(self, body),
        }
    }

    /// Visits the arguments of a test, suite or hook call. Its callback is
    /// part of the test code, so a direct call in it stays a call of the
    /// test.
    fn visit_framework_arguments(&mut self, call: &CallExpression<'_>) {
        for argument in &call.arguments {
            match argument {
                Argument::ArrowFunctionExpression(arrow) => {
                    self.visit_formal_parameters(&arrow.params);
                    self.visit_callback_body(&arrow.body);
                }
                Argument::FunctionExpression(func) => {
                    walk::walk_function(self, func, ScopeFlags::Function);
                }
                _ => self.visit_argument(argument),
            }
        }
    }

    /// Visits the arguments of each call in a configuration chain such as
    /// `onSave.mockReturnValueOnce(a).mockReturnValueOnce(b)`, but not the
    /// double at its root.
    fn visit_config_chain_arguments(&mut self, call: &CallExpression<'_>) {
        let mut current = call;
        loop {
            let skips_names = mocked_wrapper_subject(current).is_some();
            for argument in &current.arguments {
                if !(skips_names && is_name_argument(argument)) {
                    self.visit_argument(argument);
                }
            }
            let Expression::StaticMemberExpression(member) = current.callee.get_inner_expression()
            else {
                return;
            };
            let Expression::CallExpression(inner) = member.object.get_inner_expression() else {
                return;
            };
            current = inner;
        }
    }

    /// Visits an expression whose value the code discards. A configuration
    /// chain there does not hand the double to other code.
    fn visit_discarded_value(&mut self, expr: &Expression<'_>) {
        if let Expression::CallExpression(call) = expr.get_inner_expression()
            && self_returning_config_root(call).is_some()
        {
            self.visit_config_chain_arguments(call);
        } else {
            self.visit_expression(expr);
        }
    }

    /// Visits an expression that the code only tests or converts, as in
    /// `if (onSave)` or `` `${onSave}` ``. A bare name there is not handed
    /// over.
    fn visit_tested_value(&mut self, expr: &Expression<'_>) {
        if !matches!(expr.get_inner_expression(), Expression::Identifier(_)) {
            self.visit_expression(expr);
        }
    }

    /// Enters a function. A named helper collects its own direct calls, see
    /// [`ReceivedNames::finish`].
    fn enter_function(&mut self, helper: Option<String>) -> Option<(String, u32)> {
        self.function_depth += 1;
        let saved = self.helper.take();
        self.helper = match helper {
            Some(name) => Some((name, self.function_depth)),
            None => saved.clone(),
        };
        saved
    }

    fn leave_function(&mut self, saved: Option<(String, u32)>) {
        self.function_depth -= 1;
        self.helper = saved;
    }
}

fn is_name_argument(argument: &Argument<'_>) -> bool {
    argument
        .as_expression()
        .is_some_and(|expr| matches!(expr.get_inner_expression(), Expression::Identifier(_)))
}

/// The name in `vi.mocked(onSave)`, `jest.mocked(onSave)` or
/// `mocked(onSave)`. The wrapper only changes the type of the double.
fn mocked_wrapper_subject<'b>(call: &'b CallExpression<'_>) -> Option<&'b str> {
    let chain = collect_member_chain(&call.callee)?;
    if !matches!(chain.as_slice(), ["vi" | "jest", "mocked"] | ["mocked"]) {
        return None;
    }
    match call
        .arguments
        .first()?
        .as_expression()?
        .get_inner_expression()
    {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// A method of a double whose value is the double itself, or a function that
/// forwards to it: `mockReturnValue`, `bind`, or a Sinon behavior such as
/// `returns` or `callsFake`.
fn returns_the_double(method: &str) -> bool {
    (method.starts_with("mock") && method != "mocked")
        || matches!(method, "bind" | "callThrough")
        || [
            "returns", "resolves", "rejects", "throws", "calls", "yields",
        ]
        .iter()
        .any(|prefix| method.starts_with(prefix))
}

/// The name of the double at the root of a chain whose value is the double
/// itself: `onSave.mockReturnValue(1)`, `onSave.mockClear().mockName('save')`,
/// `vi.mocked(onSave).mockReturnValue(1)` or `stub.returns(1)`.
fn self_returning_config_root<'b>(call: &'b CallExpression<'_>) -> Option<&'b str> {
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return None;
    };
    if !returns_the_double(member.property.name.as_str()) {
        return None;
    }
    match member.object.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::CallExpression(inner) => {
            mocked_wrapper_subject(inner).or_else(|| self_returning_config_root(inner))
        }
        _ => None,
    }
}

impl<'a> Visit<'a> for ReceivedNames {
    fn visit_expression_statement(&mut self, stmt: &oxc_ast::ast::ExpressionStatement<'a>) {
        self.visit_discarded_value(&stmt.expression);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.names.insert(id.name.to_string());
    }

    fn visit_ts_type(&mut self, _ty: &TSType<'a>) {}

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(kind) = classify_call_kind(call) {
            if self.skip_tests && matches!(kind, TestOrSuiteKind::Test { .. }) {
                return;
            }
            self.visit_expression(&call.callee);
            self.visit_framework_arguments(call);
            return;
        }
        // The value of `onSave.mockReturnValue(1)` is the double itself, so
        // code that receives this value receives the double. A statement
        // that only configures the double is a discarded value.
        if let Some(name) = self_returning_config_root(call) {
            self.names.insert(name.to_string());
            self.visit_config_chain_arguments(call);
            return;
        }
        match call.callee.get_inner_expression() {
            Expression::Identifier(callee) => self.record_direct_call(&callee.name),
            callee => self.visit_expression(callee),
        }
        let skips_names =
            is_expect_root_callee(&call.callee) || mocked_wrapper_subject(call).is_some();
        for argument in &call.arguments {
            if !(skips_names && is_name_argument(argument)) {
                self.visit_argument(argument);
            }
        }
    }

    fn visit_new_expression(&mut self, new_expr: &NewExpression<'a>) {
        match new_expr.callee.get_inner_expression() {
            Expression::Identifier(callee) => self.record_direct_call(&callee.name),
            callee => self.visit_expression(callee),
        }
        for argument in &new_expr.arguments {
            self.visit_argument(argument);
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if !matches!(
            member.object.get_inner_expression(),
            Expression::Identifier(_)
        ) {
            self.visit_expression(&member.object);
        }
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if !matches!(
            member.object.get_inner_expression(),
            Expression::Identifier(_)
        ) {
            self.visit_expression(&member.object);
        }
        self.visit_expression(&member.expression);
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        if !matches!(assign.left, AssignmentTarget::AssignmentTargetIdentifier(_)) {
            self.visit_assignment_target(&assign.left);
        }
        self.visit_expression(&assign.right);
    }

    fn visit_if_statement(&mut self, stmt: &IfStatement<'a>) {
        self.visit_tested_value(&stmt.test);
        self.visit_statement(&stmt.consequent);
        if let Some(alternate) = &stmt.alternate {
            self.visit_statement(alternate);
        }
    }

    fn visit_conditional_expression(&mut self, expr: &ConditionalExpression<'a>) {
        self.visit_tested_value(&expr.test);
        self.visit_expression(&expr.consequent);
        self.visit_expression(&expr.alternate);
    }

    fn visit_logical_expression(&mut self, expr: &LogicalExpression<'a>) {
        if expr.operator == LogicalOperator::And {
            self.visit_tested_value(&expr.left);
        } else {
            self.visit_expression(&expr.left);
        }
        self.visit_expression(&expr.right);
    }

    fn visit_unary_expression(&mut self, expr: &UnaryExpression<'a>) {
        self.visit_tested_value(&expr.argument);
    }

    fn visit_binary_expression(&mut self, expr: &BinaryExpression<'a>) {
        self.visit_tested_value(&expr.left);
        self.visit_tested_value(&expr.right);
    }

    fn visit_template_literal(&mut self, literal: &TemplateLiteral<'a>) {
        for expr in &literal.expressions {
            self.visit_tested_value(expr);
        }
    }

    /// A tag function receives the values of its template.
    fn visit_tagged_template_expression(&mut self, expr: &TaggedTemplateExpression<'a>) {
        self.visit_expression(&expr.tag);
        for value in &expr.quasi.expressions {
            self.visit_expression(value);
        }
    }

    fn visit_variable_declarator(&mut self, decl: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && decl.init.as_ref().is_some_and(|init| {
                matches!(
                    init.get_inner_expression(),
                    Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                )
            })
        {
            self.next_helper = Some(id.name.to_string());
        }
        walk::walk_variable_declarator(self, decl);
        self.next_helper = None;
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        let helper = if func.is_declaration() {
            func.id.as_ref().map(|id| id.name.to_string())
        } else {
            self.next_helper.take()
        };
        let saved = self.enter_function(helper);
        walk::walk_function(self, func, flags);
        self.leave_function(saved);
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let helper = self.next_helper.take();
        let saved = self.enter_function(helper);
        walk::walk_arrow_function_expression(self, arrow);
        self.leave_function(saved);
    }
}
