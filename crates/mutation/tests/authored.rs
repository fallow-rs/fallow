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
