import type { FallowOutput } from "./output-contract";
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
  /** Report only these rule codes or groups, for example ["unused-file", "unused-deps"]. An empty list selects none. */
  onlyRules?: string[];
  /** Exclude rule codes or groups from the default report. Do not combine with onlyRules. */
  skipRules?: string[];
  files?: string[];
  includeEntryExports?: boolean;
  showCascade?: boolean;
  findingIds?: string[];
}

export interface ArchitectureOptions extends AnalysisOptions {
  /** Ignore the per-package refs of `workspaces.changedSince` for this call. */
  noPackageBaselines?: boolean;
  /** Ignore the `baselines` config section for this call, as `--no-baseline` does. */
  noBaseline?: boolean;
  /** Use report codes or groups such as cycles and boundaries. */
  onlyRules?: string[];
  skipRules?: string[];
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
  files?: string[];
}

export interface FeatureFlagsOptions extends AnalysisOptions {
  top?: number;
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

export type AnalysisName = "dead-code" | "architecture" | "duplication" | "health";
export interface CombinedOptions extends TypeAwareAnalysisOptions {
  onlyAnalyses?: AnalysisName[];
  skipAnalyses?: AnalysisName[];
  includeEntryExports?: boolean;
  showCascade?: boolean;
  noPackageBaselines?: boolean;
  noBaseline?: boolean;
}

export interface AuditOptions extends TypeAwareAnalysisOptions {
  base?: string;
  onlyAnalyses?: AnalysisName[];
  skipAnalyses?: AnalysisName[];
  gate?: "new-only" | "all";
  worsened?: "warn" | "error" | "off";
  failOnWarnings?: boolean;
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
export function analyze(options?: CombinedOptions & { kind?: "combined" }): Promise<Report<"combined">>;
export function analyze(options: DeadCodeOptions & { kind: "dead-code" }): Promise<Report<"dead-code">>;
export function analyze(options: ArchitectureOptions & { kind: "architecture" }): Promise<Report<"architecture">>;
export function analyze(options: DuplicationOptions & { kind: "duplication" }): Promise<Report<"duplication">>;
export function analyze(options: ComplexityOptions & { kind: "health" }): Promise<Report<"health">>;
export function analyze(options: FeatureFlagsOptions & { kind: "flags" }): Promise<Report<"feature-flags">>;
export function analyze(options: AnalyzeOptions): Promise<Report<"combined"|"dead-code"|"architecture"|"duplication"|"health"|"feature-flags">>;
export function audit(options?: AuditOptions): Promise<Report<"audit">>;
export function similarCode(options?: SimilarCodeOptions): Promise<SimilarCodeReport>;
