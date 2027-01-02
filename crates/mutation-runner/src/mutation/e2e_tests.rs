use std::fs;

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::mutation::{MutationRunOptions, MutationRunScope};
use crate::{AnalysisOptions, plan_mutation, run_mutation};

use fallow_engine::git_fixture::fixture_git as git;

fn commit_all(root: &Path) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);
}

fn options(root: &Path, scope: MutationRunScope) -> MutationRunOptions {
    MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope,
        concurrency: Some(1),
        ..MutationRunOptions::default()
    }
}

fn small_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"p","type":"module","main":"src/a.ts"}"#,
    )
    .expect("write");
    fs::create_dir_all(dir.path().join("src")).expect("dir");
    fs::write(
        dir.path().join("src/a.ts"),
        "export function add(a: number, b: number) { return a + b; }\n",
    )
    .expect("write");
    dir
}

#[test]
fn a_dirty_worktree_is_refused_before_the_plan_unless_allowed() {
    let project = small_project();
    commit_all(project.path());
    fs::write(
        project.path().join("src/a.ts"),
        "export const changed = 1;\n",
    )
    .expect("write");
    let error = run_mutation(&options(project.path(), MutationRunScope::All)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_DIRTY_WORKTREE")
    );
    assert!(error.message.contains("src/a.ts"), "{}", error.message);

    let mut allowed = options(project.path(), MutationRunScope::All);
    allowed.allow_dirty = true;
    let report = run_mutation(&allowed).expect("an allowed dirty run");
    assert!(report.worktree.checked);
    assert_eq!(report.worktree.dirty_at_start, vec!["src/a.ts"]);
    assert!(report.worktree.changed_paths.is_empty());
}

#[test]
fn a_root_outside_git_is_refused_unless_allowed() {
    let project = small_project();
    let error = run_mutation(&options(project.path(), MutationRunScope::All)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_NOT_A_REPOSITORY")
    );
}

#[test]
fn a_project_without_tests_reports_no_coverage_without_a_companion() {
    let project = small_project();
    commit_all(project.path());
    let report = run_mutation(&options(project.path(), MutationRunScope::All)).expect("run");
    assert!(report.no_test_files);
    assert!(
        report.runner.is_none(),
        "no companion starts without planned mutants"
    );
    assert!(report.summary.counts.total > 0);
    assert_eq!(
        report.summary.counts.no_coverage,
        report.summary.counts.total
    );
    assert_eq!(
        report.summary.score, None,
        "no mutant ran, so the score has no value"
    );
    assert_eq!(report.summary.coverage, Some(0.0));
}

/// A complete run that starts no test runner never reads the journal, so it
/// must not remove the interrupted journal of another scope.
#[test]
fn a_resume_without_a_test_run_keeps_the_journal_of_another_scope() {
    let project = small_project();
    let cache = project.path().join(".fallow");
    fs::create_dir_all(cache.join("mutation")).expect("dir");
    fs::write(cache.join(".gitignore"), "*\n").expect("write");
    let journal = cache.join("mutation/journal.jsonl");
    let text = "{\"journal_format\":1}\n{\"id\":\"m1\",\"key\":\"k1\",\"status\":\"killed\"}\n";
    fs::write(&journal, text).expect("write");
    commit_all(project.path());

    let mut resumed = options(project.path(), MutationRunScope::All);
    resumed.resume = true;
    let report = run_mutation(&resumed).expect("run");
    assert!(report.runner.is_none());
    assert_eq!(
        report.completion.status,
        fallow_output::MutationCompletionStatus::Complete
    );
    let resume = report.resume.as_ref().expect("the resume facts");
    assert_eq!(
        resume.note.as_deref(),
        Some("the run read no journal, because no mutant needs a test run")
    );
    assert!(
        !crate::mutation::remove_finished_mutation_journal(&resumed.analysis, &report)
            .expect("settle"),
        "a run that did not write the journal does not remove it"
    );
    assert_eq!(fs::read_to_string(&journal).expect("kept"), text);
}

/// Two runs of one project share the journal path. When an older run
/// completes after a newer run started, the older run must not remove the
/// journal of the newer run, or an interrupt of the newer run loses its
/// final results.
#[test]
fn a_complete_run_keeps_the_journal_of_a_newer_run() {
    let project = small_project();
    commit_all(project.path());
    let run = options(project.path(), MutationRunScope::All);
    let mut report = run_mutation(&run).expect("run");
    assert_eq!(
        report.completion.status,
        fallow_output::MutationCompletionStatus::Complete
    );
    report.runner = Some(fallow_output::MutationRunnerOutput {
        name: "vitest".to_owned(),
        version: "3.0.0".to_owned(),
        protocol_version: 1,
        runtime: fallow_output::MutationRuntimeOutput {
            name: "node".to_owned(),
            version: "24.1.0".to_owned(),
        },
        concurrency: 1,
        notes: Vec::new(),
        worker_modes: None,
    });
    report.journal_run_id = Some("older-run".to_owned());
    let journal = project.path().join(".fallow/mutation/journal.jsonl");
    fs::create_dir_all(journal.parent().expect("parent")).expect("dir");
    let newer = "{\"journal_format\":2,\"run_id\":\"newer-run\"}\n{\"id\":\"m1\",\"key\":\"k1\",\"status\":\"killed\"}\n";
    fs::write(&journal, newer).expect("write");

    let removed =
        crate::mutation::remove_finished_mutation_journal(&run.analysis, &report).expect("settle");

    assert!(!removed, "the journal belongs to another run");
    assert_eq!(fs::read_to_string(&journal).expect("kept"), newer);
}

