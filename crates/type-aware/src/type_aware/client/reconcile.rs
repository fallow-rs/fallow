//! Atomic dead-code reconciliation for validated semantic responses.

use super::*;
use crate::type_aware::manifest::supports_guarded_fix;
use fallow_types::results::{StaleSuppression, SuppressedSemanticCandidate};

pub(super) fn apply_dead_code_response(
    root: &Path,
    results: &mut AnalysisResults,
    reconciliation: DeadCodeReconciliation<'_>,
    response: SemanticResponse,
    requested_capabilities: Vec<SemanticCapability>,
) -> Result<SemanticDeadCodeOutcome, TypeAwareError> {
    let plan = build_dead_code_response_plan(
        root,
        results,
        reconciliation,
        response,
        requested_capabilities,
    )?;
    Ok(plan.commit(results))
}

struct DeadCodeResponsePlan {
    class_decisions: Vec<(usize, SemanticCandidateDecision)>,
    export_decisions: Vec<(usize, SemanticCandidateDecision)>,
    type_decisions: Vec<(usize, SemanticCandidateDecision)>,
    remove_class: BTreeSet<usize>,
    remove_exports: BTreeSet<usize>,
    remove_types: BTreeSet<usize>,
    remove_test_only: BTreeSet<usize>,
    new_stale_suppressions: Vec<StaleSuppression>,
    keep_unchecked_suppressed_groups: BTreeSet<usize>,
    api_surface: Option<ApiSurfaceMutation>,
    outcome: SemanticDeadCodeOutcome,
}

