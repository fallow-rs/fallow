//! The `reverted-change` operator: the body of a changed function becomes its
//! text at the base ref.

#![expect(clippy::expect_used, reason = "tests expect to keep the setup short")]

mod common;

use std::sync::Arc;

use fallow_mutation::{
    Instrumented, MutationOptions, Operator, RevertSkipReason, SourceKind, instrument,
};

const JS: SourceKind = SourceKind::Js;
const TS: SourceKind = SourceKind::Ts;

fn reverts(head: &str, base: &str, kind: SourceKind) -> Instrumented {
    let options = MutationOptions {
        operators: vec![Operator::RevertedChange],
        base_source: Some(Arc::from(base)),
        ..MutationOptions::default()
    };
    common::run_with(head, kind, &options)
}

/// The mutated programs, in source order.
fn reverted(head: &str, base: &str) -> Vec<String> {
    reverts(head, base, JS)
        .mutants
        .iter()
        .map(|mutant| common::apply(head, mutant))
        .collect()
}

#[test]
fn a_changed_function_body_reverts_to_the_base_body() {
    let base = "export function total(a, b) {\n  return a + b;\n}\n";
    let head = "export function total(a, b) {\n  return a + b + 1;\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
    let result = reverts(head, base, JS);
    let mutant = &result.mutants[0];
    assert_eq!(mutant.operator, Operator::RevertedChange);
    assert_eq!(
        mutant
            .enclosing_function
            .as_ref()
            .and_then(|f| f.name.as_deref()),
        Some("total")
    );
    assert_eq!(mutant.change.from, "<function body>");
    assert_eq!(mutant.change.to, "<base body>");
    assert!(result.reverts_skipped.is_empty());
}

#[test]
fn an_unchanged_function_gives_no_mutant() {
    let base = "function a() { return 1; }\nfunction b() { return 2; }\n";
    let head = "function a() { return 1; }\nfunction b() { return 3; }\n";
    assert_eq!(
        reverted(head, base),
        vec!["function a() { return 1; }\nfunction b() { return 2; }\n".to_owned()]
    );
}

#[test]
fn comments_and_white_space_are_not_a_change() {
    let base = "function a(x) {\n  return x * 2;\n}\n";
    let head = "function a(x) {\n  // double it\n  return x  *  2;\n}\n";
    assert!(reverts(head, base, JS).mutants.is_empty());
}

