//! Mutant id stability: ids follow the enclosing function, not the absolute
//! file offset.

mod common;

use common::{run, run_with};
use fallow_mutation::{Instrumented, MutationOptions, Operator, SourceKind};

const BASE: &str = "function a(x) { return x + 1; }\nfunction b(y) { return y * 2; }\n";

fn ids_in(result: &Instrumented, function: &str) -> Vec<String> {
    result
        .mutants
        .iter()
        .filter(|m| {
            m.enclosing_function
                .as_ref()
                .and_then(|f| f.name.as_deref())
                == Some(function)
        })
        .map(|m| m.id.to_string())
        .collect()
}

#[test]
fn ids_are_sixteen_lowercase_hex_digits_and_unique() {
    let result = run(BASE, SourceKind::Js);
    assert!(!result.mutants.is_empty());
    let mut seen = std::collections::BTreeSet::new();
    for mutant in &result.mutants {
        let id = mutant.id.as_str();
        assert_eq!(id.len(), 16, "{id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{id}"
        );
        assert!(seen.insert(id.to_owned()), "duplicate id {id}");
    }
}

#[test]
fn an_edit_in_another_function_keeps_the_ids() {
    let before = run(BASE, SourceKind::Js);
    let edited = BASE.replace("y * 2", "y * 2 + y");
    let after = run(&edited, SourceKind::Js);
    assert!(!ids_in(&before, "a").is_empty());
    assert_eq!(ids_in(&before, "a"), ids_in(&after, "a"));
    assert_ne!(ids_in(&before, "b"), ids_in(&after, "b"));
}

#[test]
fn an_edit_inside_the_function_changes_the_ids() {
    let before = run(BASE, SourceKind::Js);
    let edited = BASE.replace("x + 1", "x + 10");
    let after = run(&edited, SourceKind::Js);
    let before_a = ids_in(&before, "a");
    let after_a = ids_in(&after, "a");
    assert!(!before_a.is_empty());
    assert_eq!(before_a.len(), after_a.len());
    assert!(before_a.iter().all(|id| !after_a.contains(id)));
    assert_eq!(ids_in(&before, "b"), ids_in(&after, "b"));
}

#[test]
fn moving_code_down_the_file_keeps_the_ids() {
    let before = run(BASE, SourceKind::Js);
    let after = run(&format!("// header\n\n{BASE}"), SourceKind::Js);
    assert!(!ids_in(&before, "b").is_empty());
    assert_eq!(ids_in(&before, "a"), ids_in(&after, "a"));
    assert_eq!(ids_in(&before, "b"), ids_in(&after, "b"));
}

#[test]
fn the_path_is_part_of_the_id() {
    let options = fallow_mutation::MutationOptions::default();
    let first = fallow_mutation::instrument(BASE, "src/one.js", SourceKind::Js, &options);
    let second = fallow_mutation::instrument(BASE, "src/two.js", SourceKind::Js, &options);
    let ids = |result: &Result<Instrumented, _>| -> Vec<String> {
        result.as_ref().map_or_else(
            |_| Vec::new(),
            |r| r.mutants.iter().map(|m| m.id.to_string()).collect(),
        )
    };
    assert!(!ids(&first).is_empty());
    assert_ne!(ids(&first), ids(&second));
}

#[test]
fn identical_top_level_statements_get_distinct_ids() {
    let result = run("x = a < b;\nx = a < b;\n", SourceKind::Js);
    let relational: Vec<_> = result
        .mutants
        .iter()
        .filter(|m| m.operator == Operator::RelationalOperator)
        .map(|m| m.id.clone())
        .collect();
    assert_eq!(relational.len(), 6);
    let unique: std::collections::BTreeSet<_> = relational.iter().collect();
    assert_eq!(unique.len(), 6);
}

/// An excluded mutant keeps its original text in the output, and each other
/// mutant keeps its id. A mutant with the same site text gets the same
/// occurrence number with and without the exclusion.
#[test]
fn an_excluded_mutant_leaves_the_output_and_the_other_ids_stay() {
    let source =
        "export const a = \"x\";\nexport const b = \"x\";\nexport const f = (n) => n + 1;\n";
    let all = run(source, SourceKind::Ts);
    let Some(first) = all.mutants.first().map(|mutant| mutant.id.clone()) else {
        panic!("the source has no mutant");
    };
    let options = MutationOptions {
        excluded: std::collections::BTreeSet::from([first.clone()]),
        ..MutationOptions::default()
    };
    let without = run_with(source, SourceKind::Ts, &options);
    assert!(!without.code.contains(first.as_str()), "{}", without.code);
    let kept: Vec<_> = all
        .mutants
        .iter()
        .filter(|mutant| mutant.id != first)
        .map(|mutant| mutant.id.clone())
        .collect();
    let ids: Vec<_> = without
        .mutants
        .iter()
        .map(|mutant| mutant.id.clone())
        .collect();
    assert_eq!(ids, kept);
    assert!(!kept.is_empty());
    for id in &kept {
        assert!(without.code.contains(id.as_str()));
    }
    assert!(
        without.code.contains("export const a = \"x\";"),
        "{}",
        without.code
    );
}

