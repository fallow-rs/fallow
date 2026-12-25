//! The join of Fallow Cloud runtime functions with the local AST in
//! `coverage analyze --cloud`: which cloud functions match, and the gate that
//! caps `safe_to_delete` when the local graph misses too many of them.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::path::Path;

use fallow_output::{
    RuntimeCoverageFinding, RuntimeCoverageHotPath, RuntimeCoverageMessage, RuntimeCoverageVerdict,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::analyze::{
    StaticFunctionInfo, StaticIndex, cloud_finding, cloud_finding_decision, cloud_observation_days,
    importance_reason, match_cloud_function, resolve_function_path, stable_runtime_id,
};
use super::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeContext, CloudRuntimeFunction, CloudTrackingState,
};
use super::cloud_context_ids::ContextIdResolver;
use super::cloud_rows;
use super::cloud_safety::{CloudEvidence, DeleteCap};
use super::risk_band::{FileTraffic, risk_band};
use crate::health::optimization_target::optimization_target;

/// Share of cloud runtime functions that must have a local AST counterpart
/// before the join can issue `safe_to_delete`. Below it, the local graph
/// misses too much of what runs (another branch, a partial checkout, a path
/// mismatch), so its "statically unused" answer is not trusted on its own.
const CLOUD_JOIN_MIN_MATCH_PERCENT: usize = 80;

/// How many cloud runtime functions the local AST matched.
#[derive(Debug, Clone, Copy)]
pub(super) struct CloudJoin {
    pub(super) total: usize,
    pub(super) matched: usize,
}

impl CloudJoin {
    /// True below `CLOUD_JOIN_MIN_MATCH_PERCENT`. Integer math, so exactly
    /// the limit is complete.
    fn incomplete(self) -> bool {
        self.matched * 100 < self.total * CLOUD_JOIN_MIN_MATCH_PERCENT
    }

    /// The limit of an incomplete join. The "statically unused" input of
    /// `safe_to_delete` comes from the local graph, so the verdict cannot be
    /// more certain than that graph is complete.
    fn cap(self) -> DeleteCap {
        if self.incomplete() {
            DeleteCap::Unproven
        } else {
            DeleteCap::Open
        }
    }

    /// The warning when the join capped at least one finding.
    pub(super) fn warning(self, capped_findings: usize) -> Option<RuntimeCoverageMessage> {
        (self.incomplete() && capped_findings > 0).then(|| RuntimeCoverageMessage {
            code: "cloud_local_join_incomplete".to_owned(),
            message: format!(
                "Only {} of {} cloud function(s) matched the local AST, below the {CLOUD_JOIN_MIN_MATCH_PERCENT}% that a safe_to_delete verdict needs. {capped_findings} finding(s) are review_required instead. Run the analysis on the deployed commit, or check the path prefix of the runtime paths.",
                self.matched, self.total,
            ),
        })
    }
}

pub(super) struct CloudMergeEntries {
    pub(super) findings: Vec<RuntimeCoverageFinding>,
    pub(super) hot_paths: Vec<RuntimeCoverageHotPath>,
    pub(super) synthesized_blast_radius: Vec<fallow_output::RuntimeCoverageBlastRadiusEntry>,
    pub(super) synthesized_importance:
        Vec<(fallow_output::RuntimeCoverageImportanceEntry, Option<u32>)>,
    pub(super) unmatched_cloud_functions: Vec<UnmatchedCloudFunction>,
    /// Local AST structure of each matched function that ran, for the
    /// cloud blast-radius and importance rows.
    pub(super) local_structure: cloud_rows::LocalStructureIndex,
    pub(super) join: CloudJoin,
    /// `safe_to_delete` findings that the incomplete join capped.
    pub(super) capped_findings: usize,
    /// `safe_to_delete` findings of a complete join that the cloud evidence
    /// capped.
    pub(super) evidence_capped_findings: usize,
}

