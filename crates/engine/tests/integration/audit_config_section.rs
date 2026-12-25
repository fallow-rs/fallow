//! `fallow_engine::programmatic::run_audit` reads the `audit` config section as `fallow audit`
//! does: `audit.gate`, `audit.css` and `audit.cssDeep` apply when the option is
//! unset, and an explicit option wins. The baselines section applies to the head pass.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::{Path, PathBuf};

use fallow_config::AuditGate;
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    AuditOptions, CONFIG_BASELINE_MISSING, serialize_audit_programmatic_json,
};
use serde_json::Value;

use crate::common::{commit, git, run_audit, write};

fn options(root: &Path, base: &str) -> AuditOptions {
    AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some(base.to_string()),
        ..AuditOptions::default()
    }
}

fn audit(options: &AuditOptions) -> Value {
    run_audit(options)
        .and_then(serialize_audit_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic audit")
}

/// A repository whose head commit edits a file that was already unused, so
/// the only dead-code finding in the changed files is inherited. `audit` is
/// the `audit` config section.
fn inherited_finding_repository(audit: &str) -> (tempfile::TempDir, PathBuf) {
    finding_repository("audit", audit)
}

fn finding_repository(section: &str, audit: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(
        &root,
        "package.json",
        r#"{"name":"audit-gate","private":true}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        &format!(
            r#"{{"{section}": {audit}, "entry": ["src/index.js"], "rules": {{"unused-file": "error"}}}}"#
        ),
    );
    write(&root, "src/index.js", "export const ready = true;\n");
    write(&root, "src/orphan.js", "export const orphan = 1;\n");
    commit(&root, "base");
    write(&root, "src/orphan.js", "export const orphan = 2;\n");
    commit(&root, "head");
    (dir, root)
}

/// A repository whose head commit adds a raw color value (a local styling
/// finding) and an unused theme token (a cross-file styling finding).
fn styling_repository(audit: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(
        &root,
        "package.json",
        r#"{"name":"audit-css","private":true,"devDependencies":{"tailwindcss":"^4.0.0"}}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        &format!(r#"{{"audit": {audit}, "entry": ["src/index.js"]}}"#),
    );
    write(&root, "src/index.js", "export const ready = true;\n");
    write(
        &root,
        "src/styles.css",
        "@theme {\n  --color-danger: red;\n}\n",
    );
    commit(&root, "base");
    write(
        &root,
        "src/styles.css",
        "@theme {\n  --color-danger: red;\n  --shadow-glow: 0 0 8px red;\n}\n.btn { color: red; }\n",
    );
    commit(&root, "head");
    (dir, root)
}

