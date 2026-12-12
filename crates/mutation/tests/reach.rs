//! Entry probes and the outline of a source file (see `reach.rs`).

#![expect(clippy::expect_used, reason = "tests expect to keep the setup short")]

mod common;

use common::{assert_valid, run_node};
use fallow_mutation::{
    MutationOptions, Operator, Outline, SourceKind, instrument_with_probes, outline, probe_key,
};

const PATH: &str = "src/fixture.ts";

fn probed(source: &str, kind: SourceKind, options: &MutationOptions) -> (String, Outline) {
    let (result, outline) = match instrument_with_probes(source, PATH, kind, options) {
        Ok(value) => value,
        Err(error) => panic!("instrument failed: {error}"),
    };
    assert_valid(&result.code, kind);
    (result.code, outline)
}

fn parses(code: &str, kind: SourceKind) -> bool {
    std::panic::catch_unwind(|| assert_valid(code, kind)).is_ok()
}

fn no_mutants() -> MutationOptions {
    MutationOptions {
        operators: Vec::new(),
        ..MutationOptions::default()
    }
}

fn probe(ordinal: &str) -> String {
    format!("r{}.{ordinal}", probe_key(PATH))
}

/// Runs the probed code in Node with a runtime that prints each probe id on
/// its first hit, then the output of the program. `None` without `node`.
fn entered(code: &str) -> Option<Vec<String>> {
    let script = format!(
        "const seen = new Set(); const r = (id) => {{ if (!seen.has(id)) {{ seen.add(id); console.log('probe ' + id); }} }}; globalThis.__fallowMutation = {{ g: 1, a: () => false, c: () => {{}}, r }};\n{code}"
    );
    let (out, status) = run_node(&script)?;
    assert_eq!(status, Some(0), "the probed code fails: {out}\n---\n{code}");
    Some(out.lines().map(str::to_owned).collect())
}

#[test]
fn probe_key_is_stable_and_hex() {
    let key = probe_key("src/a.ts");
    assert_eq!(key.len(), 16);
    assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(key, probe_key("src/a.ts"));
    assert_ne!(key, probe_key("src/b.ts"));
}

#[test]
fn outline_lists_outer_function_bodies_only() {
    let source = "import { x } from './x';\nexport function f(a = 1) { return () => a; }\nconst g = (b) => b + x;\nclass C { field = 2; static { init(); } m() { return 1; } get v() { return 2; } }\nexport const o = { k() { return 3; } };\n";
    let outline = outline(source, SourceKind::Ts).expect("outline");
    let bodies: Vec<&str> = outline
        .bodies
        .iter()
        .map(|body| &source[body.span.0 as usize..body.span.1 as usize])
        .collect();
    assert_eq!(
        bodies,
        [
            "{ return () => a; }",
            "b + x",
            "{ return 1; }",
            "{ return 2; }",
            "{ return 3; }",
        ]
    );
}

#[test]
fn a_body_change_keeps_the_skeleton() {
    let before = "export const f = (a) => a + 1;\nexport function g() { return 1; }\n";
    let after = "export const f = (a) => a - 1;\nexport function g() { return 1; }\n";
    let old = outline(before, SourceKind::Ts).expect("outline");
    let new = outline(after, SourceKind::Ts).expect("outline");
    assert_eq!(old.skeleton, new.skeleton);
    assert_ne!(old.bodies[0].hash, new.bodies[0].hash);
    assert_eq!(old.bodies[1].hash, new.bodies[1].hash);
}

