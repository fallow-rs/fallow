//! Authored edits: the switch of an authored mutant runs the source with the
//! edit applied, and the inactive switch runs the original source.

mod common;

use common::{assert_runs_like_each_mutant, run_with};
use fallow_mutation::{AuthoredEdit, MutationOptions, Operator, SourceKind};

fn edit(source: &str, key: &str, find: &str, replacement: &str) -> AuthoredEdit {
    let Some(start) = source.find(find) else {
        panic!("the fixture does not hold {find:?}");
    };
    AuthoredEdit {
        key: key.to_owned(),
        region: (start as u32, (start + find.len()) as u32),
        replacement: replacement.to_owned(),
    }
}

/// Options with only the authored edits. An operator mutant of a loop can
/// run forever in the node check, which has no timeout.
fn options(edits: Vec<AuthoredEdit>) -> MutationOptions {
    MutationOptions {
        operators: Vec::new(),
        authored: edits,
        ..MutationOptions::default()
    }
}

fn authored_count(source: &str, edits: Vec<AuthoredEdit>) -> usize {
    run_with(source, SourceKind::Js, &options(edits))
        .mutants
        .iter()
        .filter(|mutant| mutant.operator == Operator::Authored)
        .count()
}

const RETRY: &str = r"
function retry(write, attempts) {
  let done = 0;
  for (let i = 0; i < attempts; i++) {
    const ok = write(i);
    if (ok) { done++; break; }
  }
  return done;
}
let calls = 0;
console.log(retry((i) => { calls++; return i === 2; }, 5), calls);
";

#[test]
fn an_authored_edit_runs_like_the_patched_source() {
    let edits = vec![
        edit(
            RETRY,
            "skip-write",
            "const ok = write(i);",
            "const ok = i > 1;",
        ),
        edit(RETRY, "off-by-one", "i < attempts", "i < attempts - 1"),
        edit(RETRY, "no-break", "done++; break;", "done++;"),
    ];
    let options = options(edits);
    let result = run_with(RETRY, SourceKind::Js, &options);
    let authored: Vec<_> = result
        .mutants
        .iter()
        .filter(|mutant| mutant.operator == Operator::Authored)
        .collect();
    assert_eq!(authored.len(), 3);
    for mutant in &authored {
        assert_eq!(mutant.change.from, "<authored>");
        assert_eq!(mutant.change.to, "<authored>");
        assert_eq!(
            mutant
                .enclosing_function
                .as_ref()
                .and_then(|function| function.name.as_deref()),
            Some("retry")
        );
    }
    assert_eq!(assert_runs_like_each_mutant(RETRY, &options), 3);
}

#[test]
fn the_operators_do_not_filter_an_authored_edit() {
    let edits = vec![edit(RETRY, "off-by-one", "i < attempts", "i <= attempts")];
    let options = MutationOptions {
        operators: Vec::new(),
        ranges: Some(Vec::new()),
        ..options(edits)
    };
    let result = run_with(RETRY, SourceKind::Js, &options);
    assert_eq!(result.mutants.len(), 1);
    assert_eq!(result.mutants[0].operator, Operator::Authored);
    assert_runs_like_each_mutant(RETRY, &options);
}

#[test]
fn the_id_depends_on_the_key_and_the_replacement() {
    let id = |key: &str, replacement: &str| {
        let result = run_with(
            RETRY,
            SourceKind::Js,
            &options(vec![edit(RETRY, key, "i < attempts", replacement)]),
        );
        result
            .mutants
            .into_iter()
            .find(|mutant| mutant.operator == Operator::Authored)
            .map(|mutant| mutant.id)
    };
    let first = id("a", "i <= attempts");
    assert!(first.is_some());
    assert_eq!(first, id("a", "i <= attempts"));
    assert_ne!(first, id("b", "i <= attempts"));
    assert_ne!(first, id("a", "i < attempts + 1"));
}

