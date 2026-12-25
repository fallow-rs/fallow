//! Public report protocol and saved render parity.

use crate::common::{fixture_path, parse_json, run_fallow, run_fallow_raw};
use serde_json::Value;

fn finding_ids(report: &Value, command: &str, grouped: bool) -> Vec<Value> {
    let mut ids = Vec::new();
    let rows = if grouped {
        report["groups"]
            .as_array()
            .expect("groups")
            .iter()
            .collect::<Vec<_>>()
    } else {
        vec![report]
    };
    for section in rows {
        for row in section["findings"].as_array().expect("findings") {
            for key in ["rule", "finding_id", "severity"] {
                assert!(
                    row[key].as_str().is_some_and(|s| !s.is_empty()),
                    "{command} {key}"
                );
            }
            if matches!(command, "dead-code" | "architecture") {
                assert!(matches!(row["severity"].as_str(), Some("error" | "warn")));
            }
            assert!(row["location"]["path"].is_string());
            assert!(row["details"].is_object());
            assert!(row["actions"].is_array());
            ids.push(row["finding_id"].clone());
        }
    }
    ids.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    ids.dedup();
    ids
}

#[test]
fn report_uses_the_rule_default_only_when_a_finding_has_no_override() {
    let report = fallow_output::wire::into_report(serde_json::json!({
        "kind": "dead-code",
        "unused_files": [
            {"path": "src/unreferenced.ts"},
            {"path": "src/legacy.ts", "effective_severity": "error"}
        ]
    }));
    assert_eq!(report["findings"][0]["severity"], "warn");
    assert_eq!(report["findings"][1]["severity"], "error");
}

#[test]
fn report_protocol_preserves_findings_and_saved_rendering() {
    let dir = tempfile::tempdir().expect("report directory");
    let path = dir.path().join("report.json");
    for (command, project) in [
        ("dead-code", "basic-project"),
        ("architecture", "boundary-violations"),
        ("duplication", "duplicate-code"),
        ("health", "complexity-project"),
    ] {
        let root = fixture_path(project);
        let mut ungrouped = Vec::new();
        for grouped in [false, true] {
            let mut args = vec!["--format", "json", "--quiet"];
            if grouped {
                args.extend(["--group-by", "directory"]);
            }
            let run = run_fallow(command, project, &args);
            assert!(run.code <= 1, "{command}: {}", run.stderr);
            let report = parse_json(&run);
            assert_eq!(
                report["protocol_version"],
                fallow_output::wire::REPORT_PROTOCOL_VERSION
            );
            assert_eq!(report["schema_version"], 1);
            assert_eq!(report["exit_code"], run.code, "{command}");
            assert_eq!(
                report["type_aware"],
                serde_json::json!({"enabled":false,"version":null})
            );
            for key in [
                "unused_files",
                "unused_exports",
                "clone_groups",
                "unused_load_data_keys_global_abstain",
            ] {
                assert!(report.get(key).is_none(), "{key}");
            }
            let ids = finding_ids(&report, command, grouped);
            if grouped {
                assert_eq!(ids, ungrouped, "{command}");
            } else {
                assert_eq!(
                    report["summary"]["by_rule"]
                        .as_object()
                        .expect("counts")
                        .values()
                        .filter_map(Value::as_u64)
                        .sum::<u64>(),
                    ids.len() as u64
                );
                ungrouped = ids;
            }
            std::fs::write(&path, &run.stdout).expect("save report");
            args[1] = "codeclimate";
            let live = run_fallow(command, project, &args);
            let saved = run_fallow_raw(&[
                "report",
                "--from",
                path.to_str().expect("path"),
                "--root",
                root.to_str().expect("root"),
                "--format",
                "codeclimate",
                "--quiet",
            ]);
            assert_eq!(saved.code, 0, "{command}: {}", saved.stderr);
            assert_eq!(
                parse_json(&saved),
                parse_json(&live),
                "{command}, grouped={grouped}"
            );
        }
    }
}

#[test]
fn combined_report_cannot_lose_findings_through_legacy_fallback() {
    let output =
        crate::common::run_fallow_combined("basic-project", &["--format", "json", "--quiet"]);
    let report = parse_json(&output);
    assert!(
        report["dead_code"]["findings"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    );
    assert!(report["architecture"]["findings"].is_array());
    assert!(report.get("check").is_none());
    assert_eq!(report["exit_code"], output.code);
    let mut missing_header = report.clone();
    let root = missing_header.as_object_mut().expect("combined report");
    root.remove("protocol_version");
    root.remove("summary");
    root.remove("type_aware");
    assert!(fallow_output::wire::read_report(&mut missing_header).is_err());
    let mut missing_section = report;
    missing_section
        .as_object_mut()
        .expect("combined report")
        .remove("dead_code");
    assert!(fallow_output::wire::read_report(&mut missing_section).is_err());
}

#[test]
fn saved_finding_names_are_versioned_and_scoped_to_report_fields() {
    let mut report = serde_json::json!({
        "kind": "combined",
        "dead_code": {"summary": {"total_issues": 1}},
        "metadata": {"total_issues": "user data"}
    });
    let mut current = report.clone();
    current["protocol_version"] = 1.into();
    assert_eq!(
        fallow_output::wire::read_report(&mut current).unwrap_err(),
        "The report uses `total_issues`. Use `total_findings`."
    );
    let mut conflict = report.clone();
    conflict["dead_code"]["summary"]["total_findings"] = 2.into();
    assert!(fallow_output::wire::read_report(&mut conflict).is_err());
    fallow_output::wire::read_report(&mut report).unwrap();
    let summary = &report["dead_code"]["summary"];
    assert_eq!(summary["total_findings"], 1);
    assert!(summary.get("total_issues").is_none());
    assert_eq!(report["metadata"]["total_issues"], "user data");
}

#[test]
fn legacy_duplication_names_are_only_valid_in_v3_reports() {
    for mut report in [
        serde_json::json!({"kind":"dupes","clone_groups":[]}),
        serde_json::json!({"kind":"combined","dupes":{"clone_groups":[]}}),
    ] {
        let mut current = report.clone();
        current["protocol_version"] = 1.into();
        let err = fallow_output::wire::read_report(&mut current).unwrap_err();
        assert!(err.contains("Use `duplication`"));
        fallow_output::wire::read_report(&mut report).unwrap();
        assert!(
            report["kind"] == "duplication" || report["duplication"]["clone_groups"].is_array()
        );
    }
}
