//! Pure syntactic classifier for the `low-signal-test` rule (issue #6089).

use std::path::Path;

use fallow_extract::JsText;
use fallow_types::extract::byte_offset_to_line_col;
use fallow_types::results::LowSignalTestCategory;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, AwaitExpression, BinaryOperator,
    BindingPattern, CallExpression, Expression, FunctionBody, NewExpression, ObjectPropertyKind,
    Program, Statement, UnaryOperator, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, SourceType};
use rustc_hash::{FxHashMap, FxHashSet};

/// Bitset of enabled classifier categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategorySet(u8);

impl CategorySet {
    /// Enable all five categories.
    #[must_use]
    pub const fn all() -> Self {
        Self(0b0001_1111)
    }

    /// Empty category set.
    #[must_use]
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Add a category to the set.
    pub fn insert(&mut self, category: LowSignalTestCategory) {
        self.0 |= Self::bit(category);
    }

    /// Return true when `category` is enabled.
    #[must_use]
    pub const fn contains(self, category: LowSignalTestCategory) -> bool {
        (self.0 & Self::bit(category)) != 0
    }

    /// Return true when no category is enabled.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn bit(category: LowSignalTestCategory) -> u8 {
        match category {
            LowSignalTestCategory::Smoke => 1 << 0,
            LowSignalTestCategory::MockCallMirror => 1 << 1,
            LowSignalTestCategory::RealTimerWait => 1 << 2,
            LowSignalTestCategory::WallClockPerf => 1 << 3,
            LowSignalTestCategory::DuplicateTableCase => 1 << 4,
        }
    }
}

/// One raw finding produced by the pure classifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawLowSignalTest {
    /// 1-based line number of the finding.
    pub line: u32,
    /// 0-based byte column offset of the finding.
    pub col: u32,
    /// Matched category.
    pub category: LowSignalTestCategory,
    /// Short human-readable evidence string.
    pub evidence: String,
    /// Enclosing suite titles from outside in, then the test title.
    pub title_path: Vec<Option<String>>,
}

/// Classify all low-signal test patterns in `source`.
#[must_use]
pub fn classify(source: &str, path: &Path, categories: CategorySet) -> Vec<RawLowSignalTest> {
    if categories.is_empty() {
        return Vec::new();
    }
    // Extraction and the editor position mapper skip a byte order mark, so
    // the reported columns must not count it.
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let source_type = SourceType::from_path(path).unwrap_or_default();
    fallow_extract::parse_bounded_or_default(source, source_type, |parsed| {
        if parsed.program.body.is_empty() && !parsed.diagnostics.is_empty() {
            return Vec::new();
        }
        let line_offsets = compute_line_offsets(source);
        let mut file_facts = collect_file_facts(&parsed.program);
        file_facts.comments = parsed
            .program
            .comments
            .iter()
            .map(|comment| (comment.span.start, comment.span.end))
            .collect();
        file_facts.type_assertion_comments = parsed
            .program
            .comments
            .iter()
            .filter(|comment| {
                source
                    .get(comment.span.start as usize..comment.span.end as usize)
                    .is_some_and(|text| text.contains("@ts-expect-error"))
            })
            .map(|comment| comment.span.start)
            .collect();

        let mut collector = FileCollector {
            source,
            line_offsets: &line_offsets,
            categories,
            file_facts,
            suite_titles: Vec::new(),
            context_params: Vec::new(),
            findings: Vec::new(),
        };
        collector.visit_program(&parsed.program);
        collector.findings
    })
}

fn compute_line_offsets(source: &str) -> Vec<u32> {
    let mut offsets = vec![0u32];
    for (idx, byte) in source.bytes().enumerate() {
        if byte == b'\n'
            && let Ok(next) = u32::try_from(idx + 1)
        {
            offsets.push(next);
        }
    }
    offsets
}

struct FileFacts {
    uses_fake_timers: bool,
    uses_set_system_time: bool,
    assertion_helpers: FxHashSet<String>,
    /// Names that the file binds to a function double of its own, see
    /// [`is_function_double`].
    callback_doubles: FxHashSet<String>,
    /// Same-file functions that return a function double, see
    /// [`double_factory_names`].
    double_factories: FxHashSet<String>,
    /// Names that some code in the file receives, see [`ReceivedNames`].
    received: FxHashSet<String>,
    /// Local names that the file imports from an assertion module, see
    /// [`assertion_import_names`].
    assert_imports: FxHashSet<String>,
    /// The spans of all comments, as `(start, end)`.
    comments: Vec<(u32, u32)>,
    /// Start offsets of the `@ts-expect-error` comments. A type test asserts
    /// with such a comment: the type check fails when the error goes away.
    type_assertion_comments: Vec<u32>,
}

fn collect_file_facts(program: &Program<'_>) -> FileFacts {
    let assert_imports = assertion_import_names(program);
    let double_factories = double_factory_names(program);
    let mut scanner = FileFactScanner {
        uses_fake_timers: false,
        uses_set_system_time: false,
        assertion_helpers: FxHashSet::default(),
        callback_doubles: FxHashSet::default(),
        assert_imports: &assert_imports,
        double_factories: &double_factories,
    };
    scanner.visit_program(program);
    let mut received = ReceivedNames::default();
    received.visit_program(program);
    FileFacts {
        uses_fake_timers: scanner.uses_fake_timers,
        uses_set_system_time: scanner.uses_set_system_time,
        assertion_helpers: scanner.assertion_helpers,
        callback_doubles: scanner.callback_doubles,
        double_factories,
        received: received.names,
        assert_imports,
        comments: Vec::new(),
        type_assertion_comments: Vec::new(),
    }
}

/// Modules whose imported bindings assert when the test calls them.
const ASSERTION_MODULES: &[&str] = &[
    "assert",
    "assert/strict",
    "node:assert",
    "node:assert/strict",
    "chai",
];

/// The local names of the bindings that the file imports from an assertion
/// module: `strictEqual` in `import { strictEqual } from 'node:assert'`, or
/// `check` in `import { assert as check } from 'chai'`.
fn assertion_import_names(program: &Program<'_>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if !ASSERTION_MODULES.contains(&&*import.source.value.text()) {
            continue;
        }
        for specifier in import.specifiers.iter().flatten() {
            names.insert(specifier.local().name.to_string());
        }
    }
    names
}

struct FileFactScanner<'f> {
    uses_fake_timers: bool,
    uses_set_system_time: bool,
    assertion_helpers: FxHashSet<String>,
    callback_doubles: FxHashSet<String>,
    assert_imports: &'f FxHashSet<String>,
    double_factories: &'f FxHashSet<String>,
}