#[test]
fn a_wrap_keeps_this_typeof_and_the_short_circuit() {
    // A wrap of the member callee would lose `this`, a wrap of `missing`
    // would throw in `typeof`, and a wrap of `n?.x` would end the short
    // circuit of `?.`. The host is the node around each of them, so the
    // inactive switch runs as the original.
    let source = r"
const box = { v: 1, get() { return this.v; } };
const a = box.get();
const t = typeof missing;
const n = null;
const c = n?.x.y;
console.log(a, t, c);
";
    let edits = vec![
        edit(source, "callee", "box.get", "box.get.bind({ v: 2 })"),
        edit(source, "typeof", "missing", "box"),
        edit(source, "chain", "n?.x", "n?.z"),
    ];
    let options = options(edits);
    let result = run_with(source, SourceKind::Js, &options);
    let authored = result
        .mutants
        .iter()
        .filter(|mutant| mutant.operator == Operator::Authored)
        .count();
    assert_eq!(authored, 3);
    assert_runs_like_each_mutant(source, &options);
}

#[test]
fn a_top_level_statement_edit_has_no_host() {
    let source = "const n = null;\nconsole.log(n);\n";
    let edits = vec![edit(source, "statement", "const n = null;", "const n = 1;")];
    assert_eq!(authored_count(source, edits), 0);
}

#[test]
fn an_edit_in_a_shorthand_property_uses_the_object() {
    let source = "const a = 1;\nconst b = 2;\nconst o = { a, b };\nconsole.log(o.a + o.b);\n";
    let options = options(vec![edit(source, "shorthand", "a, b", "a: b, b")]);
    let result = run_with(source, SourceKind::Js, &options);
    assert_eq!(
        result
            .mutants
            .iter()
            .filter(|m| m.operator == Operator::Authored)
            .count(),
        1
    );
    assert_runs_like_each_mutant(source, &options);
}

#[test]
fn an_edit_of_a_whole_function_body_uses_a_statement_switch() {
    let source = "function f(x) {\n  const y = x * 2;\n  return y;\n}\nconsole.log(f(3));\n";
    let options = options(vec![edit(
        source,
        "body",
        "const y = x * 2;\n  return y;",
        "const y = x + 2;\n  return y;",
    )]);
    assert_runs_like_each_mutant(source, &options);
}

#[test]
fn the_instrumented_text_parses_but_has_reserved_names() {
    let options = options(vec![edit(
        RETRY,
        "off-by-one",
        "i < attempts",
        "i <= attempts",
    )]);
    let result = run_with(RETRY, SourceKind::Js, &options);
    assert!(fallow_mutation::parses(&result.code, SourceKind::Js));
    assert!(fallow_mutation::outline(&result.code, SourceKind::Js).is_err());
}

#[test]
fn an_edit_that_changes_precedence_runs_the_patched_program() {
    let source = "function f() {\n  return 2 * 3;\n}\nconsole.log(f());\n";
    let options = options(vec![edit(source, "precedence", "3", "3 + 1")]);
    assert_eq!(assert_runs_like_each_mutant(source, &options), 1);
}

#[test]
fn a_parenthesized_member_callee_keeps_its_receiver() {
    let source = "const obj = { v: 1, get() { return this.v; } };\nfunction g() {\n  return (obj.get)();\n}\nconsole.log(g());\n";
    let options = options(vec![edit(
        source,
        "receiver",
        "obj.get",
        "obj.get.bind({ v: 2 })",
    )]);
    assert_eq!(assert_runs_like_each_mutant(source, &options), 1);
}

