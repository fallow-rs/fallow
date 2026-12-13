//! The `stale-threshold-override` gate of `fallow health`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow_in_root};
use std::fmt::Write as _;
use std::path::Path;
use tempfile::tempdir;

/// Entry 0 names a file that does not exist. Entry 1 matches `branchy`, whose
/// cyclomatic complexity of 11 passes the global ceiling, so its complexity
/// ceilings change no result, while its `maxCrap` ceiling is in force.
const OVERRIDES: &str = r#"[
  { "files": ["src/removed.js"], "functions": ["gone"], "maxCyclomatic": 40, "reason": "file was deleted" },
  { "files": ["src/lib.js"], "functions": ["branchy"], "maxCyclomatic": 40, "maxCognitive": 40, "maxCrap": 200 }
]"#;

fn write_project(root: &Path, health_extra: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"stale-override","private":true,"type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/entry.js"),
        "import { branchy } from './lib.js';\nconsole.log(branchy(1));\n",
    )
    .unwrap();
    let mut branches = String::new();
    for i in 0..10 {
        writeln!(branches, "  if (x === {i}) s += {i};").unwrap();
    }
    let lib = format!("export function branchy(x) {{\n  let s = 0;\n{branches}  return s;\n}}\n");
    std::fs::write(root.join("src/lib.js"), lib).unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        format!(
            r#"{{ "entry": ["src/entry.js"], "health": {{ {health_extra} "thresholdOverrides": {OVERRIDES} }} }}"#
        ),
    )
    .unwrap();
}

fn gate(root: &Path, extra: &[&str]) -> (i32, serde_json::Value, String) {
    let mut args = vec!["--complexity"];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--format", "json", "--quiet"]);
    let output = run_fallow_in_root("health", root, &args);
    let json = parse_json(&output);
    (
        output.code,
        json["gate_outcomes"]["stale-threshold-override"].clone(),
        output.stderr,
    )
}

#[test]
fn the_gate_is_absent_unless_armed() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), "");
    let (code, entry, _) = gate(dir.path(), &[]);
    assert_eq!(code, 0);
    assert!(entry.is_null(), "{entry}");
}

#[test]
fn the_no_match_level_fails_on_an_entry_that_matches_nothing() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), "");
    let (code, entry, stderr) = gate(dir.path(), &["--fail-on-stale-threshold-override"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(entry["status"], "fail");
    assert_eq!(entry["enforced"], true);
    assert_eq!(entry["observed"], 1.0);
    assert_eq!(entry["threshold"], 0.0);
    assert_eq!(entry["threshold_label"], "no-match");
    assert!(
        stderr.contains("thresholdOverrides[0] (files: src/removed.js; functions: gone)"),
        "{stderr}"
    );
    assert!(!stderr.contains("thresholdOverrides[1]"), "{stderr}");
}

#[test]
fn the_stale_level_also_fails_on_a_dimension_that_changes_nothing() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), "");
    let (code, entry, stderr) = gate(dir.path(), &["--fail-on-stale-threshold-override=stale"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(entry["observed"], 2.0);
    assert_eq!(entry["threshold_label"], "stale");
    assert!(
        stderr.contains("thresholdOverrides[1] (files: src/lib.js; functions: branchy): the complexity ceilings change no result"),
        "{stderr}"
    );
}

#[test]
fn a_production_run_skips_the_gate() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), "");
    let (code, entry, stderr) = gate(
        dir.path(),
        &["--production", "--fail-on-stale-threshold-override"],
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(entry["status"], "skipped");
    assert_eq!(entry["enforced"], false);
    assert!(
        stderr.contains("stale-threshold-override gate did not run"),
        "{stderr}"
    );
}

#[test]
fn report_only_keeps_the_verdict_and_exits_zero() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), "");
    let (code, entry, _) = gate(
        dir.path(),
        &["--report-only", "--fail-on-stale-threshold-override"],
    );
    assert_eq!(code, 0);
    assert_eq!(entry["status"], "fail");
    assert_eq!(entry["enforced"], false);
}

#[test]
fn the_config_key_arms_the_gate_and_the_off_flag_disarms_it() {
    let dir = tempdir().unwrap();
    write_project(dir.path(), r#""failOnStaleThresholdOverride": "stale","#);
    let (code, entry, _) = gate(dir.path(), &[]);
    assert_eq!(code, 1);
    assert_eq!(entry["threshold_label"], "stale");

    let (code, entry, _) = gate(dir.path(), &["--fail-on-stale-threshold-override"]);
    assert_eq!(code, 1);
    assert_eq!(entry["threshold_label"], "no-match");

    let (code, entry, _) = gate(dir.path(), &["--no-fail-on-stale-threshold-override"]);
    assert_eq!(code, 0);
    assert!(entry.is_null(), "{entry}");
}

/// With `maxCrap: 0` the run computes no CRAP score, so a `maxCrap`-only
/// entry for a file that exists is not judged and must not read `no_match`.
#[test]
fn a_crap_only_entry_is_not_unmatched_when_crap_is_off() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"crap-off","private":true,"type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/entry.js"),
        "export function run(x) { return x > 1 ? 1 : 0; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{ "entry": ["src/entry.js"], "health": { "maxCrap": 0, "thresholdOverrides": [ { "files": ["src/entry.js"], "maxCrap": 500 } ] } }"#,
    )
    .unwrap();
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--fail-on-stale-threshold-override",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let rows = json["threshold_overrides"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.iter().all(|row| row["status"] != "no_match"),
        "{rows:?}"
    );
    assert_eq!(
        json["gate_outcomes"]["stale-threshold-override"]["status"],
        "pass"
    );
}

/// A parse error can drop the unit that an entry names, so an entry for a
/// file with parse errors is not judged.
#[test]
fn an_entry_for_a_file_with_parse_errors_is_not_judged() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"parse-error","private":true,"type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/app.js"),
        "export function run(x) { return x ? 123 : 456; }\nconst broken = ;\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{ "entry": ["src/app.js"], "health": { "failOnStaleThresholdOverride": true, "thresholdOverrides": [ { "files": ["src/app.js"], "functions": ["run"], "maxCyclomatic": 50 } ] } }"#,
    )
    .unwrap();
    let output = run_fallow_in_root("health", dir.path(), &["--format", "json", "--quiet"]);
    let json = parse_json(&output);
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(
        json["gate_outcomes"]["stale-threshold-override"]["status"],
        "pass"
    );
    assert!(
        output
            .stderr
            .contains("did not judge thresholdOverrides[0]: src/app.js did not parse cleanly"),
        "{}",
        output.stderr
    );
}

/// The fix of a stale dimension keeps the active dimension of the entry.
#[test]
fn the_fix_of_a_stale_dimension_keeps_the_active_one() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"partial","private":true,"type":"module"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/app.js"),
        "export function run(x) { return x ? 1 : 2; }\nexport const y = 1;\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{ "entry": ["src/app.js"], "health": { "thresholdOverrides": [ { "files": ["src/app.js"], "maxFileLines": 1, "maxCrap": 100 } ] } }"#,
    )
    .unwrap();
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--fail-on-stale-threshold-override=stale",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(
        output
            .stderr
            .contains("Fix: remove maxCrap from the entry."),
        "{}",
        output.stderr
    );
}
