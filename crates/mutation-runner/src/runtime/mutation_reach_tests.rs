//! The probes of the plan in the default reach selection mode (issue #5533).
//! The plan runs no test, so these tests need no runner.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::mutation::{Planned, plan_for};
use super::run_files;
use crate::AnalysisOptions;
use crate::mutation::runner_select::Runner;
use crate::mutation::{
    MutationRunOptions, MutationRunScope, ReachSelectionMode, ReachSelectionSource,
};

/// A project with one source file and one test file. `runner` is the
/// `mutation.runner` config value, or no config file for `None`.
fn project(manifest: &str, test: &str, runner: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("dir");
    fs::create_dir_all(root.join("test")).expect("dir");
    fs::write(root.join("package.json"), manifest).expect("write");
    fs::write(
        root.join("src/math.ts"),
        "export function add(a: number, b: number) {\n  return a + b;\n}\n",
    )
    .expect("write");
    fs::write(root.join("test/math.test.ts"), test).expect("write");
    if let Some(runner) = runner {
        fs::write(
            root.join(".fallowrc.json"),
            format!("{{ \"mutation\": {{ \"runner\": \"{runner}\" }} }}\n"),
        )
        .expect("write");
    }
    dir
}

const VITEST_MANIFEST: &str =
    r#"{"name":"p","type":"module","devDependencies":{"vitest":"4.1.0"}}"#;
const VITEST_TEST: &str = "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\n\ntest(\"add\", () => {\n  expect(add(1, 2)).toBe(3);\n});\n";
const NODE_MANIFEST: &str = r#"{"name":"p","type":"module","scripts":{"test":"node --test"}}"#;
const NODE_TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { add } from \"../src/math.ts\";\n\ntest(\"add\", () => {\n  assert.equal(add(1, 2), 3);\n});\n";

fn plan(root: &Path, mode: ReachSelectionMode, source: ReachSelectionSource) -> Planned {
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        reach_selection: mode,
        reach_selection_source: source,
        ..MutationRunOptions::default()
    };
    plan_for(&options, |_, _| Ok(())).expect("the plan")
}

fn default_plan(root: &Path) -> Planned {
    plan(root, ReachSelectionMode::On, ReachSelectionSource::Default)
}

fn off_plan(root: &Path) -> Planned {
    plan(root, ReachSelectionMode::Off, ReachSelectionSource::Flag)
}

/// The path and code of each file of the run directory.
fn run_dir_files(planned: &Planned) -> Vec<(String, String)> {
    run_files(&planned.plan)
        .iter()
        .map(|file| (file.path.to_owned(), file.code.to_owned()))
        .collect()
}

#[test]
fn the_default_mode_probes_a_vitest_plan() {
    for runner in [None, Some("vitest")] {
        let dir = project(VITEST_MANIFEST, VITEST_TEST, runner);
        let planned = default_plan(dir.path());
        assert_eq!(planned.runner, Runner::Vitest);
        assert!(planned.plan.probes.is_some(), "runner config {runner:?}");
    }
}

#[test]
fn the_default_mode_gives_another_runner_the_plan_of_an_off_mode() {
    // `None` detects node:test after the plan, `node-test` and `bun-test`
    // select the runner before the plan.
    for runner in [None, Some("node-test"), Some("bun-test")] {
        let dir = project(NODE_MANIFEST, NODE_TEST, runner);
        let planned = default_plan(dir.path());
        assert_ne!(planned.runner, Runner::Vitest);
        assert!(planned.plan.probes.is_none(), "runner config {runner:?}");
        assert!(planned.plan.config_support_files.is_empty());
        assert_eq!(
            run_dir_files(&planned),
            run_dir_files(&off_plan(dir.path())),
            "runner config {runner:?}"
        );
    }
}

