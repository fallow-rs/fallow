use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ArgAt, ArgFact, ModuleInfo, ObjectReads};

fn parse(path: &str, source: &str) -> ModuleInfo {
    crate::parse_from_content(FileId(0), Path::new(path), source)
}

/// The reads of the first parameter of the function `f`: `-key` for each
/// declared property that `f` does not read, or each property that it reads.
fn reads_at(path: &str, source: &str) -> Option<Vec<String>> {
    let info = parse(path, source);
    let contract = info
        .function_contracts
        .as_deref()?
        .declarations
        .iter()
        .find(|contract| &*contract.binding_name == "f")
        .unwrap_or_else(|| panic!("no contract in {source}"));
    contract.params[0]
        .object_reads
        .as_ref()
        .map(|reads| match reads {
            ObjectReads::UnreadDeclared(keys) => keys
                .iter()
                .map(|key| {
                    let at = key.span_start as usize;
                    assert!(
                        source[at..]
                            .trim_start_matches(['\'', '"'])
                            .starts_with(&*key.name)
                    );
                    format!("-{}", key.name)
                })
                .collect(),
            ObjectReads::Untyped(names) => names.iter().map(ToString::to_string).collect(),
        })
}

fn reads(source: &str) -> Option<Vec<String>> {
    reads_at("module.ts", source)
}

#[test]
fn a_type_that_only_the_parameter_names_gives_its_unread_properties() {
    let local = "interface Input { name: string; source: string }\n";
    for source in [
        format!("{local}export function f(input: Input) {{ return input.name; }}"),
        format!("{local}export const f = (input?: Input | undefined) => input?.name;"),
        format!("{local}export function f({{ name }}: Readonly<Input>) {{ return name; }}"),
        "type Input = { name: string; 'source': string };
         export default function f(input: Input | null) { return input!['name']; }"
            .to_owned(),
        "export function f(input: { name: string; source(): void }) { return input.name; }"
            .to_owned(),
    ] {
        assert_eq!(reads(&source), Some(vec!["-source".into()]), "{source}");
    }
}

#[test]
fn a_type_that_other_code_can_name_gives_no_reads() {
    let body = "{ return input.name; }";
    for source in [
        format!("import type {{ Input }} from './types'; function f(input: Input) {body}"),
        format!(
            "export interface Input {{ name: string; source: string }} function f(input: Input) {body}"
        ),
        format!(
            "interface Input {{ name: string; source: string }} export type {{ Input }}; function f(input: Input) {body}"
        ),
        format!(
            "interface Input {{ name: string; source: string }} function f(input: Input) {body} function g(input: Input) {{}}"
        ),
        format!(
            "interface Input {{ name: string }} interface Input {{ source: string }} function f(input: Input) {body}"
        ),
        format!(
            "interface Input extends Base {{ name: string; source: string }} function f(input: Input) {body}"
        ),
        format!(
            "interface Input {{ name: string; source: string; [key: string]: string }} function f(input: Input) {body}"
        ),
        format!(
            "interface Input<T> {{ name: T; source: T }} function f(input: Input<string>) {body}"
        ),
        format!(
            "type Input = {{ name: string }} & {{ source: string }}; function f(input: Input) {body}"
        ),
        format!(
            "function f(input: {{ name: string }} | {{ name: string; source: string }}) {body}"
        ),
        format!("function f(input: Partial<{{ name: string; source: string }}>) {body}"),
        format!("function f<T>(input: {{ name?: T; source: T }}) {body}"),
        format!(
            "function f(input: {{ name: string; source: string }}): input is {{ name: 'a'; source: 'b' }} {body}"
        ),
        format!("const f: Handler = (input) => {body};"),
        format!("const f = ((input) => {body}) satisfies Handler;"),
        format!("const f = (function (input) {body}) as Handler;"),
        format!("/** @param {{Shared}} input */\nexport function f(input) {body}"),
        format!("/** @type {{Handler}} */\nexport const f = (input) => {body};"),
        format!("function f(/** @type {{Shared}} */ input) {body}"),
    ] {
        assert_eq!(reads_at("module.ts", &source), None, "{source}");
    }
}

