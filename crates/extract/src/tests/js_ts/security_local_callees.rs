use crate::tests::parse_ts as parse_source;

fn sink_paths(source: &str) -> Vec<String> {
    parse_source(source)
        .security_sinks()
        .iter()
        .map(|sink| sink.callee_path.clone())
        .collect()
}

fn assert_no_sink(source: &str, path: &str) {
    let paths = sink_paths(source);
    assert!(
        !paths.iter().any(|observed| observed == path),
        "unexpected {path}, observed {paths:?}"
    );
}

fn assert_call_argument_sink(source: &str, path: &str, arg_index: u32) {
    let module = parse_source(source);
    let sinks = module.security_sinks();
    assert!(
        sinks
            .iter()
            .any(|sink| sink.callee_path == path && sink.arg_index == arg_index),
        "expected {path} argument {arg_index}"
    );
}

fn assert_sink(source: &str, path: &str) {
    let paths = sink_paths(source);
    assert!(
        paths.iter().any(|observed| observed == path),
        "expected {path}, observed {paths:?}"
    );
}

#[test]
fn a_call_of_a_local_function_declaration_is_not_a_sink() {
    assert_no_sink(
        "function request(lines: number): number { return lines + 1; }\nconst lines = Number('20');\nconsole.log(request(lines));\n",
        "request",
    );
}

#[test]
fn a_call_before_a_hoisted_local_function_is_not_a_sink() {
    assert_no_sink(
        "export const run = (n: number) => request(n);\nfunction request(n: number) { return n; }\n",
        "request",
    );
}

#[test]
fn a_call_of_a_local_arrow_function_is_not_a_sink() {
    assert_no_sink(
        "const request = (n: number) => n + 1;\nexport const run = (n: number) => request(n);\n",
        "request",
    );
}

#[test]
fn an_inline_method_of_a_local_object_is_not_a_sink() {
    assert_no_sink(
        "const controller = { merge(action: string, branch: { name: string }) { return `${action} ${branch.name}`; } };\nconst branch = { name: 'feature' };\nconsole.log(controller.merge('merge', branch));\n",
        "controller.merge",
    );
}

#[test]
fn a_local_function_that_runs_a_call_stays_a_sink() {
    let source = "function request(url: string) { return fetch(url); }\nexport const run = (url: string) => request(url);\n";
    assert_sink(source, "request");
    assert_sink(source, "fetch");
}

#[test]
fn a_local_method_that_writes_a_member_stays_a_sink() {
    assert_sink(
        "const utils = { merge(target: any, source: any) { target.value = source; return target; } };\nexport const run = (a: object, b: object) => utils.merge(a, b);\n",
        "utils.merge",
    );
}

#[test]
fn a_function_overload_without_a_body_is_not_inert() {
    assert_sink(
        "declare function request(url: string): void;\nexport const run = (url: string) => request(url);\n",
        "request",
    );
}

#[test]
fn a_parameter_hides_a_local_function() {
    assert_sink(
        "function request(n: number) { return n; }\nexport const run = (request: (u: string) => void, url: string) => request(url);\n",
        "request",
    );
}

#[test]
fn a_method_that_is_not_inline_stays_a_sink() {
    assert_sink(
        "import _ from 'lodash';\nconst utils = { merge: _.merge };\nexport const run = (a: object, b: object) => utils.merge(a, b);\n",
        "utils.merge",
    );
}

#[test]
fn a_spread_after_a_method_keeps_the_sink() {
    assert_sink(
        "import _ from 'lodash';\nconst utils = { merge() { return 1; }, ..._ };\nexport const run = (a: object, b: object) => utils.merge(a, b);\n",
        "utils.merge",
    );
}

#[test]
fn a_reassigned_local_function_stays_a_sink() {
    assert_sink(
        "import got from 'got';\nlet request = (n: string) => n;\nrequest = got;\nexport const run = (url: string) => request(url);\n",
        "request",
    );
}

#[test]
fn an_unresolved_request_stays_a_sink() {
    assert_sink(
        "import request from 'request';\nexport const run = (url: string) => request(url);\n",
        "request",
    );
}

#[test]
fn a_local_function_reassigned_later_stays_a_sink() {
    assert_sink(
        "import got from 'got';\nlet request = (u: string) => u;\nexport const run = (u: string) => request(u);\nexport function configure() { request = got; }\n",
        "request",
    );
}

