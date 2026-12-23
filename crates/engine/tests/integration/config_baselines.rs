//! The `baselines` config section names a baseline that `fallow` CLI
//! commands apply. The typed runners apply it the same way: the findings of
//! the file are hidden, and `baseline_staleness.source` is `config`.
//! `AnalysisOptions::no_baseline` turns the section off, as `--no-baseline`
//! does.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::{Path, PathBuf};

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    CombinedOptions, ComplexityOptions, DeadCodeOptions, DuplicationOptions, run_combined,
    run_dead_code, run_dead_code_with_baseline, run_duplication, run_health,
    serialize_combined_programmatic_json, serialize_dead_code_programmatic_json,
    serialize_duplication_programmatic_json, serialize_health_programmatic_json,
};
use serde_json::Value;

use crate::common::write;

pub fn dead_baseline(files: &[&str], exports: &[&str]) -> String {
    let mut section = serde_json::to_value(
        fallow_engine::baseline::BaselineData::from_results_with_identity(
            &fallow_types::results::AnalysisResults::default(),
            Path::new(""),
            fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
        ),
    )
    .unwrap();
    section["unused_files"] = serde_json::json!(files);
    section["unused_exports"] = serde_json::json!(exports);
    serde_json::json!({"version":4,"dead_code":section}).to_string()
}

/// A function with more branches than `health.maxCyclomatic: 2` allows.
const BRANCHY: &str = "export function branchy(a, b, c) {\n  if (a) { return 1; }\n  if (b) { return 2; }\n  if (c) { return 3; }\n  return 4;\n}\n";

/// A block that `src/copy-one.js` and `src/copy-two.js` both hold.
const CLONE: &str = "export function copy(items) {\n  const total = items.reduce((sum, item) => sum + item.price * item.quantity, 0);\n  const discount = total > 100 ? total * 0.1 : 0;\n  const shipping = total > 50 ? 0 : 5;\n  const tax = (total - discount) * 0.21;\n  const summary = { total, discount, shipping, tax };\n  console.log(summary.total, summary.discount, summary.shipping, summary.tax);\n  return total - discount + shipping + tax;\n}\n";

/// A project with one finding of each analysis: the unused exports `unusedA`
/// and `unusedB`, the complex function `branchy`, and one clone group.
/// `baselines` is the value of the `baselines` config section.
fn project(dir: &Path, baselines: &str) -> PathBuf {
    let root = dir.join("project");
    std::fs::create_dir_all(&root).expect("create project");
    write(
        &root,
        "package.json",
        r#"{"name":"config-baselines","private":true,"main":"src/index.js"}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        &format!(r#"{{"baselines": {baselines}, "health": {{"maxCyclomatic": 2}}}}"#),
    );
    write(
        &root,
        "src/index.js",
        "import { used, branchy } from \"./a\";\nimport { copy } from \"./copy-one\";\nimport { copy as copyTwo } from \"./copy-two\";\nconsole.log(used, branchy, copy, copyTwo);\n",
    );
    write(
        &root,
        "src/a.js",
        &format!(
            "export const used = 1;\nexport const unusedA = 2;\nexport const unusedB = 3;\n{BRANCHY}"
        ),
    );
    write(&root, "src/copy-one.js", CLONE);
    write(&root, "src/copy-two.js", CLONE);
    root
}

fn analysis(root: &Path, no_baseline: bool) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        no_baseline,
        ..AnalysisOptions::default()
    }
}

fn dead_code(root: &Path, no_baseline: bool) -> Value {
    run_dead_code(&DeadCodeOptions {
        analysis: analysis(root, no_baseline),
        ..DeadCodeOptions::default()
    })
    .and_then(serialize_dead_code_programmatic_json)
    .map(crate::common::analysis)
    .expect("run dead-code")
}

fn health(root: &Path, no_baseline: bool) -> Value {
    run_health(&ComplexityOptions {
        analysis: analysis(root, no_baseline),
        ..ComplexityOptions::default()
    })
    .and_then(serialize_health_programmatic_json)
    .map(crate::common::analysis)
    .expect("run health")
}