#[test]
fn an_untyped_parameter_gives_the_properties_that_the_function_reads() {
    for (source, expected) in [
        ("function f(o) { return o.a + o?.b + o['c']; }", "a b c"),
        (
            "function f(o = {}) { const { a, b: { c } = {} } = o; return a + c; }",
            "a b",
        ),
        ("function f({ a, b: { c }, toString }) {}", "a b toString"),
        (
            "function f(o) { const { a, b: local = 1 } = o; return a + local; }",
            "a b",
        ),
        (
            "function f(o) { const { a } = o ?? {}; return (o || {}).b; }",
            "a b",
        ),
        (
            "function f(o) { if (!o || o === null) return; if (o) {} return o && o.a; }",
            "a",
        ),
        (
            "/** Reads a name. */\nfunction f(o) { return () => o.a; }",
            "a",
        ),
        ("function f(o) { o.items.push(1); }", "items"),
        (
            "function f(o) { if (o == null || void 0 != o || o !== other) return o.a; }",
            "a",
        ),
    ] {
        let expected: Vec<String> = expected.split(' ').map(str::to_owned).collect();
        assert_eq!(reads_at("module.js", source), Some(expected), "{source}");
    }
}

#[test]
fn a_use_that_can_read_another_property_gives_no_reads() {
    for source in [
        "function f(o) { return o.a + g(o); }",
        "function f(o) { return o.a ? o : null; }",
        "function f(o) { return o.a + o[key]; }",
        "function f(o) { return { ...o, a: o.a }; }",
        "function f(o) { const { a, ...rest } = o; return rest; }",
        "function f({ a, ...rest }) { return rest; }",
        "function f({ a, [key]: b }) { return b; }",
        "function f(o) { const { a, [key]: b } = o; }",
        "function f(o) { const alias = o; return o.a; }",
        "function f(o) { let a; ({ a } = o); return o.b; }",
        "function f(o) { return o.a(); }",
        "function f(o) { o.a = 1; return o.b; }",
        "function f(o) { delete o.a; return o.b; }",
        "function f(o) { return o.a || o; }",
        "function f(o) { return (o ?? other).a; }",
        "function f(o) { return o.a && 'source' in o; }",
        "function f(o) { for (const key in o) g(o.a); }",
        "function f(o) { for (const item of o) g(o.a); }",
        "function f(o) { return `${o}` + o.a; }",
        "function f(o) { o = other; return o.a; }",
        // The operator calls a `toString` or `valueOf` method of the object.
        "function f(o) { return o == 'ok' || o.a; }",
        "function f(o) { return other != o || o.a; }",
        "function f(o = { a: 1, b: 2 }) { return o.a; }",
        "function f(o) {}",
        "function f({}) {}",
        "function f(...o) { return o.length; }",
    ] {
        assert_eq!(reads_at("module.js", source), None, "{source}");
    }
    for source in [
        "function f(o: { a: 1; b: 2 }): keyof typeof o { return o.a ? 'a' : 'b'; }",
        "function f(o: { a: 1; b: 2 }) { return (o satisfies Shared).a; }",
        "function f(o: { a: 1; b: 2 }) { const { a }: Shared = o; return a; }",
        "function f(o: { a: 1; b: 2 }) { const { a } = o as Shared; return a; }",
        "function f(o: { a: 1; b: 2 }) { return o['a' as 'a' | 'b']; }",
        "function f(o = {} as Shared) { return o.a; }",
        "function f(o = {} satisfies Shared) { return o.a; }",
        "function f({ a } = {} as Shared) { return a; }",
        "function f(o) { const { a } = o ?? ({} as Shared); return a; }",
    ] {
        assert_eq!(reads(source), None, "{source}");
    }
}

#[test]
fn an_argument_key_has_a_position_unless_a_type_applies_to_the_object() {
    let source = "function f(o) { return o.a; }
        f({ a: 1, 'b': 2, a: 3 });
        f({ a: 1 } as const);
        f({ a: 1 } as Shared);
        f({ a: 1 } satisfies Shared);";
    let info = parse("module.ts", source);
    let facts = info.function_contracts.as_deref().expect("facts");
    let texts: Vec<Vec<Option<&str>>> = facts.calls[0]
        .sites
        .iter()
        .map(|site| {
            let ArgAt::Fact(ArgFact::Object(keys)) = site.arg_at(0) else {
                panic!("no object at {}", site.span_start);
            };
            keys.iter()
                .map(|key| {
                    key.span_start
                        .map(|at| &source[at as usize..at as usize + 4])
                })
                .collect()
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            vec![Some("a: 3"), Some("'b':")],
            vec![Some("a: 1")],
            vec![None],
            vec![None],
        ]
    );
}
