import type { ArchitectureGroupedOutput, ArchitectureGroupedOutputSummary, CheckGroupedOutput, CheckGroupedOutputSummary, AuditOutput, AuditOutputSummary, CombinedOutput, CombinedOutputSummary, FallowOutput, ImpactClosureTrace, ListBoundariesOutput, WorkspacesOutput } from "./output-contract";
export type { SimilarCodeAction, SimilarCodeDiagnostic, SimilarCodeGeneration, SimilarCodeSkip } from "./output-contract";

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
   * Set false to disable type-aware analysis for this call. When omitted,
   * Fallow reads the project configuration and FALLOW_TYPE_AWARE.
   */
  enabled?: boolean;
  projects?: string[];
  require?: 'best-effort' | 'complete';
}

export interface ReportOptions {
  /** Return counts without individual findings, as with CLI --summary. */
  summary?: boolean;
  baseline?: string;
  groupBy?: "directory" | "owner" | "package" | "section";
  /** Enforce default findings gates. Defaults to true. */
  findingsGate?: boolean;
  /** Promote warnings and fail on clone groups. Defaults to false. */
  failOnFindings?: boolean;
  reportOnly?: boolean;
  explainSkipped?: boolean;
}

export interface DeadCodeOptions extends TypeAwareAnalysisOptions, ReportOptions {
  failOnRegression?: boolean;
  regressionBaseline?: string;
  tolerance?: string;
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  /** Report only these rule codes or groups, for example ["unused-file", "unused-deps"]. An empty list selects none. */
  onlyRules?: string[];
  /** Exclude rule codes or groups from the default report. Do not combine with onlyRules. */
  skipRules?: string[];
  /** Limit results to these files. Directories do not match. */
  files?: string[];
  includeEntryExports?: boolean;
  showCascade?: boolean;
  findingIds?: string[];
}

export interface ArchitectureOptions extends AnalysisOptions, ReportOptions {
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  /** Use report codes or groups such as cycles and boundaries. */
  onlyRules?: string[];
  skipRules?: string[];
  /** Limit results to these files. Directories do not match. */
  files?: string[];
}

export type DuplicationMode = 'exact' | 'structural' | 'loose' | 'strict' | 'mild' | 'weak' | 'semantic';

