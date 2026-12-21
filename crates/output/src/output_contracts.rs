//! Concrete output-contract aliases shared by schema and adapter crates.

/// Concrete `fallow audit` envelope with this crate's verdict, summary, and
/// attribution payloads filled into the generic output shell.
pub type AuditOutput<M> = crate::AuditOutput<
    crate::AuditVerdict,
    crate::AuditSummary,
    crate::AuditAttribution,
    crate::CheckOutput,
    crate::CombinedDuplicationSection<M>,
    crate::HealthReportSection,
>;

/// Concrete combined check + duplication + health envelope for full analyses.
pub type CombinedOutput<M> = crate::CombinedOutput<
    crate::CheckOutput,
    crate::CombinedDuplicationSection<M>,
    crate::HealthReportSection,
>;

/// Concrete `fallow project boundaries` envelope with config-crate group and
/// rule payloads.
pub type ListBoundariesOutput =
    crate::ListBoundariesOutput<fallow_config::LogicalGroupStatus, fallow_config::AuthoredRule>;

/// Concrete `fallow project workspaces` envelope with config-crate diagnostics.
pub type WorkspacesOutput = crate::WorkspacesOutput<fallow_config::WorkspaceDiagnostic>;

/// Concrete boundaries listing body used inside list envelopes.
pub type BoundariesListing =
    crate::BoundariesListing<fallow_config::LogicalGroupStatus, fallow_config::AuthoredRule>;

/// Re-export of the boundaries zone row so adapters need only this crate.
pub type BoundariesListZone = crate::BoundariesListZone;

/// Re-export of the boundaries rule row so adapters need only this crate.
pub type BoundariesListRule = crate::BoundariesListRule;

/// Concrete logical-group row with config-crate status and rule payloads.
pub type BoundariesListLogicalGroup = crate::BoundariesListLogicalGroup<
    fallow_config::LogicalGroupStatus,
    fallow_config::AuthoredRule,
>;

/// Concrete `fallow project info` body combining plugins, files, entry points,
/// boundaries, and workspaces sections.
pub type ListOutput = crate::ListOutput<BoundariesListing, fallow_config::WorkspaceDiagnostic>;

/// Re-export of the entry-point row so adapters need only this crate.
pub type ListEntryPointOutput = crate::ListEntryPointOutput;

/// Re-export of the plugin row so adapters need only this crate.
pub type ListPluginOutput = crate::ListPluginOutput;

/// Concrete security gate with this crate's gate-mode payload.
pub type SecurityGate = crate::SecurityGate<crate::SecurityGateMode>;

/// Concrete security output configuration with config-crate severities.
pub type SecurityOutputConfig = crate::SecurityOutputConfig<fallow_config::Severity>;

/// Concrete `fallow security` summary envelope.
pub type SecuritySummaryOutput = crate::SecuritySummaryOutput<SecurityOutputConfig, SecurityGate>;

/// Concrete full `fallow security` envelope.
pub type SecurityOutput = crate::SecurityOutput<SecurityOutputConfig, SecurityGate>;

/// Union of every `fallow trace` payload shape.
///
/// Serialized untagged: the JSON body is exactly one of the trace shapes with
/// no discriminant field, so consumers dispatch on structure.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum TraceOutput {
    /// Trace of a single export's usage.
    Export(Box<fallow_types::trace::ExportTrace>),
    /// Trace of a single class member's usage.
    ClassMember(Box<fallow_types::trace::ClassMemberTrace>),
    /// Trace of a file's reachability.
    File(Box<fallow_types::trace::FileTrace>),
    /// Trace of a dependency's usage.
    Dependency(Box<fallow_types::trace::DependencyTrace>),
    /// Trace of a clone group's instances.
    Clone(Box<fallow_types::trace::CloneTrace>),
    /// Transitive impact closure for a changed file set.
    ImpactClosure(Box<fallow_types::trace::ImpactClosureTrace>),
    /// Shortest import path between two modules.
    ImportPath(Box<fallow_types::trace::ImportPathTrace>),
    /// Symbol-level call chain trace.
    SymbolChain(Box<fallow_types::trace_chain::SymbolChainTrace>),
    /// Type-aware semantic symbol trace.
    SemanticSymbol(Box<fallow_types::semantic::SemanticSymbolTrace>),
}