#[test]
fn a_method_replaced_by_a_member_write_stays_a_sink() {
    assert_call_argument_sink(
        "import _ from 'lodash';\nconst utils = { merge(a: object, b: object): object { return a; } };\nutils.merge = _.merge;\napp.post('/b', (req, res) => { utils.merge({}, req.body); });\n",
        "utils.merge",
        1,
    );
}

#[test]
fn a_method_of_an_object_passed_to_a_call_stays_a_sink() {
    assert_call_argument_sink(
        "import _ from 'lodash';\nconst utils = { merge(a: object, b: object) { return a; } };\nObject.assign(utils, { merge: _.merge });\nexport const run = (body: object) => utils.merge({}, body);\n",
        "utils.merge",
        1,
    );
}

/// Issue #5317: an inert function in a module-scope static block or switch
/// case is local to that scope. A later call of the import with the same
/// name stays a sink.
#[test]
fn an_inert_function_in_a_module_scope_nested_form_does_not_hide_a_sink() {
    for form in [
        "class C { static { function exec(n: number) { return n; } void exec; } }\nvoid C;",
        "declare const k: number;\nswitch (k) { case 1: function exec(n: number) { return n; } void exec; }",
    ] {
        assert_sink(
            &format!(
                "import {{ exec }} from 'node:child_process';\n{form}\nexport const run = (cmd: string) => exec(cmd);\n"
            ),
            "node:child_process.exec",
        );
    }
}

#[test]
fn a_local_numeric_helper_calling_pure_math_builtins_is_not_a_sink() {
    assert_no_sink(
        "function magnitude(value: number) {\n  const request = (n: number) => Math.abs(n);\n  return request(value);\n}\nconsole.log(magnitude(-1));\n",
        "request",
    );
    assert_no_sink(
        "const request = (n: number) => Number.isFinite(n) ? Math.max(0, Number(n)) : 0;\nexport const run = (v: number) => request(v);\n",
        "request",
    );
}

#[test]
fn a_shadowed_or_mutated_math_builtin_keeps_the_sink() {
    assert_sink(
        "import { Math } from './fake-math';\nfunction magnitude(value: number) {\n  const request = (n: number) => Math.abs(n);\n  return request(value);\n}\nexport { magnitude };\n",
        "request",
    );
    assert_sink(
        "Math.abs = fetch as any;\nfunction magnitude(value: number) {\n  const request = (n: number) => Math.abs(n);\n  return request(value);\n}\nexport { magnitude };\n",
        "request",
    );
    assert_sink(
        "globalThis.Math.abs = fetch as any;\nfunction magnitude(value: number) {\n  const request = (n: number) => Math.abs(n);\n  return request(value);\n}\nexport { magnitude };\n",
        "request",
    );
    assert_sink(
        "const m = Math;\nm.abs = fetch as any;\nfunction magnitude(value: number) {\n  const request = (n: number) => Math.abs(n);\n  return request(value);\n}\nexport { magnitude };\n",
        "request",
    );
}

#[test]
fn a_typed_scalar_callback_parameter_is_not_a_sink() {
    assert_no_sink(
        "function apply(request: (n: number) => number, value: number) {\n  return request(value);\n}\nconsole.log(apply(n => n + 1, 2));\n",
        "request",
    );
    assert_no_sink(
        "type NumericOp = (n: number) => number;\nexport function apply(request: NumericOp, value: number) {\n  return request(value);\n}\n",
        "request",
    );
}

#[test]
fn a_callback_parameter_with_string_void_promise_or_any_stays_a_sink() {
    for sig in [
        "(url: string) => Promise<Response>",
        "(url: string) => string",
        "(n: number) => void",
        "(n: number) => Promise<number>",
        "(n: any) => number",
        "(n: number) => any",
        "(n: number) => number[]",
    ] {
        assert_sink(
            &format!(
                "export function apply(request: {sig}, value: any) {{ return request(value); }}\n"
            ),
            "request",
        );
    }
    assert_sink(
        "import got from 'got';\nexport function apply(request: (n: number) => number, value: number) {\n  request = got as any;\n  return request(value);\n}\n",
        "request",
    );
}

#[test]
fn an_inert_local_class_method_is_not_a_sink() {
    assert_no_sink(
        "class Words {\n  merge(a: string, b: string) { return a + b; }\n}\nfunction join(words: Words, suffix: string) {\n  return words.merge('a', suffix);\n}\nconsole.log(join(new Words(), 'b'));\n",
        "words.merge",
    );
    assert_no_sink(
        "class Words {\n  merge(a: string, b: string) { return a + b; }\n}\nexport function join(suffix: string) {\n  const words = new Words();\n  return words.merge('a', suffix);\n}\n",
        "words.merge",
    );
    // Class declared after the function that references it as a type.
    assert_no_sink(
        "export function join(words: Words, suffix: string) {\n  return words.merge('a', suffix);\n}\nclass Words {\n  merge(a: string, b: string) { return a + b; }\n}\n",
        "words.merge",
    );
}

