//! The contract relation that decides a class-member result, and its text.

use std::path::Path;

use fallow_types::semantic::{
    SemanticContractEvidence, SemanticContractRelation, SemanticFrameworkContract,
    SemanticFrameworkContractEvidence,
};

/// The first contract that keeps the declaration: a required member, or an
/// optional hook that a dependency declares. An optional member of a project
/// contract does not decide, because its callers are in the program.
pub(super) fn deciding_contract(
    relations: &[SemanticContractEvidence],
) -> Option<&SemanticContractEvidence> {
    relations
        .iter()
        .find(|contract| is_deciding_contract(contract))
}

/// Whether this contract keeps the declaration on its own, as
/// [`deciding_contract`] defines it.
pub(super) fn is_deciding_contract(contract: &SemanticContractEvidence) -> bool {
    !contract.optional || contract.relation == SemanticContractRelation::DependencyHook
}

pub(super) const fn contract_relation_phrase(relation: SemanticContractRelation) -> &'static str {
    match relation {
        SemanticContractRelation::InterfaceImplementation => "implements",
        SemanticContractRelation::AbstractImplementation => "implements the abstract member",
        SemanticContractRelation::Override => "overrides",
        SemanticContractRelation::OptionalContract => "matches the optional contract",
        SemanticContractRelation::DependencyHook => "implements the optional hook",
    }
}

pub(super) fn has_unrequested_evidence(
    relations: &[SemanticFrameworkContractEvidence],
    requested: &[SemanticFrameworkContract],
) -> bool {
    relations.len() > 1
        || relations.iter().any(|evidence| {
            !requested.iter().any(|contract| {
                contract.framework == evidence.framework
                    && contract.package == evidence.package
                    && contract.relation == evidence.relation
                    && contract.heritage_symbol == evidence.declaration.exported_name
                    && declaration_path_matches_package(
                        &evidence.declaration.path,
                        &contract.package,
                    )
            })
        })
}

fn declaration_path_matches_package(path: &Path, package: &str) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let marker = format!("/node_modules/{package}/");
    format!("/{normalized}").contains(&marker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_aware::client::tests::symbol;

    #[test]
    fn dependency_hook_decides_but_project_optional_contract_does_not() {
        let contract = |relation, optional| SemanticContractEvidence {
            relation,
            declaration: symbol(),
            optional,
        };
        let project_optional = contract(SemanticContractRelation::OptionalContract, true);
        let hook = contract(SemanticContractRelation::DependencyHook, true);
        assert_eq!(
            deciding_contract(std::slice::from_ref(&project_optional)),
            None
        );
        assert_eq!(
            deciding_contract(&[project_optional, hook.clone()]),
            Some(&hook)
        );
    }
}
