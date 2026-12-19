//! A combined run and an audit report the source problems of each analysis on
//! every run.
//!
//! A production mode per analysis gives the analyses different file sets. Dead
//! code and duplication then walk the project at the same time, and health
//! parses its own files (issue #7014).

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{commit_all, git, parse_json, required_array, run_fallow_raw_in_dir};

/// The number of runs per case. The walks overlap in another order in each
/// run.
const ROUNDS: usize = 4;

const PROBLEMS: [(&str, &[u8]); 2] = [
    ("broken.test.ts", &[0xff, 0xfe, 0x00]),
    ("syntax.ts", b"const = ;"),
];

fn write_problems(root: &Path) {
    for (file, content) in PROBLEMS {
        std::fs::write(root.join(file), content).expect("write fixture");
    }
}

fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"source-diagnostics","main":"index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(root.join("index.ts"), "export const entry = 1;\n").expect("entry");
    project
}

/// The kind and the path of each diagnostic in the report, in order.
fn diagnostics(root: &Path, pointer: &str, args: &[&str]) -> Vec<(String, String)> {
    let args = [args, &["--format", "json", "--quiet", "--no-cache"]].concat();
    let report = parse_json(&run_fallow_raw_in_dir(root, &args));
    required_array(&report, pointer)
        .iter()
        .map(|entry| {
            let text = |key: &str| entry[key].as_str().expect("a string field").to_owned();
            (text("kind"), text("path"))
        })
        .collect()
}

#[test]
fn a_combined_run_keeps_the_source_diagnostics_of_each_analysis() {
    let project = project();
    let root = project.path();
    write_problems(root);
    let alone = diagnostics(root, "/workspace_diagnostics", &["dead-code"]);
    for kind in ["source-read-failure", "source-parse-degraded"] {
        assert!(alone.iter().any(|entry| entry.0 == kind), "{alone:?}");
    }

    for production in [
        "--production-dead-code",
        "--production-dupes",
        "--production-health",
    ] {
        let run = |threads: &str| {
            let args = [production, "--threads", threads];
            diagnostics(root, "/workspace_diagnostics", &args)
        };
        let first = run("1");
        for threads in ["1", "3"] {
            for round in 0..ROUNDS {
                let entries = run(threads);
                let case = format!("{production}, threads {threads}, round {round}");
                assert_eq!(entries, first, "{case}: the same list in each run");
                for entry in &alone {
                    assert!(entries.contains(entry), "{case}: {entry:?} in {entries:?}");
                }
            }
        }
    }
}

#[test]
fn an_audit_reports_the_source_diagnostics_of_the_head_only() {
    let project = project();
    let root = project.path();
    std::fs::write(root.join("base.ts"), "const = ;").expect("base.ts");
    git(root, &["init", "-q"]);
    commit_all(root, "base");
    std::fs::remove_file(root.join("base.ts")).expect("the head has no such file");
    write_problems(root);
    commit_all(root, "head");

    for health in [None, Some("--production-health")] {
        let mut args = vec!["audit", "--base", "HEAD~1"];
        args.extend(health);
        let mut found = diagnostics(root, "/dead_code/workspace_diagnostics", &args);
        found.retain(|(kind, _)| kind.starts_with("source-"));
        assert_eq!(
            found,
            [
                (
                    "source-read-failure".to_owned(),
                    "broken.test.ts".to_owned()
                ),
                ("source-parse-degraded".to_owned(), "syntax.ts".to_owned()),
            ],
            "{health:?}"
        );
    }
}