impl<'a> Visit<'a> for FileFactScanner<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(name) = last_callee_name(&call.callee) {
            if name == "useFakeTimers" {
                self.uses_fake_timers = true;
            } else if name == "setSystemTime" {
                self.uses_set_system_time = true;
            }
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        if let Some(id) = &func.id
            && let Some(body) = &func.body
            && callback_has_direct_assertion(CallbackBody::Function(body), self.assert_imports)
        {
            self.assertion_helpers.insert(id.name.to_string());
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &oxc_ast::ast::VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && let Some(init) = &decl.init
        {
            if expr_function_has_direct_assertion(init, self.assert_imports) {
                self.assertion_helpers.insert(id.name.to_string());
            }
            if is_function_double(init, self.double_factories) {
                self.callback_doubles.insert(id.name.to_string());
            }
        }
        walk::walk_variable_declarator(self, decl);
    }

    fn visit_assignment_expression(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'a>) {
        if let oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left
            && is_function_double(&assign.right, self.double_factories)
        {
            self.callback_doubles.insert(id.name.to_string());
        }
        walk::walk_assignment_expression(self, assign);
    }
}

#[derive(Clone, Copy)]
enum CallbackBody<'b, 'a> {
    Function(&'b FunctionBody<'a>),
    Arrow(&'b ArrowFunctionBody<'a>),
}

/// A function double that the test file makes itself: `vi.fn()`,
/// `jest.fn()`, `sinon.fake()`, `sinon.spy()` / `sinon.stub()` with no
/// argument, or a call of a same-file factory in `factories`. Configuration
/// calls can follow, as in `vi.fn().mockReturnValue(1)`. A spy on an
/// existing object (`vi.spyOn`) is not a function double of the test.
///
/// A call assertion on such a double checks an output of the code under test
/// (a callback, a query function) only when that code receives the double,
/// see [`ReceivedNames`].
fn is_function_double(expr: &Expression<'_>, factories: &FxHashSet<String>) -> bool {
    let mut current = expr.without_parentheses();
    while let Expression::CallExpression(call) = current {
        if let Expression::Identifier(callee) = call.callee.without_parentheses() {
            return factories.contains(callee.name.as_str());
        }
        if let Some(chain) = collect_member_chain(&call.callee) {
            match chain.as_slice() {
                ["vi" | "jest", "fn"] | ["sinon", "fake"] => return true,
                ["sinon", "spy" | "stub"] => return call.arguments.is_empty(),
                _ => {}
            }
        }
        let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
            return false;
        };
        current = member.object.without_parentheses();
    }
    false
}

/// The names of the same-file functions that return a direct function
/// double: `function makeDouble() { return vi.fn() }` or
/// `const makeDouble = () => vi.fn()`.
fn double_factory_names(program: &Program<'_>) -> FxHashSet<String> {
    let mut finder = DoubleFactoryFinder::default();
    finder.visit_program(program);
    finder.names
}

#[derive(Default)]
struct DoubleFactoryFinder {
    names: FxHashSet<String>,
}

impl DoubleFactoryFinder {
    fn returns_double(body: CallbackBody<'_, '_>) -> bool {
        let no_factories = FxHashSet::default();
        let statements = match body {
            CallbackBody::Arrow(arrow) => match arrow.as_function_body() {
                Some(block) => &block.statements,
                None => {
                    return arrow
                        .as_expression()
                        .is_some_and(|expr| is_function_double(expr, &no_factories));
                }
            },
            CallbackBody::Function(function) => &function.statements,
        };
        statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::ReturnStatement(ret)
                    if ret.argument.as_ref().is_some_and(|arg| is_function_double(arg, &no_factories))
            )
        })
    }
}

impl<'a> Visit<'a> for DoubleFactoryFinder {
    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        if let Some(id) = &func.id
            && let Some(body) = &func.body
            && Self::returns_double(CallbackBody::Function(body))
        {
            self.names.insert(id.name.to_string());
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &oxc_ast::ast::VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && let Some(init) = &decl.init
        {
            let body = match init.without_parentheses() {
                Expression::ArrowFunctionExpression(arrow) => {
                    Some(CallbackBody::Arrow(&arrow.body))
                }
                Expression::FunctionExpression(func) => {
                    func.body.as_deref().map(CallbackBody::Function)
                }
                _ => None,
            };
            if body.is_some_and(Self::returns_double) {
                self.names.insert(id.name.to_string());
            }
        }
        walk::walk_variable_declarator(self, decl);
    }
}

/// The names that some code receives: a name that the scanned code uses as a
/// value, for example as a call argument, a property value, an array
/// element, a JSX attribute or the right side of an assignment. A double
/// that the code under test receives is an output of that code, so a call
/// assertion on it is not a mock-call mirror.
///
/// These uses do not hand the name to other code:
/// - a direct call such as `onSave('x')`, when the test makes it itself;
/// - a member access such as `onSave.mockReturnValue(1)`;
/// - the subject of `expect(onSave)`, or the argument of `vi.mocked(onSave)`;
/// - the target of an assignment such as `onSave = vi.fn()`.
///
/// A direct call inside a nested function counts as received: the test hands
/// that function to the code, as in `render({ onSave: (v) => onSave(v) })`.
/// The callbacks of tests, suites and hooks are not nested functions.
#[derive(Default)]
struct ReceivedNames {
    names: FxHashSet<String>,
    /// The depth of nested functions below the callback of a test, a suite
    /// or a hook.
    function_depth: u32,
}

impl ReceivedNames {
    /// Visits the arguments of a test, suite or hook call. Its callback is
    /// part of the test code, so a direct call in it stays a call of the
    /// test.
    fn visit_framework_arguments(&mut self, call: &CallExpression<'_>) {
        for argument in &call.arguments {
            match argument {
                Argument::ArrowFunctionExpression(arrow) => {
                    walk::walk_arrow_function_expression(self, arrow);
                }
                Argument::FunctionExpression(func) => {
                    walk::walk_function(self, func, oxc_syntax::scope::ScopeFlags::Function);
                }
                _ => self.visit_argument(argument),
            }
        }
    }
}

impl ReceivedNames {
    /// Visits the arguments of each call in a configuration chain such as
    /// `onSave.mockReturnValueOnce(a).mockReturnValueOnce(b)`, but not the
    /// double at its root.
    fn visit_config_chain_arguments(&mut self, call: &CallExpression<'_>) {
        let mut current = call;
        loop {
            for argument in &current.arguments {
                self.visit_argument(argument);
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

    /// Visits an expression whose value the code discards: the expression of
    /// a statement, or the expression body of an arrow function. A
    /// configuration chain there does not hand the double to other code.
    fn visit_discarded_value(&mut self, expr: &Expression<'_>) {
        if let Expression::CallExpression(call) = expr.get_inner_expression()
            && self_returning_config_root(call).is_some()
        {
            self.visit_config_chain_arguments(call);
        } else {
            self.visit_expression(expr);
        }
    }
}

/// The name of the double at the root of a configuration chain whose value
/// is the double itself: `onSave.mockReturnValue(1)`,
/// `onSave.mockClear().mockName('save')` or `stub.returns(1)`.
fn self_returning_config_root<'b>(call: &'b CallExpression<'_>) -> Option<&'b str> {
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return None;
    };
    let method = member.property.name.as_str();
    if !method.starts_with("mock")
        && !matches!(
            method,
            "returns" | "resolves" | "rejects" | "throws" | "callsFake"
        )
    {
        return None;
    }
    match member.object.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::CallExpression(inner) => self_returning_config_root(inner),
        _ => None,
    }
}

impl<'a> Visit<'a> for ReceivedNames {
    fn visit_expression_statement(&mut self, stmt: &oxc_ast::ast::ExpressionStatement<'a>) {
        self.visit_discarded_value(&stmt.expression);
    }