export interface DuplicationOptions extends AnalysisOptions, ReportOptions {
  /** Select duplication rules or groups, such as ["code-duplication"] or ["suppressions"]. An empty list selects none. */
  onlyRules?: string[];
  /** Exclude duplication rules or groups. Do not combine with onlyRules. */
  skipRules?: string[];
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  mode?: DuplicationMode;
  near?: boolean;
  minTokens?: number;
  minOccurrences?: number;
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

export interface SimilarCodeOptions extends Omit<AnalysisOptions, "production" | "explain"> {
  /** Cosine candidate cutoff from 0 through 1, not a probability. */
  threshold?: number;
  minLines?: number;
  top?: number;
  /** Limit results to these files. Directories do not match. */
  files?: string[];
}

export interface FeatureFlagsOptions extends AnalysisOptions {
  /** Return counts without individual findings, as with CLI --summary. */
  summary?: boolean;
  /** Enforce default findings gates. Defaults to true. */
  findingsGate?: boolean;
  /** Promote warnings and fail on clone groups. Defaults to false. */
  failOnFindings?: boolean;
  reportOnly?: boolean;
  top?: number;
}

export type ComplexitySort = 'cyclomatic' | 'cognitive' | 'lines' | 'severity';
export type OwnershipEmailMode = 'raw' | 'handle' | 'anonymized' | 'hash';
export type TargetEffort = 'low' | 'medium' | 'high';

export interface ComplexityOptions extends TypeAwareAnalysisOptions, ReportOptions {
  /** Report only these health rule codes or groups. An empty list selects no findings. */
  onlyRules?: string[];
  /** Exclude health rule codes or groups. Do not combine with onlyRules. */
  skipRules?: string[];
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  minScore?: number;
  minSeverity?: "moderate" | "high" | "critical";
  churnFile?: string;
  trendFrom?: string;
  trend?: boolean;
  shallowDirectories?: boolean;
  typeCoupling?: boolean;
  group?: string;
  runtimeCoverage?: string;
  minInvocationsHot?: number;
  minObservationVolume?: number;
  lowTrafficThreshold?: number;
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

export type AnalysisName = "dead-code" | "architecture" | "duplication" | "health";
export interface CombinedOptions extends TypeAwareAnalysisOptions {
  /** Return counts without individual findings, as with CLI --summary. */
  summary?: boolean;
  /** Enforce default findings gates. Defaults to true. */
  findingsGate?: boolean;
  /** Promote warnings and fail on clone groups. Defaults to false. */
  failOnFindings?: boolean;
  reportOnly?: boolean;
  onlyAnalyses?: AnalysisName[];
  skipAnalyses?: AnalysisName[];
  includeEntryExports?: boolean;
  showCascade?: boolean;
  noPackageBaselines?: boolean;
  noBaseline?: boolean;
}

export interface AuditOptions extends TypeAwareAnalysisOptions {
  /** Return counts without individual findings, as with CLI --summary. */
  summary?: boolean;
  view?: "report" | "brief";
  groupBy?: ReportOptions["groupBy"];
  explainSkipped?: boolean;
  deadCodeBaseline?: string;
  duplicationBaseline?: string;
  healthBaseline?: string;
  /** Enforce default findings gates. Defaults to true. */
  findingsGate?: boolean;
  /** Fail on counted warnings. Defaults to audit.failOnFindings from the config. */
  failOnFindings?: boolean;
  reportOnly?: boolean;
  runtimeCoverage?: string;
  minInvocationsHot?: number;
  base?: string;
  onlyAnalyses?: AnalysisName[];
  skipAnalyses?: AnalysisName[];
  gate?: "new-only" | "all";
  worsened?: "warn" | "error" | "off";
  gateTestFiles?: boolean;
  css?: boolean;
  cssDeep?: boolean;
  maxCrap?: number;
  coverage?: string;
  coverageRoot?: string;
  noBaseline?: boolean;
  noPackageBaselines?: boolean;
}

export interface FallowError extends Error {
  name: "FallowError";
  code: string;
  exitCode: number;
  context?: string;
  help?: string;
}

type Report<K extends FallowOutput["kind"]> = Extract<FallowOutput, {kind: K}>;
export type SimilarCodeReport = Report<"similar-code">;
export type AnalyzeOptions =
  | (CombinedOptions & { kind?: "combined" })
  | (DeadCodeOptions & { kind: "dead-code" })
  | (ArchitectureOptions & { kind: "architecture" })
  | (DuplicationOptions & { kind: "duplication" })
  | (ComplexityOptions & { kind: "health" })
  | (FeatureFlagsOptions & { kind: "flags" });
type DetailFields = { findings: unknown } | { feature_flags: unknown } | { triage: unknown };
type AnalysisReport<K extends FallowOutput["kind"], S extends boolean> =
  S extends true ? Exclude<Report<K>, DetailFields> : Extract<Report<K>, DetailFields>;
type AuditReport<S extends boolean> =
  (S extends true ? AuditOutputSummary : AuditOutput) & { kind: "audit" };
type CombinedReport<S extends boolean> =
  (S extends true ? CombinedOutputSummary : CombinedOutput) & { kind: "combined" };
export function analyze<S extends boolean = false>(options?: CombinedOptions & { kind?: "combined"; summary?: S }): Promise<CombinedReport<S>>;
export function analyze<S extends boolean = false>(options: DeadCodeOptions & { kind: "dead-code"; groupBy: NonNullable<ReportOptions["groupBy"]>; summary?: S }): Promise<(S extends true ? CheckGroupedOutputSummary : CheckGroupedOutput) & { kind: "dead-code-grouped" }>;
export function analyze<S extends boolean = false>(options: ArchitectureOptions & { kind: "architecture"; groupBy: NonNullable<ReportOptions["groupBy"]>; summary?: S }): Promise<(S extends true ? ArchitectureGroupedOutputSummary : ArchitectureGroupedOutput) & { kind: "architecture-grouped" }>;
export function analyze<S extends boolean = false>(options: DeadCodeOptions & { kind: "dead-code"; summary?: S }): Promise<AnalysisReport<"dead-code", S>>;
export function analyze<S extends boolean = false>(options: ArchitectureOptions & { kind: "architecture"; summary?: S }): Promise<AnalysisReport<"architecture", S>>;
export function analyze<S extends boolean = false>(options: DuplicationOptions & { kind: "duplication"; summary?: S }): Promise<AnalysisReport<"duplication", S>>;
export function analyze<S extends boolean = false>(options: ComplexityOptions & { kind: "health"; summary?: S }): Promise<AnalysisReport<"health", S>>;
export function analyze<S extends boolean = false>(options: FeatureFlagsOptions & { kind: "flags"; summary?: S }): Promise<AnalysisReport<"feature-flags", S>>;
export function analyze(options: AnalyzeOptions): Promise<Report<"combined"|"dead-code"|"dead-code-grouped"|"architecture"|"architecture-grouped"|"duplication"|"health"|"feature-flags">>;
export function audit<S extends boolean = false>(options: AuditOptions & { view: "brief"; summary?: S }): Promise<AnalysisReport<"audit-brief", S>>;
export function audit<S extends boolean = false>(options?: AuditOptions & { view?: "report"; summary?: S }): Promise<AuditReport<S>>;
export function audit(options: AuditOptions): Promise<Report<"audit" | "audit-brief">>;

export interface GuardOptions extends AnalysisOptions {
  files: string[];
}

export interface GuardReport {
  kind: "guard";
  protocol_version: 1;
  schema_version: 1;
  exit_code: number;
  type_aware: { enabled: boolean; version: string | null };
  files: Array<{
    path: string;
    exists: boolean;
    zone: { name: string; patterns: string[] } | null;
    boundary: {
      configured: boolean;
      unrestricted: boolean;
      allowed_zones: string[];
      allowed_type_only_zones: string[];
      forbidden_calls: string[];
      coverage_required: boolean;
    };
    policy_rules: Array<{
      pack: string;
      rule_id: string;
      kind: string;
      patterns: string[];
      allowed_names?: string[];
      allowed_files?: string[];
      proof_kinds?: string[];
      message: string | null;
      severity: string;
      suppress_token: string;
    }>;
    severities: { boundary_violation: string; policy_violation: string };
    notes: string[];
  }>;
}

export interface InspectOptions extends TypeAwareAnalysisOptions {
  target: { type: "file"; file: string } | { type: "symbol"; file: string; exportName: string };
  symbolChain?: boolean;
  includeChurn?: boolean;
}

export function guard(options: GuardOptions): Promise<GuardReport>;
export function inspect(options: InspectOptions): Promise<Report<"inspect_target">>;
export function similarCode(options?: SimilarCodeOptions): Promise<SimilarCodeReport>;

type ReportInput = Pick<AnalysisOptions, "root" | "configPath" | "allowRemoteExtends" | "noCache" | "threads">;

export interface SecurityOptions extends ReportInput, Pick<AnalysisOptions, "diffFile" | "changedSince" | "workspace" | "changedWorkspaces" | "explain">, Pick<ReportOptions, "findingsGate" | "failOnFindings" | "reportOnly"> {
  files?: string[];
  onlyRules?: string[];
  skipRules?: string[];
  candidates?: boolean;
  surface?: boolean;
  gate?: "new" | "newly-reachable";
  /** Return counts and gate outcomes without individual findings. */
  summary?: boolean;
}

export interface ProjectOptions extends ReportInput, Pick<AnalysisOptions, "production"> {
  /** Omit to include files, entry points, plugins, and workspace information. */
  sections?: ("files" | "entry_points" | "plugins" | "boundaries")[];
}

export interface ProjectReport extends Pick<WorkspacesOutput, "protocol_version" | "schema_version" | "type_aware" | "exit_code"> {
  kind?: "list-boundaries";
  boundaries?: ListBoundariesOutput["boundaries"];
  files?: string[];
  file_count?: number;
  entry_points?: { path: string; source: string; script?: string }[];
  entry_point_count?: number;
  plugins?: { name: string }[];
  workspace_count?: number;
  workspaces?: WorkspacesOutput["workspaces"];
  workspace_diagnostics?: WorkspacesOutput["workspace_diagnostics"];
}

export interface ImpactClosureOptions extends ReportInput, Pick<AnalysisOptions, "production" | "workspace"> {
  file: string;
}

export function security<S extends boolean = false>(options?: SecurityOptions & { summary?: S }): Promise<AnalysisReport<"security", S>>;
export function project(options?: ProjectOptions): Promise<ProjectReport>;
export function impactClosure(options: ImpactClosureOptions): Promise<ImpactClosureTrace & { kind: "trace" }>;