/// One cloud runtime function with no local counterpart, kept so the drop is
/// inspectable instead of only counted.
#[derive(Debug, Clone)]
pub struct UnmatchedCloudFunction {
    pub path: String,
    pub name: String,
    pub line: Option<u32>,
    pub invocations: u64,
}

pub(super) fn collect_cloud_merge_entries(
    snapshot: &CloudRuntimeContext,
    static_index: &StaticIndex,
    min_invocations_hot: u64,
) -> CloudMergeEntries {
    let matches: Vec<(
        &CloudRuntimeFunction,
        Option<(StaticFunctionInfo, MatchTier)>,
    )> = snapshot
        .functions
        .iter()
        .map(|function| (function, match_cloud_function(function, static_index)))
        .collect();
    let ids = ContextIdResolver::from_index(static_index);
    let mut traffic = FileTraffic::default();
    for (function, local) in &matches {
        let hits = function.hit_count.unwrap_or(0);
        match local {
            Some((local, _)) => traffic.add(&local.path, hits),
            None => {
                if let Some(path) = resolve_function_path(function, static_index) {
                    traffic.add(Path::new(path), hits);
                }
            }
        }
    }
    let weighted_of = |local: &StaticFunctionInfo| {
        let importers = static_index.importers.get(&*local.path.to_string_lossy());
        importers.and_then(|importers| traffic.through(importers))
    };
    let (matched_groups, omitted_rows) = group_matched_cloud_functions(matches);
    let evidence = CloudEvidence::new(snapshot, static_index, &omitted_rows);
    let join = CloudJoin {
        total: matched_groups.len() + omitted_rows.len(),
        matched: matched_groups.len(),
    };
    let mut entries = CloudMergeEntries {
        findings: Vec::new(),
        hot_paths: Vec::new(),
        synthesized_blast_radius: Vec::new(),
        synthesized_importance: Vec::new(),
        unmatched_cloud_functions: omitted_rows
            .into_iter()
            .map(unmatched_cloud_function)
            .collect(),
        local_structure: cloud_rows::LocalStructureIndex::default(),
        join,
        capped_findings: 0,
        evidence_capped_findings: 0,
    };
    for (local, rows) in matched_groups {
        let weighted = weighted_of(&local);
        let merged = merge_cloud_function_rows(&rows);
        // The cloud builds a blast-radius and importance row for each
        // function with hits, whatever its tracking state. Register every raw
        // row key so server-supplied rows still resolve local AST structure.
        if merged.hit_count.is_some_and(|hits| hits > 0)
            || rows
                .iter()
                .any(|row| row.hit_count.is_some_and(|hits| hits > 0))
        {
            let structure = cloud_rows::LocalStructure {
                caller_count: local.caller_count,
                cyclomatic: local.cyclomatic,
                owner_count: local.owner_count,
                weighted,
            };
            for row in &rows {
                entries.local_structure.insert(
                    row.stable_id.as_deref(),
                    &row.file_path,
                    &row.function_name,
                    row.start_line.or(row.line_number).unwrap_or(0),
                    structure,
                );
            }
        }
        if matches!(merged.tracking_state, CloudTrackingState::Called) {
            collect_called_cloud_function(
                &mut entries,
                merged.as_ref(),
                &local,
                weighted,
                min_invocations_hot,
            );
        } else {
            let uncapped = cloud_finding_decision(merged.as_ref(), &local);
            let decision = evidence.cap(&local, &rows).max(join.cap()).apply(uncapped);
            if uncapped.0 == RuntimeCoverageVerdict::SafeToDelete && decision.0 != uncapped.0 {
                if join.incomplete() {
                    entries.capped_findings += 1;
                } else {
                    entries.evidence_capped_findings += 1;
                }
            }
            entries.findings.push(cloud_finding(
                merged.as_ref(),
                &local,
                cloud_observation_days(snapshot, merged.as_ref()),
                decision,
            ));
        }
    }
    ids.assign(&mut entries);
    entries
}

type MatchedCloudGroup<'a> = (StaticFunctionInfo, Vec<&'a CloudRuntimeFunction>);

