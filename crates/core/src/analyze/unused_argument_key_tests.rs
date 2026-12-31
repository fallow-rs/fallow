use super::*;

fn argument_keys(files: &[(&str, &str)]) -> Vec<String> {
    let (_directory, root) = write_project(&private_package(), files);
    let mut config = entry_config();
    config["rules"] = serde_json::json!({ "unused-argument-key": "warn" });
    let config: FallowConfig = serde_json::from_value(config).expect("valid config");
    run_detectors(config.resolve(root, OutputFormat::Human, 2, true, true, None))
        .unused_argument_keys
        .into_iter()
        .map(|finding| {
            let key = finding.key;
            format!(
                "{} {}/{} at {}",
                key.label(),
                key.argument_field_count,
                key.call_site_count,
                key.line
            )
        })
        .collect()
}

#[test]
fn an_argument_key_that_the_function_never_reads_joins_its_callers() {
    let keys = argument_keys(&[
        (
            "src/lib.ts",
            "interface Input {\n name: string;\n source: string;\n note?: string }\n\
             export function describe(input: Input) { return input.name; }\n\
             export const area = ({ width, height }) => width * height;",
        ),
        (
            "src/barrel.ts",
            "export { describe as text, area } from './lib';",
        ),
        (
            "src/main.ts",
            "import { text, area } from './barrel';\nimport * as lib from './lib';\n\
             text({ name: 'One', source: 'web' });\n\
             lib.describe({ name: 'Two', source: load(), extra: 1 });\n\
             area({ width: 1, height: 2, unit: 'px' });",
        ),
    ]);
    // `note` has no caller, and the type does not declare `extra`.
    assert_eq!(
        keys,
        ["describe(input.source) 2/2 at 3", "area({ unit }) 1/1 at 6"]
    );
}

#[test]
fn one_argument_that_can_hold_another_key_blocks_the_parameter() {
    let mut code = String::from(
        "export const x = 1; const control = (o) => o.a; control({ a: 1, b: 2 }); control(); control(null);\n",
    );
    for (index, argument) in [
        "options",
        "{ ...options }",
        "{ [name]: 1 }",
        "{ a: 1, __proto__: base }",
        "{ get a() { return this.b; }, b: 1 }",
        "...list",
        "make()",
        "'text'",
        "{ a: 1, b: 2 } as Shared",
        "{ a: 1, b: 2 } satisfies Shared",
    ]
    .iter()
    .enumerate()
    {
        writeln!(
            code,
            "const f{index} = (o) => o.a; f{index}({{ a: 1, b: 2 }}); f{index}({argument});"
        )
        .unwrap();
    }
    assert_eq!(
        argument_keys(&[("src/main.ts", "import './uses';"), ("src/uses.ts", &code)]),
        ["control(o.b) 1/3 at 1"]
    );
}

#[test]
fn argument_keys_require_a_closed_function() {
    let keys = argument_keys(&[(
        "src/main.ts",
        "const control = (o) => o.a; control({ a: 1, b: 2 });
         export const entry = (o) => o.a; entry({ a: 1, b: 2 });
         const callback = (o) => o.a; callback({ a: 1, b: 2 }); register(callback);
         const typed = (o) => o.a; typed({ a: 1, b: 2 }); type T = Parameters<typeof typed>[0];
         function args(o) { use(arguments); return o.a; } args({ a: 1, b: 2 });
         function over(o: A): void; function over(o) { return o.a; } over({ a: 1, b: 2 });
         const optional = (o) => o.a; optional?.({ a: 1, b: 2 });
         const swap = (o, p) => o.a ? swap(p, o) : p.b; swap({ a: 1, b: 2 }, { a: 1, b: 2 });",
    )]);
    assert_eq!(keys, ["control(o.b) 1/1 at 1"]);
}

#[test]
fn a_key_that_only_a_test_passes_or_a_comment_keeps_gives_no_finding() {
    let keys = argument_keys(&[
        (
            "src/lib.ts",
            "export const shipped = (o) => o.a;
             export const tested = (o) => o.a;
             interface Kept { a: number;
             // fallow-ignore-next-line unused-argument-key
             b: number;
             c: number }
             export const kept = (o: Kept) => o.a;
             export const split = (
             // fallow-ignore-next-line unused-argument-key
             o: { a: number;
             b: number }) => o.a;
             // fallow-ignore-next-line unused-argument-key
             export const whole = (o: { a: number;
             b: number }) => o.a;",
        ),
        (
            "src/main.ts",
            "import { shipped, tested, kept, split, whole } from './lib'; import './lib.test';
             shipped({ a: 1, b: 2 }); tested({ a: 1 }); kept({ a: 1, b: 2, c: 3 }); split({ a: 1, b: 2 }); whole({ a: 1, b: 2 });",
        ),
        (
            "src/lib.test.ts",
            "import { shipped, tested } from './lib';
             shipped({ a: 1, b: 2 }); tested({ a: 1, b: 2 });",
        ),
    ]);
    assert_eq!(keys, ["shipped(o.b) 2/2 at 1", "kept(o.c) 1/1 at 6"]);
}
