//! Merge of the metadata of two semantic capability batches.

use fallow_types::envelope::{TypeAwareMeta, TypeAwareProjectMeta, TypeAwareProjectStatus};
use fallow_types::semantic::{
    DEFERRED_PROJECT_CONFIG_HASH, SemanticAnalysisIdentity, SemanticCompleteness,
};
use fallow_types::sort_rows;

/// Merge a second semantic capability batch into one run-level metadata block.
/// This preserves the conservative completeness state and keeps every query
/// visible to report, audit, SARIF, MCP, and editor consumers.
pub fn merge_type_aware_meta(base: &mut TypeAwareMeta, overlay: TypeAwareMeta) {
    merge_execution_header(base, &overlay);
    merge_counters(base, &overlay);
    merge_queries_and_decisions(base, overlay.queries, overlay.candidate_decisions);
    base.symbol_traces.extend(overlay.symbol_traces);
    base.symbol_impacts.extend(overlay.symbol_impacts);
    if overlay.api_surface.is_some() {
        base.api_surface = overlay.api_surface;
    }
    if overlay.type_coupling.is_some() {
        base.type_coupling = overlay.type_coupling;
    }
    merge_selected_tsconfigs(&mut base.selected_tsconfigs, overlay.selected_tsconfigs);
    merge_projects(&mut base.projects, overlay.projects);
    base.warnings.extend(overlay.warnings);
    merge_semantic_identity(&mut base.identity, overlay.identity);
}

fn merge_execution_header(base: &mut TypeAwareMeta, overlay: &TypeAwareMeta) {
    if overlay.executed {
        base.executed = true;
        base.protocol_version = overlay.protocol_version;
        base.sidecar_version.clone_from(&overlay.sidecar_version);
        base.backend.clone_from(&overlay.backend);
        base.backend_version.clone_from(&overlay.backend_version);
    }
}

fn merge_queries_and_decisions(
    base: &mut TypeAwareMeta,
    queries: Vec<fallow_types::semantic::SemanticQuerySummary>,
    decisions: Vec<fallow_types::semantic::SemanticCandidateDecision>,
) {
    base.queries.extend(queries);
    base.queries.sort_by_key(|query| query.query_id);
    base.candidate_decisions.extend(decisions);
    sort_rows(&mut base.candidate_decisions, |left, right| {
        left.subject
            .path
            .cmp(&right.subject.path)
            .then(left.subject.line.cmp(&right.subject.line))
            .then(left.subject.col.cmp(&right.subject.col))
            .then(left.query_id.cmp(&right.query_id))
    });
}

fn merge_selected_tsconfigs(base: &mut Vec<String>, overlay: Vec<String>) {
    for project in overlay {
        if !base.contains(&project) {
            base.push(project);
        }
    }
    base.sort();
}

fn merge_projects(base: &mut Vec<TypeAwareProjectMeta>, overlay: Vec<TypeAwareProjectMeta>) {
    for overlay_project in overlay {
        if let Some(existing) = base
            .iter_mut()
            .find(|project| project.config == overlay_project.config)
        {
            merge_project_entry(existing, overlay_project);
        } else {
            base.push(overlay_project);
        }
    }
    sort_rows(base, |left, right| left.config.cmp(&right.config));
}

fn merge_project_entry(existing: &mut TypeAwareProjectMeta, overlay: TypeAwareProjectMeta) {
    let existing_blocked =
        existing.blocking_diagnostic_count > 0 || !existing.blocking_diagnostics.is_empty();
    let overlay_blocked =
        overlay.blocking_diagnostic_count > 0 || !overlay.blocking_diagnostics.is_empty();
    let replace_blocking = overlay_blocked
        && (!existing_blocked
            || (existing.blocking_diagnostics.is_empty()
                && !overlay.blocking_diagnostics.is_empty()));
    if replace_blocking {
        existing.status = TypeAwareProjectStatus::Unavailable;
        if overlay.reason_code.is_some() {
            existing.reason_code = overlay.reason_code;
        }
        existing.blocking_diagnostic_count = overlay.blocking_diagnostic_count;
        existing.blocking_diagnostics = overlay.blocking_diagnostics;
    }
    if existing.unresolved_requests.is_none() && overlay.unresolved_requests.is_some() {
        existing.unresolved_requests = overlay.unresolved_requests;
    }
}

fn merge_counters(base: &mut TypeAwareMeta, overlay: &TypeAwareMeta) {
    base.warning_count += overlay.warning_count;
    base.candidate_count += overlay.candidate_count;
    base.confirmed_used_count += overlay.confirmed_used_count;
    base.contract_preserved_count += overlay.contract_preserved_count;
    base.no_static_references_count += overlay.no_static_references_count;
    base.fix_eligible_count += overlay.fix_eligible_count;
    base.unresolved_count += overlay.unresolved_count;
    base.abstained_count += overlay.abstained_count;
    base.abstention_reasons
        .merge_from(&overlay.abstention_reasons);
    base.elapsed_ms += overlay.elapsed_ms;
    base.phase_timings_ms.project_setup += overlay.phase_timings_ms.project_setup;
    base.phase_timings_ms.diagnostics += overlay.phase_timings_ms.diagnostics;
    base.phase_timings_ms.symbol_scan += overlay.phase_timings_ms.symbol_scan;
}

/// Merge a second semantic identity into `base`, keeping sorted unique
/// capabilities and the more conservative completeness.
pub fn merge_semantic_identity(
    base: &mut Option<SemanticAnalysisIdentity>,
    overlay: Option<SemanticAnalysisIdentity>,
) {
    let Some(overlay) = overlay else {
        return;
    };
    let Some(base) = base.as_mut() else {
        *base = Some(overlay);
        return;
    };
    if base.project_config_hash == DEFERRED_PROJECT_CONFIG_HASH
        && overlay.project_config_hash != DEFERRED_PROJECT_CONFIG_HASH
    {
        base.project_config_hash
            .clone_from(&overlay.project_config_hash);
    }
    for capability in overlay.capabilities {
        if !base.capabilities.contains(&capability) {
            base.capabilities.push(capability);
        }
    }
    base.capabilities.sort();
    if semantic_completeness_rank(overlay.completeness)
        > semantic_completeness_rank(base.completeness)
    {
        base.completeness = overlay.completeness;
    }
}

pub(super) const fn semantic_completeness_rank(completeness: SemanticCompleteness) -> u8 {
    match completeness {
        SemanticCompleteness::Complete => 0,
        SemanticCompleteness::Partial => 1,
        SemanticCompleteness::Unavailable => 2,
    }
}