#[test]
fn same_runtime_matches_type_only_and_comment_edits() {
    let equal_cases = [
        (
            "interface edit",
            SourceKind::Ts,
            "export interface Foo { a: number }\nexport const x = 1;\n",
            "export interface Foo { a: string; b?: boolean }\nexport const x = 1;\n",
        ),
        (
            "type alias edit",
            SourceKind::Ts,
            "type A = number;\nexport const x = 1;\n",
            "type A = string | null;\nexport const x = 1;\n",
        ),
        (
            "annotation edit",
            SourceKind::Ts,
            "export function f(x: number, y?: string): number { return x; }\n",
            "export function f(x: unknown, y: unknown): unknown { return x; }\n",
        ),
        (
            "comment edit",
            SourceKind::Ts,
            "// before\nexport const x = 1; /* note */\n",
            "/* after */\nexport const x = 1;\n",
        ),
        (
            "as type edit",
            SourceKind::Ts,
            "export const x = (a as Foo);\n",
            "export const x = (a as Bar);\n",
        ),
        (
            "as and satisfies removal",
            SourceKind::Ts,
            "export const x = a as Foo;\nexport const y = b satisfies Bar;\nexport const z = c!;\n",
            "export const x = a;\nexport const y = b;\nexport const z = c;\n",
        ),
        (
            "type-only import and export edits",
            SourceKind::Ts,
            "import type { A } from './a';\nimport { type B, c } from './b';\nexport { c, type B };\n",
            "import { c } from './b';\nexport { c };\n",
        ),
        (
            "function overload and this param",
            SourceKind::Ts,
            "export function f(x: number): number;\nexport function f(this: object, x: unknown) { return x; }\n",
            "export function f(x) { return x; }\n",
        ),
        (
            "class ts modifiers and implements",
            SourceKind::Ts,
            "abstract class C implements A, B { private readonly x?: number = 1; declare y: string; abstract m(): void; }\n",
            "class C { x = 1; }\n",
        ),
        (
            "jsx empty comment container",
            SourceKind::Tsx,
            "export const el = <Box<string>>{/* comment */}hi</Box>;\n",
            "export const el = <Box<number>>hi</Box>;\n",
        ),
    ];
    for (name, kind, original, patched) in equal_cases {
        assert!(
            fallow_mutation::same_runtime(original, patched, kind),
            "expected equal runtime for: {name}"
        );
    }
}

#[test]
fn same_runtime_rejects_runtime_and_non_erasable_edits() {
    let unequal_cases = [
        (
            "value edit",
            SourceKind::Ts,
            "export const LIMIT = 3;\n",
            "export const LIMIT = 4;\n",
        ),
        (
            "enum edit",
            SourceKind::Ts,
            "export enum E { A = 1, B = 2 }\n",
            "export enum E { A = 1, B = 3 }\n",
        ),
        (
            "const enum edit",
            SourceKind::Ts,
            "export const enum E { A = 1 }\n",
            "export const enum E { A = 2 }\n",
        ),
        (
            "namespace edit",
            SourceKind::Ts,
            "export namespace N { export const x = 1; }\n",
            "export namespace N { export const x = 2; }\n",
        ),
        (
            "as operand edit",
            SourceKind::Ts,
            "export const x = a as Foo;\n",
            "export const x = b as Foo;\n",
        ),
        (
            "constructor parameter property",
            SourceKind::Ts,
            "class C { constructor(public x: number) {} }\n",
            "class C { constructor(x: number) {} }\n",
        ),
        (
            "non-declare class field removal",
            SourceKind::Ts,
            "class C { x?: number; }\n",
            "class C {}\n",
        ),
        (
            "asi return newline",
            SourceKind::Ts,
            "export function f() {\n  return\n  1;\n}\n",
            "export function f() {\n  return 1;\n}\n",
        ),
        (
            "string whitespace",
            SourceKind::Ts,
            "export const s = 'a  b';\n",
            "export const s = 'a b';\n",
        ),
        (
            "template literal whitespace",
            SourceKind::Ts,
            "export const s = `a  ${x as number}`;\n",
            "export const s = `a ${x as number}`;\n",
        ),
        (
            "regex whitespace",
            SourceKind::Ts,
            "export const r = /a b/g;\n",
            "export const r = /ab/g;\n",
        ),
        (
            "jsx text whitespace",
            SourceKind::Tsx,
            "export const el = <p>a  b</p>;\n",
            "export const el = <p>a b</p>;\n",
        ),
        (
            "static modifier removal",
            SourceKind::Ts,
            "class C { static x = 1; }\n",
            "class C { x = 1; }\n",
        ),
        (
            "value import removal",
            SourceKind::Ts,
            "import { a, b } from './x';\nexport const v = a;\n",
            "import { a } from './x';\nexport const v = a;\n",
        ),
    ];
    for (name, kind, original, patched) in unequal_cases {
        assert!(
            !fallow_mutation::same_runtime(original, patched, kind),
            "expected different runtime for: {name}"
        );
    }
}