fn duplication(root: &Path, no_baseline: bool) -> Value {
    run_duplication(&DuplicationOptions {
        analysis: analysis(root, no_baseline),
        ..DuplicationOptions::default()
    })
    .and_then(serialize_duplication_programmatic_json)
    .map(crate::common::analysis)
    .expect("run duplication")
}

fn combined(root: &Path) -> Value {
    run_combined(&CombinedOptions {
        analysis: analysis(root, false),
        ..CombinedOptions::default()
    })
    .and_then(serialize_combined_programmatic_json)
    .map(crate::common::analysis)
    .expect("run combined")
}

fn unused_export_names(report: &Value) -> Vec<String> {
    let mut names: Vec<String> = report["unused_exports"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|finding| finding["export_name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

fn finding_names(report: &Value) -> Vec<String> {
    report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|finding| finding["name"].as_str().unwrap().to_owned())
        .collect()
}

fn clone_group_count(report: &Value) -> usize {
    report["clone_groups"].as_array().map_or(0, Vec::len)
}

pub fn health_baseline(report: &Value) -> String {
    let mut identities = serde_json::json!({});
    for finding in report["findings"].as_array().into_iter().flatten() {
        let key = format!(
            "{}\0{}",
            finding["path"].as_str().unwrap(),
            finding["name"].as_str().unwrap()
        );
        identities[key] = serde_json::json!({"complexity_critical":{"count":1}});
    }
    let settings = fallow_engine::baseline::BaselineSettings::health(
        &fallow_config::HealthConfig {
            max_cyclomatic: 2,
            ..Default::default()
        },
        fallow_engine::health::HealthThresholdOverrides::default(),
        false,
        &fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
    );
    serde_json::json!({"version":4,"health":{"settings":settings,"identity_finding_counts":identities}}).to_string()
}

fn duplication_baseline(report: &Value) -> String {
    let keys: Vec<String> = report["clone_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| {
            format!(
                "{}:{}",
                group["fingerprint"].as_str().unwrap(),
                group["instances"].as_array().unwrap().len()
            )
        })
        .collect();
    let settings = fallow_engine::baseline::BaselineSettings::duplication(
        &fallow_config::DuplicationConfig::default(),
        false,
    );
    serde_json::json!({"version":4,"duplication":{"settings":settings,"normalized_clone_fingerprints":keys}}).to_string()
}

fn assert_config_source(staleness: &Value, matched: u64) {
    assert_eq!(staleness["source"], "config", "{staleness:#}");
    assert_eq!(staleness["matched_entries"], matched, "{staleness:#}");
}

#[test]
fn programmatic_reports_use_the_configured_severity_for_the_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), "{}");
    for (severity, expected) in [("warn", 0), ("error", 1)] {
        write(
            &root,
            ".fallowrc.json",
            &serde_json::json!({"rules":{"unused-export":severity}}).to_string(),
        );
        let single = run_dead_code(&DeadCodeOptions {
            analysis: analysis(&root, false),
            ..DeadCodeOptions::default()
        })
        .and_then(serialize_dead_code_programmatic_json)
        .unwrap();
        let combined = run_combined(&CombinedOptions {
            analysis: analysis(&root, false),
            ..CombinedOptions::default()
        })
        .and_then(serialize_combined_programmatic_json)
        .unwrap();
        for report in [&single, &combined] {
            assert!(
                report["gate_outcomes"]
                    .as_object()
                    .is_some_and(|gates| !gates.is_empty())
            );
        }
        assert_eq!(single["exit_code"], expected, "{single}");
        assert_eq!(combined["exit_code"], expected, "{combined}");
        assert!(
            single["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |finding| finding["rule"] == "unused-export" && finding["severity"] == severity
                )
        );
    }
}

