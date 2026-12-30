use std::path::Path;

use oxc_ast::ast::ArrayExpression;
use oxc_ast_visit::{Visit, walk};

use super::super::{
    ParsedConfigAst, find_config_merge_arguments, find_config_objects,
    get_nested_string_from_object,
};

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

/// The source of the first config that the readers find.
fn first_config(source: &str) -> &str {
    let span = ParsedConfigAst::with(source, Path::new("webpack.config.ts"), |ast| {
        ast.read(|program| Some(find_config_objects(program).first()?.span))
    });
    span.expect("a config").source_text(source)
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
        (
            "const o = { entry: './a' }; const make = (p) => ({ entry: p.entry }); module.exports = make(o);",
            &["./a"],
        ),
        (
            "const b = { entry: './a' }; const make = ({ entry = './b' }) => ({ entry }); module.exports = make({ ...b });",
            &["./a"],
        ),
        (
            "const make = ({ entry = './a' }) => ({ entry }); module.exports = make({ mode: 'x', ...{} });",
            &["./a"],
        ),
        (
            "const make = () => ({ entry: './a' }); module.exports = make({ entry: './b' });",
            &["./a"],
        ),
        (
            "const make = (o) => ({ entry: o['entry'], mode: (o)?.mode }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "const make = (o) => ({ entry: o.entry || './b' }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        // The call hides the value, so the argument stays the config.
        (
            "const make = (o) => ({ entry: [o.entry].flat() }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        // A default that reads another parameter is not known.
        (
            "const make = ({ entry, main = entry }) => ({ entry: main }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        (
            "const make = ({ entry }, main = entry) => ({ entry: main }); module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        // The argument can be `undefined`, and then the default counts.
        (
            "const make = ({ entry, main = entry }) => ({ entry: main });
             module.exports = make({ entry: './a', main: process.env.ENTRY });",
            &["./a"],
        ),
        (
            "const make = ({ entry, other }, last) => ({ entry: last ?? other ?? entry });
             module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        // The value of `||` is not known.
        (
            "const make = ({ entry }, main = process.env.ENTRY) => ({ entry: main || entry });
             module.exports = make({ entry: './a' });",
            &["./a"],
        ),
        // The default of an omitted parameter.
        (
            "const make = (o, entry = './a') => ({ ...o, entry }); module.exports = make({ entry: './b' });",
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
fn a_change_of_a_name_keeps_the_values_that_no_longer_hold() {
    assert_entries(&[
        // The later write counts, not the value that the function returned.
        (
            "const make = () => ({ entry: './a' }); const c = make(); c.entry = './b'; module.exports = c;",
            &["./b"],
        ),
        // A later statement changes a value that the function reads.
        (
            "const o = { entry: './a' }; const make = () => ({ ...o }); const c = make();
             o.entry = './b'; module.exports = c;",
            &[],
        ),
        // A write to the exports, or to another name of the exported object.
        (
            "const make = () => ({ entry: './a' }); module.exports = make(); module.exports.entry = './b';",
            &[],
        ),
        (
            "exports = module.exports = { entry: './a' }; exports.entry = './b';",
            &[],
        ),
        (
            "let c; module.exports = c = { entry: './a' }; c.entry = './b';",
            &[],
        ),
        (
            "let c = { entry: './a' }; export { c as default }; c = other();",
            &[],
        ),
        // Control: a write of another key.
        (
            "const make = () => ({ entry: './a' }); module.exports = make(); module.exports.make = make;",
            &["./a"],
        ),
        // The name does not hold the declared function.
        (
            "function make() { return { entry: './a' }; } make = other; module.exports = make();",
            &[],
        ),
        // The name does not hold the declared list.
        (
            "let c = [{ entry: './a' }]; c = other(); module.exports = c;",
            &[],
        ),
        (
            "const c = [{ entry: './a' }]; c.pop(); module.exports = c;",
            &[],
        ),
        (
            "const c = [{ entry: './a' }]; module.exports = () => { const c = other(); return c; };",
            &[],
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
        (
            "const base = { entry: './a' }; const c = Object.assign(base, { entry: './b' }); module.exports = c;",
            &["./b"],
        ),
        (
            "const base = { entry: './a' }; const make = () => Object.assign({}, base, { entry: './b' });
             module.exports = make();",
            &["./b"],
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
fn a_change_inside_the_exported_value_keeps_the_call() {
    let make = "const o = { entry: './a' }; const make = (p) => ({ entry: p.entry });";
    let list = "[Object.assign(o, { entry: './b' }), make(o)]";
    for export in [
        format!("module.exports = {list};"),
        format!("const c = {list}; module.exports = c;"),
        format!("const c = []; c.push(...{list}); module.exports = c;"),
        "const c = Object.assign(o, { entry: './b' }); module.exports = [c, make(o)];".to_string(),
        "const c = Object.assign(o, { entry: './b' }); module.exports = [c, { ...o }];".to_string(),
        "const p = o; module.exports = [Object.assign(p, { entry: './b' }), make(o)];".to_string(),
        "function change(c) { c.entry = './b'; return c; } module.exports = [change(o), make(o)];"
            .to_string(),
    ] {
        let found = entries(&format!("{make} {export}"));
        assert!(
            !found.contains(&Some("./a".to_string())),
            "{export}: {found:?}"
        );
    }
}

/// The key that wins has no value that a reader can read, so the call stays
/// and the reader finds no entry in its first argument.
#[test]
fn an_unknown_key_keeps_the_object_assign_call() {
    for source in [
        "module.exports = Object.assign({}, { entry: './a' }, { get entry() { return './b'; } });",
        "module.exports = Object.assign({}, { entry: './a' }, { [name]: './b' });",
        "module.exports = Object.assign({}, { entry: './a' }, ...others);",
    ] {
        assert_eq!(entries(source), [None], "{source}");
    }
    assert_entries(&[(
        "module.exports = Object.assign({}, { entry: './a' }, { ['entry']: './b' });",
        &["./b"],
    )]);
}

/// One part of a list can change an object that another part reads.
#[test]
fn a_shared_object_keeps_the_calls_of_a_list() {
    let base = "const base = { entry: './a' }; const read = (r) => ({ entry: r.entry });";
    let read_base = |code: &str| entries(&format!("{base} {code}")).contains(&Some("./a".into()));
    // Control: only its own statement changes the object.
    assert!(read_base(
        "base.mode = 'x'; module.exports = Object.assign(base, { devtool: 'y' });"
    ));
    for change in [
        "function client(o) { const c = o.config; c.entry = './b'; return {}; }
         module.exports = [client({ config: base }), read(base)];",
        "const { assign } = Object; module.exports = [assign(base, { entry: './b' }), read(base)];",
        "const ops = { set(o) { o.entry = './b'; } }; module.exports = [ops.set(base), read(base)];",
        "const tools = { mergeConfig(o) { o.entry = './b'; return {}; } };
         const client = (o) => tools.mergeConfig(o); module.exports = [client(base), read(base)];",
        "class Plugin { constructor(o) { o.entry = './b'; } }
         module.exports = [{ plugins: [new Plugin(base)] }, read(base)];",
        "const ops = { set(o) { o.entry = './b'; } }; const other = (q = base) => ({ entry: q.entry });
         module.exports = [ops.set(base), other()];",
        "const ops = { set(o) { o.entry = './b'; return []; } };
         const c = []; c.push(...ops.set(base), read(base)); module.exports = c;",
        "const copy = (base);
         const c = Object.assign(copy, { entry: './b' }); module.exports = [c, read(base)];",
        "const ops = { set(o) { o.entry = './b'; } };
         module.exports = [...[base].map(ops.set), read(base)];",
        "const { defineConfig } = require('./define'); const ops = { set(o) { o.entry = './b'; } };
         module.exports = defineConfig([ops.set(base), read(base)]);",
        "const defaults = { base }; const client = Object.assign(base, { entry: './b' });
         module.exports = [client, read(defaults.base)];",
    ] {
        assert!(!read_base(change), "{change}");
    }
}

/// A call can change the key that selects a value, so only the key of a literal
/// argument that the function does not pass on selects one.
#[test]
fn an_unknown_value_can_replace_each_key_before_its_spread() {
    for (parameters, body) in [
        ("p = {}", "return { ...base, ...p };"),
        ("p = {}", "return Object.assign({}, base, p);"),
        ("p = {}", "const q = p || {}; return { ...base, ...q };"),
        ("p = {}", "const q = { p }; return { ...base, ...q.p };"),
        ("n, p = more(n)", "return { ...base, ...p };"),
    ] {
        let source = format!(
            "const base = {{ entry: './a' }}; function more() {{ return {{ entry: './b' }}; }}
             function make({parameters}) {{ {body} }} module.exports = make(more());"
        );
        assert!(entries(&source).is_empty(), "{source}");
    }
}

#[test]
fn a_function_that_can_change_its_argument_keeps_the_call() {
    let calls = |body: &str, argument: &str| {
        entries(&format!(
            "const ops = {{ release(o) {{ o.dev = false; delete o.entry; }} }};
             function make(config, p) {{ {body} }}
             module.exports = make({{ entry: './b' }}, {argument});"
        ))
    };
    for body in [
        "const q = p; return { entry: q.dev ? './a' : './b', mode: ops.release(p) };",
        "const q = p; return { entry: p.dev ? './a' : './b', mode: ops.release(q) };",
        "const { q } = { q: p }; return { entry: p.dev ? './a' : './b', mode: ops.release(q) };",
        "return { entry: './b', mode: ops.release(p), ...(p ?? {}) };",
        "return { entry: './b', mode: ops.release(p), ...(p.dev ? p : {}) };",
        "const q = p?.in; return { entry: q.dev ? './a' : './b', mode: ops.release(q) };",
        "const q = p['in']; return { entry: q.dev ? './a' : './b', mode: ops.release(q) };",
        "const q = p.out.in; return { entry: q.dev ? './a' : './b', mode: ops.release(q) };",
        "return { entry: p.in.dev ? './a' : './b', mode: ops.release({ ...p }) };",
        "return { entry: ops.resolve(p.entry), mode: ops.release(p) };",
        "for (const q of [p.in]) ops.release(q); return { entry: p.in.dev ? './a' : './b' };",
        "let q; ({ in: q } = p); ops.release(q); return { entry: p.in.dev ? './a' : './b' };",
        "return { entry: p.dev ? './a' : './b', mode: p.release() };",
        "const q = {}; q.w = p.in; ops.release(q.w); return { entry: p.in.dev ? './a' : './b' };",
        "const q = { ...p }; q.in.dev = false; return { entry: p.in.dev ? './a' : './b' };",
        "const q = p.in; const w = [q]; w[0].dev = false;
         return { entry: q.dev ? './a' : './b' };",
        "const q = p.in ?? {}; const w = { q }; w.q.dev = false;
         return { entry: q.dev ? './a' : './b' };",
        "const q = Object.assign(p ?? {}, { dev: false });
         return { q, entry: p.dev ? './a' : './b' };",
        "const { w = p.in } = p; const q = w.x; ops.release(q);
         return { entry: p.in.dev ? './a' : './b' };",
        "const q = 1; { const q = p.in; ops.release(q); } return { entry: p.in.dev ? './a' : './b' };",
    ] {
        let found = calls(
            body,
            "{ dev: true, entry: './a', in: { dev: true }, out: { in: { dev: true } },
               release: function () { this.dev = false; } }",
        );
        assert!(!found.contains(&Some("./a".to_string())), "{body}");
    }
    // The local has a literal, also when the call has no config argument.
    let fallback = "const q = p || { entry: './a' };
        return { entry: './b', mode: ops.release(q), ...q };";
    assert!(!calls(fallback, "false").contains(&Some("./a".to_string())));
    // A string, or an object with no other use, cannot change the result.
    for body in [
        "return { entry: p.entry, plugins: [new Html(p.name), new Env({ NAME: p.name })] };",
        "const env = { NAME: p.name }; return { entry: p.entry, plugins: [new Env(env)] };",
        "const mode = process.env.MODE; return { entry: p.entry, mode, plugins: [new Env(mode)] };",
    ] {
        let found = calls(body, "{ name: 'x', entry: './a' }");
        assert_eq!(found, [Some("./a".to_string())], "{body}");
    }
}

#[test]
fn an_unknown_string_selects_no_object() {
    let make = |default: &str| {
        entries(&format!(
            "const base = {{ entry: './a' }};
             const make = (p = {default}) => ({{ ...base, name: p, ...p }});
             module.exports = make(process.env.NAME);"
        ))
    };
    assert_eq!(make("'x'"), [Some("./a".to_string())]);
    assert!(make("{ entry: './b' }").is_empty());
}

#[test]
fn a_config_inside_a_nested_call_keeps_the_call() {
    for make in [
        "(list = []) => { const all = list; return all; }",
        "(list) => { const all = list; return all; }",
        "(list) => list.map((item) => ({ ...item }))",
        "(list) => [...list]",
    ] {
        let found = entries(&format!(
            "const wrap = (o) => o; const make = {make};
             module.exports = make(wrap([{{ entry: './a' }}]));"
        ));
        assert_eq!(found, [Some("./a".to_string())], "{make}");
    }
    for exported in [
        "make(wrap(wrap(wrap(base))))",
        "make(wrap(wrap(Object.assign({}, base))))",
        "make(wrap(isDev ? base : null))",
        "wrap(wrap(wrap(wrap(Object.assign({}, base)))), 'production')",
        "wrap(wrap(wrap(Object.assign({}, base))))",
    ] {
        let named = format!(
            "const wrap = require('./wrap'); const base = {{ entry: './a' }};
             function make(o) {{ return wrap(o, 'production'); }}
             module.exports = {exported};"
        );
        assert_eq!(entries(&named), [Some("./a".to_string())], "{exported}");
    }
}

#[test]
fn a_config_behind_a_name_keeps_the_call() {
    for (base, exported) in [
        ("wrap(own)", "make(base)"),
        ("own", "make(base)"),
        ("mergeConfig(own, { mode: 'x' })", "make(base)"),
        ("mergeConfig(own, { mode: 'x' })", "Object.assign({}, base)"),
        ("{ ...own }", "wrap(wrap(wrap(Object.assign({}, base))))"),
        ("{ ...own }", "debug(base)"),
        (
            "{ ...own }",
            "Object.assign(base, isDev && { devtool: 'x' })",
        ),
        ("0", "debug(isDev ? { ...own, devtool: 'x' } : own)"),
        (
            "{ target: 'web' }",
            "make(Object.assign({ entry: './a' }, base))",
        ),
        (
            "Object.assign({ entry: './a' }, mergeConfig({}, own))",
            "make(base)",
        ),
        ("0; own.devtool = 'x'", "make(own)"),
        (
            "0",
            "fallback(Object.assign({ entry: './a' }, isDev && { devtool: 'x' }))",
        ),
        ("0", "choose(own)"),
        ("0", "debug(own, (own) => own.name)"),
        ("0; var old = { entry: './a' }", "make(old)"),
    ] {
        let source = format!(
            "const own = {{ entry: './a' }}; const base = {base};
             function make(o) {{ return Object.assign({{}}, o, {{ mode: 'production' }}); }}
             function debug(o) {{ return {{ ...o, ...(isDev && {{ devtool: 'x' }}) }}; }}
             function fallback(o) {{ return {{ ...(o || {{}}), mode: 'x' }}; }}
             function choose(o) {{ return {{ ...(isDev ? {{ ...o, devtool: 'x' }} : o) }}; }}
             module.exports = {exported};"
        );
        assert!(
            entries(&source).contains(&Some("./a".to_string())),
            "{source}"
        );
    }
}

#[test]
fn a_list_keeps_a_config_that_only_the_call_shows() {
    let source = "const client = Object.freeze({ entry: './a' });
        const builds = (o) => [{ ...o, name: 'client' }, { name: 'server', entry: './b' }];
        module.exports = builds(client);";
    assert!(entries(source).contains(&Some("./a".to_string())));
}

#[test]
fn a_changed_nested_option_keeps_the_other_keys() {
    for build in [
        "{ ...o.build, sourcemap: true }",
        "isDev ? { ...o.build, sourcemap: true } : o.build",
        "{ ...o.build, sourcemap: true } satisfies BuildOptions",
        "{ ...o.build, input: isDev ? ['./b', o.build.input] : o.build.input }",
        "{ ...o.build, input() { return [o.build.input, ...scan()]; } }",
        "{ ...o.build, input: () => [o.build.input, ...scan()] }",
    ] {
        let source = format!(
            "function make(o) {{ return {{ ...o, build: {build} }}; }}
             export default make({{ build: {{ input: './a' }} }});"
        );
        let input = ParsedConfigAst::with(&source, Path::new("vite.config.ts"), |ast| {
            ast.string(&["build", "input"])
        });
        assert_eq!(input.as_deref(), Some("./a"), "{source}");
    }
}

/// Only the original call shows the loader, because a reader of a list skips a
/// condition.
#[test]
fn a_condition_in_a_nested_list_keeps_the_call() {
    let source = "const js = { test: /x/, loader: 'a' };
        const base = { entry: './a', rules: [js] };
        module.exports = Object.assign(base, { rules: [isCi ? { ...js, cache: true } : js] });";
    let calls = ParsedConfigAst::with(source, Path::new("webpack.config.js"), |ast| {
        ast.read(|program| Some(find_config_merge_arguments(program)?.len()))
    });
    assert_eq!(calls, Some(2));
}

/// The config that a function returns can hide a value of its argument, also
/// without a change of the same key.
#[test]
fn a_value_that_the_result_hides_keeps_the_call() {
    for (argument, result) in [
        (
            "{ setupFiles: ['./a'] }",
            "{ late: isCi ? o.setupFiles : [], setupFiles: [] }",
        ),
        (
            "{ setupFiles: ['./a'] }",
            "{ late: isCi ? o.setupFiles : [] }",
        ),
        (
            "{ setupFiles: ['./a'] }",
            "{ late: [].concat(o.setupFiles) }",
        ),
        (
            "{ entry: { a: './a' } }",
            "{ entry: { b: isCi ? o.entry.a : x } }",
        ),
        (
            "{ testMatch: /a/ }",
            "{ ...o, testMatch: isCi ? [/b/, o.testMatch] : o.testMatch }",
        ),
        (
            "{ testMatch: '*.a' }",
            "{ ...o, projects: [{ name: 'b', ...(isCi && { c: 2 }) }] }",
        ),
        (
            "{ testMatch: '*.a' }",
            "{ ...o, testDir: isCi ? './b' : '.' }",
        ),
    ] {
        let source = format!("const make = (o) => ({result}); module.exports = make({argument});");
        assert_eq!(first_config(&source), argument, "{source}");
    }
}

#[test]
fn a_key_that_a_call_can_change_selects_no_value() {
    let selects_first = |setup: &str, mode: &str, argument: &str| {
        entries(&format!(
            "const ops = {{ release(o) {{ o.dev = false; }} }}; {setup}
             const make = (p) => ({{ mode: {mode}, entry: p!.dev ? './a' : './b' }});
             module.exports = make({argument});"
        )) == [Some("./a".to_string())]
    };
    // The function passes its own object on, or a second name for the argument.
    for (locals, passed) in [("const q = { dev: true };", "q"), ("const q = p;", "q")] {
        let source = format!(
            "const ops = {{ release(o) {{ o.dev = false; }} }};
             function make(p) {{ {locals}
               return {{ mode: ops.release({passed}), entry: q.dev ? './a' : './b' }}; }}
             module.exports = [make({{ dev: true }})];"
        );
        assert!(
            !entries(&source).contains(&Some("./a".to_string())),
            "{source}"
        );
    }
    // A local hides the name in the argument, and names can form a cycle.
    for source in [
        "const own = { dir: './a' };
         function make(p) { const own = { dir: './b' }; return { entry: p.dir, own }; }
         module.exports = [make({ dir: own.dir })];",
        "function make(p) { var a = { x: b.x }; var b = { x: a.x };
           return { mode: a.x.trim(), entry: p.dir }; }
         module.exports = [make({ dir: './b' })];",
    ] {
        assert!(!entries(source).contains(&Some("./a".to_string())));
    }
    // A spread copies the keys after the call.
    let spread = "const ops = { release(o) { o.entry = './b'; } };
        const make = (p) => ({ mode: ops.release(p), ...p });
        module.exports = [make({ entry: './a' })];";
    assert!(!entries(spread).contains(&Some("./a".to_string())));
    let flags = "const flags = { dev: true };";
    assert!(selects_first("", "'x'", "{ dev: true }"));
    assert!(!selects_first("", "ops.release(p)", "{ dev: true }"));
    let added = "const extra = {}; ops.release(extra);";
    assert!(!selects_first(added, "'x'", "{ dev: true, ...extra }"));
    // A cycle of names ends.
    assert!(!selects_first(
        "var a = (b); var b = (a);",
        "ops.release(p.dev)",
        "{ dev: a }"
    ));
    for change in [
        "ops.release(flags);",
        "const all = { flags }; const { flags: web } = all; ops.release(web);",
        "for (const web of [flags]) ops.release(web);",
    ] {
        assert!(
            !selects_first(&format!("{flags} {change}"), "'x'", "flags"),
            "{change}"
        );
    }
}

/// Only the path helpers of Node always give a value, so only they replace a
/// default.
#[test]
fn an_argument_from_another_resolver_keeps_the_call() {
    let config = |setup: &str| {
        let source = format!(
            "{setup} const make = ({{ file }}, main = file) => ({{ entry: main }});
             module.exports = make({{ file: './a' }}, tool.resolve('./b'));"
        );
        first_config(&source).to_string()
    };
    for setup in [
        "const tool = { resolve: (key) => process.env[key] };",
        "let tool = require('path'); if (dev) tool = other;",
    ] {
        assert_eq!(config(setup), "{ file: './a' }", "{setup}");
    }
    assert_eq!(config("const tool = require('path');"), "{ entry: main }");
}

/// The readers of a literal config follow no names, so the objects have all
/// their keys, or the call stays.
#[test]
fn the_literal_program_has_no_new_spread() {
    let spreads = |source: &str| {
        ParsedConfigAst::with(source, Path::new("docusaurus.config.js"), |ast| {
            let program = ast.literal().expect("a script config");
            let config = find_config_objects(program).into_iter().next()?;
            let entry = get_nested_string_from_object(config, &["entry"]);
            let spreads = config.properties.iter().filter(|p| p.is_spread()).count();
            Some((entry, spreads))
        })
    };
    let entry = |entry: &str| Some((Some(entry.to_string()), 0));
    let base = "const base = { entry: './a' };";
    for (export, expected) in [
        ("Object.assign(base, { mode: 'x' })", entry("./a")),
        ("Object.assign({}, { entry: './b' }, base)", entry("./a")),
        ("make(base)", entry("./a")),
        ("Object.assign({}, base, require('./b'))", Some((None, 0))),
    ] {
        let source = format!("{base} const make = (o) => ({{ ...o }}); module.exports = {export};");
        assert_eq!(spreads(&source), expected, "{source}");
    }
}

#[test]
fn a_changed_object_global_gives_no_merged_config() {
    let config = "module.exports = Object.assign({}, { entry: './a' });";
    assert_eq!(entries(config), [Some("./a".to_string())]);
    for change in [
        "const Object = { assign: other };",
        "Object.assign = other;",
        "globalThis.Object.assign = other;",
        "globalThis.Object['assign'] = other;",
        "globalThis.Object = { assign: other };",
        "const O = Object; O[key] = other;",
    ] {
        assert_eq!(entries(&format!("{change} {config}")), [None], "{change}");
    }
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
            "const make = (file) => { const entry = file; return { entry }; };
             const a = make('./a'); const b = make('./b'); module.exports = [a, b];",
            &["./a", "./b"],
        ),
        (
            "const make = () => ({ entry: './b' });
             const c = [{ entry: './a' }]; c.push(make()); module.exports = c;",
            &["./a", "./b"],
        ),
        (
            "const make = (o) => ({ entry: './b', mode: o.mode });
             const c = [{ entry: './a' }]; c.push(make({ mode: 'x' })); module.exports = (c);",
            &["./a", "./b"],
        ),
        (
            "const other = [{ entry: './b' }];
             const c = [{ entry: './a' }]; c.push(...other); module.exports = c;",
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

/// Counts the array literals of a program.
#[derive(Default)]
struct ArrayCounter(usize);

impl<'a> Visit<'a> for ArrayCounter {
    fn visit_array_expression(&mut self, array: &ArrayExpression<'a>) {
        self.0 += 1;
        walk::walk_array_expression(self, array);
    }
}

/// The names and strings of a shared object take nothing from the node limit, so
/// a short list of builds has all its entries.
#[test]
fn each_build_of_a_list_gets_the_shared_object() {
    let keys = (0..40)
        .map(|n| format!("moduleWithALongName{n}: false,"))
        .collect::<Vec<_>>()
        .concat();
    let builds = "{ ...common, mode: 'production' },".repeat(10);
    let source = format!(
        "const common = {{ entry: './a', resolve: {{ fallback: {{ {keys} }} }} }};
         module.exports = [{builds}];"
    );
    assert_eq!(entries(&source), vec![Some("./a".to_string()); 10]);
}

#[test]
fn copies_of_a_value_stay_within_the_budget() {
    // Each local holds the previous one two times, so the returned object has
    // 2^18 arrays without a limit.
    let locals = (1..=18)
        .map(|n| format!("const l{n} = [l{0}, l{0}];", n - 1))
        .collect::<Vec<_>>()
        .concat();
    let source = format!(
        "const make = () => {{ const l0 = []; {locals} return {{ entry: './a', x: l18 }}; }};
         module.exports = [make(), make()];"
    );
    let arrays = ParsedConfigAst::with(&source, Path::new("webpack.config.js"), |ast| {
        let mut counter = ArrayCounter::default();
        counter.visit_program(ast.literal().expect("a script config"));
        counter.0
    });
    assert!(arrays <= 2 * source.len(), "{arrays} arrays");
}