#[test]
fn same_runtime_rejects_loader_pragma_decorator_and_module_edits() {
    let unequal_cases = [
        (
            "inline type import side-effect removal",
            SourceKind::Ts,
            "import { type X } from './side';\nexport const v = 1;\n",
            "export const v = 1;\n",
        ),
        (
            "inline type re-export side-effect removal",
            SourceKind::Ts,
            "export { type X } from './side';\nexport const v = 1;\n",
            "export const v = 1;\n",
        ),
        (
            "jsx pragma comment edit",
            SourceKind::Tsx,
            "/** @jsx h */\nexport const el = <div />;\n",
            "/** @jsx j */\nexport const el = <div />;\n",
        ),
        (
            "decorated field type annotation edit",
            SourceKind::Ts,
            "class C { @mark x: number = 1; }\n",
            "class C { @mark x: string = 1; }\n",
        ),
        (
            "decorated parameter type annotation edit",
            SourceKind::Ts,
            "class C { m(@mark x: number) { return x; } }\n",
            "class C { m(@mark x: string) { return x; } }\n",
        ),
        (
            "decorated class constructor parameter type edit",
            SourceKind::Ts,
            "@injectable class C { constructor(x: Foo) {} }\n",
            "@injectable class C { constructor(x: Bar) {} }\n",
        ),
        (
            "decorated declare field removal",
            SourceKind::Ts,
            "class C { @mark declare x: number; }\n",
            "class C { declare x: number; }\n",
        ),
        (
            "declare const enum value edit",
            SourceKind::Ts,
            "declare const enum E { A = 1 }\nexport const out = E.A;\n",
            "declare const enum E { A = 2 }\nexport const out = E.A;\n",
        ),
        (
            "script to external module via export type",
            SourceKind::Ts,
            "function f() { return this; }\n",
            "export type T = number;\nfunction f() { return this; }\n",
        ),
    ];
    for (name, kind, original, patched) in unequal_cases {
        assert!(
            !fallow_mutation::same_runtime(original, patched, kind),
            "expected different runtime for: {name}"
        );
    }
}

#[test]
fn compare_runtime_detects_added_module_specifiers() {
    let orig = "import { a } from './a.js';\nexport const x = a;\n";
    let same_import = "import { a } from './a.js';\nexport const x = a + 1;\n";
    let changed_import = "import { a } from './b.js';\nexport const x = a;\n";
    let added_reexport =
        "import { a } from './a.js';\nexport { b } from './b.js';\nexport const x = a;\n";
    let added_require = "import { a } from './a.js';\nexport const x = require('./b.js');\n";

    let cmp_same = fallow_mutation::compare_runtime(orig, same_import, SourceKind::Ts);
    assert!(!cmp_same.same_runtime);
    assert!(!cmp_same.adds_module_specifier);

    for changed in [changed_import, added_reexport, added_require] {
        let cmp = fallow_mutation::compare_runtime(orig, changed, SourceKind::Ts);
        assert!(!cmp.same_runtime);
        assert!(
            cmp.adds_module_specifier,
            "expected adds_module_specifier for:\n{changed}"
        );
    }
}
