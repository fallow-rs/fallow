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
 * (`CheckOutput`, `DupesOutput`, `CombinedOutput`).
 */

// Bare-name backwards-compat aliases (`UnusedExport`, `CloneGroup`, ...) and
// per-alias rationale live in the generated `output-contract.d.ts` under the
// `// Backwards-compat aliases` section. They are sourced from the same
// `export type { ... }` block below so the published `fallow/types` subpath
// Legacy output aliases remain supported throughout v3. Removing them requires
// an explicit deprecation period and a future major release. Policy:
// `docs/backwards-compatibility.md`.
export type {
  AddToConfigAction,
  AttributedCloneGroup,
  AttributedCloneGroupFinding,
  AuditGate,
  AuditOutput,
  AuditVerdict,
  AuditWorsened,
  BoundaryViolation,
  BoundaryViolationFinding,
  CheckOutput,
  CheckSummary,
  CircularDependency,
  CircularDependencyFinding,
  CloneFamily,
  CloneFamilyAction,
  CloneFamilyFinding,
  CloneGroup,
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
  DuplicateExport,
  DuplicateExportFinding,
  DuplicateLocation,
  DupesOutput,
  DupesReportPayload,
  DuplicationReport,
  DuplicationStats,
  EmptyCatalogGroup,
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
  IssueAction,
  MisconfiguredDependencyOverride,
  MisconfiguredDependencyOverrideFinding,
  PrivateTypeLeak,
  PrivateTypeLeakFinding,
  RefactoringSuggestion,
  RefactoringTargetFinding,
  SecurityFinding,
  SecurityFindingKind,
  SecurityReachability,
  StaleSuppression,
  SuppressFileAction,
  SuppressLineAction,
  TestOnlyDependency,
  TestOnlyDependencyFinding,
  TraceHop,
  TraceHopRole,
  TypeOnlyDependency,
  TypeOnlyDependencyFinding,
  UnlistedDependency,
  UnlistedDependencyFinding,
  UnresolvedCatalogReference,
  UnresolvedCatalogReferenceFinding,
  UnresolvedImport,
  UnresolvedImportFinding,
  UnusedCatalogEntry,
  UnusedCatalogEntryFinding,
  UnusedClassMemberFinding,
  UnusedDependency,
  UnusedDependencyFinding,
  UnusedDependencyOverride,
  UnusedDependencyOverrideFinding,
  UnusedDevDependencyFinding,
  UnusedEnumMemberFinding,
  UnusedExport,
  UnusedExportFinding,
  UnusedFile,
  UnusedFileFinding,
  UnusedMember,
  UnusedOptionalDependencyFinding,
  UnusedTypeFinding,
  WorkspaceInfo,
  WorkspacesOutput,
} from "./generated/output-contract.js";

import type { CombinedOutput, FallowOutput } from "./generated/output-contract.js";

export type {
  CheckResult as FallowCheckResult,
  CombinedResult as FallowCombinedResult,
  DupesResult as FallowDupesResult,
  HealthReport,
  HealthOutput,
  SecurityOutput,
} from "./report.js";
export type FallowAnalysisScope = Pick<CombinedOutput, "request_outcomes" | "package_baselines">;
export type FallowInspectResult = Extract<FallowOutput, { kind: "inspect_target" }>;

export type {
  DiagnosticSeveritySetting,
  DuplicationMode,
  IssueTypeConfig,
  TraceLevel,
} from "./settings.js";
export type { IssueCategory } from "./labels.js";
export { ISSUE_CATEGORY_LABELS } from "./labels.js";
export type { FallowFixResult, FixAction } from "./fix-types.js";
export type {
  LicenseActionResult,
  LicenseKind,
  LicenseParseResult,
  LicenseState,
  LicenseStatusJson,
} from "./license-types.js";
