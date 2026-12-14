export interface AnalysisOptions {
  root?: string;
  configPath?: string;
  allowRemoteExtends?: boolean;
  noCache?: boolean;
  threads?: number;
  diffFile?: string;
  production?: boolean;
  changedSince?: string;
  workspace?: string[];
  changedWorkspaces?: string;
  explain?: boolean;
}

export interface TypeAwareAnalysisOptions extends AnalysisOptions {
  typeAware?: TypeAwareOptions;
}

export interface TypeAwareOptions {
  /**
   * `true` runs type-aware analysis. `false` keeps the call syntactic, also
   * when `typeAware.enabled` or `FALLOW_TYPE_AWARE` turns it on. When unset
   * and one of these turns it on, the call rejects with
   * `FALLOW_TYPE_AWARE_CONFIG_UNSUPPORTED`.
   */
  enabled?: boolean;
  projects?: string[];
  require?: 'best-effort' | 'complete';
}

export interface DeadCodeOptions extends TypeAwareAnalysisOptions {
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  unusedFiles?: boolean;
  unusedExports?: boolean;
  /** Packages that the project does not use. */
  unusedDeps?: boolean;
  /** Type-only and test-only dependencies and dev dependencies used in production. */
  misplacedDeps?: boolean;
  unusedTypes?: boolean;
  privateTypeLeaks?: boolean;
  deprecatedExportsInUse?: boolean;
  unusedEnumMembers?: boolean;
  unusedClassMembers?: boolean;
  unusedNamespaceMembers?: boolean;
  unusedProtectedClassMembers?: boolean;
  namespaceEscapes?: boolean;
  testOnlyExports?: boolean;
  lowSignalTests?: boolean;
  unusedStoreMembers?: boolean;
  unprovidedInjects?: boolean;
  unrenderedComponents?: boolean;
  unusedComponentProps?: boolean;
  /** Review locally read optional props absent from inspected callers. Defaults to off. */
  absentComponentProps?: boolean;
  /** Review parameters that each visible call passes in one way. Defaults to off. */
  constantParameters?: boolean;
  unusedComponentEmits?: boolean;
  unusedComponentInputs?: boolean;
  unusedComponentOutputs?: boolean;
  unusedSvelteEvents?: boolean;
  unusedEffectLayers?: boolean;
  unusedTaggedErrors?: boolean;
  unproducedCatchTags?: boolean;
  unusedServerActions?: boolean;
  unusedLoadDataKeys?: boolean;
  unresolvedImports?: boolean;
  unlistedDeps?: boolean;
  unlistedBinaries?: boolean;
  duplicateExports?: boolean;
  duplicateExportAliases?: boolean;
  circularDeps?: boolean;
  reExportCycles?: boolean;
  packageCycles?: boolean;
  boundaryViolations?: boolean;
  policyViolations?: boolean;
  staleSuppressions?: boolean;
  unusedCatalogEntries?: boolean;
  emptyCatalogGroups?: boolean;
  unresolvedCatalogReferences?: boolean;
  unusedDependencyOverrides?: boolean;
  misconfiguredDependencyOverrides?: boolean;
  files?: string[];
  includeEntryExports?: boolean;
  showCascade?: boolean;
  findingIds?: string[];
}

/**
 * Options for `detectArchitecture`. No selector reports every kind; each
 * selector keeps one kind, as `fallow architecture --cycles`, `--boundaries`
 * and `--policy` do.
 */
export interface ArchitectureOptions extends AnalysisOptions {
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  /** Report only import cycles: circular dependencies, re-export cycles and package cycles. */
  cycles?: boolean;
  /** Report only boundary violations, boundary coverage and forbidden calls. */
  boundaries?: boolean;
  /** Report only rule-pack policy violations. */
  policy?: boolean;
  files?: string[];
}

export type DuplicationMode = 'exact' | 'structural' | 'loose' | 'strict' | 'mild' | 'weak' | 'semantic';