    fn visit_arrow_function_body(&mut self, body: &ArrowFunctionBody<'a>) {
        match body.as_expression() {
            Some(expr) => self.visit_discarded_value(expr),
            None => walk::walk_arrow_function_body(self, body),
        }
    }

    fn visit_identifier_reference(&mut self, id: &oxc_ast::ast::IdentifierReference<'a>) {
        self.names.insert(id.name.to_string());
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if classify_call_kind(call).is_some() {
            self.visit_expression(&call.callee);
            self.visit_framework_arguments(call);
            return;
        }
        // The value of `onSave.mockReturnValue(1)` is the double itself, so
        // code that receives this value receives the double. A statement
        // that only configures the double is handled in
        // `visit_expression_statement`.
        if let Some(name) = self_returning_config_root(call) {
            self.names.insert(name.to_string());
            self.visit_config_chain_arguments(call);
            return;
        }
        match call.callee.get_inner_expression() {
            Expression::Identifier(callee) => {
                if self.function_depth > 0 {
                    self.names.insert(callee.name.to_string());
                }
            }
            callee => self.visit_expression(callee),
        }
        let skips_name_arguments = is_expect_root_callee(&call.callee)
            || collect_member_chain(&call.callee).is_some_and(|chain| {
                matches!(chain.as_slice(), ["vi" | "jest", "mocked"] | ["mocked"])
            });
        for argument in &call.arguments {
            let is_name = argument.as_expression().is_some_and(|expr| {
                matches!(expr.get_inner_expression(), Expression::Identifier(_))
            });
            if !(skips_name_arguments && is_name) {
                self.visit_argument(argument);
            }
        }
    }

    fn visit_static_member_expression(
        &mut self,
        member: &oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        if !matches!(
            member.object.get_inner_expression(),
            Expression::Identifier(_)
        ) {
            self.visit_expression(&member.object);
        }
    }

    fn visit_computed_member_expression(
        &mut self,
        member: &oxc_ast::ast::ComputedMemberExpression<'a>,
    ) {
        if !matches!(
            member.object.get_inner_expression(),
            Expression::Identifier(_)
        ) {
            self.visit_expression(&member.object);
        }
        self.visit_expression(&member.expression);
    }

    fn visit_assignment_expression(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'a>) {
        if !matches!(
            assign.left,
            oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(_)
        ) {
            self.visit_assignment_target(&assign.left);
        }
        self.visit_expression(&assign.right);
    }

    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        self.function_depth += 1;
        walk::walk_function(self, func, flags);
        self.function_depth -= 1;
    }

    fn visit_arrow_function_expression(
        &mut self,
        arrow: &oxc_ast::ast::ArrowFunctionExpression<'a>,
    ) {
        self.function_depth += 1;
        walk::walk_arrow_function_expression(self, arrow);
        self.function_depth -= 1;
    }
}

/// The names that some code in one test body receives, see
/// [`ReceivedNames`].
fn received_in_body(body: CallbackBody<'_, '_>) -> FxHashSet<String> {
    let mut received = ReceivedNames::default();
    match body {
        CallbackBody::Function(f) => received.visit_function_body(f),
        CallbackBody::Arrow(a) => received.visit_arrow_function_body(a),
    }
    received.names
}

fn expr_function_has_direct_assertion(
    expr: &Expression<'_>,
    assert_imports: &FxHashSet<String>,
) -> bool {
    match expr.without_parentheses() {
        Expression::ArrowFunctionExpression(arrow) => {
            callback_has_direct_assertion(CallbackBody::Arrow(&arrow.body), assert_imports)
        }
        Expression::FunctionExpression(func) => func.body.as_deref().is_some_and(|b| {
            callback_has_direct_assertion(CallbackBody::Function(b), assert_imports)
        }),
        _ => false,
    }
}

fn callback_has_direct_assertion(
    body: CallbackBody<'_, '_>,
    assert_imports: &FxHashSet<String>,
) -> bool {
    let mut finder = DirectAssertionFinder {
        found: false,
        assert_imports,
    };
    match body {
        CallbackBody::Function(f) => finder.visit_function_body(f),
        CallbackBody::Arrow(a) => finder.visit_arrow_function_body(a),
    }
    finder.found
}

struct DirectAssertionFinder<'f> {
    found: bool,
    assert_imports: &'f FxHashSet<String>,
}

impl<'a> Visit<'a> for DirectAssertionFinder<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.found {
            return;
        }
        if parse_expect_call(call).is_some()
            || is_assert_call(call)
            || is_should_call(call)
            || is_custom_assertion_helper_call(call)
            || is_imported_assertion_call(call, self.assert_imports)
        {
            self.found = true;
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_expression_statement(&mut self, stmt: &oxc_ast::ast::ExpressionStatement<'a>) {
        if is_property_assertion(&stmt.expression) {
            self.found = true;
            return;
        }
        walk::walk_expression_statement(self, stmt);
    }

    fn visit_arrow_function_body(&mut self, body: &ArrowFunctionBody<'a>) {
        if body.as_expression().is_some_and(is_property_assertion) {
            self.found = true;
            return;
        }
        walk::walk_arrow_function_body(self, body);
    }

    fn visit_static_member_expression(
        &mut self,
        member: &oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        if self.found {
            return;
        }
        if member_chain_has_should(&member.object) || member.property.name == "should" {
            self.found = true;
            return;
        }
        walk::walk_static_member_expression(self, member);
    }
}

enum TestOrSuiteKind<'b, 'a> {
    Suite {
        each_table: Option<&'b oxc_ast::ast::ArrayExpression<'a>>,
    },
    Test {
        each_table: Option<&'b oxc_ast::ast::ArrayExpression<'a>>,
    },
    Skipped,
    Hook,
}

fn classify_call_kind<'b, 'a>(call: &'b CallExpression<'a>) -> Option<TestOrSuiteKind<'b, 'a>> {
    let kind = classify_call_kind_by_callee(call)?;
    if matches!(
        kind,
        TestOrSuiteKind::Test { .. } | TestOrSuiteKind::Suite { .. }
    ) && has_skip_option(call)
    {
        return Some(TestOrSuiteKind::Skipped);
    }
    Some(kind)
}

