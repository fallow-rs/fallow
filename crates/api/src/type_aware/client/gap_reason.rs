//! The text that names the reason for a partial or unavailable result.

use fallow_types::semantic::SemanticGapReason;

pub(super) const fn gap_reason_phrase(reason: Option<SemanticGapReason>) -> &'static str {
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
        Some(SemanticGapReason::Capacity) => "the configured semantic capacity",
        Some(SemanticGapReason::UnsupportedSyntax) => "unsupported declaration syntax",
        None => "incomplete semantic evidence",
    }
}
