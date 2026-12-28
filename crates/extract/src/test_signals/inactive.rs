//! Calls that look like a weak test to `low-signal-test`, but that do not run
//! as a test or only stand in for one.

use oxc_ast::ast::{Argument, Expression, Program, Statement};

use super::integrity::is_empty_callback_body;
use super::{TestOrSuiteKind, classify_call_kind, collect_member_chain, extract_callback};

/// Whether a suite or file body skips all its tests with a bare Playwright
/// `test.skip()` or `test.fixme()`. A call with a condition does not count.
pub(super) fn skips_its_tests(statements: &[Statement<'_>]) -> bool {
    statements.iter().any(|statement| {
        let Statement::ExpressionStatement(statement) = statement else {
            return false;
        };
        let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
            return false;
        };
        let is_unconditional = match call.arguments.first() {
            None => true,
            Some(Argument::BooleanLiteral(literal)) => literal.value,
            Some(_) => false,
        };
        is_unconditional
            && collect_member_chain(&call.callee)
                .is_some_and(|chain| matches!(chain.as_slice(), ["test", "skip" | "fixme"]))
    })
}

/// Whether the file declares a function named `it`, `test` or `specify`, as
/// a type test for a compiler does.
pub(super) fn declares_test_function(program: &Program<'_>) -> bool {
    program.body.iter().any(|statement| {
        matches!(
            statement,
            Statement::FunctionDeclaration(function)
                if function
                    .id
                    .as_ref()
                    .is_some_and(|id| matches!(id.name.as_str(), "it" | "test" | "specify"))
        )
    })
}

/// The start offset of the empty test that is the only content of a branch,
/// apart from a `return`. Such a test keeps a runner from a failure on a
/// file without tests, when a condition leaves out the suite:
/// `if (isDev) { it("is skipped", () => {}); return }`.
pub(super) fn branch_placeholder(branch: &Statement<'_>) -> Option<u32> {
    let statements = match branch {
        Statement::BlockStatement(block) => block.body.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (Statement::ExpressionStatement(statement), rest) = statements.split_first()? else {
        return None;
    };
    let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
        return None;
    };
    let is_only_test = rest
        .iter()
        .all(|statement| matches!(statement, Statement::ReturnStatement(_)));
    let is_test = matches!(classify_call_kind(call), Some(TestOrSuiteKind::Test { .. }));
    (is_only_test && is_test && extract_callback(call).is_some_and(is_empty_callback_body))
        .then_some(call.span.start)
}
