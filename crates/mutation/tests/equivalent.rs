//! The rules that leave out an equivalent mutant: which mutants they skip,
//! which they must keep, and a value grid that runs each skipped edit.

mod common;

use common::{apply, run_node, run_with};
use fallow_mutation::{Instrumented, MutationOptions, Operator, SkipReason, SourceKind};

const JS: SourceKind = SourceKind::Js;

fn all_operators() -> MutationOptions {
    MutationOptions {
        operators: Operator::ALL.to_vec(),
        ..MutationOptions::default()
    }
}

fn run_all(source: &str) -> Instrumented {
    run_with(source, JS, &all_operators())
}

/// `original -> replacement (reason)` of each skipped mutant.
fn skipped(source: &str) -> Vec<String> {
    run_all(source)
        .skipped
        .iter()
        .map(|entry| {
            format!(
                "{} -> {} ({})",
                entry.mutant.original,
                entry.mutant.replacement,
                entry.reason.as_str()
            )
        })
        .collect()
}

fn assert_skips(cases: &[(&str, &[&str])]) {
    for (source, expected) in cases {
        assert_eq!(skipped(source), *expected, "{source}");
    }
}

#[test]
fn identity_operand_skips_only_a_right_unit_or_zero_shift() {
    assert_skips(&[
        ("y = x * 1;", &["* -> / (identity-operand)"]),
        ("y = x / (-1);", &["/ -> * (identity-operand)"]),
        ("y = x * -1n;", &["* -> / (identity-operand)"]),
        ("x /= 1n;", &["/= -> *= (identity-operand)"]),
        ("x <<= 0;", &["<<= -> >>= (identity-operand)"]),
        ("x >>= 0n;", &[">>= -> <<= (identity-operand)"]),
        ("y = 1 * x;", &[]),
        ("y = 1 / x;", &[]),
        ("y = x + 0;", &[]),
        ("y = x - 0;", &[]),
        ("y = x >>> 0;", &[]),
        ("x += 0;", &[]),
        ("x <<= 1;", &[]),
        ("y = x * 2;", &[]),
        ("y = x % 1;", &[]),
        ("y = x * one;", &[]),
        ("y = x * +true;", &[]),
    ]);
}

#[test]
fn literal_truth_skips_a_constant_test_and_a_repeated_flip() {
    assert_skips(&[
        ("while (1) { f(); }", &["1 -> true (literal-truth)"]),
        (
            "if (\"a\") { f(); }",
            &[
                "\"a\" -> \"\" (literal-truth)",
                "\"a\" -> true (literal-truth)",
            ],
        ),
        ("if (x && \"a\") { f(); }", &[]),
        // The value of the literal leaves the expression.
        ("y = x || \"a\";", &[]),
        ("if (f(\"a\")) { g(); }", &[]),
        ("if (x ?? \"a\") { g(); }", &[]),
    ]);
}

#[test]
fn literal_truth_keeps_each_edit_of_a_run_with_one_operator() {
    let source = "if (\"a\") { f(); }\nwhile (1) { g(); }";
    for operator in [Operator::StringLiteral, Operator::NegateCondition] {
        let result = run_with(
            source,
            JS,
            &MutationOptions {
                operators: vec![operator],
                ..MutationOptions::default()
            },
        );
        assert!(result.skipped.is_empty(), "{operator}");
        assert!(!result.mutants.is_empty(), "{operator}");
    }
}

/// The exclusion of a mutant must not bring back the edit that repeats it:
/// the second pass of a plan excludes the pruned mutants of the first pass.
#[test]
fn an_excluded_partner_keeps_the_repeated_flip_skipped() {
    let source = "if (\"a\") { f(); }";
    let first = run_all(source);
    let partner: Vec<_> = first
        .mutants
        .iter()
        .filter(|mutant| mutant.operator == Operator::NegateCondition)
        .map(|mutant| mutant.id.clone())
        .collect();
    assert_eq!(partner.len(), 1);
    let second = run_with(
        source,
        JS,
        &MutationOptions {
            excluded: partner.into_iter().collect(),
            ..all_operators()
        },
    );
    assert_eq!(first.skipped, second.skipped);
    assert_eq!(first.mutants.len(), second.mutants.len() + 1);
}

#[test]
fn void_operand_skips_only_a_literal_operand() {
    assert_skips(&[
        ("y = void \"a\";", &["\"a\" -> \"\" (void-operand)"]),
        ("y = void (true);", &["true -> false (void-operand)"]),
        ("y = void f(\"a\");", &[]),
        ("y = void (x = \"a\");", &[]),
        ("y = void o[\"a\"];", &[]),
        ("y = void `${f()}`;", &[]),
        ("y = void \"a\".b;", &[]),
    ]);
}