fn group_matched_cloud_functions<'a>(
    matches: Vec<(
        &'a CloudRuntimeFunction,
        Option<(StaticFunctionInfo, MatchTier)>,
    )>,
) -> (Vec<MatchedCloudGroup<'a>>, Vec<&'a CloudRuntimeFunction>) {
    let exact_stable_ids: FxHashSet<String> = matches
        .iter()
        .filter_map(|(_, matched)| match matched {
            Some((local, MatchTier::Exact)) => Some(local.stable_id.clone()),
            _ => None,
        })
        .collect();
    let mut omitted = Vec::new();
    let mut groups: Vec<MatchedCloudGroup<'a>> = Vec::new();
    let mut indices: FxHashMap<String, usize> = FxHashMap::default();
    for (function, matched) in matches {
        let Some((local, tier)) = matched else {
            let line = function.start_line.or(function.line_number);
            tracing::debug!(
                path = %function.file_path,
                function = %function.function_name,
                line = ?line,
                invocations = function.hit_count.unwrap_or(0),
                "cloud runtime function has no local counterpart; omitted from findings"
            );
            omitted.push(function);
            continue;
        };
        if tier == MatchTier::UncertainPositional && exact_stable_ids.contains(&local.stable_id) {
            let line = function.start_line.or(function.line_number);
            tracing::debug!(
                path = %function.file_path,
                function = %function.function_name,
                local_function = %local.name,
                line = ?line,
                invocations = function.hit_count.unwrap_or(0),
                "dropping uncertain positional cloud match because local function already has an exact match"
            );
            omitted.push(function);
            continue;
        }
        if let Some(&idx) = indices.get(&local.stable_id) {
            groups[idx].1.push(function);
        } else {
            let idx = groups.len();
            indices.insert(local.stable_id.clone(), idx);
            groups.push((local, vec![function]));
        }
    }
    (groups, omitted)
}

fn unmatched_cloud_function(function: &CloudRuntimeFunction) -> UnmatchedCloudFunction {
    UnmatchedCloudFunction {
        path: function.file_path.clone(),
        name: function.function_name.clone(),
        line: function.start_line.or(function.line_number),
        invocations: function.hit_count.unwrap_or(0),
    }
}

/// Precedence tier of one cloud row when merging variants of a local function.
///
/// A non-`Called` row with positive `hit_count` ranks above `NeverCalled` and
/// `Untracked` so positive call evidence never degrades to `safe_to_delete`.
fn row_merge_tier(row: &CloudRuntimeFunction) -> u8 {
    let tier = tracking_state_tier(row.tracking_state);
    if row.hit_count.is_some_and(|hits| hits > 0) {
        tier.max(3)
    } else {
        tier
    }
}

const fn tracking_state_tier(state: CloudTrackingState) -> u8 {
    match state {
        CloudTrackingState::Called => 4,
        CloudTrackingState::NeverCalled => 2,
        CloudTrackingState::Untracked => 1,
        CloudTrackingState::Unknown => 0,
    }
}

const fn tier_to_tracking_state(tier: u8) -> CloudTrackingState {
    match tier {
        4 => CloudTrackingState::Called,
        3 | 0 => CloudTrackingState::Unknown,
        2 => CloudTrackingState::NeverCalled,
        _ => CloudTrackingState::Untracked,
    }
}

fn row_has_observation_evidence(row: &CloudRuntimeFunction) -> bool {
    matches!(
        row.tracking_state,
        CloudTrackingState::Called | CloudTrackingState::NeverCalled
    ) || row.hit_count.is_some_and(|hits| hits > 0)
}

const fn never_called_source_rank(source: CloudNeverCalledSource) -> u8 {
    match source {
        CloudNeverCalledSource::RuntimeObserved => 2,
        CloudNeverCalledSource::InventoryBackfill => 1,
        CloudNeverCalledSource::Unknown => 0,
    }
}

