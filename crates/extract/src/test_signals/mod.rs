//! Pure syntactic classifier for the `low-signal-test` rule (issue #6089).

use crate::JsText;
use fallow_types::extract::{TestSignal, TestSignalFacts, byte_offset_to_line_col};
use fallow_types::results::LowSignalTestCategory;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, AwaitExpression, BinaryOperator,
    BindingPattern, CallExpression, Expression, FunctionBody, NewExpression, ObjectPropertyKind,
    Program, Statement, UnaryOperator, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use doubles::{double_factory_names, is_function_double, received_in_body, received_in_program};
use integrity::{
    AssertionKind, LoopAssertionTracker, assertion_import_names, body_shadows_expect,
    deleted_element_target, detect_discarded_return_expr, detect_discarded_statement_result,
    evaluate_mock_call_mirror, evaluate_smoke, file_has_type_assertion_imports, is_assert_call,
    is_assertion_count_guard, is_context_method_call, is_custom_assertion_helper_call,
    is_empty_callback_body, is_expect_root_callee, is_fixed_non_empty_for_loop,
    is_imported_assertion_call, is_known_non_empty_iterable, is_non_empty_array_literal,
    is_potentially_empty_for_each, is_property_assertion, is_same_file_helper_call, is_should_call,
    length_assignment_target, member_chain_has_should, mutated_collection_target,
    non_empty_guard_target, parse_expect_call, program_shadows_expect,
    top_level_non_empty_array_vars, uses_vitest_expect,
};
use queries::{
    QueryBindings, TestingLibraryImports, collect_file_query_bindings, is_throwing_query_call,
};

use inactive::{branch_placeholder, declared_test_functions, skips_its_tests, uses_other_runner};
use names::{NameTree, Rows, TitleText};

/// One match, before the names of all tests in the file are known.
struct PendingSignal {
    signal: TestSignal,
    /// Byte offset of the test or suite call of the match.
    call_start: u32,
    /// The match is on a row of a `describe.each` table.
    suite_table: bool,
}

/// One category that a test matches, see [`TestSignal`].
struct CategoryMatch {
    category: LowSignalTestCategory,
    covered_by: Option<LowSignalTestCategory>,
    evidence: String,
}

/// The functions that declare a test or a suite. Every match comes from a
/// call that starts with one of these names.
const TEST_ROOTS: [&str; 6] = ["it", "test", "specify", "describe", "context", "suite"];

/// Whether a file declares or references one of the [`TEST_ROOTS`]. For
/// other files [`collect`] gives `None`, so they need no walk.
pub fn uses_test_roots(scoping: &oxc_semantic::Scoping) -> bool {
    scoping
        .root_unresolved_references()
        .keys()
        .any(|name| TEST_ROOTS.contains(&name.as_str()))
        || scoping
            .symbol_names()
            .any(|name| TEST_ROOTS.contains(&name))
}

/// Collect the low-signal test cases of `program` for every category.
///
/// `source` must not start with a byte order mark, because the reported
/// columns do not count it.
pub fn collect(
    program: &Program<'_>,
    source: &str,
    line_offsets: &[u32],
) -> Option<Box<TestSignalFacts>> {
    let mut file_facts = collect_file_facts(program);
    file_facts.comments = program
        .comments
        .iter()
        .map(|comment| (comment.span.start, comment.span.end))
        .collect();
    file_facts.type_assertion_comments = program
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
        line_offsets,
        file_facts,
        suite_titles: Vec::new(),
        context_params: Vec::new(),
        pending: Vec::new(),
        first_active_test: None,
        names: NameTree::new(),
        skipped_depth: 0,
        uncertain_depth: 0,
        placeholders: FxHashSet::default(),
    };
    collector.skipped_depth = u32::from(collector.skips_its_tests(&program.body));
    collector.visit_program(program);
    if collector.pending.is_empty() && collector.first_active_test.is_none() {
        return None;
    }
    let names = collector.names.assign();
    let signals = collector
        .pending
        .into_iter()
        .map(|pending| {
            let mut signal = pending.signal;
            signal.test_name = match signal.table_row {
                Some(_) if pending.suite_table => None,
                Some(row) => names.row(pending.call_start, row),
                None => names.whole_test(pending.call_start),
            };
            signal
        })
        .collect();
    let has_type_assertions = collector
        .file_facts
        .flags
        .contains(FileFactFlags::HAS_TYPE_ASSERTIONS)
        || !collector.file_facts.type_assertion_comments.is_empty();
    Some(Box::new(TestSignalFacts {
        signals,
        first_active_test: collector.first_active_test,
        has_opaque_load: collector
            .file_facts
            .flags
            .contains(FileFactFlags::HAS_OPAQUE_LOAD),
        has_type_assertions,
    }))
}

fallow_types::flag_set! {
    struct FileFactFlags {
        USES_FAKE_TIMERS,
        USES_SET_SYSTEM_TIME,
        HAS_OPAQUE_LOAD,
        HAS_TYPE_ASSERTIONS,
        SHADOWS_EXPECT,
        /// The file imports from a runner in which a bare `test.skip()` does
        /// not skip the other tests.
        USES_OTHER_RUNNER,
        USES_VITEST_EXPECT,
    }
}

fallow_types::flag_set! {
    struct BodyFlags {
        HAS_SUBTESTS,
        ADVANCES_TIMERS,
        EXPECT_SHADOWED,
        EXPECT_TRACKS_PROMISES,
    }
}

