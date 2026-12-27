//! The root `analysis_coverage` of a dead-code report says whether the run saw
//! each source file, and repeats the facts that the report already carries.

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use serde_json::{Value, json};

use crate::common::{parse_json, run_fallow_raw};

fn project(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let base: [(&str, &[u8]); 3] = [
        (
            "package.json",
            br#"{"name":"coverage-view","private":true,"main":"src/index.ts"}"#,
        ),
        ("src/index.ts", b"export const value = 1;\n"),
        ("src/dead.ts", b"export const dead = 1;\n"),
    ];
    for (file, content) in base.iter().chain(files) {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create directory");
        std::fs::write(path, content).expect("write fixture");
    }
    // Without this directory, each report has a `node-modules-missing` entry.
    std::fs::create_dir(dir.path().join("node_modules")).expect("create node_modules");
    dir
}

fn report(project: &tempfile::TempDir, args: &[&str]) -> Value {
    let root = project.path().to_str().expect("temp path is UTF-8");
    let common = ["--root", root, "--format", "json", "--quiet", "--no-cache"];
    parse_json(&run_fallow_raw(&[args, &common].concat()))
}

#[test]
fn an_unreadable_file_is_a_blind_spot_of_each_dead_code_report() {
    let project = project(&[("src/unreadable.ts", &[0xff, 0xfe, 0x00])]);
    let expected = json!({
        "complete": false,
        "blind_spots": [{
            "kind": "source-read-failure",
            "origin": "workspace_diagnostic",
            "count": 1,
            "affects": ["dead-code"],
            "pointer": "/workspace_diagnostics",
        }],
    });
    for args in [
        &["dead-code"][..],
        &["dead-code", "--lean"],
        &["dead-code", "--group-by", "directory"],
    ] {
        let report = report(&project, args);
        assert_eq!(report["analysis_coverage"], expected, "{args:?}");
        assert_eq!(
            report.pointer("/workspace_diagnostics/0/kind"),
            Some(&json!("source-read-failure")),
            "{args:?}: the pointer names the detail"
        );
    }
}

#[test]
fn a_built_in_ignore_is_not_a_blind_spot() {
    let project = project(&[("build/generated.ts", b"export const built = 1;\n")]);
    let report = report(&project, &["dead-code"]);
    assert!(
        report["workspace_diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|entry| entry["kind"] == "excluded-by-default-ignore"),
        "{}",
        report["workspace_diagnostics"]
    );
    assert_eq!(
        report["analysis_coverage"],
        json!({ "complete": true, "blind_spots": [] })
    );
}

/// A section has no diagnostics of its own, so a view there would report a
/// complete analysis for a run that did not read each file.
#[test]
fn a_report_without_the_dead_code_root_has_no_coverage_view() {
    let project = project(&[("src/unreadable.ts", &[0xff, 0xfe, 0x00])]);
    for args in [&[][..], &["architecture"]] {
        let report = report(&project, args);
        assert!(
            !report.to_string().contains("analysis_coverage"),
            "{args:?}"
        );
    }
}
