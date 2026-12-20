//! `fallow audit --only-analyses` / `--skip-analyses` and the `audit.deadCode`, `audit.health`
//! and `audit.duplication` config keys choose the audit sub-analyses, with the bare
//! `fallow --only-analyses` / `--skip-analyses` semantics (#3381). A skipped sub-analysis leaves
//! the verdict, and the summary marks it as skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{CommandOutput, commit_all, git, parse_analysis, parse_json, run_fallow_raw};

const BASE_CONFIG: &str = r#"{
  "entry": ["src/index.js"],
  "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999},
  "rules": {"high-cyclomatic-complexity": "warn", "high-cognitive-complexity": "warn", "high-crap-score": "warn"}
}"#;

/// `BASE_CONFIG` with an `audit` section.
fn config_with_audit(audit: &str) -> String {
    BASE_CONFIG.replacen('{', &format!(r#"{{"audit": {audit},"#), 1)
}

/// A function with `branches` early returns: cyclomatic `branches + 1`,
/// cognitive `branches`.
fn hotspot(name: &str, branches: usize) -> String {
    let mut source = format!("export function {name}(x) {{\n");
    for branch in 0..branches {
        writeln!(source, "  if (x === {branch}) return {branch};").unwrap();
    }
    source.push_str("  return -1;\n}\n");
    source
}

/// A function body long enough to form a clone group when two files hold it.
fn cloned(name: &str) -> String {
    let mut source = format!("export function {name}(items) {{\n  const out = [];\n");
    for step in 0..12 {
        writeln!(
            source,
            "  out.push(items.map((item) => item.value * {step}).filter((value) => value > {step}));"
        )
        .unwrap();
    }
    source.push_str("  return out;\n}\n");
    source
}

/// A repository whose `head` branch introduces one complexity warning, one
/// unused file (a dead-code error), one import cycle (an architecture
/// finding) and one clone group on top of a clean `main`.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-analysis-selection", "private": true}"#,
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    fs::write(dir.join("src/index.js"), "export const ready = true;\n").unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    fs::write(
        dir.join("src/index.js"),
        format!(
            "import {{ a }} from './a.js';\nimport {{ first }} from './first.js';\nimport {{ second }} from './second.js';\nexport const ready = [a, first, second];\n{}",
            hotspot("route", 20)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/a.js"),
        "import { b } from './b.js';\nexport const a = () => b;\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/b.js"),
        "import { a } from './a.js';\nexport const b = () => a;\n",
    )
    .unwrap();
    fs::write(dir.join("src/first.js"), cloned("first")).unwrap();
    fs::write(dir.join("src/second.js"), cloned("second")).unwrap();
    fs::write(dir.join("src/orphan.js"), "export const orphan = 1;\n").unwrap();
    commit_all(dir, "head change");
    tmp
}

fn audit(dir: &Path, extra: &[&str]) -> CommandOutput {
    let mut args = vec![
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--no-css",
    ];
    args.extend_from_slice(extra);
    run_fallow_raw(&args)
}

/// The JSON report of an audit that exits 0 or 1.
fn report(output: &CommandOutput) -> Value {
    assert!(
        output.code == 0 || output.code == 1,
        "audit failed. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    parse_analysis(output)
}

fn count(json: &Value, section: &str, key: &str) -> usize {
    json[section][key].as_array().map_or(0, Vec::len)
}

/// Which of the three sub-analysis blocks the report holds, and which the
/// summary marks as skipped. Each pair must agree.
fn sections(json: &Value) -> [bool; 3] {
    let present = [
        json.get("dead_code").is_some(),
        json.get("complexity").is_some(),
        json.get("duplication").is_some(),
    ];
    for (ran, marker) in present.iter().zip([
        "dead_code_skipped",
        "complexity_skipped",
        "duplication_skipped",
    ]) {
        assert_eq!(
            json["summary"][marker].as_bool().unwrap_or(false),
            !ran,
            "{marker} disagrees with the report: {json:#}"
        );
    }
    present
}

#[test]
fn every_sub_analysis_runs_by_default() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(tmp.path(), &[]);
    let json = report(&output);

    assert_eq!(output.code, 1, "{json:#}");
    assert_eq!(sections(&json), [true, true, true], "{json:#}");
    assert!(count(&json, "dead_code", "unused_files") >= 1, "{json:#}");
    assert!(
        count(&json, "dead_code", "circular_dependencies") >= 1,
        "{json:#}"
    );
    assert!(count(&json, "duplication", "clone_groups") >= 1, "{json:#}");
}

#[test]
fn skip_dead_code_leaves_complexity_and_duplication_to_decide() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(tmp.path(), &["--skip-analyses", "dead-code"]);
    let json = report(&output);

    assert_eq!(output.code, 0, "a warn verdict exits 0: {json:#}");
    assert_eq!(json["verdict"], "warn", "{json:#}");
    assert_eq!(sections(&json), [false, true, true], "{json:#}");
    assert_eq!(json["summary"]["dead_code_findings"], 0, "{json:#}");
    assert_eq!(json["attribution"]["complexity_introduced"], 2, "{json:#}");
}