/// `node:test` skips a test or suite whose options object sets `skip` or
/// `todo` to any value other than `false`: `test('x', { skip: true }, fn)`.
fn has_skip_option(call: &CallExpression<'_>) -> bool {
    call.arguments.iter().any(|argument| {
        let Argument::ObjectExpression(object) = argument else {
            return false;
        };
        object.properties.iter().any(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return false;
            };
            property
                .key
                .static_name()
                .is_some_and(|name| name == "skip" || name == "todo")
                && !matches!(
                    property.value.without_parentheses(),
                    Expression::BooleanLiteral(value) if !value.value
                )
        })
    })
}

fn classify_call_kind_by_callee<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<TestOrSuiteKind<'b, 'a>> {
    let (chain, each_table) = extract_callee_chain_and_each(call)?;
    let root = *chain.first()?;

    if matches!(root, "beforeEach" | "afterEach" | "beforeAll" | "afterAll") && chain.len() == 1 {
        return Some(TestOrSuiteKind::Hook);
    }

    if matches!(
        root,
        "xdescribe" | "xcontext" | "xsuite" | "xit" | "xtest" | "xspecify"
    ) {
        return Some(TestOrSuiteKind::Skipped);
    }

    let modifiers = &chain[1..];
    if modifiers
        .iter()
        .any(|m| matches!(*m, "skip" | "todo" | "fixme"))
    {
        if matches!(
            root,
            "describe" | "context" | "suite" | "it" | "test" | "specify"
        ) {
            return Some(TestOrSuiteKind::Skipped);
        }
        return None;
    }

    // Playwright `test.describe` (and `.serial`, `.parallel`, `.only`, etc.)
    if root == "test" && modifiers.first() == Some(&"describe") {
        let rest = &modifiers[1..];
        if rest.iter().all(|m| {
            matches!(
                *m,
                "only" | "serial" | "parallel" | "concurrent" | "sequential" | "shuffle"
            )
        }) {
            return Some(TestOrSuiteKind::Suite { each_table });
        }
        return None;
    }

    if matches!(root, "describe" | "context" | "suite") {
        if modifiers
            .iter()
            .all(|m| matches!(*m, "only" | "concurrent" | "sequential" | "shuffle"))
        {
            return Some(TestOrSuiteKind::Suite { each_table });
        }
        return None;
    }

    if matches!(root, "it" | "test" | "specify") {
        if modifiers
            .iter()
            .all(|m| matches!(*m, "only" | "concurrent" | "sequential" | "fails"))
        {
            return Some(TestOrSuiteKind::Test { each_table });
        }
        return None;
    }

    None
}

fn extract_callee_chain_and_each<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<(Vec<&'b str>, Option<&'b oxc_ast::ast::ArrayExpression<'a>>)> {
    if let Expression::CallExpression(inner) = call.callee.without_parentheses() {
        let mut inner_chain = collect_member_chain(&inner.callee)?;
        if inner_chain.last() == Some(&"each") {
            inner_chain.pop();
            let table = inner.arguments.first().and_then(|arg| match arg {
                Argument::ArrayExpression(arr) => Some(arr.as_ref()),
                _ => None,
            });
            return Some((inner_chain, table));
        }
        return None;
    }
    let chain = collect_member_chain(&call.callee)?;
    Some((chain, None))
}

fn collect_member_chain<'b>(expr: &'b Expression<'_>) -> Option<Vec<&'b str>> {
    let mut parts = Vec::new();
    let mut current = expr.without_parentheses();
    loop {
        match current {
            Expression::Identifier(id) => {
                parts.push(id.name.as_str());
                parts.reverse();
                return Some(parts);
            }
            Expression::StaticMemberExpression(member) => {
                parts.push(member.property.name.as_str());
                current = member.object.without_parentheses();
            }
            _ => return None,
        }
    }
}

fn extract_title(call: &CallExpression<'_>) -> Option<String> {
    let first = call.arguments.first()?;
    let expr = first.as_expression()?.without_parentheses();
    match expr {
        Expression::StringLiteral(s) => Some(s.value.text().into_owned()),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t.quasis.first().map(|q| {
            q.value
                .cooked
                .as_ref()
                .map_or_else(|| q.value.raw.to_string(), |c| c.text().into_owned())
        }),
        _ => None,
    }
}

fn extract_callback<'b, 'a>(call: &'b CallExpression<'a>) -> Option<CallbackBody<'b, 'a>> {
    extract_callback_with_context(call).map(|(body, _)| body)
}

/// The callback of a test or suite call, and the name of its first
/// parameter when that parameter is a plain identifier. Test runners such as
/// `node:test` pass a context object there that carries the assertions
/// (`t.assert.equal`, `t.is`).
fn extract_callback_with_context<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<(CallbackBody<'b, 'a>, Option<&'b str>)> {
    for arg in call.arguments.iter().rev() {
        let Some(expr) = arg.as_expression() else {
            continue;
        };
        match expr.without_parentheses() {
            Expression::ArrowFunctionExpression(arrow) => {
                let context = first_param_name(&arrow.params);
                return Some((CallbackBody::Arrow(&arrow.body), context));
            }
            Expression::FunctionExpression(func) => {
                let context = first_param_name(&func.params);
                return func
                    .body
                    .as_deref()
                    .map(|body| (CallbackBody::Function(body), context));
            }
            _ => {}
        }
    }
    None
}

fn first_param_name<'b>(params: &'b oxc_ast::ast::FormalParameters<'_>) -> Option<&'b str> {
    match &params.items.first()?.pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

struct FileCollector<'a> {
    source: &'a str,
    line_offsets: &'a [u32],
    categories: CategorySet,
    file_facts: FileFacts,
    suite_titles: Vec<Option<String>>,
    /// The context parameters of the enclosing `node:test` tests, whose
    /// `t.test(..)` calls are subtests.
    context_params: Vec<String>,
    findings: Vec<RawLowSignalTest>,
}

impl<'a> FileCollector<'a> {
    fn check_duplicate_table_rows(
        &mut self,
        table: &oxc_ast::ast::ArrayExpression<'_>,
        title_path: &[Option<String>],
    ) {
        if !self
            .categories
            .contains(LowSignalTestCategory::DuplicateTableCase)
        {
            return;
        }
        let mut seen: FxHashMap<String, usize> = FxHashMap::default();
        let mut row_num = 0usize;
        for elem in &table.elements {
            if matches!(elem, ArrayExpressionElement::Elision(_)) {
                continue;
            }
            row_num += 1;
            let span = elem.span();
            let normalized = normalize_table_row(self.source, elem, &self.file_facts.comments);
            if let Some(&first_row) = seen.get(&normalized) {
                let (line, col) = byte_offset_to_line_col(self.line_offsets, span.start);
                self.findings.push(RawLowSignalTest {
                    line,
                    col,
                    category: LowSignalTestCategory::DuplicateTableCase,
                    evidence: format!("row {row_num} repeats row {first_row}"),
                    title_path: title_path.to_vec(),
                });
            } else {
                seen.insert(normalized, row_num);
            }
        }
    }