/// Merge multiple cloud rows that resolved to the same local AST function.
///
/// Keeps a single unambiguous non-null `column_number` regardless of primary
/// row order, and removes `column_number` when distinct non-null columns are
/// merged so combined metrics are not attributed to one column variant.
fn merge_cloud_function_rows<'a>(
    rows: &[&'a CloudRuntimeFunction],
) -> Cow<'a, CloudRuntimeFunction> {
    if let [only] = rows
        && row_merge_tier(only) == tracking_state_tier(only.tracking_state)
    {
        return Cow::Borrowed(only);
    }
    let winning_tier = rows
        .iter()
        .map(|row| row_merge_tier(row))
        .max()
        .unwrap_or(0);
    let merged_state = tier_to_tracking_state(winning_tier);
    let primary = select_primary_row(rows, winning_tier, merged_state);
    let never_called_source = if merged_state == CloudTrackingState::NeverCalled {
        rows.iter()
            .filter(|row| row.tracking_state == CloudTrackingState::NeverCalled)
            .map(|row| row.never_called_source)
            .max_by_key(|&source| never_called_source_rank(source))
            .unwrap_or(CloudNeverCalledSource::Unknown)
    } else {
        CloudNeverCalledSource::Unknown
    };
    let hit_count = merged_hit_count(rows, winning_tier, primary.hit_count);
    let deployments_observed = merged_deployments_observed(rows, winning_tier);
    let untracked_reason = if merged_state == CloudTrackingState::Untracked {
        rows.iter()
            .filter(|row| row.tracking_state == CloudTrackingState::Untracked)
            .find_map(|row| row.untracked_reason.clone())
            .or_else(|| rows.iter().find_map(|row| row.untracked_reason.clone()))
    } else {
        None
    };
    let period_tracking_state = merged_period_tracking_state(rows);
    let extra = merge_cloud_extra(rows, primary, merged_state);

    Cow::Owned(CloudRuntimeFunction {
        file_path: primary.file_path.clone(),
        repo_path: primary.repo_path.clone(),
        function_name: primary.function_name.clone(),
        stable_id: primary.stable_id.clone(),
        line_number: primary.line_number,
        start_line: primary.start_line,
        end_line: primary.end_line,
        hit_count,
        tracking_state: merged_state,
        never_called_source,
        deployments_observed,
        untracked_reason,
        period_tracking_state,
        extra,
    })
}

fn select_primary_row<'a>(
    rows: &[&'a CloudRuntimeFunction],
    winning_tier: u8,
    merged_state: CloudTrackingState,
) -> &'a CloudRuntimeFunction {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| row_merge_tier(row) == winning_tier)
        .max_by_key(|(index, row)| primary_row_key(row, merged_state, *index))
        .map_or(rows[0], |(_, row)| *row)
}

fn primary_row_key(
    row: &CloudRuntimeFunction,
    merged_state: CloudTrackingState,
    index: usize,
) -> (u8, u64, u32, bool, Reverse<usize>) {
    let source_rank = if merged_state == CloudTrackingState::NeverCalled {
        never_called_source_rank(row.never_called_source)
    } else {
        0
    };
    let has_column = row
        .extra
        .get("column_number")
        .is_some_and(|value| !value.is_null());
    (
        source_rank,
        row.hit_count.unwrap_or(0),
        row.deployments_observed,
        has_column,
        Reverse(index),
    )
}

fn merged_hit_count(
    rows: &[&CloudRuntimeFunction],
    winning_tier: u8,
    primary_hits: Option<u64>,
) -> Option<u64> {
    match winning_tier {
        4 => rows
            .iter()
            .filter(|row| {
                row.tracking_state == CloudTrackingState::Called
                    || row.hit_count.is_some_and(|hits| hits > 0)
            })
            .filter_map(|row| row.hit_count)
            .reduce(u64::saturating_add),
        3 => rows
            .iter()
            .filter_map(|row| row.hit_count.filter(|&hits| hits > 0))
            .reduce(u64::saturating_add),
        2 => Some(0),
        1 => None,
        _ => primary_hits,
    }
}

