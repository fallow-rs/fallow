//! Pure syntactic classifier for the `low-signal-test` rule (issue #6089).

use std::path::Path;

use fallow_extract::JsText;
use fallow_types::extract::byte_offset_to_line_col;
use fallow_types::results::LowSignalTestCategory;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, AwaitExpression, BinaryOperator,
    BindingPattern, CallExpression, Expression, FunctionBody, NewExpression, Program,
    UnaryOperator, VariableDeclaration,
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
    let source_type = SourceType::from_path(path).unwrap_or_default();
    fallow_extract::parse_bounded_or_default(source, source_type, |parsed| {
        if parsed.program.body.is_empty() && !parsed.diagnostics.is_empty() {
            return Vec::new();
        }
        let line_offsets = compute_line_offsets(source);
        let mut file_facts = collect_file_facts(&parsed.program);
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
    /// [`is_callback_double`].
    callback_doubles: FxHashSet<String>,
    /// Start offsets of the `@ts-expect-error` comments. A type test asserts
    /// with such a comment: the type check fails when the error goes away.
    type_assertion_comments: Vec<u32>,
}

fn collect_file_facts(program: &Program<'_>) -> FileFacts {
    let mut scanner = FileFactScanner {
        uses_fake_timers: false,
        uses_set_system_time: false,
        assertion_helpers: FxHashSet::default(),
        callback_doubles: FxHashSet::default(),
    };
    scanner.visit_program(program);
    FileFacts {
        uses_fake_timers: scanner.uses_fake_timers,
        uses_set_system_time: scanner.uses_set_system_time,
        assertion_helpers: scanner.assertion_helpers,
        callback_doubles: scanner.callback_doubles,
        type_assertion_comments: Vec::new(),
    }
}

struct FileFactScanner {
    uses_fake_timers: bool,
    uses_set_system_time: bool,
    assertion_helpers: FxHashSet<String>,
    callback_doubles: FxHashSet<String>,
}

impl<'a> Visit<'a> for FileFactScanner {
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
            && body_has_direct_assertion(body)
        {
            self.assertion_helpers.insert(id.name.to_string());
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_variable_declarator(&mut self, decl: &oxc_ast::ast::VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &decl.id
            && let Some(init) = &decl.init
        {
            if expr_function_has_direct_assertion(init) {
                self.assertion_helpers.insert(id.name.to_string());
            }
            if is_callback_double(init) {
                self.callback_doubles.insert(id.name.to_string());
            }
        }
        walk::walk_variable_declarator(self, decl);
    }

    fn visit_assignment_expression(&mut self, assign: &oxc_ast::ast::AssignmentExpression<'a>) {
        if let oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(id) = &assign.left
            && is_callback_double(&assign.right)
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

/// A function double that the test creates and hands to the code under test:
/// `vi.fn()`, `jest.fn()`, `sinon.fake()`, or `sinon.spy()` / `sinon.stub()`
/// with no argument, also with configuration calls such as
/// `vi.fn().mockReturnValue(1)`. A call assertion on such a double checks an
/// output of the code (a callback, a query function), not a mirror of its
/// calls to a collaborator. A spy on an existing object (`vi.spyOn`) is not
/// a callback double.
fn is_callback_double(expr: &Expression<'_>) -> bool {
    let mut current = expr.without_parentheses();
    while let Expression::CallExpression(call) = current {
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

fn expr_function_has_direct_assertion(expr: &Expression<'_>) -> bool {
    match expr.without_parentheses() {
        Expression::ArrowFunctionExpression(arrow) => {
            callback_has_direct_assertion(CallbackBody::Arrow(&arrow.body))
        }
        Expression::FunctionExpression(func) => func
            .body
            .as_deref()
            .is_some_and(|b| callback_has_direct_assertion(CallbackBody::Function(b))),
        _ => false,
    }
}

fn body_has_direct_assertion(body: &FunctionBody<'_>) -> bool {
    callback_has_direct_assertion(CallbackBody::Function(body))
}

fn callback_has_direct_assertion(body: CallbackBody<'_, '_>) -> bool {
    let mut finder = DirectAssertionFinder { found: false };
    match body {
        CallbackBody::Function(f) => finder.visit_function_body(f),
        CallbackBody::Arrow(a) => finder.visit_arrow_function_body(a),
    }
    finder.found
}

struct DirectAssertionFinder {
    found: bool,
}

impl<'a> Visit<'a> for DirectAssertionFinder {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.found {
            return;
        }
        if parse_expect_call(call).is_some()
            || is_assert_call(call)
            || is_should_call(call)
            || is_custom_assertion_helper_call(call)
        {
            self.found = true;
            return;
        }
        walk::walk_call_expression(self, call);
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
    findings: Vec<RawLowSignalTest>,
}

impl FileCollector<'_> {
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
            let start = span.start as usize;
            let end = span.end as usize;
            let Some(slice) = self.source.get(start..end) else {
                continue;
            };
            let normalized = normalize_table_row(slice);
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

    fn analyze_test_call<'b>(
        &mut self,
        call: &CallExpression<'b>,
        each_table: Option<&oxc_ast::ast::ArrayExpression<'b>>,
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
            context_param,
            assertions: Vec::new(),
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

        if self.categories.contains(LowSignalTestCategory::Smoke)
            && let Some(evidence) = evaluate_smoke(&analyzer.assertions)
        {
            self.findings.push(RawLowSignalTest {
                line,
                col,
                category: LowSignalTestCategory::Smoke,
                evidence,
                title_path: title_path.clone(),
            });
        }

        if self
            .categories
            .contains(LowSignalTestCategory::MockCallMirror)
            && let Some(evidence) =
                evaluate_mock_call_mirror(&analyzer.assertions, &self.file_facts.callback_doubles)
        {
            self.findings.push(RawLowSignalTest {
                line,
                col,
                category: LowSignalTestCategory::MockCallMirror,
                evidence,
                title_path: title_path.clone(),
            });
        }

        if self
            .categories
            .contains(LowSignalTestCategory::RealTimerWait)
            && !self.file_facts.uses_fake_timers
            && !analyzer.advances_timers
            && let Some(callee) = analyzer.real_timer_wait
        {
            self.findings.push(RawLowSignalTest {
                line,
                col,
                category: LowSignalTestCategory::RealTimerWait,
                evidence: callee,
                title_path: title_path.clone(),
            });
        }

        if self
            .categories
            .contains(LowSignalTestCategory::WallClockPerf)
            && !self.file_facts.uses_fake_timers
            && !self.file_facts.uses_set_system_time
            && let Some(matcher) = analyzer.wall_clock_perf
        {
            self.findings.push(RawLowSignalTest {
                line,
                col,
                category: LowSignalTestCategory::WallClockPerf,
                evidence: format!("asserts elapsed time: {matcher}"),
                title_path: title_path.clone(),
            });
        }

        if let Some(table) = each_table {
            self.check_duplicate_table_rows(table, &title_path);
        }
    }
}

impl<'a> Visit<'a> for FileCollector<'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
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
        /// The subject of `expect(subject)` when it is a plain identifier.
        subject: Option<String>,
    },
    Other,
}

struct TestBodyAnalyzer<'a> {
    source: &'a str,
    assertion_helpers: &'a FxHashSet<String>,
    /// The first parameter of the test callback, see
    /// [`extract_callback_with_context`].
    context_param: Option<&'a str>,
    assertions: Vec<AssertionKind>,
    real_timer_wait: Option<String>,
    advances_timers: bool,
    wall_clock_perf: Option<String>,
    clock_vars: FxHashSet<String>,
    elapsed_vars: FxHashSet<String>,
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
            let subject = parsed
                .subject
                .and_then(|subject| match subject.without_parentheses() {
                    Expression::Identifier(id) => Some(id.name.to_string()),
                    _ => None,
                });
            self.assertions.push(AssertionKind::Expect {
                matcher: parsed.matcher.to_string(),
                negated: parsed.negated,
                subject,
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
            || is_context_method_call(call, self.context_param)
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
            matches!(member.property.name.as_str(), "soft" | "poll")
                && matches!(
                    member.object.without_parentheses(),
                    Expression::Identifier(id) if id.name == "expect"
                )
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
    collect_member_chain(&call.callee)
        .is_some_and(|chain| chain.len() >= 2 && chain.first() == Some(&context))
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
            Expression::CallExpression(root) => return is_expect_root_callee(&root.callee),
            _ => return false,
        }
    }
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

fn evaluate_mock_call_mirror(
    assertions: &[AssertionKind],
    callback_doubles: &FxHashSet<String>,
) -> Option<String> {
    if assertions.is_empty() {
        return None;
    }
    let mut matchers = Vec::new();
    for assertion in assertions {
        let AssertionKind::Expect {
            matcher,
            negated,
            subject,
        } = assertion
        else {
            return None;
        };
        if !is_mock_call_matcher(matcher)
            || subject
                .as_deref()
                .is_some_and(|name| callback_doubles.contains(name))
        {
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
            .unwrap_or("waitForTimeout")
            .trim();
        return Some(text.to_string());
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
                && matches!(
                    new_expr.callee.without_parentheses(),
                    Expression::Identifier(id) if id.name == "Date"
                )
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
                Expression::NewExpression(new_expr)
                    if matches!(
                        new_expr.callee.without_parentheses(),
                        Expression::Identifier(id) if id.name == "Date"
                    )
            )
        }
        _ => false,
    }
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

/// Normalize a `.each` array row: strip comments and remove whitespace outside
/// string and template literals.
fn normalize_table_row(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(ch) = rest.chars().next() {
        if let Some(after) = skip_comment(rest) {
            rest = after;
        } else if matches!(ch, '\'' | '"' | '`') {
            let literal_len = quoted_literal_len(rest, ch);
            out.push_str(&rest[..literal_len]);
            rest = &rest[literal_len..];
        } else {
            if !ch.is_whitespace() {
                out.push(ch);
            }
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

/// The text after a comment at the start of `text`, or `None` when `text` does
/// not start with a comment.
fn skip_comment(text: &str) -> Option<&str> {
    if let Some(after) = text.strip_prefix("//") {
        return Some(after.find('\n').map_or("", |end| &after[end..]));
    }
    let after = text.strip_prefix("/*")?;
    Some(after.find("*/").map_or("", |end| &after[end + 2..]))
}

/// The byte length of the quoted literal at the start of `text`, including
/// both quotes. An unterminated literal runs to the end of `text`.
fn quoted_literal_len(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (index, ch) in text.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return index + ch.len_utf8();
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        CategorySet, LowSignalTestCategory, RawLowSignalTest, classify, normalize_table_row,
    };

    #[test]
    fn table_row_normalization_keeps_literals_and_drops_comments() {
        assert_eq!(
            normalize_table_row("[ 1, /* a */ 'a b', // tail\n `x\\` y`, \"é \\\" z\" ]"),
            "[1,'a b',`x\\` y`,\"é \\\" z\"]"
        );
        assert_ne!(
            normalize_table_row("['a b']"),
            normalize_table_row("['ab']")
        );
    }

    fn run(source: &str) -> Vec<RawLowSignalTest> {
        classify(source, Path::new("src/example.test.ts"), CategorySet::all())
    }

    #[test]
    fn smoke_no_assertion() {
        let src = r"
describe('checkout', () => {
  it('runs without crashing', () => {
    const total = 1 + 2;
    void total;
  });
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
        assert_eq!(findings[0].evidence, "no assertion");
        assert_eq!(findings[0].line, 3);
        assert_eq!(findings[0].col, 2);
        assert_eq!(
            findings[0].title_path,
            vec![
                Some("checkout".to_string()),
                Some("runs without crashing".to_string()),
            ]
        );
    }

    #[test]
    fn smoke_only_weak_matchers() {
        let src = r"
it('renders', () => {
  expect(result).toBeDefined();
  expect(() => run()).not.toThrow();
  expect(value).toBeTruthy();
  expect(other).not.toBeNull();
  expect(another).not.toBeUndefined();
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
        assert_eq!(
            findings[0].evidence,
            "only not.toBeNull, not.toBeUndefined, not.toThrow, toBeDefined, toBeTruthy"
        );
    }

    #[test]
    fn smoke_expect_assertions_does_not_count_as_assertion() {
        let src = r"
it('counts assertions only', () => {
  expect.assertions(1);
  expect.hasAssertions();
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
        assert_eq!(findings[0].evidence, "no assertion");
    }

    #[test]
    fn smoke_negative_real_matcher() {
        let src = r"
it('checks value', () => {
  expect(result).toBeDefined();
  expect(result).toBe(42);
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_negative_custom_expect_and_assert_helpers() {
        let src = r"
it('uses custom expect helper', () => {
  expectValidUser(user);
});
it('uses custom assert helper', () => {
  assertRendered();
});
it('uses node assert', () => {
  assert.strictEqual(1, 1);
});
it('uses should chain', () => {
  value.should.equal(1);
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_negative_same_file_helper_with_expect() {
        let src = r"
function checkResult(x: number) {
  expect(x).toBe(1);
}
const verifyOutput = (x: number) => {
  expect(x).toEqual({ ok: true });
};
it('calls declaration helper', () => {
  checkResult(1);
});
it('calls arrow helper', () => {
  verifyOutput(1);
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_negative_type_test_with_ts_expect_error() {
        let src = r"
it('rejects a number', () => {
  // @ts-expect-error a number is not a string
  takesString(1);
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_negative_chai_property_assertion() {
        let src = r"
it('is enabled', () => {
  expect(flag).to.be.true;
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_negative_test_context_assertions() {
        let src = r"
test('ava style', (t) => {
  t.is(add(1, 2), 3);
});
test('node test style', (t) => {
  t.assert.equal(add(1, 2), 3);
});
it('chai assert namespace', () => {
  chai.assert.equal(add(1, 2), 3);
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn smoke_reports_a_ts_expect_error_outside_the_test() {
        let src = r"
// @ts-expect-error a number is not a string
takesString(1);
it('does nothing', () => {
  run();
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::Smoke);
    }

    #[test]
    fn mock_call_mirror_positive() {
        let src = r"
test('calls logger', () => {
  run();
  expect(logger.info).toHaveBeenCalledWith('done');
  expect(logger.info).toHaveBeenCalledTimes(1);
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::MockCallMirror);
        assert_eq!(
            findings[0].evidence,
            "only call assertions: toHaveBeenCalledTimes, toHaveBeenCalledWith"
        );
    }

    #[test]
    fn mock_call_mirror_negative_with_value_or_helper_assertion() {
        let src = r"
test('checks call and result', () => {
  const out = run();
  expect(logger.info).toHaveBeenCalledWith('done');
  expect(out).toBe(true);
});
test('checks call and custom helper', () => {
  run();
  expect(logger.info).toHaveBeenCalled();
  expectValidState();
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn mock_call_mirror_negative_for_a_callback_double_of_the_test() {
        let src = r"
let onSettled;
beforeEach(() => {
  onSettled = jest.fn();
});
test('refetches twice', async () => {
  const queryFn = vi.fn().mockReturnValue('data');
  await client.refetch(queryFn);
  expect(queryFn).toHaveBeenCalledTimes(2);
});
test('calls the settled callback', () => {
  run({ onSettled });
  expect(onSettled).toHaveBeenCalledWith('done');
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn mock_call_mirror_reports_a_spy_on_a_collaborator() {
        let src = r"
const fetchSpy = vi.spyOn(api, 'fetch');
const onDone = vi.fn();
test('calls the api', () => {
  load(onDone);
  expect(fetchSpy).toHaveBeenCalledTimes(1);
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::MockCallMirror);
    }

    #[test]
    fn real_timer_wait_positive_variants() {
        let src = r"
it('awaits setTimeout promise', async () => {
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(1).toBe(1);
});
it('awaits sleep', async () => {
  await sleep(50);
  expect(1).toBe(1);
});
it('uses playwright waitForTimeout', async () => {
  await page.waitForTimeout(100);
  expect(1).toBe(1);
});
it('uses cypress numeric wait', () => {
  cy.wait(250);
  expect(1).toBe(1);
});
it('awaits scheduler wait', async () => {
  await scheduler.wait(10);
  expect(1).toBe(1);
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 5);
        assert!(
            findings
                .iter()
                .all(|f| f.category == LowSignalTestCategory::RealTimerWait)
        );
        assert_eq!(findings[1].evidence, "sleep");
        assert_eq!(findings[2].evidence, "page.waitForTimeout");
        assert_eq!(findings[3].evidence, "cy.wait");
        assert_eq!(findings[4].evidence, "scheduler.wait");
    }

    #[test]
    fn real_timer_wait_negative_cypress_alias_and_fake_timers() {
        let cypress_alias = r"
it('waits for network alias', () => {
  cy.wait('@getUsers');
  expect(1).toBe(1);
});
";
        assert!(run(cypress_alias).is_empty());

        let fake_timers_file = r"
vi.useFakeTimers();
it('uses sleep with fake timers', async () => {
  await sleep(50);
  expect(1).toBe(1);
});
";
        assert!(run(fake_timers_file).is_empty());

        let fake_timers_advance = r"
it('advances timers in test body', async () => {
  const p = sleep(50);
  vi.advanceTimersByTime(50);
  await p;
  expect(1).toBe(1);
});
";
        assert!(run(fake_timers_advance).is_empty());
    }

    #[test]
    fn wall_clock_perf_positive() {
        let src = r"
it('runs fast enough', () => {
  const start = performance.now();
  doWork();
  const elapsed = performance.now() - start;
  expect(elapsed).toBeLessThan(100);
});
it('inline subtraction with Date.now', () => {
  const t0 = Date.now();
  doWork();
  expect(Date.now() - t0).toBeLessThanOrEqual(50);
});
it('uses assert.ok with comparison', () => {
  const start = Date.now();
  doWork();
  assert.ok(Date.now() - start < 200);
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 3);
        assert!(
            findings
                .iter()
                .all(|f| f.category == LowSignalTestCategory::WallClockPerf)
        );
        assert_eq!(findings[0].evidence, "asserts elapsed time: toBeLessThan");
        assert_eq!(
            findings[1].evidence,
            "asserts elapsed time: toBeLessThanOrEqual"
        );
    }

    #[test]
    fn wall_clock_perf_negative_no_ordering_or_fake_system_time() {
        let no_ordering = r"
it('stamps createdAt', () => {
  const now = Date.now();
  const item = createItem(now);
  expect(item.createdAt).toBe(now);
});
";
        assert!(run(no_ordering).is_empty());

        let fake_system_time = r"
vi.setSystemTime(new Date('2026-01-01'));
it('checks elapsed with frozen clock', () => {
  const start = Date.now();
  expect(Date.now() - start).toBeLessThan(10);
});
";
        assert!(run(fake_system_time).is_empty());
    }

    #[test]
    fn duplicate_table_case_positive_and_negative() {
        let src = r"
describe('math', () => {
  it.each([
    [1, 2, 3],
    [2, 3, 5],
    [1, /* repeat */ 2, 3],
  ])('adds %i + %i', (a, b, expected) => {
    expect(a + b).toBe(expected);
  });
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].category,
            LowSignalTestCategory::DuplicateTableCase
        );
        assert_eq!(findings[0].evidence, "row 3 repeats row 1");
        assert_eq!(findings[0].line, 6);
        assert_eq!(findings[0].col, 4);
        assert_eq!(
            findings[0].title_path,
            vec![Some("math".to_string()), Some("adds %i + %i".to_string()),]
        );

        let distinct = r"
it.each([
  ['a b', 1],
  ['ab', 1],
])('keeps spaces inside strings', (s, n) => {
  expect(s.length).toBeGreaterThan(n);
});
";
        assert!(run(distinct).is_empty());
    }

    #[test]
    fn skipped_tests_and_hooks_are_ignored() {
        let src = r"
beforeEach(() => {
  setup();
});
it.skip('skipped smoke', () => {});
it.todo('todo test');
xit('legacy xit', () => {});
xdescribe('skipped suite', () => {
  it('inside skipped suite', () => {});
});
test.describe('playwright suite', () => {
  test('real test', () => {
    expect(1).toBe(1);
  });
});
";
        assert!(run(src).is_empty());
    }

    #[test]
    fn nested_describe_title_path_and_template_literal_null() {
        let src = r"
describe('outer', () => {
  describe(`plain template`, () => {
    const name = 'x';
    it(`dynamic ${name}`, () => {});
  });
});
";
        let findings = run(src);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].title_path,
            vec![
                Some("outer".to_string()),
                Some("plain template".to_string()),
                None,
            ]
        );
    }

    #[test]
    fn category_filter_restricts_findings() {
        let src = r"
it('smoke and timer', async () => {
  await sleep(10);
});
";
        let mut only_timer = CategorySet::empty();
        only_timer.insert(LowSignalTestCategory::RealTimerWait);
        let findings = classify(src, Path::new("a.test.ts"), only_timer);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].category, LowSignalTestCategory::RealTimerWait);
    }
}
