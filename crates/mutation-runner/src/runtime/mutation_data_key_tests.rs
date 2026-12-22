//! The result cache key of a test file holds each JSON file that the test
//! file or a module that it reaches imports, and no other JSON file.

use std::fs;
use std::path::Path;

use super::mutation::plan_for;
use super::mutation_cache::key_files;
use crate::AnalysisOptions;
use crate::mutation::result_cache::ResultCache;
use crate::mutation::{MutationRunOptions, MutationRunScope};

const TEST_FILE: &str = "src/math.test.ts";

fn project(root: &Path) {
    for (path, text) in [
        (
            "package.json",
            r#"{"name":"data","private":true,"type":"module","devDependencies":{"vitest":"^4.1.0"}}"#,
        ),
        (
            "src/math.ts",
            "import table from \"./table.json\";\n\nexport const add = (left: number, right: number): number => left + right + table.offset;\n",
        ),
        ("src/table.json", r#"{"offset":0}"#),
        (
            TEST_FILE,
            "import { expect, test } from \"vitest\";\nimport { add } from \"./math\";\nimport cases from \"./fixtures/cases.json\" with { type: \"json\" };\n\ntest(\"adds\", () => {\n  expect(add(cases.left, cases.right)).toBe(cases.sum);\n});\n",
        ),
        ("src/fixtures/cases.json", r#"{"left":1,"right":2,"sum":3}"#),
        (
            "src/fixtures/unused.json",
            r#"{"note":"no module imports this file"}"#,
        ),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("dir");
        fs::write(file, text).expect("write");
    }
}

/// The key part of the test file, from a new plan of the current files.
fn test_key(root: &Path) -> String {
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::All,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&options, |_, _| Ok(())).expect("plan");
    let files = key_files(&planned.plan, None, &[], planned.cache_key);
    ResultCache::keys_only(&root.join(".fallow/mutation"), root, "vitest", files)
        .test_file_part(TEST_FILE)
}

fn write(root: &Path, path: &str, text: &str) {
    fs::write(root.join(path), text).expect("write");
}

#[test]
fn an_edit_of_an_imported_json_file_changes_the_key() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    project(&root);
    let before = test_key(&root);
    write(&root, "src/fixtures/cases.json", r#"{"broken":true}"#);
    assert_ne!(
        test_key(&root),
        before,
        "the test file imports the JSON fixture"
    );
    let before = test_key(&root);
    write(&root, "src/table.json", r#"{"offset":1}"#);
    assert_ne!(
        test_key(&root),
        before,
        "a module that the test file reaches imports the JSON table"
    );
}

#[test]
fn an_edit_of_an_unrelated_json_file_keeps_the_key() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    project(&root);
    let before = test_key(&root);
    write(&root, "src/fixtures/unused.json", r#"{"note":"changed"}"#);
    assert_eq!(test_key(&root), before, "no module imports the file");
}
