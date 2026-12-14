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

/// `scaled` keeps its behavior, but its base body reads `FACTOR`, which the
/// head file no longer declares. The base body then throws in the head file
/// only, so its result says nothing about the base revision. The test catches
/// the throw, so the mutant survives and the witness search replays it.
/// `sign` changes only for a negative input, and the tests pass it last, as
/// the fourth recorded input.
const SCALE_BASE: &str = "const FACTOR = 2;\n\nexport function scaled(n: number): number {\n  return n * FACTOR;\n}\n\nexport function sign(n: number): number {\n  return n > 0 ? 1 : 0;\n}\n";
const SCALE_HEAD: &str = "export function scaled(n: number): number {\n  return n * 2;\n}\n\nexport function sign(n: number): number {\n  return n > 0 ? 1 : n < 0 ? -1 : 0;\n}\n";
const SCALE_TESTS: &str = "import { expect, test } from \"vitest\";\nimport { scaled, sign } from \"../src/scale\";\n\ntest(\"scaled runs\", () => {\n  try {\n    scaled(2);\n  } catch {}\n  expect(1).toBe(1);\n});\n\ntest(\"sign runs\", () => {\n  for (const n of [1, 2, 3, -1]) sign(n);\n  expect(1).toBe(1);\n});\n";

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
    run_with(root, base, false)
}

fn run_with(root: &Path, base: &str, divergences: bool) -> MutationRevertedChanges {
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
        divergences,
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
    fs::write(root.join("src/scale.ts"), SCALE_BASE).expect("write");
    fs::write(root.join("test/math.test.ts"), TESTS).expect("write");
    fs::write(root.join("test/scale.test.ts"), SCALE_TESTS).expect("write");
    let base = commit(&root, "base");
    fs::write(root.join("src/math.ts"), HEAD_SOURCE).expect("write");
    fs::write(root.join("src/scale.ts"), SCALE_HEAD).expect("write");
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
            (Some("scaled"), MutationRevertOutcome::Survived),
            (Some("sign"), MutationRevertOutcome::Unprotected),
        ],
        "{section:#?}"
    );
    assert!(section.skipped.is_empty(), "{:#?}", section.skipped);
    assert_eq!(section.note, None);
    assert_eq!(section.counts.total, 6);

    assert_eq!(
        run(&root, &base),
        section,
        "a repeat run gives the same section"
    );
    assert!(
        section.changes.iter().all(|change| change.replay.is_none()),
        "a run without --divergences has no replay: {section:#?}"
    );
}

/// A function name, its divergences as (export, base value, head value), and
/// the replayed and unstable input counts.
type ChangeFacts<'a> = (Option<&'a str>, Vec<(&'a str, String, String)>, u32, u32);

/// Each change replays its recorded inputs on both bodies, also a change
/// that a test detects. Only a different stable result is a divergence.
#[test]
fn divergences_list_each_recorded_input_with_another_result_on_the_base_body() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);
    fs::write(root.join("src/math.ts"), BASE_SOURCE).expect("write");
    fs::write(root.join("src/scale.ts"), SCALE_BASE).expect("write");
    fs::write(root.join("test/math.test.ts"), TESTS).expect("write");
    fs::write(root.join("test/scale.test.ts"), SCALE_TESTS).expect("write");
    let base = commit(&root, "base");
    fs::write(root.join("src/math.ts"), HEAD_SOURCE).expect("write");
    fs::write(root.join("src/scale.ts"), SCALE_HEAD).expect("write");
    commit(&root, "head");

    let section = run_with(&root, &base, true);
    let facts: Vec<ChangeFacts<'_>> = section
        .changes
        .iter()
        .map(|change| {
            let replay = change.replay.as_ref().expect("each change has a replay");
            let divergences = replay
                .divergences
                .iter()
                .map(|divergence| {
                    assert!(!divergence.input_id.is_empty());
                    (
                        divergence.export.as_str(),
                        divergence.base.value.to_string(),
                        divergence.head.value.to_string(),
                    )
                })
                .collect();
            (
                change.function.as_deref(),
                divergences,
                replay.inputs_replayed,
                replay.inputs_unstable,
            )
        })
        .collect();
    assert_eq!(
        facts,
        vec![
            (
                Some("add"),
                vec![("add", "-1".to_owned(), "5".to_owned())],
                1,
                0
            ),
            (Some("isPositive"), Vec::new(), 1, 0),
            (
                Some("double"),
                vec![("double", "4".to_owned(), "6".to_owned())],
                1,
                0
            ),
            (Some("clamp"), Vec::new(), 1, 0),
            (Some("scaled"), Vec::new(), 1, 1),
            (
                Some("sign"),
                vec![("sign", "0".to_owned(), "-1".to_owned())],
                4,
                0
            ),
        ],
        "{section:#?}"
    );

    let first = serde_json::to_string(&section).expect("serialize");
    let again = serde_json::to_string(&run_with(&root, &base, true)).expect("serialize");
    assert_eq!(first, again, "a repeat run gives the same bytes");
}

#[test]
fn divergences_need_recorded_values_and_the_reverted_change_operator() {
    let dir = tempfile::tempdir().expect("tempdir");
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(dir.path().to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Changed {
            base: Some("HEAD".to_owned()),
        },
        operators: Some(vec![Operator::RevertedChange]),
        divergences: true,
        ..MutationRunOptions::default()
    };
    let error = run_mutation(&options).expect_err("the run refuses the options");
    assert!(
        error.message.contains("--record-args values"),
        "{}",
        error.message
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

#[test]
fn a_plan_refuses_divergences_because_it_runs_no_mutant() {
    let dir = tempfile::tempdir().expect("tempdir");
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(dir.path().to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        record_args: RecordArgsMode::Values,
        divergences: true,
        ..MutationRunOptions::default()
    };
    let error = crate::plan_mutation(&options).expect_err("the plan refuses the flag");
    assert!(error.message.contains("--divergences"), "{}", error.message);
}

#[test]
fn an_uncovered_reverted_change_does_not_free_a_place_under_the_limit() {
    use fallow_output::MutantStatus;

    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);
    let source = root.join("src/math.ts");
    fs::write(&source, "export function idle() { return 1; }\n").expect("base source");
    let base = commit(&root, "base");
    fs::write(
        source,
        "export function idle() { return 2; }\nexport function calculate(n: number) { return n * 2 + 1; }\n",
    )
    .expect("head source");
    fs::write(
        root.join("test/math.test.ts"),
        r#"import { expect, test } from "vitest";
import { calculate, idle } from "../src/math";

test("calculate", () => {
  expect(typeof idle).toBe("function");
  expect(calculate(3)).toBe(7);
});
"#,
    )
    .expect("test");
    commit(&root, "head");

    let report = run_mutation(&MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Changed { base: Some(base) },
        operators: Some(vec![Operator::ArithmeticOperator, Operator::RevertedChange]),
        max_mutants: Some(1),
        concurrency: Some(1),
        ..MutationRunOptions::default()
    })
    .expect("run");
    let statuses = report
        .mutants
        .iter()
        .map(|result| (result.location.operator.as_str(), result.status))
        .collect::<Vec<_>>();
    assert_eq!(
        statuses,
        [
            ("reverted-change", MutantStatus::NoCoverage),
            ("arithmetic-operator", MutantStatus::Killed),
            ("arithmetic-operator", MutantStatus::Pending),
        ]
    );
}
