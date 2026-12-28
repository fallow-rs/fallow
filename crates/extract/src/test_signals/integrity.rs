//! Test-integrity helpers for `low-signal-test`: empty test bodies,
//! discarded assertion results, and opt-in unguarded assertion loops.

use crate::JsText;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, BinaryOperator, BindingPattern,
    CallExpression, Expression, ForStatement, ForStatementInit, FormalParameters, IfStatement,
    ImportDeclaration, ImportDeclarationSpecifier, Program, Statement, UnaryOperator,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{CallbackBody, collect_member_chain, last_callee_name, member_chain_root};

/// Modules whose imported bindings assert when the test calls them.
const ASSERTION_MODULES: &[&str] = &[
    "assert",
    "assert/strict",
    "node:assert",
    "node:assert/strict",
    "chai",
];

/// The local names of the bindings that the file imports from an assertion
/// module, plus the subset imported specifically as `rejects`/`doesNotReject`.
pub(super) fn assertion_import_names(
    program: &Program<'_>,
) -> (FxHashSet<String>, FxHashMap<String, String>) {
    let mut names = FxHashSet::default();
    let mut async_names = FxHashMap::default();
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if !ASSERTION_MODULES.contains(&&*import.source.value.text()) {
            continue;
        }
        for specifier in import.specifiers.iter().flatten() {
            let local = specifier.local().name.to_string();
            if let ImportDeclarationSpecifier::ImportSpecifier(named) = specifier {
                let imported = named.imported.name().as_str();
                if matches!(imported, "rejects" | "doesNotReject") {
                    async_names.insert(local.clone(), imported.to_string());
                }
            }
            names.insert(local);
        }
    }
    (names, async_names)
}

/// Whether the `expect` of the file is the one of Vitest: the file imports a
/// value from `vitest`, and no other module gives it a binding named `expect`.
/// A type import does not show which runner runs the file.
///
/// Vitest tracks the promise of each async assertion that the test body makes.
/// When the test does not await one, Vitest 4 awaits it at the end of the test,
/// and Vitest 5 fails the test. So such an assertion cannot fail unseen.
pub(super) fn uses_vitest_expect(program: &Program<'_>) -> bool {
    let mut imports_vitest = false;
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        if import.source.value == "vitest" {
            imports_vitest |= imports_a_value(import);
        } else if import
            .specifiers
            .iter()
            .flatten()
            .any(|specifier| specifier.local().name == "expect")
        {
            return false;
        }
    }
    imports_vitest
}

fn imports_a_value(import: &ImportDeclaration<'_>) -> bool {
    !import.import_kind.is_type()
        && import.specifiers.iter().flatten().any(|specifier| {
            !matches!(
                specifier,
                ImportDeclarationSpecifier::ImportSpecifier(named) if named.import_kind.is_type()
            )
        })
}