export interface DuplicationOptions extends AnalysisOptions {
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  mode?: DuplicationMode;
  near?: boolean;
  minTokens?: number;
  minLines?: number;
  threshold?: number;
  skipLocal?: boolean;
  /**
   * Omit clone instances whose path is a symlink or lies under a symlinked
   * directory. Omit it to use the project config.
   */
  ignoreSymlinks?: boolean;
  crossLanguage?: boolean;
  ignoreImports?: boolean;
  top?: number;
}

export interface SimilarCodeOptions extends AnalysisOptions {
  /** Cosine candidate cutoff from 0 through 1, not a probability. */
  threshold?: number;
  minLines?: number;
  top?: number;
  files?: string[];
}

export interface FeatureFlagsOptions extends AnalysisOptions {
  top?: number;
}

export interface FeatureFlagFinding {
  flag_name: string;
  kind: string;
  confidence: string;
  path: string;
  line: number;
  col: number;
  [key: string]: unknown;
}

export interface FeatureFlagsReport {
  exit_code: number;
  kind: 'feature-flags';
  schema_version: number;
  version: string;
  elapsed_ms: number;
  feature_flags: FeatureFlagFinding[];
  total_flags: number;
  _meta?: Record<string, unknown>;
}

export type ComplexitySort = 'cyclomatic' | 'cognitive' | 'lines' | 'severity';
export type OwnershipEmailMode = 'raw' | 'handle' | 'anonymized' | 'hash';
export type TargetEffort = 'low' | 'medium' | 'high';

export interface ComplexityOptions extends TypeAwareAnalysisOptions {
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  maxCyclomatic?: number;
  maxCognitive?: number;
  maxCrap?: number;
  maxFileLines?: number;
  top?: number;
  sort?: ComplexitySort;
  complexityBreakdown?: boolean;
  complexity?: boolean;
  fileScores?: boolean;
  coverageGaps?: boolean;
  hotspots?: boolean;
  ownership?: boolean;
  ownershipEmails?: OwnershipEmailMode;
  targets?: boolean;
  css?: boolean;
  cssDeep?: boolean;
  effort?: TargetEffort;
  score?: boolean;
  since?: string;
  minCommits?: number;
  coverage?: string;
  coverageRoot?: string;
}

export interface AnalysisAction {
  type?: string;
  auto_fixable?: boolean;
  description?: string;
  comment?: string;
  note?: string;
  [key: string]: unknown;
}

export interface DeadCodeSummary {
  absent_component_props: number;
  constant_parameters?: number;
  total_issues: number;
  unused_files: number;
  unused_exports: number;
  unused_types: number;
  private_type_leaks: number;
  deprecated_exports_in_use: number;
  unused_dependencies: number;
  unused_enum_members: number;
  unused_class_members: number;
  unresolved_imports: number;
  unlisted_dependencies: number;
  duplicate_exports: number;
  type_only_dependencies: number;
  test_only_dependencies: number;
  dev_dependencies_in_production: number;
  circular_dependencies: number;
  boundary_violations: number;
  stale_suppressions: number;
}

export interface EntryPointSummary {
  total: number;
  sources: Record<string, number>;
}

