//! `fallow audit --brief` reports syntactic export contract deltas for
//! changed files: changed shapes with old/new signatures and uncapped
//! consumers, distinct added/removed exports, and explicit incomplete entries.

use crate::common::{commit_all, fallow_bin, git, git_capture, parse_json, run_fallow_raw};
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn write_refund_repo(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "refund-app", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string;\n  price: number;\n}\n\nexport function quoteRefund(booking: Booking): number {\n  const feeRate = 0.1;\n  return booking.price * (1 - feeRate);\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/c1.ts"),
        "import { quoteRefund, type Booking } from \"./refund\";\nexport function runC1(b: Booking): number { return quoteRefund(b); }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/c2.ts"),
        "import { quoteRefund, type Booking } from \"./refund\";\nexport function runC2(b: Booking): number { return quoteRefund(b) * 2; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/c3.ts"),
        "import { quoteRefund, type Booking } from \"./refund\";\nexport function runC3(b: Booking): number { return quoteRefund(b) + 5; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/other.ts"),
        "import { unrelated } from \"./refund\";\nexport function runOther(): number { return unrelated(41); }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { runC1 } from \"./c1\";\nimport { runC2 } from \"./c2\";\nimport { runC3 } from \"./c3\";\nimport { runOther } from \"./other\";\nexport function main(): number { const b = { id: \"b1\", price: 100 }; return runC1(b) + runC2(b) + runC3(b) + runOther(); }\n",
    )
    .unwrap();
}

fn run_brief(root: &Path) -> serde_json::Value {
    let root_arg = root.to_str().expect("root should be utf-8");
    let output = run_fallow_raw(&[
        "audit", "--brief", "--base", "HEAD", "--root", root_arg, "--format", "json", "--quiet",
    ]);
    assert_eq!(output.code, 0, "brief failed: {}", output.stderr);
    parse_json(&output)
}

#[test]
fn body_comment_and_formatting_edits_give_zero_changed_contracts() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    // Body-only constant change + comment + formatting.
    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string; // identifier\n  price: number,\n}\n\n// Updated fee rate.\nexport function quoteRefund(\n  booking: Booking,\n): number {\n  const feeRate = 0.25;\n  return booking.price * (1 - feeRate);\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    assert!(
        cd.is_object(),
        "brief must include deltas.contract_deltas: {}",
        json["deltas"]
    );
    assert_eq!(cd["changed"].as_array().unwrap().len(), 0, "{cd}");
    assert_eq!(cd["added"].as_array().unwrap().len(), 0, "{cd}");
    assert_eq!(cd["removed"].as_array().unwrap().len(), 0, "{cd}");
    assert_eq!(cd["incomplete"].as_array().unwrap().len(), 0, "{cd}");
}

#[test]
fn new_required_parameter_lists_only_changed_export_and_its_consumers() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string;\n  price: number;\n}\n\nexport function quoteRefund(booking: Booking, legs: number): number {\n  const feeRate = 0.1;\n  return booking.price * (1 - feeRate) * legs;\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed array");
    assert_eq!(changed.len(), 1, "only quoteRefund changed: {cd}");
    assert_eq!(changed[0]["file"], "src/refund.ts");
    assert_eq!(changed[0]["export_name"], "quoteRefund");
    assert_eq!(changed[0]["line"], 6);
    assert_eq!(
        changed[0]["old_signature"],
        "function quoteRefund(booking: Booking): number"
    );
    assert_eq!(
        changed[0]["new_signature"],
        "function quoteRefund(booking: Booking, legs: number): number"
    );
    assert_eq!(changed[0]["consumer_count"], 3);
    assert_eq!(
        changed[0]["consumers"],
        serde_json::json!(["src/c1.ts", "src/c2.ts", "src/c3.ts"])
    );
    assert_eq!(cd["added"].as_array().unwrap().len(), 0);
    assert_eq!(cd["removed"].as_array().unwrap().len(), 0);
    assert_eq!(cd["incomplete"].as_array().unwrap().len(), 0);
}

#[test]
fn barrel_reexport_follows_to_real_consumers_and_separates_added_removed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "barrel-app", "version": "1.0.0", "type": "module", "main": "src/app.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/impl.ts"),
        "export function compute(a: number): number { return a; }\nexport function legacy(): void {}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/barrel.ts"),
        "export { compute, legacy } from \"./impl\";\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app.ts"),
        "import { compute, legacy } from \"./barrel\";\nconsole.log(compute(1), legacy());\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/impl.ts"),
        "export function compute(a: number, b?: string): number { return a; }\nexport function fresh(): boolean { return true; }\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "{cd}");
    assert_eq!(changed[0]["export_name"], "compute");
    assert_eq!(changed[0]["consumer_count"], 1);
    assert_eq!(changed[0]["consumers"], serde_json::json!(["src/app.ts"]));

    let added = cd["added"].as_array().expect("added");
    assert_eq!(added.len(), 1, "{cd}");
    assert_eq!(added[0]["export_name"], "fresh");

    let removed = cd["removed"].as_array().expect("removed");
    assert_eq!(removed.len(), 1, "{cd}");
    assert_eq!(removed[0]["export_name"], "legacy");
    assert_eq!(removed[0]["consumer_count"], 1);
    assert_eq!(removed[0]["consumers"], serde_json::json!(["src/app.ts"]));
}

