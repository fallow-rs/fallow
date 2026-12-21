//! Output rows of `coverage analyze --cloud` that come from a Fallow Cloud
//! runtime-context answer without a local merge: blast radius, importance,
//! and the `cloud_context` copy of the fields that the CLI does not read.

use std::path::PathBuf;

use fallow_output::{
    RuntimeCoverageAction, RuntimeCoverageCloudContext, RuntimeCoverageConfidence,
    RuntimeCoverageRiskBand, RuntimeCoverageVerdict,
};
use rustc_hash::FxHashMap;

use super::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeContext, CloudRuntimeFunction, CloudRuntimeRiskBand,
    CloudTrackingState,
};
use super::risk_band::risk_band;

/// The local AST structure of one called cloud function. It fills the
/// structure fields that a cloud row leaves null, because the cloud has no
/// caller graph, complexity or owners for that repository.
#[derive(Debug, Clone, Copy)]
pub(super) struct LocalStructure {
    pub caller_count: u32,
    pub cyclomatic: u32,
    pub owner_count: Option<u32>,
    /// Production hits in the importer files, `None` when no importer file
    /// has runtime data. The cloud definition of the weighted value.
    pub weighted: Option<u64>,
}

/// The local structure of each cloud function, under its `stable_id` and
/// under its file, name and line. An older cloud sends `stable_id` on the
/// function rows but not on the blast-radius and importance rows, so a row
/// lookup tries the id first and the position second.
#[derive(Debug, Default)]
pub(super) struct LocalStructureIndex {
    by_stable_id: FxHashMap<String, LocalStructure>,
    by_position: FxHashMap<(String, String, u32), LocalStructure>,
}

impl LocalStructureIndex {
    pub(super) fn insert(
        &mut self,
        stable_id: Option<&str>,
        file: &str,
        function: &str,
        line: u32,
        structure: LocalStructure,
    ) {
        if let Some(id) = stable_id {
            self.by_stable_id.insert(id.to_owned(), structure);
        }
        self.by_position
            .insert((file.to_owned(), function.to_owned(), line), structure);
    }

    fn get(
        &self,
        stable_id: Option<&str>,
        file: &str,
        function: &str,
        line: u32,
    ) -> Option<&LocalStructure> {
        stable_id
            .and_then(|id| self.by_stable_id.get(id))
            .or_else(|| {
                self.by_position
                    .get(&(file.to_owned(), function.to_owned(), line))
            })
    }
}

/// The cloud blast-radius rows, else the rows that the CLI built.
pub(super) fn cloud_blast_radius_entries(
    snapshot: &CloudRuntimeContext,
    synthesized: Vec<fallow_output::RuntimeCoverageBlastRadiusEntry>,
    local: &LocalStructureIndex,
) -> Vec<fallow_output::RuntimeCoverageBlastRadiusEntry> {
    if snapshot.blast_radius.is_empty() {
        return synthesized;
    }
    let mapped = snapshot.blast_radius.iter().map(|entry| {
        let structure = local.get(
            entry.stable_id.as_deref(),
            &entry.file,
            &entry.function,
            entry.line,
        );
        // A cloud caller count means the cloud has a caller graph: keep
        // its counts, also a null weighted value (no importer file ran).
        // Without one, the local AST gives the importers and the traffic
        // in them, and the band follows from the importer count.
        let (caller_count, weighted, risk_band) = match (entry.caller_count, structure) {
            (None, Some(local)) => (
                Some(local.caller_count),
                local.weighted,
                risk_band(local.caller_count),
            ),
            _ => (
                entry.caller_count,
                entry.caller_count_weighted_by_traffic,
                map_cloud_risk_band(entry.risk_band),
            ),
        };
        fallow_output::RuntimeCoverageBlastRadiusEntry {
            id: entry.id.clone(),
            legacy_id: entry.legacy_id.clone(),
            stable_id: entry.stable_id.clone(),
            file: PathBuf::from(&entry.file),
            function: entry.function.clone(),
            line: entry.line,
            caller_count: caller_count.unwrap_or(0),
            caller_count_weighted_by_traffic: weighted,
            deploys_touched: entry.deploys_touched,
            risk_band,
            cloud_context: cloud_context(&entry.extra),
        }
    });
    dedupe_blast_radius_entries(mapped)
}

