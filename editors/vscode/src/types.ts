/**
 * Public type surface for the extension. Re-exports schema-derived types from
 * `./generated/output-contract.js` plus hand-written types from `./settings`,
 * `./labels`, and `./fix-types`.
 *
 * Schema-derived contract types are generated from `docs/output-schema.json`
 * by `scripts/codegen-contracts.mjs`. Edit the schema (and the upstream Rust
 * struct), regenerate, commit. See the banner of
 * `src/generated/output-contract.d.ts` for the full recipe.
 *
 * The `Fallow*Result` aliases below preserve the historical names used by
 * existing consumers. New code should prefer the schema-derived names
 * (`CheckOutput`, `DuplicationOutput`, `CombinedOutput`).
 */

export type {
  AddToConfigAction,
  AttributedCloneGroupFinding,
  AuditGate,
  AuditOutput,
  AuditVerdict,
  AuditWorsened,
  BoundaryViolationFinding,
  CheckOutput,
  CheckSummary,
  CircularDependencyFinding,
  CloneFamilyAction,
  CloneFamilyFinding,
  CloneGroupAction,
  CloneGroupFinding,
  CloneInstance,
  CombinedOutput,
  ComplexityContribution,
  ComplexityContributionKind,
  CoverageAnalyzeOutput,
  RuntimeCoverageReport,
  RuntimeCoverageHotPath,
  RuntimeCoverageFinding,
  RuntimeCoverageVerdict,
  RuntimeCoverageConfidence,
  RuntimeCoverageWatermark,
  DuplicateExportFinding,
  DuplicateLocation,
  DuplicationOutput,
  DuplicationReportPayload,
  DuplicationStats,
  EmptyCatalogGroupFinding,
  EntryPoints,
  FindingSeverity,
  FixAction as SuggestionFixAction,
  FallowOutput,
  HealthFinding,
  HealthScore,
  HealthScorePenalties,
  HotspotFinding,
  ImportSite,
  FindingAction,
  MisconfiguredDependencyOverrideFinding,
  PrivateTypeLeakFinding,
  RefactoringSuggestion,
  RefactoringTargetFinding,
  SecurityFinding,
  SecurityFindingKind,
  SecurityReachability,
  StaleSuppression,
  SuppressFileAction,
  SuppressLineAction,
  TestOnlyDependencyFinding,
  TraceHop,
  TraceHopRole,
  TypeOnlyDependencyFinding,
  UnlistedDependencyFinding,
  UnresolvedCatalogReferenceFinding,
  UnresolvedImportFinding,
  UnusedCatalogEntryFinding,
  UnusedClassMemberFinding,
  UnusedDependencyFinding,
  UnusedDependencyOverrideFinding,
  UnusedDevDependencyFinding,
  UnusedEnumMemberFinding,
  UnusedExportFinding,
  UnusedFileFinding,
  UnusedOptionalDependencyFinding,
  UnusedTypeFinding,
  WorkspaceInfo,
  WorkspacesOutput,
} from "./generated/output-contract.js";

import type { CombinedOutput, FallowOutput } from "./generated/output-contract.js";

export type {
  CheckResult as FallowCheckResult,
  CombinedResult as FallowCombinedResult,
  DuplicationResult as FallowDuplicationResult,
  HealthReport,
  HealthOutput,
  SecurityOutput,
} from "./report.js";
export type FallowAnalysisScope = Pick<CombinedOutput, "request_outcomes" | "package_baselines">;
export type FallowInspectResult = Extract<FallowOutput, { kind: "inspect-target" }>;

export type {
  DiagnosticSeveritySetting,
  DuplicationMode,
  RuleConfig,
  TraceLevel,
} from "./settings.js";
export type { FindingCategory } from "./labels.js";
export { FINDING_CATEGORY_LABELS } from "./labels.js";
export type { FallowFixResult, FixAction } from "./fix-types.js";
export type {
  LicenseActionResult,
  LicenseKind,
  LicenseParseResult,
  LicenseState,
  LicenseStatusJson,
} from "./license-types.js";
