#![expect(
    clippy::print_stderr,
    reason = "schema-emit binary prints errors to stderr"
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "schema drift tests use unwrap and expect to keep invariant checks concise"
    )
)]

//! Regenerate `docs/output-schema.json` from the Rust source of truth.
//!
//! When the `schema-emit` feature is enabled, this binary derives the Rust-owned
//! definitions, merges them with the committed schema, and prints draft-07 JSON
//! Schema to stdout.

use fallow_engine::duplication::EngineCloneMetadata;
#[cfg(not(test))]
use std::path::PathBuf;
use std::process::ExitCode;

use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};

use fallow_config::{AuthoredRule, LogicalGroup, LogicalGroupStatus};
use fallow_output::duplication_output::{
    AttributedCloneGroup, AttributedCloneGroupFinding, AttributedInstance, CloneFamilyFinding,
    CloneGroupFinding, DuplicationGroup, DuplicationReportPayload,
};
use fallow_output::host::sink::{finish_stdout, stdoutln};
use fallow_output::output_contracts::{
    AuditOutput, BoundariesListLogicalGroup, BoundariesListing, CombinedOutput, FallowOutput,
    ImpactOutput, ListBoundariesOutput, ReviewBriefWireOutput, SecurityGate, SecurityOutput,
    SecuritySummaryOutput, TraceOutput, WorkspacesOutput,
};
use fallow_output::security_output::SecurityGateMode;
use fallow_output::{
    AcceptedJudgment, AgentSchema, ArchitectureSchemaVersion, AuditCommand, BoundariesListRule,
    BoundariesListZone, ChangeAnchor, CheckGroupedEntry, CheckGroupedOutput, CheckOutput,
    ComplexityViolation, ConfidenceFlag, ContainmentEvent, ContributorEntry,
    ContributorIdentifierFormat, CoverageAnalyzeOutput, CoverageAnalyzeSchemaVersion,
    CoverageGapSummary, CoverageGaps, CoverageModel, CoverageSetupFileToEdit,
    CoverageSetupFramework, CoverageSetupMember, CoverageSetupOutput, CoverageSetupPackageManager,
    CoverageSetupRuntimeTarget, CoverageSetupSchemaVersion, CoverageSetupSnippet, CoverageTier,
    CrossRepoImpactReport, CrossRepoImpactSchemaVersion, CrossRepoProjectEntry, CrossRepoTotals,
    Decision, DecisionAction, DecisionActionType, DecisionCategory, DecisionSurface,
    DecisionSurfaceOutput, DecisionSurfaceSchemaVersion, DecisionWithActions, DiffTriage,
    DirectionUnit, DoctorCheck, DoctorCheckCategory, DoctorCheckId, DoctorCheckStatus,
    DoctorOutput, DoctorRemediation, DoctorStatus, DoctorSummary, DuplicationOutput, EnabledSource,
    ExceededThreshold, ExplainOutput, FileHealthScore, FindingSeverity, FocusLabel, FocusMap,
    FocusScore, FocusUnit, GateName, GateOutcome, GateStatus, GitHubReviewComment,
    GitHubReviewSide, GitLabReviewComment, GitLabReviewPosition, GitLabReviewPositionType,
    GraphFacts, GroupByMode, HealthActionsMeta, HealthGroup, HealthOutput, HealthReport,
    HealthScore, HealthScorePenalties, HealthSummary, HealthTrend, HotspotEntry, HotspotFinding,
    HotspotSummary, ImpactCounts, ImpactDefaultState, ImpactMutationAction, ImpactMutationOutput,
    ImpactMutationSchemaVersion, ImpactReport, ImpactReportSchemaVersion, ImpactResetScope,
    ImpactTrendDirection, InspectEvidence, InspectEvidenceScope, InspectEvidenceSection,
    InspectFileIdentity, InspectIdentity, InspectOutput, InspectSectionStatus,
    InspectSymbolIdentity, InspectTargetDescriptor, LargeFunctionEntry, MockedSeam,
    MockedSeamFinding, OwnershipMetrics, RecommendationCategory, RefactoringTarget,
    RefactoringTargetFinding, RejectedJudgment, RequestName, ResolutionEvent,
    ReviewBriefSchemaVersion, ReviewCheckConclusion, ReviewComment, ReviewDirection, ReviewEffort,
    ReviewEnvelopeEvent, ReviewEnvelopeSchema, ReviewEnvelopeSummary, ReviewEnvelopeWireOutput,
    ReviewProvider, ReviewReconcileOutput, ReviewReconcileSchema, RiskClass, RiskProfile,
    RuntimeCoverageReport, SecurityBlindSpotFile, SecurityBlindSpotGroup, SecurityBlindSpotsOutput,
    SecurityBlindSpotsSchemaVersion, SecurityBlindSpotsSummary, SecurityGateVerdict,
    SecurityReachabilityCounts, SecurityRuntimeStateCounts, SecuritySchemaVersion,
    SecuritySeverityCounts, SecuritySummary, SecuritySurvivor, SecuritySurvivorsOutput,
    SecuritySurvivorsSchemaVersion, SecuritySurvivorsSummary, SecurityUnresolvedCalleeDiagnostics,
    SecurityUnresolvedCalleeReasonCount, SecurityUnresolvedCalleeSample,
    SecurityUnresolvedCalleeTopFile, SecurityVerifierVerdict, SecurityVerifierVerdictStatus,
    StandardReviewBriefOutput as ReviewBriefOutput, StandardWalkthroughGuide as WalkthroughGuide,
    SuppressionInventoryEntry, SuppressionInventoryFile, SuppressionInventoryLevel,
    SuppressionInventoryOrigin, SuppressionInventoryOutput, SuppressionInventorySchemaVersion,
    SuppressionInventorySummary, SuppressionKindCount, TargetThresholds, TrendCount, TrendSummary,
    TruncationNote, TypeAwareStatusOutput, UntestedExport, UntestedExportFinding, UntestedFile,
    UntestedFileFinding, VitalSigns, VitalSignsCounts, WalkthroughValidation, WorkspaceInfo,
};
use fallow_output::{
    CloneFamilyAction, CloneFamilyActionType, CloneGroupAction, CloneGroupActionType,
    CodeClimateFinding, CodeClimateFindingKind, CodeClimateLines, CodeClimateLocation,
    CodeClimateOutput, CodeClimateSeverity, LeanOutput,
};
use fallow_types::duplication::{
    CloneFamily, CloneGroup, CloneInstance, DuplicationReport, DuplicationStats, MirroredDirectory,
    RefactoringKind, RefactoringSuggestion,
};
use fallow_types::envelope::{
    AuditIntroduced, BaselineCategoryDelta, BaselineDeltas, BaselineMatch, CheckSummary, ElapsedMs,
    EntryPoints, Meta, MetaMetric, MetaRule, RegressionResult, RegressionStatus,
    RegressionToleranceKind, SchemaVersion, TelemetryMeta, ToolVersion,
};
use fallow_types::extract::{
    MemberKind, SecurityControlKind, SkippedSecurityCalleeExpressionKind,
    SkippedSecurityCalleeReason,
};
use fallow_types::output::{
    AddToConfigAction, AddToConfigKind, AddToConfigValue, FindingAction, FixAction, FixActionType,
    IgnoreExportsRule, NextStep, SuppressFileAction, SuppressFileKind, SuppressLineAction,
    SuppressLineKind, SuppressLineScope,
};
use fallow_types::output_dead_code::{
    BoundaryViolationFinding, CircularDependencyFinding, PrivateTypeLeakFinding,
    TestOnlyDependencyFinding, TypeOnlyDependencyFinding, UnlistedDependencyFinding,
    UnresolvedImportFinding, UnusedClassMemberFinding, UnusedDependencyFinding,
    UnusedDevDependencyFinding, UnusedEnumMemberFinding, UnusedExportFinding, UnusedFileFinding,
    UnusedOptionalDependencyFinding, UnusedTypeFinding,
};
use fallow_types::output_health::{
    HealthFindingAction, HealthFindingActionType, HotspotAction, HotspotActionHeuristic,
    HotspotActionType, MockedSeamAction, MockedSeamActionType, RefactoringTargetAction,
    RefactoringTargetActionType, UntestedExportAction, UntestedExportActionType,
    UntestedFileAction, UntestedFileActionType,
};
use fallow_types::results::{
    AnalysisResults, BoundaryViolation, CircularDependency, DependencyLocation,
    DependencyOverrideMisconfigReason, DependencyOverrideSource, DuplicateExport,
    DuplicateLocation, EmptyCatalogGroup, EntryPointSummary, ExportUsage, FeatureFlag,
    FlagConfidence, FlagKind, ImportSite, MisconfiguredDependencyOverride, PrivateTypeLeak,
    ReferenceLocation, SecurityAttackSurfaceEntry, SecurityCandidate, SecurityCandidateBoundary,
    SecurityCandidateSink, SecurityDeadCodeContext, SecurityDeadCodeKind,
    SecurityDefensiveBoundary, SecurityDefensiveControl, SecurityFinding, SecurityFindingKind,
    SecurityNetworkContext, SecurityReachability, SecurityRuntimeContext, SecurityRuntimeState,
    SecuritySeverity, SecurityTaintFlow, SecurityZoneCrossing, StaleSuppression,
    StaleSuppressionEvidence, SuppressionOrigin, TaintEndpoint, TaintPath, TestOnlyDependency,
    TraceHop, TraceHopRole, TypeOnlyDependency, UnlistedDependency, UnresolvedCatalogReference,
    UnresolvedImport, UnusedCatalogEntry, UnusedDependency, UnusedDependencyOverride, UnusedExport,
    UnusedFile, UnusedMember,
};
use fallow_types::semantic::{SemanticSymbolImpact, SemanticSymbolTrace};