/// The cloud importance rows, else the `ranked` rows that the CLI built.
pub(super) fn cloud_importance_entries(
    snapshot: &CloudRuntimeContext,
    ranked: Vec<fallow_output::RuntimeCoverageImportanceEntry>,
    local: &LocalStructureIndex,
) -> Vec<fallow_output::RuntimeCoverageImportanceEntry> {
    if snapshot.importance.is_empty() {
        return ranked;
    }
    let mapped = snapshot.importance.iter().map(|entry| {
        let structure = local.get(
            entry.stable_id.as_deref(),
            &entry.file,
            &entry.function,
            entry.line,
        );
        // F4: the local structure fills only the read-only fields. The
        // cloud `importance_score` and `reason` stay as the cloud sent them.
        fallow_output::RuntimeCoverageImportanceEntry {
            id: entry.id.clone(),
            legacy_id: entry.legacy_id.clone(),
            stable_id: entry.stable_id.clone(),
            file: PathBuf::from(&entry.file),
            function: entry.function.clone(),
            line: entry.line,
            invocations: entry.invocations,
            cyclomatic: entry
                .cyclomatic
                .or_else(|| structure.map(|local| local.cyclomatic))
                .unwrap_or(0),
            owner_count: entry
                .owner_count
                .or_else(|| structure.and_then(|local| local.owner_count))
                .unwrap_or(0),
            importance_score: entry.importance_score,
            reason: entry.reason.clone(),
        }
    });
    dedupe_importance_entries(mapped)
}

fn dedupe_blast_radius_entries(
    entries: impl Iterator<Item = fallow_output::RuntimeCoverageBlastRadiusEntry>,
) -> Vec<fallow_output::RuntimeCoverageBlastRadiusEntry> {
    let mut deduped: Vec<fallow_output::RuntimeCoverageBlastRadiusEntry> = Vec::new();
    let mut by_stable_id: FxHashMap<String, usize> = FxHashMap::default();
    let mut by_id: FxHashMap<String, usize> = FxHashMap::default();
    for entry in entries {
        let existing = entry
            .stable_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .and_then(|id| by_stable_id.get(id).copied())
            .or_else(|| by_id.get(&entry.id).copied());
        if let Some(idx) = existing {
            record_row_keys(
                entry.stable_id.as_deref(),
                &entry.id,
                idx,
                &mut by_stable_id,
                &mut by_id,
            );
            if blast_radius_rank(&entry) > blast_radius_rank(&deduped[idx]) {
                deduped[idx] = entry;
            }
        } else {
            let idx = deduped.len();
            record_row_keys(
                entry.stable_id.as_deref(),
                &entry.id,
                idx,
                &mut by_stable_id,
                &mut by_id,
            );
            deduped.push(entry);
        }
    }
    deduped
}

fn dedupe_importance_entries(
    entries: impl Iterator<Item = fallow_output::RuntimeCoverageImportanceEntry>,
) -> Vec<fallow_output::RuntimeCoverageImportanceEntry> {
    let mut deduped: Vec<fallow_output::RuntimeCoverageImportanceEntry> = Vec::new();
    let mut by_stable_id: FxHashMap<String, usize> = FxHashMap::default();
    let mut by_id: FxHashMap<String, usize> = FxHashMap::default();
    for entry in entries {
        let existing = entry
            .stable_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .and_then(|id| by_stable_id.get(id).copied())
            .or_else(|| by_id.get(&entry.id).copied());
        if let Some(idx) = existing {
            record_row_keys(
                entry.stable_id.as_deref(),
                &entry.id,
                idx,
                &mut by_stable_id,
                &mut by_id,
            );
            if importance_entry_beats(&entry, &deduped[idx]) {
                deduped[idx] = entry;
            }
        } else {
            let idx = deduped.len();
            record_row_keys(
                entry.stable_id.as_deref(),
                &entry.id,
                idx,
                &mut by_stable_id,
                &mut by_id,
            );
            deduped.push(entry);
        }
    }
    deduped
}

fn record_row_keys(
    stable_id: Option<&str>,
    id: &str,
    index: usize,
    by_stable_id: &mut FxHashMap<String, usize>,
    by_id: &mut FxHashMap<String, usize>,
) {
    if let Some(stable_id) = stable_id.filter(|value| !value.is_empty()) {
        by_stable_id.entry(stable_id.to_owned()).or_insert(index);
    }
    by_id.entry(id.to_owned()).or_insert(index);
}

