use super::*;
use crate::duplication::normalize::normalize_and_hash;
use fallow_config::DetectionMode;

fn hashes(path: &str, code: &str, mode: DetectionMode) -> Vec<u64> {
    normalize_and_hash(&tokenize_file(Path::new(path), code, false).tokens, mode)
        .into_iter()
        .map(|token| token.hash)
        .collect()
}

/// Pairs of different code whose tokens are the same.
const PAIRS: &[(&str, &str)] = &[
    ("f(<p>One</p>)", "f(<p>Two</p>)"),
    ("f(<><p /></>)", "f(<p />)"),
    ("f(<a.b />)", "f(<a b />)"),
    (
        "async () => { for await (const a of b) c(a); }",
        "async () => { for (const a of b) c(a); }",
    ),
    ("function* f() {}", "function f() {}"),
    ("function* f() { yield* a; }", "function* f() { yield a; }"),
    ("class A { get a() {} }", "class A { a() {} }"),
    ("class A { get a() {} }", "class A { set a() {} }"),
    ("class A { static a() {} }", "class A { a() {} }"),
    ("class A { private a() {} }", "class A { public a() {} }"),
    ("class A { readonly a = 1 }", "class A { a = 1 }"),
    ("class A { override a() {} }", "class A { a() {} }"),
    ("class A { [a]() {} }", "class A { a() {} }"),
    ("class A { accessor a = 1 }", "class A { a = 1 }"),
    ("class A { #a = 1 }", "class A { #b = 1 }"),
    ("abstract class A {}", "class A {}"),
    (
        "class A { constructor(private a: B) {} }",
        "class A { constructor(a: B) {} }",
    ),
    ("f({ get a() { return 1; } })", "f({ a() { return 1; } })"),
    ("f({ [a]: b })", "f({ a: b })"),
    ("f(([c]) => c)", "f((c) => c)"),
    ("const [, a] = b", "const [a] = b"),
    ("f([, a])", "f([a])"),
    ("const [...a] = b", "const [a] = b"),
    ("f(a?.b)", "f(a.b)"),
    ("f(a?.[b])", "f(a[b])"),
    ("f(a?.())", "f(a())"),
    ("f(a!.b)", "f(a.b)"),
    ("f(this.#a)", "f(this.#b)"),
    ("f(this?.#a)", "f(this.#a)"),
    ("f(#a in b)", "f(#c in b)"),
    ("f(10n)", "f(11n)"),
    ("f((a + b) * a)", "f(a + b * a)"),
    ("f(import(a))", "f(a)"),
    ("x: for (;;) { break x; }", "y: for (;;) { break y; }"),
    ("x: for (;;) { break x; }", "x: for (;;) { break; }"),
    ("f(); debugger;", "f();"),
    ("using a = b;", "const a = b;"),
    ("type A = T[]", "type A = T"),
    ("type A = [T]", "type A = T"),
    ("type A = readonly T[]", "type A = T[]"),
    ("type A = keyof T", "type A = T"),
    ("type A = typeof a", "type A = a"),
    ("type A = T | U", "type A = T & U"),
    ("type A = (T | U)[]", "type A = T | U[]"),
    ("type A = T[K]", "type A = [T, K]"),
    ("type A = T extends U ? V : W", "type A = [T, U, V, W]"),
    ("type A = `a${T}`", "type A = `b${T}`"),
    ("type A = [object[], T]", "type A = [object, T[]]"),
    ("type A = [T, object]", "type A = [object, T]"),
    ("interface A { (): T }", "interface A { new (): T }"),
    ("[a] = b", "a = b"),
    ("[a] = b", "[, a] = b"),
    ("[a] = b", "[...a] = b"),
    ("f(<X a={b} />)", "f(<X a b />)"),
    ("f(a - (b - c))", "f(a - b - c)"),
    ("f((a ** b) ** c)", "f(a ** b ** c)"),
    ("f(!(a && b))", "f(!a && b)"),
    ("f((a?.b).c)", "f(a?.b.c)"),
    ("f(new (a())())", "f(new a()())"),
    ("f((a, b))", "f(a, b)"),
    ("type A = { a?: T }", "type A = { a: T }"),
    ("type A = { [K in T]?: U }", "type A = { [K in T]: U }"),
    ("type A<T extends U> = T", "type A<T = U> = T"),
    ("let a: symbol", "let a: object"),
    ("function f(a?: T) {}", "function f(a: T) {}"),
    (
        "function f(a): a is T { return a; }",
        "function f(a): asserts a is T { return a; }",
    ),
];