fn merged_deployments_observed(rows: &[&CloudRuntimeFunction], winning_tier: u8) -> u32 {
    if winning_tier >= 2 {
        rows.iter()
            .filter(|row| row_has_observation_evidence(row))
            .map(|row| row.deployments_observed)
            .max()
            .unwrap_or(0)
    } else {
        rows.iter()
            .map(|row| row.deployments_observed)
            .max()
            .unwrap_or(0)
    }
}

/// An unknown period state wins over each state without a call, so that a
/// `never_called` variant cannot hide it.
const fn period_state_rank(state: CloudTrackingState) -> u8 {
    match state {
        CloudTrackingState::Called => 3,
        CloudTrackingState::Unknown => 2,
        CloudTrackingState::NeverCalled => 1,
        CloudTrackingState::Untracked => 0,
    }
}

fn merged_period_tracking_state(rows: &[&CloudRuntimeFunction]) -> Option<CloudTrackingState> {
    let strongest = rows
        .iter()
        .filter_map(|row| row.period_tracking_state)
        .max_by_key(|&state| period_state_rank(state));
    if strongest == Some(CloudTrackingState::Called) {
        return strongest;
    }
    // Keep unbounded deployment-history call evidence when a variant omits
    // `period_tracking_state` so another variant's `never_called` cannot mask it.
    let has_unbounded_history_call = rows.iter().any(|row| {
        row.period_tracking_state.is_none()
            && history_u64(row, "deployments_called").is_some_and(|count| count > 0)
    });
    if has_unbounded_history_call {
        None
    } else {
        strongest
    }
}

pub(super) fn history_u64(row: &CloudRuntimeFunction, field: &str) -> Option<u64> {
    row.extra
        .get("previous_deployment_history")
        .and_then(|history| history.get(field))
        .and_then(serde_json::Value::as_u64)
}

fn merge_cloud_extra(
    rows: &[&CloudRuntimeFunction],
    primary: &CloudRuntimeFunction,
    merged_state: CloudTrackingState,
) -> serde_json::Map<String, serde_json::Value> {
    let mut extra = primary.extra.clone();
    backfill_secondary_extra(rows, merged_state, &mut extra);
    merge_test_coverage_extra(rows, &mut extra);
    merge_deployment_history_extra(rows, &mut extra);
    merge_column_number_extra(rows, &mut extra);
    extra
}

fn backfill_secondary_extra(
    rows: &[&CloudRuntimeFunction],
    merged_state: CloudTrackingState,
    extra: &mut serde_json::Map<String, serde_json::Value>,
) {
    let mut ordered: Vec<(usize, &CloudRuntimeFunction)> =
        rows.iter().copied().enumerate().collect();
    ordered.sort_by(|(left_idx, left), (right_idx, right)| {
        (
            row_merge_tier(right),
            primary_row_key(right, merged_state, *right_idx),
        )
            .cmp(&(
                row_merge_tier(left),
                primary_row_key(left, merged_state, *left_idx),
            ))
    });
    for (_, row) in ordered {
        for (key, value) in &row.extra {
            if matches!(
                key.as_str(),
                "column_number"
                    | "covered_by_test"
                    | "test_hit_count"
                    | "previous_deployment_history"
            ) {
                continue;
            }
            let replace = match extra.get(key) {
                None => true,
                Some(existing) => existing.is_null() && !value.is_null(),
            };
            if replace {
                extra.insert(key.clone(), value.clone());
            }
        }
    }
}

fn merge_column_number_extra(
    rows: &[&CloudRuntimeFunction],
    extra: &mut serde_json::Map<String, serde_json::Value>,
) {
    let mut distinct: Option<&serde_json::Value> = None;
    for row in rows {
        let Some(column) = row
            .extra
            .get("column_number")
            .filter(|value| !value.is_null())
        else {
            continue;
        };
        match distinct {
            None => distinct = Some(column),
            Some(prev) if prev != column => {
                extra.remove("column_number");
                return;
            }
            Some(_) => {}
        }
    }
    if let Some(column) = distinct {
        extra.insert("column_number".to_owned(), column.clone());
    }
}

