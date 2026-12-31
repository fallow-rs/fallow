//! Option keys of object-pattern and named parameters.

use super::*;

const REQUEST: &str = "export function request(url: string, { retries = 3, signal, mode, cache: store }: { retries?: number; signal?: AbortSignal; mode?: string; cache?: string } = {}) {\n  if (store) return url;\n  return [url, retries, signal, mode];\n}\n";

fn request_project(main: &str) -> Project {
    analyze(&[("src/request.ts", REQUEST), ("src/main.ts", main)])
}

#[test]
fn an_option_key_that_no_call_sets_or_that_each_call_sets_alike_is_reported() {
    let main = "import { request } from './request';\nimport { signal } from './signal';\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', signal });\nrequest('c', { mode: 'cors', cache: 'no-store' });\n";
    let signal = "export const signal = new AbortController().signal;\n";
    let project = analyze(&[
        ("src/request.ts", REQUEST),
        ("src/signal.ts", signal),
        ("src/main.ts", main),
    ]);
    assert_eq!(
        project.findings("request"),
        vec![identical("mode", "cors"), never_passed("retries")]
    );
    let retries = project
        .results
        .constant_parameters
        .iter()
        .map(|finding| &finding.parameter)
        .find(|parameter| parameter.parameter_name == "retries")
        .expect("retries finding");
    assert_eq!(retries.option_key.as_deref(), Some("retries"));
    assert!(retries.has_default);
    assert_eq!(retries.parameter_index, 1);
    assert_eq!(retries.label(), "{ retries }");
    assert_eq!(retries.line, 1);
}

#[test]
fn an_omitted_options_object_with_an_empty_default_sets_no_key() {
    let main = "import { request } from './request';\nrequest('a');\nrequest('b', undefined);\nrequest('c', {});\n";
    let project = request_project(main);
    assert_eq!(
        project.findings("request"),
        vec![
            never_passed("mode"),
            never_passed("retries"),
            never_passed("signal"),
            never_passed("store"),
        ]
    );
    let store = project
        .results
        .constant_parameters
        .iter()
        .map(|finding| &finding.parameter)
        .find(|parameter| parameter.parameter_name == "store")
        .expect("store finding");
    assert_eq!(store.label(), "{ cache: store }");
    assert_eq!(store.condition_reads, 1);
}

#[test]
fn an_options_object_that_the_facts_cannot_read_gives_no_key_finding() {
    for main in [
        "import { request } from './request';\nconst options = { mode: 'cors' };\nrequest('a', { mode: 'cors' });\nrequest('b', options);\n",
        "import { request } from './request';\nconst extra = {};\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', ...extra });\n",
        "import { request } from './request';\nconst key = 'retries';\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', [key]: 1 });\n",
        "import { request } from './request';\nconst proto = { retries: 1 };\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', __proto__: proto });\n",
    ] {
        let project = request_project(main);
        assert!(project.findings("request").is_empty(), "{main}");
    }
}

#[test]
fn a_default_object_with_keys_or_a_written_key_gives_no_key_finding() {
    let request = "export function request(url: string, { retries }: { retries?: number } = { retries: 5 }) {\n  return [url, retries];\n}\nexport function write(url: string, { retries }: { retries?: number } = {}) {\n  retries = (retries ?? 0) + 1;\n  return [url, retries];\n}\nexport function required(url: string, { retries }: { retries?: number }) {\n  return [url, retries];\n}\n";
    let main = "import { request, write, required } from './request';\nrequest('a');\nrequest('b');\nwrite('a');\nwrite('b');\nrequired('a', {});\nrequired('b', {});\nrequired('c' as any);\n";
    let project = analyze(&[("src/request.ts", request), ("src/main.ts", main)]);
    assert!(project.findings("request").is_empty());
    assert!(project.findings("write").is_empty());
    assert!(project.findings("required").is_empty());
}

#[test]
fn a_self_call_that_passes_an_option_key_on_is_neutral() {
    let main = "function walk(node: number, { depth = 0, seen }: { depth?: number; seen?: number[] } = {}): number {\n  return node > 0 ? walk(node - 1, { depth, seen }) : depth;\n}\nwalk(1, { depth: 1 });\nwalk(2, { depth: 1 });\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_eq!(project.findings("walk"), vec![identical("depth", "1")]);
}