/// Workspace-relative path to the committed schema.
#[cfg(not(test))]
const COMMITTED_SCHEMA_REL_PATH: &str = "docs/output-schema.json";

/// Embedded copy used by tests.
#[cfg(test)]
const COMMITTED_SCHEMA: &str = include_str!("../../../../docs/output-schema.json");

/// Locate `docs/output-schema.json` by walking up from `CARGO_MANIFEST_DIR`.
#[cfg(not(test))]
fn read_committed_schema() -> Result<String, String> {
    let start = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| "unable to determine starting directory".to_string())?;
    for dir in start.ancestors() {
        let candidate = dir.join(COMMITTED_SCHEMA_REL_PATH);
        if candidate.is_file() {
            return std::fs::read_to_string(&candidate)
                .map_err(|err| format!("failed to read {}: {err}", candidate.display()));
        }
    }
    Err(format!(
        "could not find {COMMITTED_SCHEMA_REL_PATH} by walking up from {}; run the binary from the workspace root",
        start.display()
    ))
}

/// Test-only helper that uses the embedded schema.
#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "signature must match the non-test variant's `Result<String, String>` return"
)]
fn committed_schema_source() -> Result<String, String> {
    Ok(COMMITTED_SCHEMA.to_string())
}

#[cfg(not(test))]
fn committed_schema_source() -> Result<String, String> {
    read_committed_schema()
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => finish_stdout(ExitCode::SUCCESS),
        Err(err) => {
            eprintln!("fallow-schema-emit: {err}");
            ExitCode::from(fallow_output::exit_code::EXIT_INVALID_INPUT)
        }
    }
}

/// Argument that prints the similar-code snapshot schema instead of the output
/// schema. `scripts/generate-all.mjs` writes the result to
/// `crates/mcp/similar-code-snapshot-schema.json`.
const SIMILAR_CODE_SNAPSHOT_FLAG: &str = "--similar-code-snapshot";

fn run() -> Result<(), String> {
    if std::env::args().nth(1).as_deref() == Some(SIMILAR_CODE_SNAPSHOT_FLAG) {
        let pretty = serde_json::to_string_pretty(
            &fallow_output::SimilarCodeCandidateSnapshot::json_schema(),
        )
        .map_err(|err| format!("failed to serialize snapshot schema: {err}"))?;
        stdoutln!("{pretty}");
        return Ok(());
    }
    let derived = derived_definitions();
    validate_graph_facts_descriptions(&derived)?;
    validate_review_brief_wire_contract(&derived)?;
    let mut merged = merge_with_committed(&committed_schema_source()?, &derived)?;
    normalize_output_punctuation(&mut merged);
    let pretty = serde_json::to_string_pretty(&merged)
        .map_err(|err| format!("failed to serialize merged schema: {err}"))?;
    stdoutln!("{pretty}");
    Ok(())
}

fn validate_review_brief_wire_contract(derived: &Map<String, Value>) -> Result<(), String> {
    let properties = derived
        .get("ReviewBriefWireOutput")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .ok_or_else(|| "derived ReviewBriefWireOutput properties are missing".to_string())?;

    for field in [
        "verdict",
        "changed_files_count",
        "base_ref",
        "summary",
        "attribution",
        "_meta",
        "dead_code",
        "duplication",
        "complexity",
    ] {
        if !properties.contains_key(field) {
            return Err(format!(
                "derived ReviewBriefWireOutput is missing `{field}`"
            ));
        }
    }

    Ok(())
}