#[test]
fn selecting_only_the_second_equal_arrow_preserves_its_id() {
    let source = "const a = () => true;\nconst b = () => true;";
    let full = run(source, SourceKind::Js);
    let options = MutationOptions {
        ranges: Some(vec![(22, source.len() as u32)]),
        ..MutationOptions::default()
    };
    let second = run_with(source, SourceKind::Js, &options);
    assert_eq!(second.mutants.len(), 1);
    assert_eq!(ids_in(&second, "b"), ids_in(&full, "b"));
    assert_eq!(
        ids_in(&second, "b"),
        ids_in(&run("const b = () => true;", SourceKind::Js), "b")
    );
}

#[test]
fn range_and_operator_subsets_preserve_candidate_ids() {
    let source =
        "x = a < b; x = a < b; const f = x => x + 1; const g = x => x + 1; log(true); log(true);";
    let plan = |operators, ranges| {
        let options = MutationOptions {
            operators,
            ranges,
            ..MutationOptions::default()
        };
        fallow_mutation::instrument(source, "a.ts", SourceKind::Ts, &options)
            .unwrap_or_else(|error| panic!("{error}"))
            .mutants
    };
    let full = plan(Operator::ALL.to_vec(), None);
    assert!(full.len() > 10);
    // Reproducible subsets, including empty selections and repeated statements.
    let mut seed = 7_u64;
    let mut pick = || {
        seed = xxhash_rust::xxh3::xxh3_64(&seed.to_le_bytes());
        seed & 1 == 1
    };
    for _ in 0..256 {
        let operators = Operator::ALL.iter().copied().filter(|_| pick()).collect();
        let ranges = full.iter().filter(|_| pick()).map(|m| m.span).collect();
        for kept in plan(operators, Some(ranges)) {
            let expected = full.iter().find(|m| {
                m.span == kept.span
                    && m.operator == kept.operator
                    && m.replacement == kept.replacement
            });
            assert_eq!(expected.map(|m| &m.id), Some(&kept.id), "{kept:?}");
        }
    }
}

#[test]
fn an_owner_keeps_trivia_out_of_source_edits_but_keeps_types_and_directives() {
    let source = "function f(x: number) { 'use strict'; return (x + 1) || false; } function g() { return true; }";
    let before = run(source, SourceKind::Ts);
    let formatted = source
        .replace("x + 1", "x/* note */+\n 1")
        .replace(" || ", "||/* rhs */");
    assert_eq!(
        ids_in(&before, "f"),
        ids_in(&run(&formatted, SourceKind::Ts), "f")
    );
    let original = ids_in(&before, "f");
    assert!(!original.is_empty());
    assert!(!ids_in(&before, "g").is_empty());
    for (from, to) in [
        ("1", "2"),
        ("+", "-"),
        ("number", "any"),
        ("use strict", "use client"),
    ] {
        let after = run(&source.replace(from, to), SourceKind::Ts);
        assert!(
            ids_in(&after, "f").iter().all(|id| !original.contains(id)),
            "{from}"
        );
        assert_eq!(ids_in(&before, "g"), ids_in(&after, "g"));
    }
}

#[test]
fn named_members_distinguish_equal_bodies_without_using_sibling_order() {
    let left = "class A { static f() { return true; } f() { return true; } }";
    let right = "const obj = { get f() { return true; }, g() { return true; } };";
    let first = run(&format!("{left} {right}"), SourceKind::Js);
    let second = run(&format!("{right} {left}"), SourceKind::Js);
    let ids = |result: &Instrumented| {
        result
            .mutants
            .iter()
            .filter(|m| m.operator == Operator::BooleanLiteral)
            .map(|m| m.id.clone())
            .collect::<Vec<_>>()
    };
    let mut moved = ids(&second);
    assert_eq!(moved.len(), 4);
    moved.rotate_left(2);
    assert_eq!(ids(&first), moved);
    let alone = run("class A { f() { return true; } }", SourceKind::Js);
    assert_eq!(ids(&alone)[0], moved[1]);
}

#[test]
fn a_local_object_uses_its_function_inside_a_property() {
    let source = "const bag = { arr: [function f() { const obj = { a: 1 }; return true; }, function g() { return false; }] };";
    let options = MutationOptions {
        operators: vec![Operator::ObjectLiteral],
        ..MutationOptions::default()
    };
    let before = run_with(source, SourceKind::Js, &options);
    let after = run_with(&source.replace("false", "true"), SourceKind::Js, &options);
    assert_eq!(ids_in(&before, "f").len(), 1);
    assert_eq!(ids_in(&before, "f"), ids_in(&after, "f"));
}