/// The findings of `paint(options)` with `body`, for two calls that set only
/// `title`.
fn paint_findings(body: &str) -> Vec<Row> {
    let lib = format!("export function paint(options: any): any {{\n  {body}\n}}\n");
    let main =
        "import { paint } from './lib';\npaint({ title: 'One' });\npaint({ title: 'Two' });\n";
    let project = analyze(&[("src/lib.ts", &lib), ("src/main.ts", main)]);
    // A module that does not parse gives no finding for each body.
    assert_ne!(
        project.reason("src/lib.ts", "paint"),
        Some("parse-incomplete"),
        "{body}"
    );
    project.findings("paint")
}

#[test]
fn an_option_that_a_named_parameter_reads_and_no_call_sets_is_reported() {
    let lib = "interface Options {\n  title: string;\n  tint?: string;\n}\nexport function paint(options: Options) {\n  if (!options.tint) return options.title;\n  return options.tint;\n}\n";
    let main =
        "import { paint } from './lib';\npaint({ title: 'One' });\npaint({ title: 'Two' });\n";
    let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", main)]);
    assert_eq!(project.findings("paint"), vec![never_passed("tint")]);
    let tint = &project.results.constant_parameters[0].parameter;
    assert_eq!(tint.option_key.as_deref(), Some("tint"));
    assert_eq!((tint.line, tint.col), (6, 15));
    assert_eq!((tint.parameter_index, tint.condition_reads), (0, 1));
    assert!(!tint.has_default);

    let supplied = format!("{main}paint({{ title: 'Three', tint: 'red' }});\n");
    let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", &supplied)]);
    assert!(project.findings("paint").is_empty());
}

#[test]
fn each_static_read_of_a_named_parameter_gives_its_key() {
    for body in [
        "return options?.tint ?? options.title;",
        "return options['tint'] ?? options.title;",
        "return (options as { tint?: string }).tint ?? options!.title;",
        "return () => options.tint;",
        "const tint = options.tint; return tint;",
        "return format(options.tint);\n}\nfunction format(value: unknown) {\n  return value;",
        "return options.tint?.length;",
        "let copy: typeof options; copy = { tint: options.tint }; return copy;",
    ] {
        assert_eq!(paint_findings(body), vec![never_passed("tint")], "{body}");
    }
}

#[test]
fn a_named_parameter_with_another_use_gives_no_key_finding() {
    for body in [
        "const key = 'tint'; return [options.tint, options[key]];",
        "options.tint = 'red'; return options.tint;",
        "options.tint ??= 'red'; return options.tint;",
        "(options as any).tint = 'red'; return options.tint;",
        "(<any>options.tint) = 'red'; return options.tint;",
        "options.tint++; return options.tint;",
        "[options.tint] = ['red']; return options.tint;",
        "({ a: options.tint } = { a: 'red' }); return options.tint;",
        "({ a: options.tint = 'x' } = {} as any); return options.tint;",
        "for (options.tint of ['red']) {} return options.tint;",
        "for (options.tint in { red: 1 }) {} return options.tint;",
        "delete options.tint; return options.tint;",
        "delete options?.title; return options.tint;",
        "Object.assign(options, { tint: 'red' }); return options.tint;",
        "const alias = options; alias.tint = 'red'; return options.tint;",
        "const { tint, ...rest } = options; return [options.tint, rest];",
        "return [options.tint, Object.keys(options)];",
        "return [options.tint, 'tint' in options];",
        "for (const key in options) { console.log(key); } return options.tint;",
        "return options.tint ?? options;",
        "return { ...options, tint: options.tint };",
        "options.title(); return options.tint;",
        "options.title?.(); return options.tint;",
        "options?.title(); return options.tint;",
        "(options?.title)(); return options.tint;",
        "(options.title as () => void)(); return options.tint;",
        "options.title`x`; return options.tint;",
        "options = { tint: 'red' }; return options.tint;",
        "var options: any; return options.tint;",
        "arguments[0].tint = 'red'; return options.tint;",
        "eval('options.tint = 1'); return options.tint;",
        "options.__proto__.tint = 'red'; return options.tint;",
    ] {
        assert!(paint_findings(body).is_empty(), "{body}");
    }
}

