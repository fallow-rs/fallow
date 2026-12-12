#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow audit --brief --critical-entry` compares the eager closure of each
//! selected entry on base and head (#6140).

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

/// Base: `main -> app -> old`. Head: `main -> app -> heavy -> deep`, plus a
/// type-only import, an `import()` and a worker that never load eagerly.
fn commit_fixture(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name": "critical", "main": "src/main.ts"}"#,
    );
    write(
        root,
        "src/main.ts",
        "import { app } from './app';\napp();\n",
    );
    write(
        root,
        "src/app.ts",
        "import { old } from './old';\nexport function app() { return old(); }\n",
    );
    write(root, "src/old.ts", "export const old = () => 1;\n");
    write(root, "src/types.ts", "export type Size = number;\n");
    write(root, "src/lazy.ts", "export const lazy = 1;\n");
    write(root, "src/worker.ts", "export const work = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write(
        root,
        "src/app.ts",
        "import { heavy } from './heavy';\n\
         import type { Size } from './types';\n\
         export function app(size: Size) {\n\
           void import('./lazy');\n\
           new Worker(new URL('./worker.ts', import.meta.url));\n\
           return heavy() + size;\n\
         }\n",
    );
    write(
        root,
        "src/heavy.ts",
        "import { deep } from './deep';\nexport const heavy = () => deep();\n",
    );
    write(root, "src/deep.ts", "export const deep = () => 2;\n");
    commit_all(root, "change");
}

fn brief(root: &Path, extra: &[&str]) -> Value {
    let root_arg = root.to_str().unwrap();
    let mut args = vec![
        "audit", "--root", root_arg, "--base", "main", "--brief", "--format", "json", "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    assert!(output.code <= 1, "stderr: {}", output.stderr);
    parse_json(&output)
}

fn paths(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap_or_else(|| panic!("expected a list: {list}"))
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect()
}

#[test]
fn the_brief_reports_the_modules_that_the_change_made_eager() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    commit_fixture(root);
    let flags = [
        "--critical-entry",
        "./src/main",
        "--critical-entry",
        "src/missing.ts",
    ];

    // The second run reads the base side from the snapshot cache.
    for run in ["fresh", "cached"] {
        let json = brief(root, &flags);
        let entries = json["critical_entries"]["entries"]
            .as_array()
            .unwrap_or_else(|| panic!("{run}: brief must carry critical_entries: {json}"));
        let main = &entries[0];
        assert_eq!(main["selector"], "src/main", "{run}");
        assert_eq!(main["status"], "measured", "{run}: {main}");
        assert_eq!(main["head_path"], "src/main.ts", "{run}");
        assert_eq!(main["base_eager_modules"], 3, "{run}: {main}");
        assert_eq!(main["head_eager_modules"], 4, "{run}: {main}");
        assert_eq!(
            paths(&main["added_eager"]),
            ["src/deep.ts", "src/heavy.ts"],
            "{run}: a type-only import, import() and a worker never load eagerly"
        );
        assert_eq!(paths(&main["removed_eager"]), ["src/old.ts"], "{run}");
        assert_eq!(paths(&main["changed_eager"]), ["src/app.ts"], "{run}");

        let deep = &main["added_eager"][0];
        assert_eq!(
            deep["witness"],
            serde_json::json!(["src/main.ts", "src/app.ts", "src/heavy.ts", "src/deep.ts"]),
            "{run}"
        );
        assert_eq!(
            deep["new_edge"],
            serde_json::json!({"importer": "src/app.ts", "line": 1, "target": "src/heavy.ts"}),
            "{run}: the import from a base-eager module brought the chain in"
        );

        assert_eq!(entries[1]["status"], "unresolved", "{run}");
        assert!(entries[1].get("added_eager").is_none(), "{run}");
    }
}

