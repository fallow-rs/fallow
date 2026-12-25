//! `fallow_engine::programmatic::run_audit` skips a domain when `audit.deadCode`,
//! `audit.health` or `audit.duplication` is false, or when the matching
//! `AuditOptions` field is `Some(false)`, the same as `fallow audit --skip`
//! (#3381). The option wins over the config.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{AuditOptions, serialize_audit_programmatic_json};
use serde_json::Value;

use crate::common::{commit, git, run_audit, write};

fn audit(root: &Path, dead_code: Option<bool>) -> Value {
    audit_with(
        root,
        AuditOptions {
            dead_code,
            ..AuditOptions::default()
        },
    )
}

fn audit_with(root: &Path, selection: AuditOptions) -> Value {
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        css: Some(false),
        ..selection
    };
    run_audit(&options)
        .and_then(serialize_audit_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic audit")
}

/// A repository whose head commit adds one complexity warning and one unused
/// file (a dead-code error). `audit` is the `audit` config section.
fn repository(audit: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(
        &root,
        "package.json",
        r#"{"name":"dead-code-toggle","private":true}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        &format!(
            r#"{{"audit": {audit}, "entry": ["src/index.js"],
  "health": {{"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999}},
  "rules": {{"unused-file": "error", "high-cyclomatic-complexity": "warn", "high-cognitive-complexity": "warn", "high-crap-score": "warn"}}}}"#
        ),
    );
    write(&root, "src/index.js", "export const ready = true;\n");
    commit(&root, "base");
    let mut route = String::from("export const ready = true;\nexport function route(x) {\n");
    for branch in 0..20 {
        writeln!(route, "  if (x === {branch}) return {branch};").unwrap();
    }
    route.push_str("  return -1;\n}\n");
    write(&root, "src/index.js", &route);
    write(&root, "src/orphan.js", "export const orphan = 1;\n");
    commit(&root, "head");
    dir
}

fn assert_skipped(report: &Value) {
    assert_eq!(report["verdict"], "warn", "{report:#}");
    assert!(report.get("dead_code").is_none(), "{report:#}");
    assert_eq!(report["summary"]["dead_code_findings"], 0, "{report:#}");
    assert_eq!(report["summary"]["dead_code_skipped"], true, "{report:#}");
    assert_eq!(
        report["attribution"]["complexity_introduced"], 2,
        "{report:#}"
    );
}

fn assert_ran(report: &Value) {
    assert_eq!(report["verdict"], "fail", "{report:#}");
    assert!(report.get("dead_code").is_some(), "{report:#}");
    assert!(
        report["summary"].get("dead_code_skipped").is_none(),
        "{report:#}"
    );
}