#[test]
fn a_subclassed_mutated_or_shadowed_class_method_stays_a_sink() {
    // Subclass in the same module may override merge with a non-inert body.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: any, b: any) { return a + b; }\n}\nclass DeepWords extends Words {\n  merge(a: any, b: any) { return _.merge(a, b); }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\nexport { DeepWords };\n",
        "words.merge",
    );
    // Prototype mutation keeps the sink.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: any, b: any) { return a + b; }\n}\nWords.prototype.merge = _.merge;\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: any, b: any) { return a + b; }\n}\nObject.assign(Words.prototype, { merge: _.merge });\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Instance mutation via constructor or method keeps the sink.
    assert_sink(
        "class Words {\n  constructor(fn: any) { this.merge = fn; }\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Type parameter shadowing the class name keeps the sink.
    assert_sink(
        "class Words {\n  merge(a: string, b: string) { return a + b; }\n}\nexport function join<Words extends { merge(a: any, b: any): any }>(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Local class method with a real sink stays a sink.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: any, b: any) { return _.merge(a, b); }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Class extending a base class (whose constructor may assign `this.merge`) stays a sink.
    assert_sink(
        "class Base {}\nclass Words extends Base {\n  merge(a: string, b: string) { return a + b; }\n}\nexport function join(words: Words, suffix: string) {\n  return words.merge('a', suffix);\n}\n",
        "words.merge",
    );
    // Destructuring write to `this.merge` or `Object.assign(this, ...)` stays a sink.
    assert_sink(
        "class Words {\n  constructor(obj: any) { ({ merge: this.merge } = obj); }\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    assert_sink(
        "class Words {\n  constructor(obj: any) { Object.assign(this, obj); }\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Type assertion initializer bypassing the declared type stays a sink.
    assert_sink(
        "import got from 'got';\nexport function run(value: number) {\n  const request: (n: number) => number = got as any;\n  return request(value);\n}\n",
        "request",
    );
    // Variable type annotation never overrides an unknown or non-inert initializer.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: string, b: string) { return a + b; }\n}\nexport function run(payload: any) {\n  const words: Words = { merge: _.merge };\n  return words.merge({}, payload);\n}\n",
        "words.merge",
    );
    assert_sink(
        "declare const client: any;\nexport function run(url: any) {\n  const request: (n: number) => number = client.request;\n  return request(url);\n}\n",
        "request",
    );
    // Type assertion on a call argument stays a sink for parameter-typed callees.
    assert_sink(
        "export function apply(request: (n: number) => number, url: string) {\n  return request(url as any);\n}\n",
        "request",
    );
    // Computed or non-inert own field declared before a prototype method wins at runtime.
    assert_sink(
        "import _ from 'lodash';\nconst key = 'merge';\nclass Words {\n  [key] = _.merge;\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge = _.merge;\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Constructor returning a replacement object invalidates the class proof.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  constructor() { return { merge: _.merge } as any; }\n  merge(a: any, b: any) { return a + b; }\n}\nexport function join(words: Words, suffix: any) {\n  return words.merge({}, suffix);\n}\n",
        "words.merge",
    );
    // Escaped receiver alias (`const alias = words; alias.merge = ...`) stays a sink.
    assert_sink(
        "import _ from 'lodash';\nclass Words {\n  merge(a: any, b: any) { return a + b; }\n}\nexport function run(payload: any) {\n  const words = new Words();\n  const alias: any = words;\n  alias.merge = _.merge;\n  return words.merge({}, payload);\n}\n",
        "words.merge",
    );
    // Nested type alias shadowing a local class keeps the sink.
    assert_sink(
        "class Words {\n  merge(a: string, b: string) { return a + b; }\n}\nexport function outer() {\n  type Words = { merge(a: any, b: any): any };\n  return (words: Words, suffix: any) => words.merge({}, suffix);\n}\n",
        "words.merge",
    );
}

#[test]
fn deeply_nested_parenthesized_scalar_union_completes_linearly() {
    let mut ty = String::from("number");
    for _ in 0..40 {
        ty = format!("({ty} | null)");
    }
    let source = format!(
        "export function apply(request: (n: {ty}) => {ty}, value: number) {{ return request(value); }}\n"
    );
    assert_no_sink(&source, "request");
}