pub(super) fn is_expect_root_callee(callee: &Expression<'_>) -> bool {
    match callee.without_parentheses() {
        Expression::Identifier(id) => id.name == "expect",
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(object) = member.object.without_parentheses() else {
                return false;
            };
            match member.property.name.as_str() {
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
pub(super) fn is_assert_call(call: &CallExpression<'_>) -> bool {
    let mut current = call.callee.without_parentheses();
    let mut has_assert = false;
    loop {
        match current {
            Expression::Identifier(id) => return has_assert || id.name == "assert",
            Expression::StaticMemberExpression(member) => {
                has_assert |= member.property.name == "assert";
                current = member.object.without_parentheses();
            }
            _ => return false,
        }
    }
}

/// A method call on the test context parameter, such as `t.is(a, b)` or
/// `t.deepEqual(a, b)`.
pub(super) fn is_context_method_call(
    call: &CallExpression<'_>,
    context_param: Option<&str>,
) -> bool {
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

/// A call of a binding that the file imports from an assertion module.
pub(super) fn is_imported_assertion_call(
    call: &CallExpression<'_>,
    assert_imports: &FxHashSet<String>,
) -> bool {
    !assert_imports.is_empty()
        && member_chain_root(&call.callee).is_some_and(|root| assert_imports.contains(root))
}

/// A property chain on an `expect(..)` call that asserts when it is read, as
/// in chai: `expect(flag).to.be.true;`.
pub(super) fn is_property_assertion(expr: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = expr.without_parentheses() else {
        return false;
    };
    let outermost = member.property.name.as_str();
    if matches!(outermost, "not" | "resolves" | "rejects")
        || is_uncalled_matcher_property(outermost)
    {
        return false;
    }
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

pub(super) struct ParsedExpect<'a> {
    pub(super) matcher: &'a str,
    pub(super) negated: bool,
    pub(super) subject: Option<&'a Expression<'a>>,
}

pub(super) fn parse_expect_call<'a>(call: &'a CallExpression<'a>) -> Option<ParsedExpect<'a>> {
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

pub(super) fn is_should_call(call: &CallExpression<'_>) -> bool {
    member_chain_has_should(&call.callee)
}

pub(super) fn member_chain_has_should(expr: &Expression<'_>) -> bool {
    let mut current = expr.without_parentheses();
    while let Expression::StaticMemberExpression(member) = current {
        if member.property.name == "should" {
            return true;
        }
        current = member.object.without_parentheses();
    }
    false
}

pub(super) fn is_custom_assertion_helper_call(call: &CallExpression<'_>) -> bool {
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

pub(super) fn is_same_file_helper_call(
    call: &CallExpression<'_>,
    helpers: &FxHashSet<String>,
) -> bool {
    let Expression::Identifier(id) = call.callee.without_parentheses() else {
        return false;
    };
    helpers.contains(id.name.as_str())
}

/// Whether a test callback has an empty block body (`() => {}`, `() => {;}`,
/// `function() {}`).
pub(super) fn is_empty_callback_body(body: CallbackBody<'_, '_>) -> bool {
    match body {
        CallbackBody::Function(f) => f
            .statements
            .iter()
            .all(|stmt| matches!(stmt, Statement::EmptyStatement(_))),
        CallbackBody::Arrow(ArrowFunctionBody::FunctionBody(block)) => block
            .statements
            .iter()
            .all(|stmt| matches!(stmt, Statement::EmptyStatement(_))),
        CallbackBody::Arrow(_) => false,
    }
}

/// Detect a discarded assertion or unawaited async assertion in a statement
/// expression inside a test body. `expect_tracks_promises` leaves out the
/// unawaited `expect` promises, see [`uses_vitest_expect`].
pub(super) fn detect_discarded_statement_result(
    expr: &Expression<'_>,
    assert_imports: &FxHashSet<String>,
    async_assert_imports: &FxHashMap<String, String>,
    expect_shadowed: bool,
    expect_tracks_promises: bool,
) -> Option<String> {
    let inner = expr.without_parentheses();
    if let Expression::AwaitExpression(await_expr) = inner {
        if !expect_shadowed {
            return detect_bare_expect_without_matcher(await_expr.argument.without_parentheses());
        }
        return None;
    }
    if !expect_shadowed && let Some(evidence) = detect_bare_expect_without_matcher(inner) {
        return Some(evidence);
    }
    if let Expression::CallExpression(call) = inner {
        if !expect_shadowed
            && !expect_tracks_promises
            && let Some(evidence) = detect_unawaited_async_expect(call)
        {
            return Some(evidence);
        }
        if let Some(evidence) =
            detect_unawaited_async_assert(call, assert_imports, async_assert_imports)
        {
            return Some(evidence);
        }
    }
    None
}

/// Detect a bare `expect(...)` without a matcher in a concise arrow test body
/// or a `return` statement. Async matchers are valid there because the function
/// returns the promise.
pub(super) fn detect_discarded_return_expr(
    expr: &Expression<'_>,
    expect_shadowed: bool,
) -> Option<String> {
    if expect_shadowed {
        return None;
    }
    let inner = expr.without_parentheses();
    let target = match inner {
        Expression::AwaitExpression(await_expr) => await_expr.argument.without_parentheses(),
        other => other,
    };
    detect_bare_expect_without_matcher(target)
}

/// Whether `prop` looks like an uncalled Jest/Vitest matcher method (for
/// example `toBeTruthy`, `toEqual`, `toHaveBeenCalled`). Chai property
/// assertions use lowercase words (`true`, `ok`, `empty`) rather than `to[A-Z]`.
fn is_uncalled_matcher_property(prop: &str) -> bool {
    prop.strip_prefix("to")
        .and_then(|rest| rest.as_bytes().first())
        .is_some_and(u8::is_ascii_uppercase)
}

/// Whether an argument is a Chai `should` assertion, such as
/// `expect(value.should.be.eql(1))`. It throws before `expect` runs, so the
/// call needs no matcher.
fn has_should_argument(call: &CallExpression<'_>) -> bool {
    call.arguments
        .iter()
        .filter_map(Argument::as_expression)
        .any(is_should_assertion)
}

/// Whether `expr` is a complete Chai `should` assertion: a chain through
/// `should` that ends in a call, or in a property that asserts when it is read.
fn is_should_assertion(expr: &Expression<'_>) -> bool {
    let mut current = match expr.without_parentheses() {
        Expression::CallExpression(call) => call.callee.without_parentheses(),
        Expression::StaticMemberExpression(member)
            if CHAI_PROPERTY_ASSERTIONS.contains(&member.property.name.as_str()) =>
        {
            member.object.without_parentheses()
        }
        _ => return false,
    };
    loop {
        current = match current {
            Expression::StaticMemberExpression(member) if member.property.name == "should" => {
                return true;
            }
            Expression::StaticMemberExpression(member) => member.object.without_parentheses(),
            Expression::CallExpression(call) => call.callee.without_parentheses(),
            _ => return false,
        };
    }
}

/// The Chai properties that assert when a test reads them.
const CHAI_PROPERTY_ASSERTIONS: &[&str] = &[
    "ok",
    "true",
    "false",
    "null",
    "undefined",
    "NaN",
    "exist",
    "empty",
    "arguments",
    "Arguments",
    "extensible",
    "sealed",
    "frozen",
    "finite",
];

fn detect_bare_expect_without_matcher(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::CallExpression(call) if is_expect_root_callee(&call.callee) => {
            (!has_should_argument(call)).then(|| "expect() without matcher".to_string())
        }
        Expression::StaticMemberExpression(member) => {
            let mut props = vec![member.property.name.as_str()];
            let mut current = member.object.without_parentheses();
            loop {
                match current {
                    Expression::StaticMemberExpression(inner) => {
                        props.push(inner.property.name.as_str());
                        current = inner.object.without_parentheses();
                    }
                    Expression::CallExpression(root) if is_expect_root_callee(&root.callee) => {
                        let modifier_only = props
                            .iter()
                            .all(|p| matches!(*p, "not" | "resolves" | "rejects"));
                        if modifier_only || is_matcher_only_root(&root.callee) {
                            return Some("expect() without matcher".to_string());
                        }
                        if is_uncalled_matcher_property(props[0]) {
                            return Some(format!("expect().{} not called", props[0]));
                        }
                        return None;
                    }
                    _ => return None,
                }
            }
        }
        _ => None,
    }
}

fn detect_unawaited_async_expect(call: &CallExpression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(outer_member) = call.callee.without_parentheses() else {
        return None;
    };
    let matcher = outer_member.property.name.as_str();
    let mut async_modifier: Option<&str> = None;
    let mut current = outer_member.object.without_parentheses();

    loop {
        match current {
            Expression::StaticMemberExpression(member) => {
                let prop = member.property.name.as_str();
                if matches!(prop, "resolves" | "rejects") {
                    async_modifier = Some(prop);
                }
                current = member.object.without_parentheses();
            }
            Expression::CallExpression(root_call) => {
                if !is_expect_root_callee(&root_call.callee) {
                    return None;
                }
                if let Some(modifier) = async_modifier {
                    return Some(format!("unawaited expect().{modifier}.{matcher}()"));
                }
                if let Expression::StaticMemberExpression(root_member) =
                    root_call.callee.without_parentheses()
                    && matches!(root_member.property.name.as_str(), "poll" | "element")
                {
                    let root_prop = root_member.property.name.as_str();
                    return Some(format!("unawaited expect.{root_prop}().{matcher}()"));
                }
                return None;
            }
            _ => return None,
        }
    }
}

fn detect_unawaited_async_assert(
    call: &CallExpression<'_>,
    assert_imports: &FxHashSet<String>,
    async_assert_imports: &FxHashMap<String, String>,
) -> Option<String> {
    let chain = collect_member_chain(&call.callee)?;
    if chain.len() == 1
        && let Some(imported) = async_assert_imports.get(chain[0])
    {
        return Some(format!("unawaited assert.{imported}()"));
    }
    let last = *chain.last()?;
    if !matches!(last, "rejects" | "doesNotReject") {
        return None;
    }
    let is_assert =
        chain.contains(&"assert") || (chain.len() <= 2 && assert_imports.contains(chain[0]));
    if is_assert {
        Some(format!("unawaited assert.{last}()"))
    } else {
        None
    }
}

/// Whether `call` is an assertion-count guard (`expect.assertions(n)`,
/// `expect.hasAssertions()`, or `t.plan(n)`).
pub(super) fn is_assertion_count_guard(
    call: &CallExpression<'_>,
    context_param: Option<&str>,
) -> bool {
    let root = member_chain_root(&call.callee);
    if root.is_none() || (root != Some("expect") && root != context_param) {
        return false;
    }
    let Some(chain) = collect_member_chain(&call.callee) else {
        return false;
    };
    if matches!(chain.as_slice(), ["expect", "assertions" | "hasAssertions"]) {
        return true;
    }
    context_param.is_some_and(|ctx| chain.as_slice() == [ctx, "plan"])
}

/// Top-level variables initialized with statically non-empty array literals.
pub(super) fn top_level_non_empty_array_vars(program: &Program<'_>) -> FxHashSet<String> {
    let mut vars = FxHashSet::default();
    for statement in &program.body {
        let Statement::VariableDeclaration(decl) = statement else {
            continue;
        };
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && declarator
                    .init
                    .as_ref()
                    .is_some_and(is_non_empty_array_literal)
            {
                vars.insert(id.name.to_string());
            }
        }
    }
    vars
}

/// Whether the file imports `expectTypeOf` or `assertType`.
pub(super) fn file_has_type_assertion_imports(program: &Program<'_>) -> bool {
    for statement in &program.body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        for specifier in import.specifiers.iter().flatten() {
            if let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(named) = specifier
                && matches!(
                    named.imported.name().as_str(),
                    "expectTypeOf" | "assertType"
                )
            {
                return true;
            }
        }
    }
    false
}

/// Whether the file declares a local `expect` function or binding.
pub(super) fn program_shadows_expect(program: &Program<'_>) -> bool {
    for statement in &program.body {
        match statement {
            Statement::FunctionDeclaration(func)
                if func.id.as_ref().is_some_and(|id| id.name == "expect") =>
            {
                return true;
            }
            Statement::VariableDeclaration(decl) => {
                for declarator in &decl.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &declarator.id
                        && id.name == "expect"
                    {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether a test callback shadows `expect` via parameters or local
/// declarations.
pub(super) fn body_shadows_expect(
    body: CallbackBody<'_, '_>,
    params: &FormalParameters<'_>,
) -> bool {
    if params.items.iter().any(|param| {
        matches!(
            &param.pattern,
            BindingPattern::BindingIdentifier(id) if id.name == "expect"
        )
    }) {
        return true;
    }
    let statements = match body {
        CallbackBody::Function(f) => f.statements.as_slice(),
        CallbackBody::Arrow(ArrowFunctionBody::FunctionBody(block)) => block.statements.as_slice(),
        CallbackBody::Arrow(_) => return false,
    };
    statements.iter().any(|stmt| match stmt {
        Statement::FunctionDeclaration(func) => {
            func.id.as_ref().is_some_and(|id| id.name == "expect")
        }
        Statement::VariableDeclaration(decl) => decl.declarations.iter().any(|d| {
            matches!(
                &d.id,
                BindingPattern::BindingIdentifier(id) if id.name == "expect"
            )
        }),
        _ => false,
    })
}

/// Whether `expr` is a statically non-empty array literal (at least one
/// non-elision, non-spread element), unwrapping TypeScript casts such as
/// `[1] as const`.
pub(super) fn is_non_empty_array_literal(expr: &Expression<'_>) -> bool {
    let Expression::ArrayExpression(arr) = expr.get_inner_expression() else {
        return false;
    };
    arr.elements.iter().any(|elem| {
        !matches!(
            elem,
            ArrayExpressionElement::Elision(_) | ArrayExpressionElement::SpreadElement(_)
        )
    })
}

/// Whether `expr` is either a statically non-empty array literal or an
/// identifier known to hold a non-empty array/collection.
pub(super) fn is_known_non_empty_iterable(
    expr: &Expression<'_>,
    non_empty_vars: &FxHashSet<String>,
) -> bool {
    if is_non_empty_array_literal(expr) {
        return true;
    }
    matches!(
        expr.get_inner_expression(),
        Expression::Identifier(id) if non_empty_vars.contains(id.name.as_str())
    )
}

/// Whether `call` is a `.forEach(...)` loop whose receiver is not known to be
/// non-empty.
pub(super) fn is_potentially_empty_for_each(
    call: &CallExpression<'_>,
    non_empty_vars: &FxHashSet<String>,
) -> bool {
    if last_callee_name(&call.callee) != Some("forEach") {
        return false;
    }
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return false;
    };
    !is_known_non_empty_iterable(&member.object, non_empty_vars)
}

/// Whether a classic `for (let i = N; i < M; ...)` loop has a statically
/// non-empty iteration range (at least one iteration guaranteed).
pub(super) fn is_fixed_non_empty_for_loop(stmt: &ForStatement<'_>) -> bool {
    let Some((var_name, init_val)) = extract_numeric_for_init(stmt.init.as_ref()) else {
        return false;
    };
    let Some(Expression::BinaryExpression(bin)) =
        stmt.test.as_ref().map(Expression::without_parentheses)
    else {
        return false;
    };
    let (op, bound) = match (
        bin.left.without_parentheses(),
        bin.right.without_parentheses(),
    ) {
        (Expression::Identifier(id), rhs) if id.name == var_name => {
            let Some(val) = numeric_literal_value(rhs) else {
                return false;
            };
            (bin.operator, val)
        }
        (lhs, Expression::Identifier(id)) if id.name == var_name => {
            let Some(val) = numeric_literal_value(lhs) else {
                return false;
            };
            let Some(flipped) = flip_comparison_op(bin.operator) else {
                return false;
            };
            (flipped, val)
        }
        _ => return false,
    };
    match op {
        BinaryOperator::LessThan => init_val < bound,
        BinaryOperator::LessEqualThan => init_val <= bound,
        BinaryOperator::GreaterThan => init_val > bound,
        BinaryOperator::GreaterEqualThan => init_val >= bound,
        BinaryOperator::Inequality | BinaryOperator::StrictInequality => {
            (init_val - bound).abs() > f64::EPSILON
        }
        _ => false,
    }
}

fn extract_numeric_for_init<'a>(init: Option<&'a ForStatementInit<'a>>) -> Option<(&'a str, f64)> {
    let ForStatementInit::VariableDeclaration(decl) = init? else {
        return None;
    };
    if decl.declarations.len() != 1 {
        return None;
    }
    let declarator = &decl.declarations[0];
    let BindingPattern::BindingIdentifier(id) = &declarator.id else {
        return None;
    };
    let val = numeric_literal_value(declarator.init.as_ref()?.without_parentheses())?;
    Some((id.name.as_str(), val))
}

fn numeric_literal_value(expr: &Expression<'_>) -> Option<f64> {
    match expr.without_parentheses() {
        Expression::NumericLiteral(lit) => Some(lit.value),
        Expression::UnaryExpression(un) if un.operator == UnaryOperator::UnaryNegation => {
            numeric_literal_value(&un.argument).map(|v| -v)
        }
        _ => None,
    }
}

const fn flip_comparison_op(op: BinaryOperator) -> Option<BinaryOperator> {
    match op {
        BinaryOperator::LessThan => Some(BinaryOperator::GreaterThan),
        BinaryOperator::LessEqualThan => Some(BinaryOperator::GreaterEqualThan),
        BinaryOperator::GreaterThan => Some(BinaryOperator::LessThan),
        BinaryOperator::GreaterEqualThan => Some(BinaryOperator::LessEqualThan),
        BinaryOperator::Inequality => Some(BinaryOperator::Inequality),
        BinaryOperator::StrictInequality => Some(BinaryOperator::StrictInequality),
        _ => None,
    }
}

/// If `if_stmt` is a pre-loop non-empty guard such as `if (!ns.length) throw ...`
/// or `if (ns.length === 0) throw ...`, return the guarded collection name.
pub(super) fn non_empty_guard_target(if_stmt: &IfStatement<'_>) -> Option<String> {
    if !statement_throws(&if_stmt.consequent) {
        return None;
    }
    emptiness_check_target(if_stmt.test.without_parentheses())
}

/// If `call` invokes a shrinking/clearing mutation method (`pop`, `shift`,
/// `splice`, `clear`, `delete`) on an identifier receiver, return that name so
/// its non-empty credit is revoked.
pub(super) fn mutated_collection_target<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return None;
    };
    if !matches!(
        member.property.name.as_str(),
        "pop" | "shift" | "splice" | "clear" | "delete"
    ) {
        return None;
    }
    let Expression::Identifier(id) = member.object.without_parentheses() else {
        return None;
    };
    Some(id.name.as_str())
}

/// If `assign` mutates `ns.length = ...` on an identifier, return `ns`.
pub(super) fn length_assignment_target<'a>(
    assign: &'a oxc_ast::ast::AssignmentExpression<'a>,
) -> Option<&'a str> {
    let oxc_ast::ast::AssignmentTarget::StaticMemberExpression(member) = &assign.left else {
        return None;
    };
    if member.property.name != "length" {
        return None;
    }
    let Expression::Identifier(id) = member.object.without_parentheses() else {
        return None;
    };
    Some(id.name.as_str())
}

/// If `unary` is `delete ns[...]`, return `ns`.
pub(super) fn deleted_element_target<'a>(
    unary: &'a oxc_ast::ast::UnaryExpression<'a>,
) -> Option<&'a str> {
    if unary.operator != UnaryOperator::Delete {
        return None;
    }
    let Expression::ComputedMemberExpression(member) = unary.argument.without_parentheses() else {
        return None;
    };
    let Expression::Identifier(id) = member.object.without_parentheses() else {
        return None;
    };
    Some(id.name.as_str())
}