#[test]
fn incomplete_reports_inferred_return_type_and_indirect_type_change() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "incomplete-app", "version": "1.0.0", "type": "module", "main": "src/app.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/types.ts"),
        "export interface Price { amount: number; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/calc.ts"),
        "import type { Price } from \"./types\";\nexport function inferred(x: number) { return x + 1; }\nexport function formatPrice(p: Price): string { return String(p.amount); }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app.ts"),
        "import { inferred, formatPrice } from \"./calc\";\nconsole.log(inferred(1), formatPrice({ amount: 2 }));\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    // Change Price in types.ts AND change body of inferred in calc.ts.
    fs::write(
        root.join("src/types.ts"),
        "export interface Price { amount: number; currency: string; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/calc.ts"),
        "import type { Price } from \"./types\";\nexport function inferred(x: number) { return String(x); }\nexport function formatPrice(p: Price): string { return String(p.amount); }\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let incomplete = cd["incomplete"].as_array().expect("incomplete");
    assert_eq!(incomplete.len(), 2, "expected 2 incomplete entries: {cd}");
    assert_eq!(incomplete[0]["file"], "src/calc.ts");
    assert_eq!(incomplete[0]["export_name"], "inferred");
    assert_eq!(incomplete[0]["reason"], "inferred_return_type");
    assert_eq!(
        incomplete[0]["consumers"],
        serde_json::json!(["src/app.ts"])
    );

    assert_eq!(incomplete[1]["file"], "src/calc.ts");
    assert_eq!(incomplete[1]["export_name"], "formatPrice");
    assert_eq!(incomplete[1]["reason"], "referenced_type_changed");
    assert_eq!(
        incomplete[1]["consumers"],
        serde_json::json!(["src/app.ts"])
    );
}

#[test]
fn consumers_are_not_capped_at_ten_or_seventy_five() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src/consumers")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "many-consumers", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/shared.ts"),
        "export function shared(x: number): number { return x; }\n",
    )
    .unwrap();
    let mut index_lines = Vec::new();
    for i in 0..80 {
        let name = format!("c{i:02}");
        fs::write(
            root.join(format!("src/consumers/{name}.ts")),
            format!("import {{ shared }} from \"../shared\";\nexport function {name}(): number {{ return shared({i}); }}\n"),
        )
        .unwrap();
        index_lines.push(format!(
            "import {{ {name} }} from \"./consumers/{name}\";\nconsole.log({name}());"
        ));
    }
    fs::write(root.join("src/index.ts"), index_lines.join("\n")).unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/shared.ts"),
        "export function shared(x: number, y: number): number { return x + y; }\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "{cd}");
    assert_eq!(changed[0]["consumer_count"], 80);
    assert_eq!(changed[0]["consumers"].as_array().unwrap().len(), 80);
}

#[test]
fn diff_stdin_subset_scopes_contract_deltas_and_keeps_other_dirty_files_as_consumers() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    // Both src/refund.ts and src/c1.ts are dirty in the working tree.
    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string;\n  price: number;\n}\n\nexport function quoteRefund(booking: Booking, legs: number): number {\n  const feeRate = 0.1;\n  return booking.price * (1 - feeRate) * legs;\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/c1.ts"),
        "import { quoteRefund, type Booking } from \"./refund\";\nexport function runC1(b: Booking, extra: string): number { return quoteRefund(b); }\n",
    )
    .unwrap();

    // Feed only src/refund.ts in --diff-stdin.
    let diff = git_capture(root, &["diff", "HEAD", "--", "src/refund.ts"]);
    let root_arg = root.to_str().expect("root should be utf-8");
    let mut child = Command::new(fallow_bin())
        .args([
            "audit",
            "--brief",
            "--base",
            "HEAD",
            "--diff-stdin",
            "--root",
            root_arg,
            "--format",
            "json",
            "--quiet",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fallow");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(diff.as_bytes())
        .unwrap();
    let output = child.wait_with_output().expect("wait fallow");
    assert!(
        output.status.success(),
        "brief with --diff-stdin failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout must be valid json");
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "only src/refund.ts from stdin diff: {cd}");
    assert_eq!(changed[0]["file"], "src/refund.ts");
    assert_eq!(changed[0]["export_name"], "quoteRefund");
    assert_eq!(changed[0]["consumer_count"], 3);
    assert_eq!(
        changed[0]["consumers"],
        serde_json::json!(["src/c1.ts", "src/c2.ts", "src/c3.ts"])
    );
}

