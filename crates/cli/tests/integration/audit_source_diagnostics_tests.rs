//! The root `workspace_diagnostics` of an audit is the complete list of the run
//! (issue #7028).
//! The root of an audit and of bare `fallow` says that the run is empty only when
//! no analysis had a source file.

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use serde_json::Value;

use crate::common::{commit_all, git, parse_json, run_fallow_raw_in_dir_with_env};

/// Test files that an analysis cannot read, cannot parse in full or skips. A
/// production walk leaves test files out.
const BAD: [(&str, &[u8]); 3] = [
    ("broken.test.ts", &[0xff, 0xfe, 0x00]),
    ("large.test.ts", &[b' '; 1_100_000]),
    ("syntax.test.ts", b"const = ;"),
];

/// A base commit with one bad file that the head removes and one that the head
/// repairs, and a head commit that adds `files`.
fn repository(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let write = |file: &str, content: &[u8]| {
        std::fs::write(root.join(file), content).expect("write fixture");
    };
    write("package.json", br#"{"name":"audit","main":"index.ts"}"#);
    write("index.ts", b"export const entry = 1;\n");
    write("removed.test.ts", b"const = ;");
    write("repaired.test.ts", b"const = ;");
    git(root, &["init", "-q"]);
    commit_all(root, "base");
    std::fs::remove_file(root.join("removed.test.ts")).expect("remove the file");
    write("repaired.test.ts", b"export {};\n");
    for (file, content) in files {
        write(file, content);
    }
    commit_all(root, "head");
    project
}

/// A repository whose head commit adds `file` to a manifest.
fn small_repository(file: &str, content: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::write(root.join("package.json"), r#"{"name":"audit"}"#).expect("write manifest");
    git(root, &["init", "-q"]);
    commit_all(root, "base");
    std::fs::write(root.join(file), content).expect("write fixture");
    commit_all(root, "head");
    project
}

fn audit(root: &Path, args: &[&str]) -> Value {
    audit_with_env(root, args, &[])
}

fn audit_with_env(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Value {
    let common = [
        "audit",
        "--base",
        "HEAD~1",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--max-file-size",
        "1",
    ];
    parse_json(&run_fallow_raw_in_dir_with_env(
        root,
        &[&common, args].concat(),
        env,
    ))
}

/// The kind and the path of each entry for a source file, in report order.
fn source_entries(list: &Value) -> Vec<(&str, &str)> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let text = |key: &str| entry[key].as_str().expect("a string field");
            (text("kind"), text("path"))
        })
        .filter(|(kind, _)| kind.starts_with("source-") || *kind == "skipped-large-file")
        .collect()
}

const READ: (&str, &str) = ("source-read-failure", "broken.test.ts");
const SKIPPED: (&str, &str) = ("skipped-large-file", "large.test.ts");
const PARSED: (&str, &str) = ("source-parse-degraded", "syntax.test.ts");

const EMPTY: &str = "no-source-files-analyzed";

/// The number of root entries that say that the run is empty.
fn empty_entries(report: &Value) -> usize {
    let entries = report["workspace_diagnostics"].as_array();
    entries
        .into_iter()
        .flatten()
        .filter(|entry| entry["kind"] == EMPTY)
        .count()
}

/// The entries at the root. No entry is there twice, and no section has a list.
fn complete_root(report: &Value) -> &Value {
    let root = &report["workspace_diagnostics"];
    let entries = root.as_array().expect("the root has a list");
    for (index, entry) in entries.iter().enumerate() {
        assert!(!entries[..index].contains(entry), "{entry} twice");
    }
    for section in ["dead_code", "duplication", "health"] {
        assert!(report[section].get("workspace_diagnostics").is_none());
    }
    root
}

#[test]
fn the_root_is_the_complete_list_of_each_selection() {
    let project = repository(&BAD);
    let root = project.path();
    for (selection, expected) in [
        (&[][..], &[READ, SKIPPED, PARSED][..]),
        (&["--production-dead-code"], &[READ, SKIPPED, PARSED]),
        (&["--production-duplication"], &[READ, SKIPPED, PARSED]),
        (&["--production-health"], &[READ, SKIPPED, PARSED]),
        (&["--only-analyses", "dead-code"], &[READ, SKIPPED, PARSED]),
        (&["--only-analyses", "health"], &[READ, SKIPPED, PARSED]),
        (&["--skip-analyses", "dead-code"], &[READ, SKIPPED, PARSED]),
        // The duplication analysis does not read test files by default.
        (
            &["--production-dead-code", "--production-health"],
            &[SKIPPED],
        ),
        (&["--only-analyses", "duplication"], &[SKIPPED]),
    ] {
        let reports = ["1", "3"].map(|threads| {
            let args = [selection, &["--threads", threads]].concat();
            let report = audit(root, &args);
            assert_eq!(source_entries(complete_root(&report)), expected, "{args:?}");
            report["workspace_diagnostics"].clone()
        });
        assert_eq!(reports[0], reports[1], "{selection:?}");
    }
}

