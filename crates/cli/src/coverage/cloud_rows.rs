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
    CloudRuntimeContext, CloudRuntimeFunction, CloudRuntimeRiskBand, CloudTrackingState,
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
    snapshot
        .blast_radius
        .iter()
        .map(|entry| {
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
        })
        .collect()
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
    snapshot
        .importance
        .iter()
        .map(|entry| {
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
        })
        .collect()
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
pub(super) fn test_coverage(
    function: &CloudRuntimeFunction,
    local_test_covered: bool,
) -> &'static str {
    if local_test_covered {
        return "covered";
    }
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
/// on the row counts the deployments of the coverage window (the current
/// one); `previous_deployment_history.deployments_observed` counts the
/// earlier deployments. The window can hold an earlier deployment too, so
/// the sum counts the current deployment once and never goes below the
/// window count.
pub(super) fn deployments_observed(function: &CloudRuntimeFunction) -> u32 {
    let earlier = function
        .extra
        .get("previous_deployment_history")
        .and_then(|history| history.get("deployments_observed"))
        .and_then(serde_json::Value::as_u64)
        .map(|count| u32::try_from(count).unwrap_or(u32::MAX));
    let window = function.deployments_observed;
    earlier.map_or(window, |earlier| {
        earlier.saturating_add(window.min(1)).max(window)
    })
}

/// Whether a cloud function ran in an earlier deployment of the period: the
/// cloud `period_tracking_state` is `called`, or
/// `previous_deployment_history.deployments_called` is above zero. An older
/// cloud sends neither field.
pub(super) fn called_earlier_in_period(function: &CloudRuntimeFunction) -> bool {
    function.period_tracking_state == Some(CloudTrackingState::Called)
        || function
            .extra
            .get("previous_deployment_history")
            .and_then(|history| history.get("deployments_called"))
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|called| called > 0)
}

/// The verdict and confidence of a function that the runtime observed and
/// never called. `review` is true when the local graph keeps the function:
/// a static use, or a test-only reference that breaks a test on delete. A
/// call in an earlier deployment of the period (code that the newest
/// deployment has not run yet) is weak cold evidence: never `high`.
pub(super) fn runtime_observed_decision(
    function: &CloudRuntimeFunction,
    review: bool,
) -> (RuntimeCoverageVerdict, RuntimeCoverageConfidence) {
    let called_earlier = called_earlier_in_period(function);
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

/// The `review-runtime` action of a function that ran in an earlier
/// deployment of the period names that reason, because the low confidence
/// has no other field that explains it.
pub(super) fn with_period_reason(
    function: &CloudRuntimeFunction,
    mut actions: Vec<RuntimeCoverageAction>,
) -> Vec<RuntimeCoverageAction> {
    if called_earlier_in_period(function) {
        for action in actions
            .iter_mut()
            .filter(|action| action.kind == "review-runtime")
        {
            action.description = format!(
                "Called in earlier deployments in this period; not hit on the current deployment only. {}",
                action.description
            );
        }
    }
    actions
}

const fn map_cloud_risk_band(risk_band: CloudRuntimeRiskBand) -> RuntimeCoverageRiskBand {
    match risk_band {
        CloudRuntimeRiskBand::Low => RuntimeCoverageRiskBand::Low,
        CloudRuntimeRiskBand::Unknown => RuntimeCoverageRiskBand::Unknown,
        CloudRuntimeRiskBand::Medium => RuntimeCoverageRiskBand::Medium,
        CloudRuntimeRiskBand::High => RuntimeCoverageRiskBand::High,
    }
}