export interface UnusedFileFinding {
  path: string;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface UnusedExportFinding {
  path: string;
  export_name: string;
  line: number;
  col: number;
  deprecated?: boolean;
  deprecated_reason?: string;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface PrivateTypeLeakFinding {
  path: string;
  export_name: string;
  type_name: string;
  line: number;
  col: number;
  span_start?: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface DeprecatedExportConsumer {
  path: string;
  line: number;
  col: number;
  kind: string;
  [key: string]: unknown;
}

export interface DeprecatedExportInUseFinding {
  path: string;
  export_name: string;
  line: number;
  col: number;
  deprecated_reason?: string;
  consumer_count: number;
  consumers: DeprecatedExportConsumer[];
  public_api: boolean;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface UnusedDependencyFinding {
  path: string;
  package_name: string;
  line: number;
  col: number;
  used_in_workspaces?: string[];
  declared_and_imported_in?: string[];
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface UnusedMemberFinding {
  path: string;
  parent_name: string;
  member_name: string;
  line: number;
  col: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface UnresolvedImportFinding {
  path: string;
  specifier: string;
  line: number;
  col: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface UnlistedDependencyFinding {
  package_name: string;
  imported_from: Array<{ path: string; line: number; [key: string]: unknown }>;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface DuplicateExportFinding {
  export_name: string;
  locations: Array<{ path: string; line: number; [key: string]: unknown }>;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface TypeOnlyDependencyFinding {
  path: string;
  package_name: string;
  line: number;
  col: number;
  declared_and_imported_in?: string[];
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface TestOnlyDependencyFinding {
  path: string;
  package_name: string;
  line: number;
  col: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface DevDependencyInProductionFinding {
  path: string;
  package_name: string;
  line: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface CircularDependencyFinding {
  files: string[];
  length: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface BoundaryViolationFinding {
  from_path: string;
  to_path: string;
  line: number;
  col: number;
  from_zone?: string;
  to_zone?: string;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface StaleSuppressionFinding {
  path: string;
  line: number;
  col: number;
  issue_kind?: string;
  evidence?: 'type-aware';
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

/** An optional prop review candidate. Static caller evidence does not prove runtime unreachability. */
export interface AbsentComponentPropFinding {
  path: string;
  component_name: string;
  prop_name: string;
  framework: string;
  line: number;
  col: number;
  has_default: boolean;
  inspected_call_sites: Array<{ path: string; line: number; col: number }>;
  explanation: string;
  finding_id?: string;
  actions: AnalysisAction[];
  effective_severity?: 'warn' | 'error';
}

/** A parameter that each visible call passes in one way. Static call evidence does not prove that no caller outside the project exists. */
export interface ConstantParameterFinding {
  path: string;
  function_name: string;
  parameter_name: string;
  parameter_index: number;
  option_key?: string;
  line: number;
  col: number;
  reason: 'identical-argument' | 'never-passed' | 'unused-default';
  evidence?: 'type-aware';
  value?: { kind: 'boolean' | 'null' | 'undefined' | 'number' | 'string' | 'binding'; text: string };
  optional: boolean;
  has_default: boolean;
  condition_reads: number;
  call_site_count: number;
  inspected_call_sites: Array<{ path: string; line: number; col: number }>;
  explanation: string;
  finding_id?: string;
  actions: AnalysisAction[];
  effective_severity?: 'warn' | 'error';
}

export interface DeadCodeReport {
  exit_code: number;
  schema_version: number;
  version: string;
  elapsed_ms: number;
  total_issues: number;
  /** Placement findings before baselines when unusedDeps is set without misplacedDeps. */
  misplaced_dependencies_hidden?: number;
  summary: DeadCodeSummary;
  absent_component_props?: AbsentComponentPropFinding[];
  constant_parameters?: ConstantParameterFinding[];
  entry_points?: EntryPointSummary;
  unused_files: UnusedFileFinding[];
  unused_exports: UnusedExportFinding[];
  unused_types: UnusedExportFinding[];
  private_type_leaks: PrivateTypeLeakFinding[];
  deprecated_exports_in_use?: DeprecatedExportInUseFinding[];
  unused_dependencies: UnusedDependencyFinding[];
  unused_dev_dependencies: UnusedDependencyFinding[];
  unused_optional_dependencies: UnusedDependencyFinding[];
  unused_enum_members: UnusedMemberFinding[];
  unused_class_members: UnusedMemberFinding[];
  unresolved_imports: UnresolvedImportFinding[];
  unlisted_dependencies: UnlistedDependencyFinding[];
  duplicate_exports: DuplicateExportFinding[];
  type_only_dependencies: TypeOnlyDependencyFinding[];
  test_only_dependencies: TestOnlyDependencyFinding[];
  dev_dependencies_in_production: DevDependencyInProductionFinding[];
  circular_dependencies: CircularDependencyFinding[];
  boundary_violations: BoundaryViolationFinding[];
  stale_suppressions: StaleSuppressionFinding[];
  /** The entries of the loaded baseline and how many matched, when a baseline was loaded. */
  baseline?: { entries: number; matched: number };
  /** This run's view of the loaded baseline, when a baseline was loaded. */
  baseline_staleness?: Record<string, unknown>;
  _meta?: Record<string, unknown>;
}

/**
 * The `detectArchitecture` report: the dead-code body with
 * `kind: 'architecture'` and its own `schema_version`.
 */
export interface ArchitectureReport extends DeadCodeReport {
  kind: 'architecture';
}

export interface CloneInstance {
  file: string;
  start_line: number;
  end_line: number;
  start_col: number;
  end_col: number;
  fragment?: string;
  is_symlink?: boolean;
  [key: string]: unknown;
}

export interface CloneGroup {
  fingerprint: string;
  instances: CloneInstance[];
  token_count: number;
  line_count: number;
  spread: number;
  similarity?: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface DuplicationStats {
  total_files: number;
  files_with_clones: number;
  total_lines: number;
  duplicated_lines: number;
  total_tokens: number;
  duplicated_tokens: number;
  clone_groups: number;
  clone_instances: number;
  duplication_percentage: number;
  clone_groups_ignored?: number;
  near_candidates_skipped?: number;
}

export interface DuplicationReport {
  exit_code: number;
  schema_version: number;
  version: string;
  elapsed_ms: number;
  clone_groups: CloneGroup[];
  near_clone_groups: CloneGroup[];
  clone_families?: Record<string, unknown>[];
  mirrored_directories?: Record<string, unknown>[];
  stats: DuplicationStats;
  /** This run's view of the loaded baseline, when a baseline was loaded. */
  baseline_staleness?: Record<string, unknown>;
  _meta?: Record<string, unknown>;
}

export interface SimilarCodeLocation {
  path: string;
  name: string;
  start_line: number;
  start_column: number;
  end_line: number;
  end_column: number;
  source_sha256: string;
}

export type SimilarCodeProvider = 'official-local-companion';

export interface SimilarCodeProviderProvenance {
  provider: SimilarCodeProvider;
  companion_version: string;
  protocol_version: number;
  source_left_machine: false;
}

export interface SimilarCodeModelProvenance {
  model_id: string;
  revision: string;
  artifact_sha256: string;
  license: string;
  dimensions: number;
}

export interface SimilarCodeGenerationParameters {
  dtype: string;
  pooling: string;
  normalized: boolean;
  batch_size: number;
  max_tokens: number;
  parameter_sha256: string;
}

export interface SimilarCodeScopeProvenance {
  active: boolean;
  paths: string[];
}

export interface SimilarCodeGeneration {
  extraction_semantics_version: number;
  embedding_semantics_version: number;
  provider: SimilarCodeProviderProvenance;
  model: SimilarCodeModelProvenance;
  parameters: SimilarCodeGenerationParameters;
  scope: SimilarCodeScopeProvenance;
  threshold: number;
  min_lines: number;
}

export type SimilarCodeEnrichmentState = 'available' | 'unavailable' | 'not-requested';

export interface SimilarCodeEnrichmentAvailability {
  graph_relationship: SimilarCodeEnrichmentState;
  entry_point_reachability: SimilarCodeEnrichmentState;
  callers: SimilarCodeEnrichmentState;
  callees: SimilarCodeEnrichmentState;
  ownership: SimilarCodeEnrichmentState;
  churn: SimilarCodeEnrichmentState;
  tests: SimilarCodeEnrichmentState;
  deterministic_clone_coverage: SimilarCodeEnrichmentState;
  runtime: SimilarCodeEnrichmentState;
}

export type SimilarCodeActionType = 'inspect' | 'review';

export interface SimilarCodeAction {
  action: SimilarCodeActionType;
  description: string;
  read_only: true;
}

export interface SimilarCodeCandidate {
  candidate_id: string;
  review_key: string;
  left: SimilarCodeLocation;
  right: SimilarCodeLocation;
  similarity: number;
  similarity_band: 'moderate' | 'high' | 'very-high';
  verification_status: 'unverified';
  enrichment: SimilarCodeEnrichmentAvailability;
  actions: SimilarCodeAction[];
}

export type SimilarCodePhase =
  | 'discovery'
  | 'extraction'
  | 'cache'
  | 'embedding'
  | 'validation'
  | 'comparison'
  | 'enrichment';

export type SimilarCodePhaseStatus = 'complete' | 'partial' | 'skipped' | 'timed-out';

export interface SimilarCodePhaseCompletion {
  phase: SimilarCodePhase;
  status: SimilarCodePhaseStatus;
  processed: number;
  total: number | null;
  reason: string | null;
}

export interface SimilarCodeLimits {
  max_files: number;
  max_functions: number;
  max_source_bytes: number;
  max_function_bytes: number;
  max_batch_size: number;
  max_vector_bytes: number;
  max_comparisons: number;
  max_candidates: number;
  max_neighbors_per_function: number;
  timeout_ms: number;
}

export type SimilarCodeSkipReason =
  | 'below-minimum-lines'
  | 'unsupported-function'
  | 'generated-source'
  | 'function-too-large'
  | 'input-limit'
  | 'source-bytes-limit'
  | 'vector-memory-limit'
  | 'comparison-limit'
  | 'candidate-limit'
  | 'neighbor-limit'
  | 'timeout'
  | 'provider-failure'
  | 'token-truncation'
  | 'enrichment-unavailable';

export interface SimilarCodeSkip {
  phase: SimilarCodePhase;
  reason: SimilarCodeSkipReason;
  count: number;
}

export type SimilarCodeCacheStatus = 'disabled' | 'hit' | 'miss' | 'mixed';

export interface SimilarCodeCacheSummary {
  status: SimilarCodeCacheStatus;
  hits: number;
  misses: number;
  writes: number;
  invalid_entries: number;
}

export interface SimilarCodeCompletion {
  status: 'complete' | 'partial';
  phases: SimilarCodePhaseCompletion[];
  limits: SimilarCodeLimits;
  skips: SimilarCodeSkip[];
  cache: SimilarCodeCacheSummary;
  provider_inference_ms: number;
}

export type SimilarCodeDiagnosticDomain =
  | 'workspace'
  | 'extraction'
  | 'provider'
  | 'cache'
  | 'enrichment'
  | 'review';

export interface SimilarCodeDiagnostic {
  domain: SimilarCodeDiagnosticDomain;
  code: string;
  message: string;
  path: string | null;
}

export interface SimilarCodeReport {
  exit_code: number;
  kind: 'similar-code';
  schema_version: '1';
  version: string;
  elapsed_ms: number;
  generation: SimilarCodeGeneration;
  candidates: SimilarCodeCandidate[];
  completion: SimilarCodeCompletion;
  diagnostics: SimilarCodeDiagnostic[];
}

export interface HealthFinding {
  path: string;
  name: string;
  line: number;
  col: number;
  cyclomatic: number;
  cognitive: number;
  line_count: number;
  param_count: number;
  exceeded: string;
  severity: string;
  crap?: number;
  coverage_pct?: number;
  actions?: AnalysisAction[];
  [key: string]: unknown;
}

export interface FileHealthScore {
  path: string;
  fan_in: number;
  fan_out: number;
  dead_code_ratio: number;
  complexity_density: number;
  maintainability_index: number;
  total_cyclomatic: number;
  total_cognitive: number;
  function_count: number;
  lines: number;
  crap_max: number;
  crap_above_threshold: number;
  crap_exempted?: number;
  /** Scored functions accepted by a complexity suppression, independent of configured exemptions. */
  crap_suppressed?: number;
  /** Remaining maximum and ceiling are supplied together; an incomplete pair uses the legacy metrics. */
  crap_unsuppressed_max?: number;
  crap_unsuppressed_effective_threshold?: number;
  crap_effective_threshold?: number;
  [key: string]: unknown;
}

export interface CoverageGaps {
  summary: {
    runtime_files: number;
    covered_files: number;
    file_coverage_pct: number;
    untested_files: number;
    untested_exports: number;
  };
  files?: Array<{ path: string; value_export_count: number; [key: string]: unknown }>;
  exports?: Array<{ path: string; export_name: string; line: number; col: number; [key: string]: unknown }>;
}

export interface RefactoringTarget {
  path: string;
  priority: number;
  efficiency: number;
  recommendation: string;
  category: string;
  effort: string;
  confidence: string;
  factors?: Array<Record<string, unknown>>;
  evidence?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface HotspotEntry {
  path: string;
  score: number;
  commits: number;
  /** Median analyzed files per commit that changed this file. Absent without commit ids. */
  median_files_per_commit?: number;
  /** Median changed lines per commit that changed this file. Absent without commit ids. */
  median_lines_per_commit?: number;
  [key: string]: unknown;
}

export interface HiddenCouplingPair {
  path_a: string;
  path_b: string;
  revisions_a: number;
  revisions_b: number;
  shared_revisions: number;
  /** Coupling degree from 0 to 1. */
  degree: number;
  /** Present and true when `degree` reaches `thresholds.strong_degree`. */
  strong?: boolean;
}

export interface ChangeCouplingReport {
  since: string;
  commits_analyzed: number;
  commits_skipped: number;
  total_pairs: number;
  thresholds: {
    max_files_per_commit: number;
    min_revisions: number;
    min_shared_revisions: number;
    min_degree: number;
    strong_degree: number;
  };
  pairs: HiddenCouplingPair[];
}

export interface HealthReport {
  exit_code: number;
  schema_version: number;
  version: string;
  elapsed_ms: number;
  findings: HealthFinding[];
  summary: Record<string, unknown>;
  vital_signs?: Record<string, unknown>;
  health_score?: Record<string, unknown>;
  file_scores?: FileHealthScore[];
  coverage_gaps?: CoverageGaps;
  hotspots?: HotspotEntry[];
  hotspot_summary?: Record<string, unknown>;
  /** Hidden change coupling. Present when the hotspots section ran and the run read the commit history. */
  change_coupling?: ChangeCouplingReport;
  runtime_coverage?: Record<string, unknown>;
  large_functions?: Array<Record<string, unknown>>;
  targets?: RefactoringTarget[];
  target_thresholds?: Record<string, unknown>;
  health_trend?: Record<string, unknown>;
  _meta?: Record<string, unknown>;
}

export interface FallowNodeErrorShape {
  message: string;
  exitCode: number;
  code?: string;
  help?: string;
  context?: string;
}

export type FallowNodeError = Error & FallowNodeErrorShape;

export function detectDeadCode(options?: DeadCodeOptions): Promise<DeadCodeReport>;
export function detectCircularDependencies(options?: DeadCodeOptions): Promise<DeadCodeReport>;
export function detectBoundaryViolations(options?: DeadCodeOptions): Promise<DeadCodeReport>;
export function detectArchitecture(options?: ArchitectureOptions): Promise<ArchitectureReport>;
export function detectDuplication(options?: DuplicationOptions): Promise<DuplicationReport>;
export function detectSimilarCode(options?: SimilarCodeOptions): Promise<SimilarCodeReport>;
export function detectFeatureFlags(options?: FeatureFlagsOptions): Promise<FeatureFlagsReport>;
export function computeComplexity(options?: ComplexityOptions): Promise<HealthReport>;
export function computeHealth(options?: ComplexityOptions): Promise<HealthReport>;
