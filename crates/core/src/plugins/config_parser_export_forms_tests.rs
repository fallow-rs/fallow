use std::path::Path;

use super::super::{ParsedConfigAst, find_config_objects, get_nested_string_from_object};

/// The `entry` of each exported config, in source order.
fn entries(source: &str) -> Vec<Option<String>> {
    ParsedConfigAst::with(source, Path::new("webpack.config.ts"), |ast| {
        ast.read(|program| {
            Some(
                find_config_objects(program)
                    .into_iter()
                    .map(|object| get_nested_string_from_object(object, &["entry"]))
                    .collect(),
            )
        })
    })
    .unwrap_or_default()
}

fn assert_entries(cases: &[(&str, &[&str])]) {
    for (source, expected) in cases {
        let expected: Vec<_> = expected
            .iter()
            .map(|entry| Some((*entry).to_string()))
            .collect();
        assert_eq!(entries(source), expected, "{source}");
    }
}

#[test]
fn equivalent_export_syntax_gives_the_config() {
    assert_entries(&[
        (
            "const c = { entry: './a' }; export { c as default };",
            &["./a"],
        ),
        (
            "const c = { entry: './a' }; const d = 1; export { d, c as default };",
            &["./a"],
        ),
        (
            "function c() { return { entry: './a' }; } export { c as default };",
            &["./a"],
        ),
        ("export = { entry: './a' };", &["./a"]),
        ("exports = module.exports = { entry: './a' };", &["./a"]),
        ("module.exports = exports = { entry: './a' };", &["./a"]),
        // Controls: these forms do not export `c`.
        (
            "const c = { entry: './a' }; const d = { entry: './b' }; export { c, d as default };",
            &["./b"],
        ),
        ("const c = { entry: './a' }; export { c };", &[]),
        ("const c = { entry: './a' }; exports = c;", &[]),
    ]);
}

#[test]
fn an_exported_call_gives_the_value_that_the_function_returns() {
    assert_entries(&[
        (
            "function make() { return { entry: './a' }; } module.exports = make();",
            &["./a"],
        ),
        (
            "const make = () => ({ entry: './a' }); const c = make(); export default c;",
            &["./a"],
        ),
        (
            "const make = async () => { const c = { entry: './a' }; c.mode = 'x'; return c; };
             export default await make();",
            &["./a"],
        ),
        (
            "module.exports = (() => { return { entry: './a' }; })();",
            &["./a"],
        ),
        (
            "function make() { return { entry: './a' }; } export default defineConfig(make());",
            &["./a"],
        ),
        (
            "const make = () => [{ entry: './a' }, { entry: './b' }]; module.exports = make();",
            &["./a", "./b"],
        ),
        // Controls: a function that the export does not call, and a cycle.
        (
            "function make() { return { entry: './a' }; } module.exports = { entry: './b' };",
            &["./b"],
        ),
        ("const a = b; const b = a; module.exports = a;", &[]),
        ("const a = () => a(); module.exports = a();", &[]),
    ]);
}

#[test]
fn an_exported_call_reads_its_arguments_where_the_function_uses_them() {
    assert_entries(&[
        (
            "const make = (o) => ({ entry: './a', mode: o.mode }); module.exports = make({ mode: 'x' });",
            &["./a"],
        ),
        (
            "const make = (o) => ({ mode: 'x', entry: o.entry }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "const make = ({ entry, mode = 'x' }) => ({ mode, entry }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "const make = (o) => ({ entry: './b', ...o }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "function make(entry) { return { entry }; } module.exports = make('./a');",
            &["./a"],
        ),
        // The returned value does not show the use of the argument, so the
        // argument stays the config.
        (
            "const make = (o) => merge(base, o); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "const make = (...all) => ({ ...all[0] }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
    ]);
}

#[test]
fn object_assign_gives_the_merged_config() {
    assert_entries(&[
        (
            "module.exports = Object.assign({}, { entry: './a' }, { mode: 'x' });",
            &["./a"],
        ),
        (
            "const base = { entry: './a' }; module.exports = Object.assign({}, base, { mode: 'x' });",
            &["./a"],
        ),
        (
            "const base = { entry: './a' }; module.exports = Object.assign(base, { mode: 'x' });",
            &["./a"],
        ),
        (
            "const base = { mode: 'x' }; const c = Object.assign({}, base, { entry: './a' }); export default c;",
            &["./a"],
        ),
        (
            "module.exports = () => Object.assign({}, require('./base'), { entry: './a' });",
            &["./a"],
        ),
        // A later source replaces the value of an earlier one.
        (
            "module.exports = Object.assign({}, { entry: './a' }, { entry: './b' });",
            &["./b"],
        ),
        (
            "const last = { entry: './b' }; module.exports = Object.assign({}, { entry: './a' }, last);",
            &["./b"],
        ),
    ]);
}

#[test]
fn an_exported_name_gives_each_config_of_its_array() {
    assert_entries(&[
        ("const c = [{ entry: './a' }]; export default c;", &["./a"]),
        (
            "const a = { entry: './a' }; const c = [a, { entry: './b' }]; module.exports = c;",
            &["./a", "./b"],
        ),
        (
            "const c = [{ entry: './a' }]; const d = c; export { d as default };",
            &["./a"],
        ),
        (
            "const c = []; const b = { entry: './b' }; c.push({ entry: './a' }, b); module.exports = c;",
            &["./a", "./b"],
        ),
        (
            "function make(prod) { const entry = './a'; return { mode: prod, entry }; }
             const c = [make(true), make(false)]; module.exports = c;",
            &["./a", "./a"],
        ),
        (
            "const make = () => ({ entry: './b' });
             const c = [{ entry: './a' }]; c.push(make()); module.exports = c;",
            &["./a", "./b"],
        ),
        (
            "const c = [{ entry: './a' }, prod && { entry: './b' }].filter(Boolean); module.exports = c;",
            &["./a"],
        ),
        // Control: the export does not name the array.
        (
            "const c = [{ entry: './a' }]; module.exports = [{ entry: './b' }];",
            &["./b"],
        ),
    ]);
}

#[test]
fn copies_of_an_argument_stay_within_the_budget() {
    let list = vec!["'x'"; 400].join(", ");
    let keys = (0..400)
        .map(|key| format!("k{key}: o"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!("const make = (o) => ({{ {keys} }}); module.exports = make([{list}]);");
    let copies = ParsedConfigAst::with(&source, Path::new("webpack.config.js"), |ast| {
        ast.read(|program| {
            let config = find_config_objects(program).into_iter().next()?;
            Some(
                config
                    .properties
                    .iter()
                    .filter(|property| {
                        matches!(property, oxc_ast::ast::ObjectPropertyKind::ObjectProperty(p)
                            if matches!(p.value, oxc_ast::ast::Expression::ArrayExpression(_)))
                    })
                    .count(),
            )
        })
    });
    assert!(
        copies.is_some_and(|copies| (1..=6).contains(&copies)),
        "{copies:?}"
    );
}