struct FileFacts {
    flags: FileFactFlags,
    /// Functions with the name of a test function that the file declares.
    own_test_functions: FxHashSet<String>,
    assertion_helpers: FxHashSet<String>,
    /// Names that the file binds to a function double of its own, see
    /// [`is_function_double`].
    callback_doubles: FxHashSet<String>,
    /// Same-file functions that return a function double, see
    /// [`double_factory_names`].
    double_factories: FxHashSet<String>,
    /// Names that some code in the file receives outside the tests, see
    /// [`received_in_program`].
    received: FxHashSet<String>,
    /// Local names that the file imports from an assertion module, see
    /// [`assertion_import_names`].
    assert_imports: FxHashSet<String>,
    /// Local names imported specifically as `rejects` or `doesNotReject` from
    /// an assertion module (including aliases such as `rejects as check`),
    /// mapped to their canonical imported name.
    async_assert_imports: FxHashMap<String, String>,
    /// Top-level variables initialized with statically non-empty array literals.
    non_empty_array_vars: FxHashSet<String>,
    /// File-level Testing Library imports for throwing query resolution.
    tl_imports: TestingLibraryImports,
    /// File-, suite-, and hook-scoped Testing Library query bindings.
    file_query_bindings: QueryBindings,
    /// The spans of all comments, as `(start, end)`.
    comments: Vec<(u32, u32)>,
    /// Start offsets of the `@ts-expect-error` comments. A type test asserts
    /// with such a comment: the type check fails when the error goes away.
    type_assertion_comments: Vec<u32>,
}

fn collect_file_facts(program: &Program<'_>) -> FileFacts {
    let (assert_imports, async_assert_imports) = assertion_import_names(program);
    let non_empty_array_vars = top_level_non_empty_array_vars(program);
    let has_type_assertions = file_has_type_assertion_imports(program);
    let file_shadows_expect = program_shadows_expect(program);
    let tl_imports = TestingLibraryImports::from_program(program);
    let file_query_bindings = collect_file_query_bindings(program, &tl_imports);
    let double_factories = double_factory_names(program);
    let mut scanner = FileFactScanner {
        uses_fake_timers: false,
        uses_set_system_time: false,
        opaque_load_count: 0,
        assertion_helpers: FxHashSet::default(),
        callback_doubles: FxHashSet::default(),
        assert_imports: &assert_imports,
        tl_imports: &tl_imports,
        file_query_bindings: &file_query_bindings,
        double_factories: &double_factories,
    };
    scanner.visit_program(program);
    let received = received_in_program(program);
    let mut flags = FileFactFlags::default();
    if scanner.uses_fake_timers {
        flags.insert(FileFactFlags::USES_FAKE_TIMERS);
    }
    if scanner.uses_set_system_time {
        flags.insert(FileFactFlags::USES_SET_SYSTEM_TIME);
    }
    if scanner.opaque_load_count > 0 {
        flags.insert(FileFactFlags::HAS_OPAQUE_LOAD);
    }
    if has_type_assertions {
        flags.insert(FileFactFlags::HAS_TYPE_ASSERTIONS);
    }
    if file_shadows_expect {
        flags.insert(FileFactFlags::SHADOWS_EXPECT);
    }
    if uses_vitest_expect(program) {
        flags.insert(FileFactFlags::USES_VITEST_EXPECT);
    }
    if uses_other_runner(program) {
        flags.insert(FileFactFlags::USES_OTHER_RUNNER);
    }
    FileFacts {
        flags,
        own_test_functions: declared_test_functions(program),
        assertion_helpers: scanner.assertion_helpers,
        callback_doubles: scanner.callback_doubles,
        double_factories,
        received,
        assert_imports,
        async_assert_imports,
        non_empty_array_vars,
        tl_imports,
        file_query_bindings,
        comments: Vec::new(),
        type_assertion_comments: Vec::new(),
    }
}

struct FileFactScanner<'f> {
    uses_fake_timers: bool,
    uses_set_system_time: bool,
    opaque_load_count: u32,
    assertion_helpers: FxHashSet<String>,
    callback_doubles: FxHashSet<String>,
    assert_imports: &'f FxHashSet<String>,
    tl_imports: &'f TestingLibraryImports,
    file_query_bindings: &'f QueryBindings,
    double_factories: &'f FxHashSet<String>,
}