#[test]
fn bare_string_skips_only_a_statement_whose_value_nothing_reads() {
    assert_skips(&[
        (
            "function f() { g(); \"a\"; }",
            &["\"a\" -> \"\" (bare-string)"],
        ),
        ("g();\n\"a\";\nexport {};", &["\"a\" -> \"\" (bare-string)"]),
        // The completion value of a script is observable.
        ("g();\n\"a\";", &[]),
        ("function f() { \"use strict\"; g(); }", &[]),
        ("\"use client\";\nexport {};", &[]),
        ("g();\n\"use client\";\nexport {};", &[]),
        ("function f() { g(); `${g()}`; }", &[]),
        ("const f = () => \"a\";\nexport {};", &[]),
    ]);
}

#[test]
fn proven_comparison_skips_only_literals_of_one_type() {
    assert_skips(&[
        (
            "y = 1 < 2;",
            &["< -> <= (proven-comparison)", "< -> != (proven-comparison)"],
        ),
        (
            "y = \"a\" === \"b\";",
            &[
                "\"a\" -> \"\" (proven-comparison)",
                "\"a\" === \"b\" -> false (proven-comparison)",
                "\"b\" -> \"\" (proven-comparison)",
            ],
        ),
        // U+FF5E sorts after a surrogate pair in UTF-16, not in UTF-8.
        (
            "y = \"\u{ff5e}\" > \"\u{1f600}\";",
            &[
                "> -> >= (proven-comparison)",
                "> -> != (proven-comparison)",
                "\"\u{1f600}\" -> \"\" (proven-comparison)",
            ],
        ),
        (
            "y = 9n < 10n;",
            &["< -> <= (proven-comparison)", "< -> != (proven-comparison)"],
        ),
        ("y = 1 < \"2\";", &[]),
        ("y = NaN === NaN;", &[]),
        ("y = x === x;", &[]),
        ("y = `${x}` === \"a\";", &[]),
        ("y = {} === {};", &[]),
        ("y = -1 < 2;", &[]),
    ]);
}

#[test]
fn never_nullish_skips_only_the_fallback_of_a_non_nullish_operand() {
    for left in [
        "1",
        "(function named() {})",
        "class Named {}",
        "\"\"",
        "{}",
        "[]",
        "new C()",
        "`${x}`",
        "x + 1",
        "x < 1",
        "typeof x",
        "!x",
        "-x",
        "x++",
        "(c ? 1 : [])",
    ] {
        let source = format!("y = {left} ?? z;");
        let result = run_all(&source);
        let fallback = |operator| {
            result
                .skipped
                .iter()
                .any(|entry| entry.mutant.operator == operator)
        };
        assert!(fallback(Operator::NullishFallback), "{source}");
        assert!(!fallback(Operator::LogicalOperator), "{source}");
    }
    for left in [
        "x",
        "(() => {})",
        "(function () {})",
        "class {}",
        "null",
        "f()",
        "x.y",
        "x?.y",
        "void x",
        "(c ? 1 : x)",
        "(x, y)",
        "(x || 1)",
        "(x = 1)",
    ] {
        let source = format!("y = {left} ?? z;");
        assert_keeps_fallback(&source);
    }
}

/// The run has the `nullish-fallback` mutant of `source`.
fn assert_keeps_fallback(source: &str) {
    let result = run_all(source);
    assert!(
        result
            .skipped
            .iter()
            .all(|entry| entry.reason != SkipReason::NeverNullish),
        "{source}"
    );
    assert!(
        result
            .mutants
            .iter()
            .any(|mutant| mutant.operator == Operator::NullishFallback),
        "{source}"
    );
}

/// A string alone can become a directive. An `await` at the top level makes
/// the module asynchronous, and `import.meta` makes the file a module. Both
/// have this effect also in a fallback that never runs.
#[test]
fn the_removal_of_a_fallback_that_changes_the_program_mode_is_no_skip() {
    for source in [
        "function f() { \"use strict\" ?? 0; return this; }",
        "function f() { (\"use strict\") ?? 0; return this; }",
        "y = 1 ?? await 1;",
        "y = 1 ?? [await z];",
        "y = 1 ?? import.meta;",
        "y = 1 ?? (() => import.meta.url);",
    ] {
        assert_keeps_fallback(source);
    }
    for source in [
        "async function f() { return 1 ?? await z; }",
        "y = 1 ?? (async () => { await z; });",
        "y = \"use strict\" ?? 0;",
    ] {
        assert!(
            run_all(source)
                .skipped
                .iter()
                .any(|entry| entry.reason == SkipReason::NeverNullish),
            "{source}"
        );
    }
}

