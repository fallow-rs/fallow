//! The reach record of each test file holds the probes of its own module
//! loads and hooks, not the probes of each file of its dry-run share.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_output::MutationReachSelectionOutput;

use super::project::vitest_package;
use crate::mutation::{MutationRunOptions, MutationRunScope, ReachSelectionMode};
use crate::{AnalysisOptions, run_mutation};

const Y_SOURCE: &str = "export const y = (n: number): number => n * 2;\n";
const Z_SOURCE: &str =
    "export const z = (n: number): number => n * 3;\nexport const cleanup = (): number => 0;\n";

/// Each test file imports the barrel, so each one reaches `a.ts` and runs in
/// the dry run of a change of `a.ts`, in one share. Only `a.test.ts` enters
/// `a`. `y.test.ts` alone loads `y.ts`, and `z.test.ts` enters `cleanup` of
/// `z.ts` only in its last `afterAll` hook.
fn project(vitest: &Path) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    let test = |import: &str, body: &str| {
        format!("import {{ afterAll, expect, test }} from \"vitest\";\n{import}\n{body}\n")
    };
    let files = [
        (
            "package.json",
            r#"{"name":"per-file","private":true,"type":"module","devDependencies":{"vitest":"*"}}"#.to_owned(),
        ),
        (".gitignore", "node_modules\n".to_owned()),
        (
            "src/a.ts",
            "export const a = (n: number): number => (n > 0 ? n + 1 : n - 1);\n".to_owned(),
        ),
        ("src/b.ts", "export const b = (n: number): number => n * 4;\n".to_owned()),
        ("src/y.ts", Y_SOURCE.to_owned()),
        ("src/z.ts", Z_SOURCE.to_owned()),
        (
            "src/index.ts",
            "export * from \"./a\";\nexport * from \"./b\";\n".to_owned(),
        ),
        (
            "src/a.test.ts",
            test(
                "import { a } from \"./index\";",
                "test(\"a\", () => { expect(a(1)).toBe(2); });\nafterAll(() => {});",
            ),
        ),
        (
            "src/b.test.ts",
            test(
                "import { b } from \"./index\";",
                "test(\"b\", () => { expect(b(1)).toBe(4); });\nafterAll(() => {});",
            ),
        ),
        (
            "src/y.test.ts",
            test(
                "import { b } from \"./index\";\nimport { y } from \"./y\";",
                "test(\"y\", () => { expect(y(b(1))).toBe(8); });\nafterAll(() => {});",
            ),
        ),
        (
            "src/z.test.ts",
            test(
                "import { b } from \"./index\";\nimport { cleanup, z } from \"./z\";",
                "test(\"z\", () => { expect(z(b(1))).toBe(12); });\nafterAll(() => { expect(cleanup()).toBe(0); });",
            ),
        ),
    ];
    for (path, content) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(&target, content).expect("write");
    }
    fs::create_dir_all(root.join("node_modules")).expect("dir");
    std::os::unix::fs::symlink(vitest, root.join("node_modules/vitest")).expect("symlink");
    (dir, root)
}

/// A run of the mutants of `a.ts` with reach selection, which writes the
/// record of each test file that its dry run ran.
fn run(root: &Path) -> MutationReachSelectionOutput {
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/a.ts")]),
        allow_dirty: true,
        concurrency: Some(1),
        reach_selection: ReachSelectionMode::On,
        ..MutationRunOptions::default()
    };
    let report = run_mutation(&options).expect("the run completes");
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    assert!(!report.mutants.is_empty(), "the run has mutants");
    report
        .cache
        .and_then(|cache| cache.reach_selection)
        .expect("the report has a reach selection")
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_module_that_one_test_file_loads_is_not_loaded_by_the_other_files_of_its_share() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    let first = run(&root);
    assert_eq!(first.recorded, 4, "{first:#?}");
    // Module code of `y.ts` changes. Only `y.test.ts` loads `y.ts`.
    fs::write(
        root.join("src/y.ts"),
        format!("globalThis.loaded = true;\n{Y_SOURCE}"),
    )
    .expect("write");
    let second = run(&root);
    assert_eq!(
        second.dropped_files,
        names(&["src/b.test.ts", "src/z.test.ts"]),
        "{second:#?}"
    );
    assert_eq!(second.kept.get("changed-skeleton"), Some(&1), "{second:#?}");
}

#[test]
fn a_function_that_the_last_after_all_hook_enters_belongs_to_its_test_file() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    run(&root);
    fs::write(
        root.join("src/z.ts"),
        Z_SOURCE.replace("(): number => 0", "(): number => 0 * 1"),
    )
    .expect("write");
    let second = run(&root);
    assert!(
        !second.dropped_files.contains(&"src/z.test.ts".to_owned()),
        "z.test.ts entered `cleanup` in its `afterAll` hook: {second:#?}"
    );
    assert_eq!(
        second.kept.get("changed-entered-function"),
        Some(&1),
        "{second:#?}"
    );
}