#[test]
fn optionality_return_type_generic_type_interface_class_and_enum_changes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "shapes-app", "version": "1.0.0", "type": "module", "main": "src/app.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/shapes.ts"),
        concat!(
            "export function optFn(a: string, b: number): void {}\n",
            "export function retFn(a: string): string { return a; }\n",
            "export function genFn<T>(a: T): T { return a; }\n",
            "export type Mode = \"a\" | \"b\";\n",
            "export interface Config { host: string; }\n",
            "export class PublicChanged { public count: number = 0; public get(): number { return this.count; } }\n",
            "export class PrivateOnly { private secret: number = 1; public ok(): number { return this.secret; } }\n",
            "export enum Status { Open = 1, Closed = 2 }\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/app.ts"),
        concat!(
            "import { optFn, retFn, genFn, PublicChanged, PrivateOnly, Status, type Mode, type Config } from \"./shapes\";\n",
            "const m: Mode = \"a\";\n",
            "const c: Config = { host: \"localhost\" };\n",
            "optFn(m, 1); retFn(c.host); genFn(1); new PublicChanged().get(); new PrivateOnly().ok(); console.log(Status.Open);\n",
        ),
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/shapes.ts"),
        concat!(
            "export function optFn(a: string, b?: number): void {}\n",
            "export function retFn(a: string): number { return a.length; }\n",
            "export function genFn<T extends string>(a: T): T { return a; }\n",
            "export type Mode = \"a\" | \"b\" | \"c\";\n",
            "export interface Config { host: string; port: number; }\n",
            "export class PublicChanged { public count: string = \"0\"; public get(): number { return 0; } }\n",
            "export class PrivateOnly { private secret: string = \"2\"; private helper(): void {} public ok(): number { return 2; } }\n",
            "export enum Status { Open = 1, Closed = 2, Pending = 3 }\n",
        ),
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    let names: Vec<&str> = changed
        .iter()
        .map(|item| item["export_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "optFn",
            "retFn",
            "genFn",
            "Mode",
            "Config",
            "PublicChanged",
            "Status"
        ],
        "PrivateOnly must not appear as changed: {cd}"
    );
    for item in changed {
        assert_eq!(item["consumer_count"], 1, "{item}");
        assert_eq!(
            item["consumers"],
            serde_json::json!(["src/app.ts"]),
            "{item}"
        );
    }
    assert_eq!(cd["incomplete"].as_array().unwrap().len(), 0, "{cd}");
}

fn is_all_empty(cd: &serde_json::Value) -> bool {
    cd["changed"].as_array().is_some_and(Vec::is_empty)
        && cd["added"].as_array().is_some_and(Vec::is_empty)
        && cd["removed"].as_array().is_some_and(Vec::is_empty)
        && cd["incomplete"].as_array().is_some_and(Vec::is_empty)
}

struct ExportFormCase {
    label: &'static str,
    initial_files: &'static [(&'static str, &'static str)],
    edit_path: &'static str,
    edit_content: &'static str,
}

fn assert_export_form_cases(cases: &[ExportFormCase]) {
    use std::fmt::Write as _;

    for case in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name": "case-app", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
        )
        .unwrap();
        let mut index_imports = String::new();
        for (rel, content) in case.initial_files {
            fs::write(root.join(rel), content).unwrap();
            let spec = rel
                .trim_start_matches("src/")
                .trim_end_matches(".ts")
                .trim_end_matches(".js");
            let _ = writeln!(index_imports, "import \"./{spec}\";");
        }
        fs::write(root.join("src/index.ts"), &index_imports).unwrap();
        git(root, &["init", "-b", "main"]);
        commit_all(root, "base");

        fs::write(root.join(case.edit_path), case.edit_content).unwrap();
        let json = run_brief(root);
        let cd = &json["deltas"]["contract_deltas"];
        assert!(
            !is_all_empty(cd),
            "case `{}` must not return four empty arrays: {cd}",
            case.label
        );
    }
}