const fn output_risk_band_rank(band: RuntimeCoverageRiskBand) -> u8 {
    match band {
        RuntimeCoverageRiskBand::High => 3,
        RuntimeCoverageRiskBand::Medium => 2,
        RuntimeCoverageRiskBand::Low => 1,
        RuntimeCoverageRiskBand::Unknown => 0,
    }
}

fn blast_radius_rank(
    entry: &fallow_output::RuntimeCoverageBlastRadiusEntry,
) -> (u8, u32, Option<u64>, Option<u32>, bool, usize) {
    (
        output_risk_band_rank(entry.risk_band),
        entry.caller_count,
        entry.caller_count_weighted_by_traffic,
        entry.deploys_touched,
        entry.stable_id.as_ref().is_some_and(|id| !id.is_empty()),
        entry.cloud_context.as_ref().map_or(0, serde_json::Map::len),
    )
}

fn importance_entry_beats(
    candidate: &fallow_output::RuntimeCoverageImportanceEntry,
    current: &fallow_output::RuntimeCoverageImportanceEntry,
) -> bool {
    let candidate_score = if candidate.importance_score.is_finite() {
        candidate.importance_score
    } else {
        f64::NEG_INFINITY
    };
    let current_score = if current.importance_score.is_finite() {
        current.importance_score
    } else {
        f64::NEG_INFINITY
    };
    candidate_score
        .total_cmp(&current_score)
        .then_with(|| candidate.invocations.cmp(&current.invocations))
        .then_with(|| candidate.cyclomatic.cmp(&current.cyclomatic))
        .then_with(|| candidate.owner_count.cmp(&current.owner_count))
        .then_with(|| {
            candidate
                .stable_id
                .as_ref()
                .is_some_and(|id| !id.is_empty())
                .cmp(&current.stable_id.as_ref().is_some_and(|id| !id.is_empty()))
        })
        .then_with(|| (!candidate.reason.is_empty()).cmp(&!current.reason.is_empty()))
        .is_gt()
}

/// The cloud fields that the CLI does not read, for the `cloud_context` of
/// an output row. `None` when the cloud sent no such field.
pub(super) fn cloud_context(
    extra: &RuntimeCoverageCloudContext,
) -> Option<RuntimeCoverageCloudContext> {
    (!extra.is_empty()).then(|| extra.clone())
}

/// The test coverage of a cloud function. The cloud `covered_by_test` is
/// three-state: `true` when a test called the function, `false` when a test
/// tracked it with zero calls, `null` when there is no test evidence. No
/// evidence is `unknown`, never `not_covered`.
pub(super) fn test_coverage(function: &CloudRuntimeFunction) -> &'static str {
    match function
        .extra
        .get("covered_by_test")
        .and_then(serde_json::Value::as_bool)
    {
        Some(true) => "covered",
        Some(false) => "not_covered",
        None => "unknown",
    }
}

/// The deployments that observed a cloud function. `deployments_observed`
/// on the row counts the deployments of the coverage window, and
/// `previous_deployment_history.deployments_observed` counts the deployments
/// before the current one. A window of at most one deployment is the current
/// deployment, so the sum is exact. A wider window can overlap the history,
/// and the counts alone cannot give the union: the larger count is then a
/// lower bound.
pub(super) fn deployments_observed(function: &CloudRuntimeFunction) -> u32 {
    let earlier = history_count(function, "deployments_observed");
    let window = function.deployments_observed;
    earlier.map_or(window, |earlier| {
        if window <= 1 {
            earlier.saturating_add(window)
        } else {
            earlier.max(window)
        }
    })
}

fn history_count(function: &CloudRuntimeFunction, field: &str) -> Option<u32> {
    function
        .extra
        .get("previous_deployment_history")
        .and_then(|history| history.get(field))
        .and_then(serde_json::Value::as_u64)
        .map(|count| u32::try_from(count).unwrap_or(u32::MAX))
}

/// The evidence that a never-called cloud function ran in an earlier
/// deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EarlierCall {
    /// `period_tracking_state` is `called`: a deployment inside the
    /// requested period ran the function.
    InPeriod,
    /// No period state, and the deployment history has a call. The history
    /// is not bounded by the period, so the date of the call is not known.
    InHistory,
    None,
}