fn validate_graph_facts_descriptions(derived: &Map<String, Value>) -> Result<(), String> {
    const RETIRED_PHRASE: &str = "Stubbed to";

    let graph_facts = derived
        .get("GraphFacts")
        .and_then(Value::as_object)
        .ok_or_else(|| "derived GraphFacts schema is missing".to_string())?;
    let properties = graph_facts
        .get("properties")
        .and_then(Value::as_object)
        .ok_or_else(|| "derived GraphFacts properties are missing".to_string())?;

    for field in ["exports_added", "api_width_delta"] {
        let description = properties
            .get(field)
            .and_then(|value| value.get("description"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("derived GraphFacts.{field} description is missing"))?;
        if description.contains(RETIRED_PHRASE) {
            return Err(format!(
                "derived GraphFacts.{field} description still contains retired phrase `{RETIRED_PHRASE}`"
            ));
        }
    }

    Ok(())
}

fn normalize_output_punctuation(value: &mut Value) {
    match value {
        Value::String(text) => {
            *text = text.replace('\u{2014}', ",");
        }
        Value::Array(items) => {
            for item in items {
                normalize_output_punctuation(item);
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                normalize_output_punctuation(child);
            }
        }
        _ => {}
    }
}

/// Definitions owned by this binary; everything else is copied from the committed schema.
const DERIVED_DEFINITION_NAMES: &[&str] = &[
    "BoundaryViolation",
    "CircularDependency",
    "DuplicateExport",
    "DuplicateLocation",
    "EmptyCatalogGroup",
    "ImportSite",
    "MisconfiguredDependencyOverride",
    "PrivateTypeLeak",
    "StaleSuppression",
    "TestOnlyDependency",
    "TypeOnlyDependency",
    "UnlistedDependency",
    "UnresolvedCatalogReference",
    "UnresolvedImport",
    "UnusedCatalogEntry",
    "UnusedDependency",
    "UnusedDependencyOverride",
    "UnusedExport",
    "UnusedFile",
    "UnusedMember",
    "CloneFamily",
    "CloneGroup",
    "CloneInstance",
    "MirroredDirectory",
    "AddToConfigAction",
    "FixAction",
    "FixJsonOutput",
    "FindingAction",
    "NextStep",
    "SuppressFileAction",
    "SuppressLineAction",
    "ComplexityViolation",
    "ContributorEntry",
    "CoverageGapSummary",
    "CoverageGaps",
    "FileHealthScore",
    "HealthActionsMeta",
    "HealthFinding",
    "HealthScore",
    "HealthScorePenalties",
    "HealthSummary",
    "HealthTrend",
    "HotspotEntry",
    "HotspotFinding",
    "HotspotSummary",
    "LargeFunctionEntry",
    "OwnershipMetrics",
    "RefactoringTarget",
    "RefactoringTargetFinding",
    "RiskProfile",
    "RuntimeCoverageReport",
    "TargetThresholds",
    "TrendCount",
    "MockedSeam",
    "MockedSeamFinding",
    "UntestedExport",
    "UntestedExportFinding",
    "UntestedFile",
    "UntestedFileFinding",
    "VitalSigns",
    "VitalSignsCounts",
    "HealthFindingAction",
    "HotspotAction",
    "RefactoringTargetAction",
    "MockedSeamAction",
    "UntestedExportAction",
    "UntestedFileAction",
    "AuditIntroduced",
    "BaselineDeltas",
    "BaselineMatch",
    "CheckSummary",
    "ElapsedMs",
    "EntryPoints",
    "Meta",
    "RegressionResult",
    "SchemaVersion",
    "AuditSchemaVersion",
    "CheckSchemaVersion",
    "ArchitectureSchemaVersion",
    "CombinedSchemaVersion",
    "DuplicationSchemaVersion",
    "FeatureFlagsSchemaVersion",
    "HealthSchemaVersion",
    "DoctorSchemaVersion",
    "TypeAwareStatusSchemaVersion",
    "ToolVersion",
    "RuntimeCoverageAction",
    "RuntimeCoverageBlastRadiusEntry",
    "RuntimeCoverageCaptureQuality",
    "RuntimeCoverageConfidence",
    "RuntimeCoverageCostBasis",
    "RuntimeCoverageEvidence",
    "RuntimeCoverageFinding",
    "RuntimeCoverageHotPath",
    "RuntimeCoverageImportanceEntry",
    "RuntimeCoverageMessage",
    "RuntimeCoverageOptimizationTarget",
    "RuntimeCoverageReportVerdict",
    "RuntimeCoverageRiskBand",
    "RuntimeCoverageSignal",
    "RuntimeCoverageSummary",
    "RuntimeCoverageVerdict",
    "RuntimeCoverageWatermark",
    "DuplicationReport",
    "HealthReport",
    "AuditOutput",
    "CheckGroupedEntry",
    "CheckGroupedOutput",
    "CheckOutput",
    "ArchitectureGroupedOutput",
    "ArchitectureOutput",
    "CodeClimateFinding",
    "CodeClimateOutput",
    "CombinedOutput",
    "LeanOutput",
    "ReviewBriefOutput",
    "ReviewBriefWireOutput",
    "ReviewBriefSchemaVersion",
    "RiskClass",
    "ReviewEffort",
    "DiffTriage",
    "GraphFacts",
    "FocusLabel",
    "ConfidenceFlag",
    "FocusScore",
    "FocusUnit",
    "FocusMap",
    "Decision",
    "DecisionAction",
    "DecisionActionType",
    "DecisionCategory",
    "DecisionSurface",
    "DecisionSurfaceOutput",
    "DecisionSurfaceSchemaVersion",
    "DecisionWithActions",
    "TruncationNote",
    "AcceptedJudgment",
    "AgentSchema",
    "ChangeAnchor",
    "DirectionUnit",
    "RejectedJudgment",
    "ReviewDirection",
    "WalkthroughGuide",
    "WalkthroughValidation",
    "CoverageSetupFileToEdit",
    "CoverageSetupMember",
    "CoverageSetupOutput",
    "CoverageSetupSnippet",
    "DuplicationOutput",
    "ExplainOutput",
    "InspectEvidence",
    "InspectEvidenceSection",
    "InspectFileIdentity",
    "InspectIdentity",
    "InspectOutput",
    "InspectSymbolIdentity",
    "InspectTargetDescriptor",
    "GitHubReviewComment",
    "GitLabReviewComment",
    "GitLabReviewPosition",
    "HealthGroup",
    "HealthOutput",
    "ReviewEnvelopeOutput",
    "ReviewEnvelopeSummary",
    "ReviewReconcileOutput",
    "InspectEvidenceScope",
    "InspectSectionStatus",
    "TraceOutput",
    "ImpactOutput",
    "SemanticSymbolTrace",
    "SemanticSymbolImpact",
    "DoctorOutput",
    "DoctorCheck",
    "DoctorCheckCategory",
    "DoctorCheckId",
    "DoctorCheckStatus",
    "DoctorRemediation",
    "DoctorStatus",
    "DoctorSummary",
    "TypeAwareStatusOutput",
    "FallowOutput",
    "BoundariesListLogicalGroup",
    "BoundariesListRule",
    "BoundariesListZone",
    "BoundariesListing",
    "ProjectInfoOutput",
    "ListBoundariesOutput",
    "WorkspaceInfo",
    "WorkspacesOutput",
    "AuthoredRule",
    "LogicalGroup",
    "LogicalGroupStatus",
    "AttributedCloneGroup",
    "AttributedInstance",
    "DuplicationGroup",
    "AttributedCloneGroupFinding",
    "CloneFamilyAction",
    "CloneFamilyActionType",
    "CloneFamilyFinding",
    "CloneGroupAction",
    "CloneGroupActionType",
    "CloneGroupFinding",
    "DuplicationReportPayload",
    "CoverageAnalyzeOutput",
    "CoverageAnalyzeSchemaVersion",
    "ContainmentEvent",
    "CrossRepoImpactReport",
    "CrossRepoImpactSchemaVersion",
    "CrossRepoProjectEntry",
    "CrossRepoTotals",
    "EnabledSource",
    "ImpactCounts",
    "ImpactDefaultState",
    "ImpactMutationAction",
    "ImpactMutationOutput",
    "ImpactMutationSchemaVersion",
    "ImpactReport",
    "ImpactReportSchemaVersion",
    "ImpactResetScope",
    "ImpactTrendDirection",
    "ResolutionEvent",
    "TrendSummary",
    "SecurityOutput",
    "SecurityUnresolvedCalleeDiagnostics",
    "SecurityUnresolvedCalleeReasonCount",
    "SecurityUnresolvedCalleeSample",
    "SecurityUnresolvedCalleeTopFile",
    "SkippedSecurityCalleeExpressionKind",
    "SkippedSecurityCalleeReason",
    "SecuritySummaryOutput",
    "SecuritySummary",
    "SecuritySeverityCounts",
    "SecurityReachabilityCounts",
    "SecurityRuntimeStateCounts",
    "SecuritySurvivorsOutput",
    "SecuritySurvivorsSchemaVersion",
    "SecuritySurvivorsSummary",
    "SecuritySurvivor",
    "SecurityVerifierVerdict",
    "SecurityVerifierVerdictStatus",
    "SecurityBlindSpotsOutput",
    "SecurityBlindSpotsSchemaVersion",
    "SecurityBlindSpotsSummary",
    "SecurityBlindSpotGroup",
    "SecurityBlindSpotFile",
    "SecuritySchemaVersion",
    "SecurityGate",
    "SecurityGateMode",
    "SecurityGateVerdict",
    "SecurityFinding",
    "SecurityFindingKind",
    "SecuritySeverity",
    "SecurityDeadCodeContext",
    "SecurityDeadCodeKind",
    "SecurityReachability",
    "SecurityCandidate",
    "SecurityCandidateSink",
    "SecurityCandidateBoundary",
    "SecurityZoneCrossing",
    "SecurityNetworkContext",
    "SecurityTaintFlow",
    "SecurityControlKind",
    "SecurityDefensiveControl",
    "SecurityDefensiveBoundary",
    "SecurityAttackSurfaceEntry",
    "TaintEndpoint",
    "TaintPath",
    "TraceHop",
    "TraceHopRole",
    "SuppressionInventoryOutput",
    "SuppressionInventorySchemaVersion",
    "SuppressionInventorySummary",
    "SuppressionKindCount",
    "SuppressionInventoryFile",
    "SuppressionInventoryEntry",
    "SuppressionInventoryLevel",
    "SuppressionInventoryOrigin",
    "SimilarCodeOutput",
    "SimilarCodeInspectOutput",
    "SimilarCodeReviewOutput",
    "SimilarCodeStatusOutput",
    "SimilarCodeCacheClearOutput",
    "SimilarCodeVerdictInput",
    "SimilarCodeSchemaVersion",
    "SimilarCodeInspectSchemaVersion",
    "SimilarCodeReviewSchemaVersion",
    "SimilarCodeVerdictSchemaVersion",
    "SimilarCodeGeneration",
    "SimilarCodeProviderProvenance",
    "SimilarCodeProvider",
    "SimilarCodeModelProvenance",
    "SimilarCodeGenerationParameters",
    "SimilarCodeCandidate",
    "SimilarCodeLocation",
    "SimilarCodeSimilarityBand",
    "SimilarCodeVerificationStatus",
    "SimilarCodeEnrichmentAvailability",
    "SimilarCodeEnrichmentState",
    "SimilarCodeAction",
    "SimilarCodeActionType",
    "SimilarCodeCompletion",
    "SimilarCodeCompletionStatus",
    "SimilarCodePhaseCompletion",
    "SimilarCodePhase",
    "SimilarCodePhaseStatus",
    "SimilarCodeLimits",
    "SimilarCodeSkip",
    "SimilarCodeSkipReason",
    "SimilarCodeCacheSummary",
    "SimilarCodeCacheStatus",
    "SimilarCodeDiagnostic",
    "SimilarCodeDiagnosticDomain",
    "SimilarCodeInspectPacket",
    "SimilarCodeSideEvidence",
    "SimilarCodeSideEffectHint",
    "SimilarCodeNamedReference",
    "SimilarCodeVerdict",
    "SimilarCodeDomainOutcome",
    "SimilarCodeVerdictMatch",
    "SimilarCodeReviewedCandidate",
    "SimilarCodeReviewProvenance",
];

#[cfg(test)]
#[path = "schema_emit_parts/contract_text_tests.rs"]
mod contract_text_tests;
#[path = "schema_emit_parts/mutation.rs"]
mod mutation_names;
#[path = "schema_emit_parts/prune.rs"]
mod prune;
#[path = "schema_emit_parts/root_variants.rs"]
mod root_variants;
#[path = "schema_emit_parts/setup_reports.rs"]
mod setup_reports;
#[path = "schema_emit_parts/wire.rs"]
mod wire;
use root_variants::FALLOW_OUTPUT_VARIANTS;
#[path = "schema_emit_parts/similar_code.rs"]
mod similar_code;
#[cfg(test)]
#[path = "schema_emit_parts/version_refs.rs"]
mod version_refs;

fn derived_definition_names() -> &'static [&'static str] {
    static NAMES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        [
            DERIVED_DEFINITION_NAMES,
            mutation_names::MUTATION_DEFINITION_NAMES,
        ]
        .concat()
    });
    NAMES.as_slice()
}

