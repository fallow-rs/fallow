//! The `!=` and `==` swaps of a zero comparison on the size of a value.

mod common;

use common::{expected, pairs, run};
use fallow_mutation::{Operator, SourceKind};

const JS: SourceKind = SourceKind::Js;
const TS: SourceKind = SourceKind::Ts;

#[test]
fn a_zero_comparison_on_a_proven_size_gives_no_swap() {
    let js = [
        ("const s = `a${b}`; x = s.length > 0;", "s.length > 0"),
        ("const s = b + \"a\"; x = s.length > 0;", "s.length > 0"),
        ("const s = String(b); x = s.length > 0;", "s.length > 0"),
        ("const [a, ...c] = b; x = c.length > 0;", "c.length > 0"),
        ("const m = new Map(); x = m.size > 0;", "m.size > 0"),
        (
            "x = \"a\".replace(/a/, b).split(\",\").length > 0;",
            "\"a\".replace(/a/, b).split(\",\").length > 0",
        ),
        ("x = new Set(a).size > 0;", "new Set(a).size > 0"),
        (
            "x = Object.keys(a).length > 0;",
            "Object.keys(a).length > 0",
        ),
        (
            "const a = [...b]; const c = a.filter(f); x = c.length > 0;",
            "c.length > 0",
        ),
        (
            "const a = [...b]; x = a.map(f).join().trim().length > 0;",
            "a.map(f).join().trim().length > 0",
        ),
        (
            "const a = [...b]; const c = p ? a : \"\"; x = c.length > 0;",
            "c.length > 0",
        ),
    ];
    let ts = [
        ("const f = (s: string) => s.length > 0;", "s.length > 0"),
        (
            "const f = (s: string) => { const t = s.trim(); return t.length > 0; };",
            "t.length > 0",
        ),
        (
            "const f = (s: string | string[] | undefined) => s.length > 0;",
            "s.length > 0",
        ),
        (
            "const f = (s?: string) => (s?.trim() ?? \"\").length > 0;",
            "(s?.trim() ?? \"\").length > 0",
        ),
        (
            "const f = (s: \"a\" | \"b\") => s.length > 0;",
            "s.length > 0",
        ),
        ("let s = \"\"; s += b; x = s.length > 0;", "s.length > 0"),
        (
            "const a: Names[\"b\"] = []; x = a.length > 0;",
            "a.length > 0",
        ),
        (
            "const f = (m: ReadonlyMap<string, number>) => m.size > 0;",
            "m.size > 0",
        ),
        (
            "const a = [\"b\"] as const; x = a.length > 0;",
            "a.length > 0",
        ),
    ];
    for (source, text, kind) in js
        .map(|(source, text)| (source, text, JS))
        .into_iter()
        .chain(ts.map(|(source, text)| (source, text, TS)))
    {
        let result = run(source, kind);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(&[(">", ">="), (text, "false")]),
            "{source}"
        );
    }
}

#[test]
fn a_zero_comparison_on_a_proven_size_keeps_its_constant() {
    let result = run("const f = (s?: string) => s.length >= 0;", TS);
    assert_eq!(
        pairs(&result, Operator::RelationalOperator),
        expected(&[(">=", ">"), (">=", "=="), ("s.length >= 0", "true")]),
    );
}

#[test]
fn a_skipped_size_comparison_keeps_the_ids_of_the_other_mutants() {
    let id = |source: &str| {
        run(source, JS)
            .mutants
            .iter()
            .filter(|mutant| mutant.replacement == "!=")
            .map(|mutant| mutant.id.to_string())
            .collect::<Vec<_>>()
    };
    let kept = id(
        "{ const s = o; const f = () => s.length > 0; } { const s = o; const f = () => s.length > 0; }",
    );
    let skipped = id(
        "{ const s = `a`; const f = () => s.length > 0; } { const s = o; const f = () => s.length > 0; }",
    );
    assert_eq!(kept.len(), 2);
    assert_eq!(skipped, kept[1..]);
}

#[test]
fn a_zero_comparison_without_a_size_proof_keeps_its_swap() {
    let js = [
        ("let s = \"\"; s = o; x = s.length > 0;", "s.length > 0"),
        (
            "x = \"a\".split(o).length > 0;",
            "\"a\".split(o).length > 0",
        ),
        (
            "x = \"a\".replace(o, \"\").length > 0;",
            "\"a\".replace(o, \"\").length > 0",
        ),
        ("const f = (s = \"\") => s.length > 0;", "s.length > 0"),
        (
            "let [a, ...c] = b; c = o; x = c.length > 0;",
            "c.length > 0",
        ),
        ("const { a, ...c } = b; x = c.length > 0;", "c.length > 0"),
        ("const m = new Map(); x = m.length > 0;", "m.length > 0"),
        ("const s = \"a\"; x = s.size > 0;", "s.size > 0"),
        ("const s = a + b; x = s.length > 0;", "s.length > 0"),
        ("x = a.filter(f).length > 0;", "a.filter(f).length > 0"),
        (
            "const a = []; x = a.find(f).length > 0;",
            "a.find(f).length > 0",
        ),
        (
            "const s = \"a\"; x = s.at(0).foo.length > 0;",
            "s.at(0).foo.length > 0",
        ),
        (
            "const a = []; const c = p ? a : o; x = c.length > 0;",
            "c.length > 0",
        ),
        (
            "class Map {} const m = new Map(); x = m.size > 0;",
            "m.size > 0",
        ),
        (
            "function f(o) { with (o) { return String(a).length > 0; } }",
            "String(a).length > 0",
        ),
        (
            "const f = (Object) => Object.keys(a)\n  . length > 0;",
            "Object.keys(a)\n  . length > 0",
        ),
        (
            "const f = (Object) => Object.keys(a).length > 0;",
            "Object.keys(a).length > 0",
        ),
    ];
    let ts = [
        (
            "const f = (s: string | Sized) => s.length > 0;",
            "s.length > 0",
        ),
        (
            "const f = (s: string | Set<string>) => s.length > 0;",
            "s.length > 0",
        ),
        ("const f = (s?: string) => s?.length > 0;", "s?.length > 0"),
        (
            "const f = (s?: string) => s?.trim().length > 0;",
            "s?.trim().length > 0",
        ),
        (
            "const f = (s: string) => { const t = s as Sized; return t.length > 0; };",
            "t.length > 0",
        ),
        (
            "interface Set<T> { size: number } const f = (s: Set<string>) => s.size > 0;",
            "s.size > 0",
        ),
        ("const f = (s: string) => s.length > 1;", "s.length > 1"),
        (
            "let s: Sized | string = \"\"; s = o; x = s.length > 0;",
            "s.length > 0",
        ),
        (
            "const a: Sized = \"\"; let s = a; s = o; x = s.length > 0;",
            "s.length > 0",
        ),
        (
            "const f: (s?: Sized) => boolean = (s = \"\") => s.length > 0;",
            "s.length > 0",
        ),
    ];
    for (source, text, kind) in js
        .map(|(source, text)| (source, text, JS))
        .into_iter()
        .chain(ts.map(|(source, text)| (source, text, TS)))
    {
        let result = run(source, kind);
        assert_eq!(
            pairs(&result, Operator::RelationalOperator),
            expected(&[(">", ">="), (">", "!="), (text, "false")]),
            "{source}"
        );
    }
}
