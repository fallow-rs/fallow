//! The `mutation.cacheKey` config key with a real Vitest run (issue #6946).

use std::path::{Path, PathBuf};

use fallow_output::{MutantResult, MutationReport, MutationSourceKey};

use super::e2e_tests::end_to_end::{companion_fixture, vitest_project};
use crate::mutation::{
    MutationRunOptions, MutationRunScope, ReachSelectionMode, ReachSelectionSource,
};
use crate::{AnalysisOptions, run_mutation};

const SOURCE: &str = "src/math.ts";
const ADD_TEST: &str = "test/math.test.ts";
const POSITIVE_TEST: &str = "test/positive.test.ts";
const SHARED_TEST: &str = "test/shared.test.ts";

/// The Vitest fixture with two test files that cover different functions of
/// one source file, and the config key `cacheKey`.
fn project(package: &Path, cache_key: &str) -> (tempfile::TempDir, PathBuf) {
    let (project, root) = vitest_project(package);
    write(
        &root,
        ".fallowrc.json",
        &format!(r#"{{"mutation":{{"cacheKey":"{cache_key}"}}}}"#),
    );
    write(
        &root,
        ADD_TEST,
        "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\n\ntest(\"adds\", () => {\n  expect(add(2, 3)).toBe(5);\n});\n",
    );
    write(
        &root,
        POSITIVE_TEST,
        "import { expect, test } from \"vitest\";\nimport { isPositive } from \"../src/math\";\n\ntest(\"positive\", () => {\n  expect(isPositive(5)).toBe(true);\n});\n",
    );
    (project, root)
}

fn write(root: &Path, path: &str, text: &str) {
    std::fs::write(root.join(path), text).expect("write");
}

/// Adds a comment line at the start of `path`.
fn add_comment(root: &Path, path: &str) {
    let text = std::fs::read_to_string(root.join(path)).expect("read");
    write(root, path, &format!("// A new comment.\n{text}"));
}

fn run(root: &Path) -> MutationReport {
    let report = run_mutation(&MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from(SOURCE)]),
        concurrency: Some(1),
        allow_dirty: true,
        reach_selection: ReachSelectionMode::On,
        reach_selection_source: ReachSelectionSource::Default,
        ..MutationRunOptions::default()
    })
    .expect("the run completes");
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    report
}

/// The covered mutants of `add` and `isPositive`: a mutant of the module
/// constant runs in each test file.
fn function_mutants(report: &MutationReport) -> Vec<&MutantResult> {
    let mutants: Vec<&MutantResult> = report
        .mutants
        .iter()
        .filter(|mutant| !mutant.covering_tests.is_empty() && !mutant.static_mutant)
        .collect();
    assert!(mutants.len() > 2, "{:#?}", report.mutants);
    mutants
}

fn lines(report: &MutationReport) -> Vec<(String, u32)> {
    let mut lines: Vec<(String, u32)> = report
        .mutants
        .iter()
        .map(|mutant| (mutant.location.mutant_id.clone(), mutant.location.line))
        .collect();
    lines.sort();
    lines
}

#[test]
fn a_comment_edit_of_a_source_file_runs_no_mutant_with_the_code_key() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = project(&package, "code");
    let first = run(&root);
    let cache = first.cache.as_ref().expect("the cache is on");
    assert!(cache.stored > 0, "{cache:#?}");
    assert_eq!(cache.source_key, Some(MutationSourceKey::Code));

    add_comment(&root, SOURCE);
    let second = run(&root);

    let edited = second.cache.as_ref().expect("the cache is on");
    assert_eq!((edited.hits, edited.stored), (cache.stored, 0));
    assert_eq!(edited.dry_run_misses, 0, "{edited:#?}");
    let moved: Vec<(String, u32)> = lines(&first)
        .into_iter()
        .map(|(id, line)| (id, line + 1))
        .collect();
    assert_eq!(lines(&second), moved, "the report has the new lines");

    add_comment(&root, ADD_TEST);
    let third = run(&root);
    for mutant in function_mutants(&third) {
        let covered_by_edit = mutant
            .covering_tests
            .iter()
            .any(|test| test.starts_with(ADD_TEST));
        assert_eq!(mutant.cached, !covered_by_edit, "{mutant:#?}");
    }
}

#[test]
fn a_comment_edit_of_a_source_file_runs_each_mutant_with_the_default_key() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = project(&package, "bytes");
    let first = run(&root);
    let cache = first.cache.as_ref().expect("the cache is on");
    assert!(cache.stored > 0, "{cache:#?}");
    assert_eq!(cache.source_key, None);

    add_comment(&root, SOURCE);
    let second = run(&root);

    let edited = second.cache.as_ref().expect("the cache is on");
    assert_eq!((edited.hits, edited.stored), (0, cache.stored));
}

/// A test can read the comments of a file that it imports as text, and a test
/// file outside the plan is still a test file.
#[test]
fn a_comment_edit_of_a_text_import_or_an_imported_test_file_runs_mutants_with_the_code_key() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = project(&package, "code");
    write(
        &root,
        SHARED_TEST,
        "import { expect, test } from \"vitest\";\n\nexport const sum = 5;\n\ntest(\"shared\", () => {\n  expect(sum).toBe(5);\n});\n",
    );
    write(
        &root,
        ADD_TEST,
        "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\nimport text from \"../src/math.ts?raw\";\nimport { sum } from \"./shared.test\";\n\ntest(\"adds\", () => {\n  expect(text).toContain(\"add\");\n  expect(add(2, 3)).toBe(sum);\n});\n",
    );
    let first = run(&root);
    let stored = first.cache.as_ref().expect("the cache is on").stored;
    assert!(stored > 0, "{:#?}", first.cache);

    add_comment(&root, SHARED_TEST);
    let second = run(&root);
    for mutant in function_mutants(&second) {
        let covered_by_importer = mutant
            .covering_tests
            .iter()
            .any(|test| test.starts_with(ADD_TEST));
        assert_eq!(mutant.cached, !covered_by_importer, "{mutant:#?}");
    }

    add_comment(&root, SOURCE);
    let third = run(&root);
    let edited = third.cache.as_ref().expect("the cache is on");
    assert_eq!((edited.hits, edited.stored), (0, stored));
    assert_eq!((edited.dry_run_hits, edited.dry_run_misses), (0, 2));
}