#[test]
fn reexport_and_namespace_forms_never_give_four_empty_arrays() {
    assert_export_form_cases(&[
        ExportFormCase {
            label: "export-star-target",
            initial_files: &[
                ("src/a.ts", "export const x: number = 1;\n"),
                ("src/b.ts", "export const x: string = \"b\";\n"),
                ("src/barrel.ts", "export * from \"./a\";\n"),
            ],
            edit_path: "src/barrel.ts",
            edit_content: "export * from \"./b\";\n",
        },
        ExportFormCase {
            label: "export-star-as-ns",
            initial_files: &[
                ("src/a.ts", "export const x: number = 1;\n"),
                ("src/b.ts", "export const x: string = \"b\";\n"),
                ("src/barrel.ts", "export * as ns from \"./a\";\n"),
            ],
            edit_path: "src/barrel.ts",
            edit_content: "export * as ns from \"./b\";\n",
        },
        ExportFormCase {
            label: "export-type-star",
            initial_files: &[
                ("src/a.ts", "export type T = number;\n"),
                ("src/b.ts", "export type T = string;\n"),
                ("src/barrel.ts", "export type * from \"./a\";\n"),
            ],
            edit_path: "src/barrel.ts",
            edit_content: "export type * from \"./b\";\n",
        },
        ExportFormCase {
            label: "export-namespace-member",
            initial_files: &[(
                "src/ns.ts",
                "export namespace NS { export function f(a: number): void {} }\n",
            )],
            edit_path: "src/ns.ts",
            edit_content: "export namespace NS { export function f(a: string): void {} }\n",
        },
        ExportFormCase {
            label: "fn-namespace-merge",
            initial_files: &[(
                "src/ns.ts",
                "export function f(a: number): void {}\nexport namespace f { export const tag: string = \"v1\"; }\n",
            )],
            edit_path: "src/ns.ts",
            edit_content: "export function f(a: number): void {}\nexport namespace f { export const tag: number = 2; }\n",
        },
        ExportFormCase {
            label: "export-equals",
            initial_files: &[("src/eq.ts", "const api = { a: 1 };\nexport = api;\n")],
            edit_path: "src/eq.ts",
            edit_content: "const api = { a: \"str\" };\nexport = api;\n",
        },
        ExportFormCase {
            label: "export-import-equals",
            initial_files: &[(
                "src/ns.ts",
                "namespace Inner { export type X = number; export type Y = string; }\nexport import T = Inner.X;\n",
            )],
            edit_path: "src/ns.ts",
            edit_content: "namespace Inner { export type X = number; export type Y = string; }\nexport import T = Inner.Y;\n",
        },
        ExportFormCase {
            label: "reexport-value-to-type",
            initial_files: &[
                ("src/a.ts", "export function f(): void {}\n"),
                ("src/barrel.ts", "export { f } from \"./a\";\n"),
            ],
            edit_path: "src/barrel.ts",
            edit_content: "export type { f } from \"./a\";\n",
        },
        ExportFormCase {
            label: "import-then-reexport-source-switch",
            initial_files: &[
                ("src/a.ts", "export function f(): number { return 1; }\n"),
                (
                    "src/c.ts",
                    "export function f(): string { return \"c\"; }\n",
                ),
                (
                    "src/barrel.ts",
                    "import { f } from \"./a\";\nexport { f };\n",
                ),
            ],
            edit_path: "src/barrel.ts",
            edit_content: "import { f } from \"./c\";\nexport { f };\n",
        },
    ]);
}

#[test]
fn inference_and_class_export_forms_never_give_four_empty_arrays() {
    assert_export_form_cases(&[
        ExportFormCase {
            label: "helper-inference-local",
            initial_files: &[(
                "src/h.ts",
                "function build() { return { a: 1 }; }\nexport const thing = build();\n",
            )],
            edit_path: "src/h.ts",
            edit_content: "function build() { return { a: \"str\" }; }\nexport const thing = build();\n",
        },
        ExportFormCase {
            label: "typeof-local-const",
            initial_files: &[(
                "src/h.ts",
                "const cfg = { port: 80 };\nexport function useCfg(c: typeof cfg): void {}\n",
            )],
            edit_path: "src/h.ts",
            edit_content: "const cfg = { port: \"80\" };\nexport function useCfg(c: typeof cfg): void {}\n",
        },
        ExportFormCase {
            label: "return-type-typeof-fn",
            initial_files: &[(
                "src/h.ts",
                "function make() { return 1; }\nexport type Made = ReturnType<typeof make>;\n",
            )],
            edit_path: "src/h.ts",
            edit_content: "function make() { return \"x\"; }\nexport type Made = ReturnType<typeof make>;\n",
        },
        ExportFormCase {
            label: "import-type-inline",
            initial_files: &[
                ("src/t.ts", "export interface T { a: number; }\n"),
                (
                    "src/h.ts",
                    "export function f(x: import(\"./t\").T): void {}\n",
                ),
            ],
            edit_path: "src/t.ts",
            edit_content: "export interface T { a: string; }\n",
        },
        ExportFormCase {
            label: "enum-from-const",
            initial_files: &[("src/e.ts", "const BASE = 1;\nexport enum E { A = BASE }\n")],
            edit_path: "src/e.ts",
            edit_content: "const BASE = 2;\nexport enum E { A = BASE }\n",
        },
        ExportFormCase {
            label: "class-readonly-ctor-param",
            initial_files: &[(
                "src/c.ts",
                "export class C { constructor(readonly x: number) {} }\n",
            )],
            edit_path: "src/c.ts",
            edit_content: "export class C { constructor(x: number) {} }\n",
        },
        ExportFormCase {
            label: "class-override-ctor-param",
            initial_files: &[(
                "src/c.ts",
                "class B { protected x?: unknown; }\nexport class C extends B { constructor(x: number) { super(); } }\n",
            )],
            edit_path: "src/c.ts",
            edit_content: "class B { protected x?: unknown; }\nexport class C extends B { constructor(override x: number) { super(); } }\n",
        },
        ExportFormCase {
            label: "class-private-ctor-added",
            initial_files: &[("src/c.ts", "export class C { public ok(): void {} }\n")],
            edit_path: "src/c.ts",
            edit_content: "export class C { private constructor() {} public ok(): void {} }\n",
        },
        ExportFormCase {
            label: "class-protected-method",
            initial_files: &[(
                "src/c.ts",
                "export class C { protected run(a: number): void {} }\n",
            )],
            edit_path: "src/c.ts",
            edit_content: "export class C { protected run(a: string): void {} }\n",
        },
        ExportFormCase {
            label: "js-class-this-field",
            initial_files: &[(
                "src/c.js",
                "export class C { constructor() { this.x = 1; } }\n",
            )],
            edit_path: "src/c.js",
            edit_content: "export class C { constructor() { this.x = \"str\"; this.y = 2; } }\n",
        },
    ]);
}