fn statement_throws(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(block) => block
            .body
            .iter()
            .any(|s| matches!(s, Statement::ThrowStatement(_))),
        _ => false,
    }
}

fn emptiness_check_target(expr: &Expression<'_>) -> Option<String> {
    match expr.without_parentheses() {
        Expression::UnaryExpression(un) if un.operator == UnaryOperator::LogicalNot => {
            length_or_size_owner(&un.argument)
        }
        Expression::BinaryExpression(bin) => {
            if let Some(owner) = length_or_size_owner(&bin.left)
                && let Some(val) = numeric_literal_value(&bin.right)
                && is_zero_length_comparison(bin.operator, val)
            {
                return Some(owner);
            }
            if let Some(owner) = length_or_size_owner(&bin.right)
                && let Some(val) = numeric_literal_value(&bin.left)
                && let Some(flipped) = flip_comparison_op(bin.operator)
                && is_zero_length_comparison(flipped, val)
            {
                return Some(owner);
            }
            None
        }
        _ => None,
    }
}

fn length_or_size_owner(expr: &Expression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(member) = expr.without_parentheses() else {
        return None;
    };
    if !matches!(member.property.name.as_str(), "length" | "size") {
        return None;
    }
    let Expression::Identifier(id) = member.object.without_parentheses() else {
        return None;
    };
    Some(id.name.to_string())
}

