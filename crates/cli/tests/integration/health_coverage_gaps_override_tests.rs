//! `overrides[].rules` for `coverage-gaps` (issue #5664).
//!
//! An override resolves for the path of each gap. `off` removes the gaps of
//! the file. `warn` keeps them in the report and out of the gate. `error`
//! puts them in the gate. When the top-level rule is `off`, an override
//! cannot start the detector, and fallow reports the override as
//! `override-rule-ineffective` with the `base-rule-off` reason.

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{CommandOutput, parse_json, run_fallow_in_root};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

/// The project of the finding: `src/greet.js` and `src/index.js` have no test.
fn issue_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/index.js","scripts":{"test":"node --test"}}"#,
    );
    write(
        root,
        "src/index.js",
        "export { add } from \"./math.js\";\nexport { greet } from \"./greet.js\";\n",
    );
    write(root, "src/math.js", "export const add = (a, b) => a + b;\n");
    write(
        root,
        "src/greet.js",
        "export const greet = (name) => `hi ${name}`;\n",
    );
    write(
        root,
        "src/math.test.js",
        "import { test } from \"node:test\";\n\
         import assert from \"node:assert\";\n\
         import { add } from \"./math.js\";\n\
         test(\"add\", () => assert.equal(add(1, 2), 3));\n",
    );
    dir
}

fn set_config(root: &Path, config: &Value) {
    write(root, ".fallowrc.json", &config.to_string());
}

fn health(root: &Path, extra: &[&str]) -> (CommandOutput, Value) {
    let mut args = vec!["--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root("health", root, &args);
    let json = crate::common::parse_analysis(&output);
    (output, json)
}

fn gap_files(json: &Value) -> Vec<String> {
    json["coverage_gaps"]["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|file| file["path"].as_str().expect("path").to_owned())
        .collect()
}

fn gap_exports(json: &Value) -> Vec<String> {
    json["coverage_gaps"]["exports"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|export| {
            format!(
                "{}:{}",
                export["path"].as_str().expect("path"),
                export["export_name"].as_str().expect("export name")
            )
        })
        .collect()
}

fn gate(json: &Value) -> &Value {
    &json["gate_outcomes"]["health-coverage-gaps"]
}

fn override_for(glob: &str, severity: &str) -> Value {
    json!({ "files": [glob], "rules": { "coverage-gaps": severity } })
}

#[test]
fn an_off_override_removes_the_gaps_of_the_file() {
    let dir = issue_project();
    let root = dir.path();

    set_config(root, &json!({ "rules": { "coverage-gaps": "error" } }));
    let (control, control_json) = health(root, &["--coverage-gaps"]);
    assert_eq!(control.code, 1, "control: {control_json}");
    assert_eq!(
        gap_files(&control_json),
        ["src/greet.js", "src/index.js"],
        "control: {control_json}"
    );

    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "error" },
            "overrides": [override_for("src/greet.js", "off")],
        }),
    );
    let (output, json) = health(root, &["--coverage-gaps"]);
    assert_eq!(gap_files(&json), ["src/index.js"], "{json}");
    assert_eq!(
        gap_exports(&json),
        ["src/index.js:add", "src/index.js:greet"],
        "{json}"
    );
    let summary = &json["coverage_gaps"]["summary"];
    assert_eq!(summary["runtime_files"], 2, "{json}");
    assert_eq!(summary["untested_files"], 1, "{json}");
    // `src/index.js` stays `error`, so the gate still fails.
    assert_eq!(output.code, 1, "{json}");
    assert_eq!(gate(&json)["status"], "fail", "{json}");
}

#[test]
fn an_off_override_for_every_untested_file_passes_the_gate() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "error" },
            "overrides": [override_for("src/{greet,index}.js", "off")],
        }),
    );
    let (output, json) = health(root, &["--coverage-gaps"]);
    assert!(gap_files(&json).is_empty(), "{json}");
    assert!(gap_exports(&json).is_empty(), "{json}");
    assert_eq!(output.code, 0, "{json}");
    assert_eq!(gate(&json)["status"], "pass", "{json}");
}

#[test]
fn a_warn_override_keeps_the_gaps_and_leaves_them_out_of_the_gate() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "error" },
            "overrides": [override_for("src/**", "warn")],
        }),
    );
    let (output, json) = health(root, &["--coverage-gaps"]);
    assert_eq!(gap_files(&json), ["src/greet.js", "src/index.js"], "{json}");
    assert_eq!(output.code, 0, "{json}");
    assert_eq!(gate(&json)["status"], "pass", "{json}");
}