/// Finding definitions that get `actions` and optional `introduced` grafts.
fn finding_definition_names() -> &'static [&'static str] {
    &[]
}

/// Per-finding override for `augment_finding_definition`.
///
/// Default augmentation for dead-code findings.
#[derive(Debug, Clone, Copy)]
struct FindingAugmentation {
    /// Schema `$ref` for the items in the `actions` array.
    actions_item_ref: &'static str,
    /// Whether to attach the optional `introduced` audit breadcrumb.
    include_introduced: bool,
}

/// Augmentation applied to dead-code findings: actions ref `FindingAction`,
/// `introduced` flag attached.
const DEFAULT_FINDING_AUGMENTATION: FindingAugmentation = FindingAugmentation {
    actions_item_ref: "#/definitions/FindingAction",
    include_introduced: true,
};

/// Pick the augmentation for a specific finding.
fn finding_augmentation(_name: &str) -> FindingAugmentation {
    DEFAULT_FINDING_AUGMENTATION
}

/// Register the types of the analysis envelopes. The setup, config, license,
/// cloud and telemetry reports are in `setup_reports`.
fn register_analysis_envelopes(generator: &mut schemars::SchemaGenerator) {
    register_analysis_definitions(generator);
    register_duplication_definitions(generator);
    register_dead_code_action_definitions(generator);
    register_dead_code_finding_definitions(generator);
    register_health_definitions(generator);
    register_meta_definitions(generator);
    register_per_command_envelope_definitions(generator);
    register_audit_brief_definitions(generator);
    register_walkthrough_definitions(generator);
    register_impact_definitions(generator);
    register_security_definitions(generator);
    register_suppression_inventory_definitions(generator);
    similar_code::register_similar_code_definitions(generator);
    mutation_names::register_mutation_definitions(generator);
    register_list_boundaries_definitions(generator);
    register_health_action_definitions(generator);
}

/// Build derived schemas for every in-scope type using one shared generator.
fn derived_definitions() -> Map<String, Value> {
    let mut generator = SchemaSettings::draft07().into_generator();
    register_analysis_envelopes(&mut generator);
    // A setup report can contain a type of the analysis envelopes, such as a
    // finding. That definition keeps the form of the analysis envelopes.
    let setup_reports = setup_reports::setup_report_definitions(generator.definitions());
    let _ = generator.subschema_for::<FallowOutput<EngineCloneMetadata>>();

    let mut definitions = generator.take_definitions(true);
    definitions.extend(setup_reports);
    derive_architecture_envelope_definitions(&mut definitions);
    fallow_output::with_gate_outcome_names(definitions)
}

/// The architecture envelopes that share the dead-code body:
/// `(architecture definition, dead-code definition, title, description)`.
const ARCHITECTURE_ENVELOPE_DEFINITIONS: &[(&str, &str, &str, &str)] = &[
    (
        "ArchitectureOutput",
        "CheckOutput",
        "fallow architecture --format json",
        "Envelope emitted by `fallow architecture --format json`.\n\nThe `findings` array contains cycles, boundary violations and rule pack violations. Combined and audit reports list these findings in `architecture`.",
    ),
    (
        "ArchitectureGroupedOutput",
        "CheckGroupedOutput",
        "fallow architecture --group-by <owner|directory|package|section> --format json",
        "Envelope emitted by `fallow architecture --group-by ... --format json`.\n\nEach group has a `key`, a `total_findings` count and a `findings` array. The grouping can use owners, directories, workspace packages or GitLab CODEOWNERS sections.",
    ),
];

/// Derive the `fallow architecture` envelope definitions from the dead-code
/// ones.
///
/// `fallow architecture` serializes the same `CheckOutput` and
/// `CheckGroupedOutput` structs, so a clone of the derived schema keeps the
/// body equal by construction. Only the title, the description and the
/// `schema_version` reference change. Runs inside [`derived_definitions`], so the emitter and
/// every drift test see the same definitions.
fn derive_architecture_envelope_definitions(definitions: &mut Map<String, Value>) {
    for (architecture, dead_code, title, description) in ARCHITECTURE_ENVELOPE_DEFINITIONS {
        let Some(mut schema) = definitions.get(*dead_code).cloned() else {
            continue;
        };
        if let Some(object) = schema.as_object_mut() {
            object.insert("title".to_string(), Value::String((*title).to_string()));
            object.insert(
                "description".to_string(),
                Value::String((*description).to_string()),
            );
        }
        if let Some(version) = schema
            .pointer_mut("/properties/schema_version")
            .and_then(Value::as_object_mut)
        {
            retarget_schema_version_refs(version);
            version.insert(
                "description".to_string(),
                Value::String(
                    "Architecture output schema version; currently [`ARCHITECTURE_SCHEMA_VERSION`]. A change to the shared dead-code body bumps this version and the dead-code version together."
                        .to_string(),
                ),
            );
        }
        definitions.insert((*architecture).to_string(), schema);
    }
}

/// Point every `CheckSchemaVersion` reference in a cloned `schema_version`
/// property at `ArchitectureSchemaVersion`. The raw generator output can put
/// the reference in a one-item `allOf`, so the walk covers the whole subtree.
fn retarget_schema_version_refs(value: &mut Map<String, Value>) {
    for (key, child) in value.iter_mut() {
        match child {
            Value::String(reference) if key == "$ref" => {
                if let Some(prefix) = reference.strip_suffix("CheckSchemaVersion") {
                    *reference = format!("{prefix}ArchitectureSchemaVersion");
                }
            }
            Value::Object(map) => retarget_schema_version_refs(map),
            Value::Array(items) => {
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    retarget_schema_version_refs(item);
                }
            }
            _ => {}
        }
    }
}