#[test]
fn config_keys_match_the_skip_flag() {
    let tmp = fixture(&config_with_audit(r#"{"deadCode": false}"#));
    let json = report(&audit(tmp.path(), &[]));
    assert_eq!(sections(&json), [false, true, true], "{json:#}");

    let tmp = fixture(&config_with_audit(
        r#"{"health": false, "duplication": false}"#,
    ));
    let flag = fixture(BASE_CONFIG);
    let from_config = report(&audit(tmp.path(), &[]));
    let from_flag = report(&audit(
        flag.path(),
        &["--skip-analyses", "health,duplication"],
    ));
    for json in [&from_config, &from_flag] {
        assert_eq!(sections(json), [true, false, false], "{json:#}");
        assert_eq!(json["summary"]["complexity_findings"], 0, "{json:#}");
    }
}

#[test]
fn only_replaces_the_config_selection() {
    let tmp = fixture(&config_with_audit(r#"{"deadCode": false}"#));
    let json = report(&audit(tmp.path(), &["--only-analyses", "dead-code"]));
    assert_eq!(sections(&json), [true, false, false], "{json:#}");

    let json = report(&audit(tmp.path(), &["--only-analyses", "health"]));
    assert_eq!(sections(&json), [false, true, false], "{json:#}");
}

#[test]
fn architecture_narrows_the_dead_code_findings() {
    let tmp = fixture(BASE_CONFIG);

    let json = report(&audit(tmp.path(), &["--skip-analyses", "architecture"]));
    assert_eq!(sections(&json), [true, true, true], "{json:#}");
    assert_eq!(
        count(&json, "dead_code", "circular_dependencies"),
        0,
        "{json:#}"
    );
    assert!(count(&json, "dead_code", "unused_files") >= 1, "{json:#}");

    let json = report(&audit(tmp.path(), &["--only-analyses", "architecture"]));
    assert_eq!(sections(&json), [true, false, false], "{json:#}");
    assert!(
        count(&json, "dead_code", "circular_dependencies") >= 1,
        "{json:#}"
    );
    assert_eq!(count(&json, "dead_code", "unused_files"), 0, "{json:#}");
}

#[test]
fn a_skipped_sub_analysis_ignores_its_configured_baseline() {
    // The baseline file does not exist: a pass that read it would exit 2.
    let mut config: Value =
        serde_json::from_str(&config_with_audit(r#"{"deadCode":false}"#)).unwrap();
    config["baselines"] = serde_json::json!({"dead_code":"missing-baseline.json"});
    let tmp = fixture(&config.to_string());
    let json = report(&audit(tmp.path(), &[]));
    assert_eq!(sections(&json), [false, true, true], "{json:#}");
}

#[test]
fn an_explicit_baseline_for_a_skipped_sub_analysis_is_an_error() {
    let tmp = fixture(BASE_CONFIG);
    for (skip, flag) in [
        ("dead-code", "--dead-code-baseline"),
        ("health", "--health-baseline"),
        ("duplication", "--duplication-baseline"),
    ] {
        let output = audit(
            tmp.path(),
            &["--skip-analyses", skip, flag, "baseline.json"],
        );
        assert_eq!(output.code, 2, "{flag}: {}", output.stdout);
        assert!(output.stdout.contains(flag), "{}", output.stdout);
    }
}

#[test]
fn only_and_skip_are_mutually_exclusive() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(
        tmp.path(),
        &[
            "--only-analyses",
            "health",
            "--skip-analyses",
            "duplication",
        ],
    );
    assert_eq!(output.code, 2, "stdout: {}", output.stdout);
}

#[test]
fn review_brief_keeps_every_sub_analysis() {
    let tmp = fixture(&config_with_audit(
        r#"{"deadCode": false, "duplication": false}"#,
    ));
    let dir = tmp.path().to_str().unwrap();
    let output = run_fallow_raw(&[
        "audit",
        "--brief",
        "--root",
        dir,
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--no-css",
    ]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    assert!(json.get("dead_code").is_some(), "{json:#}");
    assert!(json.get("complexity").is_some(), "{json:#}");
    assert!(json.get("duplication").is_some(), "{json:#}");
}

/// The brief views run every analysis and have no weakening gate. Only the
/// brief views read a mutation report. An option that the selected report
/// does not read stops the run, so a CI job cannot lose a gate in silence.
#[test]
fn each_audit_report_rejects_the_options_that_it_does_not_read() {
    let tmp = fixture(BASE_CONFIG);
    let rejected = |args: &[&str], option: &str, mode: &str| {
        let output = audit(tmp.path(), args);
        let json = parse_json(&output);
        let message = json["message"].as_str().unwrap_or_default();
        assert_eq!(output.code, 2, "{args:?}: {json:#}");
        assert!(
            message.contains(option) && message.contains(mode),
            "{args:?}: {json:#}"
        );
    };
    for view in [
        &["--brief"][..],
        &["--walkthrough"],
        &["--walkthrough-guide"],
        &["--walkthrough-file", "judgment.json"],
    ] {
        for option in [
            &["--only-analyses", "duplication"][..],
            &["--skip-analyses=health"],
            &["--fail-on-weakening"],
            &["--fail-on-weakening=test-weakened"],
            &["--no-fail-on-weakening"],
        ] {
            let flag = option[0].split('=').next().unwrap();
            rejected(&[view, option].concat(), flag, view[0]);
            rejected(&[option, view].concat(), flag, view[0]);
        }
    }
    rejected(
        &["--mutation-report", "missing.json"],
        "--mutation-report",
        "`fallow audit` without --brief",
    );

    // The check runs before the CLI opens the report file.
    let report = tmp.path().join("report.json");
    fs::write(&report, "existing").unwrap();
    for option in [
        ["--mutation-report", "missing.json"],
        ["--critical-entry", "src/index.js"],
    ] {
        let file = ["--output-file", report.to_str().unwrap()];
        let output = audit(tmp.path(), &[option, file].concat());
        assert_eq!(output.code, 2, "{option:?}: {}", output.stderr);
        assert_eq!(fs::read_to_string(&report).unwrap(), "existing");
    }
}

#[test]
fn skipping_dead_code_still_rejects_a_policy_when_type_aware_is_off() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(
        tmp.path(),
        &[
            "--skip-analyses",
            "dead-code",
            "--type-aware-require",
            "complete",
        ],
    );

    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    assert!(
        parse_analysis(&output)["message"]
            .as_str()
            .unwrap()
            .contains("--type-aware-require")
    );
}

#[test]
fn bare_only_before_the_subcommand_points_at_audit() {
    let tmp = fixture(BASE_CONFIG);
    let output = run_fallow_raw(&[
        "--skip-analyses",
        "dead-code",
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(output.code, 2);
    assert!(output.stdout.contains("after `audit`"), "{}", output.stdout);
}

#[test]
fn a_selection_without_any_analysis_is_an_error() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(
        tmp.path(),
        &["--skip-analyses", "dead-code,duplication,health"],
    );
    assert_eq!(output.code, 2, "audit: {}", output.stdout);
    assert!(
        output.stdout.contains("selects no sub-analysis"),
        "{}",
        output.stdout
    );

    let output = run_fallow_raw(&[
        "--root",
        tmp.path().to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
        "--skip-analyses",
        "dead-code,architecture,duplication,health",
    ]);
    assert_eq!(output.code, 2, "bare: {}", output.stdout);
    assert!(
        output.stdout.contains("no analysis to run"),
        "{}",
        output.stdout
    );
}

#[test]
fn health_only_flags_say_they_did_not_run_when_health_is_skipped() {
    let tmp = fixture(BASE_CONFIG);
    let output = audit(
        tmp.path(),
        &["--skip-analyses", "health", "--max-crap", "5"],
    );
    report(&output);
    assert!(
        output
            .stderr
            .contains("Note: --max-crap did not run: this audit skips the health sub-analysis"),
        "stderr: {}",
        output.stderr
    );
}

#[test]
fn an_audit_without_changes_still_marks_skipped_sub_analyses() {
    let tmp = fixture(BASE_CONFIG);
    let dir = tmp.path().to_str().unwrap();
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        dir,
        "--base",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--skip-analyses",
        "duplication",
    ]);
    let json = report(&output);
    assert_eq!(json["changed_files_count"], 0, "{json:#}");
    assert_eq!(json["summary"]["duplication_skipped"], true, "{json:#}");
    assert!(
        json["summary"].get("dead_code_skipped").is_none(),
        "{json:#}"
    );
}

/// `BASE_CONFIG` with duplication detection turned off, and an optional
/// `audit` section.
fn config_without_duplicates(audit: Option<&str>) -> String {
    let config = audit.map_or_else(|| BASE_CONFIG.to_string(), config_with_audit);
    config.replacen('{', r#"{"duplication": {"enabled": false},"#, 1)
}

#[test]
fn duplication_enabled_false_skips_the_duplication_sub_analysis() {
    let tmp = fixture(&config_without_duplicates(None));
    let json = report(&audit(tmp.path(), &[]));

    assert_eq!(sections(&json), [true, true, false], "{json:#}");
    assert_eq!(json["summary"]["duplication_clone_groups"], 0, "{json:#}");
    assert_eq!(json["attribution"]["duplication_introduced"], 0, "{json:#}");
}

#[test]
fn an_explicit_selection_runs_duplication_with_duplication_enabled_false() {
    let tmp = fixture(&config_without_duplicates(Some(r#"{"duplication": true}"#)));
    let json = report(&audit(tmp.path(), &[]));
    assert_eq!(sections(&json), [true, true, true], "{json:#}");
    assert!(count(&json, "duplication", "clone_groups") >= 1, "{json:#}");

    let tmp = fixture(&config_without_duplicates(None));
    let json = report(&audit(tmp.path(), &["--only-analyses", "duplication"]));
    assert_eq!(sections(&json), [false, false, true], "{json:#}");
    assert!(count(&json, "duplication", "clone_groups") >= 1, "{json:#}");
}

#[test]
fn a_duplication_baseline_flag_is_dropped_with_duplication_enabled_false() {
    let tmp = fixture(&config_without_duplicates(None));
    let baseline = tmp.path().join("duplication-baseline.json");
    let output = audit(
        tmp.path(),
        &["--duplication-baseline", baseline.to_str().unwrap()],
    );
    let json = report(&output);

    assert_eq!(sections(&json), [true, true, false], "{json:#}");
    assert!(has_inert_duplication_baseline(&json), "{json:#}");
    assert!(
        !output
            .stderr
            .contains("--duplication-baseline has no effect"),
        "a JSON run prints no note: {}",
        output.stderr
    );
}

/// Whether the root `workspace_diagnostics` of the audit names the inert
/// `--duplication-baseline` flag.
fn has_inert_duplication_baseline(json: &serde_json::Value) -> bool {
    json["workspace_diagnostics"]
        .as_array()
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry["kind"] == "inert-flag"
                    && entry["flag"] == "--duplication-baseline"
                    && entry["key"] == "duplication.enabled"
            })
        })
}

/// The review brief keeps every sub-analysis, also when
/// `duplication.enabled: false` turns duplication off in a plain audit.
#[test]
fn review_brief_runs_duplication_with_duplication_enabled_false() {
    let tmp = fixture(&config_without_duplicates(None));
    let json = report(&audit(tmp.path(), &["--brief"]));

    assert!(json.get("duplication").is_some(), "{json:#}");
}

/// `audit.duplication: false` is a skip of this command, so an explicit
/// `--duplication-baseline` is an error. `duplication.enabled: false` turns the
/// analysis off for the project, so the same flag gets a note and the run
/// goes on.
#[test]
fn a_duplication_baseline_flag_fails_under_audit_duplication_false_only() {
    let args = [
        "--skip-analyses",
        "dead-code",
        "--duplication-baseline",
        "baseline.json",
    ];

    let tmp = fixture(&config_with_audit(r#"{"duplication": false}"#));
    let output = audit(tmp.path(), &args);
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(
        output.stdout.contains("--duplication-baseline"),
        "{}",
        output.stdout
    );

    let tmp = fixture(&config_without_duplicates(None));
    let output = audit(tmp.path(), &args);
    assert_eq!(output.code, 0, "stdout: {}", output.stdout);
    assert!(
        has_inert_duplication_baseline(&report(&output)),
        "{}",
        output.stdout
    );
}