#[test]
fn dead_code_applies_the_dead_code_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"dead_code": "dead-code.json"}"#);
    write(
        &root,
        "dead-code.json",
        &dead_baseline(&[], &["unused-export:src/a.js:unusedA"]),
    );

    let report = dead_code(&root, false);
    assert_eq!(unused_export_names(&report), ["unusedB"], "{report:#}");
    assert_config_source(&report["baseline_staleness"], 1);
    assert_eq!(
        report["baseline"],
        serde_json::json!({ "entries": 1, "matched": 1 }),
        "{report:#}"
    );

    let report = dead_code(&root, true);
    assert_eq!(unused_export_names(&report), ["unusedA", "unusedB"]);
    assert!(report.get("baseline_staleness").is_none(), "{report:#}");
}

#[test]
fn an_explicit_baseline_wins_over_the_config_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"dead_code": "dead-code.json"}"#);
    write(
        &root,
        "dead-code.json",
        &dead_baseline(&[], &["unused-export:src/a.js:unusedA"]),
    );
    write(
        &root,
        "explicit.json",
        &dead_baseline(&[], &["unused-export:src/a.js:unusedB"]),
    );
    let options = DeadCodeOptions {
        analysis: analysis(&root, false),
        ..DeadCodeOptions::default()
    };
    let report = run_dead_code_with_baseline(&options, Some(&root.join("explicit.json")))
        .and_then(serialize_dead_code_programmatic_json)
        .map(crate::common::analysis)
        .expect("run dead-code");
    assert_eq!(unused_export_names(&report), ["unusedA"], "{report:#}");
    assert_eq!(report["baseline_staleness"]["source"], "flag", "{report:#}");
}

#[test]
fn health_applies_the_health_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), "{}");
    let unfiltered = health(&root, false);
    let names = finding_names(&unfiltered);
    assert!(names.iter().any(|name| name == "branchy"), "{unfiltered:#}");

    let root = project(dir.path(), r#"{"health": "health.json"}"#);
    write(&root, "health.json", &health_baseline(&unfiltered));
    let report = health(&root, false);
    assert!(finding_names(&report).is_empty(), "{report:#}");
    assert_eq!(
        report["summary"]["baseline_staleness"]["source"], "config",
        "{report:#}"
    );

    let report = health(&root, true);
    assert_eq!(finding_names(&report), names, "{report:#}");
}

/// The advice names the file and the root, because a caller of the typed runner
/// can have another working directory.
#[test]
fn a_v3_duplication_baseline_error_names_the_file_to_convert() {
    let dir = tempfile::tempdir().unwrap();
    let root = project(dir.path(), r#"{"duplication": "duplication.json"}"#);
    write(&root, "duplication.json", r#"{"clone_groups":[]}"#);
    let error = run_duplication(&DuplicationOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            ..AnalysisOptions::default()
        },
        ..DuplicationOptions::default()
    })
    .expect_err("a v3 baseline fails the run");
    assert_eq!(error.code.as_deref(), Some("FALLOW_BASELINE_INVALID"));
    for part in [
        "fallow migrate v4 --root ",
        " --baseline duplication.json --write`",
    ] {
        assert!(error.message.contains(part), "{}", error.message);
    }
}

#[test]
fn duplication_applies_the_duplication_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), "{}");
    let unfiltered = duplication(&root, false);
    assert_eq!(clone_group_count(&unfiltered), 1, "{unfiltered:#}");

    let root = project(dir.path(), r#"{"duplication": "duplication.json"}"#);
    write(
        &root,
        "duplication.json",
        &duplication_baseline(&unfiltered),
    );
    let report = duplication(&root, false);
    assert_eq!(clone_group_count(&report), 0, "{report:#}");
    assert_config_source(&report["baseline_staleness"], 1);

    let report = duplication(&root, true);
    assert_eq!(clone_group_count(&report), 1, "{report:#}");
}

