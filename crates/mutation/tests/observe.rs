//! The observers of the survivor cause pass.

#![expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]

mod common;

use fallow_mutation::{MutationOptions, Operator, SourceKind, instrument};

fn observed(source: &str) -> fallow_mutation::Instrumented {
    let options = MutationOptions {
        observe: true,
        ..MutationOptions::default()
    };
    instrument(source, "src/a.js", SourceKind::Js, &options).unwrap()
}

/// A runtime that logs each observation as `id same original operands`.
const RUNTIME: &str = r#"
const seen = [];
globalThis.__fallowMutation = {
  a: () => false,
  c: () => {},
  o: (value, operands, rest) => {
    for (let i = 0; i < rest.length; i += 2) {
      let same;
      try { const m = rest[i + 1](); same = m === value; } catch { same = false; }
      seen.push(`${rest[i]} ${same} ${String(value)} ${operands === null ? "-" : operands().join(",")}`);
    }
    return value;
  },
};
process.on("exit", () => process.stdout.write(seen.sort().join("\n") + "\n"));
"#;

const SOURCE: &str = "function above(a, b) {\n  return a > b;\n}\n\
function bump(n) {\n  n += 1;\n  return n;\n}\n\
console.log(above(2, 1), above(1, 1), bump(1));\n";

#[test]
fn an_observer_keeps_the_original_value_and_compares_each_mutant() {
    let result = observed(SOURCE);
    common::assert_valid(&result.code, SourceKind::Js);
    let Some((plain, _)) = common::run_node(SOURCE) else {
        return;
    };
    let (output, code) = common::run_node(&format!("{RUNTIME}{}", result.code)).unwrap();
    assert_eq!(code, Some(0), "{output}\n{}", result.code);
    assert!(output.starts_with(&plain), "{output}");
    let id = |operator: Operator, replacement: &str| {
        result
            .mutants
            .iter()
            .find(|mutant| mutant.operator == operator && mutant.replacement == replacement)
            .unwrap()
            .id
            .to_string()
    };
    let ge = id(Operator::RelationalOperator, ">=");
    // `2 > 1` and `2 >= 1` agree; `1 > 1` and `1 >= 1` differ.
    assert!(output.contains(&format!("{ge} true true 2,1")), "{output}");
    assert!(
        output.contains(&format!("{ge} false false 1,1")),
        "{output}"
    );
}

#[test]
fn an_impure_site_gets_no_observer() {
    let result = observed(SOURCE);
    let update = result
        .mutants
        .iter()
        .find(|mutant| mutant.original == "+=")
        .unwrap();
    let call = format!("\"{}\", () =>", update.id);
    assert!(!result.code.contains(&call), "{}", result.code);
}

#[test]
fn without_observe_the_output_has_no_observer_and_the_same_ids() {
    let plain = instrument(
        SOURCE,
        "src/a.js",
        SourceKind::Js,
        &MutationOptions::default(),
    )
    .unwrap();
    let with = observed(SOURCE);
    assert!(!plain.code.contains("__fallow_m_o"), "{}", plain.code);
    assert!(with.code.contains("function __fallow_m_o(v, p, ...r)"));
    let ids = |result: &fallow_mutation::Instrumented| {
        result
            .mutants
            .iter()
            .map(|mutant| mutant.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&plain), ids(&with));
}

#[test]
fn a_realm_without_the_prelude_gets_the_original_value() {
    let result = observed("function above(a, b) {\n  return a > b;\n}\n");
    let start = result.code.find("function above").unwrap();
    let body = &result.code[start..];
    // The function text runs where no prelude function exists, as after a
    // `toString` into another realm.
    let script = format!(
        "const f = new Function(\"return (\" + {body:?} + \")\")();\nconsole.log(f(2, 1), f(1, 1));\n"
    );
    let Some((output, code)) = common::run_node(&script) else {
        return;
    };
    assert_eq!(
        (output.as_str(), code),
        ("true false\n", Some(0)),
        "{script}"
    );
}

#[test]
fn observed_code_runs_like_the_original_and_like_each_mutant() {
    // No loop: a mutant of a loop test can run forever.
    let source = "const items = [{ a: 1 }, null, { a: 3 }];\n\
const score = (item, total) => (item?.a > 1 && total >= 0 ? total + item.a * 2 : total - 1);\n\
const total = score(items[2], score(items[1], score(items[0], 0)));\n\
const label = total > 4 ? `big ${total}` : \"small\";\n\
console.log(total, label, items.length === 3 || !items[0]);\n";
    let options = MutationOptions {
        observe: true,
        ..MutationOptions::default()
    };
    common::assert_runs_like_each_mutant(source, &options);
}

#[test]
fn a_condition_mutant_is_marked_for_a_truthiness_compare() {
    let result = observed("export function pick(n) {\n  if (n) return 1;\n  return 0;\n}\n");
    let condition = result
        .mutants
        .iter()
        .find(|mutant| mutant.operator == Operator::NegateCondition)
        .unwrap();
    let marked = format!("\"?{}\", () =>", condition.id);
    assert!(result.code.contains(&marked), "{}", result.code);
}
