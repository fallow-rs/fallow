//! The default reach selection mode with a real runner (issue #5533): it
//! records with Vitest, and it gives the run and the report of an `off` mode
//! to each run that it does not cover.

use std::path::{Path, PathBuf};

use fallow_output::{
    MutationReachSelectionMode, MutationReachSelectionOutput, MutationReachSelectionSource,
    MutationReport,
};

use super::discovery::RuntimeKind;
use super::e2e_tests::end_to_end::{
    child_runner_package, companion_fixture, fixture_repository, vitest_project,
};
use crate::mutation::{
    MutationRunOptions, MutationRunScope, ReachSelectionMode, ReachSelectionSource,
};
use crate::{AnalysisOptions, run_mutation};

fn cached_options(root: &Path, source: ReachSelectionSource) -> MutationRunOptions {
    let reach_selection = match source {
        ReachSelectionSource::Default => ReachSelectionMode::On,
        ReachSelectionSource::Flag | ReachSelectionSource::Config => ReachSelectionMode::Off,
    };
    MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/math.ts")]),
        concurrency: Some(1),
        reach_selection,
        reach_selection_source: source,
        ..MutationRunOptions::default()
    }
}

fn reach_of(report: &MutationReport) -> Option<&MutationReachSelectionOutput> {
    report.cache.as_ref()?.reach_selection.as_ref()
}

/// The run directories of the mutation cache, sorted.
fn run_dirs(root: &Path) -> Vec<String> {
    let mut dirs: Vec<String> = std::fs::read_dir(root.join(".fallow/mutation/runs"))
        .expect("the runs directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    dirs.sort();
    dirs
}

#[test]
fn the_default_mode_records_the_reach_of_a_vitest_run() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);

    let report = run_mutation(&cached_options(&root, ReachSelectionSource::Default))
        .expect("the run completes");

    let reach = reach_of(&report).expect("the default mode applies to Vitest");
    assert_eq!(reach.mode, MutationReachSelectionMode::On);
    assert_eq!(reach.source, MutationReachSelectionSource::Default);
    assert_eq!(reach.disabled, None);
    assert_eq!(reach.dropped, 0);
    assert_eq!(
        reach.kept.keys().collect::<Vec<_>>(),
        vec!["no-record"],
        "{reach:#?}"
    );
    assert!(reach.recorded > 0, "the run writes a record: {reach:#?}");
}

/// A default mode run of a runner that the default does not cover has the
/// run directory and the cache keys of an `off` run: each result and each
/// dry run of the `off` run is a hit, and the run adds no run directory.
fn assert_default_mode_is_an_off_run(root: &Path, runner: &str) {
    let off = run_mutation(&cached_options(root, ReachSelectionSource::Flag))
        .expect("the off run completes");
    assert_eq!(off.runner.as_ref().map(|r| r.name.as_str()), Some(runner));
    assert!(reach_of(&off).is_none(), "an off run has no reach object");
    let off_cache = off.cache.as_ref().expect("the cache is on");
    assert!(
        off_cache.stored > 0 && off_cache.dry_run_stored > 0,
        "{off_cache:#?}"
    );
    let off_dirs = run_dirs(root);

    let default = run_mutation(&cached_options(root, ReachSelectionSource::Default))
        .expect("the default run completes");

    assert_eq!(run_dirs(root), off_dirs, "the same run directory");
    let cache = default.cache.as_ref().expect("the cache is on");
    assert_eq!(cache.hits, off_cache.stored, "the same result keys");
    assert_eq!(
        cache.dry_run_hits, off_cache.dry_run_stored,
        "the same dry-run keys"
    );
    assert_eq!(cache.dry_run_misses, 0);
    assert!(
        reach_of(&default).is_none(),
        "a run that the default does not cover reports as an off run: {:#?}",
        reach_of(&default)
    );
}

