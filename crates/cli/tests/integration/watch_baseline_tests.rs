//! `fallow watch` compares each frame with the dead-code baseline of
//! `--baseline` or `baselines.deadCode`, like `fallow dead-code` (issue #7463).

use std::path::Path;

use crate::common::{copy_fixture, first_watch_frame, parse_json, run_fallow_raw};

const BASELINE: &str = "dead-code-baseline.json";

/// The `basic-project` fixture with `config` and a dead-code baseline that a
/// run with `save_args` saves.
fn project_with_baseline(config: &str, save_args: &[&str]) -> tempfile::TempDir {
    let project = copy_fixture("basic-project");
    let root = project.path().to_str().expect("utf8 path");
    let baseline = project.path().join(BASELINE);
    let mut args = vec![
        "--root",
        root,
        "dead-code",
        "--quiet",
        "--no-cache",
        "--save-baseline",
        baseline.to_str().expect("utf8 path"),
    ];
    args.extend_from_slice(save_args);
    let output = run_fallow_raw(&args);
    assert!(baseline.is_file(), "{}", output.stderr);
    std::fs::write(project.path().join(".fallowrc.json"), config).expect("write config");
    project
}

fn total_findings(frame: &serde_json::Value) -> u64 {
    frame["total_findings"]
        .as_u64()
        .expect("the frame carries total_findings")
}

/// Assert that the baseline of the frame covers every finding and that the
/// frame can judge the file.
fn assert_judged_and_clean(root: &Path, extra: &[&str]) {
    let frame = first_watch_frame(root, extra);
    assert_eq!(total_findings(&frame), 0, "{extra:?}: {frame:#}");
    let staleness = &frame["baseline_staleness"];
    assert_eq!(staleness["change_scoped"], false, "{extra:?}: {staleness}");
    assert_eq!(staleness["stale_entries"], 0, "{extra:?}: {staleness}");
}

/// A mode that the file records too does not narrow the run.
#[test]
fn watch_judges_a_baseline_saved_in_the_mode_of_the_run() {
    let project = project_with_baseline(
        r#"{"production":true,"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
        &["--production"],
    );
    assert_judged_and_clean(project.path(), &[]);

    let project = project_with_baseline(
        r#"{"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
        &["--production"],
    );
    assert_judged_and_clean(project.path(), &["--production"]);

    let project = project_with_baseline(
        r#"{"includeEntryExports":true,"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
        &["--include-entry-exports"],
    );
    assert_judged_and_clean(project.path(), &[]);
}

/// The first frame is then the error object that `fallow dead-code` prints.
#[test]
fn watch_refuses_a_baseline_saved_in_another_mode() {
    let project = project_with_baseline(
        r#"{"production":true,"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
        &[],
    );
    let root = project.path().to_str().expect("utf8 path");
    let one_shot = parse_json(&run_fallow_raw(&[
        "--root",
        root,
        "dead-code",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]));
    let frame = first_watch_frame(project.path(), &[]);
    assert_eq!(frame["exit_code"], 2, "{frame:#}");
    assert_eq!(frame["message"], one_shot["message"], "{frame:#}");
}

#[test]
fn watch_reads_the_baseline_options() {
    let project = project_with_baseline("{}", &[]);
    let baseline = project.path().join(BASELINE);
    assert_judged_and_clean(
        project.path(),
        &["--baseline", baseline.to_str().expect("utf8 path")],
    );

    let project = project_with_baseline(
        r#"{"baselines":{"deadCode":"dead-code-baseline.json"}}"#,
        &[],
    );
    let frame = first_watch_frame(project.path(), &["--no-baseline"]);
    assert!(
        total_findings(&frame) > 0,
        "--no-baseline reports every finding"
    );
    assert!(frame.get("baseline_staleness").is_none(), "{frame:#}");
}