#[test]
fn merge_destructure_cjs_and_regex_forms_never_give_four_empty_arrays() {
    assert_export_form_cases(&[
        ExportFormCase {
            label: "overloads-merged-with-interface",
            initial_files: &[(
                "src/o.ts",
                "export function f(a: string): void;\nexport function f(a: number): void;\nexport function f(a: string | number): void {}\nexport interface f { tag: string; }\n",
            )],
            edit_path: "src/o.ts",
            edit_content: "export function f(a: string): void;\nexport function f(a: number): void;\nexport function f(a: string | number): void {}\nexport interface f { tag: number; }\n",
        },
        ExportFormCase {
            label: "two-merged-local-interfaces",
            initial_files: &[(
                "src/m.ts",
                "interface A { x: number; }\ninterface A { y: string; }\nexport function f(a: A): void {}\n",
            )],
            edit_path: "src/m.ts",
            edit_content: "interface A { x: string; }\ninterface A { y: string; }\nexport function f(a: A): void {}\n",
        },
        ExportFormCase {
            label: "destructured-nested-and-default",
            initial_files: &[(
                "src/d.ts",
                "const obj = { a: { f: 1 }, g: 2 };\nexport const { a: { f }, g = 1 } = obj;\n",
            )],
            edit_path: "src/d.ts",
            edit_content: "const obj = { a: { f: \"x\" }, g: \"y\" };\nexport const { a: { f }, g = \"z\" } = obj;\n",
        },
        ExportFormCase {
            label: "cjs-computed-and-define-property",
            initial_files: &[(
                "src/cjs.js",
                "exports[\"f\"] = function(a) { return a; };\n",
            )],
            edit_path: "src/cjs.js",
            edit_content: "exports[\"f\"] = function(a, b) { return a + b; };\n",
        },
        ExportFormCase {
            label: "cjs-define-property",
            initial_files: &[(
                "src/cjs.js",
                "Object.defineProperty(exports, \"f\", { value: 1 });\n",
            )],
            edit_path: "src/cjs.js",
            edit_content: "Object.defineProperty(exports, \"f\", { value: \"two\" });\n",
        },
        ExportFormCase {
            label: "cjs-nested-module-exports",
            initial_files: &[(
                "src/cjs.js",
                "const f = module.exports = function(a) { return a; };\n",
            )],
            edit_path: "src/cjs.js",
            edit_content: "const f = module.exports = function(a, b) { return a + b; };\n",
        },
        ExportFormCase {
            label: "regex-double-slash-in-inferred-body",
            initial_files: &[(
                "src/r.ts",
                "export function strip(s: string) { return s.replace(/^\\/\\//, \"\").length; }\n",
            )],
            edit_path: "src/r.ts",
            edit_content: "export function strip(s: string) { return s.replace(/^\\/\\//, \"\").split(\"\"); }\n",
        },
    ]);
}