/// A `node:test` project with a Vue component. The test does not import the
/// component, because Node cannot load it.
fn component_project(runner: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let write = |path: &str, text: &str| {
        let target = dir.path().join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(target, text).expect("write");
    };
    write(
        "package.json",
        r#"{"name":"p","type":"module","scripts":{"test":"node --test"}}"#,
    );
    write(
        ".fallowrc.json",
        &format!(r#"{{"mutation":{{"runner":"{runner}"}}}}"#),
    );
    write(
        "src/math.ts",
        "export function add(a: number, b: number) { return a + b; }\n",
    );
    write(
        "src/Badge.vue",
        "<template><span>{{ label(1) }}</span></template>\n<script>\nexport function label(n) {\n  return n === 1 ? \"one\" : \"many\";\n}\n</script>\n",
    );
    write(
        "test/math.test.ts",
        "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { add } from \"../src/math.ts\";\n\ntest(\"add\", () => {\n  assert.equal(add(1, 2), 3);\n});\n",
    );
    dir
}

#[test]
fn a_runner_that_cannot_load_components_leaves_them_out_of_the_plan() {
    for runner in ["node-test", "bun-test", "auto"] {
        let project = component_project(runner);
        let plan = plan_mutation(&options(project.path(), MutationRunScope::All)).expect("plan");
        assert!(
            plan.mutants
                .iter()
                .all(|mutant| mutant.location.file != "src/Badge.vue"),
            "{runner}: {:#?}",
            plan.mutants
        );
        assert!(
            plan.mutants
                .iter()
                .any(|mutant| mutant.location.file == "src/math.ts"),
            "{runner}"
        );
        assert_eq!(plan.skipped_files.len(), 1, "{runner}");
        assert_eq!(plan.skipped_files[0].path, "src/Badge.vue");
        assert_eq!(plan.skipped_files[0].reason, "runner-cannot-load");
    }

    let project = component_project("node-test");
    let only_component = plan_mutation(&options(
        project.path(),
        MutationRunScope::Paths(vec![std::path::PathBuf::from("src/Badge.vue")]),
    ))
    .expect("plan");
    assert!(only_component.mutants.is_empty());
    assert!(only_component.unmatched_paths.is_empty());
    assert_eq!(only_component.skipped_files.len(), 1);
    assert_eq!(only_component.skipped_files[0].reason, "runner-cannot-load");

    let project = component_project("vitest");
    let plan = plan_mutation(&options(project.path(), MutationRunScope::All)).expect("plan");
    assert!(
        plan.mutants
            .iter()
            .any(|mutant| mutant.location.file == "src/Badge.vue"),
        "Vitest loads a component through the framework plugin"
    );
    assert!(plan.skipped_files.is_empty());
}

/// The default test files of the configured runner apply when no script and
/// no dependency names the runner. Without them the plan has no test file,
/// and a complete run with exit code 0 hides the setup error (#7306).
#[test]
fn a_configured_runner_plans_its_default_test_files() {
    const MANIFEST: (&str, &str) = ("package.json", r#"{"name":"p","main":"index.js"}"#);
    const CHECKS_CONFIG: &str = "export default { test: { include: [\"checks/*.js\"] } };\n";
    // The `mutation` config, the other files, the test files, and the test
    // files that the plan must use.
    type Case = (
        &'static str,
        &'static [(&'static str, &'static str)],
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: &[Case] = &[
        (
            r#""runner":"node-test""#,
            &[MANIFEST],
            &["checks/c.js", "lib/a-test.js", "test/b.js"],
            &["lib/a-test.js", "test/b.js"],
        ),
        // A project without a manifest.
        (
            r#""runner":"node-test""#,
            &[],
            &["lib/a.test.js"],
            &["lib/a.test.js"],
        ),
        (
            r#""runner":"node-test""#,
            &[MANIFEST],
            &["checks/c.js"],
            &[],
        ),
        // A script that names the test files decides alone.
        (
            r#""runner":"node-test""#,
            &[(
                "package.json",
                r#"{"name":"p","main":"index.js","scripts":{"test":"node --test ignored/a.js"}}"#,
            )],
            &["ignored/a.js", "lib/a.test.js"],
            &[],
        ),
        (
            r#""runner":"bun-test""#,
            &[MANIFEST],
            &["lib/a-test.js", "lib/a_test.js"],
            &["lib/a_test.js"],
        ),
        // The root `bunfig.toml` sets the test directory of the root only.
        (
            r#""runner":"bun-test""#,
            &[
                (
                    "package.json",
                    r#"{"name":"p","main":"index.js","workspaces":["packages/*"]}"#,
                ),
                ("packages/w/package.json", r#"{"name":"w"}"#),
                ("bunfig.toml", "[test]\nroot = \"[abc]\"\n"),
            ],
            &[
                "[abc]/a.test.js",
                "a/a.test.js",
                "packages/w/[abc]/a.test.js",
            ],
            &["[abc]/a.test.js"],
        ),
        (
            r#""runner":"vitest""#,
            &[MANIFEST],
            &["checks/c.js", "lib/a.spec.js"],
            &["lib/a.spec.js"],
        ),
        (
            r#""runner":"vitest""#,
            &[("vitest.config.js", CHECKS_CONFIG)],
            &["checks/c.js", "lib/a.spec.js"],
            &["checks/c.js"],
        ),
        (
            r#""runner":"vitest","runnerConfig":"alt.config.js""#,
            &[MANIFEST, ("alt.config.js", CHECKS_CONFIG)],
            &["checks/c.js", "lib/a.spec.js"],
            &["checks/c.js"],
        ),
        (r#""runner":"auto""#, &[MANIFEST], &["lib/a.test.js"], &[]),
    ];
    for &(config, files, tests, expected) in cases {
        let dir = tempfile::tempdir().expect("dir");
        let write = |path: &str, text: &str| {
            let target = dir.path().join(path);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(target, text).expect("write");
        };
        write("index.js", "exports.add = (a, b) => a + b;\n");
        write(
            ".fallowrc.json",
            &format!(
                r#"{{"entry":["index.js"],"ignorePatterns":["ignored/**"],"mutation":{{{config}}}}}"#
            ),
        );
        for (path, text) in files {
            write(path, text);
        }
        for path in tests {
            let up = "../".repeat(path.matches('/').count());
            write(path, &format!("require(\"{up}index.js\").add(1, 2);\n"));
        }
        let plan = plan_mutation(&options(dir.path(), MutationRunScope::All)).expect("plan");
        let case = format!("{config} {tests:?}");
        assert_eq!(plan.test_files, expected, "{case}");
        assert_eq!(plan.no_test_files, expected.is_empty(), "{case}");
        assert_eq!(plan.counts.planned > 0, !expected.is_empty(), "{case}");
    }
}

/// A type test (`tsd`, Vitest `*.test-d.ts`) is checked by a compiler, not
/// run by a test runner. It must not count as a test file of the plan.
#[test]
fn a_type_test_is_not_a_test_file_of_the_plan() {
    let dir = tempfile::tempdir().expect("dir");
    let write = |path: &str, text: &str| {
        let target = dir.path().join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(target, text).expect("write");
    };
    write(
        "package.json",
        r#"{"name":"p","main":"index.ts","devDependencies":{"tsd":"0.31.0"}}"#,
    );
    write(
        "index.ts",
        "export const add = (a: number, b: number) => a + b;\n",
    );
    write(
        "test/types/index.test-d.ts",
        "import { expectType } from \"tsd\";\nimport { add } from \"../../index\";\nexpectType<number>(add(1, 2));\n",
    );
    let plan = plan_mutation(&options(dir.path(), MutationRunScope::All)).expect("plan");
    assert!(plan.test_files.is_empty(), "{:?}", plan.test_files);
    assert!(plan.no_test_files);
    assert_eq!(plan.counts.planned, 0, "no runner test covers a mutant");
    assert_eq!(plan.counts.no_coverage, plan.counts.total);
    assert!(
        plan.mutants.iter().all(|mutant| mutant
            .test_reach
            .as_ref()
            .is_some_and(|reach| reach.reach == fallow_output::TestReachClass::NoneFile)),
        "a type test is not a test that loads the file: {:#?}",
        plan.mutants
    );
    assert!(
        plan.files
            .iter()
            .all(|file| file.static_test_files.is_empty()),
        "{:?}",
        plan.files
    );
}

#[test]
fn the_plan_uses_the_config_operators_unless_the_caller_names_operators() {
    let project = small_project();
    fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"mutation":{"operators":["return-value"]}}"#,
    )
    .expect("config");
    let operators = |options: &MutationRunOptions| -> Vec<String> {
        let mut names: Vec<String> = plan_mutation(options)
            .expect("plan")
            .mutants
            .into_iter()
            .map(|mutant| mutant.location.operator)
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let from_config = options(project.path(), MutationRunScope::All);
    assert_eq!(operators(&from_config), vec!["return-value"]);

    let mut explicit = options(project.path(), MutationRunScope::All);
    explicit.operators = Some(vec![crate::mutation::Operator::ArithmeticOperator]);
    assert_eq!(operators(&explicit), vec!["arithmetic-operator"]);
}

/// A project whose test reaches `src/range.ts`, so the plan marks the
/// mutants of its one crowded line as planned.
fn sampling_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let write = |path: &str, text: &str| {
        let target = dir.path().join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(target, text).expect("write");
    };
    write(
        "package.json",
        r#"{"name":"p","type":"module","main":"src/range.ts","devDependencies":{"vitest":"^5.0.0"}}"#,
    );
    write(
        "src/range.ts",
        "export function inRange(\n  n: number,\n): boolean {\n  return n > 0 && n + 1 < 10;\n}\n",
    );
    write(
        "src/range.test.ts",
        "import { expect, test } from \"vitest\";\nimport { inRange } from \"./range\";\n\ntest(\"in range\", () => {\n  expect(inRange(3)).toBe(true);\n});\n",
    );
    dir
}

fn write_config(project: &tempfile::TempDir, json: &str) {
    fs::write(project.path().join(".fallowrc.json"), json).expect("config");
}

#[test]
fn the_plan_reads_mutants_per_line_from_the_config_and_an_explicit_option_wins() {
    let project = sampling_project();
    let from_none = plan_mutation(&options(project.path(), MutationRunScope::All)).expect("plan");
    assert_eq!(from_none.counts.sampled_out, 0);
    write_config(&project, r#"{"mutation":{"mutantsPerLine":1}}"#);

    let from_config = plan_mutation(&options(project.path(), MutationRunScope::All)).expect("plan");
    assert!(
        from_config.counts.sampled_out > 0,
        "{:#?}",
        from_config.counts
    );
    assert_eq!(from_config.counts.pending, from_config.counts.sampled_out);

    let mut explicit = options(project.path(), MutationRunScope::All);
    explicit.mutants_per_line = Some(1000);
    let plan = plan_mutation(&explicit).expect("plan");
    assert_eq!(
        plan.counts.sampled_out, 0,
        "the option wins over the config"
    );
    assert_eq!(plan.counts.planned, from_none.counts.planned);
}

#[test]
fn a_run_of_selected_mutant_ids_never_samples() {
    let project = sampling_project();
    let all = plan_mutation(&options(project.path(), MutationRunScope::All)).expect("plan");
    let ids: Vec<String> = all
        .mutants
        .iter()
        .filter(|mutant| mutant.disposition == fallow_output::MutationPlanDisposition::Planned)
        .map(|mutant| mutant.location.mutant_id.clone())
        .collect();
    assert!(ids.len() > 1, "{ids:?}");
    write_config(&project, r#"{"mutation":{"mutantsPerLine":1}}"#);

    let mut selected = options(project.path(), MutationRunScope::All);
    selected.mutant_ids.clone_from(&ids);
    selected.mutants_per_line = Some(1);
    let plan = plan_mutation(&selected).expect("plan");
    assert_eq!(plan.counts.sampled_out, 0, "a recheck never samples");
    assert_eq!(plan.counts.planned, ids.len());
}

#[test]
fn the_plan_reads_function_scope_from_the_config() {
    let project = sampling_project();
    let diff_path = project.path().join("param.diff");
    fs::write(
        &diff_path,
        "diff --git a/src/range.ts b/src/range.ts\n--- a/src/range.ts\n+++ b/src/range.ts\n@@ -1,0 +2,1 @@\n+  n: number,\n",
    )
    .expect("diff");
    let changed = || {
        let mut changed = options(project.path(), MutationRunScope::Changed { base: None });
        changed.analysis.diff_file = Some(diff_path.clone());
        changed
    };
    let lines = plan_mutation(&changed()).expect("plan");
    assert_eq!(lines.counts.total, 0, "a parameter line holds no mutant");

    write_config(&project, r#"{"mutation":{"functionScope":true}}"#);
    let widened = plan_mutation(&changed()).expect("plan");
    assert!(widened.counts.total > 0, "{:#?}", widened.counts);
}

#[test]
fn an_output_path_of_the_caller_does_not_make_the_worktree_dirty() {
    let project = small_project();
    commit_all(project.path());
    let report_path = project.path().join("reports/mutation.json");
    fs::create_dir_all(report_path.parent().unwrap()).expect("dir");
    fs::write(&report_path, "").expect("write");

    let error = run_mutation(&options(project.path(), MutationRunScope::All)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_DIRTY_WORKTREE")
    );
    assert!(
        error.message.contains("1 uncommitted path:"),
        "{}",
        error.message
    );

    let mut with_output = options(project.path(), MutationRunScope::All);
    with_output.output_paths = vec![report_path];
    let report = run_mutation(&with_output).expect("the output path is not dirty");
    assert!(report.worktree.dirty_at_start.is_empty());
}

#[test]
fn the_last_report_is_saved_in_the_ignored_cache() {
    let project = small_project();
    commit_all(project.path());
    let options = options(project.path(), MutationRunScope::All);
    let report = run_mutation(&options).expect("run");
    let value = fallow_output::serialize_mutation_json_output(report).expect("json");

    let path =
        crate::mutation::save_last_mutation_report(&options.analysis, &value).expect("saved");

    assert_eq!(
        path,
        crate::mutation::last_mutation_report_path(&options.analysis).expect("path")
    );
    assert!(
        path.ends_with(".fallow/mutation/last-report.json"),
        "{}",
        path.display()
    );
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    assert_eq!(saved["kind"], "mutation");
    let status = fallow_engine::git_fixture::fixture_git_command(project.path())
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .expect("git status");
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        "",
        "the cache is ignored"
    );
}

#[test]
fn a_cache_dir_that_hides_project_files_is_refused() {
    // A config `cache.dir` of `.` is ignored at config load, so the root case
    // is covered by the unit tests of `guard_cache_dir`.
    {
        let (dir, shown) = ("src", "src/a.ts");
        let project = small_project();
        fs::write(
            project.path().join(".fallowrc.json"),
            format!(r#"{{"cache":{{"dir":"{dir}"}}}}"#),
        )
        .expect("config");
        // A `node --test` file makes `src/a.ts` a planned file. The refusal
        // comes before the run looks for a runtime.
        fs::write(
            project.path().join("package.json"),
            r#"{"name":"p","type":"module","main":"src/a.ts","scripts":{"test":"node --test"}}"#,
        )
        .expect("write");
        fs::create_dir_all(project.path().join("test")).expect("dir");
        fs::write(
            project.path().join("test/a.test.ts"),
            "import { test } from \"node:test\";\nimport { add } from \"../src/a.ts\";\n\ntest(\"add\", () => {\n  if (add(1, 2) !== 3) throw new Error(\"add\");\n});\n",
        )
        .expect("write");
        commit_all(project.path());
        let error = run_mutation(&options(project.path(), MutationRunScope::All)).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNSAFE_CACHE_DIR"),
            "{dir}: {}",
            error.message
        );
        assert_eq!(error.exit_code, 2);
        assert!(error.message.contains(shown), "{dir}: {}", error.message);
    }
}

#[test]
fn invalid_limits_are_refused() {
    let project = small_project();
    let mut zero = options(project.path(), MutationRunScope::All);
    zero.concurrency = Some(0);
    assert_eq!(
        run_mutation(&zero).unwrap_err().code.as_deref(),
        Some("FALLOW_INVALID_MUTATION_OPTIONS")
    );
    let mut budget = options(project.path(), MutationRunScope::All);
    budget.time_budget = Some(Duration::ZERO);
    assert_eq!(
        plan_mutation(&budget).unwrap_err().code.as_deref(),
        Some("FALLOW_INVALID_MUTATION_OPTIONS")
    );
}

#[test]
fn a_runner_config_must_be_a_vitest_file_inside_the_root() {
    let project = small_project();
    let root = project.path();
    fs::write(
        root.join("vitest.integration.config.mjs"),
        "export default {};\n",
    )
    .expect("write");
    let outside = tempfile::tempdir().expect("dir");
    fs::write(
        outside.path().join("vitest.config.mjs"),
        "export default {};\n",
    )
    .expect("write");
    let refused = |runner_config: PathBuf| {
        let mut plan = options(root, MutationRunScope::All);
        plan.runner_config = Some(runner_config);
        let error = plan_mutation(&plan).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_INVALID_MUTATION_OPTIONS")
        );
        assert_eq!(error.context.as_deref(), Some("mutation.runnerConfig"));
        error.message
    };
    assert!(refused(PathBuf::from("vitest.missing.config.mjs")).contains("is not a file"));
    assert!(refused(PathBuf::from("src")).contains("is not a file"));
    assert!(refused(outside.path().join("vitest.config.mjs")).contains("outside the project root"));

    let mut plan = options(root, MutationRunScope::All);
    plan.runner_config = Some(PathBuf::from("vitest.integration.config.mjs"));
    plan_mutation(&plan).expect("a Vitest config inside the root is valid");

    // The config key selects the file too, and only Vitest reads one.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"mutation":{"runner":"node-test","runnerConfig":"vitest.integration.config.mjs"}}"#,
    )
    .expect("write");
    let error = plan_mutation(&options(root, MutationRunScope::All)).unwrap_err();
    assert_eq!(error.context.as_deref(), Some("mutation.runnerConfig"));
    assert!(
        error.message.contains("needs the Vitest runner"),
        "{}",
        error.message
    );
}

#[test]
fn runner_projects_need_vitest_and_a_name() {
    let project = small_project();
    let root = project.path();
    let refused = |names: &[&str]| {
        let mut plan = options(root, MutationRunScope::All);
        plan.runner_projects = names.iter().map(|&name| name.to_owned()).collect();
        let error = plan_mutation(&plan).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_INVALID_MUTATION_OPTIONS")
        );
        assert_eq!(error.context.as_deref(), Some("mutation.runnerProjects"));
        error.message
    };
    assert!(refused(&["unit", " "]).contains("is empty"));

    let mut plan = options(root, MutationRunScope::All);
    plan.runner_projects = vec!["unit".to_owned()];
    plan_mutation(&plan).expect("a Vitest project selection is valid");

    // The config key selects projects too, and only Vitest has projects.
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"mutation":{"runner":"node-test","runnerProjects":["unit"]}}"#,
    )
    .expect("write");
    let error = plan_mutation(&options(root, MutationRunScope::All)).unwrap_err();
    assert_eq!(error.context.as_deref(), Some("mutation.runnerProjects"));
    assert!(
        error.message.contains("need the Vitest runner"),
        "{}",
        error.message
    );
}