impl<'a> Visit<'a> for FileFactScanner<'_> {
    fn visit_import_expression(&mut self, expr: &oxc_ast::ast::ImportExpression<'a>) {
        if !matches!(
            expr.source.without_parentheses(),
            Expression::StringLiteral(_)
        ) {
            self.opaque_load_count = self.opaque_load_count.saturating_add(1);
        }
        walk::walk_import_expression(self, expr);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(
            call.callee.without_parentheses(),
            Expression::Identifier(id) if id.name == "require"
        ) && call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .is_some_and(|arg| !matches!(arg.without_parentheses(), Expression::StringLiteral(_)))
        {
            self.opaque_load_count = self.opaque_load_count.saturating_add(1);
        }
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
            && callback_has_direct_assertion(
                CallbackBody::Function(body),
                Some(&func.params),
                self.assert_imports,
                self.tl_imports,
                self.file_query_bindings,
            )
        {
            self.assertion_helpers.insert(id.name.to_string());
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &oxc_ast::ast::VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && let Some(init) = &decl.init
        {
            if expr_function_has_direct_assertion(
                init,
                self.assert_imports,
                self.tl_imports,
                self.file_query_bindings,
            ) {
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

impl<'b, 'a> CallbackBody<'b, 'a> {
    /// The statements of the body. Empty for an arrow function that returns
    /// an expression.
    fn statements(self) -> &'b [Statement<'a>] {
        match self {
            Self::Function(body) => &body.statements,
            Self::Arrow(ArrowFunctionBody::FunctionBody(body)) => &body.statements,
            Self::Arrow(_) => &[],
        }
    }
}

fn expr_function_has_direct_assertion(
    expr: &Expression<'_>,
    assert_imports: &FxHashSet<String>,
    tl_imports: &TestingLibraryImports,
    file_query_bindings: &QueryBindings,
) -> bool {
    match expr.without_parentheses() {
        Expression::ArrowFunctionExpression(arrow) => callback_has_direct_assertion(
            CallbackBody::Arrow(&arrow.body),
            Some(&arrow.params),
            assert_imports,
            tl_imports,
            file_query_bindings,
        ),
        Expression::FunctionExpression(func) => func.body.as_deref().is_some_and(|b| {
            callback_has_direct_assertion(
                CallbackBody::Function(b),
                Some(&func.params),
                assert_imports,
                tl_imports,
                file_query_bindings,
            )
        }),
        _ => false,
    }
}

fn callback_has_direct_assertion(
    body: CallbackBody<'_, '_>,
    params: Option<&oxc_ast::ast::FormalParameters<'_>>,
    assert_imports: &FxHashSet<String>,
    tl_imports: &TestingLibraryImports,
    file_query_bindings: &QueryBindings,
) -> bool {
    let mut local_query_bindings = QueryBindings::default();
    if let Some(params) = params {
        local_query_bindings.record_params(params);
    }
    let mut finder = DirectAssertionFinder {
        found: false,
        assert_imports,
        tl_imports,
        file_query_bindings,
        local_query_bindings,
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
    tl_imports: &'f TestingLibraryImports,
    file_query_bindings: &'f QueryBindings,
    local_query_bindings: QueryBindings,
}

impl<'a> Visit<'a> for DirectAssertionFinder<'_> {
    fn visit_variable_declarator(&mut self, decl: &oxc_ast::ast::VariableDeclarator<'a>) {
        self.local_query_bindings.record_declarator(
            decl,
            self.tl_imports,
            Some(self.file_query_bindings),
        );
        walk::walk_variable_declarator(self, decl);
    }

    fn visit_assignment_expression(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'a>) {
        self.local_query_bindings
            .record_assignment(assign, self.tl_imports);
        walk::walk_assignment_expression(self, assign);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.found {
            return;
        }
        if parse_expect_call(call).is_some()
            || is_assert_call(call)
            || is_should_call(call)
            || is_custom_assertion_helper_call(call)
            || is_imported_assertion_call(call, self.assert_imports)
            || is_throwing_query_call(
                call,
                self.tl_imports,
                &self.local_query_bindings,
                Some(self.file_query_bindings),
            )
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

/// The `.each` table of a test or suite call.
#[derive(Clone, Copy)]
enum Each<'b, 'a> {
    /// A plain call.
    No,
    /// `.each` over an array literal.
    Table(&'b oxc_ast::ast::ArrayExpression<'a>),
    /// `.each` over another expression.
    Opaque,
}

impl<'b, 'a> Each<'b, 'a> {
    const fn table(self) -> Option<&'b oxc_ast::ast::ArrayExpression<'a>> {
        match self {
            Self::Table(table) => Some(table),
            Self::No | Self::Opaque => None,
        }
    }

    /// The number of tests or suites that the call registers. The runner
    /// skips the holes of a table, and a spread row has an unknown length.
    fn rows(self) -> Rows {
        match self {
            Self::No => Rows::One,
            Self::Opaque => Rows::Unknown,
            Self::Table(table) => {
                let mut rows = 0u32;
                for elem in &table.elements {
                    match elem {
                        ArrayExpressionElement::Elision(_) => {}
                        ArrayExpressionElement::SpreadElement(_) => return Rows::Unknown,
                        _ => rows += 1,
                    }
                }
                Rows::Table(rows)
            }
        }
    }
}

enum TestOrSuiteKind<'b, 'a> {
    Suite { each: Each<'b, 'a> },
    Test { each: Each<'b, 'a> },
    Skipped { is_suite: bool, each: Each<'b, 'a> },
    Hook,
}

fn classify_call_kind<'b, 'a>(call: &'b CallExpression<'a>) -> Option<TestOrSuiteKind<'b, 'a>> {
    let kind = classify_call_kind_by_callee(call)?;
    match kind {
        TestOrSuiteKind::Test { each } if has_skip_option(call) => Some(TestOrSuiteKind::Skipped {
            is_suite: false,
            each,
        }),
        TestOrSuiteKind::Suite { each } if has_skip_option(call) => {
            Some(TestOrSuiteKind::Skipped {
                is_suite: true,
                each,
            })
        }
        kind => Some(kind),
    }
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
    let (chain, each) = extract_callee_chain_and_each(call)?;
    let root = *chain.first()?;

    if matches!(root, "beforeEach" | "afterEach" | "beforeAll" | "afterAll") && chain.len() == 1 {
        return Some(TestOrSuiteKind::Hook);
    }

    if matches!(
        root,
        "xdescribe" | "xcontext" | "xsuite" | "xit" | "xtest" | "xspecify"
    ) {
        return Some(TestOrSuiteKind::Skipped {
            is_suite: matches!(root, "xdescribe" | "xcontext" | "xsuite"),
            each,
        });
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
            return Some(TestOrSuiteKind::Skipped {
                is_suite: matches!(root, "describe" | "context" | "suite"),
                each,
            });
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
            return Some(TestOrSuiteKind::Suite { each });
        }
        return None;
    }

    if matches!(root, "describe" | "context" | "suite") {
        if modifiers
            .iter()
            .all(|m| matches!(*m, "only" | "concurrent" | "sequential" | "shuffle"))
        {
            return Some(TestOrSuiteKind::Suite { each });
        }
        return None;
    }

    if matches!(root, "it" | "test" | "specify") {
        if modifiers.iter().all(|m| {
            matches!(
                *m,
                "only" | "concurrent" | "sequential" | "fails" | "failing"
            )
        }) {
            return Some(TestOrSuiteKind::Test { each });
        }
        return None;
    }

    None
}

fn extract_callee_chain_and_each<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<(Vec<&'b str>, Each<'b, 'a>)> {
    if let Expression::CallExpression(inner) = call.callee.without_parentheses() {
        let mut inner_chain = collect_member_chain(&inner.callee)?;
        if inner_chain.last() == Some(&"each") {
            inner_chain.pop();
            let each = match inner.arguments.first() {
                Some(Argument::ArrayExpression(arr)) => Each::Table(arr.as_ref()),
                _ => Each::Opaque,
            };
            return Some((inner_chain, each));
        }
        return None;
    }
    let chain = collect_member_chain(&call.callee)?;
    Some((chain, Each::No))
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

/// The title of a test or suite call for its test name. A template literal
/// with expressions gives its source text.
/// The runner replaces a lone UTF-16 surrogate with U+FFFD.
fn title_text(call: &CallExpression<'_>, source: &str) -> TitleText {
    match call
        .arguments
        .first()
        .and_then(Argument::as_expression)
        .map(Expression::without_parentheses)
    {
        Some(Expression::StringLiteral(literal)) => TitleText::Literal(well_formed(literal.value)),
        Some(Expression::TemplateLiteral(template)) if template.expressions.is_empty() => {
            template.quasis.first().map_or(TitleText::Unknown, |quasi| {
                TitleText::Literal(
                    quasi
                        .value
                        .cooked
                        .map_or_else(|| quasi.value.raw.to_string(), well_formed),
                )
            })
        }
        Some(Expression::TemplateLiteral(template)) => source
            .get(template.span.start as usize + 1..template.span.end as usize - 1)
            .map_or(TitleText::Unknown, |text| {
                TitleText::Source(text.to_owned())
            }),
        _ => TitleText::Unknown,
    }
}

/// The text of a string value, with U+FFFD for each lone surrogate, as
/// `String.prototype.toWellFormed` gives it.
fn well_formed(value: oxc_str::JSStr<'_>) -> String {
    if value.has_lone_surrogate() {
        String::from_utf16_lossy(&value.encode_utf16().collect::<Vec<u16>>())
    } else {
        value.text().into_owned()
    }
}

fn extract_callback<'b, 'a>(call: &'b CallExpression<'a>) -> Option<CallbackBody<'b, 'a>> {
    extract_callback_with_context(call).map(|(body, _, _)| body)
}

/// The callback of a test or suite call, its formal parameters, and the name
/// of its first parameter when that parameter is a plain identifier. Test
/// runners such as `node:test` pass a context object there that carries the
/// assertions (`t.assert.equal`, `t.is`).
fn extract_callback_with_context<'b, 'a>(
    call: &'b CallExpression<'a>,
) -> Option<(
    CallbackBody<'b, 'a>,
    &'b oxc_ast::ast::FormalParameters<'a>,
    Option<&'b str>,
)> {
    for arg in call.arguments.iter().rev() {
        let Some(expr) = arg.as_expression() else {
            continue;
        };
        match expr.without_parentheses() {
            Expression::ArrowFunctionExpression(arrow) => {
                let context = first_param_name(&arrow.params);
                return Some((CallbackBody::Arrow(&arrow.body), &arrow.params, context));
            }
            Expression::FunctionExpression(func) => {
                let context = first_param_name(&func.params);
                return func
                    .body
                    .as_deref()
                    .map(|body| (CallbackBody::Function(body), func.params.as_ref(), context));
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
    file_facts: FileFacts,
    suite_titles: Vec<Option<String>>,
    /// The context parameters of the enclosing `node:test` tests, whose
    /// `t.test(..)` calls are subtests.
    context_params: Vec<String>,
    pending: Vec<PendingSignal>,
    /// First active test call site in the file.
    first_active_test: Option<(u32, u32)>,
    /// The declared tests and suites, for the test names.
    names: NameTree,
    /// The depth of skipped suites around the current call. A test in a
    /// skipped suite gets a name but no finding.
    skipped_depth: u32,
    /// The depth of loops, branches, functions and callbacks of other calls
    /// around the current call. A test in them can register zero times,
    /// more than once, or out of source order.
    uncertain_depth: u32,
    /// Start offsets of the empty tests that stand in for a suite, see
    /// [`branch_placeholder`].
    placeholders: FxHashSet<u32>,
}

impl<'a> FileCollector<'a> {
    fn check_duplicate_table_rows(
        &mut self,
        table: &oxc_ast::ast::ArrayExpression<'_>,
        title_path: &[Option<String>],
        call_start: u32,
        suite_table: bool,
    ) {
        if self.skipped_depth > 0 {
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
                self.pending.push(PendingSignal {
                    signal: TestSignal {
                        line,
                        col,
                        category: LowSignalTestCategory::DuplicateTableCase,
                        covered_by: None,
                        evidence: format!("row {row_num} repeats row {first_row}"),
                        title_path: title_path.to_vec(),
                        test_name: None,
                        table_row: u32::try_from(row_num).ok(),
                    },
                    call_start,
                    suite_table,
                });
            } else {
                seen.insert(normalized, row_num);
            }
        }
    }

    /// The number of tests or suites that a call with `each` registers.
    fn rows(&self, each: Each<'_, '_>) -> Rows {
        if self.uncertain_depth > 0 {
            Rows::Unknown
        } else {
            each.rows()
        }
    }

    fn analyze_test_call(&mut self, call: &CallExpression<'a>, each: Each<'_, 'a>) {
        self.names.open(
            title_text(call, self.source),
            self.rows(each),
            call.span.start,
            false,
        );
        if self.skipped_depth == 0 {
            self.analyze_test_body(call, each);
        }
        self.names.close();
    }

    fn analyze_test_body(&mut self, call: &CallExpression<'a>, each: Each<'_, 'a>) {
        let Some((body, params, context_param)) = extract_callback_with_context(call) else {
            return;
        };
        let (line, col) = byte_offset_to_line_col(self.line_offsets, call.span.start);
        let is_placeholder = self.placeholders.contains(&call.span.start);
        if !is_placeholder {
            self.first_active_test.get_or_insert((line, col));
        }

        let title = extract_title(call);
        let mut title_path = self.suite_titles.clone();
        title_path.push(title);

        if is_placeholder {
            if let Some(table) = each.table() {
                self.check_duplicate_table_rows(table, &title_path, call.span.start, false);
            }
            return;
        }
        let is_empty_body = is_empty_callback_body(body);
        let mut analyzer = self.build_body_analyzer(body, params, context_param);
        match body {
            CallbackBody::Function(f) => analyzer.visit_function_body(f),
            CallbackBody::Arrow(a) => {
                if let Some(expr) = a.as_expression() {
                    analyzer.discarded_result = detect_discarded_return_expr(
                        expr,
                        analyzer.flags.contains(BodyFlags::EXPECT_SHADOWED),
                    );
                }
                analyzer.visit_arrow_function_body(a);
            }
        }
        if self
            .file_facts
            .type_assertion_comments
            .iter()
            .any(|&start| start > call.span.start && start < call.span.end)
        {
            analyzer.push_assertion(AssertionKind::Other);
        }

        for matched in self.category_matches(analyzer, is_empty_body) {
            self.pending.push(PendingSignal {
                signal: TestSignal {
                    line,
                    col,
                    category: matched.category,
                    covered_by: matched.covered_by,
                    evidence: matched.evidence,
                    title_path: title_path.clone(),
                    test_name: None,
                    table_row: None,
                },
                call_start: call.span.start,
                suite_table: false,
            });
        }

        if let Some(table) = each.table() {
            self.check_duplicate_table_rows(table, &title_path, call.span.start, false);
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

    fn build_body_analyzer<'s>(
        &'s self,
        body: CallbackBody<'_, '_>,
        params: &oxc_ast::ast::FormalParameters<'_>,
        context_param: Option<&str>,
    ) -> TestBodyAnalyzer<'s> {
        let mut local_query_bindings = QueryBindings::default();
        local_query_bindings.record_params(params);
        let mut body_flags = BodyFlags::default();
        if self
            .file_facts
            .flags
            .contains(FileFactFlags::SHADOWS_EXPECT)
            || body_shadows_expect(body, params)
        {
            body_flags.insert(BodyFlags::EXPECT_SHADOWED);
        }
        if self
            .file_facts
            .flags
            .contains(FileFactFlags::USES_VITEST_EXPECT)
        {
            body_flags.insert(BodyFlags::EXPECT_TRACKS_PROMISES);
        }
        TestBodyAnalyzer {
            source: self.source,
            assertion_helpers: &self.file_facts.assertion_helpers,
            assert_imports: &self.file_facts.assert_imports,
            async_assert_imports: &self.file_facts.async_assert_imports,
            non_empty_array_vars: self.file_facts.non_empty_array_vars.clone(),
            flags: body_flags,
            tl_imports: &self.file_facts.tl_imports,
            file_query_bindings: &self.file_facts.file_query_bindings,
            callback_doubles: &self.file_facts.callback_doubles,
            double_factories: &self.file_facts.double_factories,
            file_received: &self.file_facts.received,
            body_received: received_in_body(body),
            context_param: context_param.map(str::to_string),
            assertions: Vec::new(),
            local_doubles: FxHashSet::default(),
            local_values: FxHashSet::default(),
            local_query_bindings,
            real_timer_wait: None,
            wall_clock_perf: None,
            clock_vars: FxHashSet::default(),
            elapsed_vars: FxHashSet::default(),
            discarded_result: None,
            loop_tracker: LoopAssertionTracker::default(),
            nested_fn_depth: 0,
            conditional_depth: 0,
        }
    }

    /// The categories that one analyzed test matches, with their evidence.
    fn category_matches(
        &self,
        analyzer: TestBodyAnalyzer<'_>,
        is_empty_body: bool,
    ) -> Vec<CategoryMatch> {
        let mut matches = Vec::new();
        let no_assertion = analyzer.assertions.is_empty();
        // A `node:test` test that only holds subtests acts as a suite.
        let acts_as_suite = no_assertion && analyzer.flags.contains(BodyFlags::HAS_SUBTESTS);
        if !acts_as_suite && let Some(evidence) = evaluate_smoke(&analyzer.assertions) {
            matches.push(CategoryMatch {
                category: LowSignalTestCategory::Smoke,
                covered_by: if !no_assertion {
                    None
                } else if is_empty_body {
                    Some(LowSignalTestCategory::EmptyTestBody)
                } else {
                    analyzer
                        .discarded_result
                        .is_some()
                        .then_some(LowSignalTestCategory::DiscardedTestResult)
                },
                evidence,
            });
        }
        let mut push = |category, evidence| {
            matches.push(CategoryMatch {
                category,
                covered_by: None,
                evidence,
            });
        };
        if let Some(evidence) = evaluate_mock_call_mirror(&analyzer.assertions) {
            push(LowSignalTestCategory::MockCallMirror, evidence);
        }
        let file_flags = self.file_facts.flags;
        let uses_fake_timers = file_flags.contains(FileFactFlags::USES_FAKE_TIMERS);
        if !uses_fake_timers
            && !analyzer.flags.contains(BodyFlags::ADVANCES_TIMERS)
            && let Some(callee) = analyzer.real_timer_wait
        {
            push(LowSignalTestCategory::RealTimerWait, callee);
        }
        if !uses_fake_timers
            && !file_flags.contains(FileFactFlags::USES_SET_SYSTEM_TIME)
            && let Some(matcher) = analyzer.wall_clock_perf
        {
            push(
                LowSignalTestCategory::WallClockPerf,
                format!("asserts elapsed time: {matcher}"),
            );
        }
        if is_empty_body {
            push(
                LowSignalTestCategory::EmptyTestBody,
                "empty test body".to_string(),
            );
        }
        if let Some(evidence) = analyzer.discarded_result {
            push(LowSignalTestCategory::DiscardedTestResult, evidence);
        }
        if let Some(evidence) = analyzer.loop_tracker.evaluate() {
            push(LowSignalTestCategory::UnguardedAssertionLoop, evidence);
        }
        matches
    }

    fn visit_suite(&mut self, call: &CallExpression<'a>, each: Each<'_, 'a>) {
        self.names.open(
            title_text(call, self.source),
            self.rows(each),
            call.span.start,
            true,
        );
        self.suite_titles.push(extract_title(call));
        if let Some(table) = each.table() {
            let title_path = self.suite_titles.clone();
            self.check_duplicate_table_rows(table, &title_path, call.span.start, true);
        }
        if let Some(body) = extract_callback(call) {
            let skipped = u32::from(self.skips_its_tests(body.statements()));
            self.skipped_depth += skipped;
            match body {
                CallbackBody::Function(f) => self.visit_function_body(f),
                CallbackBody::Arrow(a) => self.visit_arrow_function_body(a),
            }
            self.skipped_depth -= skipped;
        }
        self.suite_titles.pop();
        self.names.close();
    }

    /// Whether `call` calls a function that the file declares, not a test
    /// runner. A test of a runner has a title before its callback, so only a
    /// call that starts with a function counts.
    fn is_own_function_call(&self, call: &CallExpression<'_>) -> bool {
        matches!(
            call.callee.without_parentheses(),
            Expression::Identifier(callee)
                if self.file_facts.own_test_functions.contains(callee.name.as_str())
        ) && matches!(
            call.arguments.first(),
            Some(Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_))
        )
    }

    fn skips_its_tests(&self, statements: &[Statement<'_>]) -> bool {
        !self
            .file_facts
            .flags
            .contains(FileFactFlags::USES_OTHER_RUNNER)
            && skips_its_tests(statements)
    }

    fn is_subtest_call(&self, call: &CallExpression<'_>) -> bool {
        is_subtest_of(call, self.context_params.last().map(String::as_str))
    }
}

/// True for a call with a title that starts from a test or suite function
/// but that `classify_call_kind` does not read, for example
/// `test.skipIf(cond)("title", fn)`.
fn is_unread_test_registration(call: &CallExpression<'_>) -> bool {
    let has_title = call.arguments.first().is_some_and(|argument| {
        matches!(
            argument
                .as_expression()
                .map(Expression::without_parentheses),
            Some(Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
        )
    });
    if !has_title {
        return false;
    }
    let mut current = call.callee.without_parentheses();
    loop {
        match current {
            Expression::Identifier(id) => {
                return matches!(
                    id.name.as_str(),
                    "it" | "test"
                        | "specify"
                        | "describe"
                        | "context"
                        | "suite"
                        | "xit"
                        | "xtest"
                        | "xspecify"
                        | "xdescribe"
                        | "xcontext"
                        | "xsuite"
                );
            }
            Expression::StaticMemberExpression(member) => {
                current = member.object.without_parentheses();
            }
            Expression::CallExpression(inner) => current = inner.callee.without_parentheses(),
            Expression::TaggedTemplateExpression(tagged) => {
                current = tagged.tag.without_parentheses();
            }
            _ => return false,
        }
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

/// Visit methods that walk a node in which a test call can run zero times,
/// more than once, or later than its place in the source: a loop, a branch,
/// or a function body that is not the callback of a test or suite.
macro_rules! uncertain_walk {
    ($($visit:ident, $walk:ident, $node:ident;)*) => {
        $(
            fn $visit(&mut self, node: &oxc_ast::ast::$node<'a>) {
                self.uncertain_depth += 1;
                walk::$walk(self, node);
                self.uncertain_depth -= 1;
            }
        )*
    };
}

impl<'a> Visit<'a> for FileCollector<'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.is_subtest_call(call) {
            if has_skip_option(call) {
                self.skipped_depth += 1;
                self.analyze_test_call(call, Each::No);
                self.skipped_depth -= 1;
            } else {
                self.analyze_test_call(call, Each::No);
            }
            return;
        }
        match classify_call_kind(call) {
            Some(TestOrSuiteKind::Hook) => {}
            Some(TestOrSuiteKind::Skipped { is_suite, each }) => {
                self.skipped_depth += 1;
                if is_suite {
                    // Vitest collects the tests of a skipped suite, and
                    // `node:test` does not run the suite callback.
                    self.uncertain_depth += 1;
                    self.visit_suite(call, each);
                    self.uncertain_depth -= 1;
                } else {
                    self.analyze_test_call(call, each);
                }
                self.skipped_depth -= 1;
            }
            Some(TestOrSuiteKind::Suite { each }) => self.visit_suite(call, each),
            Some(TestOrSuiteKind::Test { each }) if !self.is_own_function_call(call) => {
                self.analyze_test_call(call, each);
            }
            Some(TestOrSuiteKind::Test { .. }) | None => {
                // A test call that the rule does not read, such as
                // `test.skipIf(cond)(title, fn)` or `test.for(rows)(title, fn)`,
                // still registers an unknown number of tests.
                if is_unread_test_registration(call) {
                    self.names.open(
                        title_text(call, self.source),
                        Rows::Unknown,
                        call.span.start,
                        false,
                    );
                    self.names.close();
                }
                // A callback of another call, such as `forEach`, can
                // register the tests in it more than once.
                self.uncertain_depth += 1;
                walk::walk_call_expression(self, call);
                self.uncertain_depth -= 1;
            }
        }
    }

    uncertain_walk! {
        visit_for_statement, walk_for_statement, ForStatement;
        visit_for_in_statement, walk_for_in_statement, ForInStatement;
        visit_for_of_statement, walk_for_of_statement, ForOfStatement;
        visit_while_statement, walk_while_statement, WhileStatement;
        visit_do_while_statement, walk_do_while_statement, DoWhileStatement;
        visit_switch_statement, walk_switch_statement, SwitchStatement;
        visit_conditional_expression, walk_conditional_expression, ConditionalExpression;
        visit_logical_expression, walk_logical_expression, LogicalExpression;
        visit_arrow_function_expression, walk_arrow_function_expression, ArrowFunctionExpression;
    }

    fn visit_if_statement(&mut self, node: &oxc_ast::ast::IfStatement<'a>) {
        self.placeholders.extend(
            std::iter::once(&node.consequent)
                .chain(&node.alternate)
                .filter_map(branch_placeholder),
        );
        self.uncertain_depth += 1;
        walk::walk_if_statement(self, node);
        self.uncertain_depth -= 1;
    }

    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        self.uncertain_depth += 1;
        walk::walk_function(self, func, flags);
        self.uncertain_depth -= 1;
    }
}

struct TestBodyAnalyzer<'a> {
    source: &'a str,
    assertion_helpers: &'a FxHashSet<String>,
    assert_imports: &'a FxHashSet<String>,
    async_assert_imports: &'a FxHashMap<String, String>,
    non_empty_array_vars: FxHashSet<String>,
    flags: BodyFlags,
    tl_imports: &'a TestingLibraryImports,
    file_query_bindings: &'a QueryBindings,
    /// File-wide names bound to a function double, see [`is_function_double`].
    callback_doubles: &'a FxHashSet<String>,
    double_factories: &'a FxHashSet<String>,
    /// Names that some code in the file receives outside the tests.
    file_received: &'a FxHashSet<String>,
    /// Names that some code in the test receives.
    body_received: FxHashSet<String>,
    /// The first parameter of the test callback, see
    /// [`extract_callback_with_context`].
    context_param: Option<String>,
    assertions: Vec<AssertionKind>,
    /// Names that the test declares as a function double.
    local_doubles: FxHashSet<String>,
    /// Names that the test declares with another value. Such a declaration
    /// shadows a file-wide callback double of the same name.
    local_values: FxHashSet<String>,
    /// Test-scoped Testing Library query bindings.
    local_query_bindings: QueryBindings,
    real_timer_wait: Option<String>,
    wall_clock_perf: Option<String>,
    clock_vars: FxHashSet<String>,
    elapsed_vars: FxHashSet<String>,
    discarded_result: Option<String>,
    loop_tracker: LoopAssertionTracker,
    nested_fn_depth: u32,
    conditional_depth: u32,
}

impl TestBodyAnalyzer<'_> {
    fn push_assertion(&mut self, kind: AssertionKind) {
        self.assertions.push(kind);
        self.loop_tracker.record_assertion();
    }

    fn walk_loop(&mut self, potentially_empty: bool, walk_fn: impl FnOnce(&mut Self)) {
        if potentially_empty {
            self.loop_tracker.enter_loop();
        }
        self.conditional_depth += 1;
        walk_fn(self);
        self.conditional_depth -= 1;
        if potentially_empty {
            self.loop_tracker.exit_loop();
        }
    }

    fn record_parsed_expect(&mut self, parsed: &integrity::ParsedExpect<'_>) {
        if self.wall_clock_perf.is_none()
            && is_ordering_matcher(parsed.matcher)
            && parsed
                .subject
                .is_some_and(|subj| is_time_difference(subj, &self.clock_vars, &self.elapsed_vars))
        {
            self.wall_clock_perf = Some(parsed.matcher.to_string());
        }
        let subject_is_callback_double =
            parsed
                .subject
                .is_some_and(|subject| match subject.get_inner_expression() {
                    Expression::Identifier(id) => self.is_callback_double_name(&id.name),
                    _ => false,
                });
        self.push_assertion(AssertionKind::Expect {
            matcher: parsed.matcher.to_string(),
            negated: parsed.negated,
            subject_is_callback_double,
        });
    }
    /// Whether `name` in the test refers to a callback double: a function
    /// double that the code receives. A declaration in the test decides
    /// first, then the file-wide bindings.
    fn is_callback_double_name(&self, name: &str) -> bool {
        if self.local_doubles.contains(name) {
            return self.body_received.contains(name);
        }
        !self.local_values.contains(name)
            && self.callback_doubles.contains(name)
            && (self.file_received.contains(name) || self.body_received.contains(name))
    }

    fn is_other_assertion_call(&self, call: &CallExpression<'_>) -> bool {
        is_should_call(call)
            || is_custom_assertion_helper_call(call)
            || is_same_file_helper_call(call, self.assertion_helpers)
            || is_context_method_call(call, self.context_param.as_deref())
            || is_imported_assertion_call(call, self.assert_imports)
            || is_throwing_query_call(
                call,
                self.tl_imports,
                &self.local_query_bindings,
                Some(self.file_query_bindings),
            )
    }
}

impl<'a> Visit<'a> for TestBodyAnalyzer<'a> {
    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            self.local_query_bindings.record_declarator(
                declarator,
                self.tl_imports,
                Some(self.file_query_bindings),
            );
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(init) = &declarator.init
            {
                if self.conditional_depth == 0
                    && self.nested_fn_depth == 0
                    && is_non_empty_array_literal(init)
                {
                    self.non_empty_array_vars.insert(id.name.to_string());
                } else {
                    self.non_empty_array_vars.remove(id.name.as_str());
                }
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

    fn visit_assignment_expression(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'a>) {
        self.local_query_bindings
            .record_assignment(assign, self.tl_imports);
        if let oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left {
            if assign.operator == oxc_ast::ast::AssignmentOperator::Assign
                && self.conditional_depth == 0
                && self.nested_fn_depth == 0
                && is_non_empty_array_literal(&assign.right)
            {
                self.non_empty_array_vars.insert(id.name.to_string());
            } else {
                self.non_empty_array_vars.remove(id.name.as_str());
            }
        } else if let Some(target) = length_assignment_target(assign) {
            self.non_empty_array_vars.remove(target);
        }
        walk::walk_assignment_expression(self, assign);
    }

    fn visit_unary_expression(&mut self, expr: &oxc_ast::ast::UnaryExpression<'a>) {
        if let Some(target) = deleted_element_target(expr) {
            self.non_empty_array_vars.remove(target);
        }
        walk::walk_unary_expression(self, expr);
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
                    | TestOrSuiteKind::Skipped { .. }
            )
        ) {
            return;
        }
        if is_subtest_of(call, self.context_param.as_deref()) {
            self.flags.insert(BodyFlags::HAS_SUBTESTS);
            return;
        }

        if let Some(name) = last_callee_name(&call.callee)
            && is_timer_advance_name(name)
        {
            self.flags.insert(BodyFlags::ADVANCES_TIMERS);
        }

        if self.real_timer_wait.is_none()
            && let Some(callee) = detect_direct_real_timer_call(call, self.source)
        {
            self.real_timer_wait = Some(callee);
        }

        if let Some(target) = mutated_collection_target(call) {
            self.non_empty_array_vars.remove(target);
        }
        if is_assertion_count_guard(call, self.context_param.as_deref()) {
            self.loop_tracker.mark_count_guard();
        }
        if is_potentially_empty_for_each(call, &self.non_empty_array_vars) {
            self.loop_tracker.enter_loop();
            walk::walk_call_expression(self, call);
            self.loop_tracker.exit_loop();
            return;
        }

        let expect_shadowed = self.flags.contains(BodyFlags::EXPECT_SHADOWED);
        if expect_shadowed && is_expect_root_callee(&call.callee) {
            self.push_assertion(AssertionKind::Other);
            walk::walk_call_expression(self, call);
            return;
        }

        if !expect_shadowed && let Some(parsed) = parse_expect_call(call) {
            self.record_parsed_expect(&parsed);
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
            self.push_assertion(AssertionKind::Other);
            walk::walk_call_expression(self, call);
            return;
        }

        if self.is_other_assertion_call(call) {
            self.push_assertion(AssertionKind::Other);
        }

        walk::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(
        &mut self,
        member: &oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        if member.property.name == "should" {
            self.push_assertion(AssertionKind::Other);
        }
        walk::walk_static_member_expression(self, member);
    }

    fn visit_expression_statement(&mut self, stmt: &oxc_ast::ast::ExpressionStatement<'a>) {
        let expect_shadowed = self.flags.contains(BodyFlags::EXPECT_SHADOWED);
        if self.discarded_result.is_none()
            && let Some(evidence) = detect_discarded_statement_result(
                &stmt.expression,
                self.assert_imports,
                self.async_assert_imports,
                expect_shadowed,
                // A nested function can run after the end of the test.
                self.nested_fn_depth == 0 && self.flags.contains(BodyFlags::EXPECT_TRACKS_PROMISES),
            )
        {
            self.discarded_result = Some(evidence);
        }
        if !expect_shadowed && is_property_assertion(&stmt.expression) {
            self.push_assertion(AssertionKind::Other);
        }
        walk::walk_expression_statement(self, stmt);
    }

    fn visit_return_statement(&mut self, stmt: &oxc_ast::ast::ReturnStatement<'a>) {
        if self.nested_fn_depth == 0
            && self.discarded_result.is_none()
            && let Some(arg) = &stmt.argument
            && let Some(evidence) =
                detect_discarded_return_expr(arg, self.flags.contains(BodyFlags::EXPECT_SHADOWED))
        {
            self.discarded_result = Some(evidence);
        }
        walk::walk_return_statement(self, stmt);
    }

    fn visit_if_statement(&mut self, stmt: &oxc_ast::ast::IfStatement<'a>) {
        if self.loop_tracker.depth() == 0
            && self.conditional_depth == 0
            && self.nested_fn_depth == 0
            && let Some(guarded_var) = non_empty_guard_target(stmt)
        {
            self.non_empty_array_vars.insert(guarded_var);
        }
        self.visit_expression(&stmt.test);
        self.conditional_depth += 1;
        self.visit_statement(&stmt.consequent);
        if let Some(alt) = &stmt.alternate {
            self.visit_statement(alt);
        }
        self.conditional_depth -= 1;
    }

    fn visit_logical_expression(&mut self, expr: &oxc_ast::ast::LogicalExpression<'a>) {
        self.visit_expression(&expr.left);
        self.conditional_depth += 1;
        self.visit_expression(&expr.right);
        self.conditional_depth -= 1;
    }

    fn visit_conditional_expression(&mut self, expr: &oxc_ast::ast::ConditionalExpression<'a>) {
        self.visit_expression(&expr.test);
        self.conditional_depth += 1;
        self.visit_expression(&expr.consequent);
        self.visit_expression(&expr.alternate);
        self.conditional_depth -= 1;
    }

    fn visit_switch_statement(&mut self, stmt: &oxc_ast::ast::SwitchStatement<'a>) {
        self.visit_expression(&stmt.discriminant);
        self.conditional_depth += 1;
        for case in &stmt.cases {
            self.visit_switch_case(case);
        }
        self.conditional_depth -= 1;
    }

    fn visit_function(
        &mut self,
        func: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        self.nested_fn_depth += 1;
        walk::walk_function(self, func, flags);
        self.nested_fn_depth -= 1;
    }

    fn visit_arrow_function_expression(
        &mut self,
        expr: &oxc_ast::ast::ArrowFunctionExpression<'a>,
    ) {
        self.nested_fn_depth += 1;
        walk::walk_arrow_function_expression(self, expr);
        self.nested_fn_depth -= 1;
    }

    /// An arrow with an expression body has no expression statement:
    /// `() => expect(flag).to.be.true`.
    fn visit_arrow_function_body(&mut self, body: &ArrowFunctionBody<'a>) {
        if !self.flags.contains(BodyFlags::EXPECT_SHADOWED)
            && body.as_expression().is_some_and(is_property_assertion)
        {
            self.push_assertion(AssertionKind::Other);
        }
        walk::walk_arrow_function_body(self, body);
    }

    fn visit_for_statement(&mut self, stmt: &oxc_ast::ast::ForStatement<'a>) {
        let enter = !is_fixed_non_empty_for_loop(stmt);
        self.walk_loop(enter, |this| walk::walk_for_statement(this, stmt));
    }

    fn visit_for_in_statement(&mut self, stmt: &oxc_ast::ast::ForInStatement<'a>) {
        self.walk_loop(true, |this| walk::walk_for_in_statement(this, stmt));
    }

    fn visit_for_of_statement(&mut self, stmt: &oxc_ast::ast::ForOfStatement<'a>) {
        let enter = !is_known_non_empty_iterable(&stmt.right, &self.non_empty_array_vars);
        self.walk_loop(enter, |this| walk::walk_for_of_statement(this, stmt));
    }

    fn visit_while_statement(&mut self, stmt: &oxc_ast::ast::WhileStatement<'a>) {
        self.walk_loop(true, |this| walk::walk_while_statement(this, stmt));
    }
}

fn last_callee_name<'a>(callee: &'a Expression<'a>) -> Option<&'a str> {
    match callee.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        _ => None,
    }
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

mod doubles;
mod inactive;
mod integrity;
mod names;
mod queries;

/// The matches in `source` that a run with the `enabled` categories reports.
#[cfg(test)]
fn classify(
    source: &str,
    path: &std::path::Path,
    enabled: &[LowSignalTestCategory],
) -> Vec<TestSignal> {
    let module =
        crate::parse_source_to_module(fallow_types::discover::FileId(0), path, source, 0, false);
    let mut signals = module
        .test_signals
        .map_or_else(Vec::new, |facts| facts.signals);
    signals.retain(|signal| signal.is_reported(|category| enabled.contains(&category)));
    signals
}

#[cfg(test)]
mod integrity_tests;
#[cfg(test)]
mod tests;