#[test]
fn two_hop_type_change_through_unchanged_file_flags_incomplete() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "two-hop", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/t.ts"), "export interface T { a: number; }\n").unwrap();
    fs::write(
        root.join("src/mid.ts"),
        "import type { T } from \"./t\";\nexport type U = { t: T };\n",
    )
    .unwrap();
    fs::write(
        root.join("src/api.ts"),
        "import type { U } from \"./mid\";\nexport function f(u: U): number { return u.t.a; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { f } from \"./api\";\nconsole.log(f({ t: { a: 1 } }));\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(root.join("src/t.ts"), "export interface T { a: string; }\n").unwrap();
    fs::write(
        root.join("src/api.ts"),
        "import type { U } from \"./mid\";\n// touched\nexport function f(u: U): number { return u.t.a.length; }\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let incomplete = cd["incomplete"].as_array().expect("incomplete");
    assert!(
        incomplete
            .iter()
            .any(|item| item["file"] == "src/api.ts" && item["export_name"] == "f"),
        "two-hop type change must flag src/api.ts::f as incomplete: {cd}"
    );
}

#[test]
fn vue_svelte_and_astro_files_are_not_skipped_silently() {
    let cases = [
        (
            "src/Comp.vue",
            "<script lang=\"ts\">\nexport function helper(a: number): number { return a; }\n</script>\n<template><div>hi</div></template>\n",
            "<script lang=\"ts\">\nexport function helper(a: string): number { return a.length; }\n</script>\n<template><div>hi</div></template>\n",
        ),
        (
            "src/Widget.svelte",
            "<script lang=\"ts\">\nexport let count: number = 0;\n</script>\n<div>{count}</div>\n",
            "<script lang=\"ts\">\nexport let count: string = \"0\";\n</script>\n<div>{count}</div>\n",
        ),
        (
            "src/Page.astro",
            "---\nexport interface Props { title: string; }\n---\n<h1>{Astro.props.title}</h1>\n",
            "---\nexport interface Props { title: string; subtitle: string; }\n---\n<h1>{Astro.props.title}</h1>\n",
        ),
    ];

    for (rel, before, after) in cases {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name": "sfc-app", "version": "1.0.0", "type": "module"}"#,
        )
        .unwrap();
        fs::write(root.join(rel), before).unwrap();
        git(root, &["init", "-b", "main"]);
        commit_all(root, "base");

        fs::write(root.join(rel), after).unwrap();
        let json = run_brief(root);
        let cd = &json["deltas"]["contract_deltas"];
        assert!(
            !is_all_empty(cd),
            "{rel} must not be skipped silently: {cd}"
        );
    }
}

#[test]
fn gate_all_includes_contract_deltas() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string;\n  price: number;\n}\n\nexport function quoteRefund(booking: Booking, legs: number): number {\n  return booking.price * legs;\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();

    let root_arg = root.to_str().expect("root should be utf-8");
    let output = run_fallow_raw(&[
        "audit", "--brief", "--gate", "all", "--base", "HEAD", "--root", root_arg, "--format",
        "json", "--quiet",
    ]);
    assert_eq!(output.code, 0, "brief --gate all failed: {}", output.stderr);
    let json = parse_json(&output);
    let cd = &json["deltas"]["contract_deltas"];
    assert!(
        cd.is_object(),
        "--gate all must include deltas.contract_deltas: {}",
        json["deltas"]
    );
    assert_eq!(cd["changed"].as_array().unwrap().len(), 1, "{cd}");
}

#[test]
fn deleted_file_reports_consumers_still_importing_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "del-app", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/a.ts"),
        "export function f(): number { return 1; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { f } from \"./a\";\nconsole.log(f());\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::remove_file(root.join("src/a.ts")).unwrap();
    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let removed = cd["removed"].as_array().expect("removed");
    assert_eq!(removed.len(), 1, "{cd}");
    assert_eq!(removed[0]["export_name"], "f");
    assert_eq!(removed[0]["consumer_count"], 1, "{cd}");
    assert_eq!(removed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn formatting_only_union_quotes_and_member_separators_give_zero_changes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "fmt-app", "version": "1.0.0", "type": "module", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/types.ts"),
        "export type Mode = \"a\" | \"b\";\nexport interface Cfg {\n  host: string;\n  port: number;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import type { Mode, Cfg } from \"./types\";\nexport const m: Mode = \"a\";\nexport const c: Cfg = { host: \"h\", port: 1 };\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/types.ts"),
        "export type Mode =\n  | 'a'\n  | 'b';\nexport interface Cfg {\n  host: string,\n  port: number\n}\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    assert!(
        is_all_empty(cd),
        "formatting-only edits must give zero changes: {cd}"
    );
}

#[test]
fn consumers_in_diff_are_reported_separately() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::write(
        root.join("src/refund.ts"),
        "export interface Booking {\n  id: string;\n  price: number;\n}\n\nexport function quoteRefund(booking: Booking, legs: number): number {\n  return booking.price * legs;\n}\n\nexport function unrelated(x: number): number {\n  return x + 1;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("src/c1.ts"),
        "import { quoteRefund, type Booking } from \"./refund\";\n// stale caller also edited in working tree\nexport function runC1(b: Booking): number { return quoteRefund(b); }\n",
    )
    .unwrap();

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "{cd}");
    assert_eq!(changed[0]["consumer_count"], 2);
    assert_eq!(
        changed[0]["consumers"],
        serde_json::json!(["src/c2.ts", "src/c3.ts"])
    );
    assert_eq!(
        changed[0]["consumers_in_diff"],
        serde_json::json!(["src/c1.ts"])
    );
}