/// Union of `fallow project impact` payload shapes, serialized untagged like
/// [`TraceOutput`].
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ImpactOutput {
    /// Project-level impact report for a changed file set.
    Project(Box<crate::ImpactReport>),
    /// Type-aware impact for a single semantic symbol.
    SemanticSymbol(Box<fallow_types::semantic::SemanticSymbolImpact>),
    /// Result of `fallow project impact enable|disable|default|reset --format json`.
    Mutation(crate::ImpactMutationOutput),
}

/// Concrete review-brief wire envelope with every typed section filled in.
pub type ReviewBriefWireOutput<M> = crate::ReviewBriefWireOutput<
    crate::FocusMap,
    crate::WeakeningSignal,
    crate::RoutingFacts,
    crate::DecisionSurface,
    crate::AuditVerdict,
    crate::AuditSummary,
    crate::AuditAttribution,
    crate::CheckOutput,
    crate::DuplicationReportPayload<M>,
    crate::HealthReport,
>;

/// Raw opt-in semantic similar-code candidate envelope.
pub type SimilarCodeOutput = crate::SimilarCodeOutput;

/// Bounded exact-candidate handoff for source-grounded inspection.
pub type SimilarCodeCandidateSnapshot = crate::SimilarCodeCandidateSnapshot;

/// Bounded source-grounded packet for one semantic candidate.
pub type SimilarCodeInspectOutput = crate::SimilarCodeInspectOutput;

/// Semantic candidates joined with a separate verdict document.
pub type SimilarCodeReviewOutput = crate::SimilarCodeReviewOutput;

/// Local-provider and pinned-model readiness envelope.
pub type SimilarCodeStatusOutput = crate::SimilarCodeStatusOutput;

/// Project-local vector-cache clear result.
pub type SimilarCodeCacheClearOutput = crate::SimilarCodeCacheClearOutput;

/// Versioned verdict document accepted by similar-code review.
pub type SimilarCodeVerdictInput = crate::SimilarCodeVerdictInput;

/// Concrete root output union covering every fallow command payload; this is
/// the top-level shape the published JSON schema is generated from.
pub type FallowOutput<'a, M> = crate::FallowOutput<
    crate::FixJsonOutput<'a>,
    AuditOutput<M>,
    crate::ExplainOutput,
    crate::InspectOutput,
    TraceOutput,
    fallow_types::trace_error::ErrorTrace,
    crate::ReviewEnvelopeOutput,
    crate::ReviewReconcileOutput,
    crate::CoverageSetupOutput,
    crate::CoverageAnalyzeOutput,
    ListOutput,
    ListBoundariesOutput,
    WorkspacesOutput,
    crate::HealthOutput<crate::HealthReport, crate::HealthGroup>,
    crate::DuplicationOutput<crate::DuplicationReportPayload<M>, crate::DuplicationGroup<M>>,
    crate::CheckGroupedOutput,
    crate::CheckGroupedOutput,
    ImpactOutput,
    crate::CrossRepoImpactReport,
    SecuritySummaryOutput,
    SecurityOutput,
    crate::SecuritySurvivorsOutput,
    crate::SecurityBlindSpotsOutput,
    crate::CheckOutput,
    crate::CheckOutput,
    CombinedOutput<M>,
    crate::FeatureFlagsOutput,
    ReviewBriefWireOutput<M>,
    crate::DecisionSurfaceOutput,
    crate::StandardWalkthroughGuide,
    crate::WalkthroughValidation,
    crate::SuppressionInventoryOutput,
    crate::DoctorOutput,
    crate::TypeAwareStatusOutput,
    SimilarCodeOutput,
    SimilarCodeInspectOutput,
    SimilarCodeReviewOutput,
    SimilarCodeStatusOutput,
    SimilarCodeCacheClearOutput,
    crate::MutationReport,
    crate::MutationPlanOutput,
    crate::MutationInspectOutput,
    crate::MutationTasksOutput,
    crate::MutationClaimsOutput,
    crate::MutationLawsOutput,
    crate::MutationVerifyTestsOutput,
>;
