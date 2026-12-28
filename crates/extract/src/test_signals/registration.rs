//! The filter that keeps files without tests out of the test walk.

use oxc_ast::AstKind;
use oxc_semantic::{NodeId, Semantic};
use oxc_span::GetSpan;

use super::{Each, TestOrSuiteKind, classify_call_kind, extract_callback};

/// The functions that declare a test or a suite. Every match comes from a
/// call that starts with one of these names.
const TEST_ROOTS: [&str; 6] = ["it", "test", "specify", "describe", "context", "suite"];

/// Whether a file has a call that the rule reads. For other files
/// [`super::collect`] gives `None`, so they need no walk.
///
/// The names alone do not decide this: `context` and `test` are also common
/// names for parameters and variables.
pub fn registers_tests(semantic: &Semantic<'_>) -> bool {
    let scoping = semantic.scoping();
    let starts_test =
        |&reference: &_| starts_test_call(semantic, scoping.get_reference(reference).node_id());
    TEST_ROOTS.iter().any(|name| {
        scoping
            .root_unresolved_references()
            .get(*name)
            .is_some_and(|references| references.iter().any(starts_test))
    }) || scoping
        .symbol_ids()
        .filter(|&symbol| TEST_ROOTS.contains(&scoping.symbol_name(symbol)))
        .any(|symbol| {
            scoping
                .get_resolved_reference_ids(symbol)
                .iter()
                .any(starts_test)
        })
}

/// Whether the identifier at `node` is the start of the callee of a test
/// call with a callback, or of a suite call with an `.each` table.
fn starts_test_call(semantic: &Semantic<'_>, mut node: NodeId) -> bool {
    let nodes = semantic.nodes();
    loop {
        let child_span = nodes.kind(node).span();
        node = nodes.parent_id(node);
        match nodes.kind(node) {
            AstKind::ParenthesizedExpression(_) | AstKind::StaticMemberExpression(_) => {}
            AstKind::CallExpression(call) if call.callee.span() == child_span => {
                match classify_call_kind(call) {
                    Some(TestOrSuiteKind::Test { .. }) if extract_callback(call).is_some() => {
                        return true;
                    }
                    Some(TestOrSuiteKind::Suite {
                        each: Each::Table(_),
                    }) => return true,
                    _ => {}
                }
            }
            _ => return false,
        }
    }
}
