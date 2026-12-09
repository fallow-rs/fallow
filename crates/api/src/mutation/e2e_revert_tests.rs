//! The `reverted-change` operator with a real runner: each changed function
//! of a branch runs with its body at the base ref.

use std::fs;
use std::path::Path;

use fallow_engine::git_fixture::fixture_git as git;
use fallow_engine::mutation::Operator;
use fallow_output::{MutationRevertOutcome, MutationRevertedChanges};

use super::e2e_tests::end_to_end::{companion_fixture, vitest_project};
use crate::mutation::{MutationRunOptions, MutationRunScope, RecordArgsMode};
use crate::{AnalysisOptions, run_mutation};

const BASE_SOURCE: &str = "export function add(a: number, b: number): number {\n  return a - b;\n}\n\nexport function isPositive(n: number): boolean {\n  return n > 0;\n}\n\nexport function double(n: number): number {\n  return n * 2;\n}\n\nexport function clamp(n: number): number {\n  if (n > 10) return 10;\n  return n;\n}\n\nexport const LIMIT = 5 + 5;\n";

/// `add` fixes a defect that a test checks, `isPositive` is a refactor,
/// `double` changes behavior that no test checks, and `clamp` loses a guard
/// (a change with removed lines only).
const HEAD_SOURCE: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function isPositive(n: number): boolean {\n  return 0 < n;\n}\n\nexport function double(n: number): number {\n  return n * 3;\n}\n\nexport function clamp(n: number): number {\n  return n;\n}\n\nexport const LIMIT = 5 + 5;\n";

const TESTS: &str = "import { expect, test } from \"vitest\";\nimport { LIMIT, add, clamp, double, isPositive } from \"../src/math\";\n\ntest(\"adds\", () => {\n  expect(add(2, 3)).toBe(5);\n});\n\ntest(\"limit\", () => {\n  expect(LIMIT).toBe(10);\n});\n\ntest(\"positive\", () => {\n  expect(isPositive(5)).toBe(true);\n});\n\ntest(\"double runs\", () => {\n  double(2);\n  expect(1).toBe(1);\n});\n\ntest(\"clamp keeps a small value\", () => {\n  expect(clamp(3)).toBe(3);\n});\n";

fn commit(root: &Path, message: &str) -> String {
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", message]);
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .expect("git rev-parse");
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

fn run(root: &Path, base: &str) -> MutationRevertedChanges {
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Changed {
            base: Some(base.to_owned()),
        },
        concurrency: Some(1),
        operators: Some(vec![Operator::RevertedChange]),
        record_args: RecordArgsMode::Values,
        ..MutationRunOptions::default()
    };
    let report = run_mutation(&options).expect("the run completes");
    assert_eq!(
        report.summary.counts.total, 0,
        "the summary leaves the reverted-change mutants out"
    );
    assert_eq!(report.summary.score, None);
    assert!(report.functions.is_empty(), "{:#?}", report.functions);
    report.reverted_changes.expect("the section")
}

#[test]
fn each_changed_function_runs_with_its_base_body() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);
    fs::write(root.join("src/math.ts"), BASE_SOURCE).expect("write");
    fs::write(root.join("test/math.test.ts"), TESTS).expect("write");
    let base = commit(&root, "base");
    fs::write(root.join("src/math.ts"), HEAD_SOURCE).expect("write");
    commit(&root, "head");

    let section = run(&root, &base);
    let outcomes: Vec<(Option<&str>, MutationRevertOutcome)> = section
        .changes
        .iter()
        .map(|change| (change.function.as_deref(), change.outcome))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (Some("add"), MutationRevertOutcome::Detected),
            (Some("isPositive"), MutationRevertOutcome::NoDifferenceFound),
            (Some("double"), MutationRevertOutcome::Unprotected),
            (Some("clamp"), MutationRevertOutcome::NoDifferenceFound),
        ],
        "{section:#?}"
    );
    assert!(section.skipped.is_empty(), "{:#?}", section.skipped);
    assert_eq!(section.note, None);
    assert_eq!(section.counts.total, 4);

    assert_eq!(
        run(&root, &base),
        section,
        "a repeat run gives the same section"
    );
}

#[test]
fn a_run_without_a_git_base_says_why_it_has_no_mutant() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::All,
        concurrency: Some(1),
        operators: Some(vec![Operator::RevertedChange]),
        ..MutationRunOptions::default()
    };
    let report = run_mutation(&options).expect("the run completes");
    let section = report.reverted_changes.expect("the section");
    assert!(section.changes.is_empty());
    assert!(
        section
            .note
            .as_deref()
            .is_some_and(|note| note.contains("git base ref")),
        "{section:#?}"
    );
}