fn run_reexport_case(
    name: &str,
    files: &[(&str, &str)],
    edit_path: &str,
    edit_content: &str,
) -> serde_json::Value {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        format!(
            r#"{{"name": "{name}", "version": "1.0.0", "type": "module", "main": "src/index.ts"}}"#
        ),
    )
    .unwrap();
    for (rel, content) in files {
        fs::write(root.join(rel), content).unwrap();
    }
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    fs::write(root.join(edit_path), edit_content).unwrap();
    run_brief(root)
}

#[test]
fn star_reexport_switch_reports_consumers() {
    let json = run_reexport_case(
        "star-app",
        &[
            ("src/a.ts", "export function f(): number { return 1; }\n"),
            (
                "src/b.ts",
                "export function f(): string { return \"x\"; }\n",
            ),
            ("src/lib.ts", "export * from \"./a.ts\";\n"),
            (
                "src/index.ts",
                "import { f } from \"./lib.ts\";\nconsole.log(f());\n",
            ),
        ],
        "src/lib.ts",
        "export * from \"./b.ts\";\n",
    );
    let cd = &json["deltas"]["contract_deltas"];
    let added = cd["added"].as_array().expect("added");
    let removed = cd["removed"].as_array().expect("removed");
    assert_eq!(added.len(), 1, "star added: {cd}");
    assert_eq!(added[0]["consumer_count"], 1, "star added consumers: {cd}");
    assert_eq!(added[0]["consumers"], serde_json::json!(["src/index.ts"]));
    assert_eq!(removed.len(), 1, "star removed: {cd}");
    assert_eq!(
        removed[0]["consumer_count"], 1,
        "star removed consumers: {cd}"
    );
    assert_eq!(removed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn star_as_namespace_reexport_switch_reports_consumers() {
    let json = run_reexport_case(
        "star-ns",
        &[
            ("src/a.ts", "export function f(): number { return 1; }\n"),
            (
                "src/b.ts",
                "export function f(): string { return \"x\"; }\n",
            ),
            ("src/lib.ts", "export * as ns from \"./a.ts\";\n"),
            (
                "src/index.ts",
                "import { ns } from \"./lib.ts\";\nconsole.log(ns.f());\n",
            ),
        ],
        "src/lib.ts",
        "export * as ns from \"./b.ts\";\n",
    );
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "star-as-ns changed: {cd}");
    assert_eq!(
        changed[0]["consumer_count"], 1,
        "star-as-ns consumers: {cd}"
    );
    assert_eq!(changed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn type_star_reexport_switch_reports_consumers() {
    let json = run_reexport_case(
        "star-type",
        &[
            ("src/a.ts", "export type T = number;\n"),
            ("src/b.ts", "export type T = string;\n"),
            ("src/lib.ts", "export type * from \"./a.ts\";\n"),
            (
                "src/index.ts",
                "import type { T } from \"./lib.ts\";\nexport const x: T = 1 as T;\n",
            ),
        ],
        "src/lib.ts",
        "export type * from \"./b.ts\";\n",
    );
    let cd = &json["deltas"]["contract_deltas"];
    let added = cd["added"].as_array().expect("added");
    let removed = cd["removed"].as_array().expect("removed");
    assert_eq!(added.len(), 1, "type-star added: {cd}");
    assert_eq!(
        added[0]["consumer_count"], 1,
        "type-star added consumers: {cd}"
    );
    assert_eq!(added[0]["consumers"], serde_json::json!(["src/index.ts"]));
    assert_eq!(removed.len(), 1, "type-star removed: {cd}");
    assert_eq!(
        removed[0]["consumer_count"], 1,
        "type-star removed consumers: {cd}"
    );
    assert_eq!(removed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn two_barrel_star_chain_switch_reports_consumers() {
    let json = run_reexport_case(
        "star-chain",
        &[
            ("src/a.ts", "export function f(): number { return 1; }\n"),
            (
                "src/b.ts",
                "export function f(): string { return \"x\"; }\n",
            ),
            ("src/mid.ts", "export * from \"./a.ts\";\n"),
            ("src/lib.ts", "export * from \"./mid.ts\";\n"),
            (
                "src/index.ts",
                "import { f } from \"./lib.ts\";\nconsole.log(f());\n",
            ),
        ],
        "src/mid.ts",
        "export * from \"./b.ts\";\n",
    );
    let cd = &json["deltas"]["contract_deltas"];
    let added = cd["added"].as_array().expect("added");
    let removed = cd["removed"].as_array().expect("removed");
    assert_eq!(added.len(), 1, "chain added: {cd}");
    assert_eq!(added[0]["consumer_count"], 1, "chain added consumers: {cd}");
    assert_eq!(added[0]["consumers"], serde_json::json!(["src/index.ts"]));
    assert_eq!(removed.len(), 1, "chain removed: {cd}");
    assert_eq!(
        removed[0]["consumer_count"], 1,
        "chain removed consumers: {cd}"
    );
    assert_eq!(removed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn named_reexport_value_to_type_reports_consumers() {
    let json = run_reexport_case(
        "named-reexp",
        &[
            ("src/dep.ts", "export class x {}\n"),
            ("src/lib.ts", "export { x } from \"./dep.ts\";\n"),
            (
                "src/index.ts",
                "import { x } from \"./lib.ts\";\nconsole.log(new x());\n",
            ),
        ],
        "src/lib.ts",
        "export type { x } from \"./dep.ts\";\n",
    );
    let cd = &json["deltas"]["contract_deltas"];
    let changed = cd["changed"].as_array().expect("changed");
    assert_eq!(changed.len(), 1, "named re-export changed: {cd}");
    assert_eq!(changed[0]["export_name"], "x");
    assert_eq!(
        changed[0]["consumer_count"], 1,
        "named re-export consumers: {cd}"
    );
    assert_eq!(changed[0]["consumers"], serde_json::json!(["src/index.ts"]));
}

#[test]
fn clean_working_tree_brief_still_emits_empty_contract_deltas() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    let json = run_brief(root);
    let cd = &json["deltas"]["contract_deltas"];
    assert!(
        cd.is_object(),
        "clean working tree brief with base must still emit deltas.contract_deltas: {}",
        json["deltas"]
    );
    assert!(
        is_all_empty(cd),
        "clean working tree must have 4 empty arrays: {cd}"
    );
}

/// A change can commit a link to a file outside the project. The brief must
/// not show the content of that file, and it must not report the module as
/// unchanged or deleted.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_project_is_incomplete_and_shows_no_content() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("project");
    write_refund_repo(&root);
    git(&root, &["init", "-b", "main"]);
    commit_all(&root, "base");

    fs::write(
        tmp.path().join("private.ts"),
        "export type PrivateKind = \"hidden-value\";\n",
    )
    .unwrap();
    for name in ["src/added.ts", "src/refund.ts"] {
        let _ = fs::remove_file(root.join(name));
        std::os::unix::fs::symlink("../../private.ts", root.join(name)).unwrap();
    }
    // A link to a directory of the project does not delete the module.
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(root.join("lib/part.ts"), "export const part = 1;\n").unwrap();
    fs::remove_file(root.join("src/c3.ts")).unwrap();
    std::os::unix::fs::symlink("../lib", root.join("src/c3.ts")).unwrap();
    commit_all(&root, "links");

    let run = |mode: &str| {
        let root = root.to_str().unwrap();
        let output = run_fallow_raw(&[
            "audit", mode, "--base", "HEAD~1", "--root", root, "--format", "json", "--quiet",
        ]);
        for text in [&output.stdout, &output.stderr] {
            assert!(!text.contains("PrivateKind"), "{mode}: {text}");
            assert!(!text.contains("hidden-value"), "{mode}: {text}");
        }
        output
    };
    let guide = run("--walkthrough-guide");
    let guide_deltas = &parse_json(&guide)["digest"]["deltas"]["contract_deltas"];
    let output = run("--brief");
    let json = parse_json(&output);
    let deltas = &json["deltas"]["contract_deltas"];
    assert_eq!(deltas, guide_deltas);
    for (kind, count) in [("added", 1), ("changed", 0), ("removed", 0)] {
        assert_eq!(deltas[kind].as_array().unwrap().len(), count, "{deltas}");
    }
    assert_eq!(deltas["added"][0]["export_name"], "part", "{deltas}");
    let files: Vec<&str> = deltas["incomplete"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["file"].as_str().unwrap())
        .collect();
    assert_eq!(
        files,
        ["src/added.ts", "src/c3.ts", "src/refund.ts"],
        "{deltas}"
    );
}

/// The change deletes a module when it puts a directory in its place.
#[test]
fn a_module_replaced_by_a_directory_reports_its_removed_exports() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_refund_repo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    fs::remove_file(root.join("src/refund.ts")).unwrap();
    fs::create_dir(root.join("src/refund.ts")).unwrap();
    fs::write(
        root.join("src/refund.ts/part.ts"),
        "export const part = 1;\n",
    )
    .unwrap();

    let json = run_brief(root);
    let deltas = &json["deltas"]["contract_deltas"];
    let removed: Vec<&str> = deltas["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["export_name"].as_str().unwrap())
        .collect();
    assert_eq!(removed, ["Booking", "quoteRefund", "unrelated"], "{deltas}");
    assert_eq!(
        deltas["incomplete"].as_array().unwrap().len(),
        0,
        "{deltas}"
    );
}
