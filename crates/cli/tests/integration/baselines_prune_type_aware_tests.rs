//! `fallow baselines prune` with type-aware analysis (issue #6345).
//!
//! Prune must run type-aware analysis for `--type-aware`, and it must judge a
//! file that a filtered save recorded in another semantic identity.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{CommandOutput, parse_json, run_fallow_raw_with_type_aware_sidecar};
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
    let dir = project(r#"{"entry":["src/entry.ts"],"baselines":{"deadCode":"dead.json"}}"#);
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
            "baselines",
            "prune",
            "--only",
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
            "baselines",
            "prune",
            "--only",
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
        "fallow baselines prune --type-aware --only dead-code --dead-code-baseline dead.json",
        "{json}"
    );
}

#[test]
fn prune_judges_an_issue_type_filtered_baseline_under_type_aware_config() {
    let dir = project(
        r#"{"entry":["src/entry.ts"],"typeAware":{"enabled":true},"baselines":{"deadCode":"files.json"}}"#,
    );
    write(dir.path(), "src/orphan.ts", "export const z = 1;\n");
    let target = dir.path().join("files.json");
    let save = run(
        &dir,
        &[
            "dead-code",
            "--unused-files",
            "--save-baseline",
            target.to_str().unwrap(),
        ],
    );
    assert!(dir.path().join("files.json").is_file(), "{}", save.stderr);
    std::fs::remove_file(dir.path().join("src/orphan.ts")).unwrap();

    let pruned = run(
        &dir,
        &[
            "baselines",
            "prune",
            "--only",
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
