//! The `typeAware.unresolvedTypes` policy: whether an input gap makes a query
//! incomplete.
//!
//! The companion reports each gap as a fact. This module decides the status,
//! so the companion needs no knowledge of the policy.

use fallow_config::TypeAwareUnresolvedTypes;
use fallow_types::semantic::{SemanticCompleteness, SemanticGapReason, SemanticOmission};
use serde_json::Value;

use super::{
    SemanticOperation, SemanticQueryResponse, SemanticRequest, SemanticResponse, TypeAwareError,
    validate_response,
};

const ACTION: &str = "Install the dependencies and build the workspace packages that `_meta.type_aware.projects[].unresolved_requests` names, then retry.";

/// Validate `response` and apply the policy to each query with an input gap.
pub(super) fn accept_response(
    request: &SemanticRequest,
    mut response: SemanticResponse,
    policy: TypeAwareUnresolvedTypes,
) -> Result<SemanticResponse, TypeAwareError> {
    validate_response(request, &response)?;
    if policy == TypeAwareUnresolvedTypes::Incomplete {
        response
            .results
            .iter_mut()
            .filter(|result| !result.input_gaps.is_empty())
            .for_each(mark_incomplete);
    }
    Ok(response)
}

fn mark_incomplete(result: &mut SemanticQueryResponse) {
    if result.status == SemanticCompleteness::Unavailable {
        return;
    }
    if result.status == SemanticCompleteness::Complete {
        result.status = SemanticCompleteness::Partial;
        result.reason_code = Some(SemanticGapReason::UnresolvedTypes);
    }
    let gap_count = result.input_gaps.iter().map(|gap| gap.count).sum();
    if let Some(existing) = result
        .omissions
        .iter_mut()
        .find(|omission| omission.reason_code == SemanticGapReason::UnresolvedTypes)
    {
        existing.count += gap_count;
    } else {
        result.omissions.push(SemanticOmission {
            reason_code: SemanticGapReason::UnresolvedTypes,
            count: gap_count,
        });
    }
    if !result.actions.iter().any(|action| action == ACTION) {
        result.actions.push(ACTION.to_owned());
    }
    match result.operation {
        // The companion gives these gaps only to a declaration without a use.
        SemanticOperation::SymbolUse => {
            "no-confirmed-use".clone_into(&mut result.assertion);
            clear_flag(&mut result.data, "/closed_world_eligible");
        }
        // Without a complete confirmation, each unconfirmed leak candidate
        // stays in the report.
        SemanticOperation::ApiSurface => clear_flag(
            &mut result.data,
            "/private_leak_confirmation/confirmation_complete",
        ),
        SemanticOperation::TypeCoupling
        | SemanticOperation::SymbolTrace
        | SemanticOperation::SymbolImpact => {}
    }
}

fn clear_flag(data: &mut Value, pointer: &str) {
    if let Some(flag) = data.pointer_mut(pointer) {
        *flag = Value::Bool(false);
    }
}

#[cfg(test)]
mod tests {
    use fallow_types::semantic::{SemanticInputGap, SemanticInputGapKind};
    use serde_json::json;

    use super::*;

    fn result(operation: SemanticOperation, assertion: &str, data: Value) -> SemanticQueryResponse {
        SemanticQueryResponse {
            query_id: 0,
            operation,
            assertion: assertion.to_owned(),
            status: SemanticCompleteness::Complete,
            reason_code: None,
            actions: Vec::new(),
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            omissions: Vec::new(),
            input_gaps: [
                SemanticInputGapKind::UnresolvedModuleRequest,
                SemanticInputGapKind::UntypedMemberRead,
            ]
            .map(|kind| SemanticInputGap { kind, count: 2 })
            .to_vec(),
            projects: None,
            failed_projects: Vec::new(),
            data,
        }
    }

    #[test]
    fn a_gap_withdraws_the_claim_that_a_symbol_has_no_use() {
        let mut result = result(
            SemanticOperation::SymbolUse,
            "confirmed-no-static-references",
            json!({ "closed_world_eligible": true }),
        );
        mark_incomplete(&mut result);
        assert_eq!(result.status, SemanticCompleteness::Partial);
        assert_eq!(result.reason_code, Some(SemanticGapReason::UnresolvedTypes));
        assert_eq!(result.assertion, "no-confirmed-use");
        assert_eq!(result.data, json!({ "closed_world_eligible": false }));
        assert_eq!(
            result.omissions,
            [SemanticOmission {
                reason_code: SemanticGapReason::UnresolvedTypes,
                count: 4
            }]
        );
        assert_eq!(result.actions, [ACTION]);
    }

    /// With a complete confirmation, Fallow removes each leak candidate that
    /// the checker did not confirm.
    #[test]
    fn a_gap_keeps_the_unconfirmed_leak_candidates() {
        let mut result = result(
            SemanticOperation::ApiSurface,
            "no-leak-confirmed",
            json!({ "private_leak_confirmation": { "confirmation_complete": true } }),
        );
        mark_incomplete(&mut result);
        assert_eq!(result.status, SemanticCompleteness::Partial);
        assert_eq!(result.assertion, "no-leak-confirmed");
        assert_eq!(
            result.data,
            json!({ "private_leak_confirmation": { "confirmation_complete": false } })
        );
    }

    #[test]
    fn a_partial_query_keeps_its_first_reason() {
        let mut result = result(SemanticOperation::TypeCoupling, "coupling-found", json!({}));
        result.status = SemanticCompleteness::Partial;
        result.reason_code = Some(SemanticGapReason::NoApiEntryPoint);
        mark_incomplete(&mut result);
        assert_eq!(result.reason_code, Some(SemanticGapReason::NoApiEntryPoint));
        assert_eq!(result.omissions.len(), 1);
    }

    #[test]
    fn an_existing_unresolved_types_omission_merges_input_gap_counts() {
        let mut result = result(
            SemanticOperation::SymbolUse,
            "no-confirmed-use",
            json!({ "closed_world_eligible": false }),
        );
        result.status = SemanticCompleteness::Partial;
        result.reason_code = Some(SemanticGapReason::UnresolvedTypes);
        result.omissions = vec![SemanticOmission {
            reason_code: SemanticGapReason::UnresolvedTypes,
            count: 1,
        }];
        mark_incomplete(&mut result);
        assert_eq!(result.reason_code, Some(SemanticGapReason::UnresolvedTypes));
        assert_eq!(
            result.omissions,
            [SemanticOmission {
                reason_code: SemanticGapReason::UnresolvedTypes,
                count: 5
            }]
        );
    }
}
