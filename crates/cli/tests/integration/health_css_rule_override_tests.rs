//! `overrides[].rules` for the `css-*` rules (issue #5665).
//!
//! An override resolves for the path of each styling finding. `off` removes
//! the finding. `warn` and `error` set its `effective_severity`, and the
//! audit verdict reads that severity. When the top-level rule is `off`, an
//! override cannot start the rule, and fallow reports the override as
//! `override-rule-ineffective` with the `base-rule-off` reason.

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{
    CommandOutput, commit_all, git, parse_json, run_fallow_in_root, run_fallow_raw,
};

const COMPLEX_RULE: &str = "#app .card .title { color: red; }\n";

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

/// Two stylesheets with one complex selector each.
fn css_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"c","private":true,"type":"module","main":"src/index.js"}"#,
    );
    write(
        root,
        "src/index.js",
        "import \"./a.css\";\nimport \"./b.css\";\nexport const x = 1;\n",
    );
    write(root, "src/a.css", COMPLEX_RULE);
    write(root, "src/b.css", COMPLEX_RULE);
    dir
}

fn set_config(root: &Path, config: &Value) {
    write(root, ".fallowrc.json", &config.to_string());
}

fn override_for(glob: &str, severity: &str) -> Value {
    json!({ "files": [glob], "rules": { "css-selector-complexity": severity } })
}

fn health_css(root: &Path) -> (CommandOutput, Value) {
    let output = run_fallow_in_root("health", root, &["--css", "--format", "json", "--quiet"]);
    let json = parse_json(&output);
    (output, json)
}

/// The `(path, effective_severity)` pairs of the selector findings.
fn selector_findings(json: &Value) -> Vec<(String, String)> {
    let mut findings: Vec<(String, String)> = json["styling_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["code"] == "css-selector-complexity")
        .map(|finding| {
            (
                finding["path"].as_str().expect("path").to_owned(),
                finding["effective_severity"]
                    .as_str()
                    .expect("severity")
                    .to_owned(),
            )
        })
        .collect();
    findings.sort();
    findings
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(path, severity)| ((*path).to_owned(), (*severity).to_owned()))
        .collect()
}

#[test]
fn an_off_override_removes_the_finding_of_the_matched_file() {
    let dir = css_project();
    let root = dir.path();

    let (_, control) = health_css(root);
    assert_eq!(
        selector_findings(&control),
        pairs(&[("src/a.css", "warn"), ("src/b.css", "warn")]),
        "control: {control}"
    );

    set_config(
        root,
        &json!({ "overrides": [override_for("src/a.css", "off")] }),
    );
    let (_, json) = health_css(root);
    assert_eq!(
        selector_findings(&json),
        pairs(&[("src/b.css", "warn")]),
        "{json}"
    );
}

#[test]
fn warn_and_error_overrides_set_the_effective_severity() {
    let dir = css_project();
    let root = dir.path();

    set_config(
        root,
        &json!({
            "rules": { "css-selector-complexity": "error" },
            "overrides": [override_for("src/a.css", "warn")],
        }),
    );
    let (_, lowered) = health_css(root);
    assert_eq!(
        selector_findings(&lowered),
        pairs(&[("src/a.css", "warn"), ("src/b.css", "error")]),
        "{lowered}"
    );

    set_config(
        root,
        &json!({
            "rules": { "css-selector-complexity": "warn" },
            "overrides": [override_for("src/a.css", "error")],
        }),
    );
    let (_, raised) = health_css(root);
    assert_eq!(
        selector_findings(&raised),
        pairs(&[("src/a.css", "error"), ("src/b.css", "warn")]),
        "{raised}"
    );

    set_config(
        root,
        &json!({
            "overrides": [
                override_for("src/a.css", "error"),
                override_for("src/a.css", "off"),
            ],
        }),
    );
    let (_, later_off) = health_css(root);
    assert_eq!(
        selector_findings(&later_off),
        pairs(&[("src/b.css", "warn")]),
        "the later entry wins: {later_off}"
    );
}

#[test]
fn a_raised_override_of_a_top_level_off_rule_is_reported() {
    let dir = css_project();
    let root = dir.path();
    set_config(
        root,
        &json!({
            "rules": { "css-selector-complexity": "off" },
            "overrides": [override_for("src/a.css", "error")],
        }),
    );

    let (_, json) = health_css(root);
    assert!(selector_findings(&json).is_empty(), "{json}");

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
        [("css-selector-complexity", "base-rule-off")],
        "{dead_code}"
    );
}

/// A committed project, then `src/styles.css` with a complex selector in the
/// working tree. The config turns `unused-files` off, so only the styling
/// finding can fail the verdict.
fn audit_project(config: &Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(root, "package.json", r#"{"name":"audit-css"}"#);
    write(root, "src/index.ts", "export const ok = true;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "initial");
    set_config(root, config);
    write(root, "src/styles.css", COMPLEX_RULE);
    dir
}

fn audit(root: &Path) -> (CommandOutput, Value) {
    let root_arg = root.to_string_lossy();
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root_arg.as_ref(),
        "--base",
        "HEAD",
        "--format",
        "json",
        "--quiet",
    ]);
    let json = parse_json(&output);
    (output, json)
}

#[test]
fn the_audit_verdict_follows_the_override_of_the_path() {
    let lowered = audit_project(&json!({
        "rules": { "css-selector-complexity": "error", "unused-files": "off" },
        "overrides": [override_for("src/styles.css", "warn")],
    }));
    let (output, json) = audit(lowered.path());
    assert_eq!(json["attribution"]["styling_introduced"], 1, "{json}");
    assert_ne!(json["verdict"], "fail", "{json}");
    assert_eq!(output.code, 0, "{json}");

    let raised = audit_project(&json!({
        "rules": { "css-selector-complexity": "warn", "unused-files": "off" },
        "overrides": [override_for("src/styles.css", "error")],
    }));
    let (output, json) = audit(raised.path());
    assert_eq!(json["verdict"], "fail", "{json}");
    assert_eq!(output.code, 1, "{json}");
}