/// `const C = class {} ?? 0` gives the class the name `""`, and
/// `const C = class {}` gives it the name `"C"`. The declaration with a named
/// class is the control: the removal of its fallback changes no name.
#[test]
fn the_removal_of_a_fallback_that_names_a_function_is_no_skip() {
    let fallback = |declaration: &str| {
        let source = format!("{declaration}\nconsole.log(v.n ?? v.name);");
        let options = MutationOptions {
            operators: vec![Operator::NullishFallback],
            ..MutationOptions::default()
        };
        let result = run_with(&source, JS, &options);
        // The second `??` is in the `console.log` call, which gives no mutant.
        assert_eq!(result.mutants.len() + result.skipped.len(), 1, "{source}");
        let skipped = result.skipped.first().map(|entry| &entry.mutant);
        let mutant = skipped.or_else(|| result.mutants.first());
        let mutated = mutant
            .map(|mutant| apply(&source, mutant))
            .unwrap_or_default();
        let same = run_node(&source) == run_node(&mutated);
        (skipped.is_some(), same)
    };
    for declaration in [
        "const v = class { static n = this.name } ?? 0;",
        "const v = (() => {}) ?? 0;",
        "const v = function () {} ?? 0;",
        "const { v = class {} ?? 0 } = {};",
    ] {
        let (skipped, same) = fallback(declaration);
        assert!(!skipped, "{declaration}");
        assert!(!same || run_node("").is_none(), "{declaration}");
    }
    assert_eq!(
        fallback("const v = class Named { static n = this.name } ?? 0;"),
        (true, true)
    );
}

/// A saved report names a mutant by its id. The operators of the run that
/// found it can differ from the operators of the next run.
#[test]
fn a_requested_mutant_is_never_skipped() {
    let source = "if (\"a\") { f(); }\ny = x * 1;";
    let before = run_all(source);
    assert_eq!(before.skipped.len(), 3);
    for entry in &before.skipped {
        let id = &entry.mutant.id;
        let result = run_with(
            source,
            JS,
            &MutationOptions {
                requested: std::iter::once(id.clone()).collect(),
                ..all_operators()
            },
        );
        assert_eq!(result.skipped.len(), 2);
        assert!(result.mutants.contains(&entry.mutant), "{id}");
        assert!(result.code.contains(id.as_str()), "{id}");
    }
}

/// A recheck runs with the default operators, and its mutant can come from an
/// operator that the earlier run named. An edit of another operator with the
/// same text does not replace the requested one.
#[test]
fn a_requested_mutant_runs_without_its_operator() {
    let source = "const a = () => [x];\nconst b = 1 ?? y;\nif (c) { ~~d; }";
    let candidates: Vec<_> = Operator::ALL
        .iter()
        .flat_map(|&operator| {
            let options = MutationOptions {
                operators: vec![operator],
                ..MutationOptions::default()
            };
            let result = run_with(source, JS, &options);
            let skipped = result.skipped.into_iter().map(|entry| entry.mutant);
            result.mutants.into_iter().chain(skipped)
        })
        .collect();
    let operators = |operator| candidates.iter().any(|mutant| mutant.operator == operator);
    assert!(operators(Operator::ArrayLiteral) && operators(Operator::NullishFallback));
    for mutant in candidates {
        let options = MutationOptions {
            requested: std::iter::once(mutant.id.clone()).collect(),
            ..MutationOptions::default()
        };
        let result = run_with(source, JS, &options);
        assert!(result.mutants.contains(&mutant), "{mutant:?}");
        assert!(result.code.contains(mutant.id.as_str()), "{mutant:?}");
    }
}

/// The ids of these mutants come from a build without the rules. Each id
/// has an occurrence index of equal edits, and a skipped edit still counts.
#[test]
fn a_skipped_mutant_keeps_the_ids_of_its_duplicates() {
    let source = "function f(a) { let y = a * 1; y = a * 2; y = a * 1; return y * 2; }";
    let result = run_all(source);
    let ids = |operator| -> Vec<String> {
        result
            .mutants
            .iter()
            .filter(|mutant| mutant.operator == operator)
            .map(|mutant| mutant.id.to_string())
            .collect()
    };
    assert_eq!(result.skipped.len(), 2);
    assert_ne!(result.skipped[0].mutant.id, result.skipped[1].mutant.id);
    assert_eq!(
        ids(Operator::ArithmeticOperator),
        ["37e0c1d711daffd1", "37d5c2808af6c09e"]
    );
}

