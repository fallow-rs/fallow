//! Limit a saved report to changed files. Keep the verdict of the original run.
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::change_scope::ChangeScope;
use fallow_engine::changed_files::{
    filter_duplication_by_changed_files, filter_results_by_changed_files,
};
use fallow_types::duplication::{DuplicationReport, TestHarnessDuplicationProfile};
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

/// Read the file list: a JSON array of paths relative to the root.
fn read_file_list(paths: &Path) -> Result<FxHashSet<PathBuf>, String> {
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
    Ok(files)
}

fn scope(report: Value, paths: &Path, root: &Path) -> Result<Value, String> {
    let files = read_file_list(paths)?;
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
    let scope = FileScope::new(&files);
    match value["kind"].as_str() {
        // The audit already limited its findings to the change. A finding outside
        // `files` can fail the audit: a finding that the change introduced in
        // another file, or a problem in an uncommitted file.
        Some("audit") => {
            value["exit_code"] = exit_code;
            return Ok(fallow_output::wire::into_report(value));
        }
        Some("dead-code" | "architecture") => filter_results(&mut value, &files)?,
        Some("security") => filter_security(&mut value, &files)?,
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
    if let Some(root) = value.as_object_mut() {
        root.remove(super::NORMALIZED_GROUPED_DEAD_CODE_MARKER);
    }
    value["exit_code"] = exit_code;
    value["_meta"]["scope"] = json!({"kind":"changed-files", "file_count": files.len()});
    Ok(fallow_output::wire::into_report(value))
}

fn filter_results(value: &mut Value, files: &FxHashSet<PathBuf>) -> Result<(), String> {
    let mut results: AnalysisResults =
        Deserialize::deserialize(&*value).map_err(|e| format!("invalid saved analysis: {e}"))?;
    let before = serde_json::to_value(&results).map_err(|e| e.to_string())?;
    filter_results_by_changed_files(&mut results, files);
    let after = serde_json::to_value(&results).map_err(|e| e.to_string())?;
    for meta in result_finding_metas() {
        let key = meta.result_key;
        if let Some(rows) = value.get_mut(key).and_then(Value::as_array_mut) {
            keep_scoped_rows(rows, rows_of(&before, key), rows_of(&after, key))?;
        }
    }
    // One count can cover several arrays: `unused_dependencies` also counts
    // the dev and optional dependencies. The new counts omit an optional
    // count of zero, so remove the saved one first.
    if let (Some(summary), Value::Object(counts)) = (
        value["summary"].as_object_mut(),
        json!(fallow_output::build_check_summary(&results)),
    ) {
        for meta in result_finding_metas() {
            if !counts.contains_key(meta.result_key) {
                summary.remove(meta.result_key);
            }
        }
        summary.extend(counts);
    }
    value["total_findings"] = json!(results.total_findings());
    Ok(())
}

fn filter_security(value: &mut Value, files: &FxHashSet<PathBuf>) -> Result<(), String> {
    let mut results = AnalysisResults {
        security_findings: Deserialize::deserialize(&value["security_findings"])
            .map_err(|e| format!("invalid security report: {e}"))?,
        ..AnalysisResults::default()
    };
    let before = json!(results.security_findings);
    filter_results_by_changed_files(&mut results, files);
    let after = json!(results.security_findings);
    let rows = value["security_findings"]
        .as_array_mut()
        .ok_or("invalid security report: security_findings must be an array")?;
    keep_scoped_rows(rows, rows_slice(&before), rows_slice(&after))
}

fn rows_slice(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn rows_of<'a>(results: &'a Value, key: &str) -> &'a [Value] {
    results.get(key).map_or(&[], rows_slice)
}