impl DeadCodeResponsePlan {
    fn commit(self, results: &mut AnalysisResults) -> SemanticDeadCodeOutcome {
        for (index, decision) in self.class_decisions {
            results.unused_class_members[index].set_semantic_decision(decision);
        }
        for (index, decision) in self.export_decisions {
            results.unused_exports[index].set_semantic_decision(decision);
        }
        for (index, decision) in self.type_decisions {
            results.unused_types[index].set_semantic_decision(decision);
        }
        if let Some(mutation) = self.api_surface {
            apply_api_surface_mutation(results, mutation);
        }
        retain_unconfirmed(&mut results.unused_class_members, &self.remove_class);
        retain_unconfirmed(&mut results.unused_exports, &self.remove_exports);
        retain_unconfirmed(&mut results.unused_types, &self.remove_types);
        retain_unconfirmed(&mut results.test_only_exports, &self.remove_test_only);
        let emitted_stale = self.new_stale_suppressions.len();
        if emitted_stale > 0 {
            results
                .stale_suppressions
                .extend(self.new_stale_suppressions);
            results.sort_stale_suppressions();
            results.suppression_count = results.suppression_count.saturating_sub(emitted_stale);
        }
        let mut group_index = 0_usize;
        results.suppressed_semantic_groups.retain(|_| {
            let keep = self.keep_unchecked_suppressed_groups.contains(&group_index);
            group_index += 1;
            keep
        });
        self.outcome
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SuppressedCandidateVerdict {
    Refuted,
    RetainedConfirmedOrAbstained,
    Unresolved,
}

#[derive(Default)]
struct CandidateResponsePlan {
    class_decisions: Vec<(usize, SemanticCandidateDecision)>,
    export_decisions: Vec<(usize, SemanticCandidateDecision)>,
    type_decisions: Vec<(usize, SemanticCandidateDecision)>,
    confirmed_class: BTreeSet<usize>,
    confirmed_exports: BTreeSet<usize>,
    confirmed_types: BTreeSet<usize>,
    confirmed_test_only: BTreeSet<usize>,
    suppressed_verdicts: FxHashMap<usize, Vec<SuppressedCandidateVerdict>>,
    candidate_decisions: Vec<SemanticCandidateDecision>,
    decision_stats: CandidateDecisionStats,
}

impl CandidateResponsePlan {
    fn record_class(
        &mut self,
        results: &AnalysisResults,
        index: usize,
        decision: SemanticCandidateDecision,
    ) -> Result<(), TypeAwareError> {
        let finding = results.unused_class_members.get(index).ok_or_else(|| {
            TypeAwareError::from("type-aware class-member target no longer exists".to_string())
        })?;
        let semantic_only = finding.semantic_only_candidate;
        record_candidate_decision(
            &decision,
            index,
            &mut self.confirmed_class,
            &mut self.decision_stats,
        );
        if semantic_only_candidate_stays_hidden(semantic_only, decision.decision) {
            self.confirmed_class.insert(index);
        }
        self.class_decisions.push((index, decision.clone()));
        self.candidate_decisions.push(decision);
        Ok(())
    }

    fn record_export(
        &mut self,
        results: &AnalysisResults,
        index: usize,
        decision: SemanticCandidateDecision,
    ) -> Result<(), TypeAwareError> {
        results.unused_exports.get(index).ok_or_else(|| {
            TypeAwareError::from("type-aware export target no longer exists".to_string())
        })?;
        record_candidate_decision(
            &decision,
            index,
            &mut self.confirmed_exports,
            &mut self.decision_stats,
        );
        self.export_decisions.push((index, decision.clone()));
        self.candidate_decisions.push(decision);
        Ok(())
    }

    fn record_type(
        &mut self,
        results: &AnalysisResults,
        index: usize,
        decision: SemanticCandidateDecision,
    ) -> Result<(), TypeAwareError> {
        results.unused_types.get(index).ok_or_else(|| {
            TypeAwareError::from("type-aware type target no longer exists".to_string())
        })?;
        record_candidate_decision(
            &decision,
            index,
            &mut self.confirmed_types,
            &mut self.decision_stats,
        );
        self.type_decisions.push((index, decision.clone()));
        self.candidate_decisions.push(decision);
        Ok(())
    }

    /// Records the checker decision of a `test-only-export` finding. The
    /// finding goes away only when the checker found a read in production
    /// code: a use in a test-side file is what the finding reports.
    fn record_test_only(
        &mut self,
        results: &AnalysisResults,
        index: usize,
        decision: SemanticCandidateDecision,
    ) -> Result<(), TypeAwareError> {
        results.test_only_exports.get(index).ok_or_else(|| {
            TypeAwareError::from("type-aware test-only export target no longer exists".to_string())
        })?;
        let removes = decision.decision == SemanticCandidateDecisionKind::ConfirmedUsed;
        let mut removed = BTreeSet::new();
        record_candidate_decision(&decision, index, &mut removed, &mut self.decision_stats);
        if removes {
            self.confirmed_test_only.insert(index);
        }
        self.candidate_decisions.push(decision);
        Ok(())
    }

    fn record_suppressed(&mut self, group_index: usize, verdict: SuppressedCandidateVerdict) {
        self.suppressed_verdicts
            .entry(group_index)
            .or_default()
            .push(verdict);
    }

    fn resolve_suppressed_groups(
        &self,
        results: &AnalysisResults,
    ) -> (Vec<StaleSuppression>, BTreeSet<usize>) {
        let mut new_stale = Vec::new();
        let mut unchecked = BTreeSet::new();
        for (group_index, group) in results.suppressed_semantic_groups.iter().enumerate() {
            let Some(verdicts) = self.suppressed_verdicts.get(&group_index) else {
                unchecked.insert(group_index);
                continue;
            };
            if verdicts.len() != group.candidates.len() {
                unchecked.insert(group_index);
                continue;
            }
            if verdicts
                .iter()
                .all(|&verdict| verdict == SuppressedCandidateVerdict::Refuted)
            {
                let mut entry = group.stale_entry.clone();
                entry.mark_type_aware();
                new_stale.push(entry);
            } else if !verdicts.contains(&SuppressedCandidateVerdict::RetainedConfirmedOrAbstained)
            {
                unchecked.insert(group_index);
            }
        }
        (new_stale, unchecked)
    }

    fn hide_unverified_class_candidates(&mut self, results: &AnalysisResults) {
        let planned_class_decisions = self
            .class_decisions
            .iter()
            .map(|(index, _)| *index)
            .collect::<BTreeSet<_>>();
        for (index, finding) in results.unused_class_members.iter().enumerate() {
            if finding.semantic_only_candidate
                && finding.semantic.is_none()
                && !planned_class_decisions.contains(&index)
            {
                self.confirmed_class.insert(index);
            }
        }
    }
}

struct PlannedResponse {
    candidates: CandidateResponsePlan,
    api_surface: Option<ApiSurfaceResult>,
    api_surface_mutation: Option<ApiSurfaceMutation>,
    type_coupling: Option<TypeCouplingReport>,
    public_signatures:
        Option<Vec<fallow_engine::programmatic::public_signature_coverage::EntryPointSignatures>>,
    query_summaries: Vec<SemanticQuerySummary>,
}

fn build_dead_code_response_plan(
    root: &Path,
    results: &AnalysisResults,
    reconciliation: DeadCodeReconciliation<'_>,
    response: SemanticResponse,
    requested_capabilities: Vec<SemanticCapability>,
) -> Result<DeadCodeResponsePlan, TypeAwareError> {
    let mut planned = plan_response_results(root, results, reconciliation, &response)?;
    apply_symbol_capacity(&mut planned, reconciliation.capacity);
    planned.candidates.hide_unverified_class_candidates(results);
    let completeness = response_completeness(&response, reconciliation);
    let type_aware = build_type_aware_outcome(
        response,
        reconciliation,
        requested_capabilities,
        completeness,
        &mut planned,
    );
    let (new_stale_suppressions, keep_unchecked_suppressed_groups) =
        planned.candidates.resolve_suppressed_groups(results);
    Ok(DeadCodeResponsePlan {
        class_decisions: planned.candidates.class_decisions,
        export_decisions: planned.candidates.export_decisions,
        type_decisions: planned.candidates.type_decisions,
        remove_class: planned.candidates.confirmed_class,
        remove_exports: planned.candidates.confirmed_exports,
        remove_types: planned.candidates.confirmed_types,
        remove_test_only: planned.candidates.confirmed_test_only,
        new_stale_suppressions,
        keep_unchecked_suppressed_groups,
        api_surface: planned.api_surface_mutation,
        outcome: SemanticDeadCodeOutcome {
            type_aware,
            type_coupling: planned.type_coupling,
            public_signatures: planned.public_signatures,
            public_signatures_fell_back: false,
        },
    })
}

fn plan_response_results(
    root: &Path,
    results: &AnalysisResults,
    reconciliation: DeadCodeReconciliation<'_>,
    response: &SemanticResponse,
) -> Result<PlannedResponse, TypeAwareError> {
    let mut planned = PlannedResponse {
        candidates: CandidateResponsePlan::default(),
        api_surface: None,
        api_surface_mutation: None,
        type_coupling: None,
        public_signatures: None,
        query_summaries: Vec::new(),
    };
    let mut ctx = PlanResultContext {
        root,
        results,
        response,
        request: reconciliation.request,
        scope: super::response_path::ResponseScope::new(root),
        scope_files: ScopeFiles::from_results(root, results),
        source_cache: FxHashMap::default(),
    };

    for result in &response.results {
        let Some(target) = reconciliation.targets.get(&result.query_id) else {
            continue;
        };
        plan_single_result(&mut ctx, target, result, &mut planned)?;
    }
    Ok(planned)
}

struct PlanResultContext<'a> {
    root: &'a Path,
    results: &'a AnalysisResults,
    response: &'a SemanticResponse,
    request: &'a SemanticRequest,
    scope: super::response_path::ResponseScope,
    scope_files: ScopeFiles,
    source_cache: FxHashMap<PathBuf, Vec<u8>>,
}

fn plan_single_result(
    ctx: &mut PlanResultContext<'_>,
    target: &QueryTarget,
    result: &SemanticQueryResponse,
    planned: &mut PlannedResponse,
) -> Result<(), TypeAwareError> {
    let query = ctx
        .request
        .queries
        .iter()
        .find(|query| query.id() == result.query_id)
        .ok_or_else(|| {
            TypeAwareError::from(format!(
                "type-aware response query {} had no matching request",
                result.query_id
            ))
        })?;
    let mut summary = query_summary(result);
    let mut decode = |fix_supported: bool| {
        decode_candidate_decision(
            ctx.root,
            &ctx.scope,
            query,
            result,
            fix_supported,
            &mut ctx.source_cache,
        )
    };
    let bounds = EvidenceBounds {
        raw_count: result.evidence.len(),
        limit: ctx.request.evidence_limit,
    };
    let retain = |decision, summary: &mut SemanticQuerySummary| {
        retain_non_crediting_evidence(decision, bounds, &ctx.scope_files.reachable, summary)
    };
    match target {
        QueryTarget::ClassMember(index) => {
            let fix_supported = query_supports_guarded_fix(query)
                && supports_guarded_fix(&ctx.response.backend, &ctx.response.backend_version);
            let decision = retain(decode(fix_supported)?, &mut summary);
            planned
                .candidates
                .record_class(ctx.results, *index, decision)?;
        }
        QueryTarget::UnusedExport(index) => {
            let decision = retain(decode(false)?, &mut summary);
            planned
                .candidates
                .record_export(ctx.results, *index, decision)?;
        }
        QueryTarget::UnusedType(index) => {
            let decision = retain(decode(false)?, &mut summary);
            planned
                .candidates
                .record_type(ctx.results, *index, decision)?;
        }
        QueryTarget::TestOnlyExport(index) => {
            let decision = reconcile_test_only_decision(
                decode(false)?,
                bounds,
                &ctx.scope_files.production,
                &mut summary,
            );
            planned
                .candidates
                .record_test_only(ctx.results, *index, decision)?;
        }
        QueryTarget::SuppressedCandidate {
            group_index,
            candidate_index,
        } => {
            let verdict = classify_suppressed_verdict(
                ctx.results,
                (*group_index, *candidate_index),
                decode(false)?,
                bounds,
                &ctx.scope_files,
                &mut summary,
            )?;
            planned.candidates.record_suppressed(*group_index, verdict);
            return Ok(());
        }
        QueryTarget::ApiSurface {
            unrequested_candidate_count,
        } => {
            let (mut surface, mutation) = plan_api_surface(ctx.root, query, result)?;
            if *unrequested_candidate_count > 0 {
                add_capacity_gap(&mut summary, &mut surface, *unrequested_candidate_count);
            }
            planned.api_surface = Some(surface);
            planned.api_surface_mutation = Some(mutation);
        }
        QueryTarget::TypeCoupling => {
            planned.type_coupling = Some(decode_type_coupling(ctx.response, result)?);
        }
        QueryTarget::PublicSignatures => {
            planned.public_signatures =
                super::public_signatures::decode(query, result, &ctx.response.projects);
            return Ok(());
        }
    }
    planned.query_summaries.push(summary);
    Ok(())
}

struct ScopeFiles {
    reachable: BTreeSet<PathBuf>,
    production: BTreeSet<PathBuf>,
}

impl ScopeFiles {
    fn from_results(root: &Path, results: &AnalysisResults) -> Self {
        let reachable = results
            .semantic_reachable_files
            .iter()
            .filter_map(|path| protocol_path(root, path).ok())
            .collect::<BTreeSet<_>>();
        let production = production_files(root, results, &reachable);
        Self {
            reachable,
            production,
        }
    }
}

fn classify_suppressed_verdict(
    results: &AnalysisResults,
    (group_index, candidate_index): (usize, usize),
    decision: SemanticCandidateDecision,
    bounds: EvidenceBounds,
    scope_files: &ScopeFiles,
    summary: &mut SemanticQuerySummary,
) -> Result<SuppressedCandidateVerdict, TypeAwareError> {
    let candidate = results
        .suppressed_semantic_groups
        .get(group_index)
        .and_then(|group| group.candidates.get(candidate_index))
        .ok_or_else(|| {
            TypeAwareError::from("type-aware suppressed target no longer exists".to_string())
        })?;
    let verdict = match candidate {
        SuppressedSemanticCandidate::TestOnlyExport { .. } => {
            if production_use_found(&decision, &scope_files.production) {
                SuppressedCandidateVerdict::Refuted
            } else if decision.decision == SemanticCandidateDecisionKind::RetainedUnresolved {
                SuppressedCandidateVerdict::Unresolved
            } else {
                SuppressedCandidateVerdict::RetainedConfirmedOrAbstained
            }
        }
        SuppressedSemanticCandidate::ClassMember(_)
        | SuppressedSemanticCandidate::UnusedExport(_)
        | SuppressedSemanticCandidate::UnusedType(_) => {
            let decision =
                retain_non_crediting_evidence(decision, bounds, &scope_files.reachable, summary);
            match decision.decision {
                SemanticCandidateDecisionKind::ConfirmedUsed
                | SemanticCandidateDecisionKind::ContractPreserved => {
                    SuppressedCandidateVerdict::Refuted
                }
                SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
                | SemanticCandidateDecisionKind::RetainedAbstained => {
                    SuppressedCandidateVerdict::RetainedConfirmedOrAbstained
                }
                SemanticCandidateDecisionKind::RetainedUnresolved => {
                    SuppressedCandidateVerdict::Unresolved
                }
            }
        }
    };
    Ok(verdict)
}

/// The reachable files that are not test-side. Only a use in one of these
/// files refutes a `test-only-export` finding.
fn production_files(
    root: &Path,
    results: &AnalysisResults,
    reachable_files: &BTreeSet<PathBuf>,
) -> BTreeSet<PathBuf> {
    // Without the test-side files, a read in a test would count as a
    // production read, so nothing may refute a finding.
    let has_test_only = !results.test_only_exports.is_empty()
        || results.suppressed_semantic_groups.iter().any(|group| {
            group
                .candidates
                .iter()
                .any(|c| matches!(c, SuppressedSemanticCandidate::TestOnlyExport { .. }))
        });
    if !has_test_only || results.semantic_test_side_files.is_empty() {
        return BTreeSet::new();
    }
    let test_side = results
        .semantic_test_side_files
        .iter()
        .filter_map(|path| protocol_path(root, path).ok())
        .collect::<BTreeSet<_>>();
    reachable_files.difference(&test_side).cloned().collect()
}

/// Whether the checker found a read of a test-only export in production
/// code. A re-export declaration is not a read.
fn production_use_found(
    decision: &SemanticCandidateDecision,
    production_files: &BTreeSet<PathBuf>,
) -> bool {
    decision.decision == SemanticCandidateDecisionKind::ConfirmedUsed
        && decision.evidence.iter().any(|evidence| {
            production_files.contains(&evidence.path) && !evidence.role.contains("re-export")
        })
}

fn apply_symbol_capacity(planned: &mut PlannedResponse, local_capacity: LocalCapacity) {
    if local_capacity.unrequested_symbol_count > 0
        && let Some(summary) = planned
            .query_summaries
            .iter_mut()
            .rev()
            .find(|summary| summary.capability == SemanticCapability::SymbolUse)
    {
        add_summary_capacity_gap(summary, local_capacity.unrequested_symbol_count);
    }
}

fn response_completeness(
    response: &SemanticResponse,
    reconciliation: DeadCodeReconciliation<'_>,
) -> SemanticCompleteness {
    let mut completeness = aggregate_completeness(response.results.iter().filter(|result| {
        !matches!(
            reconciliation.targets.get(&result.query_id),
            Some(
                QueryTarget::PublicSignatures
                    | QueryTarget::TypeCoupling
                    | QueryTarget::SuppressedCandidate { .. },
            )
        )
    }));
    if completeness == SemanticCompleteness::Complete
        && (reconciliation.capacity.unrequested_symbol_count > 0
            || reconciliation.targets.values().any(|target| {
                matches!(
                    target,
                    QueryTarget::ApiSurface {
                        unrequested_candidate_count: 1..
                    }
                )
            }))
    {
        completeness = SemanticCompleteness::Partial;
    }
    completeness
}

/// Semantic identity of a health `TypeCoupling` report, independent of any
/// dead-code queries that shared the same sidecar batch.
pub(super) fn type_coupling_identity(
    response: &SemanticResponse,
    completeness: SemanticCompleteness,
) -> SemanticAnalysisIdentity {
    SemanticAnalysisIdentity {
        mode: SemanticAnalysisMode::TypeAware,
        semantic_schema_version: SEMANTIC_SCHEMA_VERSION,
        capabilities: vec![SemanticCapability::TypeCoupling],
        project_config_hash: response_project_config_hash(&response.projects),
        backend_family: response.backend.clone(),
        completeness,
    }
}

/// Capabilities that belong to dead-code semantic identity.
///
/// Health `TypeCoupling` queries can piggyback on the same sidecar batch, so
/// excluding them here keeps dead-code baselines independent of whether health
/// runs alongside dead code.
pub(super) fn dead_code_identity_capabilities(
    requested_capabilities: Vec<SemanticCapability>,
) -> Vec<SemanticCapability> {
    requested_capabilities
        .into_iter()
        .filter(|capability| *capability != SemanticCapability::TypeCoupling)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn build_type_aware_outcome(
    response: SemanticResponse,
    reconciliation: DeadCodeReconciliation<'_>,
    requested_capabilities: Vec<SemanticCapability>,
    completeness: SemanticCompleteness,
    planned: &mut PlannedResponse,
) -> TypeAwareOutcome {
    let local_capacity = reconciliation.capacity;
    let query_summaries = std::mem::take(&mut planned.query_summaries);
    let candidate_decisions = std::mem::take(&mut planned.candidates.candidate_decisions);
    let mut decision_stats = std::mem::take(&mut planned.candidates.decision_stats);
    let api_surface = planned.api_surface.take();
    let capabilities = dead_code_identity_capabilities(requested_capabilities);
    let candidate_count = candidate_decisions.len() + local_capacity.unrequested_symbol_count;
    decision_stats.unresolved += local_capacity.unrequested_symbol_count;
    decision_stats.abstention_reasons.capacity += local_capacity.unrequested_symbol_count;
    let warning_count = response.warnings.len();
    let warnings = response.warnings.clone();
    let identity = (!capabilities.is_empty()).then(|| SemanticAnalysisIdentity {
        mode: SemanticAnalysisMode::TypeAware,
        semantic_schema_version: SEMANTIC_SCHEMA_VERSION,
        capabilities,
        project_config_hash: response_project_config_hash(&response.projects),
        backend_family: response.backend.clone(),
        completeness,
    });
    let projects = project_metadata::build(
        response.projects,
        &response.results,
        reconciliation.targets,
        &candidate_decisions,
    );
    TypeAwareOutcome {
        meta: TypeAwareMeta {
            call_evidence: None,
            identity,
            required_completeness: None,
            queries: query_summaries,
            candidate_decisions,
            symbol_traces: Vec::new(),
            api_surface,
            symbol_impacts: Vec::new(),
            type_coupling: planned.type_coupling.clone(),
            executed: true,
            protocol_version: response.protocol_version,
            sidecar_version: Some(response.sidecar_version),
            backend: response.backend,
            backend_version: Some(response.backend_version),
            selected_tsconfigs: response.selected_tsconfigs,
            candidate_count,
            confirmed_used_count: decision_stats.confirmed_used,
            contract_preserved_count: decision_stats.contract_preserved,
            no_static_references_count: decision_stats.no_static_references,
            fix_eligible_count: decision_stats.fix_eligible,
            unresolved_count: decision_stats.unresolved,
            abstained_count: decision_stats.abstained,
            abstention_reasons: decision_stats.abstention_reasons,
            projects,
            warning_count,
            warnings: warnings.clone(),
            elapsed_ms: response.elapsed_ms,
            phase_timings_ms: TypeAwarePhaseTimings {
                project_setup: response.phase_timings_ms.project_setup,
                diagnostics: response.phase_timings_ms.diagnostics,
                symbol_scan: response.phase_timings_ms.semantic_queries,
            },
        },
        warnings,
    }
}

fn evidence_is_reachable(
    evidence: &SemanticReference,
    reachable_files: &BTreeSet<PathBuf>,
) -> bool {
    reachable_files.contains(&evidence.path)
        && evidence
            .via
            .iter()
            .filter(|hop| hop.relation == "structural-flow")
            .all(|hop| reachable_files.contains(&hop.path))
}

#[derive(Clone, Copy)]
struct EvidenceBounds {
    raw_count: usize,
    limit: usize,
}
fn retain_non_crediting_evidence(
    mut decision: SemanticCandidateDecision,
    bounds: EvidenceBounds,
    reachable_files: &BTreeSet<PathBuf>,
    summary: &mut SemanticQuerySummary,
) -> SemanticCandidateDecision {
    if decision.decision != SemanticCandidateDecisionKind::ConfirmedUsed {
        return decision;
    }

    let only_unreachable = decision
        .evidence
        .iter()
        .all(|evidence| !evidence_is_reachable(evidence, reachable_files));
    let only_re_exports = decision
        .evidence
        .iter()
        .all(|evidence| evidence.role.contains("re-export"));
    let all_non_crediting = decision.evidence.iter().all(|evidence| {
        !evidence_is_reachable(evidence, reachable_files) || evidence.role.contains("re-export")
    });
    if !all_non_crediting {
        return decision;
    }
    if decision.framework_contract.is_some()
        || decision
            .contract
            .as_ref()
            .is_some_and(contract_decision::is_deciding_contract)
    {
        // Without a crediting reference the contract decides, exactly as for a
        // member with no reference at all. A library that calls the member at
        // runtime (#5567) has no reference in the program, so a test-only
        // reference must not hide the contract.
        return preserve_by_contract(decision, summary);
    }
    let (action, assertion, explanation) = if only_unreachable {
        (
            "Review the consumer evidence against the reachable analysis scope before removing this declaration.",
            "retained-unreachable-evidence",
            "did not include a proven consumer in the reachable analysis scope",
        )
    } else if only_re_exports {
        (
            "Confirm that a reachable consumer reads the re-exported binding before removing it.",
            "retained-non-crediting-evidence",
            "consisted only of re-export declarations with no proven consumer read",
        )
    } else {
        (
            "Confirm that a reachable consumer reads this binding before removing it.",
            "retained-non-crediting-evidence",
            "combined reads outside the reachable analysis scope with re-export declarations that had no proven reachable consumer",
        )
    };
    decision.decision = SemanticCandidateDecisionKind::RetainedAbstained;
    decision.status = SemanticCompleteness::Partial;
    decision.closed_world_eligible = false;
    decision.edit_guard = None;
    decision.reason_code = None;
    decision.explanation = format!(
        "Type-aware evidence for '{}' {explanation}, so it does not refute the dead-code finding.",
        decision.subject.exported_name,
    );
    decision.actions = vec![action.to_string()];
    summary.assertion = assertion.to_string();
    summary.status = SemanticCompleteness::Partial;
    summary.reason_code = None;
    summary.actions = vec![action.to_string()];
    let omitted = decision
        .total_evidence_count
        .saturating_sub(bounds.raw_count);
    if decision.truncated && bounds.raw_count >= bounds.limit && omitted > 0 {
        // The sidecar keeps one item per referencing file up to evidence_limit.
        // An omitted file can exist only when raw wire evidence reaches the
        // limit before scope filtering.
        record_evidence_limit_gap(&mut decision, summary, omitted);
    }
    decision
}

fn reconcile_test_only_decision(
    mut decision: SemanticCandidateDecision,
    bounds: EvidenceBounds,
    production_files: &BTreeSet<PathBuf>,
    summary: &mut SemanticQuerySummary,
) -> SemanticCandidateDecision {
    const ACTION: &str = "Confirm that a reachable production consumer reads this export before removing the test-only finding.";
    let removes = production_use_found(&decision, production_files);
    let retained_kind = matches!(
        decision.decision,
        SemanticCandidateDecisionKind::ConfirmedUsed
            | SemanticCandidateDecisionKind::ContractPreserved
    );
    if !retained_kind || removes {
        return decision;
    }
    decision.decision = SemanticCandidateDecisionKind::RetainedAbstained;
    decision.status = SemanticCompleteness::Partial;
    decision.closed_world_eligible = false;
    decision.edit_guard = None;
    decision.reason_code = None;
    decision.explanation = format!(
        "Type-aware evidence for '{}' did not include a proven consumer read in production files, so the test-only-export finding stays.",
        decision.subject.exported_name,
    );
    decision.actions = vec![ACTION.to_string()];
    summary.assertion = "retained-non-crediting-evidence".to_string();
    summary.status = SemanticCompleteness::Partial;
    summary.reason_code = None;
    summary.actions = vec![ACTION.to_string()];
    let omitted = decision
        .total_evidence_count
        .saturating_sub(bounds.raw_count);
    if decision.truncated && bounds.raw_count >= bounds.limit && omitted > 0 {
        record_evidence_limit_gap(&mut decision, summary, omitted);
    }
    decision
}

/// Turns a `confirmed-used` decision whose evidence credits nothing into the
/// `contract-preserved` decision that the companion returns for a member with
/// no reference. The companion derives the status, reason, actions and
/// omissions from the same declaration gaps for both results, so they stay.
/// The evidence stays too: it shows the references that did not count.
fn preserve_by_contract(
    mut decision: SemanticCandidateDecision,
    summary: &mut SemanticQuerySummary,
) -> SemanticCandidateDecision {
    decision.decision = SemanticCandidateDecisionKind::ContractPreserved;
    decision.closed_world_eligible = false;
    decision.edit_guard = None;
    decision.explanation = candidate_explanation(CandidateExplanationInput {
        subject: &decision.subject,
        decision: decision.decision,
        fix_eligible: false,
        edit_blockers: &decision.edit_blockers,
        owning_projects: &decision.owning_projects,
        evidence: &decision.evidence,
        contract: decision.contract.as_ref(),
        framework_contract: decision.framework_contract.as_ref(),
        reason_code: decision.reason_code,
        total_evidence_count: decision.total_evidence_count,
        truncated: decision.truncated,
    });
    summary.assertion = "contract-preserved".to_string();
    decision
}

fn record_evidence_limit_gap(
    decision: &mut SemanticCandidateDecision,
    summary: &mut SemanticQuerySummary,
    omitted: usize,
) {
    let omission = SemanticOmission {
        reason_code: SemanticGapReason::EvidenceLimit,
        count: omitted,
    };
    decision.reason_code = Some(SemanticGapReason::EvidenceLimit);
    summary.reason_code = Some(SemanticGapReason::EvidenceLimit);
    for omissions in [&mut decision.omissions, &mut summary.omissions] {
        if !omissions
            .iter()
            .any(|existing| existing.reason_code == SemanticGapReason::EvidenceLimit)
        {
            omissions.push(omission.clone());
        }
    }
}

pub(super) const fn semantic_only_candidate_stays_hidden(
    semantic_only: bool,
    decision: SemanticCandidateDecisionKind,
) -> bool {
    semantic_only
        && !matches!(
            decision,
            SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
        )
}

pub(super) fn retain_unconfirmed<T>(items: &mut Vec<T>, confirmed: &BTreeSet<usize>) {
    let mut index = 0_usize;
    items.retain(|_| {
        let keep = !confirmed.contains(&index);
        index += 1;
        keep
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::semantic::SemanticContractRelation;

    fn confirmed_used(path: &str) -> SemanticCandidateDecision {
        SemanticCandidateDecision {
            query_id: 0,
            subject: SemanticSymbol {
                path: PathBuf::from("src/source.ts"),
                namespace: SemanticNamespace::Value,
                declaration_kind: "export".to_string(),
                exported_name: "helper".to_string(),
                local_name: "helper".to_string(),
                owner: None,
                line: 1,
                col: 13,
            },
            decision: SemanticCandidateDecisionKind::ConfirmedUsed,
            status: SemanticCompleteness::Complete,
            owning_projects: vec!["tsconfig.json".to_string()],
            evidence: vec![SemanticReference {
                path: PathBuf::from(path),
                line: 2,
                col: 14,
                role: "read".to_string(),
                namespace: SemanticNamespace::Value,
                via: Vec::new(),
            }],
            contract: None,
            framework_contract: None,
            closed_world_eligible: false,
            edit_guard: None,
            edit_blockers: Vec::new(),
            reason_code: None,
            explanation: "checker found one reference".to_string(),
            actions: Vec::new(),
            total_evidence_count: 1,
            truncated: false,
            omissions: Vec::new(),
        }
    }

    /// Issue #5689: only a read in a reachable file that is not test-side
    /// refutes a `test-only-export` finding.
    #[test]
    fn test_only_export_needs_a_production_read() {
        let production = BTreeSet::from([PathBuf::from("src/main.ts")]);
        assert!(production_use_found(
            &confirmed_used("src/main.ts"),
            &production
        ));
        assert!(
            !production_use_found(&confirmed_used("src/api.test.ts"), &production),
            "a read in a test-side file is the finding itself"
        );
        let mut re_export = confirmed_used("src/main.ts");
        re_export.evidence[0].role = "re-export".to_string();
        assert!(
            !production_use_found(&re_export, &production),
            "a re-export declaration is not a read"
        );
        let mut unresolved = confirmed_used("src/main.ts");
        unresolved.decision = SemanticCandidateDecisionKind::RetainedUnresolved;
        assert!(!production_use_found(&unresolved, &production));
    }

    fn results_with_test_only_export(test_side: &[&str]) -> AnalysisResults {
        let export = fallow_types::results::TestOnlyExport {
            path: PathBuf::from("src/api.ts"),
            is_type_only: false,
            export_name: "helper".to_string(),
            line: 1,
            col: 13,
            test_importers: fallow_types::output_dead_code::TestImporters::from_files(vec![
                PathBuf::from("src/api.test.ts"),
            ])
            .expect("one importer"),
            colocated_only: true,
        };
        AnalysisResults {
            test_only_exports: vec![
                fallow_types::output_dead_code::TestOnlyExportFinding::with_actions(export),
            ],
            semantic_test_side_files: test_side.iter().map(PathBuf::from).collect(),
            ..AnalysisResults::default()
        }
    }

    #[test]
    fn production_files_leave_out_test_side_files_and_fail_closed_without_them() {
        let reachable = BTreeSet::from([
            PathBuf::from("src/main.ts"),
            PathBuf::from("src/api.test.ts"),
        ]);
        let root = Path::new("project");
        assert_eq!(
            production_files(
                root,
                &results_with_test_only_export(&["src/api.test.ts"]),
                &reachable
            ),
            BTreeSet::from([PathBuf::from("src/main.ts")])
        );
        assert!(
            production_files(root, &results_with_test_only_export(&[]), &reachable).is_empty(),
            "without the test-side files, a test read could pass as a production read"
        );
    }

    #[test]
    fn test_only_decision_counts_only_when_it_removes_the_finding() {
        let results = results_with_test_only_export(&["src/api.test.ts"]);
        let production = BTreeSet::from([PathBuf::from("src/main.ts")]);
        let bounds = EvidenceBounds {
            raw_count: 1,
            limit: EVIDENCE_LIMIT,
        };

        let mut kept = CandidateResponsePlan::default();
        let mut kept_summary = summary();
        let kept_decision = reconcile_test_only_decision(
            confirmed_used("src/api.test.ts"),
            bounds,
            &production,
            &mut kept_summary,
        );
        kept.record_test_only(&results, 0, kept_decision)
            .expect("target exists");
        assert!(kept.confirmed_test_only.is_empty());
        assert_eq!(kept.decision_stats.confirmed_used, 0);
        assert_eq!(kept.decision_stats.abstained, 1);
        assert_eq!(
            kept.decision_stats
                .abstention_reasons
                .non_crediting_evidence,
            1
        );
        assert_eq!(kept.candidate_decisions.len(), 1);
        assert_eq!(
            kept.candidate_decisions[0].decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(kept_summary.assertion, "retained-non-crediting-evidence");
        assert_eq!(kept_summary.status, SemanticCompleteness::Partial);

        let mut removed = CandidateResponsePlan::default();
        let mut removed_summary = summary();
        let removed_decision = reconcile_test_only_decision(
            confirmed_used("src/main.ts"),
            bounds,
            &production,
            &mut removed_summary,
        );
        removed
            .record_test_only(&results, 0, removed_decision)
            .expect("target exists");
        assert_eq!(removed.confirmed_test_only, BTreeSet::from([0]));
        assert_eq!(removed.decision_stats.confirmed_used, 1);
        assert_eq!(removed.candidate_decisions.len(), 1);
        assert_eq!(
            removed.candidate_decisions[0].decision,
            SemanticCandidateDecisionKind::ConfirmedUsed
        );
    }

    fn summary() -> SemanticQuerySummary {
        SemanticQuerySummary {
            query_id: 0,
            capability: SemanticCapability::SymbolUse,
            assertion: "confirmed-used".to_string(),
            status: SemanticCompleteness::Complete,
            reason_code: None,
            total_evidence_count: 1,
            truncated: false,
            input_gaps: Vec::new(),
            omissions: Vec::new(),
            actions: Vec::new(),
        }
    }

    fn retain_with_evidence_len(
        decision: SemanticCandidateDecision,
        reachable_files: &BTreeSet<PathBuf>,
        summary: &mut SemanticQuerySummary,
    ) -> SemanticCandidateDecision {
        let bounds = EvidenceBounds {
            raw_count: decision.evidence.len(),
            limit: EVIDENCE_LIMIT,
        };
        retain_non_crediting_evidence(decision, bounds, reachable_files, summary)
    }

    #[test]
    fn checker_evidence_only_from_unreachable_files_cannot_refute_dead_code() {
        let reachable = BTreeSet::from([
            PathBuf::from("src/index.ts"),
            PathBuf::from("src/barrel.ts"),
        ]);
        let mut query_summary = summary();
        let decision = retain_with_evidence_len(
            confirmed_used("src/orphan.ts"),
            &reachable,
            &mut query_summary,
        );

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.reason_code, None);
        assert_eq!(query_summary.status, SemanticCompleteness::Partial);
    }

    #[test]
    fn single_file_multi_reference_unreachable_evidence_does_not_report_evidence_limit() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let mut candidate = confirmed_used("src/lib.test.ts");
        candidate.total_evidence_count = 2;
        candidate.truncated = true;
        let mut query_summary = summary();
        query_summary.total_evidence_count = 2;
        query_summary.truncated = true;

        let decision = retain_non_crediting_evidence(
            candidate,
            EvidenceBounds {
                raw_count: 1,
                limit: EVIDENCE_LIMIT,
            },
            &reachable,
            &mut query_summary,
        );

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.reason_code, None);
        assert!(decision.omissions.is_empty());
        assert!(decision.truncated);
        assert_eq!(query_summary.reason_code, None);
        assert!(query_summary.omissions.is_empty());
        assert!(query_summary.truncated);
        assert_eq!(query_summary.status, SemanticCompleteness::Partial);
    }

    #[test]
    fn capped_unreachable_evidence_reports_the_evidence_limit() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let mut candidate = confirmed_used("src/orphan-0.ts");
        for index in 1..EVIDENCE_LIMIT {
            let mut extra = candidate.evidence[0].clone();
            extra.path = PathBuf::from(format!("src/orphan-{index}.ts"));
            candidate.evidence.push(extra);
        }
        candidate.total_evidence_count = EVIDENCE_LIMIT + 2;
        candidate.truncated = true;
        let mut query_summary = summary();
        query_summary.total_evidence_count = EVIDENCE_LIMIT + 2;
        query_summary.truncated = true;

        let decision = retain_non_crediting_evidence(
            candidate,
            EvidenceBounds {
                raw_count: EVIDENCE_LIMIT,
                limit: EVIDENCE_LIMIT,
            },
            &reachable,
            &mut query_summary,
        );

        let omission = SemanticOmission {
            reason_code: SemanticGapReason::EvidenceLimit,
            count: 2,
        };
        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.reason_code, Some(SemanticGapReason::EvidenceLimit));
        assert_eq!(decision.omissions, vec![omission.clone()]);
        assert_eq!(
            query_summary.reason_code,
            Some(SemanticGapReason::EvidenceLimit)
        );
        assert_eq!(query_summary.omissions, vec![omission]);
        assert_eq!(query_summary.status, SemanticCompleteness::Partial);
    }