fn register_analysis_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<AnalysisResults>();
    let _ = generator.subschema_for::<DuplicationReport>();

    let _ = generator.subschema_for::<UnusedFile>();
    let _ = generator.subschema_for::<UnusedExport>();
    let _ = generator.subschema_for::<PrivateTypeLeak>();
    let _ = generator.subschema_for::<UnusedDependency>();
    let _ = generator.subschema_for::<DependencyLocation>();
    let _ = generator.subschema_for::<UnusedMember>();
    let _ = generator.subschema_for::<UnresolvedImport>();
    let _ = generator.subschema_for::<UnlistedDependency>();
    let _ = generator.subschema_for::<ImportSite>();
    let _ = generator.subschema_for::<DuplicateExport>();
    let _ = generator.subschema_for::<DuplicateLocation>();
    let _ = generator.subschema_for::<TypeOnlyDependency>();
    let _ = generator.subschema_for::<UnusedCatalogEntry>();
    let _ = generator.subschema_for::<EmptyCatalogGroup>();
    let _ = generator.subschema_for::<UnresolvedCatalogReference>();
    let _ = generator.subschema_for::<DependencyOverrideSource>();
    let _ = generator.subschema_for::<UnusedDependencyOverride>();
    let _ = generator.subschema_for::<DependencyOverrideMisconfigReason>();
    let _ = generator.subschema_for::<MisconfiguredDependencyOverride>();
    let _ = generator.subschema_for::<TestOnlyDependency>();
    let _ = generator.subschema_for::<CircularDependency>();
    let _ = generator.subschema_for::<BoundaryViolation>();
    let _ = generator.subschema_for::<SuppressionOrigin>();
    let _ = generator.subschema_for::<StaleSuppressionEvidence>();
    let _ = generator.subschema_for::<StaleSuppression>();
    let _ = generator.subschema_for::<FlagKind>();
    let _ = generator.subschema_for::<FlagConfidence>();
    let _ = generator.subschema_for::<FeatureFlag>();
    let _ = generator.subschema_for::<ExportUsage>();
    let _ = generator.subschema_for::<ReferenceLocation>();
    let _ = generator.subschema_for::<EntryPointSummary>();
    let _ = generator.subschema_for::<MemberKind>();
    let _ = generator.subschema_for::<CloneInstance>();
    let _ = generator.subschema_for::<CloneGroup>();
    let _ = generator.subschema_for::<RefactoringKind>();
    let _ = generator.subschema_for::<RefactoringSuggestion>();
    let _ = generator.subschema_for::<CloneFamily>();
    let _ = generator.subschema_for::<MirroredDirectory>();
}

fn register_duplication_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<AttributedInstance>();
    let _ = generator.subschema_for::<AttributedCloneGroup<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<DuplicationGroup<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<DuplicationStats>();

    let _ = generator.subschema_for::<CloneGroupFinding<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<CloneFamilyFinding<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<AttributedCloneGroupFinding<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<CloneGroupAction>();
    let _ = generator.subschema_for::<CloneGroupActionType>();
    let _ = generator.subschema_for::<CloneFamilyAction>();
    let _ = generator.subschema_for::<CloneFamilyActionType>();
    let _ = generator.subschema_for::<DuplicationReportPayload<EngineCloneMetadata>>();
}

fn register_dead_code_action_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<FindingAction>();
    let _ = generator.subschema_for::<fallow_output::FixJsonOutput>();
    let _ = generator.subschema_for::<FixAction>();
    let _ = generator.subschema_for::<FixActionType>();
    let _ = generator.subschema_for::<SuppressLineAction>();
    let _ = generator.subschema_for::<SuppressLineKind>();
    let _ = generator.subschema_for::<SuppressLineScope>();
    let _ = generator.subschema_for::<SuppressFileAction>();
    let _ = generator.subschema_for::<SuppressFileKind>();
    let _ = generator.subschema_for::<AddToConfigAction>();
    let _ = generator.subschema_for::<AddToConfigKind>();
    let _ = generator.subschema_for::<AddToConfigValue>();
    let _ = generator.subschema_for::<IgnoreExportsRule>();
    let _ = generator.subschema_for::<NextStep>();
}

fn register_dead_code_finding_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<UnusedFileFinding>();
    let _ = generator.subschema_for::<PrivateTypeLeakFinding>();
    let _ = generator.subschema_for::<UnresolvedImportFinding>();
    let _ = generator.subschema_for::<CircularDependencyFinding>();
    let _ = generator.subschema_for::<BoundaryViolationFinding>();
    let _ = generator.subschema_for::<UnusedExportFinding>();
    let _ = generator.subschema_for::<UnusedTypeFinding>();
    let _ = generator.subschema_for::<UnusedEnumMemberFinding>();
    let _ = generator.subschema_for::<UnusedClassMemberFinding>();
    let _ = generator.subschema_for::<UnusedDependencyFinding>();
    let _ = generator.subschema_for::<UnusedDevDependencyFinding>();
    let _ = generator.subschema_for::<UnusedOptionalDependencyFinding>();
    let _ = generator.subschema_for::<UnlistedDependencyFinding>();
    let _ = generator.subschema_for::<TypeOnlyDependencyFinding>();
    let _ = generator.subschema_for::<TestOnlyDependencyFinding>();
}

fn register_health_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<HealthSummary>();
    let _ = generator.subschema_for::<ComplexityViolation>();
    let _ = generator.subschema_for::<ExceededThreshold>();
    let _ = generator.subschema_for::<FindingSeverity>();
    let _ = generator.subschema_for::<CoverageTier>();
    let _ = generator.subschema_for::<CoverageModel>();
    let _ = generator.subschema_for::<LargeFunctionEntry>();
    let _ = generator.subschema_for::<FileHealthScore>();
    let _ = generator.subschema_for::<HotspotEntry>();
    let _ = generator.subschema_for::<HotspotFinding>();
    let _ = generator.subschema_for::<HotspotSummary>();
    let _ = generator.subschema_for::<OwnershipMetrics>();
    let _ = generator.subschema_for::<ContributorEntry>();
    let _ = generator.subschema_for::<ContributorIdentifierFormat>();
    let _ = generator.subschema_for::<RefactoringTarget>();
    let _ = generator.subschema_for::<RefactoringTargetFinding>();
    let _ = generator.subschema_for::<RecommendationCategory>();
    let _ = generator.subschema_for::<TargetThresholds>();
    let _ = generator.subschema_for::<HealthTrend>();
    let _ = generator.subschema_for::<TrendCount>();
    let _ = generator.subschema_for::<CoverageGaps>();
    let _ = generator.subschema_for::<CoverageGapSummary>();
    let _ = generator.subschema_for::<UntestedFile>();
    let _ = generator.subschema_for::<UntestedFileFinding>();
    let _ = generator.subschema_for::<UntestedExport>();
    let _ = generator.subschema_for::<UntestedExportFinding>();
    let _ = generator.subschema_for::<MockedSeam>();
    let _ = generator.subschema_for::<MockedSeamFinding>();
    let _ = generator.subschema_for::<HealthScore>();
    let _ = generator.subschema_for::<HealthScorePenalties>();
    let _ = generator.subschema_for::<VitalSigns>();
    let _ = generator.subschema_for::<VitalSignsCounts>();
    let _ = generator.subschema_for::<RiskProfile>();
    let _ = generator.subschema_for::<RuntimeCoverageReport>();
    let _ = generator.subschema_for::<HealthActionsMeta>();
}

fn register_meta_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<SchemaVersion>();
    let _ = generator.subschema_for::<ToolVersion>();
    let _ = generator.subschema_for::<ElapsedMs>();
    let _ = generator.subschema_for::<AuditIntroduced>();
    let _ = generator.subschema_for::<EntryPoints>();
    let _ = generator.subschema_for::<CheckSummary>();
    let _ = generator.subschema_for::<BaselineDeltas>();
    let _ = generator.subschema_for::<BaselineCategoryDelta>();
    let _ = generator.subschema_for::<BaselineMatch>();
    let _ = generator.subschema_for::<RegressionResult>();
    let _ = generator.subschema_for::<RegressionStatus>();
    let _ = generator.subschema_for::<RegressionToleranceKind>();
    let _ = generator.subschema_for::<Meta>();
    let _ = generator.subschema_for::<MetaMetric>();
    let _ = generator.subschema_for::<MetaRule>();
    let _ = generator.subschema_for::<TelemetryMeta>();
    // Registered explicitly: the shared gate type is reachable from every
    // analysis envelope, and the orphan check rejects a committed definition
    // `derived_definitions` does not produce.
    let _ = generator.subschema_for::<GateOutcome>();
    let _ = generator.subschema_for::<GateName>();
    let _ = generator.subschema_for::<GateStatus>();
    // Same reason for the request catalogue: `RequestOutcomes` is a keyed map,
    // so the name enum is reachable from nothing and would otherwise be the one
    // part of the object the mirror does not publish.
    let _ = generator.subschema_for::<RequestName>();
}