fn merge_test_coverage_extra(
    rows: &[&CloudRuntimeFunction],
    extra: &mut serde_json::Map<String, serde_json::Value>,
) {
    let mut covered: Option<bool> = None;
    let mut test_hits: Option<u64> = None;
    for row in rows {
        match row
            .extra
            .get("covered_by_test")
            .and_then(serde_json::Value::as_bool)
        {
            Some(true) => covered = Some(true),
            Some(false) if covered.is_none() => covered = Some(false),
            _ => {}
        }
        if let Some(hits) = row
            .extra
            .get("test_hit_count")
            .and_then(serde_json::Value::as_u64)
        {
            test_hits = Some(test_hits.map_or(hits, |total| total.saturating_add(hits)));
        }
    }
    if let Some(covered) = covered {
        extra.insert(
            "covered_by_test".to_owned(),
            serde_json::Value::Bool(covered),
        );
    }
    if let Some(hits) = test_hits {
        extra.insert("test_hit_count".to_owned(), serde_json::Value::from(hits));
    }
}

fn merge_deployment_history_extra(
    rows: &[&CloudRuntimeFunction],
    extra: &mut serde_json::Map<String, serde_json::Value>,
) {
    struct HistoryCandidate<'a> {
        key: (u64, u64, Reverse<usize>),
        map: &'a serde_json::Map<String, serde_json::Value>,
    }

    let mut best_history: Option<HistoryCandidate<'_>> = None;
    let mut max_called: Option<u64> = None;
    let mut max_observed: Option<u64> = None;
    for (index, row) in rows.iter().enumerate() {
        let Some(history) = row
            .extra
            .get("previous_deployment_history")
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        let called = history
            .get("deployments_called")
            .and_then(serde_json::Value::as_u64);
        let observed = history
            .get("deployments_observed")
            .and_then(serde_json::Value::as_u64);
        if let Some(value) = called {
            max_called = Some(max_called.map_or(value, |current| current.max(value)));
        }
        if let Some(value) = observed {
            max_observed = Some(max_observed.map_or(value, |current| current.max(value)));
        }
        let key = (called.unwrap_or(0), observed.unwrap_or(0), Reverse(index));
        if best_history.as_ref().is_none_or(|best| key > best.key) {
            best_history = Some(HistoryCandidate { key, map: history });
        }
    }
    let Some(best) = best_history else {
        return;
    };
    let mut merged = best.map.clone();
    if let Some(called) = max_called {
        merged.insert(
            "deployments_called".to_owned(),
            serde_json::Value::from(called),
        );
    }
    if let Some(observed) = max_observed {
        merged.insert(
            "deployments_observed".to_owned(),
            serde_json::Value::from(observed),
        );
    }
    extra.insert(
        "previous_deployment_history".to_owned(),
        serde_json::Value::Object(merged),
    );
}

fn collect_called_cloud_function(
    entries: &mut CloudMergeEntries,
    function: &CloudRuntimeFunction,
    local: &StaticFunctionInfo,
    weighted: Option<u64>,
    min_invocations_hot: u64,
) {
    if let Some(invocations) = function.hit_count
        && invocations >= min_invocations_hot
    {
        entries
            .hot_paths
            .push(cloud_hot_path(local, invocations, function));
    }
    if let Some(invocations) = function.hit_count {
        entries
            .synthesized_blast_radius
            .push(cloud_blast_radius(local, weighted, function));
        entries
            .synthesized_importance
            .push(cloud_importance(local, invocations));
    }
}

fn cloud_hot_path(
    local: &StaticFunctionInfo,
    invocations: u64,
    function: &CloudRuntimeFunction,
) -> RuntimeCoverageHotPath {
    RuntimeCoverageHotPath {
        id: stable_runtime_id("hot", &local.path, &local.name, local.start_line),
        legacy_id: None,
        stable_id: Some(local.stable_id.clone()),
        path: local.path.clone(),
        function: local.name.clone(),
        line: local.start_line,
        end_line: local.end_line,
        invocations,
        percentile: 100,
        actions: Vec::new(),
        optimization_target: local
            .cost
            .map(|cost| optimization_target(invocations, cost, None)),
        cloud_context: cloud_rows::cloud_context(&function.extra),
    }
}