/// Keep the saved rows that the typed scope filter kept.
///
/// The analysis types do not hold every field of a saved row, such as
/// `introduced` of a stale suppression. `before` and `after` are the typed rows
/// around the filter. They select the saved rows, which keep all their fields.
/// The filter keeps the order of the rows. It can also shorten a list inside a
/// row, such as the `locations` of a duplicate export. The saved row then takes
/// the shorter list.
fn keep_scoped_rows(
    rows: &mut Vec<Value>,
    before: &[Value],
    after: &[Value],
) -> Result<(), String> {
    if rows.len() != before.len() {
        return Err("invalid saved analysis: a finding list changed its length".into());
    }
    let mut typed = before.iter();
    let mut kept = after.iter().peekable();
    rows.retain_mut(|row| {
        let Some(original) = typed.next() else {
            return false;
        };
        let Some(scoped) = kept.next_if(|scoped| is_scoped_copy(scoped, original)) else {
            return false;
        };
        for (key, value) in scoped.as_object().into_iter().flatten() {
            if original.get(key) != Some(value) {
                row[key] = value.clone();
            }
        }
        true
    });
    if kept.next().is_some() {
        return Err("invalid saved analysis: a scoped finding has no saved row".into());
    }
    Ok(())
}

/// Whether `scoped` is `original`, with or without shorter lists.
fn is_scoped_copy(scoped: &Value, original: &Value) -> bool {
    let (Some(scoped), Some(original)) = (scoped.as_object(), original.as_object()) else {
        return scoped == original;
    };
    scoped.len() == original.len()
        && scoped.iter().all(|(key, value)| {
            original.get(key).is_some_and(|source| {
                value == source
                    || matches!((value, source), (Value::Array(part), Value::Array(all))
                        if part.iter().all(|entry| all.contains(entry)))
            })
        })
}

fn filter_duplication(
    value: &mut Value,
    files: &FxHashSet<PathBuf>,
    root: &Path,
) -> Result<(), String> {
    filter_duplication_with_mixed_test_files(value, files, root, &[])
}

fn filter_duplication_with_mixed_test_files(
    value: &mut Value,
    files: &FxHashSet<PathBuf>,
    root: &Path,
    inherited_mixed_test_files: &[PathBuf],
) -> Result<(), String> {
    let mut report: DuplicationReport = Deserialize::deserialize(&*value)
        .map_err(|e| format!("invalid saved duplication report: {e}"))?;
    let child_mixed_test_files =
        apply_inherited_mixed_test_files(&mut report, inherited_mixed_test_files);
    // The render model also holds actions and stable fingerprints. Keep each complete row.
    let scope = ChangeScope::changed_files(files);
    let in_scope = |path: Option<&Value>| {
        path.and_then(Value::as_str)
            .is_some_and(|path| scope.contains(Path::new(path)))
    };
    let has_scoped_instance = |group: &Value| {
        rows_of(group, "instances")
            .iter()
            .any(|instance| in_scope(instance.get("file")))
    };
    for key in ["clone_groups", "near_clone_groups"] {
        retain_rows(value, key, has_scoped_instance);
    }
    if let Some(profile) = value.get_mut("test_harness_profile") {
        for key in ["clone_groups", "near_clone_groups"] {
            retain_rows(profile, key, has_scoped_instance);
        }
    }
    let kept_files: FxHashSet<String> = rows_of(value, "clone_groups")
        .iter()
        .flat_map(|group| rows_of(group, "instances"))
        .filter_map(|instance| instance["file"].as_str().map(str::to_owned))
        .collect();
    // Every group of a family has the same files, so the scope keeps all
    // groups of a family or none. A `--group-by` bucket lists the families that
    // share a file with its clone groups.
    scope_mirrored_directories(value, in_scope);
    let families = rows_of(value, "clone_families").len();
    retain_rows(value, "clone_families", |family| {
        let family_files = rows_of(family, "files");
        family_files.iter().any(|file| in_scope(Some(file)))
            && family_files
                .iter()
                .filter_map(Value::as_str)
                .any(|file| kept_files.contains(file))
    });
    let dropped_families = families - rows_of(value, "clone_families").len();
    for key in ["range_marker_problems", "stale_suppressions"] {
        retain_rows(value, key, |row| in_scope(row.get("path")));
    }
    for (shown, omitted, key) in [
        ("clone_groups_shown", "clone_groups_omitted", "clone_groups"),
        (
            "clone_families_shown",
            "clone_families_omitted",
            "clone_families",
        ),
    ] {
        if value.get(shown).is_some() {
            value[shown] = json!(rows_of(value, key).len());
        }
        // The files of an omitted row are unknown. Only an empty scope
        // excludes them for certain.
        if files.is_empty() && value.get(omitted).is_some() {
            value[omitted] = json!(0);
        }
    }
    let groups = report.clone_groups.len();
    let harness_groups = report
        .test_harness_profile
        .as_ref()
        .map_or(0, |profile| profile.clone_groups.len());
    filter_duplication_by_changed_files(&mut report, files, root);
    let dropped = groups - report.clone_groups.len();
    update_test_harness_profile_stats(value, &report, harness_groups, files.is_empty());
    // The statistics also count the groups that `--top` cut. Without a dropped
    // group they stay correct.
    if (dropped > 0 || files.is_empty()) && value["stats"].is_object() {
        value["stats"] = json!(report.stats);
        // `--top` hides the files of a cut row, so a cut row stays in the
        // counts: shown plus omitted is the total.
        for (count, key, omitted) in [
            ("clone_groups", "clone_groups", "clone_groups_omitted"),
            ("clone_families", "clone_families", "clone_families_omitted"),
        ] {
            let rows = rows_of(value, key).len() as u64;
            let cut = value[omitted].as_u64().unwrap_or(0);
            value["stats"][count] = json!(rows + cut);
        }
    } else if let Some(count) = value["stats"]["clone_families"].as_u64() {
        // A `--group-by` bucket can lose a family of another bucket and keep
        // all its own groups.
        value["stats"]["clone_families"] = json!(count.saturating_sub(dropped_families as u64));
    }
    if let Some(total) = value["total_findings"].as_u64() {
        value["total_findings"] = json!(total.saturating_sub(dropped as u64));
    }
    filter_duplication_buckets(value, files, root, &child_mixed_test_files)?;
    Ok(())
}