#[test]
fn code_outside_bodies_changes_the_skeleton() {
    let base = "export function f(a) { return a; }\nclass C { x = 1; }\n";
    for changed in [
        // a class field initializer
        "export function f(a) { return a; }\nclass C { x = 2; }\n",
        // a new import
        "import './side';\nexport function f(a) { return a; }\nclass C { x = 1; }\n",
        // a decorator
        "export function f(a) { return a; }\n@sealed class C { x = 1; }\n",
    ] {
        let old = outline(base, SourceKind::Ts).expect("outline");
        let new = outline(changed, SourceKind::Ts).expect("outline");
        assert_ne!(old.skeleton, new.skeleton, "{changed}");
    }
    // A parameter (`f.length`, default values) and a new exported function
    // change a binding, which the rule checks against the code that reads
    // it.
    for changed in [
        "export function f(a, b) { return a; }\nclass C { x = 1; }\n",
        "export function f(a) { return a; }\nexport function g() {}\nclass C { x = 1; }\n",
    ] {
        let old = outline(base, SourceKind::Ts).expect("outline");
        let new = outline(changed, SourceKind::Ts).expect("outline");
        assert_ne!(old.bindings, new.bindings, "{changed}");
    }
}

#[test]
fn each_outer_function_gets_one_probe_and_the_module_one() {
    let source = "export const f = (a) => a + 1;\nexport function g(b) { \"use strict\"\n return b; }\nconst o = { get v() { return 1; } };\n";
    let (code, outline) = probed(source, SourceKind::Ts, &no_mutants());
    assert_eq!(outline.bodies.len(), 3);
    for ordinal in ["m", "0", "1", "2"] {
        let call = if ordinal == "m" {
            format!("m.r(\"{}\")", probe(ordinal))
        } else {
            format!("__fallow_m_r({ordinal},\"{}\")", probe_key(PATH))
        };
        assert_eq!(code.matches(&call).count(), 1, "{ordinal}\n{code}");
    }
    // The directive stays the first statement of the body.
    assert!(
        code.contains("{ \"use strict\";typeof __fallow_m_r"),
        "{code}"
    );
}

#[test]
fn probes_report_the_entered_functions() {
    let source = "function used(a) { return a + 1; }\nfunction unused(a) { return a - 1; }\nconst arrow = (a) => used(a);\nconsole.log(arrow(1));\n";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let Some(lines) = entered(&code) else {
        return;
    };
    assert_eq!(
        lines,
        [
            format!("probe {}", probe("m")),
            format!("probe {}", probe("2")),
            format!("probe {}", probe("0")),
            "2".to_owned(),
        ]
    );
}

/// Runs the probed code in Node with a runtime that counts the calls of
/// each probe id, then prints the counts. `epilogue` runs after the code,
/// and `bump()` starts a new epoch of the runtime.
fn probe_calls(code: &str, epilogue: &str) -> Option<Vec<String>> {
    let script = format!(
        "const calls = new Map(); const count = (id) => calls.set(id, (calls.get(id) ?? 0) + 1); globalThis.__fallowMutation = {{ g: 1, a: () => false, c: count, r: count }}; const bump = () => {{ globalThis.__fallowMutation.g += 1; }};\n{code}\n{epilogue}\nfor (const [id, n] of [...calls].sort()) console.log(id + ' ' + n);"
    );
    let (out, status) = run_node(&script)?;
    assert_eq!(status, Some(0), "the probed code fails: {out}\n---\n{code}");
    Some(out.lines().map(str::to_owned).collect())
}

#[test]
fn a_hot_function_reaches_the_runtime_once_per_epoch() {
    let source = "export function hot(a) { return a + 1; }\n";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let code = code.replace("export function", "function");
    let Some(lines) = probe_calls(
        &code,
        "for (let i = 0; i < 1000; i++) hot(i); bump(); for (let i = 0; i < 1000; i++) hot(i);",
    ) else {
        return;
    };
    assert_eq!(
        lines,
        [format!("{} 2", probe("0")), format!("{} 1", probe("m"))],
        "{code}"
    );
}

#[test]
fn a_null_runtime_does_not_change_the_program() {
    let source = "function f(a) { return a + 1; }\nconsole.log(f(1));\n";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let Some((out, status)) = run_node(&format!("globalThis.__fallowMutation = null;\n{code}"))
    else {
        return;
    };
    assert_eq!((out.trim(), status), ("2", Some(0)), "{code}");
}

