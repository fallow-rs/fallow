//! Per-project type-aware metadata reconciliation, isolating suppressed
//! candidate queries from project counters and status transitions.

use super::*;

#[derive(Default, Deserialize)]
struct SymbolUseProjectData {
    #[serde(default)]
    owning_projects: Vec<String>,
    #[serde(default)]
    closed_world_eligible: bool,
    #[serde(default)]
    edit_blockers: Vec<SemanticEditBlocker>,
}

const fn is_project_failure_reason(reason: SemanticGapReason) -> bool {
    matches!(
        reason,
        SemanticGapReason::NoProject
            | SemanticGapReason::AmbiguousProject
            | SemanticGapReason::BlockingDiagnostics
            | SemanticGapReason::SvelteVirtualModuleExports
            | SemanticGapReason::UnknownSymbol
            | SemanticGapReason::IncompleteProjectCoverage
    )
}

const fn is_cross_project_omission(reason: SemanticGapReason) -> bool {
    matches!(
        reason,
        SemanticGapReason::UnknownSymbol | SemanticGapReason::IncompleteProjectCoverage
    )
}

const fn is_unsuppressed_symbol_use_target(target: &QueryTarget) -> bool {
    matches!(
        target,
        QueryTarget::ClassMember(_)
            | QueryTarget::UnusedExport(_)
            | QueryTarget::UnusedType(_)
            | QueryTarget::TestOnlyExport(_)
    )
}

fn raw_project_meta(project: SemanticProjectResponse) -> TypeAwareProjectMeta {
    TypeAwareProjectMeta {
        config: project.config,
        source: project.source,
        status: project.status,
        candidate_count: project.candidate_count,
        confirmed_used_count: project.confirmed_used_count,
        contract_preserved_count: project.contract_preserved_count,
        no_static_references_count: project.no_static_references_count,
        fix_eligible_count: project.fix_eligible_count,
        unresolved_count: project.unresolved_count,
        abstained_count: project.abstained_count,
        blocking_diagnostic_count: project.blocking_diagnostic_count,
        source_file_count: project.source_file_count,
        program_reused: Some(project.program_reused),
        program_shared_across_queries: Some(project.program_reused),
        program_reused_from_previous_snapshot: project.program_reused_from_previous_snapshot,
        snapshot_revision: project.snapshot_revision,
        invalidation_kind: project.invalidation_kind,
        reason_code: project.reason_code,
        abstain_reason: None,
    }
}

fn setup_baseline_project_meta(project: SemanticProjectResponse) -> TypeAwareProjectMeta {
    let (status, reason_code) = if project.blocking_diagnostic_count > 0 {
        (
            TypeAwareProjectStatus::Unavailable,
            project
                .reason_code
                .or(Some(SemanticGapReason::BlockingDiagnostics)),
        )
    } else if project.reason_code == Some(SemanticGapReason::SvelteVirtualModuleExports) {
        (
            TypeAwareProjectStatus::Unavailable,
            Some(SemanticGapReason::SvelteVirtualModuleExports),
        )
    } else {
        (TypeAwareProjectStatus::Complete, None)
    };
    TypeAwareProjectMeta {
        config: project.config,
        source: project.source,
        status,
        candidate_count: 0,
        confirmed_used_count: 0,
        contract_preserved_count: 0,
        no_static_references_count: 0,
        fix_eligible_count: 0,
        unresolved_count: 0,
        abstained_count: 0,
        blocking_diagnostic_count: project.blocking_diagnostic_count,
        source_file_count: project.source_file_count,
        program_reused: Some(project.program_reused),
        program_shared_across_queries: Some(project.program_reused),
        program_reused_from_previous_snapshot: project.program_reused_from_previous_snapshot,
        snapshot_revision: project.snapshot_revision,
        invalidation_kind: project.invalidation_kind,
        reason_code,
        abstain_reason: None,
    }
}

fn record_project_abstention(
    project: &mut TypeAwareProjectMeta,
    reason_code: Option<SemanticGapReason>,
) {
    project.abstained_count += 1;
    if let Some(reason) = reason_code
        && is_project_failure_reason(reason)
        && project.reason_code.is_none()
    {
        project.reason_code = Some(reason);
    }
}

fn record_unsuppressed_owner_outcome(
    project: &mut TypeAwareProjectMeta,
    symbol: &SemanticSymbol,
    result: &SemanticQueryResponse,
    closed_world_eligible: bool,
    has_edit_blockers: bool,
) {
    project.candidate_count += 1;
    match result.assertion.as_str() {
        "confirmed-used" => {
            project.confirmed_used_count += 1;
            return;
        }
        "contract-preserved" => {
            project.contract_preserved_count += 1;
            return;
        }
        "confirmed-no-static-references" => {
            project.no_static_references_count += 1;
            if closed_world_eligible
                && !has_edit_blockers
                && symbol.declaration_kind == "class_method"
            {
                project.fix_eligible_count += 1;
            }
            return;
        }
        _ => {}
    }
    let own_omission = result
        .omissions
        .iter()
        .find(|omission| !is_cross_project_omission(omission.reason_code));
    if result.status == SemanticCompleteness::Complete || own_omission.is_none() {
        project.unresolved_count += 1;
    } else {
        record_project_abstention(project, own_omission.map(|omission| omission.reason_code));
    }
}

