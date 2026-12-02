//! The `baselines` config section names a baseline that `fallow` CLI
//! commands apply. The typed runners do not apply it yet, so they refuse a
//! config that names a baseline for an analysis of the run with
//! `CONFIG_BASELINE_UNSUPPORTED`, instead of reporting findings that the CLI
//! hides.

#![expect(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::{Path, PathBuf};

use fallow_api::{
    AnalysisOptions, CONFIG_BASELINE_UNSUPPORTED, CombinedOptions, ComplexityOptions,
    DeadCodeOptions, DuplicationOptions, ProgrammaticError, run_combined, run_dead_code,
    run_dead_code_with_baseline, run_duplication, run_health,
};

use crate::common::write;

fn project(dir: &Path, baselines: &str) -> PathBuf {
    let root = dir.join("project");
    std::fs::create_dir_all(&root).expect("create project");
    write(
        &root,
        "package.json",
        r#"{"name":"config-baselines","private":true,"main":"src/index.js"}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        &format!(r#"{{"baselines": {baselines}}}"#),
    );
    write(&root, "src/index.js", "export const used = 1;\n");
    root
}

fn analysis(root: &Path) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        ..AnalysisOptions::default()
    }
}

fn assert_refused(err: &ProgrammaticError, key: &str) {
    assert_eq!(
        err.code.as_deref(),
        Some(CONFIG_BASELINE_UNSUPPORTED),
        "{err:?}"
    );
    assert_eq!(err.context.as_deref(), Some(key), "{err:?}");
    assert_eq!(err.exit_code, 2, "{err:?}");
}

#[test]
fn each_typed_runner_refuses_the_baseline_of_its_analysis() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"deadCode": "d.json"}"#);
    let dead_code = DeadCodeOptions {
        analysis: analysis(&root),
        ..DeadCodeOptions::default()
    };
    let err = run_dead_code(&dead_code).expect_err("dead-code refuses");
    assert_refused(&err, "baselines.deadCode");
    let combined = CombinedOptions {
        analysis: analysis(&root),
        ..CombinedOptions::default()
    };
    let err = run_combined(&combined).expect_err("combined refuses");
    assert_refused(&err, "baselines.deadCode");

    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"health": "h.json"}"#);
    let health = ComplexityOptions {
        analysis: analysis(&root),
        ..ComplexityOptions::default()
    };
    let err = run_health(&health).expect_err("health refuses");
    assert_refused(&err, "baselines.health");

    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"dupes": "x.json"}"#);
    let dupes = DuplicationOptions {
        analysis: analysis(&root),
        ..DuplicationOptions::default()
    };
    let err = run_duplication(&dupes).expect_err("dupes refuses");
    assert_refused(&err, "baselines.dupes");
}

#[test]
fn a_runner_without_that_analysis_does_not_refuse() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"health": "h.json", "dupes": "x.json"}"#);
    let dead_code = DeadCodeOptions {
        analysis: analysis(&root),
        ..DeadCodeOptions::default()
    };
    run_dead_code(&dead_code).expect("dead-code reads no health or dupes baseline");
}

#[test]
fn an_explicit_baseline_wins_over_the_config_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"deadCode": "d.json"}"#);
    let dead_code = DeadCodeOptions {
        analysis: analysis(&root),
        ..DeadCodeOptions::default()
    };
    let saved = root.join("explicit.json");
    write(
        &root,
        "explicit.json",
        r#"{"unused_files":[],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#,
    );
    run_dead_code_with_baseline(&dead_code, Some(&saved))
        .expect("an explicit baseline replaces the config key");
}

#[test]
fn the_filtered_dead_code_runners_refuse_the_dead_code_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"deadCode": "d.json"}"#);
    let options = DeadCodeOptions {
        analysis: analysis(&root),
        ..DeadCodeOptions::default()
    };
    let err = fallow_api::run_circular_dependencies(&options).expect_err("cycles refuse");
    assert_refused(&err, "baselines.deadCode");
    let err = fallow_api::run_boundary_violations(&options).expect_err("boundaries refuse");
    assert_refused(&err, "baselines.deadCode");
}