#[test]
fn an_inherited_property_of_a_named_parameter_is_never_reported() {
    for name in [
        "toString",
        "valueOf",
        "hasOwnProperty",
        "constructor",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
    ] {
        let body = format!("return [options.{name}, options.title];");
        assert!(paint_findings(&body).is_empty(), "{name}");
    }
}

#[test]
fn a_call_with_an_open_object_hides_the_keys_of_a_named_parameter() {
    let lib = "export function paint(options: any) {\n  return [options.title, options.tint];\n}\n";
    for argument in [
        "extra",
        "{ title: 'Two', ...extra }",
        "{ title: 'Two', [key]: 1 }",
        "{ title: 'Two', __proto__: extra }",
        "{ get title() { this.tint = 'red'; return 'Two'; } }",
        "{ get title() { super.tint = 'red'; return 'Two'; } }",
        "null",
        "...[{ tint: 'red' }]",
    ] {
        let main = format!(
            "import {{ paint }} from './lib';\nconst extra: any = {{ tint: 'red' }};\nconst key = 'tint';\npaint({{ title: 'One' }});\npaint({argument});\nexport {{ extra, key }};\n"
        );
        let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", &main)]);
        assert_eq!(project.reason("src/lib.ts", "paint"), None, "{argument}");
        assert!(project.findings("paint").is_empty(), "{argument}");
    }
}

#[test]
fn an_omitted_named_parameter_sets_no_key_and_gives_one_finding() {
    let lib = "export function paint(options: { tint?: string } = {}) {\n  return options.tint;\n}\nexport function draw(options?: { tint?: string }) {\n  return options?.tint;\n}\nexport function fill(options: { tint?: string } = { tint: 'red' }) {\n  return options.tint;\n}\n";
    let imports = "import { paint, draw, fill } from './lib';\n";
    let mixed =
        format!("{imports}paint();\npaint({{}});\ndraw();\ndraw({{}});\nfill();\nfill({{}});\n");
    let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", &mixed)]);
    assert_eq!(project.findings("paint"), vec![never_passed("tint")]);
    assert_eq!(project.findings("draw"), vec![never_passed("tint")]);
    assert!(project.findings("fill").is_empty());

    let omitted = format!("{imports}paint();\npaint();\ndraw();\ndraw();\n");
    let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", &omitted)]);
    assert_eq!(project.findings("paint"), vec![never_passed("options")]);
    assert_eq!(project.findings("draw"), vec![never_passed("options")]);
}

#[test]
fn a_key_that_each_call_sets_alike_gives_no_finding_for_a_named_parameter() {
    let lib = "export function paint(options: { title: string }) {\n  return options.title;\n}\n";
    let main =
        "import { paint } from './lib';\npaint({ title: 'One' });\npaint({ title: 'One' });\n";
    let project = analyze(&[("src/lib.ts", lib), ("src/main.ts", main)]);
    assert!(project.findings("paint").is_empty());
}

#[test]
fn a_suppression_on_the_parameter_or_on_the_first_read_hides_a_key_finding() {
    let main = "import { paint } from './lib';\npaint({});\npaint({});\n";
    let comment = "// fallow-ignore-next-line constant-parameter\n";
    let (head, body) = (
        "export function paint(options: { tint?: string }) {\n",
        "  return options.tint;\n}\n",
    );
    for lib in [
        format!("{comment}{head}{body}"),
        format!("{head}{comment}{body}"),
    ] {
        let project = analyze(&[("src/lib.ts", &lib), ("src/main.ts", main)]);
        assert!(project.findings("paint").is_empty(), "{lib}");
    }
    let lib = format!("{head}{body}");
    let project = analyze(&[("src/lib.ts", &lib), ("src/main.ts", main)]);
    assert_eq!(project.findings("paint"), vec![never_passed("tint")]);
}
