#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow project info --entry-weight --base <REF>` compares the eager closure of
//! each runtime entry with the base revision (#6285).

use std::fs;
use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// Base: `main -> a`. Head: `main -> b`, where `a` and `b` have the same
/// size, so the eager byte total does not change. A type-only import, an
/// `import()` and a worker never load eagerly.
fn commit_swap(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name": "swap", "main": "src/main.ts"}"#,
    );
    write(
        root,
        "src/main.ts",
        "import { a } from './a';\n\
         import type { Size } from './types';\n\
         export const size: Size = a;\n\
         void import('./lazy');\n\
         new Worker(new URL('./worker.ts', import.meta.url));\n",
    );
    write(root, "src/a.ts", "export const a = 1;\n");
    write(root, "src/b.ts", "export const b = 1;\n");
    write(root, "src/types.ts", "export type Size = number;\n");
    write(root, "src/lazy.ts", "export const lazy = 1;\n");
    write(root, "src/worker.ts", "export const work = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    let main = fs::read_to_string(root.join("src/main.ts")).unwrap();
    write(
        root,
        "src/main.ts",
        &main.replace("import { a } from './a'", "import { b as a } from './b'"),
    );
    commit_all(root, "swap");
}

fn list(root: &Path, extra: &[&str]) -> (Value, String) {
    let root_arg = root.to_str().unwrap();
    let mut args = vec![
        "project",
        "info",
        "--entry-weight",
        "--root",
        root_arg,
        "--base",
        "main",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    if extra.contains(&"json") {
        (parse_json(&output), output.stderr)
    } else {
        (Value::Null, output.stdout)
    }
}

fn paths(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap_or_else(|| panic!("expected a list: {list}"))
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect()
}

#[test]
fn an_equal_size_swap_reports_one_added_and_one_removed_module() {
    let tmp = TempDir::new().unwrap();
    commit_swap(tmp.path());
    let (json, _) = list(tmp.path(), &["--format", "json", "--quiet"]);
    let comparison = &json["entry_weight"]["base_comparison"];
    assert_eq!(comparison["base_ref"], "main");
    let entries = comparison["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{comparison}");
    let entry = &entries[0];
    assert_eq!(entry["selector"], "src/main.ts");
    assert_eq!(entry["status"], "measured");
    assert_eq!(entry["base_eager_modules"], 2);
    assert_eq!(entry["head_eager_modules"], 2);
    assert_eq!(paths(&entry["added_eager"]), ["src/b.ts"]);
    assert_eq!(paths(&entry["removed_eager"]), ["src/a.ts"]);
    assert_eq!(
        entry["added_eager"][0]["new_edge"]["importer"],
        "src/main.ts"
    );
}

#[test]
fn a_renamed_entry_is_one_row_and_a_new_entry_is_an_added_entry() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name": "rename", "main": "src/main.ts", "bin": {"tool": "src/tool.ts"}}"#,
    );
    write(
        root,
        "src/main.ts",
        "import { a } from './a';\nconsole.log(a);\n",
    );
    write(root, "src/a.ts", "export const a = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    git(root, &["mv", "src/main.ts", "src/index.ts"]);
    write(
        root,
        "package.json",
        r#"{"name": "rename", "main": "src/index.ts", "bin": {"tool": "src/tool.ts"}}"#,
    );
    write(
        root,
        "src/tool.ts",
        "import { a } from './a';\nconsole.log(a);\n",
    );
    commit_all(root, "rename");

    let (json, _) = list(root, &["--format", "json", "--quiet"]);
    let entries = json["entry_weight"]["base_comparison"]["entries"]
        .as_array()
        .unwrap();
    let rows: Vec<(&str, &str)> = entries
        .iter()
        .map(|entry| {
            (
                entry["selector"].as_str().unwrap(),
                entry["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [("src/index.ts", "measured"), ("src/tool.ts", "added_entry")]
    );
    assert_eq!(entries[0]["base_path"], "src/main.ts");
    assert_eq!(entries[0]["added_eager_count"], 0);
    assert_eq!(entries[0]["removed_eager_count"], 0);
}

#[test]
fn the_human_listing_shows_each_added_and_removed_module() {
    let tmp = TempDir::new().unwrap();
    commit_swap(tmp.path());
    let (_, stdout) = list(tmp.path(), &["--quiet"]);
    assert!(
        stdout.contains("src/main.ts: +1 / -1 eager (2 -> 2 eager modules, 1 edited)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("  + src/b.ts  via src/main.ts:1"),
        "{stdout}"
    );
    assert!(stdout.contains("  - src/a.ts"), "{stdout}");
}

#[test]
fn a_base_ref_that_git_cannot_resolve_exits_2() {
    let tmp = TempDir::new().unwrap();
    commit_swap(tmp.path());
    let root_arg = tmp.path().to_str().unwrap();
    let output = run_fallow_raw(&[
        "project",
        "info",
        "--entry-weight",
        "--root",
        root_arg,
        "--base",
        "no-such-ref",
        "--quiet",
    ]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
    assert!(output.stderr.contains("no-such-ref"), "{}", output.stderr);
}

fn rows(json: &Value) -> Vec<(String, String)> {
    json["entry_weight"]["base_comparison"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["selector"].as_str().unwrap().to_string(),
                entry["status"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn an_entry_is_matched_by_its_exact_path_only() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name": "drop", "main": "src/main.ts", "bin": {"tool": "src/tool.js"}}"#,
    );
    write(root, "src/main.ts", "export const main = 1;\n");
    write(root, "src/tool.js", "export const tool = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    // The new entry has the old entry path plus an extension. Without its
    // extension, its path is the old entry path, which must not match.
    git(root, &["rm", "-q", "src/tool.js"]);
    write(
        root,
        "package.json",
        r#"{"name": "drop", "main": "src/main.ts", "bin": {"tool": "src/tool.js.ts"}}"#,
    );
    write(
        root,
        "src/tool.js.ts",
        "export const shadow = 'a longer body so git sees no rename';\n",
    );
    commit_all(root, "replace the bin");

    let (json, _) = list(root, &["--format", "json", "--quiet"]);
    assert_eq!(
        rows(&json),
        [
            ("src/main.ts".to_string(), "measured".to_string()),
            ("src/tool.js".to_string(), "removed_entry".to_string()),
            ("src/tool.js.ts".to_string(), "added_entry".to_string()),
        ]
    );
}

#[test]
fn the_base_is_the_merge_base_of_the_ref_and_head() {
    let tmp = TempDir::new().unwrap();
    commit_swap(tmp.path());
    let root = tmp.path();
    // A commit on `main` after the fork is not part of the change.
    git(root, &["checkout", "main"]);
    write(
        root,
        "src/main.ts",
        "import { b } from './b';\nconsole.log(b);\n",
    );
    commit_all(root, "main moves on");
    git(root, &["checkout", "feature"]);

    let (json, _) = list(root, &["--format", "json", "--quiet"]);
    let entry = &json["entry_weight"]["base_comparison"]["entries"][0];
    assert_eq!(paths(&entry["added_eager"]), ["src/b.ts"]);
    assert_eq!(paths(&entry["removed_eager"]), ["src/a.ts"]);
}