/// The end-to-end run needs a symlink to `node_modules`, so it runs on Unix
/// only. Its helper lives in the same module, so no item is dead on Windows.
#[cfg(unix)]
pub(super) mod end_to_end {
    use std::fs;
    use std::path::{Path, PathBuf};

    use fallow_output::{MutantStatus, MutationCompletionStatus};
    use std::time::Duration;

    use super::{commit_all, options};
    use crate::mutation::MutationRunScope;
    use crate::run_mutation;

    /// With this variable set to `1`, a missing runner dependency fails the
    /// test instead of a skip. The CI job that installs the runner sets it.
    const REQUIRED_ENV: &str = "FALLOW_MUTATION_E2E_REQUIRED";

    /// Reports a missing runner dependency: a skip, or a failure when
    /// `FALLOW_MUTATION_E2E_REQUIRED=1` is set.
    #[expect(
        clippy::print_stderr,
        reason = "a skipped end-to-end test says why it did not run"
    )]
    fn skip(reason: &str) {
        assert!(
            std::env::var_os(REQUIRED_ENV).is_none_or(|value| value != "1"),
            "{REQUIRED_ENV}=1 is set, but {reason}"
        );
        eprintln!("skipped: {reason}");
    }

    /// The companion package and its Vitest fixture, when `npm ci` ran in
    /// `tools/mutation-runner`.
    pub(in crate::mutation) fn companion_fixture() -> Option<PathBuf> {
        let package =
            Path::new(&std::env::var_os("CARGO_MANIFEST_DIR")?).join("../../tools/mutation-runner");
        let vitest = package.join("node_modules/vitest/package.json");
        let node = std::env::var_os("PATH").and_then(|path| {
            crate::mutation::discovery::find_kinds_on_path(
                &path,
                &[crate::mutation::discovery::RuntimeKind::Node],
            )
        });
        if !vitest.is_file() || node.is_none() {
            skip(&format!(
                "the end-to-end mutation test needs `node` on PATH and `npm ci` in {}",
                package.display()
            ));
            return None;
        }
        Some(dunce::canonicalize(package).expect("package path"))
    }

    /// A committed copy of the Vitest fixture of the companion package.
    pub(in crate::mutation) fn vitest_project(package: &Path) -> (tempfile::TempDir, PathBuf) {
        let fixture = package.join("test/fixtures/vitest-basic");
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        for file in [
            "package.json",
            "vitest.config.mjs",
            "src/math.ts",
            "test/math.test.ts",
            "test/user-setup.ts",
        ] {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::copy(fixture.join(file), &target).expect("copy");
        }
        fs::write(root.join(".gitignore"), "node_modules\n").expect("write");
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(
            package.join("node_modules/vitest"),
            root.join("node_modules/vitest"),
        )
        .expect("symlink");
        commit_all(&root);
        (project, root)
    }

    /// A Vitest project with two pairs of test files that fail when the other
    /// file of the pair ran before them in the same worker (a global that
    /// each file sets). The files of `pair/` cover the same mutants, so one
    /// mutant run has both. The files of `solo/` cover other mutants, so no
    /// mutant run has both.
    fn global_pair_project(package: &Path) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let pair_test = |own: &str, other: &str, call: &str| {
            format!(
                "import {{ expect, test }} from \"vitest\";\nimport {{ add, isPositive, mul, sub }} from \"../src/calc\";\n\ntest(\"needs a fresh worker\", () => {{\n  const state = globalThis as Record<string, unknown>;\n  expect(state.{other}).toBeUndefined();\n  state.{own} = true;\n  {call}\n}});\n"
            )
        };
        let files = [
            (
                "package.json",
                r#"{"name":"global-pair","private":true,"type":"module"}"#.to_owned(),
            ),
            (
                "vitest.config.mjs",
                "export default { test: { include: [\"pair/**/*.test.ts\", \"solo/**/*.test.ts\"] } };\n".to_owned(),
            ),
            (
                "src/calc.ts",
                "export const add = (a: number, b: number): number => a + b;\nexport const sub = (a: number, b: number): number => a - b;\nexport const mul = (a: number, b: number): number => a * b;\nexport const isPositive = (n: number): boolean => n > 0;\n".to_owned(),
            ),
            (
                "pair/a.test.ts",
                pair_test("pairA", "pairB", "expect(add(2, 3)).toBe(5);\n  isPositive(1);"),
            ),
            (
                "pair/b.test.ts",
                pair_test("pairB", "pairA", "expect(add(4, 3)).toBe(7);"),
            ),
            (
                "solo/c.test.ts",
                pair_test("soloC", "soloD", "expect(sub(7, 2)).toBe(5);"),
            ),
            (
                "solo/d.test.ts",
                pair_test("soloD", "soloC", "expect(mul(2, 3)).toBe(6);"),
            ),
            (".gitignore", "node_modules\n".to_owned()),
        ];
        for (file, contents) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(&target, contents).expect("write");
        }
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(
            package.join("node_modules/vitest"),
            root.join("node_modules/vitest"),
        )
        .expect("symlink");
        commit_all(&root);
        (project, root)
    }

    #[test]
    fn test_files_that_need_a_fresh_worker_keep_the_isolated_verdicts() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = global_pair_project(&package);

        let report = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/calc.ts")]),
        ))
        .expect("the run completes");

        assert!(report.errors.is_empty(), "{:#?}", report.errors);
        assert!(
            report.baseline_failures.is_empty(),
            "{:#?}",
            report.baseline_failures
        );
        for mutant in &report.mutants {
            let in_positive = mutant.location.function.as_deref() == Some("isPositive");
            let expected = if in_positive {
                MutantStatus::Survived
            } else {
                MutantStatus::Killed
            };
            assert_eq!(mutant.status, expected, "{mutant:#?}");
        }
        let modes = report
            .runner
            .as_ref()
            .and_then(|runner| runner.worker_modes)
            .expect("the runs state a worker mode");
        assert!(
            modes.isolated.runs > 0 && modes.reused.runs == 0 && modes.shared.runs == 0,
            "the incompatible pair and the single files run in isolation: {modes:?}"
        );
    }

    /// The project of issue #5542: `b` waits forever when `a` ran before it
    /// in the same worker and set a global. Each file passes alone. A check
    /// starts only when it can save setup time, so each file loads slowly. The
    /// time of the tests is then small in comparison, also on a slow machine.
    fn waiting_pair_project(package: &Path) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let files = [
            (
                "package.json",
                r#"{"name":"waiting-pair","private":true,"type":"module"}"#,
            ),
            (
                "vitest.config.mjs",
                "export default { test: { include: [\"src/**/*.test.ts\"] } };\n",
            ),
            (
                "src/limit.ts",
                "export const clamp = (value: number, max: number): number => (value > max ? max : value);\n",
            ),
            (
                "src/a.test.ts",
                "import { expect, test } from \"vitest\";\nimport { clamp } from \"./limit\";\nawait new Promise((done) => setTimeout(done, 500));\ntest(\"a sets a global\", () => {\n  (globalThis as { blocked?: boolean }).blocked = true;\n  expect(clamp(5, 3)).toBe(3);\n  expect(clamp(1, 3)).toBe(1);\n});\n",
            ),
            (
                "src/b.test.ts",
                "import { expect, test } from \"vitest\";\nimport { clamp } from \"./limit\";\nawait new Promise((done) => setTimeout(done, 500));\ntest(\"b waits when a shared its worker\", async () => {\n  if ((globalThis as { blocked?: boolean }).blocked) await new Promise(() => {});\n  expect(clamp(3, 3)).toBe(3);\n});\n",
            ),
            (".gitignore", "node_modules\n"),
        ];
        for (file, contents) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(&target, contents).expect("write");
        }
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(
            package.join("node_modules/vitest"),
            root.join("node_modules/vitest"),
        )
        .expect("symlink");
        commit_all(&root);
        (project, root)
    }

    /// The wait of the check comes from the dry run and not from the setup
    /// timeout. The run has no time budget, because a slow machine can use a fixed
    /// budget before the check starts. The scheduler tests cover the budget
    /// with a clock that they control.
    #[test]
    fn a_check_of_a_test_that_waits_in_a_shared_worker_ends_long_before_the_setup_timeout() {
        const SETUP_TIMEOUT: Duration = Duration::from_secs(300);
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = waiting_pair_project(&package);
        let report = run_mutation(&crate::mutation::MutationRunOptions {
            runner_timeout: Some(SETUP_TIMEOUT),
            ..options(
                &root,
                MutationRunScope::Paths(vec![PathBuf::from("src/limit.ts")]),
            )
        })
        .expect("the run completes");

        assert!(report.errors.is_empty(), "{:#?}", report.errors);
        let modes = report
            .runner
            .as_ref()
            .and_then(|runner| runner.worker_modes)
            .expect("the runs state a worker mode");
        assert!(modes.checks.requests > 0, "{modes:?}");
        let checked = Duration::from_millis(modes.checks.duration_ms);
        assert!(
            checked < SETUP_TIMEOUT / 2,
            "the check ends with the test timeout of the dry run, not the setup timeout: {modes:?}"
        );
        assert_eq!(
            modes.shared.runs + modes.reused.runs,
            0,
            "the pair runs isolated: {modes:?}"
        );
        // No call of the two tests gives another result with `>=`.
        assert!(!report.mutants.is_empty());
        for mutant in &report.mutants {
            let change = mutant.location.change.as_ref().expect("a change");
            let expected = if (change.from.as_str(), change.to.as_str()) == (">", ">=") {
                MutantStatus::Survived
            } else {
                MutantStatus::Killed
            };
            assert_eq!(mutant.status, expected, "{mutant:#?}");
        }
    }

    /// A Vitest project where a test reads a value that an earlier test of
    /// its file cached (issue #3670). The dry run attributes the hit of the
    /// cache initializer only to the first test.
    fn cached_value_project(package: &Path) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let files = [
            (
                "package.json",
                r#"{"name":"cached-value","private":true,"type":"module"}"#,
            ),
            (
                "vitest.config.mjs",
                "export default { test: { include: [\"src/**/*.test.ts\"] } };\n",
            ),
            (
                "src/catalog.ts",
                "let cached: readonly string[] | undefined;\n\nexport const getCatalog = (): readonly string[] => {\n  if (cached) return cached;\n  cached = [\"North\"];\n  return cached;\n};\n",
            ),
            (
                "src/catalog.test.ts",
                "import { expect, it } from \"vitest\";\nimport { getCatalog } from \"./catalog\";\n\nit(\"lists one entry\", () => {\n  expect(getCatalog()).toHaveLength(1);\n});\n\nit(\"preserves the entry label\", () => {\n  expect(getCatalog()).toEqual([\"North\"]);\n});\n",
            ),
            (".gitignore", "node_modules\n"),
        ];
        for (file, contents) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(&target, contents).expect("write");
        }
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(
            package.join("node_modules/vitest"),
            root.join("node_modules/vitest"),
        )
        .expect("symlink");
        commit_all(&root);
        (project, root)
    }

    /// The report of a run of the cached-value project with `retry_scope`,
    /// and the string-literal mutant of `"North"`.
    fn north_mutant(
        package: &Path,
        retry_scope: crate::mutation::RetryScope,
    ) -> (fallow_output::MutationReport, fallow_output::MutantResult) {
        let (_project, root) = cached_value_project(package);
        let report = run_mutation(&crate::mutation::MutationRunOptions {
            retry_scope,
            ..options(
                &root,
                MutationRunScope::Paths(vec![PathBuf::from("src/catalog.ts")]),
            )
        })
        .expect("the run completes");
        assert!(report.errors.is_empty(), "{:#?}", report.errors);
        let source = fs::read_to_string(root.join("src/catalog.ts")).expect("read");
        let north = u32::try_from(source.find("\"North\"").expect("literal")).expect("offset");
        let label = report
            .mutants
            .iter()
            .find(|mutant| {
                mutant.location.operator == "string-literal" && mutant.location.span.0 == north
            })
            .expect("the string-literal mutant of \"North\"")
            .clone();
        (report, label)
    }

    #[test]
    fn the_narrow_retry_misses_a_test_that_reads_a_cached_value() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (report, label) = north_mutant(&package, crate::mutation::RetryScope::Covering);
        assert_eq!(label.status, MutantStatus::Survived, "{label:#?}");
        assert!(label.retried, "{label:#?}");
        assert_eq!(
            report.retry_scope,
            Some(fallow_output::MutationRetryScopeOutput::Covering)
        );
    }

    #[test]
    fn a_test_that_reads_a_cached_value_kills_the_mutant_of_its_initializer() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (report, label) = north_mutant(&package, crate::mutation::RetryScope::File);
        assert_eq!(report.retry_scope, None);
        assert_eq!(label.status, MutantStatus::Killed, "{label:#?}");
        assert_eq!(
            label.killed_by.as_deref(),
            Some("src/catalog.test.ts::preserves the entry label"),
            "{label:#?}"
        );
    }

    /// A unified diff that adds line 2 of each file, written outside the
    /// project so that the worktree stays clean. With `remove`, the diff only
    /// removes a line.
    fn diff_file(files: &[&str], remove: bool) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("dir");
        let mut text = String::new();
        for file in files {
            for prefix in ["diff --git a/", "--- a/", "+++ b/"] {
                text.push_str(prefix);
                text.push_str(file);
                if prefix.starts_with("diff") {
                    text.push_str(" b/");
                    text.push_str(file);
                }
                text.push('\n');
            }
            text.push_str(if remove {
                "@@ -2,1 +1,0 @@\n-// removed\n"
            } else {
                "@@ -1,0 +2,1 @@\n+// changed\n"
            });
        }
        let path = dir.path().join("change.diff");
        fs::write(&path, text).expect("diff");
        (dir, path)
    }

    fn changed_options(root: &Path, diff: &Path) -> crate::mutation::MutationRunOptions {
        let mut changed = options(root, MutationRunScope::Changed { base: None });
        changed.analysis.diff_file = Some(diff.to_path_buf());
        changed
    }

    #[test]
    fn a_skipped_test_of_a_changed_test_file_gets_a_warning_and_a_test_only_change_starts_no_runner()
     {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = vitest_project(&package);
        let warning = |report: &fallow_output::MutationReport| {
            report
                .errors
                .iter()
                .find(|error| error.code == fallow_output::SKIPPED_TESTS_CODE)
                .map(|error| error.message.clone())
        };
        let expected = "1 test is skipped or todo: test/math.test.ts:29 (skipped). A skipped test checks nothing, so it cannot kill a mutant. Run each test or remove it.";

        let (_dir, mixed_diff) = diff_file(&["src/math.ts", "test/math.test.ts"], false);
        let mixed = run_mutation(&changed_options(&root, &mixed_diff)).expect("the run completes");
        assert_eq!(
            warning(&mixed).as_deref(),
            Some(expected),
            "{:#?}",
            mixed.errors
        );
        assert_eq!(
            mixed.completion.status,
            MutationCompletionStatus::Complete,
            "the warning does not make the run partial"
        );
        assert!(mixed.summary.counts.total > 0);
        assert!(mixed.runner.is_some());

        let (_dir, test_only_diff) = diff_file(&["test/math.test.ts"], false);
        let test_only =
            run_mutation(&changed_options(&root, &test_only_diff)).expect("the run completes");
        assert_eq!(warning(&test_only).as_deref(), Some(expected));
        assert_eq!(test_only.summary.counts.total, 0, "no source changed");
        assert!(test_only.runner.is_none(), "the scan starts no companion");
        assert_eq!(
            test_only.completion.status,
            MutationCompletionStatus::Complete
        );

        let (_dir, deletion_diff) = diff_file(&["test/math.test.ts"], true);
        let deletion =
            run_mutation(&changed_options(&root, &deletion_diff)).expect("the run completes");
        assert_eq!(
            warning(&deletion).as_deref(),
            Some(expected),
            "a removed line counts"
        );

        let (_dir, source_only_diff) = diff_file(&["src/math.ts"], false);
        let source_only =
            run_mutation(&changed_options(&root, &source_only_diff)).expect("the run completes");
        assert!(warning(&source_only).is_none(), "{:#?}", source_only.errors);

        let full = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        ))
        .expect("the run completes");
        assert!(warning(&full).is_none(), "{:#?}", full.errors);
    }

    #[test]
    fn a_second_run_reuses_the_results_until_a_key_file_changes() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = vitest_project(&package);
        let mut cached = options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        );
        cached.analysis.no_cache = false;

        let first = run_mutation(&cached).expect("the first run completes");
        let cache = first.cache.as_ref().expect("the cache is on");
        assert_eq!(cache.hits, 0);
        assert!(cache.stored > 0, "{cache:#?}");
        assert_eq!(cache.not_keyed, vec!["dynamic-imports", "file-reads"]);
        assert!(first.mutants.iter().all(|mutant| !mutant.cached));

        let second = run_mutation(&cached).expect("the second run completes");
        assert_eq!(
            second.cache.as_ref().expect("the cache is on").hits,
            cache.stored,
            "each stored result is used"
        );
        assert_eq!(second.cache.as_ref().expect("cache").stored, 0);
        let statuses = |report: &fallow_output::MutationReport| {
            report
                .mutants
                .iter()
                .map(|mutant| (mutant.location.mutant_id.clone(), mutant.status))
                .collect::<Vec<_>>()
        };
        assert_eq!(statuses(&first), statuses(&second));
        assert_eq!(first.summary.score, second.summary.score);
        assert!(
            second
                .mutants
                .iter()
                .filter(|mutant| matches!(
                    mutant.status,
                    MutantStatus::Killed | MutantStatus::Survived
                ))
                .all(|mutant| mutant.cached)
        );

        fs::write(
            root.join("test/user-setup.ts"),
            format!(
                "{}// changed\n",
                fs::read_to_string(root.join("test/user-setup.ts")).expect("read")
            ),
        )
        .expect("write");
        commit_all(&root);
        let third = run_mutation(&cached).expect("the third run completes");
        assert_eq!(
            third.cache.as_ref().expect("cache").hits,
            0,
            "a change to the runner setup file runs each mutant again"
        );

        let mut uncached = cached;
        uncached.analysis.no_cache = true;
        let fourth = run_mutation(&uncached).expect("the run without a cache completes");
        assert!(fourth.cache.is_none(), "--no-cache turns the cache off");
        assert!(fourth.mutants.iter().all(|mutant| !mutant.cached));
    }

    #[test]
    fn the_embedded_companion_runs_vitest_against_the_fixture_end_to_end() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = vitest_project(&package);
        let before = fs::read_to_string(root.join("src/math.ts")).expect("read");

        let report = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        ))
        .expect("the run completes");

        let runner = report.runner.as_ref().expect("a runner ran");
        assert_eq!(runner.name, "vitest");
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(package.join("package.json")).expect("read the runner manifest"),
        )
        .expect("parse the runner manifest");
        assert_eq!(
            Some(runner.version.as_str()),
            manifest["devDependencies"]["vitest"].as_str(),
            "the report names the Vitest version that the runner package pins"
        );
        assert_eq!(runner.runtime.name, "node");
        let modes = runner
            .worker_modes
            .expect("the Vitest runs state a worker mode");
        let ran = report
            .mutants
            .iter()
            .filter(|mutant| mutant.duration_ms.is_some())
            .count();
        assert!(
            modes.isolated.runs + modes.shared.runs + modes.reused.runs >= ran,
            "{modes:?} for {ran} mutants that ran"
        );
        assert_eq!(
            report.completion.status,
            MutationCompletionStatus::Complete,
            "{report:#?}"
        );
        assert!(report.errors.is_empty(), "{:#?}", report.errors);
        assert!(report.worktree.checked);
        assert!(report.worktree.changed_paths.is_empty());
        assert_eq!(
            fs::read_to_string(root.join("src/math.ts")).expect("read"),
            before
        );

        let in_function = |name: &str| {
            report
                .mutants
                .iter()
                .filter(|mutant| mutant.location.function.as_deref() == Some(name))
                .collect::<Vec<_>>()
        };
        let add = in_function("add");
        assert!(!add.is_empty());
        for mutant in &add {
            assert_eq!(mutant.status, MutantStatus::Killed, "{mutant:#?}");
            assert!(
                mutant
                    .killed_by
                    .as_deref()
                    .is_some_and(|test| test.starts_with("test/math.test.ts::")),
                "{mutant:#?}"
            );
        }
        let positive = in_function("isPositive");
        assert!(
            positive
                .iter()
                .any(|mutant| mutant.status == MutantStatus::Survived
                    && mutant.covering_tests
                        == vec!["test/math.test.ts::positive without an assertion".to_owned()]),
            "a test with no assertion lets a mutant of isPositive survive: {positive:#?}"
        );
        let limit = report
            .mutants
            .iter()
            .find(|mutant| mutant.location.function.is_none() && mutant.static_mutant)
            .expect("the LIMIT mutant runs while the module loads");
        assert_eq!(limit.status, MutantStatus::Killed, "{limit:#?}");
        assert_eq!(limit.killed_by.as_deref(), Some("test/math.test.ts::limit"));
        assert!(
            report
                .functions
                .iter()
                .any(|function| function.name.as_deref() == Some("isPositive")
                    && !function.survived.is_empty())
        );
        assert!(report.timings.dry_run_ms > 0);
    }

    /// The companion package, when a runtime of `kind` is on `PATH` and
    /// reports a version that the manifest range of `runner` contains.
    pub(in crate::mutation) fn child_runner_package(
        runner: &str,
        kind: crate::mutation::discovery::RuntimeKind,
    ) -> Option<PathBuf> {
        let package =
            Path::new(&std::env::var_os("CARGO_MANIFEST_DIR")?).join("../../tools/mutation-runner");
        let runtime = crate::mutation::discovery::discover_runtime(None, &[kind]).ok();
        let range = crate::mutation::manifest::manifest()
            .ok()
            .and_then(|manifest| manifest.runner(runner));
        let supported = runtime
            .as_ref()
            .zip(range)
            .is_some_and(|(runtime, range)| range.contains(&runtime.version));
        if !supported {
            skip(&format!(
                "the end-to-end {runner} test needs a supported `{}` on PATH",
                kind.name()
            ));
            return None;
        }
        Some(dunce::canonicalize(package).expect("package path"))
    }

    /// Node.js 26 removed `--experimental-transform-types`, so no flag loads
    /// an enum there. A Node.js without the flag skips the test. This is not a
    /// missing dependency, so `FALLOW_MUTATION_E2E_REQUIRED` does not apply.
    #[expect(
        clippy::print_stderr,
        reason = "a skipped end-to-end test says why it did not run"
    )]
    fn node_has_transform_types() -> bool {
        use crate::mutation::discovery::RuntimeKind;
        let supported = crate::mutation::discovery::discover_runtime(None, &[RuntimeKind::Node])
            .ok()
            .and_then(|runtime| {
                std::process::Command::new(runtime.path)
                    .args(["--experimental-transform-types", "-e", ""])
                    .output()
                    .ok()
            })
            .is_some_and(|output| output.status.success());
        if !supported {
            eprintln!("skipped: this Node.js has no --experimental-transform-types");
        }
        supported
    }

    /// Copies `files` of a companion fixture to a new committed repository.
    pub(in crate::mutation) fn fixture_repository(
        fixture: &Path,
        files: &[&str],
    ) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        for file in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::copy(fixture.join(file), &target).expect("copy");
        }
        commit_all(&root);
        (project, root)
    }

    /// Checks the statuses of the math fixture: the tests kill each mutant
    /// of `add` and the `LIMIT` mutant, and a test with no assertion lets a
    /// mutant of `isPositive` survive.
    fn assert_math_statuses(report: &fallow_output::MutationReport) {
        assert_eq!(
            report.completion.status,
            MutationCompletionStatus::Complete,
            "{report:#?}"
        );
        assert!(report.errors.is_empty(), "{:#?}", report.errors);
        assert!(report.worktree.changed_paths.is_empty());
        let in_function = |name: &str| {
            report
                .mutants
                .iter()
                .filter(|mutant| mutant.location.function.as_deref() == Some(name))
                .collect::<Vec<_>>()
        };
        let add = in_function("add");
        assert!(!add.is_empty());
        for mutant in &add {
            assert_eq!(mutant.status, MutantStatus::Killed, "{mutant:#?}");
            assert!(
                mutant
                    .killed_by
                    .as_deref()
                    .is_some_and(|test| test.starts_with("test/math.test.ts::add > ")),
                "{mutant:#?}"
            );
        }
        let positive = in_function("isPositive");
        assert!(
            positive
                .iter()
                .any(|mutant| mutant.status == MutantStatus::Survived
                    && mutant.covering_tests
                        == vec!["test/math.test.ts::positive without an assertion".to_owned()]),
            "a test with no assertion lets a mutant of isPositive survive: {positive:#?}"
        );
        let limit = report
            .mutants
            .iter()
            .find(|mutant| mutant.location.function.is_none() && mutant.static_mutant)
            .expect("the LIMIT mutant runs while the module loads");
        assert_eq!(limit.status, MutantStatus::Killed, "{limit:#?}");
        assert_eq!(limit.killed_by.as_deref(), Some("test/math.test.ts::limit"));
    }

    #[test]
    fn reach_audit_measures_a_module_only_a_dynamic_import_reaches() {
        use crate::mutation::{DryRunScope, discovery::RuntimeKind};
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        let project = super::small_project();
        let root = dunce::canonicalize(project.path()).expect("root");
        fs::write(
            root.join("package.json"),
            r#"{"type":"module","main":"src/a.ts","scripts":{"test":"node --test"}}"#,
        )
        .expect("package");
        fs::write(
            root.join("dynamic.test.ts"),
            r#"import { test } from "node:test";
import assert from "node:assert/strict";
test("adds", async () => {
    const path = [".", "src", "a.ts"].join("/");
    const { add } = await import(path);
    assert.equal(add(1, 2), 3);
});
"#,
        )
        .expect("test");
        commit_all(&root);
        let mut run = options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/a.ts")]),
        );
        run.analysis.no_cache = false;
        let baseline = run_mutation(&run).expect("static reach");
        assert!(!baseline.mutants.is_empty());
        assert!(
            baseline
                .mutants
                .iter()
                .all(|m| m.status == MutantStatus::NoCoverage)
        );
        let json = serde_json::to_value(&baseline).expect("report");
        assert!(json.get("reach_audit").is_none());
        assert!(json["mutants"][0].get("reliability_notes").is_none());

        run.dry_run_scope = DryRunScope::AllListed;
        let report = run_mutation(&run).expect("reach audit");
        let audit = report.reach_audit.as_ref().expect("audit");
        assert_eq!(audit.test_files, ["dynamic.test.ts"]);
        let [edge] = audit.unplanned_edges.as_slice() else {
            panic!("expected one unplanned edge: {report:#?}");
        };
        assert_eq!(edge.test_file, "dynamic.test.ts");
        assert_eq!(edge.file, "src/a.ts");
        let mut ids: Vec<_> = baseline
            .mutants
            .iter()
            .map(|m| &m.location.mutant_id)
            .collect();
        ids.sort_unstable();
        assert_eq!(edge.mutants.iter().collect::<Vec<_>>(), ids);
        assert_eq!(report.mutants.len(), baseline.mutants.len());
        for mutant in &report.mutants {
            assert_eq!(mutant.reliability_notes, ["unplanned-reach"]);
            assert_eq!(mutant.status, MutantStatus::Killed, "{mutant:#?}");
            assert_eq!(mutant.killed_by.as_deref(), Some("dynamic.test.ts::adds"));
        }
    }

    #[test]
    fn the_embedded_companion_runs_node_test_against_the_fixture_end_to_end() {
        use crate::mutation::discovery::RuntimeKind;
        let Some(package) = child_runner_package("node-test", RuntimeKind::Node) else {
            return;
        };
        let (_project, root) = fixture_repository(
            &package.join("test/fixtures/node-basic"),
            &["package.json", "src/math.ts", "test/math.test.ts"],
        );

        let report = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        ))
        .expect("the run completes");

        let runner = report.runner.as_ref().expect("a runner ran");
        assert_eq!(runner.name, "node-test");
        assert_eq!(runner.runtime.name, "node");
        assert_math_statuses(&report);
    }

    #[test]
    fn ignore_static_skips_module_level_mutants_and_cli_override_re_enables_them() {
        use crate::mutation::discovery::RuntimeKind;
        let Some(package) = child_runner_package("node-test", RuntimeKind::Node) else {
            return;
        };
        let (_project, root) = fixture_repository(
            &package.join("test/fixtures/node-basic"),
            &["package.json", "src/math.ts", "test/math.test.ts"],
        );
        let scope = MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]);

        // Default run: LIMIT static mutant executes and is killed.
        let baseline = run_mutation(&options(&root, scope.clone())).expect("baseline run");
        assert_eq!(baseline.summary.ignored_static, 0);
        let baseline_limit = baseline
            .mutants
            .iter()
            .find(|mutant| mutant.location.function.is_none() && mutant.static_mutant)
            .expect("LIMIT is static");
        assert_eq!(baseline_limit.status, MutantStatus::Killed);

        // Configure mutation.ignoreStatic: true in .fallowrc.json.
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"mutation":{"ignoreStatic":true}}"#,
        )
        .expect("write config");
        commit_all(&root);

        let skipped = run_mutation(&options(&root, scope.clone())).expect("ignoreStatic run");
        assert_eq!(
            skipped.completion.status,
            MutationCompletionStatus::Complete,
            "{skipped:#?}"
        );
        assert_eq!(skipped.summary.ignored_static, 1);
        assert_eq!(skipped.summary.counts.pruned, 1);
        assert_eq!(skipped.summary.coverage, baseline.summary.coverage);
        assert_eq!(
            skipped.summary.counts.killed,
            baseline.summary.counts.killed - 1
        );
        let skipped_limit = skipped
            .mutants
            .iter()
            .find(|mutant| mutant.location.mutant_id == baseline_limit.location.mutant_id)
            .expect("LIMIT present");
        assert_eq!(skipped_limit.status, MutantStatus::Pruned);
        assert_eq!(
            skipped_limit.prune_reason.as_deref(),
            Some(fallow_output::IGNORED_STATIC_REASON)
        );
        assert!(skipped_limit.static_mutant);
        assert_eq!(skipped_limit.duration_ms, None);

        // Explicit override Some(false) (--no-ignore-static) re-enables static mutants.
        let mut override_opts = options(&root, scope);
        override_opts.ignore_static = Some(false);
        let restored = run_mutation(&override_opts).expect("override run");
        assert_eq!(restored.summary.ignored_static, 0);
        assert_eq!(restored.summary.score, baseline.summary.score);
        let restored_limit = restored
            .mutants
            .iter()
            .find(|mutant| mutant.location.mutant_id == baseline_limit.location.mutant_id)
            .expect("LIMIT present");
        assert_eq!(restored_limit.status, MutantStatus::Killed);
    }

    /// Issue #3783: a run that stops early keeps the final results in its
    /// journal, also with `--no-cache`, and `--resume` runs only the others.
    #[test]
    fn a_resumed_run_reuses_the_journal_of_a_partial_run() {
        use crate::mutation::discovery::RuntimeKind;
        use crate::mutation::{Operator, remove_finished_mutation_journal};
        let Some(package) = child_runner_package("node-test", RuntimeKind::Node) else {
            return;
        };
        let (_project, root) = fixture_repository(
            &package.join("test/fixtures/node-basic"),
            &["package.json", "src/math.ts", "test/math.test.ts"],
        );
        let scope = MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]);
        let journal = root.join(".fallow/mutation/journal.jsonl");

        let mut partial = options(&root, scope.clone());
        assert!(partial.analysis.no_cache);
        partial.max_mutants = Some(2);
        let first = run_mutation(&partial).expect("the partial run completes");
        assert_eq!(first.completion.status, MutationCompletionStatus::Partial);
        assert!(first.resume.is_none(), "no --resume, no resume facts");
        let journaled = fs::read_to_string(&journal)
            .expect("--no-cache still writes the journal")
            .lines()
            .count()
            - 1;
        assert!(journaled > 0, "the partial run journals its kills");
        assert!(
            !remove_finished_mutation_journal(&partial.analysis, &first).expect("settle"),
            "a partial run keeps its journal"
        );
        assert!(journal.is_file());

        let mut resumed = options(&root, scope);
        resumed.resume = true;
        let second = run_mutation(&resumed).expect("the resumed run completes");
        let resume = second.resume.clone().expect("the resume facts");
        assert_eq!(resume.journal, ".fallow/mutation/journal.jsonl");
        assert_eq!(resume.reused, journaled);
        assert_eq!(resume.rejected, 0);
        assert_eq!(resume.note, None);
        let reused = second
            .mutants
            .iter()
            .filter(|mutant| mutant.resumed)
            .count();
        assert_eq!(reused, journaled);
        assert!(second.mutants.iter().all(|mutant| !mutant.cached));
        assert_math_statuses(&second);
        assert!(
            remove_finished_mutation_journal(&resumed.analysis, &second).expect("settle"),
            "a complete run removes the journal"
        );
        assert!(!journal.exists());

        let fresh = run_mutation(&resumed).expect("a resume without a journal runs");
        let resume = fresh.resume.clone().expect("the resume facts");
        assert_eq!(
            resume.note.as_deref(),
            Some("the run started from the beginning, because no journal exists")
        );
        assert_eq!(resume.reused, 0);
        assert_math_statuses(&fresh);

        let mut other = resumed;
        other.operators = Some(vec![Operator::ArithmeticOperator]);
        let error = run_mutation(&other).expect_err("other operators do not resume");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_RESUME_MISMATCH")
        );
        assert_eq!(error.exit_code, 2);
        assert!(
            error
                .message
                .contains("operators (journal: default set, this run: arithmetic-operator)"),
            "{}",
            error.message
        );
    }

    /// The acceptance case of #3470: a `node:test` run gives no
    /// `no_coverage` mutant for a Vue file, and the report names the skip.
    #[test]
    fn a_node_test_run_leaves_a_component_out_and_says_why() {
        use crate::mutation::discovery::RuntimeKind;
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        let project = super::component_project("auto");
        commit_all(project.path());

        let report = run_mutation(&options(project.path(), MutationRunScope::All))
            .expect("the run completes");

        assert_eq!(
            report.runner.as_ref().expect("a runner ran").name,
            "node-test"
        );
        assert!(
            report
                .mutants
                .iter()
                .all(|mutant| mutant.location.file != "src/Badge.vue"),
            "{:#?}",
            report.mutants
        );
        assert_eq!(
            report.summary.counts.no_coverage, 0,
            "{:#?}",
            report.mutants
        );
        assert_eq!(report.skipped_files.len(), 1);
        assert_eq!(report.skipped_files[0].reason, "runner-cannot-load");
        // The component survivors are unknown, so an empty survivor list of
        // this run is not conclusive.
        assert_eq!(report.completion.status, MutationCompletionStatus::Partial);
        assert!(
            report
                .completion
                .reasons
                .contains(&fallow_output::MutationIncompleteReason::SkippedFiles)
        );
    }

    /// The acceptance case of #3487: the `test` script loads an enum with
    /// `--experimental-transform-types`, and the run uses that flag.
    #[test]
    fn a_node_test_run_uses_the_module_flags_of_the_test_script() {
        use crate::mutation::discovery::RuntimeKind;
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        if !node_has_transform_types() {
            return;
        }
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let files = [
            (
                "package.json",
                r#"{"name":"p","type":"module","scripts":{"test":"tsc && node --experimental-transform-types --test test/a.test.ts"}}"#,
            ),
            (
                "src/color.ts",
                "export enum Color {\n  Red = 1,\n}\n\nexport function isRed(value: number): boolean {\n  return value === Color.Red;\n}\n",
            ),
            (
                "test/a.test.ts",
                "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { isRed } from \"../src/color.ts\";\n\ntest(\"red\", () => {\n  assert.equal(isRed(1), true);\n  assert.equal(isRed(2), false);\n});\n",
            ),
        ];
        for (file, text) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(target, text).expect("write");
        }
        commit_all(&root);

        let report =
            run_mutation(&options(&root, MutationRunScope::All)).expect("the run completes");

        assert_eq!(
            report.runner.as_ref().expect("a runner ran").name,
            "node-test"
        );
        assert!(
            report.baseline_failures.is_empty(),
            "{:#?}",
            report.baseline_failures
        );
        assert_eq!(
            report.summary.counts.no_coverage, 0,
            "{:#?}",
            report.mutants
        );
        assert!(
            report
                .mutants
                .iter()
                .any(|mutant| mutant.status == MutantStatus::Killed),
            "{:#?}",
            report.mutants
        );
    }

    /// The acceptance case of #3678: a mapped test file in a dot directory
    /// runs, although the default patterns of `node --test` skip it.
    #[test]
    fn a_node_test_run_runs_a_mapped_test_file_in_a_dot_directory() {
        use crate::mutation::discovery::RuntimeKind;
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let files = [
            (
                "package.json",
                r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test .github/tests/math.test.mjs"}}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"entry":["src/math.mjs",".github/tests/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
            ),
            ("src/math.mjs", "export const add = (a, b) => a + b;\n"),
            (
                ".github/tests/math.test.mjs",
                "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { add } from \"../../src/math.mjs\";\ntest(\"adds exactly\", () => assert.equal(add(2, 2), 4));\n",
            ),
        ];
        for (file, text) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(target, text).expect("write");
        }
        commit_all(&root);

        let report =
            run_mutation(&options(&root, MutationRunScope::All)).expect("the run completes");

        assert!(
            report
                .errors
                .iter()
                .all(|error| error.code != "test-files-not-discovered"),
            "{:#?}",
            report.errors
        );
        let add = report
            .mutants
            .iter()
            .find(|mutant| {
                mutant.location.file == "src/math.mjs"
                    && mutant
                        .location
                        .change
                        .as_ref()
                        .is_some_and(|change| change.from == "+" && change.to == "-")
            })
            .unwrap_or_else(|| panic!("no `+` to `-` mutant: {:#?}", report.mutants));
        assert_eq!(add.status, MutantStatus::Killed, "{add:#?}");
    }

    #[test]
    fn a_test_that_writes_to_the_root_is_reported_as_a_worktree_change() {
        use crate::mutation::discovery::RuntimeKind;
        let Some(package) = child_runner_package("node-test", RuntimeKind::Node) else {
            return;
        };
        let (_project, root) = fixture_repository(
            &package.join("test/fixtures/node-basic"),
            &["package.json", "src/math.ts", "test/math.test.ts"],
        );
        fs::write(
            root.join("test/touch.test.ts"),
            "import assert from \"node:assert/strict\";\n\
             import { writeFileSync } from \"node:fs\";\n\
             import { test } from \"node:test\";\n\n\
             import { add } from \"../src/math.ts\";\n\n\
             test(\"touch\", () => {\n  writeFileSync(\"touched.txt\", \"x\");\n  assert.equal(add(1, 2), 3);\n});\n",
        )
        .expect("write");
        commit_all(&root);

        let report = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        ))
        .expect("the run completes");

        assert!(report.worktree.checked);
        assert_eq!(report.worktree.changed_paths, vec!["touched.txt"]);
        assert!(
            report
                .errors
                .iter()
                .any(|finding| finding.code == "worktree-changed"),
            "{:#?}",
            report.errors
        );
        assert_eq!(report.completion.status, MutationCompletionStatus::Partial);
        assert!(
            report
                .completion
                .reasons
                .contains(&fallow_output::MutationIncompleteReason::WorktreeChanged)
        );
    }

    #[test]
    fn the_embedded_companion_runs_bun_test_against_the_fixture_end_to_end() {
        use crate::mutation::discovery::RuntimeKind;
        let Some(package) = child_runner_package("bun-test", RuntimeKind::Bun) else {
            return;
        };
        let (_project, root) = fixture_repository(
            &package.join("test/fixtures/bun-basic"),
            &[
                "package.json",
                "bunfig.toml",
                "src/math.ts",
                "test/math.test.ts",
            ],
        );

        let report = run_mutation(&options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        ))
        .expect("the run completes");

        let runner = report.runner.as_ref().expect("a runner ran");
        assert_eq!(runner.name, "bun-test");
        assert_eq!(runner.runtime.name, "bun");
        assert_math_statuses(&report);
    }

    /// The fixture of #3596: the root Vitest config includes only the unit
    /// test, and a second config includes the integration test. The runner
    /// does not list the integration test, so its tests never run.
    fn two_config_project(package: &Path, root_include: &str) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(project.path()).expect("root");
        let files = [
            (
                "package.json",
                r#"{"name":"mutation-discovery-repro","private":true,"type":"module","scripts":{"test":"vitest run","test:integration":"vitest run --config vitest.integration.config.mjs"},"devDependencies":{"vitest":"5.0.5"}}"#
                    .to_owned(),
            ),
            (
                "src/math.ts",
                "export const add = (a: number, b: number): number => a + b;\n".to_owned(),
            ),
            (
                "test/unit.test.ts",
                "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\ntest(\"nonnegative\", () => { expect(add(2, 2)).toBeGreaterThanOrEqual(0); });\n"
                    .to_owned(),
            ),
            (
                "test/integration.test.ts",
                "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\ntest(\"adds exactly\", () => { expect(add(2, 2)).toBe(4); });\n"
                    .to_owned(),
            ),
            (
                "vitest.config.mjs",
                format!("export default {{ test: {{ include: [\"{root_include}\"] }} }};\n"),
            ),
            (
                "vitest.integration.config.mjs",
                "export default { test: { include: [\"test/integration.test.ts\"] } };\n"
                    .to_owned(),
            ),
            (".gitignore", "node_modules\n".to_owned()),
        ];
        for (file, content) in files {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(&target, content).expect("write");
        }
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(
            package.join("node_modules/vitest"),
            root.join("node_modules/vitest"),
        )
        .expect("symlink");
        commit_all(&root);
        (project, root)
    }

    fn arithmetic_run(root: &Path) -> fallow_output::MutationReport {
        let mut run = options(
            root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        );
        run.operators = Some(vec![fallow_engine::mutation::Operator::ArithmeticOperator]);
        run_mutation(&run).expect("the run completes")
    }

    fn has_discovery_error(report: &fallow_output::MutationReport) -> bool {
        report.errors.iter().any(|error| {
            error.code == "test-files-not-discovered"
                && error.message.contains("test/integration.test.ts")
        })
    }

    #[test]
    fn a_test_file_that_vitest_does_not_list_makes_the_run_partial() {
        use fallow_output::MutationIncompleteReason;
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = two_config_project(&package, "test/unit.test.ts");
        let report = arithmetic_run(&root);
        assert!(has_discovery_error(&report), "{:#?}", report.errors);
        assert!(
            report
                .mutants
                .iter()
                .any(|mutant| mutant.status == MutantStatus::Survived),
            "{:#?}",
            report.mutants
        );
        assert_eq!(report.completion.status, MutationCompletionStatus::Partial);
        assert_eq!(
            report.completion.reasons,
            vec![MutationIncompleteReason::TestFilesNotDiscovered]
        );

        // No listed test reaches the mutant, so the survivor list is empty.
        // The list is still not conclusive.
        let (_project, root) = two_config_project(&package, "test/missing.test.ts");
        let report = arithmetic_run(&root);
        assert!(has_discovery_error(&report), "{:#?}", report.errors);
        assert!(
            report
                .mutants
                .iter()
                .all(|mutant| mutant.status == MutantStatus::NoCoverage),
            "{:#?}",
            report.mutants
        );
        assert_eq!(report.completion.status, MutationCompletionStatus::Partial);
        assert_eq!(
            report.completion.reasons,
            vec![MutationIncompleteReason::TestFilesNotDiscovered]
        );

        // The control: the root config lists both tests, and the run is
        // complete.
        let (_project, root) = two_config_project(&package, "test/*.test.ts");
        let report = arithmetic_run(&root);
        assert!(!has_discovery_error(&report), "{:#?}", report.errors);
        assert_eq!(
            report.completion.status,
            MutationCompletionStatus::Complete,
            "{report:#?}"
        );
    }

    /// #3598: `runner_config` selects the integration config of the #3596
    /// fixture. Its exact test kills the arithmetic mutant that the unit
    /// test of the root config lets survive. The unit test is not in the
    /// selected config, so the report still names it as not discovered.
    #[test]
    fn a_selected_vitest_config_runs_its_tests() {
        use fallow_output::MutationIncompleteReason;
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = two_config_project(&package, "test/unit.test.ts");
        let mut run = options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        );
        run.operators = Some(vec![fallow_engine::mutation::Operator::ArithmeticOperator]);
        run.runner_config = Some(PathBuf::from("vitest.integration.config.mjs"));
        let report = run_mutation(&run).expect("the run completes");
        assert!(
            !report.mutants.is_empty()
                && report
                    .mutants
                    .iter()
                    .all(|mutant| mutant.status == MutantStatus::Killed),
            "{:#?}",
            report.mutants
        );
        assert!(
            report.errors.iter().any(|error| {
                error.code == "test-files-not-discovered"
                    && error.message.contains("test/unit.test.ts")
            }),
            "{:#?}",
            report.errors
        );
        assert_eq!(
            report.completion.reasons,
            vec![MutationIncompleteReason::TestFilesNotDiscovered]
        );
    }

    /// The selected config file is in the result cache key: a changed
    /// config runs the mutant again.
    #[test]
    fn a_changed_selected_vitest_config_is_a_cache_miss() {
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = two_config_project(&package, "test/unit.test.ts");
        let mut run = options(
            &root,
            MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        );
        run.analysis.no_cache = false;
        run.allow_dirty = true;
        run.operators = Some(vec![fallow_engine::mutation::Operator::ArithmeticOperator]);
        run.runner_config = Some(PathBuf::from("vitest.integration.config.mjs"));
        let first = run_mutation(&run).expect("the first run completes");
        assert!(first.mutants.iter().all(|mutant| !mutant.cached));
        let again = run_mutation(&run).expect("the second run completes");
        assert!(
            again.mutants.iter().all(|mutant| mutant.cached),
            "{:#?}",
            again.mutants
        );
        fs::write(
            root.join("vitest.integration.config.mjs"),
            "export default { test: { include: [\"test/integration.test.ts\"], testTimeout: 9000 } };\n",
        )
        .expect("write");
        let changed = run_mutation(&run).expect("the third run completes");
        assert!(
            changed.mutants.iter().all(|mutant| !mutant.cached),
            "{:#?}",
            changed.mutants
        );
    }
    fn matrix_project() -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().expect("project");
        let root = dunce::canonicalize(project.path()).expect("root");
        for (file, text) in [
            (
                "package.json",
                r#"{"name":"matrix-fixture","type":"module","main":"src/math.ts","scripts":{"test":"node --test"}}"#,
            ),
            (
                "src/math.ts",
                "export function add(a: number, b: number) { return a + b; }\nexport function subtract(a: number, b: number) { return a - b; }\nexport function multiply(a: number, b: number) { return a * b; }\n",
            ),
            (
                "test/math.test.ts",
                "import assert from 'node:assert/strict';\nimport {test} from 'node:test';\nimport {add, subtract} from '../src/math.ts';\ntest('A', () => { assert.equal(add(3, 2), 5); });\ntest('B', () => { assert.equal(add(3, 2), 5); assert.equal(subtract(7, 2), 5); });\n",
            ),
            (
                "src/only.ts",
                "export function double(a: number) { return a + a; }\n",
            ),
            (
                "test/multiply.test.ts",
                "import assert from 'node:assert/strict';\nimport {test} from 'node:test';\nimport {multiply} from '../src/math.ts';\nimport {double} from '../src/only.ts';\ntest('C', () => { assert.equal(multiply(3, 2), 6); assert.equal(double(3), 6); });\n",
            ),
        ] {
            let target = root.join(file);
            fs::create_dir_all(target.parent().expect("parent")).expect("directory");
            fs::write(target, text).expect("fixture");
        }
        commit_all(&root);
        (project, root)
    }

    fn assert_matrix_evidence(report: &fallow_output::MutationReport) {
        assert_eq!(report.kill_matrix.candidates, ["test/math.test.ts::A"]);
        let rows = &report.kill_matrix.tests;
        assert_eq!(
            rows.iter()
                .map(|row| row.test_id.as_str())
                .collect::<Vec<_>>(),
            [
                "test/math.test.ts::A",
                "test/math.test.ts::B",
                "test/multiply.test.ts::C"
            ]
        );
        assert_eq!(rows[0].subsuming_tests, ["test/math.test.ts::B"]);
        assert_eq!(rows[0].unique_kills, Vec::<String>::new());
        assert!(
            rows[0]
                .notes
                .iter()
                .any(|note| note == "static-test-file-only-export-reach"),
            "static test-file evidence must reach the report: {:#?}",
            rows[0]
        );
        assert!(
            !rows[0]
                .notes
                .iter()
                .any(|note| note == "observed-instrumented-file-only-test")
        );
        assert_eq!(
            rows[1].unique_kills,
            report
                .mutants
                .iter()
                .filter(|mutant| mutant.location.function.as_deref() == Some("subtract"))
                .map(|mutant| mutant.location.mutant_id.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert!(!rows[1].unique_kills.is_empty());
        assert!(!rows[2].unique_kills.is_empty());
        assert!(
            rows[2]
                .notes
                .iter()
                .any(|note| note == "observed-instrumented-file-only-test"),
            "C is the sole observed test for src/only.ts"
        );
        let add = report
            .mutants
            .iter()
            .find(|mutant| mutant.location.function.as_deref() == Some("add"))
            .expect("add mutant");
        assert_eq!(
            add.killing_tests,
            ["test/math.test.ts::A", "test/math.test.ts::B"]
        );
    }

    #[test]
    fn matrix_retains_real_adapter_killers_candidates_cache_and_resume() {
        use crate::mutation::{Operator, discovery::RuntimeKind};
        use fallow_output::MutationKillMatrixStatus;
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        let (_project, root) = matrix_project();
        let mut config = options(&root, MutationRunScope::All);
        config.operators = Some(vec![Operator::ArithmeticOperator]);
        config.kill_matrix = true;
        config.max_mutants = Some(1);
        let partial = run_mutation(&config).expect("partial matrix");
        assert_eq!(
            partial.kill_matrix.status,
            MutationKillMatrixStatus::Incomplete
        );
        assert!(partial.kill_matrix.candidates.is_empty());
        let first = partial
            .mutants
            .iter()
            .find(|result| result.status == MutantStatus::Killed)
            .expect("journaled kill");
        assert!(first.kill_matrix_complete);
        let first_id = first.location.mutant_id.clone();
        let first_killers = first.killing_tests.clone();
        config.max_mutants = None;
        config.resume = true;
        config.analysis.no_cache = false;
        let resumed = run_mutation(&config).expect("resume matrix");
        let reused = resumed
            .mutants
            .iter()
            .find(|result| result.location.mutant_id == first_id)
            .expect("resumed mutant");
        assert!(reused.resumed);
        assert_eq!(reused.killing_tests, first_killers);
        assert_eq!(
            resumed.kill_matrix.status,
            MutationKillMatrixStatus::Complete,
            "{:#?}",
            resumed.kill_matrix
        );
        assert_matrix_evidence(&resumed);
        config.resume = false;
        let cached = run_mutation(&config).expect("cached matrix");
        assert_eq!(cached.kill_matrix, resumed.kill_matrix);
        assert!(
            cached
                .mutants
                .iter()
                .all(|mutant| mutant.cached && mutant.kill_matrix_complete)
        );
        config.kill_matrix = false;
        let normal = run_mutation(&config).expect("normal mode cannot reuse matrix cache");
        assert!(normal.mutants.iter().all(|mutant| !mutant.cached));
        assert_eq!(
            normal.kill_matrix.status,
            MutationKillMatrixStatus::Unavailable
        );
    }
    #[test]
    fn target_matrix_reports_shared_and_unique_kills_of_real_adapter_runs() {
        use crate::mutation::{Operator, discovery::RuntimeKind};
        use fallow_output::{MutationKillMatrixStatus, MutationTargetOnlyKill};
        if child_runner_package("node-test", RuntimeKind::Node).is_none() {
            return;
        }
        let (_project, root) = matrix_project();
        let mut config = options(&root, MutationRunScope::All);
        config.operators = Some(vec![Operator::ArithmeticOperator]);
        config.analysis.no_cache = false;
        config.kill_matrix_targets = vec!["./test/math.test.ts::A".to_owned()];
        let one = run_mutation(&config).expect("target matrix");
        let functions_with = |report: &fallow_output::MutationReport, status: MutantStatus| {
            let mut names: Vec<String> = report
                .mutants
                .iter()
                .filter(|mutant| mutant.status == status)
                .filter_map(|mutant| mutant.location.function.clone())
                .collect();
            names.sort();
            names.dedup();
            names
        };
        assert_eq!(functions_with(&one, MutantStatus::Killed), ["add"]);
        assert_eq!(
            functions_with(&one, MutantStatus::Pruned),
            ["double", "multiply", "subtract"]
        );
        assert!(one.mutants.iter().all(|mutant| {
            mutant.status != MutantStatus::Pruned
                || mutant.prune_reason.as_deref() == Some("no-target-coverage")
        }));
        assert_eq!(
            one.kill_matrix.status,
            MutationKillMatrixStatus::Complete,
            "{:#?}",
            one.kill_matrix
        );
        assert_eq!(one.kill_matrix.candidates, ["test/math.test.ts::A"]);
        assert_eq!(one.kill_matrix.tests.len(), 1);
        assert_eq!(
            one.summary.score, None,
            "the target-first mode has no survivors, so it has no score"
        );
        assert!(
            one.functions
                .iter()
                .all(|function| function.score.is_none())
        );
        assert_eq!(
            one.kill_matrix.tests[0].target_only_kills,
            Some(Vec::new()),
            "B also kills each add mutant"
        );

        config.kill_matrix_targets = vec![
            "test/math.test.ts::A".to_owned(),
            "test/math.test.ts::B".to_owned(),
        ];
        let two = run_mutation(&config).expect("target matrix of two tests");
        assert!(
            two.mutants.iter().all(|mutant| !mutant.cached),
            "a result of other targets is no target evidence"
        );
        assert_eq!(two.kill_matrix.status, MutationKillMatrixStatus::Complete);
        assert_eq!(two.kill_matrix.candidates, ["test/math.test.ts::A"]);
        let (a, b) = (&two.kill_matrix.tests[0], &two.kill_matrix.tests[1]);
        assert!(a.unique_kills.is_empty());
        assert_eq!(
            a.target_only_kills,
            Some(
                a.kills
                    .iter()
                    .map(|mutant| MutationTargetOnlyKill {
                        mutant_id: mutant.clone(),
                        targets: vec!["test/math.test.ts::B".to_owned()],
                    })
                    .collect()
            )
        );
        assert!(!b.unique_kills.is_empty(), "only B kills subtract mutants");
        let again = run_mutation(&config).expect("cached target matrix");
        assert!(
            again
                .mutants
                .iter()
                .filter(|mutant| mutant.status != MutantStatus::Pruned)
                .all(|mutant| mutant.cached)
        );
        assert_eq!(again.kill_matrix, two.kill_matrix);
    }

    #[test]
    fn project_prefixed_ids_keep_file_provenance_and_export_notes() {
        use crate::mutation::Operator;
        let Some(package) = companion_fixture() else {
            return;
        };
        let (_project, root) = vitest_project(&package);
        for (file, text) in [
            (
                "src/math.ts",
                "export function add(a: number, b: number) { return a + b; }\n",
            ),
            (
                "test/math.test.ts",
                "import {test, expect} from 'vitest';\nimport {add} from '../src/math.ts';\ntest('A', () => expect(add(3, 2)).toBe(5));\n",
            ),
            (
                "vitest.config.mjs",
                "export default { test: { projects: [{ test: { name: 'a', include: ['test/math.test.ts'] } }, { test: { name: 'b', include: ['test/math.test.ts'] } }] } };\n",
            ),
        ] {
            fs::write(root.join(file), text).expect("fixture");
        }
        let mut config = options(&root, MutationRunScope::All);
        config.allow_dirty = true;
        config.kill_matrix = true;
        config.operators = Some(vec![Operator::ArithmeticOperator]);
        config.analysis.no_cache = false;
        let report = run_mutation(&config).expect("multi-project matrix");
        let rows = &report.kill_matrix.tests;
        assert_eq!(
            rows.iter()
                .map(|row| row.test_id.as_str())
                .collect::<Vec<_>>(),
            ["a::test/math.test.ts::A", "b::test/math.test.ts::A"]
        );
        assert_eq!(
            rows.iter().map(|row| row.file.as_str()).collect::<Vec<_>>(),
            ["test/math.test.ts", "test/math.test.ts"],
            "test ids are opaque; use the baseline file metadata"
        );
        assert_eq!(
            report.kill_matrix.candidates,
            ["a::test/math.test.ts::A", "b::test/math.test.ts::A"]
        );
        for row in rows {
            assert!(
                row.notes
                    .iter()
                    .any(|note| note == "static-test-file-only-export-reach"),
                "{row:#?}"
            );
        }
        let cached = run_mutation(&config).expect("cached multi-project matrix");
        assert_eq!(cached.kill_matrix, report.kill_matrix);
        assert!(cached.mutants.iter().all(|mutant| mutant.cached));
    }
}