fn styling_sub_kinds(report: &Value) -> Vec<String> {
    report["complexity"]["styling_findings"]
        .as_array()
        .map(|findings| {
            findings
                .iter()
                .filter_map(|finding| finding["sub_kind"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

const LOCAL_STYLING: &str = "raw-style-value";
const DEEP_STYLING: &str = "unused-theme-token";

#[test]
fn gate_defaults_to_new_only() {
    let (_dir, root) = inherited_finding_repository("{}");
    let report = audit(&options(&root, "HEAD~1"));
    assert_eq!(report["attribution"]["gate"], "new-only", "{report:#}");
    assert_eq!(report["verdict"], "pass", "{report:#}");
}

#[test]
fn config_gate_all_fails_on_an_inherited_finding() {
    let (_dir, root) = inherited_finding_repository(r#"{"gate": "all"}"#);
    let report = audit(&options(&root, "HEAD~1"));
    assert_eq!(report["attribution"]["gate"], "all", "{report:#}");
    assert_eq!(report["verdict"], "fail", "{report:#}");
}

#[test]
fn gate_option_overrides_the_config() {
    let (_dir, root) = inherited_finding_repository(r#"{"gate": "all"}"#);
    let report = audit(&AuditOptions {
        gate: Some(AuditGate::NewOnly),
        ..options(&root, "HEAD~1")
    });
    assert_eq!(report["attribution"]["gate"], "new-only", "{report:#}");
    assert_eq!(report["verdict"], "pass", "{report:#}");
}

/// The empty changeset short-circuits the run, but it still reports the gate
/// of the config.
#[test]
fn config_gate_applies_to_an_empty_changeset() {
    let (_dir, root) = inherited_finding_repository(r#"{"gate": "all"}"#);
    let report = audit(&options(&root, "HEAD"));
    assert_eq!(report["changed_files_count"], 0, "{report:#}");
    assert_eq!(report["attribution"]["gate"], "all", "{report:#}");
}

#[test]
fn styling_runs_local_and_deep_by_default() {
    let (_dir, root) = styling_repository("{}");
    let kinds = styling_sub_kinds(&audit(&options(&root, "HEAD~1")));
    assert!(kinds.iter().any(|kind| kind == LOCAL_STYLING), "{kinds:?}");
    assert!(kinds.iter().any(|kind| kind == DEEP_STYLING), "{kinds:?}");
}

#[test]
fn config_css_false_skips_styling() {
    let (_dir, root) = styling_repository(r#"{"css": false}"#);
    let kinds = styling_sub_kinds(&audit(&options(&root, "HEAD~1")));
    assert!(kinds.is_empty(), "{kinds:?}");
}

#[test]
fn config_css_deep_false_keeps_local_styling_only() {
    let (_dir, root) = styling_repository(r#"{"cssDeep": false}"#);
    let kinds = styling_sub_kinds(&audit(&options(&root, "HEAD~1")));
    assert!(kinds.iter().any(|kind| kind == LOCAL_STYLING), "{kinds:?}");
    assert!(!kinds.iter().any(|kind| kind == DEEP_STYLING), "{kinds:?}");
}

/// `css_deep` wins over `audit.cssDeep`, as `--css-deep` does.
#[test]
fn css_deep_option_overrides_the_config() {
    let (_dir, root) = styling_repository(r#"{"cssDeep": false}"#);
    let kinds = styling_sub_kinds(&audit(&AuditOptions {
        css_deep: Some(true),
        ..options(&root, "HEAD~1")
    }));
    assert!(kinds.iter().any(|kind| kind == DEEP_STYLING), "{kinds:?}");
}

/// `css` only turns styling off, as `--no-css` does. The CLI has no flag
/// that overrides `audit.css: false`, and neither does the option.
#[test]
fn css_option_turns_styling_off_but_not_on() {
    let (_dir, root) = styling_repository("{}");
    let kinds = styling_sub_kinds(&audit(&AuditOptions {
        css: Some(false),
        ..options(&root, "HEAD~1")
    }));
    assert!(kinds.is_empty(), "{kinds:?}");

    let (_dir, root) = styling_repository(r#"{"css": false}"#);
    let kinds = styling_sub_kinds(&audit(&AuditOptions {
        css: Some(true),
        css_deep: Some(true),
        ..options(&root, "HEAD~1")
    }));
    assert!(kinds.is_empty(), "{kinds:?}");
}

/// `fallow audit` checks the baseline keys before it looks at the
/// changeset, so a key that names a missing file fails an empty changeset
/// too. A key that names an existing file does not.
#[test]
fn config_baseline_on_an_empty_changeset_fails_only_for_a_missing_file() {
    let (_dir, root) = finding_repository("baselines", r#"{"health": "baseline.json"}"#);
    let err = run_audit(&options(&root, "HEAD")).expect_err("a missing file must fail");
    assert_eq!(
        err.code.as_deref(),
        Some(CONFIG_BASELINE_MISSING),
        "{err:?}"
    );

    write(
        &root,
        "baseline.json",
        &super::config_baselines::health_baseline(&Value::Null),
    );
    commit(&root, "baseline");
    let report = audit(&options(&root, "HEAD"));
    assert_eq!(report["changed_files_count"], 0, "{report:#}");
    assert_eq!(report["verdict"], "pass", "{report:#}");
}

#[test]
fn a_missing_config_baseline_fails_with_its_key() {
    for key in ["deadCode", "health", "duplication"] {
        let (_dir, root) =
            finding_repository("baselines", &format!(r#"{{"{key}": "baseline.json"}}"#));
        let err = run_audit(&options(&root, "HEAD~1")).expect_err("a missing file must fail");
        assert_eq!(
            err.code.as_deref(),
            Some(CONFIG_BASELINE_MISSING),
            "{key}: {err:?}"
        );
        assert_eq!(
            err.context.as_deref(),
            Some(&*format!("baselines.{key}")),
            "{err:?}"
        );
        assert_eq!(err.exit_code, 2, "{err:?}");
    }
}

/// The head pass applies `baselines.deadCode`, as `fallow audit` does.
#[test]
fn an_audit_baseline_key_hides_its_findings() {
    let (_dir, root) =
        finding_repository("baselines", r#"{"deadCode": "dead-code-baseline.json"}"#);
    let unused_files =
        |report: &Value| report["dead_code"]["unused_files"].as_array().map(Vec::len);
    write(
        &root,
        "dead-code-baseline.json",
        &super::config_baselines::dead_baseline(&[], &[]),
    );
    let unfiltered = audit(&options(&root, "HEAD~1"));
    assert_eq!(unused_files(&unfiltered), Some(1), "{unfiltered:#}");

    write(
        &root,
        "dead-code-baseline.json",
        &super::config_baselines::dead_baseline(&["unused-file:src/orphan.js"], &[]),
    );
    let report = audit(&options(&root, "HEAD~1"));
    assert_eq!(unused_files(&report), Some(0), "{report:#}");
    assert_eq!(
        report["dead_code"]["baseline_staleness"]["source"], "config",
        "{report:#}"
    );
}