#[test]
fn combined_applies_each_key_to_its_section() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), "{}");
    let unfiltered = combined(&root);
    let health_file = health_baseline(&unfiltered["health"]);
    let duplication_file = duplication_baseline(&unfiltered["duplication"]);

    let root = project(
        dir.path(),
        r#"{"dead_code": "dead-code.json", "health": "health.json", "duplication": "duplication.json"}"#,
    );
    write(
        &root,
        "dead-code.json",
        &dead_baseline(&[], &["unused-export:src/a.js:unusedA"]),
    );
    write(&root, "health.json", &health_file);
    write(&root, "duplication.json", &duplication_file);
    let report = combined(&root);
    assert_eq!(
        unused_export_names(&report["check"]),
        ["unusedB"],
        "{report:#}"
    );
    assert_config_source(&report["check"]["baseline_staleness"], 1);
    assert_eq!(
        report["check"]["baseline"],
        serde_json::json!({ "entries": 1, "matched": 1 }),
        "{report:#}"
    );
    assert!(finding_names(&report["health"]).is_empty(), "{report:#}");
    assert_eq!(
        report["health"]["summary"]["baseline_staleness"]["source"], "config",
        "{report:#}"
    );
    assert_eq!(clone_group_count(&report["duplication"]), 0, "{report:#}");
    assert_config_source(&report["duplication"]["baseline_staleness"], 1);
}

#[test]
fn a_missing_file_fails_with_the_key_as_context() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"dead_code": "missing.json"}"#);
    let err = run_dead_code(&DeadCodeOptions {
        analysis: analysis(&root, false),
        ..DeadCodeOptions::default()
    })
    .expect_err("a missing baseline file fails the run");
    assert_eq!(
        err.code.as_deref(),
        Some("FALLOW_CONFIG_BASELINE_MISSING"),
        "{err:?}"
    );
    assert_eq!(
        err.context.as_deref(),
        Some("baselines.dead_code"),
        "{err:?}"
    );
    assert_eq!(err.exit_code, 2, "{err:?}");
    assert!(
        err.message
            .contains("fallow dead-code --save-baseline missing.json"),
        "{err:?}"
    );

    let options = DeadCodeOptions {
        analysis: analysis(&root, true),
        ..DeadCodeOptions::default()
    };
    run_dead_code(&options).expect("no_baseline reads no config key");
}

#[test]
fn a_runner_without_that_analysis_reads_no_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(
        dir.path(),
        r#"{"health": "h.json", "duplication": "x.json"}"#,
    );
    dead_code(&root, false);
}

#[test]
fn the_filtered_dead_code_runners_apply_the_dead_code_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"dead_code": "dead-code.json"}"#);
    write(
        &root,
        "dead-code.json",
        &dead_baseline(&[], &["unused-export:src/a.js:unusedA"]),
    );
    let options = DeadCodeOptions {
        analysis: analysis(&root, false),
        ..DeadCodeOptions::default()
    };
    let cycles = fallow_engine::programmatic::run_circular_dependencies(&options)
        .and_then(fallow_engine::programmatic::serialize_circular_dependencies_programmatic_json)
        .map(crate::common::analysis)
        .expect("cycles apply the key");
    let boundaries = fallow_engine::programmatic::run_boundary_violations(&options)
        .and_then(fallow_engine::programmatic::serialize_boundary_violations_programmatic_json)
        .map(crate::common::analysis)
        .expect("boundaries apply the key");
    // Each runner keeps one finding family, like a rule filter. The
    // `unused_exports` entry of the file is outside that family, so the run
    // cannot judge the file and does not call it stale.
    for report in [&cycles, &boundaries] {
        let staleness = &report["baseline_staleness"];
        assert_eq!(staleness["source"], "config", "{report:#}");
        assert_eq!(staleness["change_scoped"], true, "{report:#}");
        assert_eq!(
            staleness["scope_reasons"],
            serde_json::json!(["rule-filter"]),
            "{report:#}"
        );
    }
}

/// The typed runners read a baseline file with the size limit of the CLI, so
/// a file over the limit is refused before it is parsed.
#[test]
fn a_baseline_over_the_read_limit_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = project(dir.path(), r#"{"duplication": "duplication.json"}"#);
    let limit = usize::try_from(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES).unwrap();
    write(&root, "duplication.json", &" ".repeat(limit + 1));
    let err = run_duplication(&DuplicationOptions {
        analysis: analysis(&root, false),
        ..DuplicationOptions::default()
    })
    .expect_err("an oversized baseline is refused");
    assert_eq!(
        err.code.as_deref(),
        Some("FALLOW_BASELINE_READ_FAILED"),
        "{err:?}"
    );
}