#[test]
fn a_change_in_a_named_inner_function_reverts_only_the_inner_function() {
    let base = "function outer() {\n  function inner() { return 1; }\n  return inner();\n}\n";
    let head = "function outer() {\n  function inner() { return 2; }\n  return inner();\n}\n";
    let result = reverts(head, base, JS);
    let names: Vec<_> = result
        .mutants
        .iter()
        .map(|mutant| {
            mutant
                .enclosing_function
                .as_ref()
                .and_then(|f| f.name.clone())
        })
        .collect();
    assert_eq!(names, vec![Some("inner".to_owned())]);
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn a_change_in_an_anonymous_callback_reverts_the_named_function_around_it() {
    let base = "const run = (xs) => {\n  return xs.map((x) => x + 1);\n};\n";
    let head = "const run = (xs) => {\n  return xs.map((x) => x + 2);\n};\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn class_methods_pair_by_class_and_method_name() {
    let base = "class Cart {\n  total() { return 1; }\n  static total() { return 2; }\n}\nclass Other {\n  total() { return 3; }\n}\n";
    let head = "class Cart {\n  total() { return 1; }\n  static total() { return 20; }\n}\nclass Other {\n  total() { return 3; }\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn object_methods_pair_by_object_and_key() {
    let base = "export const api = {\n  get(id) { return id; },\n  put: (id) => id,\n};\n";
    let head = "export const api = {\n  get(id) { return id; },\n  put: (id) => -id,\n};\n";
    let programs = reverted(head, base);
    assert_eq!(programs.len(), 1);
    assert!(programs[0].contains("put: (id) => (id)"), "{}", programs[0]);
}

#[test]
fn a_new_function_gives_no_mutant() {
    let base = "function a() { return 1; }\n";
    let head = "function a() { return 1; }\nfunction b() { return 2; }\n";
    assert!(reverts(head, base, JS).mutants.is_empty());
}

#[test]
fn a_name_that_occurs_twice_gives_no_pair() {
    let base = "if (x) { var f = () => 1; } else { var f = () => 2; }\n";
    let head = "if (x) { var f = () => 3; } else { var f = () => 2; }\n";
    assert!(reverts(head, base, JS).mutants.is_empty());
}

#[test]
fn a_removed_statement_is_restored_without_an_added_line() {
    let base = "function check(x) {\n  if (x < 0) return 0;\n  return x;\n}\n";
    let head = "function check(x) {\n  return x;\n}\n";
    // The diff of this change has no added line in the function; the run
    // gives the operator only the base text, and the ranges of the added
    // lines do not filter it.
    let options = MutationOptions {
        operators: vec![Operator::RevertedChange],
        base_source: Some(Arc::from(base)),
        ranges: Some(Vec::new()),
        ..MutationOptions::default()
    };
    let result = common::run_with(head, JS, &options);
    assert_eq!(result.mutants.len(), 1);
    assert_eq!(common::apply(head, &result.mutants[0]), base);
}

#[test]
fn a_concise_arrow_reverts_its_expression() {
    let base = "export const f = (a) => a * 2;\n";
    let head = "export const f = (a) => a * 3;\n";
    assert_eq!(
        reverted(head, base),
        vec!["export const f = (a) => (a * 2);\n".to_owned()]
    );
}

#[test]
fn a_block_body_can_revert_to_a_concise_base_body() {
    let base = "export const f = (a) => a * 2;\n";
    let head = "export const f = (a) => {\n  return a * 3;\n};\n";
    assert_eq!(
        reverted(head, base),
        vec!["export const f = (a) => {return (a * 2);};\n".to_owned()]
    );
}

#[test]
fn a_body_with_declarations_keeps_valid_code() {
    let base = "export function f(a) {\n  const b = a + 1;\n  function g() { return b; }\n  return g();\n}\n";
    let head = "export function f(a) {\n  const b = a + 2;\n  function g() { return b; }\n  return g();\n}\n";
    let result = reverts(head, base, JS);
    assert_eq!(result.mutants.len(), 1);
    assert!(result.code.contains("const b = a + 1;"), "{}", result.code);
}

#[test]
fn each_changed_function_without_a_mutant_has_a_skip_reason() {
    let base = concat!(
        "function sig(a) { return a; }\n",
        "async function kind() { return 1; }\n",
        "const form = () => { return 1; };\n",
        "function strict() { 'use strict'; return 1; }\n",
        "function empty() { return 1; }\n",
    );
    let head = concat!(
        "function sig(a, b) { return a + b; }\n",
        "function kind() { return 2; }\n",
        "const form = () => 2;\n",
        "function strict() { return 2; }\n",
        "function empty() {}\n",
    );
    let result = reverts(head, base, JS);
    assert!(result.mutants.is_empty());
    let reasons: Vec<_> = result
        .reverts_skipped
        .iter()
        .map(|skip| {
            (
                skip.function.name.clone().unwrap_or_default(),
                skip.line,
                skip.reason,
            )
        })
        .collect();
    assert_eq!(
        reasons,
        vec![
            ("sig".to_owned(), 1, RevertSkipReason::SignatureChanged),
            ("kind".to_owned(), 2, RevertSkipReason::KindChanged),
            ("form".to_owned(), 3, RevertSkipReason::BodyFormChanged),
            ("strict".to_owned(), 4, RevertSkipReason::DirectivesChanged),
            ("empty".to_owned(), 5, RevertSkipReason::EmptyBody),
        ]
    );
}

#[test]
fn typescript_keeps_its_types_in_the_base_body() {
    let base = "export function f(a: number): number {\n  const b: number = a;\n  return b;\n}\n";
    let head =
        "export function f(a: number): number {\n  const b: number = a;\n  return b + 1;\n}\n";
    let result = reverts(head, base, TS);
    assert_eq!(result.mutants.len(), 1);
    assert_eq!(common::apply(head, &result.mutants[0]), base);
}

#[test]
fn the_operator_needs_a_base_text_and_the_base_must_parse() {
    let head = "function a() { return 2; }\n";
    let options = MutationOptions {
        operators: vec![Operator::RevertedChange],
        ..MutationOptions::default()
    };
    assert!(common::run_with(head, JS, &options).mutants.is_empty());
    assert!(
        reverts(head, "function a() { return (; }\n", JS)
            .mutants
            .is_empty()
    );
}

#[test]
fn the_base_text_does_not_reach_a_run_without_the_operator() {
    let base = "function a() { return 1; }\n";
    let head = "function a() { return 2; }\n";
    let options = MutationOptions {
        base_source: Some(Arc::from(base)),
        ..MutationOptions::default()
    };
    let result = common::run_with(head, JS, &options);
    assert!(
        result
            .mutants
            .iter()
            .all(|mutant| mutant.operator != Operator::RevertedChange)
    );
    let plain = instrument(head, "src/fixture.ts", JS, &MutationOptions::default());
    assert_eq!(Ok(result.code), plain.map(|plain| plain.code));
}

#[test]
fn the_revert_shares_the_site_of_the_block_statement_mutant() {
    let base = "function a(x) {\n  return x;\n}\n";
    let head = "function a(x) {\n  return -x;\n}\n";
    let options = MutationOptions {
        operators: vec![Operator::BlockStatement, Operator::RevertedChange],
        base_source: Some(Arc::from(base)),
        ..MutationOptions::default()
    };
    let result = common::run_with(head, JS, &options);
    let operators: Vec<_> = result
        .mutants
        .iter()
        .map(|mutant| mutant.operator)
        .collect();
    assert_eq!(
        operators,
        vec![Operator::BlockStatement, Operator::RevertedChange]
    );
    assert_eq!(
        result.code.matches("{if (typeof").count(),
        1,
        "{}",
        result.code
    );
}

#[test]
fn ids_are_stable_across_runs() {
    let base = "function a(x) {\n  return x;\n}\n";
    let head = "function a(x) {\n  return -x;\n}\n";
    let first = reverts(head, base, JS);
    let second = reverts(head, base, JS);
    assert_eq!(first, second);
}

fn skip_reasons(result: &Instrumented) -> Vec<RevertSkipReason> {
    result
        .reverts_skipped
        .iter()
        .map(|skip| skip.reason)
        .collect()
}

#[test]
fn a_var_that_only_one_body_declares_is_a_skip() {
    let base = "const value = 7;\nfunction f() {\n  var value = 1;\n  return value;\n}\n";
    let head = "const value = 7;\nfunction f() {\n  return value;\n}\n";
    let result = reverts(head, base, JS);
    assert!(result.mutants.is_empty());
    assert_eq!(
        skip_reasons(&result),
        vec![RevertSkipReason::HoistingChanged]
    );
}

#[test]
fn a_private_name_that_the_head_class_lost_is_a_skip() {
    let base = "class A {\n  #value = 1;\n  get value() { return this.#value; }\n}\n";
    let head = "class A {\n  get value() { return 2; }\n}\n";
    let result = reverts(head, base, JS);
    assert!(result.mutants.is_empty());
    assert_eq!(
        skip_reasons(&result),
        vec![RevertSkipReason::BaseDoesNotFit]
    );
}

#[test]
fn a_super_call_in_a_class_that_lost_its_parent_is_a_skip() {
    let base = "class B {}\nclass A extends B {\n  constructor() { super(); this.x = 1; }\n}\n";
    let head = "class B {}\nclass A {\n  constructor() { this.x = 2; }\n}\n";
    let result = reverts(head, base, JS);
    assert!(result.mutants.is_empty());
    assert_eq!(
        skip_reasons(&result),
        vec![RevertSkipReason::BaseDoesNotFit]
    );
}

#[test]
fn white_space_inside_a_literal_is_a_change() {
    let base = "function f() {\n  return \"a  b\";\n}\n";
    let head = "function f() {\n  return \"a b\";\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
    let base = "function f() {\n  return `a  ${x}`;\n}\n";
    let head = "function f() {\n  return `a ${x}`;\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn a_line_break_that_ends_a_return_is_a_change() {
    let base = "function f(x) {\n  return x;\n}\n";
    let head = "function f(x) {\n  return\n  x;\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn white_space_around_an_operator_is_not_a_change() {
    let base = "function f(x) {\n  return x+1;\n}\n";
    let head = "function f(x) {\n  return x + 1;\n}\n";
    assert!(reverts(head, base, JS).mutants.is_empty());
    let base = "function f(x) {\n  return g(\n    x\n  );\n}\n";
    let head = "function f(x) {\n  return g(x);\n}\n";
    assert!(reverts(head, base, JS).mutants.is_empty());
}

#[test]
fn an_arrow_and_a_function_expression_do_not_pair() {
    let base = "const f = function (x) {\n  return arguments.length;\n};\n";
    let head = "const f = (x) => {\n  return 1;\n};\n";
    let result = reverts(head, base, JS);
    assert!(result.mutants.is_empty());
    assert_eq!(skip_reasons(&result), vec![RevertSkipReason::KindChanged]);
}

#[test]
fn an_outer_revert_keeps_the_head_text_of_a_paired_inner_function() {
    let base = "function outer() {\n  function inner() { return 1; }\n  return inner();\n}\n";
    let head = "function outer() {\n  function inner() { return 2; }\n  return inner() + 0;\n}\n";
    let result = reverts(head, base, JS);
    let outer = result
        .mutants
        .iter()
        .find(|mutant| {
            mutant
                .enclosing_function
                .as_ref()
                .and_then(|f| f.name.as_deref())
                == Some("outer")
        })
        .expect("the outer revert");
    assert!(
        outer.replacement.contains("return 2;"),
        "{}",
        outer.replacement
    );
    assert!(
        outer.replacement.contains("return inner();"),
        "{}",
        outer.replacement
    );
    assert_eq!(result.mutants.len(), 2);
}

#[test]
fn a_typescript_wrapper_keeps_the_binding_name() {
    let base =
        "type Fn = (x: number) => number;\nexport const f = ((x: number) => x + 1) satisfies Fn;\n";
    let head =
        "type Fn = (x: number) => number;\nexport const f = ((x: number) => x + 2) satisfies Fn;\n";
    let result = reverts(head, base, TS);
    assert_eq!(result.mutants.len(), 1);
    assert_eq!(result.mutants[0].operator, Operator::RevertedChange);
    assert_eq!(result.mutants[0].replacement, "(x + 1)");
}

#[test]
fn a_change_in_an_inner_function_without_a_pair_belongs_to_the_outer_function() {
    let base = "function outer(c) {\n  if (c) {\n    const g = () => 1;\n    return g();\n  } else {\n    const g = () => 2;\n    return g();\n  }\n}\n";
    let head = "function outer(c) {\n  if (c) {\n    const g = () => 1;\n    return g();\n  } else {\n    const g = () => 3;\n    return g();\n  }\n}\n";
    assert_eq!(reverted(head, base), vec![base.to_owned()]);
}

#[test]
fn a_revert_with_the_text_of_another_operator_keeps_its_own_mutant() {
    let base = "function f() {}\n";
    let head = "function f() {\n  return 1;\n}\n";
    let options = MutationOptions {
        operators: vec![Operator::BlockStatement, Operator::RevertedChange],
        base_source: Some(Arc::from(base)),
        ..MutationOptions::default()
    };
    let result = common::run_with(head, JS, &options);
    let operators: Vec<_> = result
        .mutants
        .iter()
        .map(|mutant| mutant.operator)
        .collect();
    assert_eq!(
        operators,
        vec![Operator::BlockStatement, Operator::RevertedChange]
    );
}

#[test]
fn a_base_body_with_only_a_directive_keeps_its_prologue() {
    let base = "function f() { 'use strict'; }\n";
    let head = "function f() { 'use strict'; return 1; }\n";
    let result = reverts(head, base, JS);
    assert!(
        result.reverts_skipped.is_empty(),
        "{:?}",
        result.reverts_skipped
    );
    assert_eq!(result.mutants.len(), 1);
    assert_eq!(result.mutants[0].replacement, "");
}

#[test]
fn each_revert_records_the_span_of_its_base_function() {
    let base = "// header\nfunction total(a, b) {\n  return a + b;\n}\n";
    let head = "function total(a, b) {\n  return a - b;\n}\n";
    let result = reverts(head, base, JS);
    let id = &result.mutants[0].id;
    let start = u32::try_from(base.find("function total").expect("base")).expect("small");
    assert_eq!(result.revert_bases.get(id).map(|span| span.0), Some(start));
}

#[test]
fn reverts_keep_their_owner_in_skipped_logger_arguments() {
    let source = "console.log(function log(){ const a=()=>true; const b=()=>true; });";
    let only_b = source.replace("const a=()=>true; ", "");
    let plan = |head: &str| reverts(head, &head.replace("true", "false"), JS);
    let full = plan(source);
    let second = plan(&only_b);
    assert_eq!(full.mutants.len(), 2);
    assert_eq!(second.mutants.len(), 1);
    assert_eq!(full.mutants[1].id, second.mutants[0].id);
}