fn cloud_blast_radius(
    local: &StaticFunctionInfo,
    weighted: Option<u64>,
    function: &CloudRuntimeFunction,
) -> fallow_output::RuntimeCoverageBlastRadiusEntry {
    fallow_output::RuntimeCoverageBlastRadiusEntry {
        id: stable_runtime_id("blast", &local.path, &local.name, local.start_line),
        legacy_id: None,
        stable_id: Some(local.stable_id.clone()),
        file: local.path.clone(),
        function: local.name.clone(),
        line: local.start_line,
        caller_count: local.caller_count,
        caller_count_weighted_by_traffic: weighted,
        deploys_touched: Some(function.deployments_observed),
        risk_band: risk_band(local.caller_count),
        cloud_context: None,
    }
}

fn cloud_importance(
    local: &StaticFunctionInfo,
    invocations: u64,
) -> (fallow_output::RuntimeCoverageImportanceEntry, Option<u32>) {
    let owner_count = local.owner_count.unwrap_or(0);
    (
        fallow_output::RuntimeCoverageImportanceEntry {
            id: stable_runtime_id("importance", &local.path, &local.name, local.start_line),
            legacy_id: None,
            stable_id: Some(local.stable_id.clone()),
            file: local.path.clone(),
            function: local.name.clone(),
            line: local.start_line,
            invocations,
            cyclomatic: local.cyclomatic,
            owner_count,
            importance_score: 0.0,
            reason: importance_reason(invocations, local.cyclomatic, local.owner_count),
        },
        local.owner_count,
    )
}

/// Which lookup tier matched a cloud runtime function to a local AST entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MatchTier {
    /// Matched by stable id, exact `(path, name, line)`, or nearby `(path, name)`.
    Exact,
    /// Matched by `(path, line)` positional fallback with an equivalent
    /// normalized explicit name (for example `exports.foo`, `Class.method`,
    /// `Class#method`, `bound foo`, or bare `foo` vs `get foo`).
    AliasPositional,
    /// Matched by `(path, line)` positional fallback because at least one side
    /// is anonymous, synthetic, or a callee-named callback.
    UncertainPositional,
}