/// Register the `fallow audit --brief --format json` envelope.
fn register_audit_brief_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<ReviewBriefSchemaVersion>();
    let _ = generator.subschema_for::<RiskClass>();
    let _ = generator.subschema_for::<ReviewEffort>();
    let _ = generator.subschema_for::<DiffTriage>();
    let _ = generator.subschema_for::<GraphFacts>();
    let _ = generator.subschema_for::<FocusLabel>();
    let _ = generator.subschema_for::<ConfidenceFlag>();
    let _ = generator.subschema_for::<FocusScore>();
    let _ = generator.subschema_for::<FocusUnit>();
    let _ = generator.subschema_for::<FocusMap>();
    let _ = generator.subschema_for::<ReviewBriefOutput>();
    let _ = generator.subschema_for::<ReviewBriefWireOutput<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<DecisionCategory>();
    let _ = generator.subschema_for::<Decision>();
    let _ = generator.subschema_for::<DecisionAction>();
    let _ = generator.subschema_for::<DecisionActionType>();
    let _ = generator.subschema_for::<DecisionWithActions>();
    let _ = generator.subschema_for::<TruncationNote>();
    let _ = generator.subschema_for::<DecisionSurface>();
    let _ = generator.subschema_for::<DecisionSurfaceSchemaVersion>();
    let _ = generator.subschema_for::<DecisionSurfaceOutput>();
}

/// Register the `fallow audit --walkthrough-guide` /
/// `--walkthrough-file` envelopes (the agent-contract loop).
fn register_walkthrough_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<DirectionUnit>();
    let _ = generator.subschema_for::<ReviewDirection>();
    let _ = generator.subschema_for::<ChangeAnchor>();
    let _ = generator.subschema_for::<AgentSchema>();
    let _ = generator.subschema_for::<WalkthroughGuide>();
    let _ = generator.subschema_for::<AcceptedJudgment>();
    let _ = generator.subschema_for::<RejectedJudgment>();
    let _ = generator.subschema_for::<WalkthroughValidation>();
}

fn register_impact_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<ImpactCounts>();
    let _ = generator.subschema_for::<EnabledSource>();
    let _ = generator.subschema_for::<ImpactReportSchemaVersion>();
    let _ = generator.subschema_for::<ImpactTrendDirection>();
    let _ = generator.subschema_for::<ResolutionEvent>();
    let _ = generator.subschema_for::<TrendSummary>();
    let _ = generator.subschema_for::<ContainmentEvent>();
    let _ = generator.subschema_for::<ImpactReport>();
    let _ = generator.subschema_for::<ImpactMutationSchemaVersion>();
    let _ = generator.subschema_for::<ImpactMutationAction>();
    let _ = generator.subschema_for::<ImpactDefaultState>();
    let _ = generator.subschema_for::<ImpactResetScope>();
    let _ = generator.subschema_for::<ImpactMutationOutput>();
    let _ = generator.subschema_for::<CrossRepoImpactSchemaVersion>();
    let _ = generator.subschema_for::<CrossRepoTotals>();
    let _ = generator.subschema_for::<CrossRepoProjectEntry>();
    let _ = generator.subschema_for::<CrossRepoImpactReport>();
}

fn register_security_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<SecurityFindingKind>();
    let _ = generator.subschema_for::<SecuritySeverity>();
    let _ = generator.subschema_for::<SecurityDeadCodeKind>();
    let _ = generator.subschema_for::<SecurityDeadCodeContext>();
    let _ = generator.subschema_for::<TraceHopRole>();
    let _ = generator.subschema_for::<TraceHop>();
    let _ = generator.subschema_for::<SecurityReachability>();
    let _ = generator.subschema_for::<SecurityCandidateSink>();
    let _ = generator.subschema_for::<SecurityZoneCrossing>();
    let _ = generator.subschema_for::<SecurityCandidateBoundary>();
    let _ = generator.subschema_for::<SecurityNetworkContext>();
    let _ = generator.subschema_for::<SecurityCandidate>();
    let _ = generator.subschema_for::<TaintEndpoint>();
    let _ = generator.subschema_for::<TaintPath>();
    let _ = generator.subschema_for::<SecurityTaintFlow>();
    let _ = generator.subschema_for::<SecurityRuntimeState>();
    let _ = generator.subschema_for::<SecurityRuntimeContext>();
    let _ = generator.subschema_for::<SecurityControlKind>();
    let _ = generator.subschema_for::<SecurityDefensiveControl>();
    let _ = generator.subschema_for::<SecurityDefensiveBoundary>();
    let _ = generator.subschema_for::<SecurityAttackSurfaceEntry>();
    let _ = generator.subschema_for::<SecurityFinding>();
    let _ = generator.subschema_for::<SecurityGateMode>();
    let _ = generator.subschema_for::<SecurityGateVerdict>();
    let _ = generator.subschema_for::<SecurityGate>();
    let _ = generator.subschema_for::<SecuritySchemaVersion>();
    let _ = generator.subschema_for::<SecurityOutput>();
    let _ = generator.subschema_for::<SecurityUnresolvedCalleeDiagnostics>();
    let _ = generator.subschema_for::<SecurityUnresolvedCalleeReasonCount>();
    let _ = generator.subschema_for::<SecurityUnresolvedCalleeSample>();
    let _ = generator.subschema_for::<SecurityUnresolvedCalleeTopFile>();
    let _ = generator.subschema_for::<SkippedSecurityCalleeExpressionKind>();
    let _ = generator.subschema_for::<SkippedSecurityCalleeReason>();
    let _ = generator.subschema_for::<SecuritySummaryOutput>();
    let _ = generator.subschema_for::<SecuritySummary>();
    let _ = generator.subschema_for::<SecuritySeverityCounts>();
    let _ = generator.subschema_for::<SecurityReachabilityCounts>();
    let _ = generator.subschema_for::<SecurityRuntimeStateCounts>();
    let _ = generator.subschema_for::<SecuritySurvivorsOutput>();
    let _ = generator.subschema_for::<SecuritySurvivorsSchemaVersion>();
    let _ = generator.subschema_for::<SecuritySurvivorsSummary>();
    let _ = generator.subschema_for::<SecuritySurvivor>();
    let _ = generator.subschema_for::<SecurityVerifierVerdict>();
    let _ = generator.subschema_for::<SecurityVerifierVerdictStatus>();
    let _ = generator.subschema_for::<SecurityBlindSpotsOutput>();
    let _ = generator.subschema_for::<SecurityBlindSpotsSchemaVersion>();
    let _ = generator.subschema_for::<SecurityBlindSpotsSummary>();
    let _ = generator.subschema_for::<SecurityBlindSpotGroup>();
    let _ = generator.subschema_for::<SecurityBlindSpotFile>();
}

/// Register the `fallow project suppressions --format json` envelope.
fn register_suppression_inventory_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<SuppressionInventorySchemaVersion>();
    let _ = generator.subschema_for::<SuppressionInventoryLevel>();
    let _ = generator.subschema_for::<SuppressionInventoryOrigin>();
    let _ = generator.subschema_for::<SuppressionInventoryEntry>();
    let _ = generator.subschema_for::<SuppressionInventoryFile>();
    let _ = generator.subschema_for::<SuppressionKindCount>();
    let _ = generator.subschema_for::<SuppressionInventorySummary>();
    let _ = generator.subschema_for::<SuppressionInventoryOutput>();
}

