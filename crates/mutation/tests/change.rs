//! The public change of a mutant: tokens from a closed vocabulary, never
//! project text.

mod common;

use common::run;
use fallow_mutation::{MutantChange, Operator, SourceKind};

const JS: SourceKind = SourceKind::Js;

/// Every value that a change side can have.
const VOCABULARY: &[&str] = &[
    "",
    "+",
    "-",
    "*",
    "/",
    "%",
    "+=",
    "-=",
    "<",
    "<=",
    ">",
    ">=",
    "==",
    "!=",
    "===",
    "!==",
    "&&",
    "||",
    "??",
    "!",
    "++",
    "--",
    "?.",
    ".",
    "true",
    "false",
    "undefined",
    "void 0",
    "\"\"",
    "''",
    "\"fallow\"",
    "'fallow'",
    "^",
    "$",
    "[",
    "[^",
    "\\d",
    "\\D",
    "\\w",
    "\\W",
    "\\s",
    "\\S",
    "<condition>",
    "<call>",
    "<expression>",
    "<string>",
];

/// A source, an operator, and the expected changes of that operator.
type Case = (
    &'static str,
    Operator,
    &'static [(&'static str, &'static str)],
);

fn changes(source: &str, operator: Operator) -> Vec<(&'static str, &'static str)> {
    run(source, JS)
        .mutants
        .iter()
        .filter(|mutant| mutant.operator == operator)
        .map(|mutant| (mutant.change.from, mutant.change.to))
        .collect()
}

#[test]
fn each_operator_reports_its_tokens() {
    let cases: &[Case] = &[
        ("x = a+-b;", Operator::ArithmeticOperator, &[("+", "-")]),
        ("x += 1;", Operator::ArithmeticOperator, &[("+=", "-=")]),
        (
            "x = a < b;",
            Operator::RelationalOperator,
            &[("<expression>", "false"), ("<", "<="), ("<", "!=")],
        ),
        (
            "x = a < b == c;",
            Operator::RelationalOperator,
            &[
                ("<expression>", "false"),
                ("<", "<="),
                ("<", "!="),
                ("<expression>", "false"),
                ("<expression>", "true"),
                ("==", "!="),
            ],
        ),
        (
            "x = a ?? b ?? c;",
            Operator::LogicalOperator,
            &[("??", "&&"), ("??", "&&")],
        ),
        (
            "if (ready) go();",
            Operator::NegateCondition,
            &[("<condition>", "true"), ("<condition>", "false")],
        ),
        ("x = !a;", Operator::UnaryOperator, &[("!", "")]),
        ("!function () {}();", Operator::UnaryOperator, &[("!", "")]),
        ("i++;", Operator::UpdateOperator, &[("++", "--")]),
        ("save(x);", Operator::RemovedCall, &[("<call>", "void 0")]),
        (
            "const s = z.number().int();",
            Operator::RemovedChainLink,
            &[("<call>", "")],
        ),
        (
            "function f() { return a + b; }",
            Operator::ReturnValue,
            &[("<expression>", "undefined")],
        ),
        ("x = true;", Operator::BooleanLiteral, &[("true", "false")]),
        (
            "x = 'secret';",
            Operator::StringLiteral,
            &[("<string>", "''")],
        ),
        (
            "x = \"\";",
            Operator::StringLiteral,
            &[("\"\"", "\"fallow\"")],
        ),
        ("x = a?.b;", Operator::OptionalChaining, &[("?.", ".")]),
        ("x = 1?.b;", Operator::OptionalChaining, &[("?.", ".")]),
        ("x = a?.[b];", Operator::OptionalChaining, &[("?.", "")]),
        (
            "x = /^[a-z]\\d$/;",
            Operator::RegexLiteral,
            &[("^", ""), ("[", "[^"), ("\\d", "\\D"), ("$", "")],
        ),
        ("x = /[^a]/;", Operator::RegexLiteral, &[("[^", "[")]),
    ];
    assert_changes(cases);
}

#[test]
fn each_class_escape_swaps_to_its_opposite_case() {
    let cases: &[(&str, &str, &str, &str)] = &[
        ("x = /\\d/;", "/\\D/", "\\d", "\\D"),
        ("x = /\\D/;", "/\\d/", "\\D", "\\d"),
        ("x = /\\w/;", "/\\W/", "\\w", "\\W"),
        ("x = /\\W/;", "/\\w/", "\\W", "\\w"),
        ("x = /\\s/;", "/\\S/", "\\s", "\\S"),
        ("x = /\\S/;", "/\\s/", "\\S", "\\s"),
    ];
    for (source, literal, from, to) in cases {
        let got: Vec<_> = run(source, JS)
            .mutants
            .into_iter()
            .filter(|mutant| mutant.operator == Operator::RegexLiteral)
            .map(|mutant| (mutant.replacement, mutant.change))
            .collect();
        assert_eq!(
            got,
            vec![((*literal).to_owned(), MutantChange::new(from, to))],
            "{source}"
        );
    }
}

/// Asserts the sorted changes of one operator for each `(source, operator,
/// want)` case.
fn assert_changes(cases: &[Case]) {
    for (source, operator, want) in cases {
        let mut got = changes(source, *operator);
        let mut want = want.to_vec();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "{source}");
    }
}

#[test]
fn operand_quantifier_template_and_assignment_rules_report_their_tokens() {
    let cases: &[Case] = &[
        (
            "x = /a+b{1,3}/;",
            Operator::RegexLiteral,
            &[("+", ""), ("{n,m}", "{n}")],
        ),
        (
            "x = `a${b}`;",
            Operator::StringLiteral,
            &[("<template>", "``")],
        ),
        ("x = ``;", Operator::StringLiteral, &[("``", "`fallow`")]),
        ("x *= 2;", Operator::ArithmeticOperator, &[("*=", "/=")]),
        ("x ??= y;", Operator::LogicalOperator, &[("??=", "&&=")]),
        ("x = -a;", Operator::UnaryOperator, &[("-", ""), ("-", "+")]),
        ("x = ~a;", Operator::UnaryOperator, &[("~", "")]),
        (
            "for (;;) { break; }",
            Operator::NegateCondition,
            &[("<condition>", "false")],
        ),
        (
            "x = a < b && c;",
            Operator::NegateCondition,
            &[("<condition>", "true")],
        ),
        (
            "const f = () => a;",
            Operator::ReturnValue,
            &[("<expression>", "undefined")],
        ),
    ];
    assert_changes(cases);
}

#[test]
fn a_change_never_contains_project_text() {
    let source = r#"
export function check(items, limit, secretName) {
  let count = 0;
  for (let i = 0; i < items.length; i++) {
    if ((items[i]?.active && !items[i].hidden) || (secretName ?? limit)) {
      count += secretName.length * 2;
    }
  }
  notify("secret message", /secret[0-9]+\w$/);
  if (secretName) return secretName === "secret" ? true : -limit;
  return (count > limit) == (count <= 3);
}
"#;
    let result = run(source, JS);
    assert!(result.mutants.len() > 20, "{}", result.mutants.len());
    for mutant in &result.mutants {
        let MutantChange { from, to } = mutant.change;
        for side in [from, to] {
            assert!(
                VOCABULARY.contains(&side),
                "{} gives {side:?}",
                mutant.operator
            );
        }
    }
}