fn apply_inherited_mixed_test_files(
    report: &mut DuplicationReport,
    inherited: &[PathBuf],
) -> Vec<PathBuf> {
    if report.test_harness_profile.is_none() && !inherited.is_empty() {
        report.test_harness_profile = Some(Box::new(TestHarnessDuplicationProfile {
            mixed_test_files: inherited.to_vec(),
            ..Default::default()
        }));
    }
    report
        .test_harness_profile
        .as_deref()
        .map_or_default(|profile| profile.mixed_test_files.clone())
}

fn filter_duplication_buckets(
    value: &mut Value,
    files: &FxHashSet<PathBuf>,
    root: &Path,
    mixed_test_files: &[PathBuf],
) -> Result<(), String> {
    let Some(buckets) = value.get_mut("groups").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for bucket in buckets.iter_mut() {
        filter_duplication_with_mixed_test_files(bucket, files, root, mixed_test_files)?;
    }
    buckets.retain(|bucket| !rows_of(bucket, "clone_groups").is_empty());
    // The order of the command: `(unowned)` last, then the most clone groups.
    buckets.sort_by_cached_key(|bucket| {
        let key = bucket["key"].as_str().map(str::to_owned);
        (
            key.as_deref() == Some(fallow_output::grouped_output::UNOWNED_GROUP_LABEL),
            std::cmp::Reverse(rows_of(bucket, "clone_groups").len()),
            key,
        )
    });
    Ok(())
}

fn update_test_harness_profile_stats(
    value: &mut Value,
    report: &DuplicationReport,
    before_harness_groups: usize,
    empty_scope: bool,
) {
    if let (Some(typed_profile), Some(json_profile)) = (
        report.test_harness_profile.as_ref(),
        value.get_mut("test_harness_profile"),
    ) {
        let dropped_harness =
            before_harness_groups.saturating_sub(typed_profile.clone_groups.len());
        if (dropped_harness > 0 || empty_scope) && json_profile["stats"].is_object() {
            json_profile["stats"] = json!(typed_profile.stats);
        }
        if let Some(profile_obj) = json_profile.as_object_mut() {
            if typed_profile.mixed_test_files.is_empty() {
                profile_obj.remove("mixed_test_files");
            } else if let Some(array) = profile_obj
                .get_mut("mixed_test_files")
                .and_then(Value::as_array_mut)
            {
                array.retain(|entry| {
                    entry.as_str().is_some_and(|path| {
                        typed_profile
                            .mixed_test_files
                            .iter()
                            .any(|kept| kept == Path::new(path))
                    })
                });
            }
        }
    }
}

