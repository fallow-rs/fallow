//! Per-project type-aware metadata reconciliation and exhaustive abstention
//! reason accounting.

use super::*;

pub(super) fn query_summary(result: &SemanticQueryResponse) -> SemanticQuerySummary {
    SemanticQuerySummary {
        query_id: result.query_id,
        capability: result.operation.capability(),
        assertion: result.assertion.clone(),
        status: result.status,
        reason_code: result.reason_code,
        total_evidence_count: result.total_evidence_count,
        truncated: result.truncated,
        omissions: result.omissions.clone(),
        input_gaps: result.input_gaps.clone(),
        actions: result.actions.clone(),
    }
}

pub(super) fn record_abstention_reason(
    counts: &mut TypeAwareAbstentionCounts,
    decision: &SemanticCandidateDecision,
) {
    let Some(reason) = decision.reason_code else {
        if decision.decision == SemanticCandidateDecisionKind::RetainedAbstained
            && decision.total_evidence_count > 0
        {
            counts.non_crediting_evidence += 1;
        } else {
            counts.other += 1;
        }
        return;
    };
    match reason {
        SemanticGapReason::NoProject => counts.no_project += 1,
        SemanticGapReason::AmbiguousProject => counts.ambiguous_project += 1,
        SemanticGapReason::BlockingDiagnostics => counts.blocking_diagnostics += 1,
        SemanticGapReason::SvelteVirtualModuleExports => {
            counts.svelte_virtual_module_exports += 1;
        }
        SemanticGapReason::UnknownSymbol => counts.unknown_symbol += 1,
        SemanticGapReason::UnsupportedSyntax => counts.unsupported_syntax += 1,
        SemanticGapReason::Capacity => counts.capacity += 1,
        SemanticGapReason::UnresolvedTypes => counts.unresolved_types += 1,
        SemanticGapReason::IncompleteProjectCoverage => {
            counts.incomplete_project_coverage += 1;
        }
        SemanticGapReason::FrameworkContractProvenance => {
            counts.framework_contract_provenance += 1;
        }
        SemanticGapReason::EvidenceLimit => counts.evidence_limit += 1,
        SemanticGapReason::DynamicBehavior => counts.dynamic_behavior += 1,
        SemanticGapReason::VirtualDispatch => counts.virtual_dispatch += 1,
        SemanticGapReason::DynamicMemberAccess => counts.dynamic_member_access += 1,
        SemanticGapReason::DecoratedDeclaration => counts.decorated_declaration += 1,
        SemanticGapReason::OptionalContract => counts.optional_contract += 1,
        SemanticGapReason::AccessorPair => counts.accessor_pair += 1,
        SemanticGapReason::OverloadSet => counts.overload_set += 1,
        SemanticGapReason::AbstractDeclaration => counts.abstract_declaration += 1,
        SemanticGapReason::UnknownEntryPoint
        | SemanticGapReason::NoApiEntryPoint
        | SemanticGapReason::AttachedComment => counts.other += 1,
    }
}

pub(super) fn validate_result_projects(
    result: &SemanticQueryResponse,
    known_projects: &BTreeSet<&str>,
) -> Result<(), TypeAwareError> {
    if result.operation != SemanticOperation::SymbolUse {
        if result.projects.is_some() || !result.failed_projects.is_empty() {
            return Err(TypeAwareError::from(format!(
                "type-aware query {} returned unexpected symbol-use projects",
                result.query_id
            )));
        }
        return Ok(());
    }
    let Some(projects) = &result.projects else {
        return Err(TypeAwareError::from(format!(
            "type-aware symbol-use query {} omitted projects",
            result.query_id
        )));
    };
    if !projects.windows(2).all(|items| items[0] < items[1]) {
        return Err(TypeAwareError::from(format!(
            "type-aware symbol-use query {} returned unsorted or duplicate projects",
            result.query_id
        )));
    }
    if projects
        .iter()
        .any(|config| !known_projects.contains(config.as_str()))
    {
        return Err(TypeAwareError::from(format!(
            "type-aware symbol-use query {} named an unknown project",
            result.query_id
        )));
    }
    if !result
        .failed_projects
        .windows(2)
        .all(|items| items[0] < items[1])
        || result
            .failed_projects
            .iter()
            .any(|config| !projects.contains(config))
    {
        return Err(TypeAwareError::from(format!(
            "type-aware symbol-use query {} returned invalid failed_projects",
            result.query_id
        )));
    }
    Ok(())
}

fn has_project_setup_failure(project: &SemanticProjectResponse) -> bool {
    project.blocking_diagnostic_count > 0
        || project.reason_code == Some(SemanticGapReason::SvelteVirtualModuleExports)
}

fn collect_unsuppressed_failed_projects<'a>(
    results: &'a [SemanticQueryResponse],
    targets: &BTreeMap<usize, QueryTarget>,
) -> BTreeSet<&'a str> {
    results
        .iter()
        .filter(|result| {
            result.operation == SemanticOperation::SymbolUse
                && !matches!(
                    targets.get(&result.query_id),
                    Some(QueryTarget::SuppressedCandidate { .. })
                )
        })
        .flat_map(|result| result.failed_projects.iter().map(String::as_str))
        .collect()
}