fn register_health_action_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<HealthFindingAction>();
    let _ = generator.subschema_for::<HealthFindingActionType>();
    let _ = generator.subschema_for::<HotspotAction>();
    let _ = generator.subschema_for::<HotspotActionType>();
    let _ = generator.subschema_for::<HotspotActionHeuristic>();
    let _ = generator.subschema_for::<RefactoringTargetAction>();
    let _ = generator.subschema_for::<RefactoringTargetActionType>();
    let _ = generator.subschema_for::<UntestedFileAction>();
    let _ = generator.subschema_for::<UntestedFileActionType>();
    let _ = generator.subschema_for::<UntestedExportAction>();
    let _ = generator.subschema_for::<UntestedExportActionType>();
    let _ = generator.subschema_for::<MockedSeamAction>();
    let _ = generator.subschema_for::<MockedSeamActionType>();
}

/// Register per-command envelope structs.
fn register_per_command_envelope_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<AuditOutput<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<AuditCommand>();
    let _ = generator.subschema_for::<CoverageSetupOutput>();
    let _ = generator.subschema_for::<CoverageSetupMember>();
    let _ = generator.subschema_for::<CoverageSetupFileToEdit>();
    let _ = generator.subschema_for::<CoverageSetupSnippet>();
    let _ = generator.subschema_for::<CoverageSetupSchemaVersion>();
    let _ = generator.subschema_for::<CoverageSetupFramework>();
    let _ = generator.subschema_for::<CoverageSetupPackageManager>();
    let _ = generator.subschema_for::<CoverageSetupRuntimeTarget>();
    let _ = generator.subschema_for::<CoverageAnalyzeOutput>();
    let _ = generator.subschema_for::<CoverageAnalyzeSchemaVersion>();
    let _ = generator.subschema_for::<CombinedOutput<EngineCloneMetadata>>();
    let _ = generator.subschema_for::<CheckOutput>();
    let _ = generator.subschema_for::<CheckGroupedOutput>();
    let _ = generator.subschema_for::<CheckGroupedEntry>();
    let _ = generator.subschema_for::<ArchitectureSchemaVersion>();
    let _ = generator.subschema_for::<DuplicationOutput<
        DuplicationReportPayload<EngineCloneMetadata>,
        DuplicationGroup<EngineCloneMetadata>,
    >>();
    let _ = generator.subschema_for::<HealthOutput<HealthReport, HealthGroup>>();
    let _ = generator.subschema_for::<HealthGroup>();
    let _ = generator.subschema_for::<HealthReport>();
    let _ = generator.subschema_for::<GroupByMode>();
    let _ = generator.subschema_for::<ExplainOutput>();
    let _ = generator.subschema_for::<InspectOutput>();
    let _ = generator.subschema_for::<InspectTargetDescriptor>();
    let _ = generator.subschema_for::<InspectIdentity>();
    let _ = generator.subschema_for::<InspectFileIdentity>();
    let _ = generator.subschema_for::<InspectSymbolIdentity>();
    let _ = generator.subschema_for::<InspectEvidence>();
    let _ = generator.subschema_for::<InspectEvidenceSection>();
    let _ = generator.subschema_for::<InspectSectionStatus>();
    let _ = generator.subschema_for::<InspectEvidenceScope>();
    // Symbol-level call chain (`fallow trace`, `FallowOutput::Trace`).
    let _ = generator.subschema_for::<fallow_types::trace_chain::SymbolChainTrace>();
    // Shortest import path (`fallow trace --path`, `FallowOutput::Trace`).
    let _ = generator.subschema_for::<fallow_types::trace::ImportPathTrace>();
    // Stack-trace frame resolution (`fallow trace error`,
    // `FallowOutput::TraceError`).
    let _ = generator.subschema_for::<fallow_types::trace_error::ErrorTrace>();
    let _ = generator.subschema_for::<fallow_types::trace_error::ErrorTraceFrame>();
    let _ = generator.subschema_for::<fallow_types::trace_error::ErrorTraceCandidate>();
    let _ = generator.subschema_for::<fallow_types::trace_error::ErrorTraceCounts>();
    let _ = generator.subschema_for::<fallow_types::trace_error::ErrorTraceSchemaVersion>();
    let _ = generator.subschema_for::<fallow_types::trace_error::FrameOrigin>();
    let _ = generator.subschema_for::<fallow_types::trace_error::FrameResolution>();
    let _ = generator.subschema_for::<TraceOutput>();
    let _ = generator.subschema_for::<ImpactOutput>();
    let _ = generator.subschema_for::<SemanticSymbolTrace>();
    let _ = generator.subschema_for::<SemanticSymbolImpact>();
    let _ = generator.subschema_for::<DoctorOutput>();
    let _ = generator.subschema_for::<DoctorCheck>();
    let _ = generator.subschema_for::<DoctorCheckCategory>();
    let _ = generator.subschema_for::<DoctorCheckId>();
    let _ = generator.subschema_for::<DoctorCheckStatus>();
    let _ = generator.subschema_for::<DoctorRemediation>();
    let _ = generator.subschema_for::<DoctorStatus>();
    let _ = generator.subschema_for::<DoctorSummary>();
    let _ = generator.subschema_for::<TypeAwareStatusOutput>();
    let _ = generator.subschema_for::<fallow_types::trace_chain::ChainHop>();
    let _ = generator.subschema_for::<fallow_types::trace_chain::UnresolvedCallee>();
    let _ = generator.subschema_for::<fallow_types::trace_chain::UnresolvedReason>();
    // Structured error envelope (`--format json` failure path, no `kind`).
    let _ = generator.subschema_for::<fallow_output::ErrorOutput>();
    // Success document of `--help` and `--version` with `--format json`.
    let _ = generator.subschema_for::<fallow_output::InfoOutput>();
    let _ = generator.subschema_for::<CodeClimateOutput>();
    let _ = generator.subschema_for::<LeanOutput>();
    let _ = generator.subschema_for::<CodeClimateFinding>();
    let _ = generator.subschema_for::<CodeClimateFindingKind>();
    let _ = generator.subschema_for::<CodeClimateSeverity>();
    let _ = generator.subschema_for::<CodeClimateLocation>();
    let _ = generator.subschema_for::<CodeClimateLines>();
    let _ = generator.subschema_for::<ReviewEnvelopeWireOutput<'static>>();
    let _ = generator.subschema_for::<ReviewEnvelopeSummary>();
    let _ = generator.subschema_for::<ReviewEnvelopeEvent>();
    let _ = generator.subschema_for::<ReviewComment>();
    let _ = generator.subschema_for::<GitHubReviewComment>();
    let _ = generator.subschema_for::<GitHubReviewSide>();
    let _ = generator.subschema_for::<GitLabReviewComment>();
    let _ = generator.subschema_for::<GitLabReviewPosition>();
    let _ = generator.subschema_for::<GitLabReviewPositionType>();
    let _ = generator.subschema_for::<ReviewEnvelopeSchema>();
    let _ = generator.subschema_for::<ReviewProvider>();
    let _ = generator.subschema_for::<ReviewCheckConclusion>();
    let _ = generator.subschema_for::<ReviewReconcileOutput>();
    let _ = generator.subschema_for::<ReviewReconcileSchema>();
}

/// Register the project listings and their shared sections.
fn register_list_boundaries_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<fallow_output::output_contracts::ListOutput>();
    let _ = generator.subschema_for::<ListBoundariesOutput>();
    let _ = generator.subschema_for::<WorkspacesOutput>();
    let _ = generator.subschema_for::<WorkspaceInfo>();
    let _ = generator.subschema_for::<BoundariesListing>();
    let _ = generator.subschema_for::<BoundariesListZone>();
    let _ = generator.subschema_for::<BoundariesListRule>();
    let _ = generator.subschema_for::<BoundariesListLogicalGroup>();
    let _ = generator.subschema_for::<LogicalGroup>();
    let _ = generator.subschema_for::<LogicalGroupStatus>();
    let _ = generator.subschema_for::<AuthoredRule>();
}