#[test]
fn an_explicit_mode_probes_the_plan_of_a_node_test_runner() {
    for source in [ReachSelectionSource::Flag, ReachSelectionSource::Config] {
        let dir = project(NODE_MANIFEST, NODE_TEST, Some("node-test"));
        let planned = plan(dir.path(), ReachSelectionMode::On, source);
        assert_eq!(planned.runner, Runner::NodeTest);
        assert!(planned.plan.probes.is_some(), "{source:?}");
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = fallow_engine::git_fixture::fixture_git_command(root)
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

/// Writes the `latest.json` of a test run plan step at `head`.
fn write_latest(root: &Path, head: Option<&str>) {
    let runs = root.join(".fallow/mutation/test-runs");
    fs::create_dir_all(&runs).expect("dir");
    let latest = serde_json::json!({ "plan_id": "p", "head": head });
    fs::write(runs.join("latest.json"), latest.to_string()).expect("write");
}

/// The facts of a test run replace the dry run, so the default mode adds no
/// probes when a test run planned at this commit. The plan is then equal to
/// the plan of the test run, which plans without the default mode.
#[test]
fn the_default_mode_adds_no_probes_after_a_test_run_of_the_same_commit() {
    let dir = project(VITEST_MANIFEST, VITEST_TEST, None);
    let root = dir.path();
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);
    let head = fallow_engine::repo_refs::head_sha(root)
        .expect("head")
        .expect("a commit");

    write_latest(root, Some("0000000000000000000000000000000000000000"));
    assert!(
        default_plan(root).plan.probes.is_some(),
        "a test run of another commit gives no facts for this run"
    );

    write_latest(root, Some(&head));
    let planned = default_plan(root);
    assert!(planned.plan.probes.is_none());
    assert_eq!(run_dir_files(&planned), run_dir_files(&off_plan(root)));
    for source in [ReachSelectionSource::Flag, ReachSelectionSource::Config] {
        let planned = plan(root, ReachSelectionMode::On, source);
        assert!(
            planned.plan.probes.is_some(),
            "an explicit mode stays: {source:?}"
        );
    }
}

#[test]
fn the_test_run_step_plans_without_the_default_mode() {
    use super::super::mutation_test_run::without_default_reach;
    let options = |mode, source| MutationRunOptions {
        reach_selection: mode,
        reach_selection_source: source,
        ..MutationRunOptions::default()
    };
    let default = without_default_reach(&options(
        ReachSelectionMode::On,
        ReachSelectionSource::Default,
    ));
    assert_eq!(default.reach_selection, ReachSelectionMode::Off);
    for source in [ReachSelectionSource::Flag, ReachSelectionSource::Config] {
        for mode in [ReachSelectionMode::On, ReachSelectionMode::Check] {
            assert_eq!(
                without_default_reach(&options(mode, source)).reach_selection,
                mode,
                "an explicit mode stays: {source:?}"
            );
        }
    }
}

#[test]
fn the_init_request_names_the_probed_files_with_no_mutant() {
    let test = "import { expect, test } from \"vitest\";\nimport { add } from \"../src/math\";\nimport { twice } from \"../src/helper\";\n\ntest(\"add\", () => {\n  expect(twice(add(1, 2))).toBe(6);\n});\n";
    let dir = project(VITEST_MANIFEST, test, Some("vitest"));
    let root = dir.path();
    fs::write(
        root.join("src/helper.ts"),
        "export function twice(a: number) {\n  return a * 2;\n}\n",
    )
    .expect("write");
    let run_dir = crate::mutation::run_dir::RunDir {
        dir: root.join(".run"),
        content_hash: String::new(),
        path_map: std::collections::BTreeMap::new(),
    };
    let on = plan(root, ReachSelectionMode::On, ReachSelectionSource::Flag);
    let init = super::super::mutation::init_request(&on, root, &run_dir);
    assert_eq!(init.options.probe_only_files, ["src/helper.ts"]);
    let off = off_plan(root);
    let init = super::super::mutation::init_request(&off, root, &run_dir);
    assert!(init.options.probe_only_files.is_empty());
}

#[test]
fn a_custom_runner_config_and_its_imports_enter_config_support_files() {
    let dir = project(VITEST_MANIFEST, VITEST_TEST, Some("vitest"));
    let root = dir.path();
    fs::create_dir_all(root.join("config")).expect("dir");
    fs::write(
        root.join("config/helper.ts"),
        "export const env = { DO_CHECK: \"no\" };\n",
    )
    .expect("write");
    fs::write(
        root.join("config/alt.ts"),
        "import { env } from \"./helper\";\nexport default { test: { env } };\n",
    )
    .expect("write");
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        runner_config: Some(PathBuf::from("config/alt.ts")),
        reach_selection: ReachSelectionMode::On,
        reach_selection_source: ReachSelectionSource::Flag,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&options, |_, _| Ok(())).expect("the plan");
    assert!(
        planned
            .plan
            .config_support_files
            .iter()
            .any(|path| path == "config/alt.ts"),
        "{:?}",
        planned.plan.config_support_files
    );
    assert!(
        planned
            .plan
            .config_support_files
            .iter()
            .any(|path| path == "config/helper.ts"),
        "{:?}",
        planned.plan.config_support_files
    );
}

#[test]
fn an_ignored_custom_runner_config_still_walks_its_relative_imports() {
    let dir = project(VITEST_MANIFEST, VITEST_TEST, Some("vitest"));
    let root = dir.path();
    fs::write(
        root.join(".fallowrc.json"),
        "{\"ignorePatterns\":[\"config/**\"],\"mutation\":{\"runner\":\"vitest\"}}\n",
    )
    .expect("write");
    fs::create_dir_all(root.join("config")).expect("dir");
    fs::write(
        root.join("config/env.ts"),
        "export const env = { DO_CHECK: \"no\" };\n",
    )
    .expect("write");
    fs::write(
        root.join("config/alt.ts"),
        "import { env } from \"./env\";\nexport default { test: { env } };\n",
    )
    .expect("write");
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        runner_config: Some(PathBuf::from("config/alt.ts")),
        reach_selection: ReachSelectionMode::On,
        reach_selection_source: ReachSelectionSource::Flag,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&options, |_, _| Ok(())).expect("the plan");
    for expected in ["config/alt.ts", "config/env.ts"] {
        assert!(
            planned
                .plan
                .config_support_files
                .iter()
                .any(|path| path == expected),
            "missing {expected} from config_support_files: {:?}",
            planned.plan.config_support_files
        );
        assert!(
            planned
                .plan
                .support_files
                .iter()
                .any(|path| path == expected),
            "missing {expected} from support_files: {:?}",
            planned.plan.support_files
        );
    }
}