    #[test]
    fn evidence_limit_boundary_requires_both_truncation_and_full_limit() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);

        // Below limit with truncated: true (multi-reference per-file deduplication).
        let mut below_limit = confirmed_used("src/orphan.ts");
        below_limit.total_evidence_count = EVIDENCE_LIMIT + 5;
        below_limit.truncated = true;
        let mut below_summary = summary();
        below_summary.total_evidence_count = EVIDENCE_LIMIT + 5;
        below_summary.truncated = true;
        let decision = retain_non_crediting_evidence(
            below_limit,
            EvidenceBounds {
                raw_count: EVIDENCE_LIMIT - 1,
                limit: EVIDENCE_LIMIT,
            },
            &reachable,
            &mut below_summary,
        );
        assert_eq!(decision.reason_code, None);
        assert!(decision.omissions.is_empty());
        assert_eq!(below_summary.reason_code, None);
        assert!(below_summary.omissions.is_empty());

        // Exact limit with truncated: false (40 files, 1 reference each, none omitted).
        let mut exact_untruncated = confirmed_used("src/orphan.ts");
        exact_untruncated.total_evidence_count = EVIDENCE_LIMIT;
        exact_untruncated.truncated = false;
        let mut exact_summary = summary();
        exact_summary.total_evidence_count = EVIDENCE_LIMIT;
        exact_summary.truncated = false;
        let decision = retain_non_crediting_evidence(
            exact_untruncated,
            EvidenceBounds {
                raw_count: EVIDENCE_LIMIT,
                limit: EVIDENCE_LIMIT,
            },
            &reachable,
            &mut exact_summary,
        );
        assert_eq!(decision.reason_code, None);
        assert!(decision.omissions.is_empty());
        assert_eq!(exact_summary.reason_code, None);
        assert!(exact_summary.omissions.is_empty());
    }

    fn symbol_use_wire_response(
        symbol: &SemanticSymbol,
        evidence: Vec<serde_json::Value>,
        total_evidence_count: usize,
        truncated: bool,
    ) -> SemanticResponse {
        SemanticResponse {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION.to_string(),
            sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
            backend: BACKEND_FAMILY.to_string(),
            backend_version: BACKEND_VERSION.to_string(),
            selected_tsconfigs: vec!["tsconfig.json".to_string()],
            projects: Vec::new(),
            results: vec![SemanticQueryResponse {
                query_id: 0,
                operation: SemanticOperation::SymbolUse,
                assertion: "confirmed-used".to_string(),
                status: SemanticCompleteness::Complete,
                reason_code: None,
                actions: Vec::new(),
                evidence,
                total_evidence_count,
                truncated,
                input_gaps: Vec::new(),
                omissions: Vec::new(),
                projects: Some(vec!["tsconfig.json".to_string()]),
                failed_projects: Vec::new(),
                data: serde_json::json!({
                    "symbol": symbol,
                    "selected_project": "tsconfig.json",
                    "owning_projects": ["tsconfig.json"],
                    "total_reference_count": total_evidence_count,
                    "contract_relations": [],
                    "framework_contract_relations": [],
                    "closed_world_eligible": false,
                    "edit_blockers": [],
                    "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" }
                }),
            }],
            phase_timings_ms: SemanticPhaseTimings {
                project_setup: 1,
                diagnostics: 1,
                semantic_queries: 1,
            },
            warnings: Vec::new(),
            elapsed_ms: 3,
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn plan_response_checks_raw_evidence_len_before_scope_filtering() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let symbol = SemanticSymbol {
            path: PathBuf::from("src/lib.ts"),
            namespace: SemanticNamespace::Value,
            declaration_kind: "export".to_string(),
            exported_name: "helper".to_string(),
            local_name: "helper".to_string(),
            owner: None,
            line: 1,
            col: 16,
        };
        let mut results = AnalysisResults {
            unused_exports: vec![
                fallow_types::output_dead_code::UnusedExportFinding::with_actions(
                    fallow_types::results::UnusedExport {
                        path: root.join("src/lib.ts"),
                        export_name: "helper".to_string(),
                        is_type_only: false,
                        line: 1,
                        col: 16,
                        span_start: 0,
                        is_re_export: false,
                        deprecated: false,
                        deprecated_reason: None,
                    },
                ),
            ],
            semantic_reachable_files: std::iter::once(root.join("src/entry.ts")).collect(),
            ..AnalysisResults::default()
        };
        let reference = |path: &str| {
            serde_json::json!({
                "path": path,
                "line": 2,
                "col": 12,
                "role": "call",
                "source": "checker",
                "namespace": "value",
                "via": []
            })
        };
        let mut raw_evidence: Vec<_> = (0..(EVIDENCE_LIMIT - 1))
            .map(|index| reference(&format!("src/orphan-{index}.ts")))
            .collect();
        // Outside ResponseScope so decode_symbol_use_evidence drops it, leaving
        // EVIDENCE_LIMIT - 1 decoded items while raw wire evidence reached the limit.
        raw_evidence.push(reference("../../../outside.ts"));
        let request = SemanticRequest {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION,
            root: root.to_string_lossy().into_owned(),
            projects: vec!["tsconfig.json".to_string()],
            evidence_limit: EVIDENCE_LIMIT,
            scope_files: None,
            queries: vec![SemanticQuery::SymbolUse {
                id: 0,
                symbol: symbol.clone(),
                framework_contracts: Vec::new(),
            }],
        };
        let response = symbol_use_wire_response(&symbol, raw_evidence, EVIDENCE_LIMIT + 3, true);
        let targets = BTreeMap::from([(0, QueryTarget::UnusedExport(0))]);
        let outcome = apply_dead_code_response(
            &root,
            &mut results,
            DeadCodeReconciliation {
                request: &request,
                targets: &targets,
                capacity: LocalCapacity::default(),
            },
            response,
            vec![SemanticCapability::SymbolUse],
        )
        .expect("reconciliation succeeds");

        let decision = &outcome.type_aware.meta.candidate_decisions[0];
        let query_summary = &outcome.type_aware.meta.queries[0];
        let expected_omission = SemanticOmission {
            reason_code: SemanticGapReason::EvidenceLimit,
            count: 3,
        };
        assert_eq!(decision.evidence.len(), EVIDENCE_LIMIT - 1);
        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.reason_code, Some(SemanticGapReason::EvidenceLimit));
        assert_eq!(decision.omissions, vec![expected_omission.clone()]);
        assert_eq!(
            query_summary.reason_code,
            Some(SemanticGapReason::EvidenceLimit)
        );
        assert_eq!(query_summary.omissions, vec![expected_omission]);
    }

    #[test]
    fn reachable_checker_evidence_still_refutes_dead_code() {
        let results = AnalysisResults {
            semantic_reachable_files: [
                PathBuf::from("src/index.ts"),
                PathBuf::from("src/source.ts"),
            ]
            .into_iter()
            .collect(),
            ..AnalysisResults::default()
        };
        let serialized = serde_json::to_value(&results).expect("serialize results");
        assert!(serialized.get("semantic_reachable_files").is_none());
        let restored: AnalysisResults = serde_json::from_value(serialized).expect("read report");
        for path in ["src/index.ts", "src/source.ts"] {
            let mut candidate = confirmed_used("src/excluded.test.ts");
            candidate
                .evidence
                .push(confirmed_used(path).evidence.remove(0));
            for (scope, expected) in [
                (
                    &results.semantic_reachable_files,
                    SemanticCandidateDecisionKind::ConfirmedUsed,
                ),
                (
                    &restored.semantic_reachable_files,
                    SemanticCandidateDecisionKind::RetainedAbstained,
                ),
            ] {
                let mut query_summary = summary();
                let decision = retain_with_evidence_len(
                    candidate.clone(),
                    &scope.iter().cloned().collect(),
                    &mut query_summary,
                );
                assert_eq!(decision.decision, expected);
            }
            candidate.evidence.clear();
            let mut query_summary = summary();
            assert_eq!(
                retain_with_evidence_len(candidate, &BTreeSet::new(), &mut query_summary).decision,
                SemanticCandidateDecisionKind::RetainedAbstained
            );
        }
    }

    #[test]
    fn re_export_declaration_without_consumer_read_cannot_refute_dead_code() {
        let mut candidate = confirmed_used("src/barrel.ts");
        candidate.evidence[0].role = "re-export".to_string();
        let mut query_summary = summary();
        let decision = retain_with_evidence_len(
            candidate,
            &BTreeSet::from([PathBuf::from("src/barrel.ts")]),
            &mut query_summary,
        );

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.reason_code, None);
    }

    #[test]
    fn mixed_unreachable_and_re_export_evidence_cannot_refute_dead_code() {
        let reachable = BTreeSet::from([
            PathBuf::from("src/index.ts"),
            PathBuf::from("src/barrel.ts"),
        ]);
        let mut candidate = confirmed_used("src/orphan.ts");
        let mut re_export = candidate.evidence[0].clone();
        re_export.path = PathBuf::from("src/barrel.ts");
        re_export.role = "re-export".to_string();
        candidate.evidence.push(re_export);
        let mut query_summary = summary();

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(query_summary.status, SemanticCompleteness::Partial);
    }

    fn dependency_contract(
        relation: SemanticContractRelation,
        optional: bool,
    ) -> SemanticContractEvidence {
        let mut declaration = confirmed_used("src/source.ts").subject;
        declaration.path =
            PathBuf::from("node_modules/@nestjs/bullmq/dist/hosts/worker-host.class.d.ts");
        declaration.owner = Some("WorkerHost".to_string());
        declaration.exported_name = "process".to_string();
        SemanticContractEvidence {
            relation,
            declaration,
            optional,
        }
    }

    #[test]
    fn required_contract_preserves_member_with_only_unreachable_evidence() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        for relation in [
            SemanticContractRelation::AbstractImplementation,
            SemanticContractRelation::InterfaceImplementation,
        ] {
            let mut candidate = confirmed_used("test/mail.processor.spec.ts");
            candidate.contract = Some(dependency_contract(relation, false));
            candidate.total_evidence_count = 41;
            candidate.truncated = true;
            let mut query_summary = summary();

            let decision = retain_non_crediting_evidence(
                candidate,
                EvidenceBounds {
                    raw_count: EVIDENCE_LIMIT,
                    limit: EVIDENCE_LIMIT,
                },
                &reachable,
                &mut query_summary,
            );

            assert_eq!(
                decision.decision,
                SemanticCandidateDecisionKind::ContractPreserved
            );
            assert_eq!(decision.reason_code, None);
            assert!(decision.omissions.is_empty());
            assert!(!decision.closed_world_eligible);
            assert!(decision.explanation.contains("WorkerHost"));
            assert_eq!(query_summary.assertion, "contract-preserved");
            assert_eq!(query_summary.status, SemanticCompleteness::Complete);
        }
    }

    #[test]
    fn dependency_hook_and_framework_contract_preserve_member_with_only_unreachable_evidence() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let mut hook = confirmed_used("test/slug.spec.ts");
        hook.contract = Some(dependency_contract(
            SemanticContractRelation::DependencyHook,
            true,
        ));
        let mut framework = confirmed_used("test/app.module.spec.ts");
        framework.framework_contract = Some(SemanticFrameworkContractEvidence {
            framework: "nestjs".to_string(),
            package: "@nestjs/common".to_string(),
            relation: SemanticFrameworkRelation::Implements,
            declaration: dependency_contract(
                SemanticContractRelation::InterfaceImplementation,
                false,
            )
            .declaration,
        });
        for candidate in [hook, framework] {
            let mut query_summary = summary();
            let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);
            assert_eq!(
                decision.decision,
                SemanticCandidateDecisionKind::ContractPreserved
            );
        }
    }

    #[test]
    fn contract_preserved_member_keeps_its_gaps_and_its_evidence() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let gap = SemanticOmission {
            reason_code: SemanticGapReason::DynamicMemberAccess,
            count: 1,
        };
        let mut candidate = confirmed_used("test/mail.processor.spec.ts");
        candidate.contract = Some(dependency_contract(
            SemanticContractRelation::AbstractImplementation,
            false,
        ));
        candidate.status = SemanticCompleteness::Partial;
        candidate.reason_code = Some(SemanticGapReason::DynamicMemberAccess);
        candidate.omissions = vec![gap.clone()];
        candidate.actions = vec!["Review dynamic member access.".to_string()];
        let mut query_summary = summary();
        query_summary.status = SemanticCompleteness::Partial;
        query_summary.reason_code = Some(SemanticGapReason::DynamicMemberAccess);
        query_summary.omissions = vec![gap.clone()];

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::ContractPreserved
        );
        assert_eq!(decision.status, SemanticCompleteness::Partial);
        assert_eq!(
            decision.reason_code,
            Some(SemanticGapReason::DynamicMemberAccess)
        );
        assert_eq!(decision.omissions, vec![gap.clone()]);
        assert_eq!(
            decision.actions,
            vec!["Review dynamic member access.".to_string()]
        );
        assert_eq!(decision.evidence.len(), 1);
        assert_eq!(query_summary.status, SemanticCompleteness::Partial);
        assert_eq!(query_summary.omissions, vec![gap]);
    }

    #[test]
    fn reachable_reference_keeps_contract_member_confirmed_used() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let mut candidate = confirmed_used("test/mail.processor.spec.ts");
        candidate
            .evidence
            .push(confirmed_used("src/index.ts").evidence.remove(0));
        candidate.contract = Some(dependency_contract(
            SemanticContractRelation::AbstractImplementation,
            false,
        ));
        let mut query_summary = summary();

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::ConfirmedUsed
        );
        assert_eq!(query_summary.assertion, "confirmed-used");
    }

    #[test]
    fn project_optional_contract_does_not_preserve_member_with_only_unreachable_evidence() {
        let reachable = BTreeSet::from([PathBuf::from("src/index.ts")]);
        let mut candidate = confirmed_used("test/source.spec.ts");
        candidate.contract = Some(dependency_contract(
            SemanticContractRelation::OptionalContract,
            true,
        ));
        let mut query_summary = summary();

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
    }

    #[test]
    fn structural_call_requires_both_call_site_and_witness_to_be_reachable() {
        let reachable = BTreeSet::from([PathBuf::from("src/consumer.ts")]);
        let mut candidate = confirmed_used("src/consumer.ts");
        candidate.evidence[0].role = "structural-call".to_string();
        candidate.evidence[0].via = vec![fallow_types::semantic::SemanticAliasHop {
            path: PathBuf::from("src/consumer.test.ts"),
            from_name: "Concrete".to_string(),
            to_name: "Pingable".to_string(),
            relation: "structural-flow".to_string(),
        }];
        let mut query_summary = summary();

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::RetainedAbstained
        );
        assert_eq!(decision.status, SemanticCompleteness::Partial);
        assert!(!decision.closed_world_eligible);
    }

    #[test]
    fn structural_call_credits_when_both_call_site_and_witness_are_reachable() {
        let reachable = BTreeSet::from([
            PathBuf::from("src/consumer.ts"),
            PathBuf::from("src/entry.ts"),
        ]);
        let mut candidate = confirmed_used("src/consumer.ts");
        candidate.evidence[0].role = "structural-call".to_string();
        candidate.evidence[0].via = vec![fallow_types::semantic::SemanticAliasHop {
            path: PathBuf::from("src/consumer.test.ts"),
            from_name: "Concrete".to_string(),
            to_name: "Pingable".to_string(),
            relation: "structural-flow".to_string(),
        }];
        candidate.evidence.push(SemanticReference {
            path: PathBuf::from("src/consumer.ts"),
            line: 4,
            col: 2,
            role: "structural-call".to_string(),
            namespace: SemanticNamespace::Value,
            via: vec![fallow_types::semantic::SemanticAliasHop {
                path: PathBuf::from("src/entry.ts"),
                from_name: "Concrete".to_string(),
                to_name: "Pingable".to_string(),
                relation: "structural-flow".to_string(),
            }],
        });
        let mut query_summary = summary();

        let decision = retain_with_evidence_len(candidate, &reachable, &mut query_summary);

        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::ConfirmedUsed
        );
        assert_eq!(decision.status, SemanticCompleteness::Complete);
        assert_eq!(query_summary.assertion, "confirmed-used");
    }

    fn unused_export_finding(
        path: PathBuf,
        name: &str,
    ) -> fallow_types::output_dead_code::UnusedExportFinding {
        fallow_types::output_dead_code::UnusedExportFinding::with_actions(
            fallow_types::results::UnusedExport {
                path,
                export_name: name.to_string(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            },
        )
    }

    #[test]
    fn type_coupling_does_not_affect_dead_code_identity() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(unused_export_finding(root.join("src/exports.ts"), "unused"));
        let batch = build_dead_code_queries(
            root,
            &results,
            &[root.join("src/index.ts")],
            true,
            false,
            Some(&[root.join("src/index.ts")]),
        )
        .expect("mixed semantic query batch");
        let request = SemanticRequest {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION,
            root: root.to_string_lossy().into_owned(),
            projects: vec!["tsconfig.json".to_string()],
            evidence_limit: EVIDENCE_LIMIT,
            scope_files: None,
            queries: batch.queries,
        };
        let mut response = super::super::tests::complete_response(&request);
        let SemanticQuery::SymbolUse {
            symbol: first_symbol,
            ..
        } = &request.queries[0]
        else {
            panic!("expected symbol-use query");
        };
        let first = &mut response.results[0];
        first.assertion = "confirmed-no-static-references".to_string();
        first.evidence.clear();
        first.total_evidence_count = 0;
        first.projects = Some(vec!["tsconfig.json".to_string()]);
        first.data = serde_json::json!({
            "symbol": first_symbol, "selected_project": "tsconfig.json",
            "owning_projects": ["tsconfig.json"], "total_reference_count": 0,
            "contract_relations": [], "framework_contract_relations": [],
            "closed_world_eligible": true, "edit_blockers": [],
            "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" }
        });
        let coupling_result = response
            .results
            .iter_mut()
            .find(|r| {
                matches!(
                    batch.targets.get(&r.query_id),
                    Some(QueryTarget::TypeCoupling)
                )
            })
            .expect("type coupling query response");
        coupling_result.status = SemanticCompleteness::Unavailable;
        coupling_result.assertion = "type-coupling-unavailable".to_string();
        coupling_result.data = serde_json::json!({});

        let outcome = apply_dead_code_response(
            root,
            &mut results,
            DeadCodeReconciliation {
                request: &request,
                targets: &batch.targets,
                capacity: batch.capacity,
            },
            response,
            vec![
                SemanticCapability::SymbolUse,
                SemanticCapability::TypeCoupling,
            ],
        )
        .expect("reconcile mixed batch");

        let identity = outcome
            .type_aware
            .meta
            .identity
            .expect("dead-code semantic identity");
        assert_eq!(identity.capabilities, vec![SemanticCapability::SymbolUse]);
        assert_eq!(identity.completeness, SemanticCompleteness::Complete);
        let coupling = outcome.type_coupling.expect("health type-coupling report");
        assert_eq!(coupling.status, SemanticCompleteness::Unavailable);
        assert_eq!(
            coupling.identity.capabilities,
            vec![SemanticCapability::TypeCoupling]
        );
        assert_eq!(
            coupling.identity.completeness,
            SemanticCompleteness::Unavailable
        );
    }

    #[test]
    fn type_coupling_does_not_displace_dead_code_symbol_queries_at_capacity() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let mut results = AnalysisResults::default();
        for index in 0..MAX_SEMANTIC_QUERIES {
            results.unused_exports.push(
                fallow_types::output_dead_code::UnusedExportFinding::with_actions(
                    fallow_types::results::UnusedExport {
                        path: root.join("src/exports.ts"),
                        export_name: format!("unused_{index}"),
                        is_type_only: false,
                        line: index as u32 + 1,
                        col: 0,
                        span_start: 0,
                        is_re_export: false,
                        deprecated: false,
                        deprecated_reason: None,
                    },
                ),
            );
        }
        let entry = [root.join("src/index.ts")];
        let batch = build_dead_code_queries(root, &results, &entry, true, false, Some(&entry))
            .expect("full dead-code batch");
        assert_eq!(batch.capacity.unrequested_symbol_count, 0);
        assert_eq!(batch.queries.len(), MAX_SEMANTIC_QUERIES);
        assert!(
            !batch
                .targets
                .values()
                .any(|target| matches!(target, QueryTarget::TypeCoupling)),
            "coupling must not displace dead-code queries when the batch is full"
        );
    }
}

#[cfg(test)]
#[path = "reconcile_suppressed_tests.rs"]
mod suppressed_tests;

#[cfg(test)]
#[path = "accounting_tests.rs"]
mod accounting_tests;