pub(super) fn from_response(project: SemanticProjectResponse) -> TypeAwareProjectMeta {
    TypeAwareProjectMeta {
        config: project.config,
        source: project.source,
        status: project.status,
        candidate_count: 0,
        confirmed_used_count: 0,
        contract_preserved_count: 0,
        no_static_references_count: 0,
        fix_eligible_count: 0,
        unresolved_count: 0,
        abstained_count: 0,
        blocking_diagnostic_count: project.blocking_diagnostic_count,
        blocking_diagnostics: project.blocking_diagnostics,
        unresolved_requests: project.unresolved_requests,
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

fn baseline_project_meta(
    project: SemanticProjectResponse,
    unsuppressed_failed_projects: &BTreeSet<&str>,
    has_suppressed_queries: bool,
) -> TypeAwareProjectMeta {
    let (status, reason_code) = if has_project_setup_failure(&project) {
        (project.status, project.reason_code)
    } else if unsuppressed_failed_projects.contains(project.config.as_str()) {
        (
            TypeAwareProjectStatus::Unavailable,
            Some(SemanticGapReason::UnknownSymbol),
        )
    } else if has_suppressed_queries {
        (TypeAwareProjectStatus::Complete, None)
    } else {
        (project.status, project.reason_code)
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
        blocking_diagnostics: project.blocking_diagnostics,
        unresolved_requests: project.unresolved_requests,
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

fn record_project_decision(
    project: &mut TypeAwareProjectMeta,
    decision: &SemanticCandidateDecision,
) {
    project.candidate_count += 1;
    match decision.decision {
        SemanticCandidateDecisionKind::ConfirmedUsed => {
            project.confirmed_used_count += 1;
        }
        SemanticCandidateDecisionKind::ContractPreserved => {
            project.contract_preserved_count += 1;
        }
        SemanticCandidateDecisionKind::ConfirmedNoStaticReferences => {
            project.no_static_references_count += 1;
            project.fix_eligible_count += usize::from(decision.closed_world_eligible);
        }
        SemanticCandidateDecisionKind::RetainedUnresolved => {
            project.unresolved_count += 1;
        }
        SemanticCandidateDecisionKind::RetainedAbstained => {
            project.abstained_count += 1;
        }
    }
}

/// Build per-project metadata from wire project provenance, unsuppressed
/// query failures, and final reconciled decisions. Overlapping project owners
/// each count their own queries, and symbol-level abstentions never mark a
/// healthy project unavailable.
pub(super) fn build(
    projects: Vec<SemanticProjectResponse>,
    results: &[SemanticQueryResponse],
    targets: &BTreeMap<usize, QueryTarget>,
    decisions: &[SemanticCandidateDecision],
) -> Vec<TypeAwareProjectMeta> {
    let has_suppressed_queries = targets
        .values()
        .any(|target| matches!(target, QueryTarget::SuppressedCandidate { .. }));
    let unsuppressed_failed_projects = collect_unsuppressed_failed_projects(results, targets);
    let mut metas: Vec<TypeAwareProjectMeta> = projects
        .into_iter()
        .map(|project| {
            baseline_project_meta(
                project,
                &unsuppressed_failed_projects,
                has_suppressed_queries,
            )
        })
        .collect();
    let index_by_config: FxHashMap<String, usize> = metas
        .iter()
        .enumerate()
        .map(|(index, meta)| (meta.config.clone(), index))
        .collect();
    for decision in decisions {
        let mut seen = BTreeSet::new();
        for owner in &decision.owning_projects {
            if !seen.insert(owner.as_str()) {
                continue;
            }
            if let Some(&index) = index_by_config.get(owner.as_str()) {
                record_project_decision(&mut metas[index], decision);
            }
        }
    }
    metas
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn summary_json(input_gaps: Option<serde_json::Value>) -> serde_json::Value {
        let mut wire = json!({
            "query_id": 7,
            "operation": "symbol-use",
            "assertion": "confirmed-no-static-references",
            "status": "complete",
            "reason_code": null,
            "actions": [],
            "evidence": [],
            "total_evidence_count": 0,
            "truncated": false,
            "omissions": [],
            "data": {}
        });
        if let Some(gaps) = input_gaps {
            wire["input_gaps"] = gaps;
        }
        let response: SemanticQueryResponse =
            serde_json::from_value(wire).expect("the wire result is valid");
        serde_json::to_value(query_summary(&response)).expect("the summary serializes")
    }

    #[test]
    fn query_summary_forwards_input_gaps_and_omits_an_empty_list() {
        let gaps = json!([
            { "kind": "unresolved-module-request", "count": 3 },
            { "kind": "untyped-member-read", "count": 2 },
            { "kind": "untyped-heritage", "count": 1 },
            { "kind": "untyped-public-signature", "count": 4 }
        ]);
        assert_eq!(summary_json(Some(gaps.clone()))["input_gaps"], gaps);
        assert!(summary_json(None).get("input_gaps").is_none());
    }
}
