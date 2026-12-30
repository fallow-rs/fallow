//! `meta.check_conclusion` and `exit_code` of the review envelopes follow the
//! enforced gates of the run (issue #7886).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use serde_json::Value;
use tempfile::TempDir;

const GITHUB: &str = "review-github";
const GITLAB: &str = "review-gitlab";

/// A branch whose one change adds a file that does not parse. No analysis
/// reports a finding, so only a gate without a finding can fail the run.
fn broken_branch() -> TempDir {
    let project = TempDir::new().expect("temp project");
    let root = project.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    for (path, content) in [
        (
            "package.json",
            r#"{"name":"review-gate-fx","version":"1.0.0","main":"src/index.ts"}"#,
        ),
        ("src/index.ts", "console.log(1);\n"),
    ] {
        std::fs::write(root.join(path), content).unwrap();
    }
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-q", "-b", "change"]);
    std::fs::write(
        root.join("src/index.ts"),
        "import './broken';\nconsole.log(1);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/broken.ts"), "const x = ;\n").unwrap();
    commit_all(root, "change");
    project
}

fn run(project: &TempDir, args: &[&str], format: &str) -> (i32, Value) {
    let root = project.path().to_str().expect("temp path is UTF-8");
    let mut all = args.to_vec();
    all.extend(["--root", root, "--quiet", "--format", format]);
    let output = run_fallow_raw(&all);
    let envelope = parse_json(&output);
    (output.code, envelope)
}

/// The live envelope and the envelope of the saved JSON report.
fn live_and_saved(project: &TempDir, args: &[&str], format: &str) -> (i32, Value, Value) {
    let (code, live) = run(project, args, format);
    let (_, report) = run(project, args, "json");
    let saved_dir = TempDir::new().expect("saved dir");
    let path = saved_dir.path().join("saved.json");
    std::fs::write(&path, report.to_string()).unwrap();
    let from = path.to_str().expect("temp path is UTF-8");
    let (render_code, saved) = run(project, &["report", "--from", from], format);
    assert_eq!(render_code, 0, "the render itself succeeds");
    (code, live, saved)
}

#[test]
fn a_failed_enforced_gate_without_a_finding_fails_the_review_conclusion() {
    let project = broken_branch();
    let stale_path = project.path().join("dead.json");
    let stale = stale_path.to_str().expect("temp path is UTF-8");
    let orphan = project.path().join("src/orphan.ts");
    std::fs::write(&orphan, "export const orphan = 1;\n").unwrap();
    run(&project, &["dead-code", "--save-baseline", stale], "json");
    std::fs::remove_file(&orphan).unwrap();
    let cases: [&[&str]; 6] = [
        &["dead-code", "--fail-on-parse-error"],
        &["health", "--fail-on-parse-error"],
        &["duplication", "--fail-on-parse-error"],
        &["--fail-on-parse-error"],
        &["audit", "--base", "main", "--fail-on-parse-error"],
        &["dead-code", "--baseline", stale, "--fail-on-stale-baseline"],
    ];
    for args in cases {
        let (code, live, saved) = live_and_saved(&project, args, GITHUB);
        assert_eq!(code, 1, "{args:?}");
        for envelope in [&live, &saved] {
            assert_eq!(envelope["meta"]["check_conclusion"], "failure", "{args:?}");
            assert_eq!(envelope["exit_code"], 1, "{args:?}");
        }

        let mut advisory = args.to_vec();
        advisory.push("--report-only");
        let (code, live, saved) = live_and_saved(&project, &advisory, GITHUB);
        assert_eq!(code, 0, "{advisory:?}");
        for envelope in [&live, &saved] {
            assert_eq!(
                envelope["meta"]["check_conclusion"], "success",
                "an unenforced gate does not fail the conclusion: {advisory:?}"
            );
            assert_eq!(envelope["exit_code"], 0, "{advisory:?}");
        }
    }
}

#[test]
fn the_brief_review_envelope_states_the_exit_code_of_the_brief() {
    let project = broken_branch();
    let audit = ["audit", "--base", "main", "--fail-on-parse-error"];
    let mut brief = audit.to_vec();
    brief.push("--brief");
    for format in [GITHUB, GITLAB] {
        let (code, live, saved) = live_and_saved(&project, &brief, format);
        assert_eq!(code, 0, "{format}");
        assert_eq!(live["exit_code"], 0, "{format}");
        assert_eq!(saved["exit_code"], 0, "{format}");

        let (code, gated) = run(&project, &audit, format);
        assert_eq!(code, 1, "{format}");
        assert_eq!(gated["exit_code"], 1, "{format}");
    }
    let (_, live) = run(&project, &brief, GITHUB);
    assert_eq!(live["meta"]["check_conclusion"], "failure");
}
