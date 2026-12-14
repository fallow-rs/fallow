//! Typed programmatic runtime outputs and shared output-contract serializers.

use crate::dupes_output::EngineCloneMetadata;

#[cfg(test)]
pub use fallow_output::runtime_output::HEALTH_SCHEMA_VERSION;
pub use fallow_output::runtime_output::{
    ArchitectureOutput, ArchitectureProgrammaticOutput, AuditProgrammaticKeySnapshot,
    BoundaryViolationsOutput, BoundaryViolationsProgrammaticOutput, CircularDependenciesOutput,
    CircularDependenciesProgrammaticOutput, DeadCodeOutput, DeadCodeProgrammaticOutput,
    DecisionSurfaceProgrammaticOutput, FeatureFlagsOutput, FeatureFlagsProgrammaticOutput,
    HealthJsonReportInput, HealthProgrammaticOutput, TraceClassMemberOutput, TraceCloneOutput,
    TraceCloneProgrammaticOutput, TraceDependencyOutput, TraceDependencyProgrammaticOutput,
    TraceErrorOutput, TraceErrorProgrammaticOutput, TraceExportOutput,
    TraceExportProgrammaticOutput, TraceExportTargetOutput, TraceFileOutput,
    TraceFileProgrammaticOutput, TraceImportPathOutput, TraceImportPathProgrammaticOutput,
    serialize_health_report_json,
};

/// The [`CombinedProgrammaticOutput`](fallow_output::runtime_output::CombinedProgrammaticOutput) contract with engine clone metadata.
pub type CombinedProgrammaticOutput =
    fallow_output::runtime_output::CombinedProgrammaticOutput<EngineCloneMetadata>;
/// The [`DuplicationProgrammaticOutput`](fallow_output::runtime_output::DuplicationProgrammaticOutput) contract with engine clone metadata.
pub type DuplicationProgrammaticOutput =
    fallow_output::runtime_output::DuplicationProgrammaticOutput<EngineCloneMetadata>;
/// The [`AuditProgrammaticOutput`](fallow_output::runtime_output::AuditProgrammaticOutput) contract with engine clone metadata.
pub type AuditProgrammaticOutput =
    fallow_output::runtime_output::AuditProgrammaticOutput<EngineCloneMetadata>;
/// The [`DuplicationOutput`](fallow_output::runtime_output::DuplicationOutput) contract with engine clone metadata.
pub type DuplicationOutput = fallow_output::runtime_output::DuplicationOutput<EngineCloneMetadata>;