    fn analyze_test_call(
        &mut self,
        call: &CallExpression<'a>,
        each_table: Option<&oxc_ast::ast::ArrayExpression<'a>>,
    ) {
        let Some((body, context_param)) = extract_callback_with_context(call) else {
            return;
        };
        let title = extract_title(call);
        let mut title_path = self.suite_titles.clone();
        title_path.push(title);

        let mut analyzer = TestBodyAnalyzer {
            source: self.source,
            assertion_helpers: &self.file_facts.assertion_helpers,
            assert_imports: &self.file_facts.assert_imports,
            callback_doubles: &self.file_facts.callback_doubles,
            double_factories: &self.file_facts.double_factories,
            file_received: &self.file_facts.received,
            body_received: received_in_body(body),
            context_param: context_param.map(str::to_string),
            assertions: Vec::new(),
            has_subtests: false,
            local_doubles: FxHashSet::default(),
            local_values: FxHashSet::default(),
            real_timer_wait: None,
            advances_timers: false,
            wall_clock_perf: None,
            clock_vars: FxHashSet::default(),
            elapsed_vars: FxHashSet::default(),
        };
        match body {
            CallbackBody::Function(f) => analyzer.visit_function_body(f),
            CallbackBody::Arrow(a) => analyzer.visit_arrow_function_body(a),
        }
        if self
            .file_facts
            .type_assertion_comments
            .iter()
            .any(|&start| start > call.span.start && start < call.span.end)
        {
            analyzer.assertions.push(AssertionKind::Other);
        }

        let (line, col) = byte_offset_to_line_col(self.line_offsets, call.span.start);

        for (category, evidence) in self.category_matches(analyzer) {
            self.findings.push(RawLowSignalTest {
                line,
                col,
                category,
                evidence,
                title_path: title_path.clone(),
            });
        }

        if let Some(table) = each_table {
            self.check_duplicate_table_rows(table, &title_path);
        }

        if let Some(context) = context_param {
            self.suite_titles.push(title_path.pop().flatten());
            self.context_params.push(context.to_string());
            match body {
                CallbackBody::Function(f) => self.visit_function_body(f),
                CallbackBody::Arrow(a) => self.visit_arrow_function_body(a),
            }
            self.context_params.pop();
            self.suite_titles.pop();
        }
    }

    /// The enabled categories that one analyzed test matches, with their
    /// evidence, in the order of the category list.
    fn category_matches(
        &self,
        analyzer: TestBodyAnalyzer<'_>,
    ) -> Vec<(LowSignalTestCategory, String)> {
        let mut matches = Vec::new();
        // A `node:test` test that only holds subtests acts as a suite.
        let is_suite_like = analyzer.has_subtests && analyzer.assertions.is_empty();
        if self.categories.contains(LowSignalTestCategory::Smoke)
            && !is_suite_like
            && let Some(evidence) = evaluate_smoke(&analyzer.assertions)
        {
            matches.push((LowSignalTestCategory::Smoke, evidence));
        }
        if self
            .categories
            .contains(LowSignalTestCategory::MockCallMirror)
            && let Some(evidence) = evaluate_mock_call_mirror(&analyzer.assertions)
        {
            matches.push((LowSignalTestCategory::MockCallMirror, evidence));
        }
        if self
            .categories
            .contains(LowSignalTestCategory::RealTimerWait)
            && !self.file_facts.uses_fake_timers
            && !analyzer.advances_timers
            && let Some(callee) = analyzer.real_timer_wait
        {
            matches.push((LowSignalTestCategory::RealTimerWait, callee));
        }
        if self
            .categories
            .contains(LowSignalTestCategory::WallClockPerf)
            && !self.file_facts.uses_fake_timers
            && !self.file_facts.uses_set_system_time
            && let Some(matcher) = analyzer.wall_clock_perf
        {
            matches.push((
                LowSignalTestCategory::WallClockPerf,
                format!("asserts elapsed time: {matcher}"),
            ));
        }
        matches
    }

    fn is_subtest_call(&self, call: &CallExpression<'_>) -> bool {
        is_subtest_of(call, self.context_params.last().map(String::as_str))
    }
}

/// A `node:test` subtest: `t.test(title, fn)` on the context parameter `t`.
fn is_subtest_of(call: &CallExpression<'_>, context: Option<&str>) -> bool {
    let Some(context) = context else {
        return false;
    };
    collect_member_chain(&call.callee)
        .is_some_and(|chain| chain.len() == 2 && chain[0] == context && chain[1] == "test")
}

impl<'a> Visit<'a> for FileCollector<'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.is_subtest_call(call) {
            if !has_skip_option(call) {
                self.analyze_test_call(call, None);
            }
            return;
        }
        match classify_call_kind(call) {
            Some(TestOrSuiteKind::Skipped | TestOrSuiteKind::Hook) => {}
            Some(TestOrSuiteKind::Suite { each_table }) => {
                let title = extract_title(call);
                self.suite_titles.push(title);
                if let Some(table) = each_table {
                    let title_path = self.suite_titles.clone();
                    self.check_duplicate_table_rows(table, &title_path);
                }
                if let Some(body) = extract_callback(call) {
                    match body {
                        CallbackBody::Function(f) => self.visit_function_body(f),
                        CallbackBody::Arrow(a) => self.visit_arrow_function_body(a),
                    }
                }
                self.suite_titles.pop();
            }
            Some(TestOrSuiteKind::Test { each_table }) => {
                self.analyze_test_call(call, each_table);
            }
            None => {
                walk::walk_call_expression(self, call);
            }
        }
    }
}

enum AssertionKind {
    Expect {
        matcher: String,
        negated: bool,
        /// The subject of `expect(subject)` is a callback double of the test.
        subject_is_callback_double: bool,
    },
    Other,
}

struct TestBodyAnalyzer<'a> {
    source: &'a str,
    assertion_helpers: &'a FxHashSet<String>,
    assert_imports: &'a FxHashSet<String>,
    /// File-wide names bound to a function double, see [`is_function_double`].
    callback_doubles: &'a FxHashSet<String>,
    double_factories: &'a FxHashSet<String>,
    /// Names that some code in the file receives, see [`ReceivedNames`].
    file_received: &'a FxHashSet<String>,
    /// Names that some code in the test receives.
    body_received: FxHashSet<String>,
    /// The first parameter of the test callback, see
    /// [`extract_callback_with_context`].
    context_param: Option<String>,
    assertions: Vec<AssertionKind>,
    /// The test holds `node:test` subtests (`t.test(..)`).
    has_subtests: bool,
    /// Names that the test declares as a function double.
    local_doubles: FxHashSet<String>,
    /// Names that the test declares with another value. Such a declaration
    /// shadows a file-wide callback double of the same name.
    local_values: FxHashSet<String>,
    real_timer_wait: Option<String>,
    advances_timers: bool,
    wall_clock_perf: Option<String>,
    clock_vars: FxHashSet<String>,
    elapsed_vars: FxHashSet<String>,
}

