//! One positive fixture per operator, with near inputs that must not mutate.

mod common;

use common::{expected, pairs, run};
use fallow_mutation::{Operator, SourceKind};

const JS: SourceKind = SourceKind::Js;
const TS: SourceKind = SourceKind::Ts;

#[test]
fn arithmetic_operator_swaps_and_skips_string_concatenation() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = a + b;", &[("+", "-")]),
        ("x = a - b;", &[("-", "+")]),
        ("x = a * b;", &[("*", "/")]),
        ("x = a / b;", &[("/", "*")]),
        ("x = a % b;", &[("%", "*")]),
        ("x += 1;", &[("+=", "-=")]),
        ("x -= 1;", &[("-=", "+=")]),
        ("x = a+-b;", &[("+", "- ")]),
        ("x = \"a\" + b;", &[]),
        ("x = a + `t${b}`;", &[]),
        ("x = a ** b;", &[]),
        ("x = \"a\" * b;", &[]),
        ("x = a / `t`;", &[]),
        ("x = a % \"2\";", &[]),
        ("x *= 2;", &[("*=", "/=")]),
        ("x /= 2;", &[("/=", "*=")]),
        ("x %= 2;", &[("%=", "*=")]),
        ("x <<= 2;", &[("<<=", ">>=")]),
        ("x >>= 2;", &[(">>=", "<<=")]),
        ("x &= 2;", &[("&=", "|=")]),
        ("x |= 2;", &[("|=", "&=")]),
        ("x *= \"a\";", &[]),
        ("x >>>= 2;", &[]),
        ("x ^= 2;", &[]),
        ("x **= 2;", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::ArithmeticOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_uses_the_non_redundant_subset() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "x = a < b;",
            &[("<", "<="), ("<", "!="), ("a < b", "false")],
        ),
        (
            "x = a <= b;",
            &[("<=", "<"), ("<=", "=="), ("a <= b", "true")],
        ),
        (
            "x = a > b;",
            &[(">", ">="), (">", "!="), ("a > b", "false")],
        ),
        (
            "x = a >= b;",
            &[(">=", ">"), (">=", "=="), ("a >= b", "true")],
        ),
        (
            "x = a === b;",
            &[("===", "!=="), ("a === b", "false"), ("a === b", "true")],
        ),
        (
            "x = a !== b;",
            &[("!==", "==="), ("a !== b", "true"), ("a !== b", "false")],
        ),
        (
            "x = a == b;",
            &[("==", "!="), ("a == b", "false"), ("a == b", "true")],
        ),
        (
            "x = a != b;",
            &[("!=", "=="), ("a != b", "true"), ("a != b", "false")],
        ),
        ("x = a instanceof B;", &[]),
        ("x = k in o;", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_skips_not_equal_in_a_counted_loop() {
    let up: &[(&str, &str)] = &[("<", "<="), ("i < 12", "false")];
    let down: &[(&str, &str)] = &[(">", ">="), ("i > 0", "false")];
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("for (let i = 0; i < 12; i++) { r.push(i); }", up),
        ("for (let i = 0; i < 12; ++i) { r.push(i); }", up),
        ("for (let i = 0; i < 12; i += 1) { r.push(i); }", up),
        ("for (let i = 12; i < 12; i++) {}", up),
        ("for (let i = 12; i > 0; i--) {}", down),
        ("for (let i = 12; i > 0; --i) {}", down),
        ("for (let i = 12; i > 0; i -= 1) {}", down),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
    }
    let kept: &[(&str, &str)] = &[("<", "<="), ("<", "!="), ("i < 12", "false")];
    let near = [
        "for (var i = 0; i < 12; i++) {}",
        "for (let i = 0; i < 12; i += 2) {}",
        "for (let i = 0; i < 12; i++) { i++; }",
        "for (let i = 0; i < 12; i++) { i = 3; }",
        "for (let i = 0; i < 12; i++) { [i] = r; }",
        "for (let i = 0; i < 12; i++) { ({ i } = r); }",
        "for (let i = 0; i < 12; i++) { for (i of r) {} }",
        "for (let i = 0; i < 12; i++) { f(() => { i = 3; }); }",
        "for (let i = 0; i < 12; i++) { eval(s); }",
        "for (let i = 20; i < 12; i++) {}",
        "for (let i = 0.5; i < 12; i++) {}",
        "for (let i = 0; i < 12; i--) {}",
        "for (let i = 0, j = 0; i < 12; i++) {}",
        "for (let j = 0; i < 12; i++) {}",
        "for (let i = 0; i < 12; j++) {}",
        "for (let i = 0; i < 12; i++, j++) {}",
        "for (let i = 0; i < 12; o.i++) {}",
        "for (let i = 0; i < 12; o.i += 1) {}",
    ];
    for source in near {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(kept),
            "{source}"
        );
    }
    for source in [
        "for (let i = 0; i < 12; i++) { (i as any) = 3; }",
        "for (let i = 0; i < 12; i++) { i! = 3; }",
    ] {
        let result = run(source, TS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(kept),
            "{source}"
        );
    }
    let typed = run("for (let i: number = 0; i < 12; i++) {}", TS);
    assert_eq!(pairs(&typed, Operator::RelationalOperator), expected(up));
    let other: &[(&str, &[(&str, &str)])] = &[
        (
            "for (let i = 0; i < n; i++) {}",
            &[("<", "<="), ("<", "!="), ("i < n", "false")],
        ),
        (
            "for (let i = 0; i < 12.5; i++) {}",
            &[("<", "<="), ("<", "!="), ("i < 12.5", "false")],
        ),
        (
            "for (let i = 0; 12 > i; i++) {}",
            &[(">", ">="), (">", "!="), ("12 > i", "false")],
        ),
        (
            "while (i < 12) { i++; }",
            &[("<", "<="), ("<", "!="), ("i < 12", "false")],
        ),
    ];
    for (source, want) in other {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_skips_equivalent_zero_comparisons_of_array_length() {
    let pruned: &[(&str, &[(&str, &str)])] = &[
        (
            "const items = []; x = items.length > 0;",
            &[(">", ">="), ("items.length > 0", "false")],
        ),
        (
            "const items = []; x = 0 < items.length;",
            &[("<", "<="), ("0 < items.length", "false")],
        ),
        (
            "const items = []; x = items.length <= 0;",
            &[("<=", "<"), ("items.length <= 0", "true")],
        ),
        (
            "const items = []; x = 0 >= items.length;",
            &[(">=", ">"), ("0 >= items.length", "true")],
        ),
        (
            "const items = []; x = items.length < 0;",
            &[("<", "<="), ("<", "!=")],
        ),
        (
            "const items = []; x = 0 > items.length;",
            &[(">", ">="), (">", "!=")],
        ),
        (
            "const items = []; x = items.length >= 0;",
            &[(">=", ">"), (">=", "==")],
        ),
        (
            "const items = []; x = 0 <= items.length;",
            &[("<=", "<"), ("<=", "==")],
        ),
        (
            "const items = []; function f() { return (items).length > 0; }",
            &[(">", ">="), ("(items).length > 0", "false")],
        ),
        (
            "x = [a, b].length > 0;",
            &[(">", ">="), ("[a, b].length > 0", "false")],
        ),
        (
            "const items = Array.from(s); x = items.length > 0;",
            &[(">", ">="), ("items.length > 0", "false")],
        ),
        (
            "function f(...items) { return items.length > 0; }",
            &[(">", ">="), ("items.length > 0", "false")],
        ),
        (
            "function a() { const items = []; return items.length > 0; } function b() { const items = [1]; return items.length > 0; }",
            &[
                (">", ">="),
                ("items.length > 0", "false"),
                (">", ">="),
                ("items.length > 0", "false"),
            ],
        ),
    ];
    for (source, want) in pruned {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_skips_equivalent_zero_comparisons_of_typed_arrays() {
    let typed = [
        (
            "const f = (items: string[]) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: readonly string[]) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: Array<string>) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: ReadonlyArray<string>) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: [string, number]) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "let items: string[] = load(); x = items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: string[]) => (items as any).length > 0;",
            "(items as any).length > 0",
        ),
        (
            "const f = (items: string[]) => items!.length > 0;",
            "items!.length > 0",
        ),
        (
            "const f = (...items: string[]) => { items = load(); return items.length > 0; };",
            "items.length > 0",
        ),
    ];
    for (source, text) in typed {
        let result = run(source, TS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(&[(">", ">="), (text, "false")]),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_keeps_zero_comparisons_without_an_array_proof() {
    let kept = |text: &str| -> Vec<(String, String)> {
        expected(&[(">", ">="), (">", "!="), (text, "false")])
    };
    let near = [
        ("x = items.length > 0;", "items.length > 0"),
        (
            "const o = { length: -1 }; x = o.length > 0;",
            "o.length > 0",
        ),
        ("let items = []; x = items.length > 0;", "items.length > 0"),
        ("var items = []; x = items.length > 0;", "items.length > 0"),
        (
            "const items = []; function f(items) { return items.length > 0; }",
            "items.length > 0",
        ),
        (
            "const items = []; { const items = o; x = items.length > 0; }",
            "items.length > 0",
        ),
        (
            "const items = []; x = items.length > 1;",
            "items.length > 1",
        ),
        (
            "const items = []; x = items?.length > 0;",
            "items?.length > 0",
        ),
        (
            "const items = []; x = items[\"length\"] > 0;",
            "items[\"length\"] > 0",
        ),
        ("const items = []; x = items.size > 0;", "items.size > 0"),
        (
            "const [items] = [o]; x = items.length > 0;",
            "items.length > 0",
        ),
        (
            "const items = []; with (o) { x = items.length > 0; }",
            "items.length > 0",
        ),
        (
            "const items = []; function f() { eval(s); return items.length > 0; }",
            "items.length > 0",
        ),
        (
            "const Array = { from: () => o }; const items = Array.from(s); x = items.length > 0;",
            "items.length > 0",
        ),
        (
            "function a() { const items = []; return items; } function b() { return items.length > 0; }",
            "items.length > 0",
        ),
        (
            "function f(items) { const g = (...items) => items; return items.length > 0; }",
            "items.length > 0",
        ),
        (
            "function f(...items) { items = o; return items.length > 0; }",
            "items.length > 0",
        ),
    ];
    for (source, text) in near {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            kept(text),
            "{source}"
        );
    }
    for (source, text) in [
        (
            "const f = (items: any) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const f = (items: string[] | Sized) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "type Array<T> = { length: number }; const f = (items: Array<string>) => items.length > 0;",
            "items.length > 0",
        ),
        (
            "const items = [] as Sized; x = items.length > 0;",
            "items.length > 0",
        ),
    ] {
        let result = run(source, TS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            kept(text),
            "{source}"
        );
    }
}

#[test]
fn logical_operator_swaps_and_keeps_precedence() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = a && b;", &[("&&", "||")]),
        ("x = a || b;", &[("||", "&&")]),
        ("x = a ?? b;", &[("??", "&&")]),
        (
            "x = a || b || c;",
            &[("a || b", "(a && b)"), ("a || b || c", "(a || b) && c")],
        ),
        (
            "x = a ?? b ?? c;",
            &[("a ?? b", "(a && b)"), ("a ?? b ?? c", "(a ?? b) && c")],
        ),
        (
            "x = a || b && c;",
            &[("b && c", "(b || c)"), ("a || b && c", "a && (b && c)")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::LogicalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn negate_condition_covers_branch_and_loop_tests() {
    let both: &[(&str, &str)] = &[("x", "false"), ("x", "true")];
    let logical: &[(&str, &str)] = &[("a && b", "false"), ("a && b", "true")];
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("if (x) {}", both),
        ("while (x) {}", both),
        ("do {} while (x);", both),
        ("for (; x; ) {}", both),
        ("y = x ? 1 : 2;", both),
        // The `false` mutant of `a < b` is the relational constant.
        ("if (a < b) {}", &[("a < b", "true")]),
        ("if ((a < b)) {}", &[("a < b", "true")]),
        // Both constants of `a === b` are relational mutants.
        ("if (a === b) {}", &[]),
        ("if (a && b) {}", logical),
        ("y = a && b ? 1 : 2;", logical),
        // A loop test that is a comparison or a logical expression gets
        // `false` only: `true` gives an endless loop.
        ("while (a && b) {}", &[("a && b", "false")]),
        ("do {} while (a || b);", &[("a || b", "false")]),
        ("for (; a && b; ) {}", &[("a && b", "false")]),
        ("while (a < b) {}", &[]),
        ("for (;;) { break; }", &[("", "false")]),
        ("for (let i = 0;; i++) { break; }", &[("", "false")]),
        (
            "for (let i = 0 /* ; */ ; ; i++) { break; }",
            &[("", "false")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::NegateCondition),
            expected(want),
            "{source}"
        );
    }
}

/// The object declaration of the `.filter(Boolean)` lookup fixtures.
const ALIGNMENT: &str =
    "const alignment = { left: \"text-left\", right: \"text-right\" } as const;";

/// The conditional element of the `.filter(Boolean)` lookup fixtures.
const LOOKUP: &str = "align ? alignment[align] : \"\"";

/// A module with `prefix` and an exported function that returns `body`.
fn lookup_fixture(prefix: &str, body: &str) -> String {
    format!("{prefix}\nexport const classes = (align?: \"left\" | \"right\"): string => {body};")
}

/// An array with `element` before `.filter(Boolean)`.
fn filtered(element: &str) -> String {
    format!("[\"base\", {element}].filter(Boolean).join(\" \")")
}

/// Asserts the negate-condition pairs of each `(source, want)` case.
fn assert_negate_pairs(cases: &[(String, &[(&str, &str)])]) {
    for (source, want) in cases {
        let result = run(source, TS);
        assert_eq!(
            pairs(&result, Operator::NegateCondition),
            expected(want),
            "{source}"
        );
    }
}

const PRUNED: &[(&str, &str)] = &[("align", "false")];
const BOTH: &[(&str, &str)] = &[("align", "false"), ("align", "true")];

#[test]
fn negate_condition_skips_the_true_mutant_of_an_optional_lookup_before_filter_boolean() {
    let with_prefix =
        |extra: &str| lookup_fixture(&format!("{ALIGNMENT}\n{extra}"), &filtered(LOOKUP));
    let with_element = |element: &str| lookup_fixture(ALIGNMENT, &filtered(element));
    let cases: Vec<(String, &[(&str, &str)])> = vec![
        (with_element(LOOKUP), PRUNED),
        (with_prefix("type Align = keyof typeof alignment;"), PRUNED),
        (with_prefix("alignment.left.trim();"), PRUNED),
        (
            lookup_fixture(
                "const alignment = ({ left: \"l\", 'right': \"r\", 1: \"one\" }) satisfies object;",
                &filtered(LOOKUP),
            ),
            PRUNED,
        ),
        (
            with_element("(align) ? (alignment?.[align]) : null"),
            &[("(align)", "false")],
        ),
        (with_element("align ? alignment[align] : undefined"), PRUNED),
        (with_element("align ? alignment[align] : false"), PRUNED),
        (with_element("align ? alignment[align] : 0"), PRUNED),
        (with_element("align ? alignment[align] : ``"), PRUNED),
        (
            format!(
                "export function classes(align?: \"left\") {{\n{ALIGNMENT}\nreturn {};\n}}",
                filtered(LOOKUP)
            ),
            PRUNED,
        ),
        (
            format!(
                "export default function classes(align?: \"left\") {{\n{ALIGNMENT}\nreturn {};\n}}",
                filtered(LOOKUP)
            ),
            PRUNED,
        ),
    ];
    assert_negate_pairs(&cases);
}

#[test]
fn negate_condition_keeps_the_true_mutant_outside_a_closed_filter_boolean_lookup() {
    let with_prefix =
        |extra: &str| lookup_fixture(&format!("{ALIGNMENT}\n{extra}"), &filtered(LOOKUP));
    let with_element = |element: &str| lookup_fixture(ALIGNMENT, &filtered(element));
    let with_object = |object: &str| lookup_fixture(object, &filtered(LOOKUP));
    let with_body = |body: String| lookup_fixture(ALIGNMENT, &body);
    let cases: Vec<(String, &[(&str, &str)])> = vec![
        (with_body(format!("`base ${{{LOOKUP}}}`")), BOTH),
        (with_body(format!("[\"base\", {LOOKUP}].join(\" \")")), BOTH),
        (
            with_body(format!("[\"base\", {LOOKUP}].filter((v) => v)")),
            BOTH,
        ),
        (
            with_body(format!("[\"base\", {LOOKUP}]?.filter(Boolean)")),
            BOTH,
        ),
        (
            with_body(format!("[\"base\", ...[{LOOKUP}]].filter(Boolean)")),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", undefined: \"u\" };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", \"0\": \"z\" };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", 0: \"z\" };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", NaN: \"n\" };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", __proto__: null };"),
            BOTH,
        ),
        (
            with_object("const extra = {};\nconst alignment = { left: \"l\", ...extra };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", get right() { return \"r\"; } };"),
            BOTH,
        ),
        (
            with_object("const alignment = { left: \"l\", [key]: \"r\" };"),
            BOTH,
        ),
        (with_object("let alignment = { left: \"l\" };"), BOTH),
        (with_object(&format!("export {ALIGNMENT}")), BOTH),
        (
            format!(
                "export const classes = (align?: \"left\") => {};\nclasses();\n{ALIGNMENT}",
                filtered(LOOKUP)
            ),
            BOTH,
        ),
        (with_prefix("export { alignment };"), BOTH),
        (with_prefix("export default alignment;"), BOTH),
        (with_prefix("alignment.undefined = \"x\";"), BOTH),
        (with_prefix("delete alignment.left;"), BOTH),
        (with_prefix("alignment.reset();"), BOTH),
        (with_prefix("alignment.left`tag`;"), BOTH),
        (with_prefix("Object.assign(alignment, extra);"), BOTH),
        (with_prefix("const Boolean = (v: unknown) => true;"), BOTH),
        (with_prefix("eval(\"code\");"), BOTH),
        (with_element("align ? alignment[other] : \"\""), BOTH),
        (with_element("align ? alignment.left : \"\""), BOTH),
        (with_element("align ? alignment[align] : \"none\""), BOTH),
        (
            lookup_fixture(
                &format!("{ALIGNMENT}\nconst undefined = \"u\";"),
                &filtered("align ? alignment[align] : undefined"),
            ),
            BOTH,
        ),
    ];
    assert_negate_pairs(&cases);

    let script = "const alignment = { left: \"l\" };\nwith (scope) {}\n\
                  const classes = (align) => [\"base\", align ? alignment[align] : \"\"].filter(Boolean);";
    assert_eq!(
        pairs(&run(script, JS), Operator::NegateCondition),
        expected(BOTH)
    );
}

#[test]
fn negate_condition_yields_to_boolean_literal_on_a_literal_test() {
    let result = run("if (true) { go(); }", JS);
    assert_eq!(pairs(&result, Operator::NegateCondition), expected(&[]));
    assert_eq!(
        pairs(&result, Operator::BooleanLiteral),
        expected(&[("true", "false")])
    );
}

#[test]
fn unary_operator_removes_not_and_negation() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = !a;", &[("!", "")]),
        ("x = -a;", &[("-", ""), ("-", "+")]),
        ("x = typeof a;", &[]),
        ("x = +a;", &[("+", "-")]),
        ("x = ~a;", &[("~", "")]),
        ("x = -1;", &[("-", "")]),
        ("x = a+-b;", &[("-", ""), ("-", " +")]),
        ("x = a - +b;", &[("+", "-")]),
        ("x = -+a;", &[("+", " -"), ("-", ""), ("-", "+ ")]),
        (
            "~a.indexOf(b) || f();",
            &[("~a.indexOf(b)", "void 0, (a.indexOf(b))")],
        ),
        (
            "!function () {}();",
            &[("!function () {}()", "void 0, (function () {}())")],
        ),
        ("-{}.x;", &[("-{}.x", "({}.x)"), ("-", "+")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::UnaryOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn unary_operator_keeps_export_default_and_arrow_bodies_valid() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "export default !function () { return 1; }();",
            &[(
                "!function () { return 1; }()",
                "(function () { return 1; }())",
            )],
        ),
        (
            "export default -class {};",
            &[("-class {}", "(class {})"), ("-", "+")],
        ),
        ("const g = () => !{}.x;", &[("!{}.x", "({}.x)")]),
        ("const h = () => !a;", &[("!a", "(a)")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::UnaryOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn relational_operator_keeps_the_grouping_of_a_nested_comparison() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "x = c == a < b;",
            &[
                ("c == a < b", "false"),
                ("c == a < b", "true"),
                ("==", "!="),
                ("a < b", "false"),
                ("<", "<="),
                ("a < b", "(a != b)"),
            ],
        ),
        (
            "x = a < b < c;",
            &[
                ("a < b < c", "false"),
                ("<", "<="),
                ("<", "!="),
                ("a < b", "false"),
                ("<", "<="),
                ("a < b", "(a != b)"),
            ],
        ),
        (
            "x = a >= b in o;",
            &[("a >= b", "true"), (">=", ">"), ("a >= b", "(a == b)")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn unary_operator_mutates_a_double_negation_once() {
    let source = "x = !!a;";
    let result = run(source, JS);
    let unary: Vec<_> = result
        .mutants
        .iter()
        .filter(|m| m.operator == Operator::UnaryOperator)
        .collect();
    assert_eq!(unary.len(), 1);
    assert_eq!(unary[0].span, (5, 6));
}

#[test]
fn unary_operator_keeps_distinct_deletions() {
    for (source, want) in [
        ("~~x;", vec!["void 0, (~x);", "~x;"]),
        ("y = ~!x;", vec!["y = !x;", "y = ~x;"]),
        ("y = ~ ~x;", vec!["y =  ~x;", "y = ~ x;"]),
        ("y = ~~x;", vec!["y = ~x;"]),
        ("y = ~~~x;", vec!["y = ~~x;"]),
    ] {
        let result = run(source, JS);
        let unary: Vec<_> = result
            .mutants
            .iter()
            .filter(|m| m.operator == Operator::UnaryOperator)
            .map(|m| common::apply(source, m))
            .collect();
        assert_eq!(unary, want, "{source}");
    }
}

#[test]
fn unary_deletions_follow_ranges_before_id_exclusions() {
    let source = "y = ~~x;";
    let mut options = fallow_mutation::MutationOptions {
        operators: vec![Operator::UnaryOperator],
        ..fallow_mutation::MutationOptions::default()
    };
    let all = common::run_with(source, JS, &options);
    assert_eq!(all.mutants[0].span, (4, 5));
    options.excluded.insert(all.mutants[0].id.clone());
    assert!(common::run_with(source, JS, &options).mutants.is_empty());

    options.ranges = Some(vec![(5, 6)]);
    let inner = common::run_with(source, JS, &options);
    assert_eq!(inner.mutants[0].span, (5, 6));
}

#[test]
fn update_operator_swaps_prefix_and_postfix() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("i++;", &[("++", "--")]),
        ("i--;", &[("--", "++")]),
        ("++i;", &[("++", "--")]),
        ("--i;", &[("--", "++")]),
        ("do++e;while(x);", &[("++", "--")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::UpdateOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn removed_call_turns_call_statements_into_no_ops() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("save(1);", &[("save(1)", "void 0")]),
        ("store.save();", &[("store.save()", "void 0")]),
        ("a?.b();", &[("a?.b()", "void 0")]),
        (
            "async function f() { await save(); }",
            &[("await save()", "void 0")],
        ),
        ("const y = save();", &[]),
        ("console.log(x);", &[]),
        ("console.error(x);", &[]),
        ("debug(x);", &[]),
        ("class A extends B { constructor() { super(); } }", &[]),
        ("x = 1;", &[]),
        (
            "do(function(){})();while(x);",
            &[("(function(){})()", " void 0")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RemovedCall),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn return_value_returns_undefined_outside_constructors_and_generators() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("function f() { return a; }", &[("a", "undefined")]),
        (
            "const f = async () => { return await g(); };",
            &[("await g()", "undefined")],
        ),
        ("function f() { return; }", &[]),
        ("function f() { return undefined; }", &[]),
        ("function f() { return void 0; }", &[]),
        ("function f() { return true; }", &[]),
        ("class A { constructor() { return a; } }", &[]),
        ("function* g() { return a; }", &[]),
        ("const f = () => a;", &[("a", "undefined")]),
        ("const f = (x) => x + 1;", &[("x + 1", "undefined")]),
        (
            "const f = () => ({ a: 1 });",
            &[("({ a: 1 })", "undefined")],
        ),
        ("export default () => a;", &[("a", "undefined")]),
        ("const f = () => undefined;", &[]),
        ("const f = () => void g();", &[]),
        ("const f = () => true;", &[]),
        ("const f = () => g();", &[("g()", "undefined")]),
        (
            "const f = async () => await g();",
            &[("await g()", "undefined")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::ReturnValue),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn boolean_literal_swaps() {
    let result = run("const t = true, f = false;", JS);
    assert_eq!(
        pairs(&result, Operator::BooleanLiteral),
        expected(&[("false", "true"), ("true", "false")]),
    );
}

#[test]
fn string_literal_empties_and_fills() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("const s = \"abc\";", &[("\"abc\"", "\"\"")]),
        ("const s = 'abc';", &[("'abc'", "''")]),
        ("const s = '';", &[("''", "'fallow'")]),
        ("throw new Error(\"bad\");", &[("\"bad\"", "\"\"")]),
        ("console.warn(\"quiet\");", &[]),
        ("debug(\"quiet\");", &[]),
        ("const m = require(\"mod\");", &[]),
        ("const m = import(\"mod\");", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::StringLiteral),
            expected(want),
            "{source}"
        );
    }
}

/// A case label whose clause runs the same exiting body as `default` selects
/// that body for every input, before and after the literal mutation.
#[test]
fn string_literal_skips_a_case_label_equivalent_to_default() {
    let tail = "default: return amount; } }";
    let head = "function f(frequency, amount) { switch (frequency) { ";
    let skipped = [
        "case \"monthly\": return amount; case \"yearly\": return amount * 12; ",
        "case \"monthly\": throw amount; case \"yearly\": return 1; default: throw amount; } } //",
        "case \"weekly\": case \"monthly\": return amount; ",
        "case \"monthly\": return amount; case 1: return 0; case null: return 0; ",
    ];
    for clauses in skipped {
        let source = format!("{head}{clauses}{tail}");
        let result = run(&source, TS);
        assert!(
            !pairs(&result, Operator::StringLiteral)
                .contains(&("\"monthly\"".to_owned(), "\"\"".to_owned())),
            "{source}"
        );
    }
    let kept = [
        format!(
            "{head}case \"monthly\": return amount; case \"yearly\": return amount * 12; }} }}"
        ),
        format!("{head}case \"monthly\": return 0; {tail}"),
        format!("{head}case \"monthly\": case \"weekly\": return amount; {tail}"),
        format!("{head}case \"monthly\": log(); {tail}"),
        format!("{head}case \"monthly\": return amount; case \"\": return amount * 2; {tail}"),
        format!("{head}case \"monthly\": return amount; case \"monthly\": return 0; {tail}"),
        format!("{head}case \"monthly\": return amount; case g(): return 0; {tail}"),
        format!("{head}case \"monthly\": if (amount) return amount; {tail}"),
    ];
    for source in &kept {
        let result = run(source, TS);
        assert!(
            pairs(&result, Operator::StringLiteral)
                .contains(&("\"monthly\"".to_owned(), "\"\"".to_owned())),
            "{source}"
        );
    }
    let result = run(
        &format!(
            "{head}case \"monthly\": return amount; case \"yearly\": return amount * 12; {tail}"
        ),
        TS,
    );
    assert!(
        pairs(&result, Operator::StringLiteral)
            .contains(&("\"yearly\"".to_owned(), "\"\"".to_owned()))
    );
}

#[test]
fn boolean_literal_skips_a_case_label_equivalent_to_default() {
    let skipped = run(
        "function f(v) { switch (v) { case true: return 1; case 0: return 2; default: return 1; } }",
        TS,
    );
    assert_eq!(pairs(&skipped, Operator::BooleanLiteral), expected(&[]));
    let kept = run(
        "function f(v) { switch (v) { case true: return 1; case false: return 2; default: return 1; } }",
        TS,
    );
    assert_eq!(
        pairs(&kept, Operator::BooleanLiteral),
        expected(&[("false", "true"), ("true", "false")]),
    );
}

#[test]
fn optional_chaining_removes_each_optional_link() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = a?.b;", &[("?.", ".")]),
        ("x = a?.[k];", &[("?.", "")]),
        ("x = f?.();", &[("?.", "")]),
        ("x = a?.b?.c;", &[("?.", "."), ("?.", ".")]),
        ("x = a.b;", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::OptionalChaining),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn removed_chain_link_omits_each_fluent_link_of_a_module_const() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "export const q = z.number().int().positive();",
            &[(".int()", ""), (".positive()", "")],
        ),
        (
            "const s = z.object({ n: z.number().int() });",
            &[(".int()", "")],
        ),
        (
            "const s = z.string().min(1, { message: 'short' });",
            &[(".min(1, { message: 'short' })", "")],
        ),
        ("const s = (z.number() as any).int();", &[(".int()", "")]),
        ("const s = z.number() // keep\n  .int();", &[(".int()", "")]),
        ("if (ok) { const s = z.number().int(); }", &[(".int()", "")]),
        ("const s = z.number() /* a.b */ .int();", &[(".int()", "")]),
        ("const a = z.number();", &[]),
        ("const a = z.number;", &[]),
        ("const a = new Builder().build();", &[]),
        ("let a = z.number().int();", &[]),
        ("var a = z.number().int();", &[]),
        ("x = z.number().int();", &[]),
        ("const f = () => z.number().int();", &[]),
        ("function f() { const s = z.number().int(); }", &[]),
        ("const b = a?.b().c();", &[]),
        ("const b = a.b?.().c();", &[]),
        ("const b = a?.b.c().d();", &[]),
        ("const b = a.b()?.c();", &[]),
        ("const b = a.b()[k]();", &[]),
        ("const b = console.log(1).x();", &[]),
        ("const b = require('x').y();", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, TS);
        assert_eq!(
            pairs(&result, Operator::RemovedChainLink),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn server_fn_calls_stay_static_and_schema_calls_can_mutate() {
    let server = r#"export const echo = createServerFn({ method: "POST" }).validator(schema).handler(({ data }) => data);"#;
    let source = format!(
        r"
        import {{ createServerFn }} from '@tanstack/react-start';
        const schema = z.string().trim().min(1);
        {server}
        const result = echo().then(use);
    "
    );
    let result = common::run_with(
        &source,
        TS,
        &fallow_mutation::MutationOptions {
            operators: vec![Operator::RemovedChainLink, Operator::CallExpression],
            ..Default::default()
        },
    );
    assert!(result.code.contains(server));
    assert!(
        result
            .mutants
            .iter()
            .any(|m| m.operator == Operator::CallExpression && m.original == "echo()")
    );
    assert_eq!(
        pairs(&result, Operator::RemovedChainLink),
        expected(&[(".trim()", ""), (".min(1)", ""), (".then(use)", "")])
    );
}

#[test]
fn server_fn_aliases_preserve_only_the_builder_chain() {
    let result = run(
        r"
        import { createServerFn as make } from '@tanstack/react-start';
        import * as start from '@tanstack/react-start';
        import { createServerFn as legacy } from '@tanstack/start';
        const base = make().middleware([auth]);
        export const save = base({ method: 'POST' }).validator(z.string().trim()).handler(saveData);
        export const old = start.createServerFn().inputValidator(schema).handler(read);
        const cacheType = 'static';
        export const cached = legacy().type(cacheType).validator(schema).handler(read);
        const other = api.createServerFn().validator(local).handler(localHandler);
        ",
        TS,
    );
    assert!(
        result
            .code
            .contains("start.createServerFn().inputValidator(schema).handler(read)")
    );
    assert!(
        result
            .code
            .contains("legacy().type(cacheType).validator(schema).handler(read)")
    );
    assert_eq!(
        pairs(&result, Operator::RemovedChainLink),
        expected(&[
            (".trim()", ""),
            (".validator(local)", ""),
            (".handler(localHandler)", "")
        ])
    );
}

#[test]
fn server_fn_method_and_handler_aliases_stay_static_and_finished_calls_mutate() {
    let result = common::run_with(
        r"
        import { createServerFn } from '@tanstack/react-start';
        const add = createServerFn().middleware;
        export const built = add([]).handler(h);
        const finish = createServerFn().handler;
        export const direct = finish(h);
        export const after = built().then(use);
        ",
        TS,
        &fallow_mutation::MutationOptions {
            operators: vec![Operator::RemovedChainLink, Operator::CallExpression],
            ..Default::default()
        },
    );
    assert_eq!(
        pairs(&result, Operator::RemovedChainLink),
        expected(&[(".then(use)", "")])
    );
    assert!(
        result
            .mutants
            .iter()
            .any(|m| m.operator == Operator::CallExpression && m.original == "built()")
    );
    assert!(result.code.contains("add([]).handler(h)"));
    assert!(result.code.contains("finish(h)"));
}

#[test]
fn server_fn_imported_bindings_and_default_export_stay_static() {
    use fallow_mutation::{ServerFnBinding, server_fn_exports};
    use std::collections::BTreeMap;

    let imported = BTreeMap::from([
        (
            ("./base".to_owned(), "base".to_owned()),
            ServerFnBinding::Builder,
        ),
        (
            ("./make".to_owned(), "make".to_owned()),
            ServerFnBinding::Factory,
        ),
        (
            ("./ns".to_owned(), "ns".to_owned()),
            ServerFnBinding::Namespace(BTreeMap::from([(
                "wrapped".to_owned(),
                ServerFnBinding::Builder,
            )])),
        ),
    ]);
    let source = r"
        import { base } from './base';
        import { make } from './make';
        import * as ns from './ns';
        const { wrapped } = ns;
        export const a = base({ method: 'POST' }).validator(z.string().trim()).handler(h);
        export const b = make().handler(h);
        export const c = wrapped().handler(h);
        export default base().validator(schema).handler(h);
        export const other = fake().handler(h);
    ";
    let result = common::run_with(
        source,
        TS,
        &fallow_mutation::MutationOptions {
            operators: vec![Operator::RemovedChainLink, Operator::CallExpression],
            server_fn_imports: imported.clone(),
            ..Default::default()
        },
    );
    assert_eq!(
        pairs(&result, Operator::RemovedChainLink),
        expected(&[(".trim()", ""), (".handler(h)", "")])
    );
    assert!(
        result
            .code
            .contains("export default base().validator(schema).handler(h);")
    );

    // A local binding with the same name as an imported binding, without a
    // matching static import declaration, must not inherit Start protection.
    let unimported = common::run_with(
        r"
        const base = createFakeFn();
        export const other = base().handler(h);
        ",
        TS,
        &fallow_mutation::MutationOptions {
            operators: vec![Operator::RemovedChainLink],
            server_fn_imports: imported.clone(),
            ..Default::default()
        },
    );
    assert_eq!(
        pairs(&unimported, Operator::RemovedChainLink),
        expected(&[(".handler(h)", "")])
    );

    let Some(exported) = server_fn_exports(
        r"
        import { createServerFn } from '@tanstack/react-start';
        import { base } from './base';
        export { createServerFn as reexportMake } from '@tanstack/react-start';
        export const derived = base().middleware([]);
        const local = createServerFn().middleware([]);
        export { local as renamed };
        export default derived;
        export const finished = derived().handler(h);
        ",
        TS,
        &imported,
    ) else {
        panic!("expected source to parse");
    };
    assert_eq!(
        exported.bindings,
        BTreeMap::from([
            ("default".to_owned(), ServerFnBinding::Builder),
            ("derived".to_owned(), ServerFnBinding::Builder),
            ("reexportMake".to_owned(), ServerFnBinding::Factory),
            ("renamed".to_owned(), ServerFnBinding::Builder),
        ])
    );
    assert!(exported.declared_exports.contains("finished"));
}

#[test]
fn removed_chain_link_gives_the_only_mutants_of_a_fluent_schema() {
    let result = run("export const q = z.number().int().positive();", TS);
    let operators: Vec<_> = result.mutants.iter().map(|m| m.operator).collect();
    assert_eq!(
        operators,
        vec![Operator::RemovedChainLink, Operator::RemovedChainLink]
    );
}

#[test]
fn removed_chain_link_and_removed_call_share_a_statement_chain_only_in_a_const() {
    let result = run("z.number().int();", TS);
    assert_eq!(
        pairs(&result, Operator::RemovedCall),
        expected(&[("z.number().int()", "void 0")])
    );
    assert!(pairs(&result, Operator::RemovedChainLink).is_empty());
}

#[test]
fn arithmetic_operator_finds_the_token_after_a_comment() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = total // items\n  / count;", &[("/", "*")]),
        ("x = total /* items */ / count;", &[("/", "*")]),
        ("x = total /** a / b */ / count;", &[("/", "*")]),
        ("x = a // c\n  + b;", &[("+", "-")]),
        ("x = a /* c */ * b;", &[("*", "/")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::ArithmeticOperator),
            expected(want),
            "{source}"
        );
        for mutant in &result.mutants {
            let region = &source[mutant.span.0 as usize..mutant.span.1 as usize];
            assert_eq!(region, mutant.original, "{source}");
        }
    }
}

#[test]
fn arithmetic_operator_ends_a_line_comment_at_each_line_terminator() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = total // items\n  / count;", &[("/", "*")]),
        ("x = total // items\r  / count;", &[("/", "*")]),
        ("x = total // items\r\n  / count;", &[("/", "*")]),
        ("x = total // items\u{2028}  / count;", &[("/", "*")]),
        ("x = total // items\u{2029}  / count;", &[("/", "*")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::ArithmeticOperator),
            expected(want),
            "{source:?}"
        );
    }
}

#[test]
fn arithmetic_operator_separates_division_from_a_regex() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = a / /re/.source;", &[("/", "*")]),
        ("x = a / /re/g.source.length;", &[("/", "*")]),
        ("x = /re/.source / b;", &[("/", "*")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::ArithmeticOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn optional_chaining_on_other_number_literals() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = 1e3?.toFixed;", &[("?.", " .")]),
        ("x = 0x1?.toString;", &[("?.", " .")]),
        ("x = 1n?.toString;", &[("?.", ".")]),
        ("x = 1.5?.toFixed;", &[("?.", " .")]),
        ("x = 1e3?.[k];", &[("?.", "")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::OptionalChaining),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn optional_chaining_on_a_number_literal_stays_a_member_access() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = 1?.toString;", &[("?.", " .")]),
        ("x = 1 ?.toString;", &[("?.", ".")]),
        ("x = 1.5?.toFixed;", &[("?.", " .")]),
        ("x = (1)?.toString;", &[("?.", ".")]),
        ("x = 1?.[k];", &[("?.", "")]),
        ("x = a1?.b;", &[("?.", ".")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::OptionalChaining),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn optional_chaining_skips_a_callee_behind_type_wrappers() {
    let cases = [
        ("(o?.m as any)(); x = c?.d;", SourceKind::Ts),
        ("(o?.m)!(); x = c?.d;", SourceKind::Ts),
        ("(o?.m!)(); x = c?.d;", SourceKind::Ts),
        ("(<any>o?.m)(); x = c?.d;", SourceKind::Ts),
        ("(o?.m satisfies any)(); x = c?.d;", SourceKind::Ts),
        ("((o?.m) as any)!(); x = c?.d;", SourceKind::Ts),
        ("(o?.m<string>)(); x = c?.d;", SourceKind::Ts),
        (
            "(((o?.m as any)) satisfies any)(); x = c?.d;",
            SourceKind::Tsx,
        ),
    ];
    for (source, kind) in cases {
        let result = run(source, kind);
        let control = source.find("c?.d").map_or(0, |offset| offset as u32 + 1);
        let spans: Vec<_> = result
            .mutants
            .iter()
            .filter(|m| m.operator == Operator::OptionalChaining)
            .map(|m| m.span)
            .collect();
        assert_eq!(spans, vec![(control, control + 2)], "{source}");
        let callee_end = source.find("();").unwrap_or(0);
        assert!(
            result.code.contains(&source[..callee_end + 2]),
            "the callee was wrapped: {}",
            result.code
        );
    }
}

#[test]
fn optional_chaining_skips_a_parenthesized_callee() {
    let result = run("(a?.b)(); x = c?.d;", JS);
    let spans: Vec<_> = result
        .mutants
        .iter()
        .filter(|m| m.operator == Operator::OptionalChaining)
        .map(|m| m.span)
        .collect();
    assert_eq!(spans, vec![(15, 17)]);
}

#[test]
fn regex_literal_changes_one_pattern_token() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "x = /^a+$/;",
            &[
                ("/^a+$/", "/a+$/"),
                ("/^a+$/", "/^a+/"),
                ("/^a+$/", "/^a$/"),
            ],
        ),
        (
            "x = /[a-z]\\d/gi;",
            &[
                ("/[a-z]\\d/gi", "/[^a-z]\\d/gi"),
                ("/[a-z]\\d/gi", "/[a-z]\\D/gi"),
            ],
        ),
        (
            "x = /[^\\s]/;",
            &[("/[^\\s]/", "/[\\s]/"), ("/[^\\s]/", "/[^\\S]/")],
        ),
        ("x = /\\W/u;", &[("/\\W/u", "/\\w/u")]),
        ("x = /^/;", &[("/^/", "/(?:)/")]),
        ("x = /a\\$/;", &[]),
        ("x = /[$]/;", &[("/[$]/", "/[^$]/")]),
        ("x = /a[b]c/;", &[("/a[b]c/", "/a[^b]c/")]),
        ("x = /[\\d--x]/v;", &[("/[\\d--x]/v", "/[\\D--x]/v")]),
        ("x = /abc/;", &[]),
        ("console.log(/^a$/);", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RegexLiteral),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn regex_literal_at_a_statement_start_stays_valid() {
    let result = run("a();\n/^b/.test(c);", JS);
    assert_eq!(pairs(&result, Operator::RegexLiteral).len(), 1);
}

#[test]
fn operator_filter_keeps_only_allowed_operators() {
    let options = fallow_mutation::MutationOptions {
        operators: vec![Operator::BooleanLiteral],
        ranges: None,
        record_exports: false,
        observe: false,
        ..fallow_mutation::MutationOptions::default()
    };
    let result = common::run_with("x = a + b; y = true;", JS, &options);
    let operators: Vec<_> = result.mutants.iter().map(|m| m.operator).collect();
    assert_eq!(operators, vec![Operator::BooleanLiteral]);
}

#[test]
fn operator_names_are_kebab_case() {
    let names: Vec<_> = Operator::ALL.iter().map(|op| op.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "arithmetic-operator",
            "relational-operator",
            "logical-operator",
            "negate-condition",
            "unary-operator",
            "update-operator",
            "removed-call",
            "return-value",
            "boolean-literal",
            "string-literal",
            "optional-chaining",
            "regex-literal",
            "removed-chain-link",
            "block-statement",
            "array-literal",
            "object-literal",
            "method-expression",
            "switch-case",
            "call-expression",
            "throw-statement",
            "regex-constructor",
            "regex-assertion",
            "nullish-fallback",
            "reverted-change",
        ],
    );
    assert_eq!(
        Operator::from_name("return-value"),
        Some(Operator::ReturnValue)
    );
}

#[test]
fn logical_operator_swaps_logical_assignments() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x &&= y;", &[("&&=", "||=")]),
        ("x ||= y;", &[("||=", "&&=")]),
        ("x ??= y;", &[("??=", "&&=")]),
        ("x ??= \"a\";", &[("??=", "&&=")]),
        ("x = y;", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::LogicalOperator),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn negate_condition_replaces_boolean_operands_of_logical_expressions() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = a < b && c;", &[("a < b", "true")]),
        ("x = c && !a;", &[("!a", "true")]),
        ("x = !a || c;", &[("!a", "false")]),
        ("x = a >= b || c;", &[("a >= b", "false")]),
        ("x = (a > b) && c;", &[("a > b", "true")]),
        // The relational constant `false` of `a < b` is the same mutant.
        ("x = a < b || c;", &[]),
        // The relational constant `true` of `a === b` is the same mutant.
        ("x = a === b && c;", &[]),
        ("x = a && b;", &[]),
        ("x = f() && b;", &[]),
        ("x = a ?? !b;", &[]),
        ("x = !!a && b;", &[("!!a", "true")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::NegateCondition),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn one_mutant_per_replacement_text_at_a_span() {
    let result = run("x = a === b && c;", JS);
    let at_operand: Vec<_> = result
        .mutants
        .iter()
        .filter(|m| m.original == "a === b" && m.replacement == "true")
        .map(|m| m.operator)
        .collect();
    assert_eq!(at_operand, vec![Operator::RelationalOperator]);
    let only_negate = common::run_with(
        "x = a === b && c;",
        JS,
        &fallow_mutation::MutationOptions {
            operators: vec![Operator::NegateCondition],
            ranges: None,
            record_exports: false,
            observe: false,
            ..fallow_mutation::MutationOptions::default()
        },
    );
    assert_eq!(
        pairs(&only_negate, Operator::NegateCondition),
        expected(&[("a === b", "true")])
    );
}

#[test]
fn for_loop_without_a_test_gets_a_false_test() {
    let source = "for (;;) { if (g()) break; }";
    let result = run(source, JS);
    let mutated: Vec<String> = result
        .mutants
        .iter()
        .filter(|m| m.operator == Operator::NegateCondition && m.original.is_empty())
        .map(|m| common::apply(source, m))
        .collect();
    assert_eq!(mutated, vec!["for (;false;) { if (g()) break; }"]);
}

#[test]
fn pathe_condition_gets_operand_and_quantifier_mutants() {
    let source = "export function f(dir: string, p: string) {\n  if (dir === \".\" && !normalizeWindowsPath(p).replace(/\\/+$/, \"\").includes(\"/\")) {\n    return p;\n  }\n  return dir;\n}\n";
    let result = run(source, TS);
    let has = |original: &str, replacement: &str| {
        result
            .mutants
            .iter()
            .any(|m| m.original == original && m.replacement == replacement)
    };
    assert!(has("dir === \".\"", "true"), "dir === \".\" -> true");
    assert!(has("/\\/+$/", "/\\/$/"), "/\\/+$/ -> /\\/$/");
}

#[test]
fn regex_literal_removes_quantifiers_and_inner_anchors() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "x = /a+b*c?/;",
            &[
                ("/a+b*c?/", "/ab*c?/"),
                ("/a+b*c?/", "/a+bc?/"),
                ("/a+b*c?/", "/a+b*c/"),
            ],
        ),
        ("x = /a+?/;", &[("/a+?/", "/a/")]),
        ("x = /a*?b/;", &[("/a*?b/", "/ab/")]),
        ("x = /a{2,5}/;", &[("/a{2,5}/", "/a{2}/")]),
        ("x = /a{2,}/;", &[("/a{2,}/", "/a{2}/")]),
        ("x = /a{2,5}?/;", &[("/a{2,5}?/", "/a{2}?/")]),
        ("x = /a{2}/;", &[]),
        ("x = /a{/;", &[]),
        ("x = /a{x}/;", &[]),
        ("x = /(?:a)+/;", &[("/(?:a)+/", "/(?:a)/")]),
        ("x = /(?:a)/;", &[]),
        ("x = /(?<n>a)/;", &[]),
        ("x = /(?=a)b/;", &[]),
        ("x = /(?<=a)b/;", &[]),
        ("x = /(?!a)b/;", &[]),
        ("x = /a\\+/;", &[]),
        ("x = /[a+?*]/;", &[("/[a+?*]/", "/[^a+?*]/")]),
        (
            "x = /(^a|b$)/;",
            &[("/(^a|b$)/", "/(a|b$)/"), ("/(^a|b$)/", "/(^a|b)/")],
        ),
        ("x = /a|^b/;", &[("/a|^b/", "/a|b/")]),
        ("x = /a$|b/;", &[("/a$|b/", "/a|b/")]),
        ("x = /(?:^a)/;", &[("/(?:^a)/", "/(?:a)/")]),
        ("x = /(?<=^)a/;", &[]),
        (
            "x = /[\\d]+/v;",
            &[("/[\\d]+/v", "/[\\D]+/v"), ("/[\\d]+/v", "/[\\d]/v")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RegexLiteral),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn string_literal_empties_and_fills_template_literals() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = `a${b}`;", &[("`a${b}`", "``")]),
        ("x = `abc`;", &[("`abc`", "``")]),
        ("x = ``;", &[("``", "`fallow`")]),
        ("x = `${a}`;", &[("`${a}`", "``")]),
        ("x = tag`a${b}`;", &[]),
        ("x = tag`a${\"b\"}`;", &[("\"b\"", "\"\"")]),
        ("console.log(`a`);", &[]),
        ("const m = require(`./m`);", &[]),
        ("const m = import(`./m`);", &[]),
        ("x = { [`k`]: 1 };", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::StringLiteral),
            expected(want),
            "{source}"
        );
    }
    let typed = run("type T = `a${string}`;\nlet x: `b` = `b`;", TS);
    assert_eq!(
        pairs(&typed, Operator::StringLiteral),
        expected(&[("`b`", "``")])
    );
}

#[test]
fn regex_quantifier_removal_keeps_the_next_token_apart() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("x = /(a)\\1?2/u;", &[("/(a)\\1?2/u", "/(a)\\1(?:)2/u")]),
        ("x = /(a)\\1?2/;", &[("/(a)\\1?2/", "/(a)\\1(?:)2/")]),
        ("x = /\\0?1/;", &[("/\\0?1/", "/\\0(?:)1/")]),
        ("x = /\\c?X/;", &[("/\\c?X/", "/\\c(?:)X/")]),
        ("x = /\\x?41/;", &[("/\\x?41/", "/\\x(?:)41/")]),
        ("x = /\\u?0041/;", &[("/\\u?0041/", "/\\u(?:)0041/")]),
        ("x = /x{?3}/;", &[("/x{?3}/", "/x{(?:)3}/")]),
        ("x = /a{2?}/;", &[("/a{2?}/", "/a{2(?:)}/")]),
        ("x = /(a)\\1?b/u;", &[("/(a)\\1?b/u", "/(a)\\1b/u")]),
        ("x = /\\x41?1/;", &[("/\\x41?1/", "/\\x411/")]),
        (
            "x = /\\d?1/;",
            &[("/\\d?1/", "/\\D?1/"), ("/\\d?1/", "/\\d1/")],
        ),
        ("x = /a+?b/;", &[("/a+?b/", "/ab/")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RegexLiteral),
            expected(want),
            "{source}"
        );
    }
}

#[test]
fn branch_and_operand_constants_skip_equivalent_mutants() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        // `n >= 0` is always true for an array length, so `true` is
        // equivalent.
        (
            "const items = []; if (items.length >= 0) work();",
            &[("items.length >= 0", "false")],
        ),
        ("const items = []; x = items.length >= 0 && flag;", &[]),
        // `n < 0` is always false, so `false` is equivalent.
        (
            "const items = []; if (items.length < 0) work();",
            &[("items.length < 0", "true")],
        ),
        ("const items = []; x = items.length < 0 || flag;", &[]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::NegateCondition),
            expected(want),
            "{source}"
        );
        assert!(
            !result.mutants.iter().any(|m| {
                (m.original == "items.length >= 0" && m.replacement == "true")
                    || (m.original == "items.length < 0" && m.replacement == "false")
            }),
            "{source}: an equivalent constant survived"
        );
    }
}

#[test]
fn equality_loop_test_gets_no_new_true_constant() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        (
            "while (n === 0) step();",
            &[("===", "!=="), ("n === 0", "false")],
        ),
        (
            "do step(); while (n == 0);",
            &[("==", "!="), ("n == 0", "false")],
        ),
        (
            "for (; n === 0; ) step();",
            &[("===", "!=="), ("n === 0", "false")],
        ),
        // The `true` constant of `!==` exists on main and keeps its id.
        (
            "while (n !== 0) step();",
            &[("!==", "==="), ("n !== 0", "true"), ("n !== 0", "false")],
        ),
        (
            "if (n === 0) step();",
            &[("===", "!=="), ("n === 0", "false"), ("n === 0", "true")],
        ),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(want),
            "{source}"
        );
        let negate_true = result
            .mutants
            .iter()
            .any(|m| m.operator == Operator::NegateCondition && m.replacement == "true");
        assert!(!negate_true || source.starts_with("if"), "{source}");
    }
}

#[test]
fn equivalent_constants_look_through_logical_not() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        // `!(n >= 0)` is always false for an array length.
        ("const items = []; x = !(items.length >= 0) || flag;", &[]),
        (
            "const items = []; if (!(items.length >= 0)) work();",
            &[("!(items.length >= 0)", "true")],
        ),
        // `!!(n >= 0)` is always true.
        ("const items = []; x = !!(items.length >= 0) && flag;", &[]),
        ("x = !(a >= 0) || flag;", &[("!(a >= 0)", "false")]),
    ];
    for (source, want) in cases {
        let result = run(source, JS);
        assert_eq!(
            pairs(&result, Operator::NegateCondition),
            expected(want),
            "{source}"
        );
    }
}
