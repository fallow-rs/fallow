//! The names in the callee of a call.

use oxc_ast::ast::{CallExpression, Expression};

/// The names of a plain member chain: `a.b.c` gives `["a", "b", "c"]`.
pub(super) fn collect_member_chain<'b>(expr: &'b Expression<'_>) -> Option<Vec<&'b str>> {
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

/// The first name of the chain that [`collect_member_chain`] gives. It
/// allocates nothing, so a check of every call in a file reads it first.
pub(super) fn member_chain_root<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    let mut current = expr.without_parentheses();
    loop {
        match current {
            Expression::Identifier(id) => return Some(id.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                current = member.object.without_parentheses();
            }
            _ => return None,
        }
    }
}

/// The first name of the callee of a test or suite call. For an `.each` call
/// it is the root of the inner call.
pub(super) fn registration_root<'b>(call: &'b CallExpression<'_>) -> Option<&'b str> {
    match call.callee.without_parentheses() {
        Expression::CallExpression(inner) => member_chain_root(&inner.callee),
        callee => member_chain_root(callee),
    }
}

/// Whether `name` declares a test or a suite, also a skipped one.
pub(super) fn is_test_or_suite_name(name: &str) -> bool {
    matches!(
        name,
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
    )
}

pub(super) fn is_hook_name(name: &str) -> bool {
    matches!(name, "beforeEach" | "afterEach" | "beforeAll" | "afterAll")
}