impl TestBodyAnalyzer<'_> {
    /// Whether `name` in the test refers to a callback double: a function
    /// double that the code receives. A declaration in the test decides
    /// first, then the file-wide bindings.
    fn is_callback_double_name(&self, name: &str) -> bool {
        if self.local_doubles.contains(name) {
            return self.body_received.contains(name);
        }
        !self.local_values.contains(name)
            && self.callback_doubles.contains(name)
            && self.file_received.contains(name)
    }
}

impl<'a> Visit<'a> for TestBodyAnalyzer<'a> {
    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(init) = &declarator.init
            {
                if is_clock_read(init, &self.clock_vars) {
                    self.clock_vars.insert(id.name.to_string());
                } else if is_elapsed_subtraction(init, &self.clock_vars) {
                    self.elapsed_vars.insert(id.name.to_string());
                }
                if is_function_double(init, self.double_factories) {
                    self.local_doubles.insert(id.name.to_string());
                } else {
                    self.local_values.insert(id.name.to_string());
                }
            }
        }
        walk::walk_variable_declaration(self, decl);
    }

    fn visit_await_expression(&mut self, await_expr: &AwaitExpression<'a>) {
        if self.real_timer_wait.is_none()
            && let Some(callee) = detect_awaited_real_timer(&await_expr.argument)
        {
            self.real_timer_wait = Some(callee);
        }
        walk::walk_await_expression(self, await_expr);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(
            classify_call_kind(call),
            Some(
                TestOrSuiteKind::Suite { .. }
                    | TestOrSuiteKind::Test { .. }
                    | TestOrSuiteKind::Skipped
            )
        ) {
            return;
        }
        if is_subtest_of(call, self.context_param.as_deref()) {
            self.has_subtests = true;
            return;
        }

        if let Some(name) = last_callee_name(&call.callee)
            && is_timer_advance_name(name)
        {
            self.advances_timers = true;
        }

        if self.real_timer_wait.is_none()
            && let Some(callee) = detect_direct_real_timer_call(call, self.source)
        {
            self.real_timer_wait = Some(callee);
        }

        if let Some(parsed) = parse_expect_call(call) {
            if self.wall_clock_perf.is_none()
                && is_ordering_matcher(parsed.matcher)
                && parsed.subject.is_some_and(|subj| {
                    is_time_difference(subj, &self.clock_vars, &self.elapsed_vars)
                })
            {
                self.wall_clock_perf = Some(parsed.matcher.to_string());
            }
            let subject_is_callback_double =
                parsed
                    .subject
                    .is_some_and(|subject| match subject.without_parentheses() {
                        Expression::Identifier(id) => self.is_callback_double_name(&id.name),
                        _ => false,
                    });
            self.assertions.push(AssertionKind::Expect {
                matcher: parsed.matcher.to_string(),
                negated: parsed.negated,
                subject_is_callback_double,
            });
            walk::walk_call_expression(self, call);
            return;
        }

        if is_assert_call(call) {
            if self.wall_clock_perf.is_none()
                && let Some(assert_label) =
                    detect_assert_wall_clock(call, &self.clock_vars, &self.elapsed_vars)
            {
                self.wall_clock_perf = Some(assert_label);
            }
            self.assertions.push(AssertionKind::Other);
            walk::walk_call_expression(self, call);
            return;
        }

        if is_should_call(call)
            || is_custom_assertion_helper_call(call)
            || is_same_file_helper_call(call, self.assertion_helpers)
            || is_context_method_call(call, self.context_param.as_deref())
            || is_imported_assertion_call(call, self.assert_imports)
        {
            self.assertions.push(AssertionKind::Other);
        }

        walk::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(
        &mut self,
        member: &oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        if member.property.name == "should" {
            self.assertions.push(AssertionKind::Other);
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_expression_statement(&mut self, stmt: &oxc_ast::ast::ExpressionStatement<'a>) {
        if is_property_assertion(&stmt.expression) {
            self.assertions.push(AssertionKind::Other);
        }
        walk::walk_expression_statement(self, stmt);
    }

    /// An arrow with an expression body has no expression statement:
    /// `() => expect(flag).to.be.true`.
    fn visit_arrow_function_body(&mut self, body: &ArrowFunctionBody<'a>) {
        if body.as_expression().is_some_and(is_property_assertion) {
            self.assertions.push(AssertionKind::Other);
        }
        walk::walk_arrow_function_body(self, body);
    }
}

struct ParsedExpect<'a> {
    matcher: &'a str,
    negated: bool,
    subject: Option<&'a Expression<'a>>,
}

fn parse_expect_call<'a>(call: &'a CallExpression<'a>) -> Option<ParsedExpect<'a>> {
    let Expression::StaticMemberExpression(outer_member) = call.callee.without_parentheses() else {
        return None;
    };
    let matcher = outer_member.property.name.as_str();
    let mut negated = false;
    let mut current = outer_member.object.without_parentheses();

    loop {
        match current {
            Expression::StaticMemberExpression(member) => {
                if member.property.name == "not" {
                    negated = !negated;
                }
                current = member.object.without_parentheses();
            }
            Expression::CallExpression(root_call) => {
                if is_expect_root_callee(&root_call.callee) {
                    let subject = root_call
                        .arguments
                        .first()
                        .and_then(Argument::as_expression);
                    return Some(ParsedExpect {
                        matcher,
                        negated,
                        subject,
                    });
                }
                return None;
            }
            _ => return None,
        }
    }
}

fn is_expect_root_callee(callee: &Expression<'_>) -> bool {
    match callee.without_parentheses() {
        Expression::Identifier(id) => id.name == "expect",
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(object) = member.object.without_parentheses() else {
                return false;
            };
            match member.property.name.as_str() {
                // `expect.element(locator)` is the Vitest Browser entry point.
                "soft" | "poll" | "element" => object.name == "expect",
                "expect" => object.name == "chai",
                _ => false,
            }
        }
        _ => false,
    }
}

/// A call through an `assert` object: `assert(x)`, `assert.equal(..)`,
/// `chai.assert.equal(..)` or `t.assert.ok(..)`.
fn is_assert_call(call: &CallExpression<'_>) -> bool {
    let Some(chain) = collect_member_chain(&call.callee) else {
        return false;
    };
    chain.contains(&"assert")
}

/// A method call on the test context parameter, such as `t.is(a, b)` or
/// `t.deepEqual(a, b)`. The rule cannot tell an assertion method of the
/// context from another method, so each call counts as an assertion.
fn is_context_method_call(call: &CallExpression<'_>, context_param: Option<&str>) -> bool {
    let Some(context) = context_param else {
        return false;
    };
    collect_member_chain(&call.callee).is_some_and(|chain| {
        chain.len() >= 2
            && chain[0] == context
            && !CONTEXT_NON_ASSERTION_MEMBERS.contains(&chain[1])
    })
}