/// The cloud `period_tracking_state` is bounded by the period and wins when
/// the cloud sends it. Only an older cloud without it falls back to
/// `previous_deployment_history.deployments_called`.
fn earlier_call(function: &CloudRuntimeFunction) -> EarlierCall {
    let called = match function.period_tracking_state {
        Some(state) => (state == CloudTrackingState::Called).then_some(EarlierCall::InPeriod),
        None => history_count(function, "deployments_called")
            .is_some_and(|count| count > 0)
            .then_some(EarlierCall::InHistory),
    };
    called.unwrap_or(EarlierCall::None)
}

/// The verdict and confidence of a function that the runtime observed and
/// never called. `review` is true when the local graph keeps the function:
/// a static use, or a test-only reference that breaks a test on delete. A
/// call in an earlier deployment (code that the newest deployment has not
/// run yet) is weak cold evidence: never `high` and never `safe_to_delete`.
pub(super) fn runtime_observed_decision(
    function: &CloudRuntimeFunction,
    review: bool,
) -> (RuntimeCoverageVerdict, RuntimeCoverageConfidence) {
    let called_earlier = earlier_call(function) != EarlierCall::None;
    let verdict = if review || called_earlier {
        RuntimeCoverageVerdict::ReviewRequired
    } else {
        RuntimeCoverageVerdict::SafeToDelete
    };
    let confidence = if called_earlier {
        RuntimeCoverageConfidence::Low
    } else {
        RuntimeCoverageConfidence::High
    };
    (verdict, confidence)
}

/// The `review-runtime` action of a runtime-observed cold function that ran
/// in an earlier deployment names that reason, because the low confidence
/// has no other field that explains it. An inventory backfill row has no
/// observed zero on the current deployment, so it gets no reason.
pub(super) fn with_period_reason(
    function: &CloudRuntimeFunction,
    mut actions: Vec<RuntimeCoverageAction>,
) -> Vec<RuntimeCoverageAction> {
    if function.never_called_source != CloudNeverCalledSource::RuntimeObserved {
        return actions;
    }
    let reason = match earlier_call(function) {
        EarlierCall::InPeriod => {
            "Called in an earlier deployment in this period; not hit on the current deployment."
        }
        EarlierCall::InHistory => {
            "Called in an earlier deployment; not hit on the current deployment."
        }
        EarlierCall::None => return actions,
    };
    for action in actions
        .iter_mut()
        .filter(|action| action.kind == "review-runtime")
    {
        action.description = format!("{reason} {}", action.description);
    }
    actions
}

/// Applies the cloud `provenance.coverage_source` and the source-neutral
/// `high_untracked_ratio` warning. Istanbul instruments every function when
/// the module loads, so V8 lazy parsing cannot explain the untracked
/// functions of an Istanbul capture: its `lazy_parse_warning` is `false`.
/// Without a source, or for `v8` and `mixed`, the flag stays as computed.
pub(super) fn apply_coverage_source(
    report: &mut fallow_output::RuntimeCoverageReport,
    snapshot: &CloudRuntimeContext,
) {
    let source = snapshot
        .provenance
        .as_ref()
        .and_then(|provenance| provenance.coverage_source.clone());
    if source.as_deref() == Some("istanbul")
        && let Some(quality) = report.summary.capture_quality.as_mut()
    {
        quality.lazy_parse_warning = false;
    }
    report.provenance.coverage_source = source;
    report
        .summary
        .push_high_untracked_warning(&mut report.warnings);
    super::partial_capture::apply_confidence_cap(&mut report.findings, snapshot);
}

const fn map_cloud_risk_band(risk_band: CloudRuntimeRiskBand) -> RuntimeCoverageRiskBand {
    match risk_band {
        CloudRuntimeRiskBand::Low => RuntimeCoverageRiskBand::Low,
        CloudRuntimeRiskBand::Unknown => RuntimeCoverageRiskBand::Unknown,
        CloudRuntimeRiskBand::Medium => RuntimeCoverageRiskBand::Medium,
        CloudRuntimeRiskBand::High => RuntimeCoverageRiskBand::High,
    }
}