/// The slot array exists from the first call, so the second call reads it
/// with no runtime.
#[test]
fn a_runtime_removed_after_a_probe_does_not_change_the_program() {
    let source = "function f(a) { return a + 1; }\nconsole.log(f(1));\n";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let Some((out, status)) = run_node(&format!(
        "globalThis.__fallowMutation = {{ g: 1, r() {{}} }};\n{code}\nglobalThis.__fallowMutation = null;\nconsole.log(f(2));"
    )) else {
        return;
    };
    assert_eq!((out.trim(), status), ("2\n3", Some(0)), "{code}");
}

/// A module can declare its own `undefined` binding, also after the first
/// call of a probe.
#[test]
fn a_module_binding_named_undefined_does_not_change_the_probes() {
    let source = "function f(a) { return a + 1; }\nconsole.log(f(1));\nconst undefined = 42;\nconsole.log(f(2));\n";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let Some(lines) = probe_calls(&format!("(() => {{\n{code}\n}})();"), "") else {
        return;
    };
    assert_eq!(
        lines,
        [
            "2".to_owned(),
            "3".to_owned(),
            format!("{} 1", probe("0")),
            format!("{} 1", probe("m")),
        ],
        "{code}"
    );
}

#[test]
fn a_body_that_another_module_evaluates_keeps_its_probe() {
    let a_path = "src/a.js";
    let (a, _) = instrument_with_probes(
        "function add(x) { return x + 1; }\nglobalThis.addSource = String(add);\n",
        a_path,
        SourceKind::Js,
        &no_mutants(),
    )
    .expect("instrument");
    let (b, _) = instrument_with_probes(
        "function run(v) { return eval(\"(\" + globalThis.addSource + \")\")(v); }\nglobalThis.run = run;\n",
        "src/b.js",
        SourceKind::Js,
        &no_mutants(),
    )
    .expect("instrument");
    let wrap = |code: &str| format!("(() => {{\n{code}\n}})();");
    let Some(lines) = entered(&format!(
        "{}\n{}\nconsole.log(globalThis.run(1));",
        wrap(&a.code),
        wrap(&b.code)
    )) else {
        return;
    };
    let moved = format!("probe r{}.0", probe_key(a_path));
    assert!(lines.contains(&moved), "{lines:?}");
}

#[test]
fn two_classic_scripts_in_one_scope_keep_the_probes_of_each() {
    let script = |path: &str, name: &str| {
        let (result, _) = instrument_with_probes(
            &format!("function {name}(x) {{ return x + 1; }}\n"),
            path,
            SourceKind::Js,
            &no_mutants(),
        )
        .expect("instrument");
        result.code
    };
    let a = script("src/a.js", "a");
    let b = script("src/b.js", "b");
    let Some(lines) = entered(&format!("{a}\n{b}\nconsole.log(a(1) + b(1));")) else {
        return;
    };
    for path in ["src/a.js", "src/b.js"] {
        let id = format!("probe r{}.0", probe_key(path));
        assert!(lines.contains(&id), "{id}: {lines:?}");
    }
}

#[test]
fn a_probed_text_with_no_mutant_has_no_mutant_prelude() {
    let source = "\"use strict\";\nexport const f = (a) => a + 1;\n";
    let (plain, _) = probed(source, SourceKind::Js, &no_mutants());
    assert!(!plain.contains("function __fallow_m_a"), "{plain}");
    assert!(!plain.contains("function __fallow_m_c"), "{plain}");
    assert!(
        plain.starts_with("// @ts-nocheck\n\"use strict\";"),
        "the directive stays the first statement: {plain}"
    );
    let (mutated, _) = probed(source, SourceKind::Js, &MutationOptions::default());
    assert!(mutated.contains("function __fallow_m_a"), "{mutated}");
}

