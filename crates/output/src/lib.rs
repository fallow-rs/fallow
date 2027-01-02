//! Reusable output contract types for fallow.
//!
//! This crate owns report contracts and formatters. Callers supply analysis
//! results and report-specific clone metadata. Shared selectors such as
//! `OutputFormat` stay in `fallow-types`.
//!
//! User documentation for the output formats is on [fallow.tools](https://fallow.tools/docs/cli/global-flags/):
//!
//! - [Output formats and global flags](https://fallow.tools/docs/cli/global-flags/)
//! - [CI integration](https://fallow.tools/docs/integrations/ci/)
#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::expect_used,
        reason = "tests use expect to keep serialization assertions concise"
    )
)]

mod json_type_aware_meta;
pub use account_envelopes::{
    CloudLoginOutput, CloudLogoutOutput, FeedbackOutput, FeedbackSection, FeedbackStatus,
    LicenseState, LicenseStatusOutput, TelemetryCommands, TelemetryInspectExampleOutput,
    TelemetryInspectOutput, TelemetryInspectSection, TelemetrySettingOutput,
    TelemetrySettingSection, TelemetryStatusOutput, TelemetryStatusSection,
    TelemetryTransportHeader,
};
pub use agent_setup::{
    AgentDetection, AgentGateState, AgentGateStatus, AgentGuardrailGate, AgentHarness,
    AgentNextAction, AgentSetupOutput, AgentStatusOutput, AgentStep, AgentStepReason,
    AgentStepReport, AgentStepScope, AgentStepStatus, AgentSurfaceState, AgentSurfaceStatus,
    SetupMode,
};
pub use extension_envelopes::{
    PluginCheckManifest, PluginCheckOutput, PluginCheckPlugin, PluginCheckRule,
    PluginCheckSeededEntry, PluginCheckWarning, RecommendationDecision, RecommendationDecisionKind,
    RecommendationDetected, RecommendationOption, RecommendationOutput, RecommendationQuestion,
    RulePackInitOutput, RulePackListEntry, RulePackListOutput, RulePackListRule,
    RulePackTestOutput, RulePackTestRule, SeedAdjustment,
};
pub use hooks_envelopes::{
    GitHookManager, GitHookOutcome, HookActionEntry, HookActionKind, HookActionOutcome,
    HookActionSurface, HookSurfaceStatus, HooksActionOutput, HooksStatusOutput, HooksStatusReport,
    HooksTarget,
};
pub use json_type_aware_meta::{add_type_aware_explanations, attach_semantic_explain_meta};
pub use maintenance_envelopes::{
    AuditCacheDisposition, AuditCacheLimitSource, AuditCachePass, AuditCachePruneEntry,
    AuditCachePruneOutput, AuditCacheRemoveOutput, BaselinePruneAction, BaselinePruneActionType,
    BaselinePruneFile, BaselinePruneStatus, BaselineRemovedEntry, BaselineTightenedEntry,
    BaselinesPruneOutput, CacheStatusOutput, MigrateV4Change, MigrateV4Output,
};
mod account_envelopes;
mod affected_tests;
mod agent_setup;
mod analysis_coverage;
mod analysis_sarif;
mod audit_branching;
mod audit_brief;
mod audit_budget;
mod audit_cleared_complexity;
mod audit_critical_entries;
mod audit_decision_surface;
mod audit_diff_risk;
mod audit_focus;
pub mod audit_output;
mod audit_ownership;
mod audit_render;
mod audit_routing;
mod audit_test_reach;
mod audit_walkthrough;
mod audit_weakening;
pub use audit_budget::{AuditAnchor, AuditAnchorSource, AuditBudget};
mod audit_worsened;
mod baseline_staleness;
mod check;
mod ci_output;
mod clone_coverage;
mod clone_sarif_grade;
mod codeclimate;
pub mod combined_output;
pub mod compact_output;
mod coverage_envelopes;
mod dead_code_codeclimate;
mod dead_code_sarif;
mod diff;
mod doctor;
mod duplication;
pub mod duplication_output;
mod entry_weight;
pub mod exit_code;
pub mod explain;
mod extension_envelopes;
mod feature_flags;
mod finding_contract;
mod finding_id_query;
mod fix;
mod gate_outcomes;
mod generated_files;
pub mod grouped_output;
mod guardrails;
mod health;
mod health_actions;
mod health_change_coupling;
mod health_codeclimate;
mod health_coverage;
mod health_coverage_gaps;
mod health_coverage_intelligence;
mod health_css;
mod health_diagnostics;
mod health_findings;
mod health_function_rows;
mod health_grouped;
mod health_groups_markdown;
mod health_inline_thresholds;
mod health_mutation;
mod health_report;
mod health_runtime_coverage;
mod health_scores;
mod health_shallow_directories;
mod health_targets;
mod health_trends;
mod health_vital_signs;
mod hooks_envelopes;
pub mod host;
mod impact;
pub mod inspect_compact;
mod inspect_envelopes;
pub mod json_output;
mod json_paths;
mod json_paths_stream;
mod json_writer;
pub mod released_skills;
#[cfg(feature = "text-diff")]
pub mod text_diff;
pub use json_writer::{write_json, write_pretty_json};
mod lean_pass;
mod lean_profile;
mod list_envelopes;
mod list_output;
mod maintenance_envelopes;
mod markdown_output;
mod markdown_prose;
mod mutation;
mod mutation_authored;
pub mod wire;
mod wire_row;
pub mod wire_stream;
pub use mutation_authored::{
    AuthoredMutantCounts, AuthoredMutantMode, AuthoredMutantResult, AuthoredMutantRun,
    AuthoredMutantStatus, AuthoredNotAppliedReason, MutationAuthoredOutput, MutationAuthoredRef,
};
mod mutation_cache;
mod mutation_cause;
mod mutation_claims;
pub use mutation_claims::{
    MutationClaimAuthority, MutationClaimControl, MutationClaimControlKind, MutationClaimInput,
    MutationClaimResult, MutationClaimRunOutcome, MutationClaimSide, MutationClaimTest,
    MutationClaimVerdict, MutationClaimsInput, MutationClaimsInputSchemaVersion,
    MutationClaimsOutput, MutationClaimsSchemaVersion, MutationClaimsSummary,
    serialize_mutation_claims_json_output,
};
mod mutation_compare_gate;
pub use mutation_compare_gate::{
    MutationCompareGate, MutationCompareGateBlocker, MutationCompareGateReason,
    MutationCompareVerdict,
};
mod mutation_laws;
pub use mutation_laws::{
    MutationLawCalibration, MutationLawCalibrationResult, MutationLawCalibrationStatus,
    MutationLawCase, MutationLawCaseResult, MutationLawCaseVerdict, MutationLawChallenge,
    MutationLawChallengeResult, MutationLawChallengeStatus, MutationLawEquality, MutationLawInput,
    MutationLawPredicate, MutationLawPredicateKind, MutationLawResult, MutationLawTarget,
    MutationLawsInput, MutationLawsInputSchemaVersion, MutationLawsOutput, MutationLawsParameters,
    MutationLawsSchemaVersion, MutationLawsSummary, serialize_mutation_laws_json_output,
};
mod mutation_verify_tests;
pub use mutation_verify_tests::{
    MutationVerifyFileRun, MutationVerifyTestFile, MutationVerifyTestFileStatus,
    MutationVerifyTestResult, MutationVerifyTestVerdict, MutationVerifyTestsBase,
    MutationVerifyTestsOutput, MutationVerifyTestsSchemaVersion, MutationVerifyTestsSummary,
    serialize_mutation_verify_tests_json_output,
};
mod mutation_ci;
pub mod mutation_headline;
mod mutation_plan_runner;
mod mutation_replay;
mod mutation_revert;
mod mutation_sarif;
mod mutation_skipped;
mod mutation_tasks;
mod mutation_test_run;
pub use mutation_test_run::{TEST_RUN_REASONS, TestRunReason, test_run_reason};
mod mutation_workers;
mod next_steps;
pub mod output_contracts;
mod package_baselines;
mod pr_comment_envelope;
mod pr_comment_post_plan;
mod pr_decision;
mod pr_details;
mod pr_status;
mod pr_summary;
mod programmatic_error;
mod report_contract;
mod request_outcomes;
mod resolved_run_view;
mod review_envelopes;
mod root_envelopes;
pub mod runtime_output;
mod sarif;
mod sarif_document;
#[cfg(test)]
mod sarif_parity_tests;
mod saved_health;
mod security;
pub mod security_output;
mod similar_code;
mod similar_code_runtime;
mod static_str;
mod suppressions;
mod threshold_override_output;
mod trace_envelopes;
mod type_aware_envelopes;
#[cfg(test)]
mod unicode_span_oracle;
mod unified_diff;
mod verdict_facts;
mod walkthrough_render;

