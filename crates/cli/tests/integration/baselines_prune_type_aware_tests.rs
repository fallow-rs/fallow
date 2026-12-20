//! `fallow config baselines prune` with type-aware analysis (issue #6345).
//!
//! Prune must run type-aware analysis for `--type-aware`. It must repeat the
//! rule filters of a filtered save, because the filters select opt-in
//! rules and the semantic identity of the run.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{
    CommandOutput, copy_fixture, parse_json, run_fallow_raw_with_type_aware_sidecar,
};
use serde_json::Value;
use tempfile::TempDir;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn project(config: &str) -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro-6345","private":true,"type":"module"}"#,
    );
    write(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler","strict":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
    );
    write(root, ".fallowrc.json", config);
    write(
        root,
        "src/entry.ts",
        "import { used } from \"./lib\";\nconsole.log(used);\n",
    );
    write(
        root,
        "src/lib.ts",
        "export const used = 1;\nexport const a = 2;\nexport const b = 3;\n",
    );
    dir
}

fn run(dir: &TempDir, args: &[&str]) -> CommandOutput {
    let mut full = vec![
        "--root",
        dir.path().to_str().unwrap(),
        "--no-cache",
        "--quiet",
    ];
    full.extend_from_slice(args);
    run_fallow_raw_with_type_aware_sidecar(&full)
}

fn dead_code_file(json: &Value) -> &Value {
    json["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["kind"] == "dead-code")
        .unwrap_or_else(|| panic!("no dead-code file in {json}"))
}

#[test]
fn prune_type_aware_flag_prunes_a_type_aware_baseline() {
    let dir = project(r#"{"entry":["src/entry.ts"],"baselines":{"dead_code":"dead.json"}}"#);
    let target = dir.path().join("dead.json");
    let save = run(
        &dir,
        &[
            "dead-code",
            "--type-aware",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    assert!(dir.path().join("dead.json").is_file(), "{}", save.stderr);
    write(
        dir.path(),
        "src/lib.ts",
        "export const used = 1;\nexport const a = 2;\n",
    );

    let pruned = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--only-analyses",
            "dead-code",
            "--type-aware",
            "--check",
            "--format",
            "json",
        ],
    );
    let json = parse_json(&pruned);
    let file = dead_code_file(&json);
    assert_eq!(file["status"], "would-prune", "{json}");
    assert_eq!(
        file["removed"][0]["key"], "unused-export:src/lib.ts:b",
        "{json}"
    );

    let syntactic = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--only-analyses",
            "dead-code",
            "--check",
            "--format",
            "json",
        ],
    );
    assert_eq!(syntactic.code, 2, "{}", syntactic.stderr);
    let json = parse_json(&syntactic);
    assert_eq!(dead_code_file(&json)["status"], "refused", "{json}");
    assert_eq!(
        json["actions"][0]["command"],
        "fallow config baselines prune --type-aware --only-analyses dead-code --dead-code-baseline dead.json",
        "{json}"
    );
}

#[test]
fn prune_judges_an_rule_filtered_baseline_under_type_aware_config() {
    let dir = project(
        r#"{"entry":["src/entry.ts"],"typeAware":{"enabled":true},"baselines":{"dead_code":"files.json"}}"#,
    );
    write(dir.path(), "src/orphan.ts", "export const z = 1;\n");
    let target = dir.path().join("files.json");
    let save = run(
        &dir,
        &[
            "dead-code",
            "--only-rules=unused-file",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    assert!(dir.path().join("files.json").is_file(), "{}", save.stderr);
    std::fs::remove_file(dir.path().join("src/orphan.ts")).unwrap();

    let pruned = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--only-analyses",
            "dead-code",
            "--check",
            "--format",
            "json",
        ],
    );
    let json = parse_json(&pruned);
    let file = dead_code_file(&json);
    assert_eq!(file["status"], "would-prune", "{json}");
    assert_eq!(
        file["removed"][0]["key"], "unused-file:src/orphan.ts",
        "{json}"
    );
}

#[test]
fn prune_keeps_the_entries_of_an_opt_in_rule_that_the_save_filter_selected() {
    let dir = copy_fixture("test-only-exports");
    write(dir.path(), ".fallowrc.json", "{}");
    let target = dir.path().join("test-only.json");
    let save = run(
        &dir,
        &[
            "dead-code",
            "--no-type-aware",
            "--only-rules=test-only-export",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).expect(&save.stderr);
    assert!(
        !saved["dead_code"]["test_only_exports"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{saved}"
    );

    let pruned = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--no-type-aware",
            "--check",
            "--format",
            "json",
            "--dead-code-baseline",
            target.to_str().unwrap(),
        ],
    );
    let json = crate::common::parse_analysis(&pruned);
    assert_eq!(dead_code_file(&json)["status"], "unchanged", "{json}");
}

fn nest_project() -> TempDir {
    let dir = copy_fixture("scoped-used-class-members-ancestors-type-aware");
    write(
        dir.path(),
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler"},"include":["src/**/*.ts"]}"#,
    );
    dir
}

#[test]
fn prune_refuses_a_syntactic_file_in_a_type_aware_run_and_names_its_own_mode() {
    let dir = nest_project();
    let target = dir.path().join("syntactic.json");
    run(
        &dir,
        &[
            "dead-code",
            "--no-type-aware",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    let pruned = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--type-aware",
            "--check",
            "--format",
            "json",
            "--dead-code-baseline",
            target.to_str().unwrap(),
        ],
    );
    assert_eq!(pruned.code, 2, "{}", pruned.stderr);
    let json = parse_json(&pruned);
    assert_eq!(
        dead_code_file(&json)["reason_code"],
        "incompatible-identity",
        "{json}"
    );
    let command = json["actions"][0]["command"].as_str().unwrap();
    assert!(
        command
            .starts_with("fallow config baselines prune --no-type-aware --only-analyses dead-code"),
        "{json}"
    );
}

#[test]
fn prune_fails_when_the_required_type_aware_analysis_is_incomplete() {
    let dir = nest_project();
    let target = dir.path().join("type-aware.json");
    run(
        &dir,
        &[
            "dead-code",
            "--type-aware",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(
        saved["dead_code"]["analysis_identity"]["completeness"], "partial",
        "{saved}"
    );

    let pruned = run(
        &dir,
        &[
            "config",
            "baselines",
            "prune",
            "--type-aware",
            "--type-aware-require",
            "complete",
            "--check",
            "--format",
            "json",
            "--dead-code-baseline",
            target.to_str().unwrap(),
        ],
    );
    assert_eq!(pruned.code, 2, "{}", pruned.stderr);
    let json = parse_json(&pruned);
    assert_eq!(dead_code_file(&json)["status"], "error", "{json}");
}