/// The bodies whose skipped edits run over [`GRID`]. `x` is the value, and
/// `t(value)` records a call.
const GRID_BODIES: &[&str] = &[
    "return x * 1;",
    "return x / 1;",
    "return x * -1;",
    "return x / -1;",
    "return x * 1n;",
    "return x / 1n;",
    "return x * -1n;",
    "return x / -1n;",
    "x *= 1; return x;",
    "x /= -1; return x;",
    "x *= 1n; return x;",
    "x /= -1n; return x;",
    "x <<= 0; return x;",
    "x >>= 0; return x;",
    "x <<= 0n; return x;",
    "x >>= 0n; return x;",
    "if (\"a\") { t(1); } return x;",
    "if (\"\") { t(1); } else { t(2); } return x;",
    "if (!\"a\") { t(1); } else { t(2); } return x;",
    "if (!!(\"a\")) { t(1); } else { t(2); } return x;",
    "if (`a`) { t(1); } return x;",
    "if (null) { t(1); } return x;",
    "if (0n) { t(1); } return x;",
    "if ((true)) { t(1); } return x;",
    "if (!true) { t(1); } return x;",
    "return \"a\" ? t(x) : 1;",
    "return (x && !\"a\") ? 1 : 2;",
    "return (!\"\" && x) ? 1 : 2;",
    "while (1) { t(1); break; } return x;",
    "do { t(1); if (t(0) || t.length) break; } while (1); return x;",
    "return void \"a\";",
    "return void true;",
    "return void (`a`);",
    "t(1); \"a\"; return x;",
    "return 1 < 2;",
    "return 2 <= 2;",
    "return \"a\" === \"b\";",
    "return \"a\" !== \"b\" ? 1 : 2;",
    "return \"\" < \"a\";",
    "return \"\u{ff5e}\" > \"\u{1f600}\";",
    "return 9n >= 10n;",
    "return true == false;",
    "return null === null;",
    "return x + 1 ?? t(1);",
    "return -x ?? t(1);",
    "return typeof x ?? t(1);",
    "return [x] ?? t(1);",
    "return (x ? 1 : \"\") ?? t(1);",
];

/// Compares the edits in Node. Each case is `[original, references]`: the
/// skipped program and the programs that can equal it. One of them must give
/// the same value, error type and calls for each grid value.
const GRID: &str = r#"
const grid = [0, -0, 1, -1, 0.5, 2 ** 31, NaN, Infinity, 2n, -1n, 0n, "3", "", null, undefined,
  true, {}, [], Symbol("s"), { valueOf: () => 3 }, { valueOf: () => 2n },
  { valueOf() { throw new RangeError("v"); } }];
const observe = (body, value) => {
  const calls = [];
  const t = (argument) => { calls.push(argument); return argument; };
  let result;
  try { result = [new Function("x", "t", "z", body)(value, t), null]; }
  catch (error) { result = [undefined, error.name]; }
  return [...result, ...calls];
};
const same = (a, b) => a.length === b.length && a.every((item, index) => Object.is(item, b[index])
  || (Array.isArray(item) && Array.isArray(b[index]) && same(item, b[index])));
for (const [skipped, references] of cases) {
  const equal = references.some((reference) =>
    grid.every((value) => same(observe(skipped, value), observe(reference, value))));
  if (!equal) console.log(`differs: ${skipped}`);
}
console.log(`cases ${cases.length}`);
"#;

#[test]
fn each_skipped_edit_gives_an_equal_program_on_the_value_grid() {
    let mut cases = vec!["[\"return x + 0;\", [\"return x - 0;\"]]".to_owned()];
    let mut unskipped: Vec<&str> = Vec::new();
    for body in GRID_BODIES {
        let source = format!("function f(x, t, z) {{{body}}}");
        let inner =
            |program: &str| program["function f(x, t, z) {".len()..program.len() - 1].to_owned();
        let result = run_all(&source);
        if result.skipped.is_empty() {
            unskipped.push(*body);
        }
        for entry in &result.skipped {
            let mut references = vec![(*body).to_owned()];
            if entry.reason == SkipReason::LiteralTruth {
                references.extend(
                    result
                        .mutants
                        .iter()
                        .filter(|mutant| mutant.operator == Operator::NegateCondition)
                        .map(|mutant| inner(&apply(&source, mutant))),
                );
            }
            let program = inner(&apply(&source, &entry.mutant));
            // The debug form of these strings is a JavaScript literal.
            cases.push(format!("[{program:?}, {references:?}]"));
        }
    }
    assert!(unskipped.is_empty(), "no skipped mutant in {unskipped:?}");
    let script = format!("const cases = [{}];\n{GRID}", cases.join(","));
    let Some((stdout, code)) = run_node(&script) else {
        return;
    };
    // The control differs only for `-0`, so the grid sees each other edit.
    assert_eq!(
        stdout,
        format!("differs: return x + 0;\ncases {}\n", cases.len())
    );
    assert_eq!(code, Some(0));
}
