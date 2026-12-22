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
