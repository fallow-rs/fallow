//! The text that names the reason for a partial or unavailable result,
//! edit blockers, and candidate explanations.

use fallow_types::semantic::{
    SemanticCandidateDecisionKind, SemanticContractEvidence, SemanticEditBlocker,
    SemanticFrameworkContractEvidence, SemanticFrameworkRelation, SemanticGapReason,
    SemanticReference, SemanticSymbol,
};

use super::contract_decision::contract_relation_phrase;

const fn gap_reason_phrase(reason: Option<SemanticGapReason>) -> &'static str {
    match reason {
        Some(SemanticGapReason::NoProject) => "no owning TypeScript project",
        Some(SemanticGapReason::AmbiguousProject) => "ambiguous owning projects",
        Some(SemanticGapReason::BlockingDiagnostics) => "blocking structural diagnostics",
        Some(SemanticGapReason::SvelteVirtualModuleExports) => {
            "unavailable Svelte virtual-module exports"
        }
        Some(SemanticGapReason::UnknownSymbol) => "an unresolved exact declaration",
        Some(SemanticGapReason::UnknownEntryPoint) => "an unresolved public entry point",
        Some(SemanticGapReason::NoApiEntryPoint) => "no resolved public API entry point",
        Some(SemanticGapReason::EvidenceLimit) => "the configured evidence limit",
        Some(SemanticGapReason::DynamicBehavior) => "dynamic runtime behavior",
        Some(SemanticGapReason::VirtualDispatch) => "interface or virtual dispatch",
        Some(SemanticGapReason::DynamicMemberAccess) => "computed or reflective member access",
        Some(SemanticGapReason::DecoratedDeclaration) => "a decorated declaration",
        Some(SemanticGapReason::OptionalContract) => "an optional inherited contract",
        Some(SemanticGapReason::AccessorPair) => "a paired accessor",
        Some(SemanticGapReason::OverloadSet) => "a method overload set",
        Some(SemanticGapReason::AttachedComment) => "an attached source comment",
        Some(SemanticGapReason::AbstractDeclaration) => "an abstract declaration",
        Some(SemanticGapReason::IncompleteProjectCoverage) => "incomplete owning-project coverage",
        Some(SemanticGapReason::FrameworkContractProvenance) => {
            "unverified framework package provenance"
        }
        Some(SemanticGapReason::UnresolvedTypes) => "an unresolved import that can hide a use",
        Some(SemanticGapReason::Capacity) => "the configured semantic capacity",
        Some(SemanticGapReason::UnsupportedSyntax) => "unsupported declaration syntax",
        None => "incomplete semantic evidence",
    }
}

