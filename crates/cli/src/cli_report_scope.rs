//! Limit a saved report to changed files. Keep the verdict of the original run.
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::change_scope::ChangeScope;
use fallow_engine::changed_files::{
    filter_duplication_by_changed_files, filter_results_by_changed_files,
};
use fallow_types::duplication::DuplicationReport;
use fallow_types::finding_meta::result_finding_metas;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{invalid_report_input, load_envelope, normalize_saved_envelope};
use crate::telemetry::FailureReason;

pub fn scope_saved(from: &Path, paths: &Path, root: &Path, output: OutputFormat) -> ExitCode {
    if !matches!(output, OutputFormat::Json) {
        return invalid_report_input(
            "--changed-files requires --format json",
            output,
            FailureReason::UnsupportedFormat,
        );
    }
    let report = match load_envelope(from, output) {
        Ok(value) => value,
        Err(code) => return code,
    };
    match scope(report, paths, root) {
        Ok(value) => crate::report::emit_report_json(
            value,
            "scoped report",
            crate::error::requested_json_style(),
        ),
        Err(error) => invalid_report_input(&error, output, FailureReason::Validation),
    }
}

fn scope(report: Value, paths: &Path, root: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(paths)
        .map_err(|e| format!("cannot read --changed-files {}: {e}", paths.display()))?;
    let files: FxHashSet<PathBuf> = serde_json::from_slice(&bytes)
        .map_err(|e| format!("--changed-files requires a JSON array of paths: {e}"))?;
    for path in &files {
        if path.components().next().is_none()
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || path.to_string_lossy().contains('\0')
            || matches!(
                path.to_string_lossy().as_bytes(),
                [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
            )
        {
            return Err(format!(
                "expected a root-relative file path, got {}",
                path.display()
            ));
        }
    }
    if report["protocol_version"] != fallow_output::wire::REPORT_PROTOCOL_VERSION {
        return Err("--changed-files requires a current Fallow report".into());
    }
    if report["exit_code"]
        .as_u64()
        .is_none_or(|code| u8::try_from(code).is_err())
        || report.get("_meta").is_some_and(|meta| !meta.is_object())
    {
        return Err("invalid exit_code or _meta in saved report".into());
    }
    let exit_code = report["exit_code"].clone();
    let mut value = normalize_saved_envelope(report)?.envelope;
    let scope = ChangeScope::changed_files(&files);
    match value["kind"].as_str() {
        // The audit already limited its findings to the change. A finding outside
        // `files` can fail the audit: code that the change made unused, or a
        // problem in an uncommitted file.
        Some("audit") => {
            value["exit_code"] = exit_code;
            return Ok(fallow_output::wire::into_report(value));
        }
        Some("dead-code" | "architecture") => filter_results(&mut value, &files)?,
        Some("security") => {
            let mut results = AnalysisResults {
                security_findings: Deserialize::deserialize(&value["security_findings"].take())
                    .map_err(|e| format!("invalid security report: {e}"))?,
                ..AnalysisResults::default()
            };
            filter_results_by_changed_files(&mut results, &files);
            value["security_findings"] = json!(results.security_findings);
        }
        Some("duplication") => filter_duplication(&mut value, &files, root)?,
        Some("health") => filter_health(&mut value, &scope),
        Some("combined") => {
            for key in ["check", "dead_code"] {
                if value[key].is_object() {
                    filter_results(&mut value[key], &files)?;
                }
            }
            if value["duplication"].is_object() {
                filter_duplication(&mut value["duplication"], &files, root)?;
            }
            for key in ["health", "complexity"] {
                if value[key].is_object() {
                    filter_health(&mut value[key], &scope);
                }
            }
        }
        _ => return Err("unsupported report for --changed-files".into()),
    }
    value["exit_code"] = exit_code;
    value["_meta"]["scope"] = json!({"kind":"changed-files", "file_count": files.len()});
    Ok(fallow_output::wire::into_report(value))
}

fn filter_results(value: &mut Value, files: &FxHashSet<PathBuf>) -> Result<(), String> {
    let mut results: AnalysisResults =
        Deserialize::deserialize(&*value).map_err(|e| format!("invalid saved analysis: {e}"))?;
    filter_results_by_changed_files(&mut results, files);
    let filtered = serde_json::to_value(&results).map_err(|e| e.to_string())?;
    for meta in result_finding_metas() {
        let key = meta.result_key;
        if !value[key].is_array() {
            continue;
        }
        let rows = filtered[key].as_array().map_or(&[][..], Vec::as_slice);
        value[key] = json!(rows);
        if value["summary"].get(key).is_some() {
            value["summary"][key] = json!(rows.len());
        }
    }
    // The summary of a grouped report has no count for each rule.
    if let (Some(summary), Value::Object(counts)) = (
        value["summary"].as_object_mut(),
        json!(fallow_output::build_check_summary(&results)),
    ) {
        for (key, count) in counts {
            summary.entry(key).or_insert(count);
        }
    }
    let total = json!(results.total_findings());
    value["total_findings"] = total.clone();
    value["summary"]["total_findings"] = total;
    Ok(())
}

fn filter_duplication(
    value: &mut Value,
    files: &FxHashSet<PathBuf>,
    root: &Path,
) -> Result<(), String> {
    let mut report: DuplicationReport = Deserialize::deserialize(&*value)
        .map_err(|e| format!("invalid saved duplication report: {e}"))?;
    // The render model also holds actions and stable fingerprints. Keep each complete row.
    let scope = ChangeScope::changed_files(files);
    for (key, groups) in [
        ("clone_groups", &report.clone_groups),
        ("near_clone_groups", &report.near_clone_groups),
    ] {
        if let Some(rows) = value.get_mut(key).and_then(Value::as_array_mut) {
            let mut groups = groups.iter();
            rows.retain(|_| {
                groups.next().is_some_and(|group| {
                    group
                        .instances
                        .iter()
                        .any(|instance| scope.contains(&instance.file))
                })
            });
        }
    }
    filter_duplication_by_changed_files(&mut report, files, root);
    let filtered = serde_json::to_value(report).map_err(|e| e.to_string())?;
    for key in [
        "clone_families",
        "stats",
        "range_marker_problems",
        "stale_suppressions",
    ] {
        if value[key].is_array() || value[key].is_object() {
            value[key] = filtered.get(key).cloned().unwrap_or_else(|| json!([]));
        }
    }
    Ok(())
}

fn filter_health_arrays(value: &mut Value, scope: &ChangeScope) {
    for key in [
        "findings",
        "threshold_findings",
        "styling_findings",
        "prop_drilling_chains",
        "refactoring_targets",
        "targets",
    ] {
        if let Some(rows) = value.get_mut(key).and_then(Value::as_array_mut) {
            rows.retain(|row| {
                let file = row
                    .get("file")
                    .or_else(|| row.get("path"))
                    .or_else(|| row.pointer("/hops/0/file"));
                file.and_then(Value::as_str)
                    .is_some_and(|path| scope.contains(Path::new(path)))
            });
        }
    }
    if let Some(gaps) = value
        .get_mut("coverage_gaps")
        .and_then(Value::as_object_mut)
    {
        for key in ["files", "exports"] {
            if let Some(rows) = gaps.get_mut(key).and_then(Value::as_array_mut) {
                rows.retain(|row| {
                    row.get("file")
                        .or_else(|| row.get("path"))
                        .and_then(Value::as_str)
                        .is_some_and(|path| scope.contains(Path::new(path)))
                });
            }
        }
    }
}

fn distinct_finding_units(value: &Value) -> usize {
    value["findings"].as_array().map_or(0, |rows| {
        let mut units: FxHashSet<(&str, u64, u64, &str)> = FxHashSet::default();
        for row in rows {
            units.insert((
                row.get("path").and_then(Value::as_str).unwrap_or_default(),
                row.get("line").and_then(Value::as_u64).unwrap_or_default(),
                row.get("col").and_then(Value::as_u64).unwrap_or_default(),
                row.get("name").and_then(Value::as_str).unwrap_or_default(),
            ));
        }
        units.len()
    })
}

fn filter_health(value: &mut Value, scope: &ChangeScope) {
    filter_health_arrays(value, scope);
    let mut retained_units = distinct_finding_units(value);
    if let Some(groups) = value.get_mut("groups").and_then(Value::as_array_mut) {
        let mut group_units = 0;
        for group in groups {
            filter_health_arrays(group, scope);
            let units = distinct_finding_units(group);
            if group.get("functions_above_threshold").is_some() {
                group["functions_above_threshold"] = json!(units);
            }
            group_units += units;
        }
        if value["findings"].as_array().is_none() {
            retained_units = group_units;
        }
    }
    value["summary"]["functions_above_threshold"] = json!(retained_units);
    if let Some(staleness) = value
        .pointer_mut("/summary/baseline_staleness")
        .and_then(Value::as_object_mut)
        && staleness.contains_key("remaining_findings")
    {
        staleness.insert("remaining_findings".to_owned(), json!(retained_units));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_health_counts_distinct_units_and_updates_remaining_baseline() {
        let mut health = json!({
            "findings": [
                { "path": "src/a.ts", "line": 1, "col": 0, "name": "heavy", "exceeded": "cyclomatic" },
                { "path": "src/a.ts", "line": 1, "col": 0, "name": "heavy", "exceeded": "cognitive" },
                { "path": "src/a.ts", "line": 1, "col": 0, "name": "heavy", "exceeded": "crap" }
            ],
            "summary": {
                "functions_above_threshold": 1,
                "baseline_staleness": {
                    "remaining_findings": 1
                }
            }
        });
        let keep_a: FxHashSet<PathBuf> = std::iter::once(PathBuf::from("src/a.ts")).collect();
        filter_health(&mut health, &ChangeScope::changed_files(&keep_a));
        assert_eq!(health["findings"].as_array().map(Vec::len), Some(3));
        assert_eq!(health["summary"]["functions_above_threshold"], json!(1));
        assert_eq!(
            health["summary"]["baseline_staleness"]["remaining_findings"],
            json!(1)
        );

        let empty: FxHashSet<PathBuf> = FxHashSet::default();
        filter_health(&mut health, &ChangeScope::changed_files(&empty));
        assert_eq!(health["findings"].as_array().map(Vec::len), Some(0));
        assert_eq!(health["summary"]["functions_above_threshold"], json!(0));
        assert_eq!(
            health["summary"]["baseline_staleness"]["remaining_findings"],
            json!(0)
        );
    }

    #[test]
    fn filter_health_scopes_refactoring_targets_to_changed_files() {
        let mut health = json!({
            "findings": [
                { "path": "src/changed.ts", "line": 1, "col": 0, "name": "a", "exceeded": "cyclomatic" },
                { "path": "src/unchanged.ts", "line": 1, "col": 0, "name": "b", "exceeded": "cyclomatic" }
            ],
            "refactoring_targets": [
                { "path": "src/changed.ts", "priority": 80.0, "effort": "low", "confidence": "high", "recommendation": "Split file" },
                { "path": "src/unchanged.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Leave out" }
            ],
            "targets": [
                { "path": "src/changed.ts", "priority": 80.0, "effort": "low", "confidence": "high", "recommendation": "Split file" },
                { "path": "src/unchanged.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Leave out" }
            ],
            "summary": {
                "functions_above_threshold": 2
            }
        });
        let changed: FxHashSet<PathBuf> =
            std::iter::once(PathBuf::from("src/changed.ts")).collect();
        filter_health(&mut health, &ChangeScope::changed_files(&changed));

        assert_eq!(health["findings"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            health["refactoring_targets"].as_array().map(|rows| rows
                .iter()
                .filter_map(|row| row["path"].as_str())
                .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
        assert_eq!(
            health["targets"].as_array().map(|rows| rows
                .iter()
                .filter_map(|row| row["path"].as_str())
                .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
    }

    fn sample_saved_combined_report() -> Value {
        json!({
            "protocol_version": fallow_output::wire::REPORT_PROTOCOL_VERSION,
            "schema_version": 1,
            "kind": "combined",
            "exit_code": 1,
            "type_aware": { "enabled": false, "version": null },
            "summary": {
                "by_rule": { "code-duplication": 2, "high-cyclomatic-complexity": 1 },
                "total_findings": 3
            },
            "_meta": {},
            "duplication": {
                "schema_version": 1,
                "findings": [
                    {
                        "rule": "code-duplication",
                        "finding_id": "f1:code-duplication:0000000000000001",
                        "severity": "warn",
                        "location": { "path": "src/changed.ts", "line": 1, "col": 0 },
                        "actions": [],
                        "details": {
                            "instances": [
                                { "file": "src/changed.ts", "start_line": 1, "end_line": 10, "start_col": 0, "end_col": 1, "fragment": "a" },
                                { "file": "src/partner.ts", "start_line": 1, "end_line": 10, "start_col": 0, "end_col": 1, "fragment": "a" }
                            ],
                            "token_count": 50,
                            "line_count": 10
                        }
                    },
                    {
                        "rule": "code-duplication",
                        "finding_id": "f1:code-duplication:0000000000000002",
                        "severity": "warn",
                        "location": { "path": "src/unchanged1.ts", "line": 1, "col": 0 },
                        "actions": [],
                        "details": {
                            "instances": [
                                { "file": "src/unchanged1.ts", "start_line": 1, "end_line": 10, "start_col": 0, "end_col": 1, "fragment": "b" },
                                { "file": "src/unchanged2.ts", "start_line": 1, "end_line": 10, "start_col": 0, "end_col": 1, "fragment": "b" }
                            ],
                            "token_count": 50,
                            "line_count": 10
                        }
                    }
                ],
                "clone_families": [],
                "mirrored_directories": [],
                "summary": { "by_rule": { "code-duplication": 2 }, "total_findings": 2 },
                "stats": {
                    "total_files": 4,
                    "files_with_clones": 4,
                    "total_lines": 40,
                    "duplicated_lines": 40,
                    "total_tokens": 200,
                    "duplicated_tokens": 200,
                    "clone_groups": 2,
                    "clone_instances": 4,
                    "clone_families": 0,
                    "duplication_percentage": 100.0
                }
            },
            "health": {
                "schema_version": 1,
                "findings": [
                    {
                        "rule": "high-cyclomatic-complexity",
                        "finding_id": "f1:high-cyclomatic-complexity:0000000000000003",
                        "severity": "high",
                        "location": { "path": "src/unchanged1.ts", "line": 1, "col": 0 },
                        "actions": [],
                        "details": { "path": "src/unchanged1.ts", "line": 1, "col": 0, "name": "heavy", "exceeded": "cyclomatic" }
                    }
                ],
                "refactoring_targets": [
                    { "path": "src/unchanged1.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Unchanged target" },
                    { "path": "src/changed.ts", "priority": 70.0, "effort": "low", "confidence": "high", "recommendation": "Changed target" }
                ],
                "targets": [
                    { "path": "src/unchanged1.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Unchanged target" },
                    { "path": "src/changed.ts", "priority": 70.0, "effort": "low", "confidence": "high", "recommendation": "Changed target" }
                ],
                "summary": {
                    "functions_above_threshold": 1,
                    "by_rule": { "high-cyclomatic-complexity": 1 },
                    "total_findings": 1
                }
            }
        })
    }

    #[test]
    fn scope_saved_combined_report_filters_targets_and_preserves_verdict_and_clone_groups() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let changed_file = dir.path().join("changed.json");
        std::fs::write(&changed_file, r#"["src/changed.ts"]"#).expect("write changed list");

        let scoped = scope(sample_saved_combined_report(), &changed_file, dir.path())
            .expect("scope succeeds");
        assert_eq!(scoped["exit_code"], json!(1));
        assert_eq!(
            scoped["duplication"]["findings"].as_array().map(Vec::len),
            Some(1),
            "qualifying clone group stays"
        );
        assert_eq!(
            scoped["duplication"]["findings"][0]["details"]["instances"]
                .as_array()
                .map(Vec::len),
            Some(2),
            "qualifying clone group keeps all its instances"
        );
        assert_eq!(
            scoped["health"]["findings"].as_array().map(Vec::len),
            Some(0)
        );
        assert_eq!(
            scoped["health"]["refactoring_targets"]
                .as_array()
                .map(|rows| rows
                    .iter()
                    .filter_map(|row| row["path"].as_str())
                    .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
        assert_eq!(
            scoped["health"]["targets"].as_array().map(|rows| rows
                .iter()
                .filter_map(|row| row["path"].as_str())
                .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
    }

    #[test]
    fn scope_of_an_audit_keeps_each_finding() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let changed_file = dir.path().join("changed.json");
        std::fs::write(&changed_file, r#"["src/index.ts"]"#).expect("write changed list");
        let mut audit = sample_saved_combined_report();
        audit["kind"] = json!("audit");
        audit["dead_code"] = json!({
            "schema_version": 1,
            "findings": [{
                "rule": "unused-export",
                "finding_id": "f1:unused-export:0000000000000004",
                "severity": "error",
                "location": { "path": "src/lib.ts", "line": 2, "col": 13 },
                "actions": [],
                "details": {
                    "path": "src/lib.ts", "export_name": "helper", "is_type_only": false,
                    "line": 2, "col": 13, "span_start": 42, "is_re_export": false,
                    "introduced": true
                }
            }],
            "summary": { "by_rule": { "unused-export": 1 }, "total_findings": 1 }
        });
        audit["summary"]["by_rule"]["unused-export"] = json!(1);
        audit["summary"]["total_findings"] = json!(4);

        let scoped = scope(audit, &changed_file, dir.path()).expect("scope succeeds");

        let rows = |section: &str| scoped[section]["findings"].as_array().map(Vec::len);
        assert_eq!(rows("dead_code"), Some(1), "{scoped}");
        assert_eq!(rows("duplication"), Some(2), "{scoped}");
        assert_eq!(rows("health"), Some(1), "{scoped}");
        assert_eq!(scoped["summary"]["total_findings"], json!(4));
        assert_eq!(scoped["exit_code"], json!(1));
    }

    #[test]
    fn scope_of_a_grouped_report_writes_the_counts_of_the_command() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let changed_file = dir.path().join("changed.json");
        std::fs::write(&changed_file, r#"["src/a.ts"]"#).expect("write changed list");
        let cycle = fallow_output::wire::into_report(json!({
            "kind": "architecture-grouped",
            "grouped_by": "directory",
            "total_findings": 1,
            "groups": [{
                "key": "src",
                "total_findings": 1,
                "circular_dependencies": [{
                    "files": ["src/a.ts", "src/b.ts"], "length": 2, "line": 1, "col": 0, "actions": []
                }]
            }],
            "summary": {}
        }));

        let scoped = scope(cycle, &changed_file, dir.path()).expect("scope succeeds");

        assert_eq!(
            scoped["summary"]["circular_dependencies"],
            json!(1),
            "{scoped}"
        );
        assert_eq!(scoped["summary"]["boundary_violations"], json!(0));
        assert_eq!(scoped["summary"].get("unused_files"), None);
    }

    #[test]
    fn filter_health_scopes_grouped_targets_and_findings() {
        let mut health = json!({
            "grouped_by": "directory",
            "groups": [
                {
                    "key": "src",
                    "functions_above_threshold": 2,
                    "findings": [
                        { "path": "src/changed.ts", "line": 1, "col": 0, "name": "a", "exceeded": "cyclomatic" },
                        { "path": "src/unchanged.ts", "line": 1, "col": 0, "name": "b", "exceeded": "cyclomatic" }
                    ],
                    "targets": [
                        { "path": "src/changed.ts", "priority": 80.0, "effort": "low", "confidence": "high", "recommendation": "Keep" },
                        { "path": "src/unchanged.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Drop" }
                    ],
                    "refactoring_targets": [
                        { "path": "src/changed.ts", "priority": 80.0, "effort": "low", "confidence": "high", "recommendation": "Keep" },
                        { "path": "src/unchanged.ts", "priority": 90.0, "effort": "high", "confidence": "high", "recommendation": "Drop" }
                    ]
                },
                {
                    "key": "lib",
                    "functions_above_threshold": 1,
                    "findings": [
                        { "path": "lib/other.ts", "line": 1, "col": 0, "name": "c", "exceeded": "cyclomatic" }
                    ],
                    "targets": [
                        { "path": "lib/other.ts", "priority": 75.0, "effort": "medium", "confidence": "high", "recommendation": "Drop" }
                    ]
                }
            ],
            "summary": {
                "functions_above_threshold": 3
            }
        });

        let changed: FxHashSet<PathBuf> =
            std::iter::once(PathBuf::from("src/changed.ts")).collect();
        filter_health(&mut health, &ChangeScope::changed_files(&changed));

        let src_group = &health["groups"][0];
        assert_eq!(src_group["functions_above_threshold"], json!(1));
        assert_eq!(
            src_group["targets"].as_array().map(|rows| rows
                .iter()
                .filter_map(|row| row["path"].as_str())
                .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
        assert_eq!(
            src_group["refactoring_targets"].as_array().map(|rows| rows
                .iter()
                .filter_map(|row| row["path"].as_str())
                .collect::<Vec<_>>()),
            Some(vec!["src/changed.ts"])
        );
        let lib_group = &health["groups"][1];
        assert_eq!(lib_group["functions_above_threshold"], json!(0));
        assert_eq!(lib_group["targets"].as_array().map(Vec::len), Some(0));
        assert_eq!(health["summary"]["functions_above_threshold"], json!(1));
    }
}