#[test]
fn an_error_override_puts_the_gaps_of_the_file_in_the_gate() {
    let dir = issue_project();
    let root = dir.path();

    set_config(root, &json!({ "rules": { "coverage-gaps": "warn" } }));
    let (control, control_json) = health(root, &[]);
    assert_eq!(control.code, 0, "control: {control_json}");

    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "warn" },
            "overrides": [override_for("src/greet.js", "error")],
        }),
    );
    let (output, json) = health(root, &[]);
    assert_eq!(gap_files(&json), ["src/greet.js", "src/index.js"], "{json}");
    assert_eq!(output.code, 1, "{json}");
    assert_eq!(gate(&json)["status"], "fail", "{json}");

    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "warn" },
            "overrides": [
                override_for("src/greet.js", "error"),
                override_for("src/greet.js", "off"),
            ],
        }),
    );
    let (later_off, later_off_json) = health(root, &[]);
    assert_eq!(
        gap_files(&later_off_json),
        ["src/index.js"],
        "{later_off_json}"
    );
    assert_eq!(later_off.code, 0, "the later entry wins: {later_off_json}");
}

#[test]
fn an_off_override_applies_when_the_flag_starts_the_detector() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "overrides": [override_for("src/greet.js", "off")] }),
    );
    let (output, json) = health(root, &["--coverage-gaps"]);
    assert_eq!(gap_files(&json), ["src/index.js"], "{json}");
    assert_eq!(output.code, 0, "{json}");
}

#[test]
fn a_raised_override_of_a_top_level_off_rule_is_reported() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "overrides": [override_for("src/greet.js", "error")] }),
    );

    let (output, json) = health(root, &[]);
    assert!(json.get("coverage_gaps").is_none(), "{json}");
    assert_eq!(output.code, 0, "{json}");

    let dead_code = parse_json(&run_fallow_in_root(
        "dead-code",
        root,
        &["--format", "json", "--quiet"],
    ));
    let entries: Vec<(&str, &str)> = dead_code["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|diagnostic| diagnostic["kind"] == "override-rule-ineffective")
        .map(|diagnostic| {
            (
                diagnostic["rule"].as_str().expect("rule"),
                diagnostic["reason"].as_str().expect("reason"),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("untested-file", "base-rule-off"),
            ("untested-export", "base-rule-off")
        ],
        "{dead_code}"
    );
}

#[test]
fn the_combined_run_applies_the_override_to_its_gate() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "rules": { "coverage-gaps": "error" },
            "overrides": [override_for("src/{greet,index}.js", "off")],
        }),
    );
    let root_arg = root.to_string_lossy();
    let output = crate::common::run_fallow_raw(&[
        "--root",
        root_arg.as_ref(),
        "--format",
        "json",
        "--quiet",
        "--fail-on-findings",
    ]);
    let json = crate::common::parse_analysis(&output);
    assert_eq!(gate(&json)["status"], "pass", "{json}");
    assert_eq!(gate(&json)["enforced"], true, "{json}");
    assert_eq!(output.code, 0, "{json}");
}

#[test]
fn config_activates_only_the_named_coverage_rule() {
    let dir = issue_project();
    let root = dir.path();
    for (code, files) in [("untested-file", true), ("untested-export", false)] {
        set_config(root, &json!({"rules":{code:"error"}}));
        let (output, report) = health(root, &[]);
        assert_eq!(output.code, 1, "{report}");
        assert_eq!(gap_files(&report).is_empty(), !files, "{report}");
        assert_eq!(gap_exports(&report).is_empty(), files, "{report}");
    }
}

#[test]
fn migrating_v3_coverage_off_preserves_the_flag() {
    for old in ["coverage-gap", "coverage-gaps"] {
        for preserve in [false, true] {
            let dir = issue_project();
            let root = dir.path();
            let (_, reference) = health(root, &["--coverage-gaps"]);
            assert!(!gap_files(&reference).is_empty() && !gap_exports(&reference).is_empty());
            set_config(root, &json!({"rules":{old:"off"}}));
            let mut args = vec!["migrate", "v4", "--write"];
            if preserve {
                args.push("--preserve-v3-defaults");
            }
            let migration = crate::common::run_fallow_raw_in_dir(root, &args);
            assert_eq!(migration.code, 0, "{:?}", migration.stderr);
            let (output, report) = health(root, &["--coverage-gaps"]);
            assert_eq!(output.code, 0, "{report}");
            assert_eq!(gap_files(&report), gap_files(&reference));
            assert_eq!(gap_exports(&report), gap_exports(&reference));
        }
    }
}