const fn edit_blocker_phrase(blocker: SemanticEditBlocker) -> &'static str {
    match blocker {
        SemanticEditBlocker::AttachedComment => "the attached source comment",
        SemanticEditBlocker::OutOfScopeDynamicBehavior => {
            "dynamic runtime behavior outside the active scope"
        }
        SemanticEditBlocker::OutOfScopeDynamicMemberAccess => {
            "computed or reflective member access outside the active scope"
        }
        SemanticEditBlocker::OutOfScopeVirtualDispatch => {
            "interface or virtual dispatch outside the active scope"
        }
        SemanticEditBlocker::UnresolvedTypes => "an unresolved import that can hide a use",
        SemanticEditBlocker::BuildOutputTypes => {
            "each project that imports the build output of this package"
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct CandidateExplanationInput<'a> {
    pub(super) subject: &'a SemanticSymbol,
    pub(super) decision: SemanticCandidateDecisionKind,
    pub(super) fix_eligible: bool,
    pub(super) edit_blockers: &'a [SemanticEditBlocker],
    pub(super) owning_projects: &'a [String],
    pub(super) evidence: &'a [SemanticReference],
    pub(super) contract: Option<&'a SemanticContractEvidence>,
    pub(super) framework_contract: Option<&'a SemanticFrameworkContractEvidence>,
    pub(super) reason_code: Option<SemanticGapReason>,
    pub(super) total_evidence_count: usize,
    pub(super) truncated: bool,
}

pub(super) fn candidate_explanation(input: CandidateExplanationInput<'_>) -> String {
    let CandidateExplanationInput {
        subject,
        decision,
        fix_eligible,
        edit_blockers,
        owning_projects,
        evidence,
        contract,
        framework_contract,
        reason_code,
        total_evidence_count,
        truncated,
    } = input;
    let subject_name = symbol_display_name(subject);
    match decision {
        SemanticCandidateDecisionKind::ConfirmedUsed => evidence.first().map_or_else(
            || {
                format!(
                    "{subject_name} is retained because TypeScript resolved {total_evidence_count} exact static reference(s)."
                )
            },
            |reference| {
                let suffix = evidence_count_suffix(total_evidence_count, truncated);
                format!(
                    "{subject_name} is retained because it is used by a {} reference at {}:{}:{}{suffix}.",
                    reference.role,
                    reference.path.display(),
                    reference.line,
                    reference.col
                )
            },
        ),
        SemanticCandidateDecisionKind::ContractPreserved => {
            framework_contract.map_or_else(
                || contract.map_or_else(
                    || {
                        format!(
                            "{subject_name} is retained because validated contract evidence makes deletion unsafe."
                        )
                    },
                    |contract| {
                        let declaration = symbol_display_name(&contract.declaration);
                        let relation = contract_relation_phrase(contract.relation);
                        format!(
                            "{subject_name} is retained because it {relation} {declaration}, declared at {}:{}:{}.",
                            contract.declaration.path.display(),
                            contract.declaration.line,
                            contract.declaration.col
                        )
                    },
                ),
                |contract| {
                    let declaration = symbol_display_name(&contract.declaration);
                    let relation = framework_relation_phrase(contract.relation);
                    format!(
                        "{subject_name} is retained because the {} contract requires it through {relation} {declaration} from {}, declared at {}:{}:{}.",
                        contract.framework,
                        contract.package,
                        contract.declaration.path.display(),
                        contract.declaration.line,
                        contract.declaration.col
                    )
                },
            )
        }
        SemanticCandidateDecisionKind::ConfirmedNoStaticReferences if fix_eligible => {
            format!(
                "{subject_name} has no exact static references or required contracts in {}. A declaration-hash guarded fix is available.",
                project_scope(owning_projects)
            )
        }
        SemanticCandidateDecisionKind::ConfirmedNoStaticReferences if !edit_blockers.is_empty() => {
            format!(
                "{subject_name} has no exact static references in {}. Review {} before editing or removing this declaration.",
                project_scope(owning_projects),
                edit_blocker_phrase(edit_blockers[0]),
            )
        }
        SemanticCandidateDecisionKind::ConfirmedNoStaticReferences => {
            format!(
                "{subject_name} has no exact static references in {}. This declaration kind remains advisory.",
                project_scope(owning_projects)
            )
        }
        SemanticCandidateDecisionKind::RetainedAbstained => {
            format!(
                "{subject_name} is retained because {} makes deletion unsafe in {}.",
                gap_reason_phrase(reason_code),
                project_scope(owning_projects)
            )
        }
        SemanticCandidateDecisionKind::RetainedUnresolved => {
            format!(
                "{subject_name} is retained because {} prevented complete resolution in {}.",
                gap_reason_phrase(reason_code),
                project_scope(owning_projects)
            )
        }
    }
}

fn symbol_display_name(symbol: &SemanticSymbol) -> String {
    symbol.owner.as_ref().map_or_else(
        || symbol.exported_name.clone(),
        |owner| format!("{owner}.{}", symbol.local_name),
    )
}

fn project_scope(projects: &[String]) -> String {
    match projects {
        [] => "the selected TypeScript project scope".to_string(),
        [project] => project.clone(),
        projects => format!("{} owning TypeScript projects", projects.len()),
    }
}

fn evidence_count_suffix(total: usize, truncated: bool) -> String {
    if total <= 1 {
        String::new()
    } else if truncated {
        format!(" (first of {total}, evidence truncated)")
    } else {
        format!(" (first of {total})")
    }
}

const fn framework_relation_phrase(relation: SemanticFrameworkRelation) -> &'static str {
    match relation {
        SemanticFrameworkRelation::Extends => "base class",
        SemanticFrameworkRelation::Implements => "interface",
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::semantic::{
        SemanticCompleteness, SemanticEditBlocker, SemanticNamespace, SemanticSymbol,
    };
    use rustc_hash::FxHashMap;
    use serde_json::json;
    use sha2::Digest;

    use super::*;
    use crate::type_aware::client::response_path::ResponseScope;
    use crate::type_aware::client::{
        SemanticOperation, SemanticQuery, SemanticQueryResponse, decode_candidate_decision,
    };

    fn method_symbol() -> SemanticSymbol {
        SemanticSymbol {
            path: PathBuf::from("src/worker.ts"),
            namespace: SemanticNamespace::Value,
            declaration_kind: "class_method".to_string(),
            exported_name: "execute".to_string(),
            local_name: "execute".to_string(),
            owner: Some("Worker".to_string()),
            line: 3,
            col: 2,
        }
    }

    #[test]
    fn edit_blocker_keeps_complete_decision_and_withholds_guarded_fix() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("create src");
        let source =
            "export class Worker {\n  /** Registered by host. */\n  execute(): void {}\n}\n";
        std::fs::write(root.join("src/worker.ts"), source).expect("write source");
        let start = source.find("execute").expect("method start");
        let end = source[start..].find('}').expect("method end") + start + 1;
        let digest = crate::type_aware::client::digest_hex(sha2::Sha256::digest(
            &source.as_bytes()[start..end],
        ));

        let query = SemanticQuery::SymbolUse {
            id: 1,
            symbol: method_symbol(),
            framework_contracts: Vec::new(),
        };
        let response = SemanticQueryResponse {
            query_id: 1,
            operation: SemanticOperation::SymbolUse,
            assertion: "confirmed-no-static-references".to_string(),
            status: SemanticCompleteness::Complete,
            reason_code: None,
            actions: Vec::new(),
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            input_gaps: Vec::new(),
            omissions: Vec::new(),
            projects: Some(vec!["tsconfig.json".to_string()]),
            failed_projects: Vec::new(),
            data: json!({
                "symbol": method_symbol(),
                "selected_project": "tsconfig.json",
                "owning_projects": ["tsconfig.json"],
                "total_reference_count": 0,
                "contract_relations": [],
                "framework_contract_relations": [],
                "closed_world_eligible": true,
                "edit_guard": {
                    "start": start,
                    "end": end,
                    "declaration_sha256": digest,
                },
                "edit_blockers": ["attached-comment"],
            }),
        };
        let scope = ResponseScope::new(root);
        let decision = decode_candidate_decision(
            root,
            &scope,
            &query,
            &response,
            true,
            &mut FxHashMap::default(),
        )
        .expect("attached-comment blocker decodes cleanly");

        assert_eq!(decision.status, SemanticCompleteness::Complete);
        assert_eq!(
            decision.decision,
            SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
        );
        assert!(!decision.closed_world_eligible);
        assert!(decision.edit_guard.is_none());
        assert_eq!(
            decision.edit_blockers,
            vec![SemanticEditBlocker::AttachedComment]
        );
        assert!(decision.explanation.contains("attached source comment"));
    }

    #[test]
    fn wire_edit_blockers_decode_cleanly_and_withhold_guarded_fix() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("create src");
        let source = "export class Worker {\n  execute(): void {}\n}\n";
        std::fs::write(root.join("src/worker.ts"), source).expect("write source");
        let start = source.find("execute").expect("method start");
        let end = source[start..].find('}').expect("method end") + start + 1;
        let digest = crate::type_aware::client::digest_hex(sha2::Sha256::digest(
            &source.as_bytes()[start..end],
        ));
        let query = SemanticQuery::SymbolUse {
            id: 3,
            symbol: SemanticSymbol {
                line: 2,
                ..method_symbol()
            },
            framework_contracts: Vec::new(),
        };
        let scope = ResponseScope::new(root);

        for (wire, expected, phrase) in [
            (
                "out-of-scope-dynamic-behavior",
                SemanticEditBlocker::OutOfScopeDynamicBehavior,
                "dynamic runtime behavior outside the active scope",
            ),
            (
                "out-of-scope-dynamic-member-access",
                SemanticEditBlocker::OutOfScopeDynamicMemberAccess,
                "computed or reflective member access outside the active scope",
            ),
            (
                "out-of-scope-virtual-dispatch",
                SemanticEditBlocker::OutOfScopeVirtualDispatch,
                "interface or virtual dispatch outside the active scope",
            ),
            (
                "unresolved-types",
                SemanticEditBlocker::UnresolvedTypes,
                "an unresolved import that can hide a use",
            ),
            (
                "build-output-types",
                SemanticEditBlocker::BuildOutputTypes,
                "each project that imports the build output of this package",
            ),
        ] {
            let response = SemanticQueryResponse {
                query_id: 3,
                operation: SemanticOperation::SymbolUse,
                assertion: "confirmed-no-static-references".to_string(),
                status: SemanticCompleteness::Complete,
                reason_code: None,
                actions: Vec::new(),
                evidence: Vec::new(),
                total_evidence_count: 0,
                truncated: false,
                input_gaps: Vec::new(),
                omissions: Vec::new(),
                projects: Some(vec!["tsconfig.json".to_string()]),
                failed_projects: Vec::new(),
                data: json!({
                    "symbol": SemanticSymbol { line: 2, ..method_symbol() },
                    "selected_project": "tsconfig.json",
                    "owning_projects": ["tsconfig.json"],
                    "total_reference_count": 0,
                    "contract_relations": [],
                    "framework_contract_relations": [],
                    "closed_world_eligible": true,
                    "edit_guard": {
                        "start": start,
                        "end": end,
                        "declaration_sha256": digest,
                    },
                    "edit_blockers": [wire],
                }),
            };
            let decision = decode_candidate_decision(
                root,
                &scope,
                &query,
                &response,
                true,
                &mut FxHashMap::default(),
            )
            .expect("out-of-scope blocker decodes cleanly");

            assert_eq!(decision.status, SemanticCompleteness::Complete);
            assert_eq!(
                decision.decision,
                SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
            );
            assert!(!decision.closed_world_eligible);
            assert!(decision.edit_guard.is_none());
            assert_eq!(decision.edit_blockers, vec![expected]);
            assert!(
                decision.explanation.contains(phrase),
                "{}",
                decision.explanation
            );
        }
    }

    #[test]
    fn duplicate_unknown_or_missing_edit_blockers_are_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let query = SemanticQuery::SymbolUse {
            id: 2,
            symbol: method_symbol(),
            framework_contracts: Vec::new(),
        };
        let scope = ResponseScope::new(root);

        for bad_data in [
            json!({
                "symbol": method_symbol(),
                "selected_project": "tsconfig.json",
                "owning_projects": ["tsconfig.json"],
                "total_reference_count": 0,
                "contract_relations": [],
                "framework_contract_relations": [],
                "closed_world_eligible": true,
                "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" },
                "edit_blockers": ["attached-comment", "attached-comment"],
            }),
            json!({
                "symbol": method_symbol(),
                "selected_project": "tsconfig.json",
                "owning_projects": ["tsconfig.json"],
                "total_reference_count": 0,
                "contract_relations": [],
                "framework_contract_relations": [],
                "closed_world_eligible": true,
                "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" },
                "edit_blockers": ["unknown-blocker"],
            }),
            json!({
                "symbol": method_symbol(),
                "selected_project": "tsconfig.json",
                "owning_projects": ["tsconfig.json"],
                "total_reference_count": 0,
                "contract_relations": [],
                "framework_contract_relations": [],
                "closed_world_eligible": true,
                "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" },
            }),
        ] {
            let response = SemanticQueryResponse {
                query_id: 2,
                operation: SemanticOperation::SymbolUse,
                assertion: "confirmed-no-static-references".to_string(),
                status: SemanticCompleteness::Complete,
                reason_code: None,
                actions: Vec::new(),
                evidence: Vec::new(),
                total_evidence_count: 0,
                truncated: false,
                input_gaps: Vec::new(),
                omissions: Vec::new(),
                projects: Some(vec!["tsconfig.json".to_string()]),
                failed_projects: Vec::new(),
                data: bad_data,
            };
            assert!(
                decode_candidate_decision(
                    root,
                    &scope,
                    &query,
                    &response,
                    false,
                    &mut FxHashMap::default(),
                )
                .is_err()
            );
        }
    }
}