/// Whether the empty-analysis gate of the GitHub Action and the GitLab template
/// fails the run.
fn empty_gate_fails(report: &Value) -> bool {
    let gate = &report["gate_outcomes"]["empty-analysis"];
    gate["status"] == "fail" && gate["enforced"] == true
}

/// The environment of the empty-analysis gate in both CI integrations.
const CI_GATE: [(&str, &str); 2] = [
    ("FALLOW_CI_FINDINGS", "false"),
    ("FALLOW_CI_EMPTY_ANALYSIS", "true"),
];

#[test]
fn the_root_says_that_the_run_is_empty_only_when_each_analysis_is() {
    let entry = |content| {
        let project = small_repository("only.test.ts", content);
        let manifest = r#"{"name":"audit","main":"only.test.ts"}"#;
        std::fs::write(project.path().join("package.json"), manifest).expect("write manifest");
        commit_all(project.path(), "entry");
        project
    };
    let valid = entry("console.log(1);\n");
    let invalid = entry("const = ;");
    let empty = small_repository("README.md", "text");
    let notice = ("FALLOW_PRODUCTION", "maybe");
    for (project, args, expected) in [
        // One analysis is empty and another one read the test file.
        (&valid, &["--production-health"][..], 0),
        (&valid, &["--production-duplication"], 0),
        (&valid, &["--production-dead-code"], 0),
        (&invalid, &["--production-dead-code"], 0),
        (
            &valid,
            &["--skip-analyses", "dead-code", "--production-health"],
            0,
        ),
        // No analysis has a source file.
        (&valid, &["--production"], 1),
        (&empty, &[], 1),
        (&empty, &["--production-health"], 1),
        (&empty, &["--only-analyses", "health"], 1),
        (&empty, &["--skip-analyses", "dead-code"], 1),
    ] {
        for env in [&CI_GATE[..], &[CI_GATE[0], CI_GATE[1], notice]] {
            let report = audit_with_env(project.path(), args, env);
            assert_eq!(empty_entries(&report), expected, "{args:?}: {report}");
            assert_eq!(empty_gate_fails(&report), expected == 1, "{args:?}");
        }
    }
}

#[test]
fn the_report_of_bare_fallow_says_that_the_run_is_empty_only_when_each_analysis_is() {
    let partial = small_repository("only.test.ts", "console.log(1);\n");
    let empty = small_repository("README.md", "text");
    for (project, args, expected) in [
        (&partial, &["--production-health"][..], 0),
        (&partial, &["--production-duplication"], 0),
        (&partial, &["--production-dead-code"], 0),
        (&partial, &["--production"], 1),
        (&empty, &[], 1),
        (&empty, &["--production-health"], 1),
        (&empty, &["--only-analyses", "health"], 1),
    ] {
        let common = ["--format", "json", "--quiet", "--no-cache"];
        let report = parse_json(&run_fallow_raw_in_dir_with_env(
            project.path(),
            &[&common, args].concat(),
            &CI_GATE,
        ));
        assert_eq!(empty_entries(&report), expected, "{args:?}: {report}");
        assert_eq!(empty_gate_fails(&report), expected == 1, "{args:?}");
    }
}

/// The entries of an audit in report order, for a project whose `health.ignore`
/// and `duplication.ignore` globs match no file. The engine test has the same
/// lists.
const IGNORE_LISTS: [(&str, &[(&str, &str)]); 3] = [
    (
        "health",
        &[
            (".", "boundaries-not-configured"),
            (".", "health-ignore-unmatched"),
            (".", "rule-packs-not-configured"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
    (
        "duplication",
        &[
            (".", "duplication-ignore-unmatched"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
    (
        "health,duplication",
        &[
            (".", "boundaries-not-configured"),
            (".", "duplication-ignore-unmatched"),
            (".", "health-ignore-unmatched"),
            (".", "rule-packs-not-configured"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
];
const IGNORE_CONFIG: &str =
    r#"{"health":{"ignore":["nohealth/**"]},"duplication":{"ignore":["nodup/**"]}}"#;

fn paths_and_kinds(report: &Value) -> Vec<(&str, &str)> {
    let entries = report["workspace_diagnostics"].as_array();
    entries
        .into_iter()
        .flatten()
        .map(|entry| {
            (
                entry["path"].as_str().unwrap_or_default(),
                entry["kind"].as_str().unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn an_audit_without_dead_code_states_the_unmatched_ignore_globs() {
    let project = small_repository(".fallowrc.json", IGNORE_CONFIG);
    std::fs::write(project.path().join("index.ts"), "export const a = 1;\n").expect("write file");
    commit_all(project.path(), "source");
    for (selection, expected) in IGNORE_LISTS {
        let report = audit(project.path(), &["--only-analyses", selection]);
        assert_eq!(paths_and_kinds(&report), expected, "{selection}");
    }
}