fn record_unowned_unsuppressed_failure(
    metas: &mut [TypeAwareProjectMeta],
    original_abstained: &[(bool, Option<SemanticGapReason>)],
    reason_code: Option<SemanticGapReason>,
) {
    if reason_code == Some(SemanticGapReason::NoProject) || metas.is_empty() {
        return;
    }
    if metas.len() == 1 {
        metas[0].candidate_count += 1;
        record_project_abstention(&mut metas[0], reason_code);
        return;
    }
    let mut matched = false;
    for (idx, meta) in metas.iter_mut().enumerate() {
        let (was_abstained, orig_reason) = original_abstained[idx];
        let matches_project = if reason_code == Some(SemanticGapReason::BlockingDiagnostics) {
            meta.blocking_diagnostic_count > 0
        } else {
            was_abstained && orig_reason == reason_code
        };
        if matches_project {
            meta.candidate_count += 1;
            record_project_abstention(meta, reason_code);
            matched = true;
        }
    }
    if !matched {
        for (idx, meta) in metas.iter_mut().enumerate() {
            if original_abstained[idx].0 {
                meta.candidate_count += 1;
                record_project_abstention(meta, reason_code);
            }
        }
    }
}

fn replay_unsuppressed_project_result(
    metas: &mut [TypeAwareProjectMeta],
    original_abstained: &[(bool, Option<SemanticGapReason>)],
    symbol: &SemanticSymbol,
    result: &SemanticQueryResponse,
) {
    let data: SymbolUseProjectData =
        serde_json::from_value(result.data.clone()).unwrap_or_default();
    if data.owning_projects.is_empty() {
        record_unowned_unsuppressed_failure(metas, original_abstained, result.reason_code);
        return;
    }
    let owners: BTreeSet<&str> = data.owning_projects.iter().map(String::as_str).collect();
    let has_edit_blockers = !data.edit_blockers.is_empty();
    for meta in metas.iter_mut() {
        if owners.contains(meta.config.as_str()) {
            record_unsuppressed_owner_outcome(
                meta,
                symbol,
                result,
                data.closed_world_eligible,
                has_edit_blockers,
            );
        }
    }
    let has_unknown_symbol = result
        .omissions
        .iter()
        .any(|omission| omission.reason_code == SemanticGapReason::UnknownSymbol);
    if !has_unknown_symbol {
        return;
    }
    for (idx, meta) in metas.iter_mut().enumerate() {
        if !owners.contains(meta.config.as_str())
            && original_abstained[idx].0
            && original_abstained[idx].1 == Some(SemanticGapReason::UnknownSymbol)
        {
            meta.candidate_count += 1;
            record_project_abstention(meta, Some(SemanticGapReason::UnknownSymbol));
        }
    }
}

pub fn build(
    projects: Vec<SemanticProjectResponse>,
    request: &SemanticRequest,
    targets: &BTreeMap<usize, QueryTarget>,
    results: &[SemanticQueryResponse],
) -> Vec<TypeAwareProjectMeta> {
    let has_suppressed_queries = targets
        .values()
        .any(|target| matches!(target, QueryTarget::SuppressedCandidate { .. }));
    if !has_suppressed_queries {
        return projects.into_iter().map(raw_project_meta).collect();
    }

    // Sidecar project accounting counts every `symbol-use` query, including
    // optional suppressed-candidate queries, and flips a healthy project to
    // `unavailable` when any query abstains. Rebuild per-project counts from
    // unsuppressed queries only while preserving genuine project setup
    // failures (`blocking_diagnostic_count > 0` or `svelte-virtual-module-exports`).
    let original_abstained: Vec<(bool, Option<SemanticGapReason>)> = projects
        .iter()
        .map(|project| (project.abstained_count > 0, project.reason_code))
        .collect();
    let mut metas: Vec<TypeAwareProjectMeta> = projects
        .into_iter()
        .map(setup_baseline_project_meta)
        .collect();

    for result in results {
        let Some(target) = targets.get(&result.query_id) else {
            continue;
        };
        if !is_unsuppressed_symbol_use_target(target) {
            continue;
        }
        let Some(SemanticQuery::SymbolUse { symbol, .. }) = request
            .queries
            .iter()
            .find(|query| query.id() == result.query_id)
        else {
            continue;
        };
        replay_unsuppressed_project_result(&mut metas, &original_abstained, symbol, result);
    }

    for meta in &mut metas {
        if meta.status == TypeAwareProjectStatus::Complete && meta.abstained_count > 0 {
            meta.status = TypeAwareProjectStatus::Unavailable;
        }
    }
    metas
}