#[test]
fn a_probed_text_with_a_leading_comment_or_hashbang_keeps_its_probes() {
    for head in [
        "// license\n",
        "/** @jsxImportSource preact */\n",
        "#!/usr/bin/env node\n",
    ] {
        let source = format!("{head}function f(a) {{ return a + 1; }}\nconsole.log(f(1));\n");
        for options in [no_mutants(), MutationOptions::default()] {
            let (code, _) = probed(&source, SourceKind::Js, &options);
            // The runtime of `entered` comes first, so a hashbang there would
            // not be on the first line. A line comment keeps the shape.
            let runnable = code
                .strip_prefix("#!")
                .map_or_else(|| code.clone(), |rest| format!("//{rest}"));
            let Some(lines) = entered(&runnable) else {
                return;
            };
            assert_eq!(
                lines,
                [
                    format!("probe {}", probe("m")),
                    format!("probe {}", probe("0")),
                    "2".to_owned(),
                ],
                "{code}"
            );
        }
    }
}

#[test]
fn arrow_source_keeps_the_returned_call_visible() {
    let source = r"const getCount = value => ({ count: value });
const handler = value => getCount(value);
console.log(/(?:return|=>)\s*getCount\(/.test(handler.toString()), handler(3).count);";
    let (code, _) = probed(source, SourceKind::Js, &no_mutants());
    let Some(lines) = entered(&code) else {
        return;
    };
    assert_eq!(lines.last().map(String::as_str), Some("true 3"), "{code}");
}

#[test]
fn probes_and_mutants_share_one_text() {
    let sources = [
        "export const f = (a) => a > 0 ? a + 1 : a - 1;\n",
        "export const f = (a) => a + 1;\nexport const g = (b) => (b && f(b));\n",
        "export const pick = (xs) => xs.filter((x) => x > 1).map((x) => x * 2);\n",
        "export const h = cond ? (a) => a + 1 : (b) => b - 1;\n",
        "export function k(a) {if (a < 1) { return a + 1; } return a - 1;}\n",
        "export const obj = { m(a) { return a === 1; }, n: (b) => ({ v: b + 1 }) };\n",
        "class C extends B { constructor(a) { super(a); this.a = a + 1; } }\n",
        "export async function* gen(a) { yield a + 1; }\n",
        "export const t = (a) => `${a + 1}`;\n",
        "export const s = a => a+1\n(0)\n",
    ];
    for source in sources {
        let (code, _) = probed(source, SourceKind::Js, &MutationOptions::default());
        let (plain, _) = probed(source, SourceKind::Js, &no_mutants());
        assert!(code.contains("__fallow_m_a("), "{source}");
        for text in [&code, &plain] {
            let calls = text.matches("typeof __fallow_m_r==").count();
            assert!(calls >= 1, "{text}");
        }
    }
}

#[test]
fn probed_code_runs_like_the_original_with_each_mutant_off() {
    let source = "const f = (a) => a > 0 ? a + 1 : a - 1;\nfunction g(xs) { return xs.map((x) => x * 2).filter((x) => x > 2); }\nconst o = { get v() { return f(2); } };\nconsole.log(f(1), f(-1), g([1, 2, 3]).join(','), o.v);\n";
    let Some((expected, _)) = run_node(source) else {
        return;
    };
    let (code, _) = probed(source, SourceKind::Js, &MutationOptions::default());
    let Some(lines) = entered(&code) else {
        return;
    };
    let output: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| !line.starts_with("probe "))
        .collect();
    assert_eq!(output.join("\n"), expected.trim_end());
}

#[test]
fn a_mutant_keeps_its_id_with_probes() {
    let source = "export const f = (a) => a + 1;\n";
    let plain =
        fallow_mutation::instrument(source, PATH, SourceKind::Ts, &MutationOptions::default())
            .expect("instrument");
    let (with_probes, _) =
        instrument_with_probes(source, PATH, SourceKind::Ts, &MutationOptions::default())
            .expect("instrument");
    let ids = |mutants: &[fallow_mutation::Mutant]| -> Vec<String> {
        mutants.iter().map(|mutant| mutant.id.0.clone()).collect()
    };
    assert_eq!(ids(&plain.mutants), ids(&with_probes.mutants));
    assert!(
        with_probes
            .mutants
            .iter()
            .any(|mutant| mutant.operator == Operator::ArithmeticOperator)
    );
}

