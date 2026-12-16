//! Invalid comments have a location and a problem even when the file has
//! no clone group or complexity finding.

use fallow_types::output_dead_code::EffectiveSeverity;
use fallow_types::rules::Rule;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{AuditAnalysesView, AuditComparison};
use crate::module_graph::relative_key_path;

// Keep the path first so a rename can replace it without reading the token.
// A path cannot contain a NUL. The last field can contain any separator.
fn key(rule: Rule, path: &str, line: u32, problem: u8, token: Option<&str>) -> String {
    let code = rule.descriptor().code;
    format!(
        "{path}\0{code}:{line}:{problem}:{}",
        token.unwrap_or_default()
    )
}

pub(super) fn remap(keys: &mut FxHashSet<String>, renames: &FxHashMap<String, String>) {
    *keys = keys
        .drain()
        .map(|key| {
            if let Some((path, rest)) = key.split_once('\0')
                && let Some(new_path) = renames.get(path)
            {
                return format!("{new_path}\0{rest}");
            }
            key
        })
        .collect();
}

pub(super) fn invalid_markers(view: &AuditAnalysesView<'_>) -> impl Iterator<Item = String> {
    view.duplication.iter().flat_map(|run| {
        run.range_marker_problems.iter().map(|row| {
            key(
                Rule::InvalidSuppressionMarker,
                &relative_key_path(&row.path, run.root),
                row.problem.line,
                row.problem.kind.to_code(),
                row.problem.token.as_deref(),
            )
        })
    })
}

pub(super) fn invalid_thresholds(view: &AuditAnalysesView<'_>) -> impl Iterator<Item = String> {
    view.health.iter().flat_map(|run| {
        run.report.threshold_findings.iter().map(|row| {
            key(
                Rule::InvalidThresholdOverride,
                &relative_key_path(&row.path, run.root),
                row.line,
                row.problem.to_code(),
                row.token.as_deref(),
            )
        })
    })
}

pub(super) fn counted_severities(
    view: &AuditAnalysesView<'_>,
    comparison: &AuditComparison,
    new_only: bool,
) -> impl Iterator<Item = EffectiveSeverity> {
    let markers = view
        .duplication
        .iter()
        .flat_map(|run| run.range_marker_problems)
        .zip(comparison.invalid_markers.introduced())
        .filter(move |(_, introduced)| !new_only || *introduced)
        .filter_map(|(row, _)| row.effective_severity);
    let thresholds = view
        .health
        .iter()
        .flat_map(|run| &run.report.threshold_findings)
        .zip(comparison.invalid_thresholds.introduced())
        .filter(move |(_, introduced)| !new_only || *introduced)
        .map(|(row, _)| row.effective_severity);
    markers.chain(thresholds)
}