/// The fewest shared files that make two directories mirrors of each other. The
/// analysis uses the same limit.
const MIN_MIRROR_FILES: usize = 3;

/// Keep the shared files that changed on one of the two sides. A new detection
/// needs the source files and the clone families that `--top` cut, and a saved
/// report has neither. Call this before the scope drops clone families, because
/// they hold the line count of each file.
fn scope_mirrored_directories(value: &mut Value, in_scope: impl Fn(Option<&Value>) -> bool) {
    let family_lines: Vec<([Value; 2], u64)> = rows_of(value, "clone_families")
        .iter()
        .filter_map(|family| {
            let files = <[Value; 2]>::try_from(rows_of(family, "files").to_vec()).ok()?;
            Some((files, family["total_duplicated_lines"].as_u64()?))
        })
        .collect();
    let Some(mirrors) = value
        .get_mut("mirrored_directories")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for mirror in mirrors.iter_mut() {
        let sides = |file: &Value| {
            [&mirror["dir_a"], &mirror["dir_b"]].map(|dir| {
                let path = [dir, file].map(|part| part.as_str().unwrap_or_default());
                json!(path.concat())
            })
        };
        let (kept, dropped): (Vec<Value>, Vec<Value>) = rows_of(mirror, "shared_files")
            .iter()
            .cloned()
            .partition(|file| sides(file).iter().any(|path| in_scope(Some(path))));
        let dropped_lines: u64 = dropped
            .iter()
            .map(sides)
            .filter_map(|pair| {
                family_lines
                    .iter()
                    .find(|(files, _)| pair.iter().all(|path| files.contains(path)))
            })
            .map(|(_, lines)| lines)
            .sum();
        let total = mirror["total_lines"].as_u64().unwrap_or(0);
        mirror["total_lines"] = json!(total.saturating_sub(dropped_lines));
        mirror["shared_files"] = json!(kept);
    }
    mirrors.retain(|mirror| rows_of(mirror, "shared_files").len() >= MIN_MIRROR_FILES);
    // The order of the analysis.
    let text = |value: &Value| value.as_str().map(str::to_owned);
    mirrors.sort_by_cached_key(|mirror| {
        (
            std::cmp::Reverse(mirror["total_lines"].as_u64()),
            text(&mirror["dir_a"]),
            text(&mirror["dir_b"]),
        )
    });
    if mirrors.is_empty()
        && let Some(body) = value.as_object_mut()
    {
        body.remove("mirrored_directories");
    }
}

fn retain_rows(value: &mut Value, key: &str, keep: impl Fn(&Value) -> bool) {
    if let Some(rows) = value.get_mut(key).and_then(Value::as_array_mut) {
        rows.retain(keep);
    }
}

fn filter_health_arrays(value: &mut Value, scope: &ChangeScope) {
    for key in [
        "findings",
        "threshold_findings",
        "styling_findings",
        "refactoring_targets",
        "targets",
    ] {
        if let Some(rows) = value.get_mut(key).and_then(Value::as_array_mut) {
            rows.retain(|row| {
                let file = row.get("file").or_else(|| row.get("path"));
                file.and_then(Value::as_str)
                    .is_some_and(|path| scope.contains(Path::new(path)))
            });
        }
    }
    // The same rule as in the dead-code section: any changed hop keeps an
    // `error` chain, and only the first hop keeps another chain.
    retain_rows(value, "prop_drilling_chains", |chain| {
        let in_scope = |hop: &Value| {
            hop["file"]
                .as_str()
                .is_some_and(|path| scope.contains(Path::new(path)))
        };
        let hops = rows_of(chain, "hops");
        if chain["effective_severity"] == "error" {
            hops.iter().any(in_scope)
        } else {
            hops.first().is_some_and(in_scope)
        }
    });
    if let Some(gaps) = value.get_mut("coverage_gaps") {
        filter_coverage_gaps(gaps, scope);
    }
}