#[test]
fn a_source_with_the_probe_name_is_refused() {
    let key = probe_key(PATH);
    for name in [
        "__fallow_m_r".to_owned(),
        format!("__fallow_m_q_{key}"),
        format!("__fallow_m_n_{key}"),
        format!("__fallow_m_s_{key}"),
    ] {
        let error = instrument_with_probes(
            &format!("const {name} = 1;\n"),
            PATH,
            SourceKind::Js,
            &no_mutants(),
        )
        .expect_err("reserved");
        assert!(error.to_string().contains(&name), "{error}");
    }
}

/// Instruments each source file below `FALLOW_PROBE_CORPUS` with probes and
/// the default operators, and checks that each output parses and places
/// each probe. Run with `cargo test -p fallow-mutation --test reach --
/// --ignored` and the variable set to a project folder.
#[test]
#[ignore = "needs a corpus folder in FALLOW_PROBE_CORPUS"]
#[expect(
    clippy::print_stderr,
    reason = "the corpus check reports how many files it probed"
)]
fn each_corpus_file_gets_valid_probes() {
    let Ok(root) = std::env::var("FALLOW_PROBE_CORPUS") else {
        return;
    };
    let checked: Vec<bool> = corpus_files(std::path::PathBuf::from(root))
        .into_iter()
        .filter_map(|(path, kind)| check_corpus_file(&path, kind))
        .collect();
    let probed = checked.iter().filter(|&&ok| ok).count();
    eprintln!("probed {probed} files, {} skipped", checked.len() - probed);
    assert!(probed > 0);
}

/// Each script file below `root`, without dot folders and `node_modules`.
fn corpus_files(root: std::path::PathBuf) -> Vec<(std::path::PathBuf, SourceKind)> {
    let mut stack = vec![root];
    let mut files = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') && name != "node_modules" {
                    stack.push(path);
                }
            } else if let Some(kind) = SourceKind::from_path(&name) {
                files.push((path, kind));
            }
        }
    }
    files
}

/// Probes one corpus file. `Some(true)` when the output parses and holds
/// each probe, `Some(false)` for a file that the instrumentation skips, and
/// `None` for a file that cannot be read.
fn check_corpus_file(path: &std::path::Path, kind: SourceKind) -> Option<bool> {
    let source = std::fs::read_to_string(path).ok()?;
    let (result, outline) =
        match instrument_with_probes(&source, PATH, kind, &MutationOptions::default()) {
            Ok(value) => value,
            Err(fallow_mutation::MutationError::ProbePlacement) => {
                panic!("no probe place in {}", path.display())
            }
            Err(_) => return Some(false),
        };
    if !parses(&result.code, kind) {
        // A text that fails also without probes is not a probe defect.
        let plain = fallow_mutation::instrument(&source, PATH, kind, &MutationOptions::default())
            .map(|plain| parses(&plain.code, kind));
        assert_eq!(plain, Ok(false), "{}", path.display());
        return Some(false);
    }
    let probes = result.code.matches("typeof __fallow_m_r==").count();
    assert_eq!(probes, outline.bodies.len(), "{}", path.display());
    let prelude_line = result
        .code
        .lines()
        .find(|line| line.contains("function __fallow_m_r("));
    assert!(
        prelude_line.is_some_and(|line| !line.trim_start().starts_with("//")),
        "the probe prelude is outside each comment: {}",
        path.display()
    );
    Some(true)
}

fn ts_outline(source: &str) -> Outline {
    outline(source, SourceKind::Ts).expect("outline")
}

#[test]
fn types_and_comments_do_not_change_the_outline() {
    let before = "import { a } from './a';\nexport function f(x: number) { return a(x); }\n";
    let after = "import type { T } from './t';\nimport { a } from './a';\n// a note\ninterface Shape { x: number }\ntype Id = string;\nexport function f(x: number) { return a(x); }\n";
    let old = ts_outline(before);
    let new = ts_outline(after);
    assert_eq!(old.skeleton, new.skeleton);
    assert_eq!(old.bindings, new.bindings);
    assert_eq!(old.bodies[0].key, new.bodies[0].key);
    assert_eq!(old.bodies[0].hash, new.bodies[0].hash);
}