#[test]
fn config_dead_code_false_skips_the_domain() {
    let dir = repository(r#"{"deadCode": false}"#);
    assert_skipped(&audit(&dir.path().join("project"), None));
}

#[test]
fn option_overrides_the_config_in_both_directions() {
    let off = repository("{}");
    assert_skipped(&audit(&off.path().join("project"), Some(false)));

    let on = repository(r#"{"deadCode": false}"#);
    assert_ran(&audit(&on.path().join("project"), Some(true)));
}

#[test]
fn health_and_duplication_follow_the_config_and_the_options() {
    let assert_health_and_duplication_skipped = |report: &Value| {
        assert!(report.get("complexity").is_none(), "{report:#}");
        assert!(report.get("duplication").is_none(), "{report:#}");
        assert!(report.get("dead_code").is_some(), "{report:#}");
        assert_eq!(report["summary"]["complexity_skipped"], true, "{report:#}");
        assert_eq!(report["summary"]["duplication_skipped"], true, "{report:#}");
        assert_eq!(report["summary"]["complexity_findings"], 0, "{report:#}");
    };

    let config = repository(r#"{"health": false, "duplication": false}"#);
    assert_health_and_duplication_skipped(&audit(&config.path().join("project"), None));

    let options = repository("{}");
    assert_health_and_duplication_skipped(&audit_with(
        &options.path().join("project"),
        AuditOptions {
            health: Some(false),
            duplication: Some(false),
            ..AuditOptions::default()
        },
    ));

    let ran = audit(&options.path().join("project"), None);
    assert!(ran.get("complexity").is_some(), "{ran:#}");
    assert!(
        ran["summary"].get("complexity_skipped").is_none(),
        "{ran:#}"
    );
}

#[test]
fn duplication_enabled_false_is_the_default_of_the_duplication_domain() {
    // `repository` puts its argument after `"audit": `, so each text closes
    // that section and adds the `duplication` section.
    let off = repository(r#"{}, "duplication": {"enabled": false}"#);
    let skipped = audit(&off.path().join("project"), None);
    assert!(skipped.get("duplication").is_none(), "{skipped:#}");
    assert_eq!(
        skipped["summary"]["duplication_skipped"], true,
        "{skipped:#}"
    );

    let from_option = audit_with(
        &off.path().join("project"),
        AuditOptions {
            duplication: Some(true),
            ..AuditOptions::default()
        },
    );
    assert!(from_option.get("duplication").is_some(), "{from_option:#}");

    let config = repository(r#"{"duplication": true}, "duplication": {"enabled": false}"#);
    let from_config = audit(&config.path().join("project"), None);
    assert!(from_config.get("duplication").is_some(), "{from_config:#}");
}

/// `audit.deadCode: false` and `duplication.enabled: false` each skip their
/// own domain in one run.
#[test]
fn audit_dead_code_false_and_duplication_enabled_false_skip_together() {
    let dir = repository(r#"{"deadCode": false}, "duplication": {"enabled": false}"#);
    let report = audit(&dir.path().join("project"), None);

    assert_skipped(&report);
    assert!(report.get("duplication").is_none(), "{report:#}");
    assert_eq!(report["summary"]["duplication_skipped"], true, "{report:#}");
}

#[test]
fn a_selection_without_any_domain_is_an_error() {
    let dir = repository(r#"{"deadCode": false, "health": false, "duplication": false}"#);
    let root = dir.path().join("project");
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_string()),
        ..AuditOptions::default()
    };
    let err = run_audit(&options).expect_err("nothing to run");
    assert_eq!(err.code.as_deref(), Some("FALLOW_AUDIT_NO_ANALYSIS"));
}

const SKIP_FLAGS: [&str; 3] = [
    "dead_code_skipped",
    "complexity_skipped",
    "duplication_skipped",
];

/// Audit the head commit against itself: a change set with no file.
fn audit_empty(root: &Path, selection: AuditOptions) -> Value {
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        css: Some(false),
        ..selection
    };
    run_audit(&options)
        .and_then(serialize_audit_programmatic_json)
        .map(crate::common::analysis)
        .expect("run the programmatic audit")
}

/// Check an empty audit: no analysis section, and exactly the `skipped`
/// flag in `summary`.
fn assert_empty_audit(report: &Value, skipped: Option<&str>) {
    assert_eq!(report["changed_files_count"], 0, "{report:#}");
    assert_eq!(report["verdict"], "pass", "{report:#}");
    for section in ["dead_code", "duplication", "complexity"] {
        assert!(report.get(section).is_none(), "`{section}`: {report:#}");
    }
    for flag in SKIP_FLAGS {
        let expected = (Some(flag) == skipped).then_some(&Value::Bool(true));
        assert_eq!(
            report["summary"].get(flag),
            expected,
            "`{flag}`: {report:#}"
        );
    }
}

/// An empty change set runs no analysis, so the JSON omits every section.
/// A skip still sets its `summary.*_skipped` flag, from an option or from
/// the config, and no other flag.
#[test]
fn empty_diff_omits_all_analysis_sections_and_keeps_skip_flags() {
    let dir = repository("{}");
    let root = dir.path().join("project");
    assert_empty_audit(&audit_empty(&root, AuditOptions::default()), None);

    let off = Some(false);
    let by_option = [
        (
            "dead_code_skipped",
            AuditOptions {
                dead_code: off,
                ..AuditOptions::default()
            },
        ),
        (
            "complexity_skipped",
            AuditOptions {
                health: off,
                ..AuditOptions::default()
            },
        ),
        (
            "duplication_skipped",
            AuditOptions {
                duplication: off,
                ..AuditOptions::default()
            },
        ),
    ];
    for (flag, selection) in by_option {
        assert_empty_audit(&audit_empty(&root, selection), Some(flag));
    }

    // `repository` puts its argument after `"audit": `.
    let by_config = [
        ("dead_code_skipped", r#"{"deadCode": false}"#),
        ("complexity_skipped", r#"{"health": false}"#),
        ("duplication_skipped", r#"{"duplication": false}"#),
        (
            "duplication_skipped",
            r#"{}, "duplication": {"enabled": false}"#,
        ),
    ];
    for (flag, audit) in by_config {
        let dir = repository(audit);
        let report = audit_empty(&dir.path().join("project"), AuditOptions::default());
        assert_empty_audit(&report, Some(flag));
    }
}