fn filter_coverage_gaps(gaps: &mut Value, scope: &ChangeScope) {
    for (key, count) in [
        ("files", "untested_files"),
        ("exports", "untested_exports"),
        ("mocked_seams", "mocked_seams"),
    ] {
        let Some(rows) = gaps.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        rows.retain(|row| {
            ["file", "path", "importer"]
                .iter()
                .find_map(|field| row.get(field))
                .and_then(Value::as_str)
                .is_some_and(|path| scope.contains(Path::new(path)))
        });
        let kept = rows.len();
        gaps["summary"][count] = json!(kept);
    }
    // The command omits both keys when it finds no mocked import.
    if rows_of(gaps, "mocked_seams").is_empty() {
        for pointer in ["", "/summary"] {
            if let Some(body) = gaps.pointer_mut(pointer).and_then(Value::as_object_mut) {
                body.remove("mocked_seams");
            }
        }
    }
}

/// The distinct functions and files of the complexity rows, with the severity
/// of each. A function has one row for each limit that it exceeds.
#[derive(Default)]
struct FindingUnits {
    total: usize,
    critical: usize,
    high: usize,
    moderate: usize,
}

impl FindingUnits {
    fn of<'a>(bodies: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut seen: FxHashSet<(&str, u64, u64, &str)> = FxHashSet::default();
        let mut units = Self::default();
        for row in bodies
            .into_iter()
            .flat_map(|body| rows_of(body, "findings"))
        {
            if !seen.insert((
                row["path"].as_str().unwrap_or_default(),
                row["line"].as_u64().unwrap_or_default(),
                row["col"].as_u64().unwrap_or_default(),
                row["name"].as_str().unwrap_or_default(),
            )) {
                continue;
            }
            units.total += 1;
            match row["severity"].as_str() {
                Some("critical") => units.critical += 1,
                Some("high") => units.high += 1,
                Some("moderate") => units.moderate += 1,
                _ => {}
            }
        }
        units
    }

    /// Replace the counts that `body` already has.
    fn write_to(&self, body: &mut Value) {
        for (key, count) in [
            ("functions_above_threshold", self.total),
            ("severity_critical_count", self.critical),
            ("severity_high_count", self.high),
            ("severity_moderate_count", self.moderate),
        ] {
            if body.get(key).is_some() {
                body[key] = json!(count);
            }
        }
    }
}

/// The file list, with the path rules that a live run applies to it.
struct FileScope<'a> {
    files: &'a FxHashSet<PathBuf>,
    changes: ChangeScope,
}

impl<'a> FileScope<'a> {
    fn new(files: &'a FxHashSet<PathBuf>) -> Self {
        Self {
            files,
            changes: ChangeScope::changed_files(files),
        }
    }
}

fn filter_health(value: &mut Value, scope: &FileScope) {
    let mut dropped = filter_health_body(value, scope);
    if let Some(groups) = value.get_mut("groups").and_then(Value::as_array_mut) {
        for group in groups {
            if filter_health_body(group, scope) {
                FindingUnits::of([&*group]).write_to(group);
                dropped = true;
            }
        }
    }
    filter_shallow_directories(value, scope.files);
    if !dropped {
        return;
    }
    // `--top` cuts the report and each group separately, so a group can list a
    // function that the report does not list.
    let units = FindingUnits::of(std::iter::once(&*value).chain(rows_of(value, "groups")));
    units.write_to(&mut value["summary"]);
    if let Some(staleness) = value
        .pointer_mut("/summary/baseline_staleness")
        .and_then(Value::as_object_mut)
        && staleness.contains_key("remaining_findings")
    {
        staleness.insert("remaining_findings".to_owned(), json!(units.total));
    }
}

/// Scope the lists of one report body. Return whether the function counts
/// must follow the rows that stay: a complexity row was dropped, or the scope
/// is empty. Otherwise the saved counts stay correct. They also count the
/// functions that `--top` cut and the functions that the run does not list.
fn filter_health_body(body: &mut Value, scope: &FileScope) -> bool {
    let rows = rows_of(body, "findings").len();
    filter_health_arrays(body, &scope.changes);
    scope.files.is_empty() || rows_of(body, "findings").len() != rows
}