#[test]
fn a_brief_without_the_flag_has_no_section() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    commit_fixture(root);
    let json = brief(root, &[]);
    assert!(json.get("critical_entries").is_none(), "{json}");
}

#[test]
fn the_flag_needs_the_review_brief() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    commit_fixture(root);
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "main",
        "--critical-entry",
        "src/main.ts",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
    assert!(
        output
            .stdout
            .contains("--critical-entry needs the review brief"),
        "{}",
        output.stdout
    );
}

/// Commit `base`, then `head` on a branch. Each list holds `(path, text)`;
/// a `None` text deletes the file.
fn commit_change(root: &Path, base: &[(&str, &str)], head: &[(&str, Option<&str>)]) {
    for (path, text) in base {
        write(root, path, text);
    }
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    for (path, text) in head {
        match text {
            Some(text) => write(root, path, text),
            None => fs::remove_file(root.join(path)).unwrap(),
        }
    }
    commit_all(root, "change");
}

fn entry(json: &Value) -> &Value {
    &json["critical_entries"]["entries"][0]
}

#[test]
fn a_module_that_only_a_type_import_reaches_is_unreachable() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    commit_change(
        root,
        &[
            ("package.json", r#"{"name": "t", "main": "src/main.ts"}"#),
            (
                "src/main.ts",
                "import type { Size } from './types';\nexport const size: Size = 1;\n",
            ),
            ("src/types.ts", "export type Size = number;\n"),
            ("src/heavy.ts", "export const heavy = 1;\n"),
        ],
        &[(
            "src/types.ts",
            Some("import { heavy } from './heavy';\nexport type Size = typeof heavy;\n"),
        )],
    );
    let json = brief(root, &["--critical-entry", "src/types.ts"]);
    assert_eq!(entry(&json)["status"], "unreachable", "{json}");
}

#[test]
fn an_eager_glob_import_has_no_line() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    commit_change(
        root,
        &[
            ("package.json", r#"{"name": "g", "main": "src/main.ts"}"#),
            ("src/main.ts", "export const ready = true;\n"),
            ("src/views/a.ts", "export const a = 1;\n"),
        ],
        &[(
            "src/main.ts",
            Some(
                "export const ready = true;\n\
                 export const views = import.meta.glob('./views/*.ts', { eager: true });\n",
            ),
        )],
    );
    let json = brief(root, &["--critical-entry", "src/main.ts"]);
    let added = &entry(&json)["added_eager"];
    assert_eq!(paths(added), ["src/views/a.ts"], "{json}");
    let edge = &added[0]["new_edge"];
    assert_eq!(edge["importer"], "src/main.ts", "{json}");
    assert!(
        edge.get("line").is_none(),
        "a glob has no binding line: {edge}"
    );
}

#[test]
fn a_renamed_entry_compares_with_its_base_path() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let entry_text = "import { a } from './a';\n\
                      export function start(): number {\n\
                        return a() + 1;\n\
                      }\n";
    commit_change(
        root,
        &[
            ("package.json", r#"{"name": "r", "main": "src/main.ts"}"#),
            ("src/main.ts", entry_text),
            ("src/a.ts", "export const a = () => 1;\n"),
            ("src/b.ts", "export const b = () => 2;\n"),
        ],
        &[
            (
                "package.json",
                Some(r#"{"name": "r", "main": "src/start.ts"}"#),
            ),
            ("src/main.ts", None),
            ("src/start.ts", Some(entry_text)),
            (
                "src/a.ts",
                Some("import { b } from './b';\nexport const a = () => b();\n"),
            ),
        ],
    );
    let json = brief(root, &["--critical-entry", "src/start.ts"]);
    let row = entry(&json);
    assert_eq!(row["status"], "measured", "{json}");
    assert_eq!(row["base_path"], "src/main.ts", "{row}");
    assert_eq!(row["head_path"], "src/start.ts", "{row}");
    assert_eq!(paths(&row["added_eager"]), ["src/b.ts"], "{row}");
}
