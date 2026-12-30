use super::{Candidate, EditPart, collect};
use crate::{Operator, SourceKind, parse_text};

fn candidate(source: &str, operator: Operator, replacement: &str) -> Candidate {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_text(&allocator, source, SourceKind::Ts);
    assert!(!parsed.diagnostics.has_errors());
    collect(
        &parsed.program,
        source,
        &std::collections::BTreeMap::new(),
        false,
    )
    .sites
    .into_iter()
    .flat_map(|site| site.candidates)
    .find(|c| c.operator == operator && c.replacement == replacement)
    .unwrap_or_else(|| panic!("missing {operator:?} replacement {replacement:?} for {source}"))
}

#[test]
fn unary_removal_wraps_the_original_operand_before_the_statement_guard() {
    let source = "!café();";
    let c = candidate(source, Operator::UnaryOperator, "(café())");
    assert!(matches!(
        c.edit.0.as_slice(),
        [
            EditPart::Text(_),
            EditPart::Source((1, 8)),
            EditPart::Text(_)
        ]
    ));
    let guarded = crate::guard_statement_start(source, &[0].into(), c.region, c.replacement);
    assert_eq!(guarded, "void 0, (café())");
}

#[test]
fn suffix_deletions_keep_the_receiver_once() {
    for (source, operator, kept) in [
        (
            "const x = a /* left */ ?? b;",
            Operator::NullishFallback,
            "a /* left */ ",
        ),
        (
            "const x = f() /* call */ .g();",
            Operator::RemovedChainLink,
            "f() /* call */ ",
        ),
        ("const x = name.trim();", Operator::MethodExpression, "name"),
    ] {
        let c = candidate(source, operator, "");
        assert!(matches!(c.edit.0.as_slice(), [EditPart::Source((10, end))] if *end == c.region.0));
        assert_eq!(c.edit.render(source, (10, c.region.1)), kept);
    }
}

#[test]
fn nested_operators_copy_operands_and_comments_from_source() {
    for (source, operator, expected) in [
        (
            "a && b /* c */ || d",
            Operator::LogicalOperator,
            "(a && b) /* c */ && d",
        ),
        ("a < b < c", Operator::RelationalOperator, "(a != b)"),
    ] {
        let c = candidate(source, operator, expected);
        let renamed = source.replace('a', "x").replace('b', "y");
        assert_eq!(
            c.edit.render(&renamed, c.region),
            expected.replace('a', "x").replace('b', "y")
        );
    }
}

#[test]
fn token_padding_stays_out_of_the_edit() {
    for (source, operator, token, replacement) in [
        ("a+-b", Operator::ArithmeticOperator, "-", "- "),
        ("a+-b", Operator::UnaryOperator, "+", " +"),
        ("function f(){return!a}", Operator::UnaryOperator, "", " "),
        ("1?.x", Operator::OptionalChaining, ".", " ."),
    ] {
        let c = candidate(source, operator, replacement);
        assert_eq!(c.edit.render(source, c.region), token);
    }
}

#[test]
fn revert_keeps_the_current_inner_function_as_source() {
    let source = "function f(){function g(){return 2} return g()+2}";
    let base = "function f(){function g(){return 1} return g()+1}";
    let allocator = oxc_allocator::Allocator::default();
    let head = parse_text(&allocator, source, SourceKind::Ts);
    let old = parse_text(&allocator, base, SourceKind::Ts);
    let reverts = crate::revert::reverts(
        &head.program,
        source,
        &old.program,
        base,
        &mut crate::owner::Owners::default(),
    );
    let outer = &reverts.candidates[0];
    assert!(matches!(
        outer.edit.0.as_slice(),
        [
            EditPart::Text(_),
            EditPart::Source((13, 35)),
            EditPart::Text(_)
        ]
    ));
    assert_eq!(
        outer.edit.render(source, outer.region),
        "function g(){return 2} return g()+1"
    );
}