#[test]
fn the_default_mode_gives_a_node_test_run_the_run_of_an_off_mode() {
    let Some(package) = child_runner_package("node-test", RuntimeKind::Node) else {
        return;
    };
    let (_project, root) = fixture_repository(
        &package.join("test/fixtures/node-basic"),
        &["package.json", "src/math.ts", "test/math.test.ts"],
    );
    assert_default_mode_is_an_off_run(&root, "node-test");
}

#[test]
fn the_default_mode_gives_a_bun_test_run_the_run_of_an_off_mode() {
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
    assert_default_mode_is_an_off_run(&root, "bun-test");
}

#[test]
fn the_default_mode_with_a_kill_matrix_target_reports_as_an_off_run() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = vitest_project(&package);
    let targets = || MutationRunOptions {
        kill_matrix_targets: vec!["test/math.test.ts".to_owned()],
        ..cached_options(&root, ReachSelectionSource::Default)
    };

    let report = run_mutation(&targets()).expect("the run completes");
    assert!(reach_of(&report).is_none(), "{:#?}", reach_of(&report));

    let explicit = run_mutation(&MutationRunOptions {
        reach_selection_source: ReachSelectionSource::Flag,
        ..targets()
    })
    .expect("the run completes");
    let reach = reach_of(&explicit).expect("an explicit mode reports why it did nothing");
    assert_eq!(reach.source, MutationReachSelectionSource::Flag);
    assert_eq!(reach.disabled.as_deref(), Some("kill-matrix-targets"));
}

/// The Vitest fixture with `isolate: false`: its workers keep the modules of
/// one test file for the next one.
fn shared_modules_project(package: &Path) -> (tempfile::TempDir, PathBuf) {
    let (project, root) = vitest_project(package);
    std::fs::write(
        root.join("vitest.config.mjs"),
        "export default {\n  test: {\n    include: [\"test/**/*.test.ts\"],\n    setupFiles: [\"./test/user-setup.ts\"],\n    isolate: false,\n  },\n};\n",
    )
    .expect("write");
    fallow_engine::git_fixture::fixture_git(&root, &["commit", "-q", "-am", "no isolate"]);
    (project, root)
}

#[test]
fn the_default_mode_learns_that_the_workers_share_modules_and_then_adds_no_probes() {
    let Some(package) = companion_fixture() else {
        return;
    };
    let (_project, root) = shared_modules_project(&package);

    let first = run_mutation(&cached_options(&root, ReachSelectionSource::Default))
        .expect("the first run completes");
    let reach = reach_of(&first).expect("the first run paid for the probes");
    assert_eq!(reach.source, MutationReachSelectionSource::Default);
    assert_eq!(reach.disabled.as_deref(), Some("runner-shares-modules"));
    let probed_dirs = run_dirs(&root);

    let second = run_mutation(&cached_options(&root, ReachSelectionSource::Default))
        .expect("the second run completes");
    assert!(reach_of(&second).is_none(), "{:#?}", reach_of(&second));
    let second_dirs = run_dirs(&root);
    assert_ne!(second_dirs, probed_dirs, "the second run has no probes");

    let off = run_mutation(&cached_options(&root, ReachSelectionSource::Flag))
        .expect("the off run completes");
    assert!(reach_of(&off).is_none());
    assert_eq!(
        run_dirs(&root),
        second_dirs,
        "the run directory of an off run"
    );
    let cache = off.cache.as_ref().expect("the cache is on");
    assert_eq!(cache.dry_run_misses, 0, "the dry-run keys of an off run");

    let explicit = run_mutation(&MutationRunOptions {
        reach_selection_source: ReachSelectionSource::Flag,
        ..cached_options(&root, ReachSelectionSource::Default)
    })
    .expect("the explicit run completes");
    let reach = reach_of(&explicit).expect("an explicit mode reports on each run");
    assert_eq!(reach.disabled.as_deref(), Some("runner-shares-modules"));
}