pub use affected_tests::{
    AffectedTestOutput, AffectedTestsListing, AffectedTestsWorkspace, FullRunReason,
    FullRunReasonOutput, UntestedChangeOutput, UntestedChangeReason,
};
pub use analysis_coverage::{AnalysisCoverage, BlindSpot, BlindSpotOrigin};
pub use analysis_sarif::{
    DuplicationSarifInput, annotate_sarif_results, build_duplication_sarif,
    build_grouped_duplication_sarif, build_health_sarif, duplication_run_sarif_document,
    duplication_sarif_document, extend_sarif_runs_with_duplication,
    grouped_duplication_sarif_document, health_sarif_document,
};
pub use audit_branching::{
    BranchingCognitive, BranchingFileDelta, BranchingMetric, BranchingReport, BranchingScope,
    BranchingSnapshot, CognitiveAttribution, DEFAULT_BRANCHING_TOLERANCE, SplitInPlace,
};
pub use audit_brief::{
    AFFECTED_DIR_CAP, AFFECTED_SAMPLE_CAP, AddedContract, AffectedDirectory, CO_CHANGE_GAP_CAP,
    ChangedContract, CoChangeGapFact, ContractDeltas, ContractIncompleteReason,
    CoordinationGapFact, DiffTriage, ExportSearchGapFact, GraphFacts, ImpactClosureFacts,
    IncompleteContract, PartitionFacts, PublicApiRemoval, PublicApiSignatureCoverage,
    REVIEW_BRIEF_SCHEMA_VERSION, RemovedContract, ReviewBriefHeader, ReviewBriefOutput,
    ReviewBriefSchemaVersion, ReviewBriefSubtractSections, ReviewBriefWireOutput, ReviewDeltas,
    ReviewEffort, ReviewUnitFact, RiskClass, SEARCH_GAP_CONSUMER_CAP, SearchGapConsumerFact,
    SearchGapFacts, SkippedSignatureEntryPoint, StandardReviewBriefOutput, WorkspaceChangesReport,
    build_review_brief_json_output, serialize_decision_surface_json_output,
    serialize_review_brief_json_output, serialize_walkthrough_guide_json_output,
    serialize_walkthrough_validation_json_output,
};
pub use audit_cleared_complexity::{
    ClearedComplexity, ClearedComplexityMetric, ClearedComplexityReport,
    DEFAULT_COUPLED_HELPER_PARAMETERS, DEFAULT_FLAT_TOTAL_PERCENT, NewHelper, SplitSnapshot,
};
pub use audit_critical_entries::{
    AddedEagerModule, CRITICAL_ENTRY_LIST_CAP, CriticalEntriesReport, CriticalEntry,
    CriticalEntryNotMeasuredReason, CriticalEntryStatus, EagerModule, NewEagerEdge,
};
pub use audit_decision_surface::{
    DECISION_SURFACE_SCHEMA_VERSION, Decision, DecisionAction, DecisionActionType,
    DecisionCategory, DecisionSurface, DecisionSurfaceOutput, DecisionSurfaceSchemaVersion,
    DecisionWithActions, TruncationNote, build_decision_surface_output, suppress_comment,
};
pub use audit_diff_risk::{
    ApprovalSource, ApprovedRuleChange, DiffRiskAction, DiffRiskActionType, DiffRiskFinding,
    DiffRiskLocation, DiffRiskReport, DiffRiskRule, DiffRiskSeverity, DiffRiskSuppression,
    PolicyChange, PolicyChangeClassification, PolicySources, PolicyWitness, WeakenedTestKind,
    format_diff_risk_description,
};
pub use audit_focus::{ConfidenceFlag, FocusLabel, FocusMap, FocusScore, FocusUnit};
pub use audit_output::{AuditAttribution, AuditSummary, AuditVerdict};
pub use audit_ownership::{OWNER_GROUP_CAP, OwnerGroupFact, OwnershipFacts, OwnershipSliceFact};
pub use audit_render::{
    AuditDisplayGate, AuditDisplaySeverity, AuditStylingContextLabelInput,
    keyframes_unchecked_clause, keyframes_unchecked_suffix, styling_audit_context_label,
    styling_candidate_count,
};
pub use audit_routing::{RoutingFacts, RoutingUnit};
pub use audit_test_reach::{
    ExportChange, ExportTestReachFact, TEST_REACH_EXPORT_CAP, TEST_REACH_FILE_CAP, TestReachClass,
    TestReachCounts, TestReachFacts, TestReachMasking, TestReachStatus,
};
pub use audit_walkthrough::{
    AcceptedJudgment, AgentJudgment, AgentSchema, AgentWalkthrough, ChangeAnchor, DirectionUnit,
    INJECTION_NOTE, JUDGMENT_ACTIONS, JUDGMENT_CONCERNS, RejectedJudgment, ReviewDirection,
    StandardWalkthroughGuide, TestAdjacency, WalkthroughGuide, WalkthroughValidation, agent_schema,
    is_judgment_action,
};
pub use audit_weakening::{WeakeningKind, WeakeningSignal};
pub use audit_worsened::{
    AuditBaseMetrics, AuditFindingAttribution, AuditGateExemption, AuditReviewContext,
    AuditReviewGate, WorsenedMetric, WorsenedMetricKind, describe_worsened_metrics,
    format_metric_value,
};
pub use baseline_staleness::{
    BaselineMode, BaselineScopeReasons, BaselineSource, BaselineStaleness,
    BaselineStalenessAdvisory, ScopeReason,
};
#[cfg(feature = "schema")]
pub use check::ArchitectureSchemaVersion;
pub use check::{
    ARCHITECTURE_SCHEMA_VERSION, CHECK_SCHEMA_VERSION, CheckEnvelope, CheckGroupedEntry,
    CheckGroupedOutput, CheckOutput, CheckOutputInput, GroupByMode,
    apply_config_fixable_to_duplicate_exports, build_check_output, build_check_summary,
    harmonize_dead_code_health_suppress_line_actions, harmonize_multi_kind_suppress_line_actions,
    serialize_architecture_grouped_json_output, serialize_architecture_json_output,
    serialize_check_grouped_json_output, serialize_check_json_output,
};
pub use ci_output::{
    CiFinding, CiLocation, CiProvider, GroupedReviewFindings, MARKER_PREFIX_V4, MARKER_SUFFIX_V4,
    MAX_COMMENT_BODY_BYTES, PROJECT_LEVEL_RULE_IDS, PrCommentRenderInput, ReviewCommentRenderInput,
    ReviewEnvelopeRenderInput, ReviewEnvelopeRenderResult, ReviewEnvelopeTruncation,
    ReviewGitlabDiffRefs, apply_path_prefix, command_title, findings_from_codeclimate,
    findings_from_codeclimate_findings, github_check_conclusion,
    group_review_findings_by_path_line, is_file_scoped_rule, is_project_level_rule,
    pr_comment_truncation, pr_verdict_title, pr_verdict_title_for_command, render_pr_comment,
    render_pr_comment_with_verdict, render_review_comment_for_group, render_review_envelope,
    render_review_envelope_with_conclusion, render_scoped_review_envelope,
    render_scoped_review_envelope_with_conclusion, summary_label,
};
pub use clone_coverage::{CarriedCounters, CloneCoverage, CorpusTotals, IgnoredCloneGroup};
pub use clone_sarif_grade::{
    CloneGroupSarifGrade, audit_clone_sarif_grades, audit_gate_is_new_only,
};
pub use codeclimate::{
    CodeClimateAnnotationField, CodeClimateFinding, CodeClimateFindingInput,
    CodeClimateFindingKind, CodeClimateLines, CodeClimateLocation, CodeClimateOutput,
    CodeClimateSeverity, annotate_codeclimate_findings, build_codeclimate_finding,
    codeclimate_findings_to_value, codeclimate_fingerprint_hash,
};
pub use coverage_envelopes::{
    CoverageAnalyzeOutput, CoverageAnalyzeSchemaVersion, CoverageSetupCi, CoverageSetupCiProvider,
    CoverageSetupCloud, CoverageSetupFileToEdit, CoverageSetupFramework, CoverageSetupMember,
    CoverageSetupOutput, CoverageSetupPackageManager, CoverageSetupRuntimeTarget,
    CoverageSetupSchemaVersion, CoverageSetupSnippet, CoverageSetupSourceMaps, CoverageSetupWait,
    CoverageSetupWaitOutcome, build_coverage_analyze_output,
    serialize_coverage_analyze_json_output, serialize_coverage_setup_json_output,
};
pub use dead_code_codeclimate::{audit_review_context, build_dead_code_codeclimate};
pub use dead_code_sarif::{build_dead_code_sarif, dead_code_sarif_document};
pub use diff::{DiffIndex, MAX_ADDED_LINES, MAX_DIFF_BYTES, relative_to_diff_path};
pub use doctor::{
    DOCTOR_SCHEMA_VERSION, DoctorCheck, DoctorCheckCategory, DoctorCheckId, DoctorCheckStatus,
    DoctorOutput, DoctorRemediation, DoctorStatus, DoctorSummary, serialize_doctor_json_output,
};
#[cfg(feature = "schema")]
pub use duplication::DuplicationSectionSchemaVersion;
pub use duplication::{
    CloneFamilyAction, CloneFamilyActionType, CloneGroupAction, CloneGroupActionType,
    DUPLICATION_SCHEMA_VERSION, DuplicationOutput, DuplicationOutputInput,
    build_duplication_output, clone_family_actions, clone_group_actions,
    serialize_duplication_json_output, write_duplication_json_output,
};
pub use duplication_output::{
    AttributedCloneGroup, AttributedCloneGroupFinding, AttributedInstance, CloneFamilyFinding,
    CloneGroupFinding, CombinedDuplicationSection, DuplicationGroup, DuplicationGrouping,
    DuplicationReportPayload,
};
pub use entry_weight::{
    DominatingImportOutput, EagerPackageOutput, EntryWeightBaseComparison, EntryWeightDelta,
    EntryWeightListing, EntryWeightOutput, EntryWeightRegression, EntryWeightUnit,
};
pub use fallow_report_protocol::{ErrorOutput, InfoOutput};
pub use fallow_types::display_text::{display_line, display_path, display_text, shell_word};
pub use fallow_types::envelope;
pub use fallow_types::output;
pub use fallow_types::output_dead_code;
pub use fallow_types::output_format::OutputFormat;
pub use fallow_types::output_health;
pub use feature_flags::{
    FEATURE_FLAGS_SCHEMA_VERSION, FeatureFlagAction, FeatureFlagActionType, FeatureFlagConfidence,
    FeatureFlagDeadCodeOverlap, FeatureFlagFinding, FeatureFlagKind, FeatureFlagsConfidenceMeta,
    FeatureFlagsKindMeta, FeatureFlagsMeta, FeatureFlagsMetaDetails, FeatureFlagsOutput,
    FeatureFlagsOutputInput, build_feature_flags_output, feature_flags_meta, reported_sdk_name,
    serialize_feature_flags_json_output,
};
pub use finding_contract::{
    ACTIONS_AUTO_FIXABLE_FIELD_DEFINITION, ACTIONS_FIELD_DEFINITION, ARCHITECTURE_DOCS,
    ARCHITECTURE_RESULT_KEYS, CHECK_DOCS, CODECLIMATE_RESULT_CODES, FindingOutputContract,
    architecture_meta, check_meta, finding_output_contract_by_code, finding_output_contracts,
    retain_reported_rules, rule_docs_url,
};
pub use finding_id_query::{FindingIdQuery, FindingIdQueryReason};
pub use fix::{
    FixEditPlan, FixFileEdit, FixJsonOutput, FixJsonOutputInput, FixRecheck, FixReplacement,
    IncompleteAnalysisDiagnostic, build_fix_json_output, count_applied_fixes,
    serialize_fix_json_output,
};
pub use gate_outcomes::{
    GateAdjustment, GateAdjustmentReason, GateFile, GateFileReason, GateName, GateOutcome,
    GateOutcomes, GateStatus, duplication_threshold_outcome, error_severity_count,
    error_severity_outcome, health_findings_outcome, with_gate_outcome_names,
};
pub use generated_files::ReportFindings;
pub use grouped_output::{ResultGroup, health_signal_header_part};
pub use guardrails::{
    BaselineGrowthFile, BaselineGrowthGuardrail, GuardrailSignal, GuardrailsReport,
    MAX_LISTED_BASELINE_KEYS, WeakeningGuardrail,
};
pub use health::{
    HEALTH_SCHEMA_VERSION, HealthJsonOutputInput, HealthOutput, HealthOutputInput,
    HealthReportSection, serialize_health_json_output,
};
pub use health_actions::HealthActionsMeta;
pub use health_change_coupling::{
    ChangeCouplingReport, ChangeCouplingThresholds, HiddenCouplingPair,
};
pub use health_codeclimate::{
    build_health_codeclimate, complexity_check_name, coverage_intelligence_check_name,
    runtime_coverage_check_name,
};
pub use health_coverage::{CoverageInputFormat, CoverageModel};
pub use health_coverage_gaps::{
    CoverageGapSummary, CoverageGaps, MockedSeam, MockedSeamFinding, UntestedExport,
    UntestedExportFinding, UntestedFile, UntestedFileFinding,
};
pub use health_coverage_intelligence::{
    CoverageIntelligenceAction, CoverageIntelligenceConfidence, CoverageIntelligenceEvidence,
    CoverageIntelligenceFinding, CoverageIntelligenceMatchConfidence,
    CoverageIntelligenceRecommendation, CoverageIntelligenceReport,
    CoverageIntelligenceSchemaVersion, CoverageIntelligenceSignal, CoverageIntelligenceSummary,
    CoverageIntelligenceVerdict,
};
pub use health_css::{
    ConsumerKind, CssAnalyticsReport, CssAnalyticsSummary, CssBlockOccurrence, CssCandidateAction,
    CssCandidateActionType, CssDuplicateBlock, CssFileAnalytics, CssNotationConsistency,
    CssNotationCount, CssPropertyLocation, CvaDuplicateVariantBlock, CvaVariantTokenDrift,
    NearDuplicateThemeToken, NearestStylingToken, RawStyleValue, ScopedUnusedClasses,
    StylingAgentDisposition, StylingFinding, StylingFindingConfidence, StylingFindingInternal,
    StylingFindingSeverity, TOKEN_CONSUMER_SAMPLE_CAP, TailwindArbitraryValue,
    TokenConsumerLocation, TokenConsumers, UndefinedKeyframes, UnreferencedCssClass,
    UnreferencedCustomProperty, UnreferencedKeyframes, UnresolvedClassReference, UnusedAtRule,
    UnusedAtRuleKind, UnusedFontFace, UnusedThemeToken,
};
pub use health_diagnostics::{
    FrameworkHealthDetector, FrameworkHealthDetectorStatus, FrameworkHealthDiagnostics,
    HealthTimings,
};
pub use health_findings::{
    HealthActionContext, HealthActionOptions, HealthFinding, HotspotFinding,
    RefactoringTargetFinding, SFC_TEMPLATE_SUPPRESS_COMMENT, build_health_finding_actions,
};
pub use health_function_rows::{function_rows, json_function_rows, same_function};
pub use health_grouped::{
    GroupTrendStatus, HealthGroup, HealthGrouping, group_score_delta_label,
    health_groups_in_display_order,
};
pub use health_groups_markdown::build_health_groups_markdown;
pub use health_inline_thresholds::{
    InlineThresholdOverrideState, InlineThresholdProblemKind, InvalidThresholdOverrideFinding,
};
pub use health_mutation::{
    HealthFindingMutation, HealthMutationStaleFile, HealthMutationStaleReason, HealthMutationState,
    HealthMutationSummary,
};
pub use health_report::{CrapUnmatchedFunction, CrapUnmatchedReason, HealthReport, HealthSection};
pub use health_runtime_coverage::{
    OPTIMIZATION_TARGET_UNMATCHED_WARNING, RUNTIME_STALE_AFTER_DAYS, RuntimeCoverageAction,
    RuntimeCoverageBlastRadiusEntry, RuntimeCoverageCapturePolicy, RuntimeCoverageCaptureQuality,
    RuntimeCoverageCloudContext, RuntimeCoverageConfidence, RuntimeCoverageConfidenceCap,
    RuntimeCoverageCostBasis, RuntimeCoverageDataSource, RuntimeCoverageDiscriminators,
    RuntimeCoverageEvidence, RuntimeCoverageFinding, RuntimeCoverageHotPath,
    RuntimeCoverageImportanceEntry, RuntimeCoverageMessage, RuntimeCoverageOptimizationTarget,
    RuntimeCoverageProvenance, RuntimeCoverageReport, RuntimeCoverageReportVerdict,
    RuntimeCoverageRiskBand, RuntimeCoverageSchemaVersion, RuntimeCoverageSignal,
    RuntimeCoverageSummary, RuntimeCoverageVerdict, RuntimeCoverageWatermark,
};
pub use health_scores::{
    COGNITIVE_EXTRACTION_THRESHOLD, ClockProvenance, ClockSource, ComplexityViolation,
    ComponentRollup, ContributorEntry, ContributorIdentifierFormat, CoverageSource,
    CoverageSourceConsistency, CoverageTier, DEFAULT_COGNITIVE_CRITICAL, DEFAULT_COGNITIVE_HIGH,
    DEFAULT_CYCLOMATIC_CRITICAL, DEFAULT_CYCLOMATIC_HIGH, ExceededThreshold,
    FILE_LINES_FINDING_NAME, FileHealthScore, FileScoreCrapSignal, FindingSeverity,
    HEALTH_SCORE_FORMULA_VERSION, HOTSPOT_SCORE_THRESHOLD, HealthConfiguredThresholds,
    HealthEffectiveThresholds, HealthScore, HealthScorePenalties, HealthSummary, HotspotEntry,
    HotspotSummary, LargeFunctionEntry, MI_DENSITY_MIN_LINES, OwnershipMetrics, OwnershipState,
    ReactHookProfile, STYLING_HEALTH_FORMULA_VERSION, StylingHealth, StylingHealthConfidence,
    StylingHealthPenalties, ThresholdOverrideDimension, ThresholdOverrideMetrics,
    ThresholdOverrideState, ThresholdOverrideStatus, ThresholdSource, compute_finding_severity,
    file_score_crap_signal, letter_grade, summarize_coverage_source_consistency,
};
pub use health_shallow_directories::{
    ShallowDirectoriesReport, ShallowDirectoryAction, ShallowDirectoryActionType,
    ShallowDirectoryFinding, ShallowDirectoryItem, ShallowDirectoryItemKind,
};
pub use health_targets::{
    CloneSiblingEvidence, CoChangePartnerEvidence, Confidence, ContributingFactor,
    DirectCallerEvidence, DirectCallerSymbolEvidence, EffortEstimate, EvidenceFunction,
    RecommendationCategory, RefactoringTarget, TargetEvidence, TargetThresholds,
};
pub use health_trends::{
    HealthTrend, TrendCount, TrendDirection, TrendMetric, TrendPoint, health_score_comparison_note,
};
pub use health_vital_signs::{
    CyclomaticPopulation, CyclomaticUnitPopulation, GroupSnapshot, RenderFanInTopComponent,
    RiskProfile, SNAPSHOT_SCHEMA_VERSION, SnapshotGrouping, VitalSigns, VitalSignsCounts,
    VitalSignsSnapshot,
};
pub use impact::{
    ContainmentEvent, CrossRepoImpactReport, CrossRepoImpactSchemaVersion, CrossRepoProjectEntry,
    CrossRepoTotals, EnabledSource, GateRunCounts, ImpactCounts, ImpactDefaultState,
    ImpactMutationAction, ImpactMutationOutput, ImpactMutationSchemaVersion, ImpactReport,
    ImpactReportSchemaVersion, ImpactResetScope, ImpactTrendDirection, ResolutionEvent,
    TrendSummary, serialize_cross_repo_impact_json_output, serialize_impact_json_output,
    serialize_impact_mutation_json_output,
};
pub use inspect_envelopes::{
    ExplainExampleFile, ExplainOutput, InspectCloudCaller, InspectCloudErrors,
    InspectCloudEvidence, InspectCloudFunction, InspectCloudMatch, InspectCloudStatus,
    InspectCloudSummary, InspectCloudUnpairedFunction, InspectEvidence, InspectEvidenceScope,
    InspectEvidenceSection, InspectFileIdentity, InspectIdentity, InspectOutput,
    InspectSectionStatus, InspectSymbolIdentity, InspectTargetDescriptor,
    serialize_explain_json_output, serialize_inspect_json_output,
};
pub use json_output::{CheckJsonExtraOutputs, CheckJsonPayloadInput, serialize_check_json_payload};
pub use json_paths::{decode_sarif_uri, encode_sarif_uri, normalize_uri, strip_root_prefix};
pub use lean_pass::{LEAN_TABLE_CAP, apply_lean_profile};
pub use lean_profile::{
    LEAN_PROFILE, LEAN_PROFILE_KINDS, LeanDiagnosticGroup, LeanMeta, LeanOutput, LeanOutputKind,
    LeanProfile, LeanSharedActionText,
};
pub use list_envelopes::{
    BoundariesListLogicalGroup, BoundariesListRule, BoundariesListZone, BoundariesListing,
    ListBoundariesOutput, ListEntryPointOutput, ListOutput, ListPluginOutput, WorkspaceInfo,
    WorkspacesOutput, serialize_list_boundaries_json_output, serialize_list_workspaces_json_output,
};
pub use list_output::{
    ListJsonEnvelope, ListJsonOutputInput, build_list_json_output, serialize_list_json_output,
};
pub use markdown_output::{
    ComplexityListing, build_approved_rule_changes_markdown, build_diff_risk_markdown,
    build_duplication_markdown, build_grouped_markdown, build_health_markdown, build_markdown,
    build_walkthrough_markdown,
};
pub use markdown_prose::{
    markdown_code_span, markdown_table_code_span, markdown_table_prose, markdown_table_text,
    unwrap_code_spans,
};
pub use mutation::{
    DUPLICATE_TEST_IDS_CODE, IGNORED_STATIC_REASON, INTERRUPTED_REASON, MUTANT_TIME_CAP_REASON,
    MUTATION_ID_EPOCH, MUTATION_INSPECT_SCHEMA_VERSION, MUTATION_KEEP_REASONS,
    MUTATION_PLAN_SCHEMA_VERSION, MUTATION_SCHEMA_VERSION, MUTATION_TASKS_SCHEMA_VERSION,
    MutantAttempt, MutantChange, MutantEquivalenceHint, MutantFailureKind, MutantLocation,
    MutantResult, MutantStatus, MutantTestReach, MutantTimeoutCause, MutationBaselineFailure,
    MutationCacheOutput, MutationCompare, MutationCompareChange, MutationCompareMutant,
    MutationCompletion, MutationCompletionStatus, MutationFunctionResult, MutationGateMeasurements,
    MutationIncompleteReason, MutationInspectCode, MutationInspectOutput,
    MutationInspectSchemaVersion, MutationInspectStatus, MutationKeptByOutput, MutationKillMatrix,
    MutationKillMatrixStatus, MutationKillMatrixTarget, MutationKillMatrixTargetMode,
    MutationKillMatrixTargetStatus, MutationPlanCountsOutput, MutationPlanDisposition,
    MutationPlanFile, MutationPlanMutant, MutationPlanOutput, MutationPlanRunner,
    MutationPlanSchemaVersion, MutationReachAudit, MutationReachSelectionMode,
    MutationReachSelectionOutput, MutationReachSelectionSource, MutationReachViolation,
    MutationRecheck, MutationRecheckMutant, MutationRecheckOutcome, MutationReport,
    MutationResumeOutput, MutationRetryScopeOutput, MutationRunFinding, MutationRunnerOutput,
    MutationRuntimeOutput, MutationSchemaVersion, MutationScopeKind, MutationScopeOutput,
    MutationSkippedFile, MutationSourceKey, MutationStaleReason, MutationStatusCounts,
    MutationSummary, MutationTargetOnlyKill, MutationTask, MutationTaskCoveringFile,
    MutationTasksOutput, MutationTasksSchemaVersion, MutationTasksScope, MutationTasksSummary,
    MutationTestKillRow, MutationTestRunFactsOutput, MutationTimings, MutationTypecheckOutput,
    MutationTypecheckSkip, MutationTypecheckSkipReason, MutationUnmatchedPath,
    MutationUnplannedEdge, MutationVerdict, MutationVerdictInput, MutationVerdictJoin,
    MutationVerdictKind, MutationVerdictSchemaVersion, MutationWorkerChecks, MutationWorkerModeUse,
    MutationWorkerModes, MutationWorktreeCheck, NO_PASSING_TEST_REASON, SAMPLED_OUT_REASON,
    SKIPPED_TESTS_CODE, TIME_BUDGET_REASON, UNPROVEN_KILL_CODE, UNRELIABLE_BASELINE_CODE,
    mutation_run_has_no_result, serialize_mutation_inspect_json_output,
    serialize_mutation_json_output, serialize_mutation_plan_json_output,
    serialize_mutation_tasks_json_output,
};
pub use mutation_cause::{
    MutantCause, MutantCauseKind, MutantCauseWanted, MutationSurvivorCausesOutput,
};
pub use mutation_ci::{
    MUTATION_MESSAGE_MAX_CHARS, MUTATION_NO_COVERAGE_ITEMS, MUTATION_SECTION_MAX_CHARS,
    MUTATION_SURVIVED_RULE, MutationCiLocation, MutationCiState, MutationCiView, MutationHeading,
    MutationNotRunReason, MutationRunNotice, mutation_decision_row, mutation_run_notice,
    mutation_scope_was_empty, mutation_survivor_fingerprint, render_mutation_section,
    survived_description,
};
pub use mutation_replay::{
    MutantWitness, MutationNotReplayable, MutationRecordMode, MutationRecordedFunction,
    MutationRecordingOutput, MutationReplayCall, MutationReplayInput, MutationReplayInputSource,
    MutationReplayOutcome, MutationReplayOutput, MutationReplaySide, MutationReplayVerdict,
    MutationTaskWitness, MutationWitnessSide,
};
pub use mutation_revert::{
    MutationDivergence, MutationRevertCounts, MutationRevertOutcome, MutationRevertReplay,
    MutationRevertSkipOutput, MutationRevertedChange, MutationRevertedChanges,
    REVERTED_CHANGE_OPERATOR, is_reverted_change,
};
pub use mutation_sarif::{MutationSarifInput, MutationSarifSurvivor, mutation_sarif_document};
pub use mutation_skipped::{
    MutationPlanSkipped, MutationSkipReason, MutationSkippedByReason, MutationSkippedLocation,
};
pub use next_steps::{
    AuditNextStepsInput, BaselineRecheckInput, CombinedNextStepsInput, CombinedNextStepsInputFlags,
    DeadCodeNextStepsInput, DeadCodeNextStepsInputFlags, DuplicationNextStepsInput,
    HealthNextStepsInput, HealthNextStepsInputFlags, ImpactDigestCounts, TraceUnusedExportInput,
    build_audit_next_steps, build_audit_next_steps_input, build_combined_next_steps,
    build_dead_code_next_steps, build_duplication_next_steps, build_health_next_steps,
    build_health_next_steps_input, impact_digest_summary, trace_unused_export_input,
};
pub use package_baselines::PackageBaselineStatus;
pub use pr_comment_envelope::{PrCommentEnvelope, PrCommentTruncation};
pub use pr_comment_post_plan::{
    ExistingPrComment, PrCommentPostAction, PrCommentPostPlan, PrCommentPostPlanInput,
    PrCommentPostSkipReason, plan_pr_comment_post,
};
pub use pr_decision::{
    PR_DECISION_SCHEMA, PrDecisionAnnotation, PrDecisionAnnotationLevel, PrDecisionConclusion,
    PrDecisionDetails, PrDecisionGate, PrDecisionSurface,
};
pub use pr_details::{PR_DETAILS_SCHEMA, PrDetailsArtifact, PrDetailsRow, PrDetailsSection};
pub use pr_status::{PrStatusContext, PrStatusMode, pr_status_contexts_with_mode};
pub use pr_summary::PrCommentLayout;
pub use programmatic_error::ProgrammaticError;
pub use report_contract::{
    COVERAGE_ANALYZE_DOCS, COVERAGE_SETUP_DOCS, DUPLICATION_DOCS, HEALTH_DOCS, SecurityRuleMeta,
    coverage_analyze_meta, coverage_setup_meta, duplication_meta, health_meta, security_meta,
};
pub use request_outcomes::{RequestName, RequestOutcome, RequestOutcomes, RequestStatus};
pub use resolved_run_view::{
    AnalysesView, AnalysisView, EnvView, RESOLVED_RUN_VIEW_SCHEMA_VERSION, ResolvedRuleView,
    ResolvedRunKind, ResolvedRunView, RuleSeverityExceptionView, RunSettingsView, SelectionView,
};
pub use review_envelopes::{
    GitHubReviewComment, GitHubReviewSide, GitLabReviewComment, GitLabReviewPosition,
    GitLabReviewPositionType, MARKER_REGEX_V4, REVIEW_ID_MARKER_PREFIX, ReviewCheckConclusion,
    ReviewComment, ReviewEnvelopeEvent, ReviewEnvelopeMeta, ReviewEnvelopeOutput,
    ReviewEnvelopeSchema, ReviewEnvelopeSummary, ReviewEnvelopeWireOutput, ReviewId,
    ReviewProvider, ReviewReconcileOutput, ReviewReconcileSchema, body_matches_review_id, is_false,
    parse_review_id_marker, review_id_marker, serialize_review_envelope_json_output,
    serialize_review_reconcile_json_output, serialize_scoped_review_envelope_json_output,
    validate_review_body_scope,
};
pub use root_envelopes::{
    AUDIT_SCHEMA_VERSION, AuditCommand, AuditOutput, COMBINED_SCHEMA_VERSION, CombinedMeta,
    CombinedOutput, FallowOutput, SkipReasonName, SkippedAnalysis, SkippedAnalysisName,
    attach_telemetry_meta, insert_section_schema_version, render_model,
    serialize_audit_json_output, serialize_combined_json_output, serialize_named_json_output,
};
pub use sarif::{
    GHAS_SARIF_FINGERPRINT_KEY, SARIF_CATEGORY_AUDIT_DEAD_CODE, SARIF_CATEGORY_AUDIT_DIFF_RISK,
    SARIF_CATEGORY_AUDIT_DUPLICATION, SARIF_CATEGORY_AUDIT_HEALTH, SARIF_CATEGORY_DEAD_CODE,
    SARIF_CATEGORY_DUPLICATION, SARIF_CATEGORY_HEALTH, SARIF_CATEGORY_MUTATION,
    SARIF_FINDING_ID_KEY, SARIF_FINGERPRINT_KEY, SarifDocumentInput, SarifFindingFields,
    SarifFindingInput, SarifRelatedLocation, SarifResultInput, SarifRuleInput,
    SarifSourceSnippetCache, append_sarif_findings, build_sarif_document, build_sarif_result,
    build_sarif_rule, ensure_unique_result_fingerprints, extend_sarif_runs_with_category,
    sarif_finding_fingerprint,
};
pub use sarif_document::{SarifDocument, SarifResultSink};
pub use saved_health::health_report_from_saved_value;
pub use security::{
    SECURITY_SCHEMA_VERSION, SecurityBlindSpotFile, SecurityBlindSpotGroup,
    SecurityBlindSpotsOutput, SecurityBlindSpotsSchemaVersion, SecurityBlindSpotsSummary,
    SecurityGate, SecurityGateVerdict, SecurityOutput, SecurityOutputConfig,
    SecurityOutputRulesConfig, SecurityReachabilityCounts, SecurityRuleSeverityConfig,
    SecurityRuntimeStateCounts, SecuritySchemaVersion, SecuritySeverityCounts, SecuritySummary,
    SecuritySummaryOutput, SecuritySurvivor, SecuritySurvivorsOutput,
    SecuritySurvivorsSchemaVersion, SecuritySurvivorsSummary, SecurityUnresolvedCalleeDiagnostics,
    SecurityUnresolvedCalleeReasonCount, SecurityUnresolvedCalleeSample,
    SecurityUnresolvedCalleeTopFile, SecurityVerifierVerdict, SecurityVerifierVerdictStatus,
    security_omission_notice, serialize_security_blind_spots_json_output,
    serialize_security_json_output, serialize_security_summary_json_output,
    serialize_security_survivors_json_output, validate_saved_security_envelope,
};
pub use security_output::SecurityGateMode;
pub use similar_code::{
    SIMILAR_CODE_CACHE_CLEAR_SCHEMA_VERSION, SIMILAR_CODE_INSPECT_SCHEMA_VERSION,
    SIMILAR_CODE_REVIEW_SCHEMA_VERSION, SIMILAR_CODE_SCHEMA_VERSION,
    SIMILAR_CODE_STATUS_SCHEMA_VERSION, SimilarCodeAction, SimilarCodeActionType,
    SimilarCodeCacheClearOutput, SimilarCodeCacheClearSchemaVersion, SimilarCodeCacheStatus,
    SimilarCodeCacheSummary, SimilarCodeCandidate, SimilarCodeCandidateSnapshot,
    SimilarCodeCompletion, SimilarCodeCompletionStatus, SimilarCodeDiagnostic,
    SimilarCodeDiagnosticDomain, SimilarCodeDomainOutcome, SimilarCodeEnrichmentAvailability,
    SimilarCodeEnrichmentState, SimilarCodeGeneration, SimilarCodeGenerationParameters,
    SimilarCodeInspectOutput, SimilarCodeInspectPacket, SimilarCodeInspectSchemaVersion,
    SimilarCodeLimits, SimilarCodeLocation, SimilarCodeModelProvenance, SimilarCodeNamedReference,
    SimilarCodeOutput, SimilarCodePhase, SimilarCodePhaseCompletion, SimilarCodePhaseStatus,
    SimilarCodeProvider, SimilarCodeProviderProvenance, SimilarCodeReviewOutput,
    SimilarCodeReviewProvenance, SimilarCodeReviewSchemaVersion, SimilarCodeReviewedCandidate,
    SimilarCodeSchemaVersion, SimilarCodeScopeProvenance, SimilarCodeSideEffectHint,
    SimilarCodeSideEvidence, SimilarCodeSimilarityBand, SimilarCodeSkip, SimilarCodeSkipReason,
    SimilarCodeStatusOutput, SimilarCodeStatusSchemaVersion, SimilarCodeVerdict,
    SimilarCodeVerdictInput, SimilarCodeVerdictMatch, SimilarCodeVerdictSchemaVersion,
    SimilarCodeVerdictValidationError, SimilarCodeVerificationStatus,
    serialize_similar_code_cache_clear_json_output, serialize_similar_code_inspect_json_output,
    serialize_similar_code_json_output, serialize_similar_code_review_json_output,
    serialize_similar_code_status_json_output,
};
pub use similar_code_runtime::{
    SimilarCodeRuntimeCheck, SimilarCodeRuntimeCheckParameters, SimilarCodeRuntimeCheckStatus,
    SimilarCodeRuntimeSide,
};
pub use suppressions::{
    SuppressionInventoryEntry, SuppressionInventoryFile, SuppressionInventoryLevel,
    SuppressionInventoryOrigin, SuppressionInventoryOutput, SuppressionInventoryOutputInput,
    SuppressionInventorySchemaVersion, SuppressionInventorySummary, SuppressionKindCount,
    build_suppression_inventory_output, serialize_suppression_inventory_json_output,
};
pub use threshold_override_output::{
    push_inline_threshold_compact, write_threshold_override_markdown,
};
pub use trace_envelopes::{
    SymbolReport, serialize_trace_error_json_output, serialize_trace_json_output,
};
pub use type_aware_envelopes::{
    TYPE_AWARE_STATUS_SCHEMA_VERSION, TypeAwareStatusOutput,
    serialize_type_aware_status_json_output,
};
pub use unified_diff::{DiffEvent, DiffFileHeader, UnifiedDiffEvents, unified_diff_events};
pub use verdict_facts::{
    BaselineVerdict, EmptyScope, GateVerdict, GateVerdictFile, RequestVerdict,
    gate_adjustment_text, gate_number_text, read_baseline_verdict, read_gate_adjustment,
    read_gate_verdicts, read_request_verdicts,
};
pub use walkthrough_render::{
    MAX_CONTRACT_MEMBERS, WalkthroughAccounting, cap_member_list, cap_names, clean_decision_fact,
    decisions_outside_units, visible_stage_units,
};

mod workflow_paths;
pub use workflow_paths::{
    MissedWorkflowFileOutput, SkippedWorkflowFilterOutput, WorkflowFilterSkipReason,
    WorkflowPathGapOutput, WorkflowPathsListing,
};

/// Shared-state inventory rendering and saved contract validation.
pub mod shared_state;

/// Wire contracts for the runtime coverage extension.
pub mod runtime_coverage_wire;