/// Keep a shallow directory when a changed file is inside it. `total` also
/// counts the directories that `--top` cut, so subtract only the dropped rows.
/// An empty scope also excludes the cut directories.
fn filter_shallow_directories(value: &mut Value, files: &FxHashSet<PathBuf>) {
    let Some(report) = value.get_mut("shallow_directories") else {
        return;
    };
    let rows = rows_of(report, "directories").len();
    retain_rows(report, "directories", |row| {
        row["path"]
            .as_str()
            .is_some_and(|directory| files.iter().any(|file| file.starts_with(directory)))
    });
    let dropped = rows - rows_of(report, "directories").len();
    if let Some(total) = report["total"].as_u64() {
        let left = if files.is_empty() {
            0
        } else {
            total.saturating_sub(dropped as u64)
        };
        report["total"] = json!(left);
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
        filter_health(&mut health, &FileScope::new(&keep_a));
        assert_eq!(health["findings"].as_array().map(Vec::len), Some(3));
        assert_eq!(health["summary"]["functions_above_threshold"], json!(1));
        assert_eq!(
            health["summary"]["baseline_staleness"]["remaining_findings"],
            json!(1)
        );

        let empty: FxHashSet<PathBuf> = FxHashSet::default();
        filter_health(&mut health, &FileScope::new(&empty));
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
        filter_health(&mut health, &FileScope::new(&changed));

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
        filter_health(&mut health, &FileScope::new(&changed));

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

    /// The analysis types do not hold every field of a saved row. A scope that
    /// drops no row must give the saved report back, and a scope that drops
    /// every row must leave no count behind.
    #[test]
    fn scope_keeps_every_field_and_counts_the_rows_that_stay() {
        let instance = |file: &str| json!({ "file": file, "start_line": 1, "end_line": 9, "start_col": 0, "end_col": 1, "fragment": "x" });
        let group = json!({
            "instances": [instance("src/a.ts"), instance("src/b.ts")],
            "token_count": 50, "line_count": 9, "fingerprint": "dup:1", "spread": 2,
            "effective_severity": "warn", "actions": [{ "type": "extract-shared" }]
        });
        let dependency = json!({
            "package_name": "left-pad", "location": "devDependencies",
            "path": "package.json", "line": 4, "actions": []
        });
        let report = fallow_output::wire::into_report(json!({
            "kind": "combined",
            "check": {
                "total_findings": 2,
                "unused_dev_dependencies": [dependency],
                "stale_suppressions": [{
                    "path": "src/a.ts", "line": 1, "col": 0,
                    "origin": { "type": "comment", "finding_kind": "unused-export", "is_file_level": false },
                    "effective_severity": "warn", "actions": []
                }],
                "summary": { "unused_dependencies": 1, "stale_suppressions": 1 }
            },
            "duplication": {
                "clone_groups": [group],
                "clone_families": [{
                    "files": ["src/a.ts", "src/b.ts"], "groups": [group],
                    "total_duplicated_lines": 9, "total_duplicated_tokens": 50,
                    "suggestions": [], "actions": [{ "type": "extract-shared" }]
                }],
                "stats": {
                    "total_files": 3, "files_with_clones": 2, "total_lines": 60,
                    "duplicated_lines": 18, "total_tokens": 200, "duplicated_tokens": 100,
                    "clone_groups": 4, "clone_families": 1, "clone_instances": 8, "duplication_percentage": 30.0
                }
            },
            "health": {
                "findings": [],
                "prop_drilling_chains": [{
                    "finding_id": "dc1:prop-drilling:1", "prop": "user", "depth": 2,
                    "hops": [{ "file": "src/a.ts", "component": "A", "line": 1 }], "actions": []
                }],
                "coverage_gaps": {
                    "summary": { "runtime_files": 3, "untested_files": 1, "untested_exports": 0 },
                    "files": [{ "path": "src/a.ts", "value_export_count": 1, "actions": [] }],
                    "exports": []
                },
                "shallow_directories": {
                    "min_interface": 8, "total": 1, "directories": [{ "path": "src" }]
                },
                "summary": { "functions_above_threshold": 5 }
            }
        }));
        let dir = tempfile::TempDir::new().expect("tempdir");
        let list = dir.path().join("changed.json");
        let scoped = |files: &str| {
            std::fs::write(&list, files).expect("write changed list");
            scope(report.clone(), &list, dir.path()).expect("scope succeeds")
        };

        let all = scoped(r#"["package.json", "src/a.ts", "src/b.ts"]"#);
        for section in [
            "summary",
            "dead_code",
            "architecture",
            "duplication",
            "health",
        ] {
            let (before, after) = (&report[section], &all[section]);
            if section == "dead_code" || section == "architecture" {
                // The command writes a zero for each rule. This report omits them.
                assert_eq!(after["findings"], before["findings"], "{section}");
                assert_eq!(
                    after["summary"]["by_rule"], before["summary"]["by_rule"],
                    "{section}"
                );
            } else {
                assert_eq!(after, before, "{section}");
            }
        }
        assert_eq!(all["dead_code"]["summary"]["unused_dependencies"], 1);

        let none = scoped("[]");
        // A scope always keeps the findings of a manifest.
        assert_eq!(
            none["summary"]["by_rule"],
            json!({ "unused-dev-dependency": 1 }),
            "{none}"
        );
        assert_eq!(none["summary"]["total_findings"], 1, "{none}");
        assert_eq!(none["duplication"]["clone_families"], json!([]));
        assert_eq!(none["duplication"]["stats"]["clone_groups"], 0);
        assert_eq!(none["health"]["shallow_directories"]["total"], 0);
        assert_eq!(
            none["health"]["coverage_gaps"]["summary"]["untested_files"],
            0
        );
    }

    #[test]
    fn scope_updates_the_counts_of_each_group() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let list = dir.path().join("changed.json");
        std::fs::write(&list, r#"["src/a.ts"]"#).expect("write changed list");
        let scoped = |report: Value| {
            scope(fallow_output::wire::into_report(report), &list, dir.path())
                .expect("scope succeeds")
        };
        let function = |path: &str, severity: &str, cyclomatic: u32| {
            json!({
                "path": path, "name": "f", "line": 1, "col": 0, "exceeded": "cyclomatic",
                "severity": severity, "cyclomatic": cyclomatic, "actions": []
            })
        };
        let instance = |file: &str| json!({ "file": file, "start_line": 1, "end_line": 9, "start_col": 0, "end_col": 1, "fragment": "x" });
        let stats = |count: usize| {
            json!({
                "total_files": 2, "files_with_clones": 2, "total_lines": 60,
                "duplicated_lines": 18, "total_tokens": 200, "duplicated_tokens": 100,
                "clone_groups": count, "clone_families": 0, "clone_instances": count, "duplication_percentage": 30.0
            })
        };
        let functions = json!([
            function("src/a.ts", "high", 30),
            function("src/b.ts", "critical", 60)
        ]);

        let counts = json!({
            "functions_above_threshold": 2, "severity_critical_count": 1,
            "severity_high_count": 1, "severity_moderate_count": 0
        });
        let mut group = counts.clone();
        group["key"] = "src".into();
        group["findings"] = functions.clone();
        // With `--top`, a group can list a function that the report does not list.
        let health = scoped(json!({
            "kind": "health", "grouped_by": "directory", "summary": counts,
            "findings": [functions[1]], "groups": [group]
        }));
        for body in [&health["summary"], &health["groups"][0]] {
            assert_eq!(body["functions_above_threshold"], 1, "{health}");
            assert_eq!(body["severity_critical_count"], 0, "{health}");
            assert_eq!(body["severity_high_count"], 1, "{health}");
        }

        let clones = |file: &str| {
            json!({
                "instances": [instance(file)], "token_count": 50, "line_count": 9, "actions": []
            })
        };
        let bucket = |key: &str, groups: Value| {
            let count = groups.as_array().map_or(0, Vec::len);
            json!({ "key": key, "clone_groups": groups, "clone_families": [], "stats": stats(count) })
        };
        let mut duplication = bucket("", json!([clones("src/a.ts"), clones("lib/b.ts")]));
        duplication["kind"] = "duplication".into();
        duplication["grouped_by"] = "directory".into();
        duplication["total_findings"] = 2.into();
        duplication["groups"] = json!([
            bucket("src", json!([clones("src/a.ts")])),
            bucket("lib", json!([clones("lib/b.ts")]))
        ]);
        let duplication = scoped(duplication);
        assert_eq!(duplication["total_findings"], 1, "{duplication}");
        assert_eq!(duplication["groups"].as_array().map(Vec::len), Some(1));
        assert_eq!(duplication["groups"][0]["key"], "src");
    }
}