#[test]
fn a_new_internal_declaration_is_a_binding_and_keeps_the_skeleton() {
    let before = "import { a } from './a';\nexport function f(x) { return a(x); }\nfunction g() { return 1; }\n";
    let after = "import { a, b } from './a';\nconst LIMIT = 2;\nfunction h(y) { return b(y) + LIMIT; }\nexport function f(x) { return a(x); }\nfunction g() { return 1; }\n";
    let old = ts_outline(before);
    let new = ts_outline(after);
    assert_eq!(old.skeleton, new.skeleton);
    for name in ["b", "LIMIT", "h"] {
        assert!(
            !old.bindings.contains_key(name) && new.bindings.contains_key(name),
            "{name}"
        );
    }
    // The keys of the other functions do not move with the insertion.
    for key in ["fn:f", "fn:g"] {
        let before = old.function(key).map(|index| old.bodies[index].hash);
        let after = new.function(key).map(|index| new.bodies[index].hash);
        assert!(before.is_some() && before == after, "{key}");
    }
}

#[test]
fn module_code_changes_the_skeleton() {
    let base = "import { a } from './a';\nexport const LIMIT = 2;\nregister(a);\n";
    for changed in [
        // a call at load
        "import { a } from './a';\nexport const LIMIT = 2;\nregister(a, 1);\n",
        // a new module
        "import { a } from './a';\nimport { c } from './c';\nexport const LIMIT = 2;\nregister(a);\n",
        // a new exported class
        "import { a } from './a';\nexport const LIMIT = 2;\nexport class G {}\nregister(a);\n",
        // a call in the initializer of an internal constant
        "import { a } from './a';\nconst seed = a();\nexport const LIMIT = 2;\nregister(a);\n",
    ] {
        assert_ne!(
            ts_outline(base).skeleton,
            ts_outline(changed).skeleton,
            "{changed}"
        );
    }
}

#[test]
fn an_exported_function_or_pure_constant_is_an_exported_binding() {
    let base = "import { a } from './a';\nexport const LIMIT = 2;\nregister(a);\nexport { a } from './a';\n";
    let old = ts_outline(base);
    for changed in [
        "import { a } from './a';\nexport const LIMIT = 3;\nregister(a);\nexport { a } from './a';\n",
        "import { a } from './a';\nexport const LIMIT = 2;\nexport function g() {}\nregister(a);\nexport { a } from './a';\n",
        "import { a } from './a';\nexport const LIMIT = 2;\nregister(a);\nexport { a, a as b } from './a';\n",
    ] {
        let new = ts_outline(changed);
        assert_eq!(old.skeleton, new.skeleton, "{changed}");
        assert!(
            old.bindings != new.bindings || old.reexports != new.reexports,
            "{changed}"
        );
    }
    assert_eq!(old.exports, vec!["LIMIT".to_owned(), "a".to_owned()]);
    let getter = ts_outline(
        "import { a } from './a';\nexport const LIMIT = { get v() { return 2; } };\nregister(a);\n",
    );
    assert!(
        !getter.exports.contains(&"LIMIT".to_owned()),
        "a getter is module code"
    );
}

#[test]
fn a_function_lists_the_names_that_it_references() {
    let outline =
        ts_outline("const LIMIT = 2;\nfunction f(x) { return helper(x) + LIMIT; }\nregister(f);\n");
    let f = &outline.bodies[outline.function("fn:f").expect("f")];
    assert!(f.refs.contains(&"LIMIT".to_owned()) && f.refs.contains(&"helper".to_owned()));
    assert!(outline.skeleton_refs.contains(&"f".to_owned()));
    assert!(!outline.skeleton_refs.contains(&"LIMIT".to_owned()));
}

