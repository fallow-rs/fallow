//! A test run of the project gives the dry-run facts and the reach record of
//! a run with reach selection, and the record of the test run drops no test
//! file that can run a mutant.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use fallow_output::{MutationReachSelectionOutput, MutationTestRunFactsOutput};

use super::project::vitest_package;
use super::reach_per_file::{Y_SOURCE, Z_SOURCE, names, project};
use crate::mutation::{
    MutationRunOptions, MutationRunScope, ReachSelectionMode, ReachSelectionSource,
};
use crate::{
    AnalysisOptions, MutationTestRunPreparation, TEST_RUN_PLAN_ENV, prepare_mutation_test_run,
    run_mutation,
};

fn options(root: &Path, reach: ReachSelectionMode) -> MutationRunOptions {
    with_source(root, reach, ReachSelectionSource::Flag)
}

fn with_source(
    root: &Path,
    reach: ReachSelectionMode,
    source: ReachSelectionSource,
) -> MutationRunOptions {
    MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/a.ts")]),
        allow_dirty: true,
        concurrency: Some(1),
        reach_selection: reach,
        reach_selection_source: source,
        ..MutationRunOptions::default()
    }
}

/// Adds the `fallow/vitest` plugin and `test` to the Vitest config.
fn with_plugin(root: &Path, test: &str) {
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let entry = dunce::canonicalize(Path::new(&manifest_dir).join("../../npm/fallow/vitest.mjs"))
        .expect("the fallow/vitest entry");
    fs::write(
        root.join("vitest.config.mjs"),
        format!(
            "import {{ fallowMutation }} from {:?};\nexport default {{ plugins: [fallowMutation()], test: {{ {test} }} }};\n",
            entry.to_string_lossy()
        ),
    )
    .expect("write");
}

/// The plan step and the test run of the project for the run of `reach`.
fn run_tests(root: &Path, reach: ReachSelectionMode) {
    let plan = prepare_mutation_test_run(&options(root, reach)).expect("the plan step");
    let MutationTestRunPreparation::Armed { plan_file, .. } = plan else {
        panic!("the plan step arms the test run: {plan:?}");
    };
    let output = Command::new("node")
        .arg(root.join("node_modules/vitest/vitest.mjs"))
        .arg("run")
        .current_dir(root)
        .env(TEST_RUN_PLAN_ENV, plan_file)
        .output()
        .expect("vitest starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The mutation run of `reach`: its reach selection and its test run use.
fn run(
    root: &Path,
    reach: ReachSelectionMode,
) -> (
    MutationReachSelectionOutput,
    Option<MutationTestRunFactsOutput>,
) {
    let report = run_mutation(&options(root, reach)).expect("the run completes");
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    let cache = report.cache.expect("the run has a cache");
    (
        cache
            .reach_selection
            .expect("the report has a reach selection"),
        cache.test_run,
    )
}

#[test]
fn the_test_run_gives_the_facts_and_the_record_of_a_run_with_reach_selection() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    with_plugin(&root, "");
    run_tests(&root, ReachSelectionMode::On);
    let (first, test_run) = run(&root, ReachSelectionMode::On);
    let test_run = test_run.expect("the run reads the test run");
    assert_eq!(test_run.refused, None, "{test_run:#?}");
    assert_eq!(test_run.used, 4, "{test_run:#?}");
    assert_eq!(first.recorded, 4, "{first:#?}");
    // Module code of `y.ts` changes. Only `y.test.ts` loads `y.ts`.
    fs::write(
        root.join("src/y.ts"),
        format!("globalThis.loaded = true;\n{Y_SOURCE}"),
    )
    .expect("write");
    let (check, _) = run(&root, ReachSelectionMode::Check);
    assert!(check.violations.is_empty(), "{check:#?}");
    assert_eq!(
        check.dropped_files,
        names(&["src/b.test.ts", "src/z.test.ts"]),
        "{check:#?}"
    );
}

#[test]
fn a_function_that_the_last_after_all_hook_of_the_test_run_enters_keeps_its_file() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    with_plugin(&root, "");
    run_tests(&root, ReachSelectionMode::On);
    let (first, _) = run(&root, ReachSelectionMode::On);
    assert_eq!(first.recorded, 4, "{first:#?}");
    fs::write(
        root.join("src/z.ts"),
        Z_SOURCE.replace("(): number => 0", "(): number => 0 * 1"),
    )
    .expect("write");
    let (check, _) = run(&root, ReachSelectionMode::Check);
    assert!(check.violations.is_empty(), "{check:#?}");
    assert!(
        !check.dropped_files.contains(&"src/z.test.ts".to_owned()),
        "z.test.ts entered `cleanup` in its `afterAll` hook: {check:#?}"
    );
    assert_eq!(
        check.kept.get("changed-entered-function"),
        Some(&1),
        "{check:#?}"
    );
}

/// The test run of `sequence` gives the facts of each test file, and no
/// test file can prove that it has each of its probes, so no file gets a
/// record.
fn gives_no_record(sequence: &str) {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    with_plugin(&root, &format!("sequence: {{ {sequence} }}"));
    run_tests(&root, ReachSelectionMode::On);
    let (first, test_run) = run(&root, ReachSelectionMode::On);
    assert_eq!(test_run.map(|facts| facts.used), Some(4));
    assert_eq!(first.recorded, 0, "{first:#?}");
}

#[test]
fn a_test_run_that_runs_its_setup_files_in_parallel_gives_no_record() {
    // A project setup file can then run after the hook of fallow.
    gives_no_record("setupFiles: \"parallel\"");
}

#[test]
fn a_test_run_with_hooks_in_list_order_gives_no_record() {
    // Only the stack order of hooks gives a record.
    gives_no_record("hooks: \"list\"");
}

/// The facts of a test run replace the dry run, so the default mode adds no
/// probes to the test run and to the mutation run on its facts. Both plans
/// are then equal, and the mutation run uses the facts of each test file.
#[test]
fn the_default_mode_gives_way_to_the_facts_of_a_test_run() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let (_dir, root) = project(&vitest);
    with_plugin(&root, "");
    let default = with_source(&root, ReachSelectionMode::On, ReachSelectionSource::Default);
    let plan = prepare_mutation_test_run(&default).expect("the plan step");
    let MutationTestRunPreparation::Armed { plan_file, .. } = plan else {
        panic!("the plan step arms the test run: {plan:?}");
    };
    let output = Command::new("node")
        .arg(root.join("node_modules/vitest/vitest.mjs"))
        .arg("run")
        .current_dir(&root)
        .env(TEST_RUN_PLAN_ENV, plan_file)
        .output()
        .expect("vitest starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = run_mutation(&default).expect("the run completes");
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    let cache = report.cache.expect("the run has a cache");
    let test_run = cache.test_run.expect("the run reads the test run");
    assert_eq!(test_run.refused, None, "{test_run:#?}");
    assert_eq!(test_run.used, 4, "{test_run:#?}");
    assert_eq!(cache.reach_selection, None, "no probes and no selection");
}