fn is_zero_length_comparison(op: BinaryOperator, rhs: f64) -> bool {
    match op {
        BinaryOperator::Equality
        | BinaryOperator::StrictEquality
        | BinaryOperator::LessEqualThan => rhs.abs() <= f64::EPSILON,
        BinaryOperator::LessThan => (rhs - 1.0).abs() <= f64::EPSILON,
        _ => false,
    }
}

/// Tracks whether a test's assertions only execute inside potentially empty loops.
#[derive(Default)]
pub(super) struct LoopAssertionTracker {
    depth: u32,
    inside_loop: u32,
    outside_loop: u32,
    has_count_guard: bool,
}

impl LoopAssertionTracker {
    pub(super) const fn depth(&self) -> u32 {
        self.depth
    }

    pub(super) fn enter_loop(&mut self) {
        self.depth += 1;
    }

    pub(super) fn exit_loop(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    pub(super) fn record_assertion(&mut self) {
        if self.depth > 0 {
            self.inside_loop += 1;
        } else {
            self.outside_loop += 1;
        }
    }

    pub(super) fn mark_count_guard(&mut self) {
        if self.depth == 0 {
            self.has_count_guard = true;
        }
    }

    pub(super) fn evaluate(&self) -> Option<String> {
        if self.inside_loop > 0 && self.outside_loop == 0 && !self.has_count_guard {
            Some("assertions only inside loop without non-empty guard".to_string())
        } else {
            None
        }
    }
}

pub(super) enum AssertionKind {
    Expect {
        matcher: String,
        negated: bool,
        /// The subject of `expect(subject)` is a callback double of the test.
        subject_is_callback_double: bool,
    },
    Other,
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
            | "toHaveBeenCalledOnce"
            | "toHaveBeenCalledTimes"
            | "toHaveBeenCalledWith"
            | "toHaveBeenCalledExactlyOnceWith"
            | "toHaveBeenLastCalledWith"
            | "toHaveBeenNthCalledWith"
            | "toHaveBeenCalledBefore"
            | "toHaveBeenCalledAfter"
            | "toBeCalled"
            | "toBeCalledTimes"
            | "toBeCalledWith"
            | "lastCalledWith"
            | "nthCalledWith"
    )
}

pub(super) fn evaluate_smoke(assertions: &[AssertionKind]) -> Option<String> {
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

pub(super) fn evaluate_mock_call_mirror(assertions: &[AssertionKind]) -> Option<String> {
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
