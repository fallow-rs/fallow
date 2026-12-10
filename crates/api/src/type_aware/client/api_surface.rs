//! Decode and check the data of an API-surface result.

use super::*;

pub(super) fn decode_api_surface(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<ApiSurfaceResult, TypeAwareError> {
    let Some(data) = decode_api_surface_data(query, result)? else {
        return Ok(empty_api_surface_result(result));
    };
    Ok(api_surface_result(result, data))
}

pub(super) fn decode_api_surface_data(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<Option<ApiSurfaceData>, TypeAwareError> {
    if result.status == SemanticCompleteness::Unavailable {
        return Ok(None);
    }
    let data: ApiSurfaceData = serde_json::from_value(result.data.clone()).map_err(|error| {
        TypeAwareError::from(format!("failed to decode type-aware API surface: {error}"))
    })?;
    validate_api_surface_data(query, result, &data)?;
    Ok(Some(data))
}

fn empty_api_surface_result(result: &SemanticQueryResponse) -> ApiSurfaceResult {
    ApiSurfaceResult {
        assertion: result.assertion.clone(),
        status: result.status,
        entries: Vec::new(),
        private_type_leaks: Vec::new(),
        omissions: result.omissions.clone(),
        actions: result.actions.clone(),
    }
}

fn validate_api_surface_data(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
    data: &ApiSurfaceData,
) -> Result<(), TypeAwareError> {
    let SemanticQuery::ApiSurface {
        private_leak_candidates,
        ..
    } = query
    else {
        return Err(TypeAwareError::from(
            "type-aware API surface data was paired with a different query operation".to_string(),
        ));
    };
    let confirmed_ids = &data.private_leak_confirmation.confirmed_candidate_ids;
    let ids_are_sorted_unique = confirmed_ids.windows(2).all(|ids| ids[0] < ids[1]);
    let requested_ids = private_leak_candidates
        .iter()
        .map(|candidate| candidate.id)
        .collect::<BTreeSet<_>>();
    let unsafe_confirmation = data.private_leak_confirmation.confirmation_complete
        && (result.status == SemanticCompleteness::Unavailable
            || result
                .omissions
                .iter()
                .any(|omission| omission.reason_code != SemanticGapReason::EvidenceLimit));
    if data.total_export_count < data.exports.len()
        || data.total_entry_count < data.entries.len()
        || data.total_leak_count < data.leaks.len()
        || data.total_public_signature_edge_count < data.public_signature_edges.len()
        || data.private_leak_confirmation.requested_candidate_count != private_leak_candidates.len()
        || !ids_are_sorted_unique
        || confirmed_ids.iter().any(|id| !requested_ids.contains(id))
        || unsafe_confirmation
        || data
            .entries
            .iter()
            .any(|entry| entry.total_referenced_type_count < entry.referenced_types.len())
    {
        return Err(TypeAwareError::from(
            "type-aware API surface totals are smaller than their returned arrays".to_string(),
        ));
    }
    Ok(())
}

fn api_surface_result(result: &SemanticQueryResponse, data: ApiSurfaceData) -> ApiSurfaceResult {
    let semantic_leaks = data
        .leaks
        .iter()
        .map(|leak| SemanticPrivateTypeLeak {
            exposed: leak.exposed_symbol.clone(),
            private_declaration: leak.private_declaration.clone(),
            relation: leak.relation.clone(),
            diagnostic_code: None,
        })
        .collect::<Vec<_>>();
    let entries = data
        .entries
        .into_iter()
        .map(|entry| ApiSurfaceEntry {
            exposed: entry.exposed,
            origin: entry.origin,
            signature_fingerprint: entry.signature_fingerprint,
            referenced_types: entry
                .referenced_types
                .into_iter()
                .map(|reference| PublicTypeReference {
                    declaration: reference.declaration,
                    relation: reference.relation,
                })
                .collect(),
        })
        .collect();
    ApiSurfaceResult {
        assertion: result.assertion.clone(),
        status: result.status,
        entries,
        private_type_leaks: semantic_leaks,
        omissions: result.omissions.clone(),
        actions: result.actions.clone(),
    }
}

#[cfg(test)]
pub(super) fn apply_api_surface(
    root: &Path,
    results: &mut AnalysisResults,
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<ApiSurfaceResult, TypeAwareError> {
    let (surface, mutation) = plan_api_surface(root, query, result)?;
    apply_api_surface_mutation(results, mutation);
    Ok(surface)
}

pub(super) fn plan_api_surface(
    root: &Path,
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<(ApiSurfaceResult, ApiSurfaceMutation), TypeAwareError> {
    let Some(data) = decode_api_surface_data(query, result)? else {
        return Ok((
            empty_api_surface_result(result),
            ApiSurfaceMutation::default(),
        ));
    };
    let surface = api_surface_result(result, data.clone());
    let retention = data
        .private_leak_confirmation
        .confirmation_complete
        .then(|| PrivateLeakRetention {
            requested_candidate_count: data.private_leak_confirmation.requested_candidate_count,
            confirmed_candidate_ids: data
                .private_leak_confirmation
                .confirmed_candidate_ids
                .iter()
                .copied()
                .collect(),
        });
    let upserts = data
        .leaks
        .iter()
        .zip(&surface.private_type_leaks)
        .map(|(wire, semantic)| PrivateLeakUpsert {
            evidence_path: root.join(&wire.evidence.path),
            export_name: wire.exposed_symbol.exported_name.clone(),
            type_name: wire.private_declaration.local_name.clone(),
            line: wire.evidence.line,
            col: wire.evidence.col,
            semantic: semantic.clone(),
        })
        .collect();
    Ok((surface, ApiSurfaceMutation { retention, upserts }))
}

pub(super) fn apply_api_surface_mutation(
    results: &mut AnalysisResults,
    mutation: ApiSurfaceMutation,
) {
    if let Some(retention) = mutation.retention {
        let mut candidate_id = 0_usize;
        results.private_type_leaks.retain(|_| {
            let keep = candidate_id >= retention.requested_candidate_count
                || retention.confirmed_candidate_ids.contains(&candidate_id);
            candidate_id += 1;
            keep
        });
    }
    for upsert in mutation.upserts {
        attach_or_add_private_type_leak(results, upsert);
    }
}

fn attach_or_add_private_type_leak(results: &mut AnalysisResults, upsert: PrivateLeakUpsert) {
    if let Some(existing) = results.private_type_leaks.iter_mut().find(|finding| {
        finding.leak.path == upsert.evidence_path
            && finding.leak.export_name == upsert.export_name
            && finding.leak.type_name == upsert.type_name
    }) {
        existing.leak.semantic = Some(upsert.semantic);
        return;
    }
    results
        .private_type_leaks
        .push(PrivateTypeLeakFinding::with_actions(PrivateTypeLeak {
            path: upsert.evidence_path,
            export_name: upsert.export_name,
            type_name: upsert.type_name,
            line: upsert.line,
            col: upsert.col,
            span_start: 0,
            semantic: Some(upsert.semantic),
        }));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::complete_result;
    use super::*;

    #[test]
    fn rejects_invalid_private_leak_confirmation_ids_and_counts() {
        let query = SemanticQuery::ApiSurface {
            id: 0,
            entry_points: Vec::new(),
            include_cycles: false,
            private_leak_candidates: vec![
                PrivateLeakCandidate {
                    id: 2,
                    path: "src/api.ts".to_string(),
                    export_name: "first".to_string(),
                    type_name: "First".to_string(),
                },
                PrivateLeakCandidate {
                    id: 7,
                    path: "src/api.ts".to_string(),
                    export_name: "second".to_string(),
                    type_name: "Second".to_string(),
                },
            ],
            evidence_limit: None,
        };
        let decode = |confirmation| {
            serde_json::from_value::<ApiSurfaceData>(json!({
                "exports": [],
                "total_export_count": 0,
                "entries": [],
                "total_entry_count": 0,
                "leaks": [],
                "private_leak_confirmation": confirmation,
                "total_leak_count": 0,
                "public_signature_edges": [],
                "total_public_signature_edge_count": 0
            }))
            .expect("API surface data")
        };
        let result = complete_result(0, SemanticOperation::ApiSurface);

        assert!(
            validate_api_surface_data(
                &query,
                &result,
                &decode(json!({
                    "requested_candidate_count": 2,
                    "confirmation_complete": true,
                    "confirmed_candidate_ids": [2, 7]
                })),
            )
            .is_ok()
        );
        for confirmation in [
            json!({
                "requested_candidate_count": 1,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [7, 2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [2, 2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [99]
            }),
        ] {
            assert!(validate_api_surface_data(&query, &result, &decode(confirmation)).is_err());
        }
    }
}