/// Merge derived definitions into the hand-written schema document in `source`.
fn merge_with_committed(source: &str, derived: &Map<String, Value>) -> Result<Value, String> {
    let mut document: Value = serde_json::from_str(source)
        .map_err(|err| format!("failed to parse committed docs/output-schema.json: {err}"))?;

    let definitions = document
        .get_mut("definitions")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            "committed docs/output-schema.json has no top-level `definitions` object".to_string()
        })?;

    let finding_names: rustc_hash::FxHashSet<&'static str> =
        finding_definition_names().iter().copied().collect();

    for name in derived_definition_names() {
        let derived_schema = derived.get(*name).ok_or_else(|| {
            format!(
                "derived schema missing for '{name}'; check that the type carries `#[cfg_attr(feature = \"schema\", derive(schemars::JsonSchema))]` and is registered in derived_definitions"
            )
        })?;
        let mut value = derived_schema.clone();
        normalize_schema(&mut value);
        if finding_names.contains(name) {
            augment_finding_definition(&mut value, finding_augmentation(name))?;
        }
        definitions.insert((*name).to_string(), value);
    }

    let in_scope: rustc_hash::FxHashSet<&'static str> =
        derived_definition_names().iter().copied().collect();
    for (name, value) in derived {
        if in_scope.contains(name.as_str()) {
            continue;
        }
        let mut value = value.clone();
        normalize_schema(&mut value);
        definitions.insert(name.clone(), value);
    }

    let removed = prune::prune(definitions, derived);
    augment_audit_wire_definitions(definitions)?;
    rewrite_fallow_output_definition(definitions)?;
    wire::project(definitions)?;
    for name in removed {
        if !definitions.contains_key(&name) {
            eprintln!("fallow-schema-emit: pruned stale definition `{name}`");
        }
    }
    rewrite_document_root_one_of(&mut document)?;

    Ok(document)
}

fn augment_audit_wire_definitions(definitions: &mut Map<String, Value>) -> Result<(), String> {
    let attribution = definitions
        .get_mut("AuditAttribution")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "derived schema missing AuditAttribution object".to_string())?;
    let properties = attribution
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "AuditAttribution schema missing properties".to_string())?;
    for name in [
        "styling_introduced",
        "styling_inherited",
        "duplication_demoted",
        "diff_risk_introduced",
    ] {
        properties.insert(name.to_string(), serde_json::json!({"type": "integer"}));
    }
    let required = attribution
        .get_mut("required")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "AuditAttribution schema missing required list".to_string())?;
    for name in [
        "styling_introduced",
        "styling_inherited",
        "duplication_demoted",
        "diff_risk_introduced",
    ] {
        if !required.iter().any(|item| item.as_str() == Some(name)) {
            required.push(Value::String(name.to_string()));
        }
    }

    let styling = definitions
        .get_mut("StylingFinding")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "derived schema missing StylingFinding object".to_string())?;
    let properties = styling
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "StylingFinding schema missing properties".to_string())?;
    properties.insert(
        "introduced".to_string(),
        serde_json::json!({
            "type": ["boolean", "null"],
            "description": "Audit-mode flag indicating whether the finding is new versus the base snapshot."
        }),
    );
    Ok(())
}

/// Hand-maintained root envelopes that still need top-level `oneOf` entries.
/// `ErrorOutput` is the `--format json` failure document: it carries no `kind`,
/// so it is a document-root branch discriminated by the `error: true` field.
/// `InfoOutput` is the `--help` and `--version` document: one type has two
/// `kind` values, so it is not a `FallowOutput` variant.
const HAND_MAINTAINED_ROOT_ENVELOPES: &[&str] = &["ErrorOutput", "InfoOutput"];

/// Schemars emits internally tagged newtype variants as `$ref` plus sibling
/// constraints. The schema declares draft-07, where `$ref` siblings are ignored
/// by many validators and code generators. Rewrite the root union into explicit
/// intersections so the `kind` discriminator is part of the public contract.
fn rewrite_fallow_output_definition(definitions: &mut Map<String, Value>) -> Result<(), String> {
    let output = definitions
        .get_mut("FallowOutput")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "derived schema has no object definition for `FallowOutput`".to_string())?;

    let one_of = FALLOW_OUTPUT_VARIANTS
        .iter()
        .map(|(kind, definitions, description)| {
            root_variants::fallow_output_variant_schema(kind, definitions, description)
        })
        .collect();

    output.remove("anyOf");
    output.insert("oneOf".to_string(), Value::Array(one_of));
    root_variants::add_kind_properties(definitions)
}

/// Drive the document-root `oneOf` from the typed `FallowOutput` enum.
fn rewrite_document_root_one_of(document: &mut Value) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| "schema document root is not a JSON object".to_string())?;

    let mut one_of: Vec<Value> = Vec::with_capacity(2 + HAND_MAINTAINED_ROOT_ENVELOPES.len());
    one_of.push(serde_json::json!({ "$ref": "#/definitions/FallowOutput" }));
    one_of.push(serde_json::json!({ "$ref": "#/definitions/CodeClimateOutput" }));
    for name in HAND_MAINTAINED_ROOT_ENVELOPES {
        one_of.push(serde_json::json!({ "$ref": format!("#/definitions/{name}") }));
    }
    root.insert("oneOf".to_string(), Value::Array(one_of));

    root.insert(
        "description".to_string(),
        Value::String(format!(
            "Schemas for the JSON output of fallow commands. Object-shaped \
             envelopes covered by the `FallowOutput` contract carry a top-level \
             `kind` discriminator. Current kind values: {}. Consumers should \
             branch on `kind` instead of probing for unique field presence. \
             `CodeClimateOutput` is a bare JSON array (per the Code Climate / \
             GitLab Code Quality spec) and stays a sibling root branch \
             discriminated by checking whether the document root is an array. \
             `ErrorOutput` is the `--format json` failure document, emitted on \
             stdout with a non-zero exit; it carries no `kind` and is \
             discriminated by the `error: true` field. `InfoOutput` is the \
             document of `--help` and `--version` with `--format json`; its \
             `kind` is `help` or `version`. A `--lean` document \
             is not a root branch: it validates against `LeanOutput`.",
            root_variants::fallow_output_kind_list()
        )),
    );

    Ok(())
}

/// Add the `actions` array and optional `introduced` flag to a finding schema.
fn augment_finding_definition(
    value: &mut Value,
    augmentation: FindingAugmentation,
) -> Result<(), String> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| "finding definition is not a JSON object".to_string())?;

    let properties = object
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()));
    let properties = properties
        .as_object_mut()
        .ok_or_else(|| "finding definition `properties` is not a JSON object".to_string())?;

    if !properties.contains_key("actions") {
        properties.insert(
            "actions".to_string(),
            serde_json::json!({
                "type": "array",
                "items": { "$ref": augmentation.actions_item_ref },
                "description": "Suggested actions to resolve this finding."
            }),
        );
    }
    if augmentation.include_introduced && !properties.contains_key("introduced") {
        properties.insert(
            "introduced".to_string(),
            serde_json::json!({ "$ref": "#/definitions/AuditIntroduced" }),
        );
    }

    let required = object
        .entry("required")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(arr) = required
        && !arr.iter().any(|v| v.as_str() == Some("actions"))
    {
        arr.push(Value::String("actions".to_string()));
    }

    Ok(())
}

/// Normalize derived schemas to match the committed schema layout.
fn normalize_schema(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("$schema");
            map.remove("default");
            map.remove("examples");
            map.remove("format");
            map.remove("minimum");
            map.remove("maximum");
            map.remove("exclusiveMinimum");
            map.remove("exclusiveMaximum");
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && let Some(rest) = reference.strip_prefix("#/$defs/")
            {
                *reference = format!("#/definitions/{rest}");
            }
            if let Some(Value::Array(all_of)) = map.get("allOf")
                && all_of.len() == 1
                && let Some(Value::Object(only)) = all_of.first()
                && only.len() == 1
                && only.contains_key("$ref")
            {
                let reference = only.get("$ref").cloned().unwrap_or(Value::Null);
                map.remove("allOf");
                map.insert("$ref".to_string(), reference);
            }
            for (key, child) in map.iter_mut() {
                if matches!(
                    key.as_str(),
                    "properties" | "definitions" | "$defs" | "patternProperties"
                ) && let Value::Object(inner) = child
                {
                    for inner_value in inner.values_mut() {
                        normalize_schema(inner_value);
                    }
                    continue;
                }
                normalize_schema(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_schema(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "schema_emit_parts/drift_tests.rs"]
mod drift_tests;