/// Pick the one static function that starts on the runtime function's line.
///
/// Reached only after the name tiers missed, so the raw name is known to
/// disagree. A single candidate on the line is that function; several mean
/// nested definitions opening on one line, and the end line breaks the tie
/// when the runtime reported one. Rejects the match when both sides carry
/// distinct explicit non-anonymous identifier names or opposite accessor kinds.
pub(super) fn positional_cloud_candidate(
    candidates: &[StaticFunctionInfo],
    cloud_name: &str,
    end_line: Option<u32>,
) -> Option<(StaticFunctionInfo, MatchTier)> {
    let selected = if let [only] = candidates {
        only
    } else {
        let end_line = end_line?;
        let mut best: Option<(&StaticFunctionInfo, u32)> = None;
        let mut tied = false;
        for candidate in candidates {
            let distance = candidate.end_line.abs_diff(end_line);
            match best {
                None => {
                    best = Some((candidate, distance));
                    tied = false;
                }
                Some((_, current)) if distance < current => {
                    best = Some((candidate, distance));
                    tied = false;
                }
                Some((_, current)) if distance == current => tied = true,
                Some(_) => {}
            }
        }
        if tied {
            return None;
        }
        best?.0
    };
    positional_match_tier(cloud_name, selected).map(|tier| (selected.clone(), tier))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessorKind {
    Get,
    Set,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NormalizedPositionalName<'a> {
    accessor: Option<AccessorKind>,
    ident: &'a str,
}

/// Classify a positional fallback pair as an equivalent normalized alias,
/// an uncertain anonymous/callback fallback, or incompatible (`None`).
fn positional_match_tier(cloud_name: &str, candidate: &StaticFunctionInfo) -> Option<MatchTier> {
    if candidate.is_callback
        || is_anonymous_or_synthetic_name(cloud_name)
        || is_anonymous_or_synthetic_name(&candidate.name)
    {
        return Some(MatchTier::UncertainPositional);
    }
    let cloud = normalize_positional_name(cloud_name);
    let local = normalize_positional_name(&candidate.name);
    if cloud.ident == local.ident && accessors_compatible(cloud.accessor, local.accessor) {
        Some(MatchTier::AliasPositional)
    } else {
        None
    }
}

const fn accessors_compatible(left: Option<AccessorKind>, right: Option<AccessorKind>) -> bool {
    !matches!(
        (left, right),
        (Some(AccessorKind::Get), Some(AccessorKind::Set))
            | (Some(AccessorKind::Set), Some(AccessorKind::Get))
    )
}

/// The name of a function without its qualifier and prefixes. All anonymous and
/// synthetic names share one key, because only their position tells them apart.
pub(super) fn name_key(raw: &str) -> &str {
    if is_anonymous_or_synthetic_name(raw) {
        "<anonymous>"
    } else {
        normalize_positional_name(raw).ident
    }
}

fn is_anonymous_or_synthetic_name(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || (trimmed.starts_with('<') && trimmed.ends_with('>'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || trimmed.eq_ignore_ascii_case("module.exports")
    {
        return true;
    }
    let normalized = normalize_positional_name(trimmed).ident;
    normalized.is_empty()
        || (normalized.starts_with('<') && normalized.ends_with('>'))
        || (normalized.starts_with('(') && normalized.ends_with(')'))
        || normalized.eq_ignore_ascii_case("default")
        || normalized.eq_ignore_ascii_case("anonymous")
        || normalized.eq_ignore_ascii_case("anon")
        || is_numbered_anonymous_placeholder(normalized)
}

fn is_numbered_anonymous_placeholder(name: &str) -> bool {
    let Some(prefix) = name.get(..10) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("anonymous_") {
        return false;
    }
    let suffix = &name[10..];
    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
}

fn normalize_positional_name(raw: &str) -> NormalizedPositionalName<'_> {
    let (mut accessor, name) = strip_name_prefixes(raw.trim(), None);
    let qualified = strip_member_qualifier(name);
    let (tail_accessor, ident) = strip_name_prefixes(qualified, accessor);
    accessor = tail_accessor;
    NormalizedPositionalName { accessor, ident }
}

fn strip_member_qualifier(name: &str) -> &str {
    if let Some((_, tail)) = name.rsplit_once('.')
        && !tail.is_empty()
    {
        return strip_hash_member_qualifier(tail.trim());
    }
    strip_hash_member_qualifier(name)
}

fn strip_hash_member_qualifier(name: &str) -> &str {
    if let Some((owner, tail)) = name.rsplit_once('#')
        && !owner.is_empty()
        && !tail.is_empty()
    {
        return tail.trim();
    }
    name
}

fn strip_name_prefixes(
    mut name: &str,
    mut accessor: Option<AccessorKind>,
) -> (Option<AccessorKind>, &str) {
    loop {
        if let Some(rest) = name.strip_prefix("get ") {
            accessor = Some(AccessorKind::Get);
            name = rest.trim_start();
            continue;
        }
        if let Some(rest) = name.strip_prefix("set ") {
            accessor = Some(AccessorKind::Set);
            name = rest.trim_start();
            continue;
        }
        let mut stripped = false;
        for prefix in ["bound ", "async ", "static "] {
            if let Some(rest) = name.strip_prefix(prefix) {
                name = rest.trim_start();
                stripped = true;
                break;
            }
        }
        if !stripped {
            return (accessor, name);
        }
    }
}

#[cfg(test)]
#[path = "cloud_join_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cloud_report_tests.rs"]
mod report_tests;

#[cfg(test)]
#[path = "cloud_safety_tests.rs"]
mod safety_tests;