#[test]
fn a_pure_declarator_names_its_span() {
    let source =
        "const KINDS = ['bar'];\nexport const LIMIT = 2;\nfunction f() { return KINDS; }\n";
    let outline = ts_outline(source);
    let kinds = source.find("'bar'").expect("literal") as u32;
    assert_eq!(outline.declarator_of((kinds, kinds + 5)), Some("KINDS"));
    let limit = source.find('2').expect("literal") as u32;
    assert_eq!(outline.declarator_of((limit, limit + 1)), Some("LIMIT"));
    assert!(outline.exports_name("LIMIT") && !outline.exports_name("KINDS"));
}

#[test]
fn an_import_that_starts_to_load_its_module_changes_the_skeleton() {
    // The transform removes an import with no value read, so the old file
    // never loads `./registry`. The new file reads `register` in a function
    // and loads it, also for a test that never calls the function.
    let unused = "import { register } from './registry';\nexport function used() { return 1; }\nexport function rare() { return 0; }\n";
    let typed = "import { register } from './registry';\nexport function used() { const one: typeof register | 1 = 1; return one; }\nexport function rare() { return 0; }\n";
    let read = "import { register } from './registry';\nexport function used() { return 1; }\nexport function rare() { register('x'); return 0; }\n";
    assert_eq!(
        ts_outline(unused).skeleton,
        ts_outline(typed).skeleton,
        "a type read loads nothing"
    );
    assert_ne!(ts_outline(unused).skeleton, ts_outline(read).skeleton);
}

#[test]
fn a_shadowing_local_does_not_count_as_a_read_of_an_import() {
    let shadowed = "import { register } from './registry';\nexport function f() { const register = 1; return register; }\n";
    let read = "import { register } from './registry';\nexport function f() { const local = 1; return register(local); }\n";
    assert_ne!(ts_outline(shadowed).skeleton, ts_outline(read).skeleton);
}

#[test]
fn a_directive_or_a_pragma_changes_the_skeleton() {
    let base = "export function f(x) { return x; }\n";
    let strict = "'use strict';\nexport function f(x) { return x; }\n";
    let pragma = "/** @jsxImportSource preact */\nexport function f(x) { return x; }\n";
    let comment = "/** a note */\nexport function f(x) { return x; }\n";
    assert_ne!(ts_outline(base).skeleton, ts_outline(strict).skeleton);
    assert_ne!(ts_outline(base).skeleton, ts_outline(pragma).skeleton);
    assert_eq!(ts_outline(base).skeleton, ts_outline(comment).skeleton);
}

#[test]
fn code_that_loads_a_module_by_a_value_marks_its_function() {
    let source = "export function load() { return import('./a'); }\nexport function make() { return new Function('return 1'); }\nexport function check(x) { return Function.prototype.toString.call(x); }\n";
    let outline = ts_outline(source);
    let loads: Vec<bool> = outline.bodies.iter().map(|body| body.loads).collect();
    assert_eq!(
        loads,
        vec![true, true, false],
        "a member of `Function` loads nothing"
    );
    assert!(!outline.skeleton_loads);
}

#[test]
fn a_dynamic_import_that_code_takes_apart_reads_only_its_names() {
    let source = "export async function run() { const { a, b: other } = await import('./a'); return a(other); }\nexport async function all() { const { a, ...rest } = await import('./a'); return rest; }\n";
    let outline = ts_outline(source);
    assert!(!outline.bodies[0].loads);
    assert_eq!(
        outline.bodies[0].reads,
        vec!["a".to_owned(), "b".to_owned()]
    );
    assert!(outline.bodies[1].loads, "a rest element reads each export");
}

#[test]
fn only_a_value_star_export_counts_as_a_star_export() {
    let source = "export * from './a';\nexport * from './b';\nexport * as ns from './c';\nexport type * from './d';\nexport { e } from './e';\n";
    assert_eq!(ts_outline(source).star_exports, 2);
    assert_eq!(ts_outline("export const a = 1;\n").star_exports, 0);
}