/// Members of a test context that do not assert: subtests, hooks, mocks,
/// logging and run control in `node:test` and other runners.
const CONTEXT_NON_ASSERTION_MEMBERS: &[&str] = &[
    "test",
    "skip",
    "todo",
    "mock",
    "diagnostic",
    "before",
    "after",
    "beforeEach",
    "afterEach",
    "runOnly",
    "plan",
    "timeout",
    "teardown",
    "log",
    "signal",
];

/// A call of a binding that the file imports from an assertion module, see
/// [`assertion_import_names`]: `strictEqual(a, b)` or `check.equal(a, b)`.
fn is_imported_assertion_call(
    call: &CallExpression<'_>,
    assert_imports: &FxHashSet<String>,
) -> bool {
    collect_member_chain(&call.callee)
        .and_then(|chain| chain.first().copied())
        .is_some_and(|root| assert_imports.contains(root))
}

/// A property chain on an `expect(..)` call that asserts when it is read, as
/// in chai: `expect(flag).to.be.true;`.
fn is_property_assertion(expr: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = expr.without_parentheses() else {
        return false;
    };
    let mut current = member.object.without_parentheses();
    loop {
        match current {
            Expression::StaticMemberExpression(inner) => {
                current = inner.object.without_parentheses();
            }
            Expression::CallExpression(root) => {
                return is_expect_root_callee(&root.callee) && !is_matcher_only_root(&root.callee);
            }
            _ => return false,
        }
    }
}

/// `expect.poll(..)` and `expect.element(..)` assert only through a called
/// matcher. A property read such as `expect.element(el).toBeVisible;` does
/// not assert.
fn is_matcher_only_root(callee: &Expression<'_>) -> bool {
    matches!(
        callee.without_parentheses(),
        Expression::StaticMemberExpression(member)
            if matches!(member.property.name.as_str(), "poll" | "element")
    )
}

fn is_should_call(call: &CallExpression<'_>) -> bool {
    member_chain_has_should(&call.callee)
}

fn member_chain_has_should(expr: &Expression<'_>) -> bool {
    let mut current = expr.without_parentheses();
    while let Expression::StaticMemberExpression(member) = current {
        if member.property.name == "should" {
            return true;
        }
        current = member.object.without_parentheses();
    }
    false
}

fn is_custom_assertion_helper_call(call: &CallExpression<'_>) -> bool {
    let Some(name) = last_callee_name(&call.callee) else {
        return false;
    };
    if name == "expect" || name == "assert" {
        return false;
    }
    if matches!(name, "assertions" | "hasAssertions") {
        return false;
    }
    name.starts_with("expect") || name.starts_with("assert")
}

fn is_same_file_helper_call(call: &CallExpression<'_>, helpers: &FxHashSet<String>) -> bool {
    let Expression::Identifier(id) = call.callee.without_parentheses() else {
        return false;
    };
    helpers.contains(id.name.as_str())
}

fn last_callee_name<'a>(callee: &'a Expression<'a>) -> Option<&'a str> {
    match callee.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
}

fn is_smoke_matcher(matcher: &str, negated: bool) -> bool {
    if negated {
        matches!(
            matcher,
            "toThrow" | "toThrowError" | "toBeUndefined" | "toBeNull"
        )
    } else {
        matches!(matcher, "toBeDefined" | "toBeTruthy")
    }
}

fn is_mock_call_matcher(matcher: &str) -> bool {
    matches!(
        matcher,
        "toHaveBeenCalled"
            | "toHaveBeenCalledTimes"
            | "toHaveBeenCalledWith"
            | "toHaveBeenLastCalledWith"
            | "toHaveBeenNthCalledWith"
            | "toBeCalled"
            | "toBeCalledTimes"
            | "toBeCalledWith"
            | "lastCalledWith"
            | "nthCalledWith"
    )
}

fn is_ordering_matcher(matcher: &str) -> bool {
    matches!(
        matcher,
        "toBeLessThan" | "toBeLessThanOrEqual" | "toBeGreaterThan" | "toBeGreaterThanOrEqual"
    )
}

fn is_timer_advance_name(name: &str) -> bool {
    matches!(
        name,
        "advanceTimersByTime"
            | "advanceTimersByTimeAsync"
            | "advanceTimersToNextTimer"
            | "advanceTimersToNextTimerAsync"
            | "runAllTimers"
            | "runAllTimersAsync"
            | "runOnlyPendingTimers"
            | "tick"
    )
}

fn evaluate_smoke(assertions: &[AssertionKind]) -> Option<String> {
    if assertions.is_empty() {
        return Some("no assertion".to_string());
    }
    let mut matchers = Vec::new();
    for assertion in assertions {
        let AssertionKind::Expect {
            matcher, negated, ..
        } = assertion
        else {
            return None;
        };
        if !is_smoke_matcher(matcher, *negated) {
            return None;
        }
        let label = if *negated {
            format!("not.{matcher}")
        } else {
            matcher.clone()
        };
        matchers.push(label);
    }
    matchers.sort();
    matchers.dedup();
    Some(format!("only {}", matchers.join(", ")))
}

fn evaluate_mock_call_mirror(assertions: &[AssertionKind]) -> Option<String> {
    if assertions.is_empty() {
        return None;
    }
    let mut matchers = Vec::new();
    for assertion in assertions {
        let AssertionKind::Expect {
            matcher,
            negated,
            subject_is_callback_double,
        } = assertion
        else {
            return None;
        };
        if !is_mock_call_matcher(matcher) || *subject_is_callback_double {
            return None;
        }
        let label = if *negated {
            format!("not.{matcher}")
        } else {
            matcher.clone()
        };
        matchers.push(label);
    }
    matchers.sort();
    matchers.dedup();
    Some(format!("only call assertions: {}", matchers.join(", ")))
}