/// The new syntax changes a hash, never the number of tokens. The minimum
/// clone size and the span of a clone thus stay as they are.
#[test]
fn syntax_without_a_token_splits_blocks_and_adds_no_token() {
    for (left, right) in PAIRS {
        let path = if left.contains("/>") || left.contains("</") {
            "a.tsx"
        } else {
            "a.ts"
        };
        let (a, b) = (
            hashes(path, left, DetectionMode::Exact),
            hashes(path, right, DetectionMode::Exact),
        );
        assert!(!a.is_empty(), "{left} does not parse");
        assert_eq!(a.len(), b.len(), "{left} and {right}");
        assert_ne!(a, b, "{left} and {right}");
    }
}

/// A label and a private name are identifiers, and JSX text is a string.
#[test]
fn loose_mode_blinds_the_values_of_details() {
    for (left, right) in [
        ("f(<p>One</p>)", "f(<p>Two</p>)"),
        ("f(this.#a)", "f(this.#b)"),
        ("f(10n)", "f(11n)"),
        ("x: for (;;) { break x; }", "y: for (;;) { break y; }"),
    ] {
        assert_eq!(
            hashes("a.tsx", left, DetectionMode::Loose),
            hashes("a.tsx", right, DetectionMode::Loose),
            "{left} and {right}"
        );
    }
    assert_ne!(
        hashes("a.tsx", "f(<p>One</p>)", DetectionMode::Loose),
        hashes("a.tsx", "f(<p></p>)", DetectionMode::Loose),
    );
}

/// Layout and parentheses that group nothing are not a difference.
#[test]
fn layout_is_not_a_detail() {
    for (left, right) in [
        ("f(<p>One  two</p>)", "f(<p>\n  One\n  two\n</p>)"),
        ("() => { return (a + b); }", "() => { return a + b; }"),
        ("f((a * b) + c)", "f(a * b + c)"),
        ("f((a()).b, (new A()).c)", "f(a().b, new A().c)"),
        ("f(!(await a), ((a)))", "f(!await a, a)"),
        ("f(<p>One{/* c */}two</p>)", "f(<p>Onetwo</p>)"),
        ("() => { return (<p />); }", "() => { return <p />; }"),
        ("f(a?.b)", "f(a /* c */ ?. b)"),
    ] {
        assert_eq!(
            hashes("a.tsx", left, DetectionMode::Exact),
            hashes("a.tsx", right, DetectionMode::Exact),
            "{left} and {right}"
        );
    }
}

/// `crossLanguage` compares `.ts` with `.js`, so syntax that only TypeScript
/// has must leave no detail.
#[test]
fn cross_language_leaves_no_typescript_detail() {
    let ts = "f((a as T).b, (a satisfies T) * c, (a!)()); abstract class A { private readonly a?: T[] = b!.c; static d(e?: U): void { f<V>(e as W); } }";
    let js = "f(a.b, a * c, a()); class A { a = b.c; static d(e) { f(e); } }";
    let details = |path: &str, code: &str| {
        let tokens = tokenize_file_cross_language(Path::new(path), code, true, false).tokens;
        tokens
            .details()
            .map(|(token, kind, text)| (token, kind, text.to_owned()))
            .collect::<Vec<_>>()
    };
    assert_eq!(details("a.ts", ts), details("a.js", js));
}

/// `debugger` belongs to its own function, so the function after it stays
/// equal to its copies.
#[test]
fn a_detail_does_not_reach_the_next_function() {
    let alone = hashes("a.ts", "function g() { return a; }", DetectionMode::Exact);
    let after = hashes(
        "a.ts",
        "function f() { b(); debugger; } function g() { return a; }",
        DetectionMode::Exact,
    );
    assert!(after.ends_with(&alone));
}
