//! Invalid comments have a location and a problem even when the file has
//! no clone group or complexity finding.

use fallow_types::output_dead_code::EffectiveSeverity;
use fallow_types::rules::Rule;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{AuditAnalysesView, AuditComparison};
use crate::module_graph::relative_key_path;

// A line shift must not introduce a finding. Number identical problems in
// file order so a second copy counts as one new finding. The NUL after the
// path lets a rename replace the path without reading the token.
#[derive(Default)]
struct Occurrences(FxHashMap<String, usize>);

impl Occurrences {
    fn key(&mut self, rule: Rule, path: &str, problem: u8, token: Option<&str>) -> String {
        let code = rule.descriptor().code;
        let identity = format!("{path}\0{code}:{problem}:{}", token.unwrap_or_default());
        let occurrence = self.0.entry(identity.clone()).or_default();
        *occurrence += 1;
        format!("{identity}:{occurrence}")
    }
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
        let mut occurrences = Occurrences::default();
        run.range_marker_problems.iter().map(move |row| {
            occurrences.key(
                Rule::InvalidSuppressionMarker,
                &relative_key_path(&row.path, run.root),
                row.problem.kind.to_code(),
                row.problem.token.as_deref(),
            )
        })
    })
}

pub(super) fn invalid_thresholds(view: &AuditAnalysesView<'_>) -> impl Iterator<Item = String> {
    view.health.iter().flat_map(|run| {
        let mut occurrences = Occurrences::default();
        run.report.threshold_findings.iter().map(move |row| {
            occurrences.key(
                Rule::InvalidThresholdOverride,
                &relative_key_path(&row.path, run.root),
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
