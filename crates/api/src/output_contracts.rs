//! Concrete output-contract aliases shared by schema and adapter crates.

use crate::dupes_output::EngineCloneMetadata;

pub use fallow_output::output_contracts::{
    BoundariesListLogicalGroup, BoundariesListRule, BoundariesListZone, BoundariesListing,
    ImpactOutput, ListBoundariesOutput, ListEntryPointOutput, ListOutput, ListPluginOutput,
    SecurityGate, SecurityOutput, SecurityOutputConfig, SecuritySummaryOutput,
    SimilarCodeCacheClearOutput, SimilarCodeCandidateSnapshot, SimilarCodeInspectOutput,
    SimilarCodeOutput, SimilarCodeReviewOutput, SimilarCodeStatusOutput, SimilarCodeVerdictInput,
    TraceOutput, WorkspacesOutput,
};

/// The [`AuditOutput`](fallow_output::output_contracts::AuditOutput) contract with engine clone metadata.
pub type AuditOutput = fallow_output::output_contracts::AuditOutput<EngineCloneMetadata>;
/// The [`CombinedOutput`](fallow_output::output_contracts::CombinedOutput) contract with engine clone metadata.
pub type CombinedOutput = fallow_output::output_contracts::CombinedOutput<EngineCloneMetadata>;
/// The [`ReviewBriefWireOutput`](fallow_output::output_contracts::ReviewBriefWireOutput) contract with engine clone metadata.
pub type ReviewBriefWireOutput =
    fallow_output::output_contracts::ReviewBriefWireOutput<EngineCloneMetadata>;
/// The [`FallowOutput`](fallow_output::output_contracts::FallowOutput) contract with engine clone metadata.
pub type FallowOutput = fallow_output::output_contracts::FallowOutput<EngineCloneMetadata>;

// A schema build of the API must cover the concrete root, including the engine clone metadata.
#[cfg(feature = "schema")]
const _: () = {
    const fn require_schema<T: schemars::JsonSchema>() {}
    require_schema::<FallowOutput>();
};