fn detect_awaited_real_timer(expr: &Expression<'_>) -> Option<String> {
    match expr.without_parentheses() {
        Expression::NewExpression(new_expr) => {
            if is_promise_with_set_timeout(new_expr) {
                return Some("new Promise(setTimeout)".to_string());
            }
            None
        }
        Expression::CallExpression(call) => {
            let chain = collect_member_chain(&call.callee)?;
            match chain.as_slice() {
                ["sleep"] => Some("sleep".to_string()),
                ["delay"] => Some("delay".to_string()),
                ["setTimeout"] => Some("setTimeout".to_string()),
                ["wait"] => {
                    let first = call
                        .arguments
                        .first()?
                        .as_expression()?
                        .without_parentheses();
                    if matches!(
                        first,
                        Expression::NumericLiteral(_) | Expression::Identifier(_)
                    ) {
                        Some("wait".to_string())
                    } else {
                        None
                    }
                }
                ["scheduler", "wait"] => Some("scheduler.wait".to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_promise_with_set_timeout(new_expr: &NewExpression<'_>) -> bool {
    let Expression::Identifier(id) = new_expr.callee.without_parentheses() else {
        return false;
    };
    if id.name != "Promise" {
        return false;
    }
    let Some(first) = new_expr.arguments.first().and_then(Argument::as_expression) else {
        return false;
    };
    let mut finder = SetTimeoutFinder { found: false };
    finder.visit_expression(first);
    finder.found
}

struct SetTimeoutFinder {
    found: bool,
}

impl<'a> Visit<'a> for SetTimeoutFinder {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.found {
            return;
        }
        if last_callee_name(&call.callee) == Some("setTimeout") {
            self.found = true;
            return;
        }
        walk::walk_call_expression(self, call);
    }
}

fn detect_direct_real_timer_call(call: &CallExpression<'_>, source: &str) -> Option<String> {
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return None;
    };
    let prop = member.property.name.as_str();
    if prop == "waitForTimeout" {
        let span = call.callee.span();
        let text = source
            .get(span.start as usize..span.end as usize)
            .unwrap_or("waitForTimeout");
        // The callee can span lines (`page\n  .waitForTimeout`). Evidence is
        // one line in every output format.
        return Some(text.split_whitespace().collect());
    }
    if prop == "wait"
        && matches!(
            member.object.without_parentheses(),
            Expression::Identifier(id) if id.name == "cy"
        )
        && call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(|e| matches!(e.without_parentheses(), Expression::NumericLiteral(_)))
    {
        return Some("cy.wait".to_string());
    }
    None
}

fn is_clock_read(expr: &Expression<'_>, clock_vars: &FxHashSet<String>) -> bool {
    match expr.without_parentheses() {
        Expression::Identifier(id) => clock_vars.contains(id.name.as_str()),
        Expression::CallExpression(call) => {
            if let Some(chain) = collect_member_chain(&call.callee) {
                return matches!(
                    chain.as_slice(),
                    ["performance" | "Date", "now"]
                        | ["process", "hrtime"]
                        | ["process", "hrtime", "bigint"]
                );
            }
            if let Expression::StaticMemberExpression(member) = call.callee.without_parentheses()
                && member.property.name == "getTime"
                && let Expression::NewExpression(new_expr) = member.object.without_parentheses()
                && is_current_date(new_expr)
            {
                return true;
            }
            false
        }
        Expression::UnaryExpression(unary)
            if matches!(unary.operator, UnaryOperator::UnaryPlus) =>
        {
            matches!(
                unary.argument.without_parentheses(),
                Expression::NewExpression(new_expr) if is_current_date(new_expr)
            )
        }
        _ => false,
    }
}

/// `new Date()` with no argument: a read of the current time. A date with an
/// argument is a constant.
fn is_current_date(new_expr: &NewExpression<'_>) -> bool {
    new_expr.arguments.is_empty()
        && matches!(
            new_expr.callee.without_parentheses(),
            Expression::Identifier(id) if id.name == "Date"
        )
}

fn is_elapsed_subtraction(expr: &Expression<'_>, clock_vars: &FxHashSet<String>) -> bool {
    let Expression::BinaryExpression(bin) = expr.without_parentheses() else {
        return false;
    };
    bin.operator == BinaryOperator::Subtraction
        && (is_clock_read(&bin.left, clock_vars) || is_clock_read(&bin.right, clock_vars))
}

fn is_time_difference(
    expr: &Expression<'_>,
    clock_vars: &FxHashSet<String>,
    elapsed_vars: &FxHashSet<String>,
) -> bool {
    match expr.without_parentheses() {
        Expression::Identifier(id) => elapsed_vars.contains(id.name.as_str()),
        other => is_elapsed_subtraction(other, clock_vars),
    }
}

fn detect_assert_wall_clock(
    call: &CallExpression<'_>,
    clock_vars: &FxHashSet<String>,
    elapsed_vars: &FxHashSet<String>,
) -> Option<String> {
    let chain = collect_member_chain(&call.callee)?;
    let label = match chain.as_slice() {
        ["assert"] => "assert",
        ["assert", "ok"] => "assert.ok",
        _ => return None,
    };
    let first = call
        .arguments
        .first()?
        .as_expression()?
        .without_parentheses();
    let Expression::BinaryExpression(bin) = first else {
        return None;
    };
    let is_ordering = matches!(
        bin.operator,
        BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
    );
    if is_ordering
        && (is_time_difference(&bin.left, clock_vars, elapsed_vars)
            || is_time_difference(&bin.right, clock_vars, elapsed_vars))
    {
        return Some(label.to_string());
    }
    None
}

/// Normalize a `.each` array row for comparison: drop comments and the
/// whitespace between tokens, and keep string, template and regular
/// expression literals as written, because whitespace inside them is
/// significant.
fn normalize_table_row(
    source: &str,
    row: &ArrayExpressionElement<'_>,
    comments: &[(u32, u32)],
) -> String {
    let span = row.span();
    let mut literals = LiteralSpans(Vec::new());
    literals.visit_array_expression_element(row);
    let mut verbatim = literals.0;
    verbatim.sort_unstable();
    let skipped: Vec<(u32, u32)> = comments
        .iter()
        .copied()
        .filter(|&(start, end)| start >= span.start && end <= span.end)
        .collect();

    let mut out = String::with_capacity((span.end - span.start) as usize);
    let mut pos = span.start;
    let mut next_literal = verbatim.iter().peekable();
    let mut next_comment = skipped.iter().peekable();
    while pos < span.end {
        while next_literal.next_if(|&&(_, end)| end <= pos).is_some() {}
        while next_comment.next_if(|&&(_, end)| end <= pos).is_some() {}
        if let Some(&&(start, end)) = next_literal.peek()
            && start == pos
        {
            out.push_str(source.get(start as usize..end as usize).unwrap_or_default());
            pos = end;
            continue;
        }
        if let Some(&&(start, end)) = next_comment.peek()
            && start == pos
        {
            pos = end;
            continue;
        }
        let Some(ch) = source
            .get(pos as usize..)
            .and_then(|rest| rest.chars().next())
        else {
            break;
        };
        if !ch.is_whitespace() {
            out.push(ch);
        }
        pos += ch.len_utf8() as u32;
    }
    out
}

/// The spans of the outermost string, template and regular expression
/// literals.
struct LiteralSpans(Vec<(u32, u32)>);

impl<'a> Visit<'a> for LiteralSpans {
    fn visit_string_literal(&mut self, literal: &oxc_ast::ast::StringLiteral<'a>) {
        self.0.push((literal.span.start, literal.span.end));
    }

    fn visit_template_literal(&mut self, literal: &oxc_ast::ast::TemplateLiteral<'a>) {
        self.0.push((literal.span.start, literal.span.end));
    }

    fn visit_reg_exp_literal(&mut self, literal: &oxc_ast::ast::RegExpLiteral<'a>) {
        self.0.push((literal.span.start, literal.span.end));
    }
}

#[cfg(test)]
#[path = "low_signal_test_classifier_tests.rs"]
mod tests;
