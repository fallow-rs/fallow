//! The mutation definitions that `fallow-schema-emit` derives.

use fallow_output::{
    MutationClaimsInput, MutationClaimsOutput, MutationInspectOutput, MutationPlanOutput,
    MutationReport, MutationTasksOutput, MutationVerdictInput,
};

/// The mutation definitions owned by the schema emitter.
pub const MUTATION_DEFINITION_NAMES: &[&str] = &[
    "MutationReport",
    "MutationPlanOutput",
    "MutationInspectOutput",
    "MutationTasksOutput",
    "MutationTasksSchemaVersion",
    "MutationTask",
    "MutationTasksSummary",
    "MutationTasksScope",
    "MutationVerdictInput",
    "MutationClaimsInput",
    "MutationClaimsInputSchemaVersion",
    "MutationClaimInput",
    "MutationClaimTest",
    "MutationClaimAuthority",
    "MutationClaimControl",
    "MutationClaimsOutput",
    "MutationClaimsSchemaVersion",
    "MutationClaimResult",
    "MutationClaimVerdict",
    "MutationClaimRunOutcome",
    "MutationClaimSide",
    "MutationClaimControlKind",
    "MutationClaimsSummary",
    "MutationSchemaVersion",
    "MutationPlanSchemaVersion",
    "MutationInspectSchemaVersion",
    "MutationVerdictSchemaVersion",
    "MutantStatus",
    "MutationStatusCounts",
    "MutationCompletion",
    "MutationCompletionStatus",
    "MutationIncompleteReason",
    "MutationScopeKind",
    "MutationScopeOutput",
    "MutationRunnerOutput",
    "MutationRuntimeOutput",
    "MutantResult",
    "MutationFunctionResult",
    "MutationSummary",
    "MutationBaselineFailure",
    "MutationSkippedFile",
    "MutationWorktreeCheck",
    "MutationRunIssue",
    "MutationTimings",
    "MutationPlanFile",
    "MutationVerdictJoin",
    "MutationVerdict",
    "MutationVerdictKind",
    "MutationPlanDisposition",
    "MutationPlanMutant",
    "MutationPlanCountsOutput",
    "MutationInspectStatus",
    "MutationStaleReason",
    "MutationInspectCode",
    "MutationRecheck",
    "MutationRecheckMutant",
    "MutationRecheckOutcome",
    "MutationCompare",
    "MutationCompareMutant",
    "MutationCompareChange",
];

/// Register the independent mutation report, plan, inspect, verdict and claim contracts.
pub fn register_mutation_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<MutationReport>();
    let _ = generator.subschema_for::<MutationPlanOutput>();
    let _ = generator.subschema_for::<MutationInspectOutput>();
    let _ = generator.subschema_for::<MutationTasksOutput>();
    let _ = generator.subschema_for::<MutationVerdictInput>();
    let _ = generator.subschema_for::<MutationClaimsOutput>();
    let _ = generator.subschema_for::<MutationClaimsInput>();
}
