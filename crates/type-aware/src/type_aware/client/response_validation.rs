//! Check that a companion response answers each query of its request.

use super::*;

pub(super) fn validate_response(
    request: &SemanticRequest,
    response: &SemanticResponse,
) -> Result<(), TypeAwareError> {
    if response.protocol_version != PROTOCOL_VERSION || response.operation != OPERATION {
        return Err(TypeAwareError::from(format!(
            "type-aware protocol mismatch: expected {PROTOCOL_VERSION}/{OPERATION}, received {}/{}. {}",
            response.protocol_version,
            response.operation,
            super::super::transport::protocol_mismatch_hint()
        )));
    }
    selected_backend()
        .and_then(|backend| backend.check_reported(&response.backend, &response.backend_version))
        .map_err(TypeAwareError::from)?;
    let expected = request
        .queries
        .iter()
        .map(|query| (query.id(), query.operation()))
        .collect::<BTreeMap<_, _>>();
    let known_projects: BTreeSet<&str> = response
        .projects
        .iter()
        .map(|project| project.config.as_str())
        .collect();
    let mut seen = BTreeSet::new();
    for result in &response.results {
        let Some(operation) = expected.get(&result.query_id) else {
            return Err(TypeAwareError::from(format!(
                "type-aware response returned unknown query id {}",
                result.query_id
            )));
        };
        if *operation != result.operation || !seen.insert(result.query_id) {
            return Err(TypeAwareError::from(format!(
                "type-aware response returned a duplicate or mismatched query id {}",
                result.query_id
            )));
        }
        if !QUERY_OPERATIONS.contains(&result.operation.wire_name()) {
            return Err(TypeAwareError::from(format!(
                "type-aware response returned operation {} outside the protocol manifest",
                result.operation.wire_name()
            )));
        }
        project_metadata::validate_result_projects(result, &known_projects)?;
        if result.total_evidence_count < result.evidence.len() {
            return Err(TypeAwareError::from(format!(
                "type-aware query {} reported fewer total evidence items than it returned",
                result.query_id
            )));
        }
        if result.status != SemanticCompleteness::Complete
            && (result.reason_code.is_none()
                || result.actions.is_empty()
                || result.omissions.is_empty())
        {
            return Err(TypeAwareError::from(format!(
                "type-aware query {} omitted the reason, action, or omission required for an incomplete result",
                result.query_id
            )));
        }
    }
    if seen.len() != expected.len() {
        return Err(TypeAwareError::from(
            "type-aware response did not classify every query".to_string(),
        ));
    }
    Ok(())
}
