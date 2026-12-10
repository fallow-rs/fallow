#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow audit --brief` compares public signatures for each published entry
//! point and reports signature coverage in JSON and human output (#6094).

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw_with_type_aware_sidecar};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// Build the monorepo fixture: `@fix/core` has a TypeScript project, while
/// `@fix/tool` has an entry point and a JS `bin` script outside every tsconfig.
fn write_monorepo_fixture(root: &Path, change_tool_main: bool) {
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name": "fixture-root", "private": true, "workspaces": ["packages/*"]}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true}, "include": ["packages/core/src/**/*.ts"]}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"publicPackages": ["@fix/*"], "typeAware": {"enabled": true}}"#,
            ),
            (
                "packages/core/package.json",
                r#"{"name": "@fix/core", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
            ),
            (
                "packages/core/src/index.ts",
                "export function createClient(url: string): string { return url; }\n",
            ),
            (
                "packages/tool/package.json",
                r#"{"name": "@fix/tool", "version": "1.0.0", "exports": {".": "./src/main.ts"}, "bin": {"fix-tool": "./bin/cli.js"}}"#,
            ),
            (
                "packages/tool/src/main.ts",
                "export function run(arg: string): number { return arg.length; }\n",
            ),
            ("packages/tool/bin/cli.js", "console.log('tool');\n"),
        ],
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "packages/core/src/index.ts",
            "export function createClient(url: string, retries?: number): string { return `${url}:${retries ?? 0}`; }\n",
        )],
    );
    if change_tool_main {
        write_files(
            root,
            &[(
                "packages/tool/src/main.ts",
                "export function run(arg: string, verbose?: boolean): number { return verbose ? arg.length : 0; }\n",
            )],
        );
    }
    commit_all(root, "change");
}

fn run_audit_brief_json(root: &Path, extra: &[&str]) -> serde_json::Value {
    let root_arg = root.to_str().expect("root should be utf-8");
    let mut args = vec![
        "audit", "--root", root_arg, "--base", "main", "--brief", "--format", "json", "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw_with_type_aware_sidecar(&args);
    assert!(
        output.code <= 1,
        "brief audit failed: stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    parse_json(&output)
}

fn run_audit_brief_human(root: &Path, extra: &[&str]) -> crate::common::CommandOutput {
    let root_arg = root.to_str().expect("root should be utf-8");
    let mut args = vec!["audit", "--root", root_arg, "--base", "main", "--brief"];
    args.extend_from_slice(extra);
    let output = run_fallow_raw_with_type_aware_sidecar(&args);
    assert!(
        output.code <= 1,
        "human brief audit failed: stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    output
}

#[test]
fn entry_point_comparison_reports_changed_skipped_out_of_scope_and_cache_parity() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_monorepo_fixture(root, true);

    let cold = run_audit_brief_json(root, &[]);
    let deltas = &cold["deltas"];
    assert_eq!(
        deltas["public_api_changed"],
        serde_json::json!(["packages/core/src/index.ts::createClient"]),
        "only the compared entry point reports a signature change: {cold}"
    );
    let coverage = &deltas["public_api_signature_coverage"];
    assert_eq!(
        coverage["entry_points_compared"],
        serde_json::json!(["packages/core/src/index.ts"]),
        "core entry point is compared: {cold}"
    );
    assert_eq!(
        coverage["entry_points_skipped"],
        serde_json::json!([{
            "entry_point": "packages/tool/src/main.ts",
            "base": "unknown-entry-point",
            "head": "unknown-entry-point"
        }]),
        "tool entry point is skipped with unknown-entry-point: {cold}"
    );
    assert_eq!(
        coverage["entry_points_out_of_scope"],
        serde_json::json!(["packages/tool/bin/cli.js"]),
        "JS-only bin script is out of scope: {cold}"
    );

    // A second run reads the cached base snapshot and gives the same deltas.
    let warm = run_audit_brief_json(root, &[]);
    assert_eq!(
        warm["deltas"], cold["deltas"],
        "warm base cache must keep identical deltas"
    );

    // The human brief names the touched skipped entry point and omits the bin script.
    let human = run_audit_brief_human(root, &[]);
    assert!(
        human
            .stderr
            .contains("public API signatures not compared: 1 entry point (type-aware)"),
        "human brief must print the skipped header: {}",
        human.stderr
    );
    assert!(
        human
            .stderr
            .contains("skipped packages/tool/src/main.ts (in no TypeScript project)"),
        "human brief must name the touched skipped entry point: {}",
        human.stderr
    );
    assert!(
        !human.stderr.contains("packages/tool/bin/cli.js"),
        "human brief must not print out-of-scope bin scripts: {}",
        human.stderr
    );

    // The human walkthrough prints the same coverage block.
    let walkthrough = run_fallow_raw_with_type_aware_sidecar(&[
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "main",
        "--walkthrough",
    ]);
    assert!(
        walkthrough.code <= 1,
        "walkthrough failed: stdout: {}\nstderr: {}",
        walkthrough.stdout,
        walkthrough.stderr
    );
    assert!(
        walkthrough
            .stdout
            .contains("skipped packages/tool/src/main.ts (in no TypeScript project)"),
        "walkthrough must print the skipped entry point block: {}",
        walkthrough.stdout
    );
}

#[test]
fn untouched_skipped_entry_point_collapses_into_count_line_in_human_brief() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_monorepo_fixture(root, false);

    let json = run_audit_brief_json(root, &["--no-cache"]);
    assert_eq!(
        json["deltas"]["public_api_signature_coverage"]["entry_points_skipped"],
        serde_json::json!([{
            "entry_point": "packages/tool/src/main.ts",
            "base": "unknown-entry-point",
            "head": "unknown-entry-point"
        }])
    );

    let human = run_audit_brief_human(root, &["--no-cache"]);
    assert!(
        human
            .stderr
            .contains("public API signatures not compared: 1 entry point (type-aware)"),
        "human brief must print the skipped count header: {}",
        human.stderr
    );
    assert!(
        human
            .stderr
            .contains("1 that this change does not touch (see --format json)"),
        "human brief must collapse untouched skipped entry points: {}",
        human.stderr
    );
    assert!(
        !human.stderr.contains("skipped packages/tool/src/main.ts"),
        "human brief must not name an untouched skipped entry point: {}",
        human.stderr
    );
}

#[test]
fn complete_entry_points_list_both_compared_and_omit_skipped() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name": "fixture-root", "private": true, "workspaces": ["packages/*"]}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true}, "include": ["packages/*/src/**/*.ts"]}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"publicPackages": ["@fix/*"], "typeAware": {"enabled": true}}"#,
            ),
            (
                "packages/core/package.json",
                r#"{"name": "@fix/core", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
            ),
            (
                "packages/core/src/index.ts",
                "export function createClient(url: string): string { return url; }\n",
            ),
            (
                "packages/util/package.json",
                r#"{"name": "@fix/util", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
            ),
            (
                "packages/util/src/index.ts",
                "export function format(v: string): string { return v; }\n",
            ),
        ],
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "packages/core/src/index.ts",
            "export function createClient(url: string): string { return url.trim(); }\n",
        )],
    );
    commit_all(root, "change");

    let json = run_audit_brief_json(root, &["--no-cache"]);
    let coverage = &json["deltas"]["public_api_signature_coverage"];
    assert_eq!(
        coverage["entry_points_compared"],
        serde_json::json!(["packages/core/src/index.ts", "packages/util/src/index.ts"]),
        "both entry points are compared: {json}"
    );
    assert!(
        coverage.get("entry_points_skipped").is_none(),
        "empty skipped list is omitted: {json}"
    );
    assert!(
        coverage.get("entry_points_out_of_scope").is_none(),
        "empty out-of-scope list is omitted: {json}"
    );
    assert!(
        json["deltas"].get("public_api_changed").is_none(),
        "body-only edit changes no signature: {json}"
    );

    let human = run_audit_brief_human(root, &["--no-cache"]);
    assert!(
        !human.stderr.contains("public API signatures not compared"),
        "human brief prints nothing when every entry point is compared: {}",
        human.stderr
    );
}

#[test]
fn wildcard_subpath_export_reports_wildcard_subpath_skip_reason() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name": "wild-lib", "version": "1.0.0", "exports": {".": "./src/index.ts", "./*": "./src/*.ts"}}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*.ts"]}"#,
            ),
            (".fallowrc.json", r#"{"typeAware": {"enabled": true}}"#),
            (
                "src/index.ts",
                "export function greet(name: string): string { return name; }\n",
            ),
        ],
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "src/index.ts",
            "export function greet(name: string, loud?: boolean): string { return loud ? name.toUpperCase() : name; }\n",
        )],
    );
    commit_all(root, "change");

    let json = run_audit_brief_json(root, &["--no-cache"]);
    assert_eq!(
        json["deltas"]["public_api_changed"],
        serde_json::json!(["src/index.ts::greet"])
    );
    assert_eq!(
        json["deltas"]["public_api_signature_coverage"],
        serde_json::json!({
            "entry_points_compared": ["src/index.ts"],
            "entry_points_skipped": [{
                "entry_point": "src/*.ts",
                "base": "wildcard-subpath",
                "head": "wildcard-subpath"
            }]
        })
    );
}

#[test]
fn degraded_base_companion_run_is_not_cached_for_later_warm_audits() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name": "cache-recovery", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*.ts"]}"#,
            ),
            (".fallowrc.json", r#"{"typeAware": {"enabled": true}}"#),
            (
                "src/index.ts",
                "export function greet(name: string): string { return name; }\n",
            ),
        ],
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "src/index.ts",
            "export function greet(name: string, loud?: boolean): string { return loud ? name.toUpperCase() : name; }\n",
        )],
    );
    commit_all(root, "change");

    // Simulate a transient companion outage on the first run by pointing at a
    // missing companion binary under default best-effort degradation.
    let root_arg = root.to_str().expect("root should be utf-8");
    let missing_bin = root.join("missing-companion-binary");
    let degraded = crate::common::run_fallow_raw_with_env(
        &[
            "audit", "--root", root_arg, "--base", "main", "--brief", "--format", "json", "--quiet",
        ],
        &[(
            "FALLOW_TYPE_AWARE_BIN",
            missing_bin.to_str().expect("utf-8 path"),
        )],
    );
    assert_eq!(
        degraded.code, 0,
        "best-effort audit should succeed on companion outage: stderr={}",
        degraded.stderr
    );
    let degraded_json = parse_json(&degraded);
    assert!(degraded_json["deltas"].get("public_api_changed").is_none());

    // A later run with a working companion and cache enabled must recompute the
    // base snapshot and report the signature change.
    let recovered = run_audit_brief_json(root, &[]);
    assert_eq!(
        recovered["deltas"]["public_api_changed"],
        serde_json::json!(["src/index.ts::greet"]),
        "restored companion must not reuse a degraded base snapshot: {recovered}"
    );
    assert_eq!(
        recovered["deltas"]["public_api_signature_coverage"],
        serde_json::json!({
            "entry_points_compared": ["src/index.ts"]
        })
    );
}
