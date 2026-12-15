import type {
  DuplicationMode,
  FallowCheckResult,
  FallowDuplicationResult,
  RuleConfig,
} from "./types.js";
import { AUDIT_WORSENED_MIN_CLI_VERSION } from "./audit-utils.js";
import {
  appendTypeAwareArgs,
  TYPE_AWARE_MIN_CLI_VERSION,
  TYPE_AWARE_VERSION_GATED_FLAGS,
  type TypeAwareArgsOptions,
} from "./type-aware-utils.js";
import {
  ALLOW_REMOTE_EXTENDS_MIN_CLI_VERSION,
  appendCommonScopeArgs,
  compareVersions,
  isStructuredError,
  type BuiltCliArgs,
  type SkippedCliCapability,
} from "./cli-args-utils.js";

/**
 * Analysis flags that did not exist in every CLI release the extension may
 * resolve, mapped to the first CLI version that accepts them. The extension and
 * the `fallow` binary are versioned and resolved independently (PATH,
 * node_modules/.bin, managed download, or a deliberately pinned binary), so a
 * newer extension can drive an older CLI. These flags are gated by version up
 * front and, as a backstop, are the ONLY flags `planDegradation` will strip
 * after a spawn failure. Anything else that a binary rejects stays loud.
 */
const VERSION_GATED_FLAGS: Readonly<Record<string, string>> = {
  // `--no-production` (force production OFF, the `fallow.production: "off"`
  // state) is new in 2.90.0; older CLIs only know `--production`. Gated so an
  // old pinned CLI degrades to deferring to the project config instead of
  // spawn-failing (issue #1055).
  "--no-production": "2.90.0",
  "--no-package-baselines": "3.31.0",
  "--allow-remote-extends": ALLOW_REMOTE_EXTENDS_MIN_CLI_VERSION,
  "--dupes-min-occurrences": "2.88.0",
  "--dupes-min-tokens": "2.88.3",
  "--dupes-min-lines": "2.88.3",
  "--dupes-skip-local": "2.88.3",
  "--dupes-cross-language": "2.88.3",
  "--dupes-ignore-imports": "2.88.3",
  "--dupes-near": "3.15.0",
  // Opt-out of the default import exclusion (#1224). On older binaries
  // (< 2.96.0) the duplication default was already "count imports", so omitting the
  // flag yields the same behavior the user is asking for; degrade silently.
  "--dupes-no-ignore-imports": "2.96.0",
  "--dupes-ignore-symlinks": "3.32.0",
  "--dupes-no-ignore-symlinks": "3.32.0",
  "--complexity-breakdown": "2.89.0",
  "--type-aware": TYPE_AWARE_MIN_CLI_VERSION,
  "--type-aware-project": TYPE_AWARE_MIN_CLI_VERSION,
  "--type-aware-require": TYPE_AWARE_MIN_CLI_VERSION,
  "--type-coupling": TYPE_AWARE_MIN_CLI_VERSION,
  // Audit-only. Listed so `planDegradation` drops it when an unprobed CLI
  // rejects it; the audit run then defers to the project config.
  "--worsened": AUDIT_WORSENED_MIN_CLI_VERSION,
};

interface AnalysisArgsOptions {
  /**
   * Production-mode override: `true` forwards `--production`, `false` forwards
   * `--no-production` (force off, version-gated), `undefined` forwards neither
   * so the run defers to the project config. Mirrors the LSP init option so the
   * sidebar tree and editor squiggles agree (issue #1055).
   */
  readonly production: boolean | undefined;
  readonly changedSince: string;
  /**
   * `false` forwards `--no-package-baselines` (version-gated), so the sidebar
   * matches the editor diagnostics when `fallow.packageBaselines` is off.
   */
  readonly packageBaselines: boolean;
  /**
   * Monorepo workspace scope (a package name). When non-empty, forwarded as
   * `--workspace <name>` so the combined run analyzes only that package. NOT
   * version-gated: `--workspace` is a long-standing global CLI flag.
   */
  readonly workspace: string;
  readonly configPath: string;
  /**
   * `true` forwards `--allow-remote-extends` (version-gated), so the sidebar
   * reads a config with an `https://` extends entry as the language server does.
   */
  readonly allowRemoteExtends: boolean;
  readonly typeAware?: TypeAwareArgsOptions;
  readonly duplicationMode: DuplicationMode | undefined;
  readonly duplicationNear: boolean | undefined;
  readonly duplicationThreshold: number | undefined;
  readonly duplicationMinTokens: number | undefined;
  readonly duplicationMinLines: number | undefined;
  readonly minOccurrences: number | undefined;
  readonly duplicationSkipLocal: boolean | undefined;
  readonly duplicationCrossLanguage: boolean | undefined;
  readonly duplicationIgnoreImports: boolean | undefined;
  readonly duplicationIgnoreSymlinks: boolean | undefined;
  /**
   * Version of the resolved CLI (`getBinaryVersion`), or null when it could not
   * be probed. When known, version-gated flags below their introducing version
   * are omitted up front rather than spawn-failed.
   */
  readonly cliVersion: string | null;
}

const pushVersionGatedFlag = (
  args: string[],
  skipped: SkippedCliCapability[],
  flag: string,
  cliVersion: string | null,
  value?: string,
): void => {
  const requires = VERSION_GATED_FLAGS[flag];
  if (cliVersion !== null && compareVersions(cliVersion, requires) < 0) {
    skipped.push({ flag, requires, cliVersion });
    return;
  }

  args.push(flag);
  if (value !== undefined) {
    args.push(value);
  }
};

export const appendProductionArgs = (
  args: string[],
  skipped: SkippedCliCapability[],
  production: boolean | undefined,
  cliVersion: string | null,
): void => {
  if (production === true) {
    args.push("--production");
  } else if (production === false) {
    pushVersionGatedFlag(args, skipped, "--no-production", cliVersion);
  }
};

/**
 * Build the argument vector for the combined `fallow` analysis run that backs
 * the sidebar. Kept pure (no config/VS Code access) so flag-forwarding rules
 * can be unit-tested. Returns the argv plus any version-gated flags that were
 * omitted because the resolved CLI is too old, so the caller can tell the user
 * their setting was not applied.
 */
export const buildAnalysisArgs = (
  options: AnalysisArgsOptions,
): BuiltCliArgs & { readonly needsDuplicationConfig?: boolean } => {
  const skip =
    options.cliVersion && compareVersions(options.cliVersion, "3.59.0") < 0
      ? "--skip"
      : "--skip-analyses";
  const args = ["--format", "json", "--quiet", skip, "health"];
  const skipped: SkippedCliCapability[] = [];

  appendProductionArgs(args, skipped, options.production, options.cliVersion);

  if (!options.packageBaselines) {
    pushVersionGatedFlag(args, skipped, "--no-package-baselines", options.cliVersion);
  }

  if (options.allowRemoteExtends) {
    pushVersionGatedFlag(args, skipped, "--allow-remote-extends", options.cliVersion);
  }

  appendCommonScopeArgs(args, options);

  const skippedTypeAware = appendTypeAwareArgs(args, options.typeAware, options.cliVersion);
  if (skippedTypeAware) {
    skipped.push(skippedTypeAware);
  }

  const scopeLength = args.length;
  if (options.duplicationMode !== undefined) {
    args.push("--dupes-mode", options.duplicationMode);
  }

  if (options.duplicationNear === true) {
    pushVersionGatedFlag(args, skipped, "--dupes-near", options.cliVersion);
  }

  if (options.duplicationThreshold !== undefined) {
    args.push("--dupes-threshold", String(options.duplicationThreshold));
  }

  if (options.duplicationMinTokens !== undefined) {
    pushVersionGatedFlag(
      args,
      skipped,
      "--dupes-min-tokens",
      options.cliVersion,
      String(options.duplicationMinTokens),
    );
  }

  if (options.duplicationMinLines !== undefined) {
    pushVersionGatedFlag(
      args,
      skipped,
      "--dupes-min-lines",
      options.cliVersion,
      String(options.duplicationMinLines),
    );
  }

  if (options.minOccurrences !== undefined) {
    pushVersionGatedFlag(
      args,
      skipped,
      "--dupes-min-occurrences",
      options.cliVersion,
      String(options.minOccurrences),
    );
  }

  if (options.duplicationSkipLocal === true) {
    pushVersionGatedFlag(args, skipped, "--dupes-skip-local", options.cliVersion);
  }

  if (options.duplicationCrossLanguage === true) {
    pushVersionGatedFlag(args, skipped, "--dupes-cross-language", options.cliVersion);
  }

  // `ignoreImports` defaults to true on the CLI (#1224); only forward a flag
  // when the user explicitly set the setting. `true` is redundant-but-valid;
  // `false` is the opt-out that the CLI default now requires a flag to express.
  if (options.duplicationIgnoreImports === true) {
    pushVersionGatedFlag(args, skipped, "--dupes-ignore-imports", options.cliVersion);
  } else if (options.duplicationIgnoreImports === false) {
    pushVersionGatedFlag(args, skipped, "--dupes-no-ignore-imports", options.cliVersion);
  }

  // Unset means the project config `duplication.ignoreSymlinks` decides.
  if (options.duplicationIgnoreSymlinks === true) {
    pushVersionGatedFlag(args, skipped, "--dupes-ignore-symlinks", options.cliVersion);
  } else if (options.duplicationIgnoreSymlinks === false) {
    pushVersionGatedFlag(args, skipped, "--dupes-no-ignore-symlinks", options.cliVersion);
  }

  if (
    args.length > scopeLength &&
    options.cliVersion &&
    compareVersions(options.cliVersion, "4.0.0") >= 0
  ) {
    return { args: args.slice(0, scopeLength), skipped, needsDuplicationConfig: true };
  }
  return { args, skipped };
};

/**
 * Extract the offending flag from a clap "unexpected argument" failure so the
 * caller can strip it and retry against an older binary. Handles both modern
 * clap (`unexpected argument '--x' found`) and legacy clap 3.x / early-4.x
 * (`Found argument '--x' which wasn't expected`), since a pinned binary is old
 * by definition. Returns null when the error is unrelated to an unknown flag
 * (real failures must still surface).
 */
export const parseUnexpectedArgument = (message: string): string | null => {
  const modern = /unexpected argument '(-{1,2}[^']+)'/.exec(message);
  if (modern) {
    return modern[1];
  }
  const legacy = /Found argument '(-{1,2}[^']+)' which wasn't expected/.exec(message);
  if (legacy) {
    return legacy[1];
  }
  return null;
};

/**
 * Remove `flag` (and its space-separated value, if any) from an argument
 * vector. Handles both `--flag value` and `--flag=value` spellings.
 */
export const stripArgument = (args: ReadonlyArray<string>, flag: string): string[] => {
  const result: string[] = [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === flag) {
      // Our analysis flags are `--flag value`; drop the trailing value when the
      // next token is not itself a flag.
      const next = args[i + 1];
      if (next !== undefined && !next.startsWith("-")) {
        i += 1;
      }
      continue;
    }
    if (arg.startsWith(`${flag}=`)) {
      continue;
    }
    result.push(arg);
  }
  return result;
};

type DegradationPlan =
  | { readonly kind: "rethrow" }
  | { readonly kind: "retry"; readonly args: string[]; readonly dropped: string };

/**
 * Decide, purely, how to react to a failed analysis spawn. If the error is a
 * clap "unexpected argument" naming one of our known VERSION_GATED_FLAGS, return
 * a retry with that flag stripped; otherwise rethrow so genuine failures (real
 * bugs, a typo'd flag, a corrupt binary) stay loud. The allowlist is what keeps
 * graceful degradation from masking unrelated errors.
 */
export const planDegradation = (
  errorMessage: string,
  args: ReadonlyArray<string>,
): DegradationPlan => {
  const offending = parseUnexpectedArgument(errorMessage);
  if (!offending || !Object.hasOwn(VERSION_GATED_FLAGS, offending)) {
    return { kind: "rethrow" };
  }
  const isTypeAwareFlag = TYPE_AWARE_VERSION_GATED_FLAGS.includes(
    offending as (typeof TYPE_AWARE_VERSION_GATED_FLAGS)[number],
  );
  const relatedFlags = isTypeAwareFlag ? TYPE_AWARE_VERSION_GATED_FLAGS : [offending];
  const reduced = relatedFlags.reduce<string[]>(
    (current, flag) => stripArgument(current, flag),
    [...args],
  );
  if (reduced.length === args.length) {
    // Nothing was stripped (the flag is not actually in our argv); surface the
    // error rather than spin.
    return { kind: "rethrow" };
  }
  return {
    kind: "retry",
    args: reduced,
    dropped: isTypeAwareFlag ? "type-aware flags" : offending,
  };
};

/** Keys of the check result arrays that hold findings. */
export type CheckFindingKey = {
  [K in keyof FallowCheckResult]-?: NonNullable<FallowCheckResult[K]> extends ReadonlyArray<unknown>
    ? K
    : never;
}[keyof FallowCheckResult];

/**
 * Arrays that every supported CLI release emits. A result without one of these
 * arrays is malformed, so the count reads them without a fallback.
 */
const CORE_FINDING_KEYS = [
  "unused_files",
  "unused_exports",
  "unused_types",
  "unused_dependencies",
  "unused_dev_dependencies",
  "unused_enum_members",
  "unused_class_members",
  "unresolved_imports",
  "unlisted_dependencies",
  "duplicate_exports",
] as const satisfies ReadonlyArray<CheckFindingKey>;

type CoreFindingKey = (typeof CORE_FINDING_KEYS)[number];

const CORE_FINDING_KEY_SET: ReadonlySet<CheckFindingKey> = new Set(CORE_FINDING_KEYS);

const isCoreFindingKey = (key: CheckFindingKey): key is CoreFindingKey =>
  CORE_FINDING_KEY_SET.has(key);

/**
 * Arrays that `countCheckFindings` adds to the total in full. The component
 * health arrays count only their findings at `error` severity
 * ({@link ENFORCED_ONLY_FINDING_KEYS}).
 */
export const COUNTED_FINDING_KEYS: ReadonlyArray<CheckFindingKey> = [
  "unused_files",
  "unused_exports",
  "unused_types",
  "private_type_leaks",
  "unused_dependencies",
  "unused_dev_dependencies",
  "unused_optional_dependencies",
  "unused_enum_members",
  "unused_class_members",
  "unused_namespace_members",
  "unused_protected_class_members",
  "namespace_escapes",
  "test_only_exports",
  "low_signal_tests",
  "unused_store_members",
  "unused_server_actions",
  "unused_load_data_keys",
  "unused_component_props",
  "absent_component_props",
  "constant_parameters",
  "unused_component_emits",
  "unused_component_inputs",
  "unused_component_outputs",
  "unused_svelte_events",
  "unused_effect_layers",
  "unused_tagged_errors",
  "unproduced_catch_tags",
  "unrendered_components",
  "unprovided_injects",
  "invalid_client_exports",
  "mixed_client_server_barrels",
  "misplaced_directives",
  "route_collisions",
  "dynamic_segment_name_conflicts",
  "unresolved_imports",
  "unlisted_dependencies",
  "unlisted_binaries",
  "duplicate_exports",
  "duplicate_export_aliases",
  "type_only_dependencies",
  "test_only_dependencies",
  "dev_dependencies_in_production",
  "circular_dependencies",
  "re_export_cycles",
  "package_cycles",
  "boundary_violations",
  "boundary_coverage_violations",
  "boundary_call_violations",
  "policy_violations",
  "stale_suppressions",
  "unused_catalog_entries",
  // Omitting empty_catalog_groups under-reported total_findings and the
  // status-bar count.
  "empty_catalog_groups",
  "unresolved_catalog_references",
  "unused_dependency_overrides",
  "misconfigured_dependency_overrides",
];

/**
 * Count the findings in the given arrays of a check result. Older CLI releases
 * omit some arrays, and these count as zero.
 */
export const countFindings = (
  result: FallowCheckResult,
  keys: ReadonlyArray<CheckFindingKey>,
): number =>
  keys.reduce(
    (total, key) =>
      total + (isCoreFindingKey(key) ? result[key].length : (result[key]?.length ?? 0)),
    0,
  );

/** Each check result array and the rule toggle that keeps it. */
export const RULE_FILTERS: ReadonlyArray<readonly [CheckFindingKey, keyof RuleConfig]> = [
  ["unused_files", "unused-file"],
  ["unused_exports", "unused-export"],
  ["unused_types", "unused-type"],
  ["private_type_leaks", "private-type-leak"],
  ["unused_dependencies", "unused-dependency"],
  ["unused_dev_dependencies", "unused-dev-dependency"],
  ["unused_optional_dependencies", "unused-optional-dependency"],
  ["unused_enum_members", "unused-enum-member"],
  ["unused_class_members", "unused-class-member"],
  ["unused_namespace_members", "unused-namespace-member"],
  ["unused_protected_class_members", "unused-protected-class-member"],
  ["namespace_escapes", "namespace-escape"],
  ["test_only_exports", "test-only-export"],
  ["low_signal_tests", "low-signal-test"],
  ["unused_store_members", "unused-store-member"],
  ["unused_server_actions", "unused-server-action"],
  ["unused_load_data_keys", "unused-load-data-key"],
  ["unused_component_props", "unused-component-prop"],
  ["absent_component_props", "absent-component-prop"],
  ["constant_parameters", "constant-parameter"],
  ["unused_component_emits", "unused-component-emit"],
  ["unused_component_inputs", "unused-component-input"],
  ["unused_component_outputs", "unused-component-output"],
  ["unused_svelte_events", "unused-svelte-event"],
  ["unused_effect_layers", "unused-effect-layer"],
  ["unused_tagged_errors", "unused-tagged-error"],
  ["unproduced_catch_tags", "unproduced-catch-tag"],
  ["unrendered_components", "unrendered-component"],
  ["unprovided_injects", "unprovided-inject"],
  ["invalid_client_exports", "invalid-client-export"],
  ["mixed_client_server_barrels", "mixed-client-server-barrel"],
  ["misplaced_directives", "misplaced-directive"],
  ["route_collisions", "route-collision"],
  ["dynamic_segment_name_conflicts", "dynamic-segment-name-conflict"],
  ["unresolved_imports", "unresolved-import"],
  ["unlisted_dependencies", "unlisted-dependency"],
  ["unlisted_binaries", "unlisted-binary"],
  ["duplicate_exports", "duplicate-export"],
  ["duplicate_export_aliases", "duplicate-export-alias"],
  ["type_only_dependencies", "type-only-dependency"],
  ["test_only_dependencies", "test-only-dependency"],
  ["dev_dependencies_in_production", "dev-dependency-in-production"],
  ["circular_dependencies", "circular-dependency"],
  ["re_export_cycles", "re-export-cycle"],
  ["package_cycles", "package-cycle"],
  ["boundary_violations", "boundary-violation"],
  ["boundary_coverage_violations", "boundary-coverage"],
  ["boundary_call_violations", "boundary-call-violation"],
  ["policy_violations", "policy-violation"],
  ["stale_suppressions", "stale-suppression"],
  ["unused_catalog_entries", "unused-catalog-entry"],
  ["empty_catalog_groups", "empty-catalog-group"],
  ["unresolved_catalog_references", "unresolved-catalog-reference"],
  ["unused_dependency_overrides", "unused-dependency-override"],
  ["misconfigured_dependency_overrides", "misconfigured-dependency-override"],
  ["prop_drilling_chains", "prop-drilling"],
  ["thin_wrappers", "thin-wrapper"],
  ["duplicate_prop_shapes", "duplicate-prop-shape"],
];

/**
 * Component health arrays whose findings count in the total only at `error`
 * severity, as in the `total_findings` of the CLI. A warning stays advisory.
 */
export const ENFORCED_ONLY_FINDING_KEYS = [
  "prop_drilling_chains",
  "thin_wrappers",
  "duplicate_prop_shapes",
] as const satisfies ReadonlyArray<CheckFindingKey>;

type EnforcedOnlyFindingKey = (typeof ENFORCED_ONLY_FINDING_KEYS)[number];

/** The findings of `key` at `error` severity. */
export const countEnforcedFindings = (
  result: FallowCheckResult,
  key: EnforcedOnlyFindingKey,
): number => {
  const findings: ReadonlyArray<{ readonly effective_severity?: string | null }> =
    result[key] ?? [];
  return findings.filter((finding) => finding.effective_severity === "error").length;
};

export const countCheckFindings = (result: FallowCheckResult | null): number =>
  result
    ? countFindings(result, COUNTED_FINDING_KEYS) +
      ENFORCED_ONLY_FINDING_KEYS.reduce(
        (total, key) => total + countEnforcedFindings(result, key),
        0,
      )
    : 0;

export const countDiagnosticErrorFindings = (result: FallowCheckResult | null): number => {
  if (!result) {
    return 0;
  }

  // Only categories the LSP renders at DiagnosticSeverity::ERROR, so the badge's
  // "N errors" matches the red squiggles in the editor. The four RSC structural
  // checks (unprovided_injects, invalid_client_exports, mixed_client_server_barrels,
  // misplaced_directives) are emitted at WARNING (see
  // crates/lsp/src/diagnostics/structural.rs) and are deliberately excluded.
  return (
    result.unresolved_imports.length +
    (result.route_collisions?.length ?? 0) +
    (result.dynamic_segment_name_conflicts?.length ?? 0) +
    (result.policy_violations?.filter((finding) => finding.severity === "error").length ?? 0) +
    (result.unresolved_catalog_references?.length ?? 0) +
    (result.misconfigured_dependency_overrides?.length ?? 0)
  );
};

export const countDuplicationGroups = (result: FallowDuplicationResult | null): number => {
  if (!result) {
    return 0;
  }
  return result.stats.clone_groups;
};

interface CleanAnalysisSummary {
  readonly notification: string;
  readonly outputLines: readonly string[];
}

const formatAnalyzedFiles = (count: number): string =>
  `${count} analyzed JS/TS file${count === 1 ? "" : "s"}`;

const formatDuplicationPercentage = (value: number): string => {
  if (!Number.isFinite(value)) {
    return "0%";
  }
  return `${value.toFixed(value === Math.trunc(value) ? 0 : 1)}%`;
};

export const buildCleanAnalysisSummary = (
  check: FallowCheckResult | null,
  duplication: FallowDuplicationResult | null,
): CleanAnalysisSummary => {
  if (!check) {
    return {
      notification: "Fallow: analysis completed, but no dead-code summary was available.",
      outputLines: [
        "Fallow analysis summary:",
        "- Dead code: summary unavailable.",
        "- Duplication: summary unavailable.",
      ],
    };
  }

  if (!duplication) {
    return {
      notification:
        "Fallow: no dead-code findings found in analyzed JS/TS files. Duplication summary unavailable.",
      outputLines: [
        "Fallow analysis summary:",
        "- Dead code: no findings found in analyzed JS/TS files.",
        "- Duplication: summary unavailable.",
      ],
    };
  }

  const files = formatAnalyzedFiles(duplication.stats.total_files);
  const pct = formatDuplicationPercentage(duplication.stats.duplication_percentage);
  return {
    notification: `Fallow: no findings found in analyzed JS/TS files (${files}).`,
    outputLines: [
      "Fallow analysis summary:",
      "- Dead code: no findings found in analyzed JS/TS files.",
      `- Duplication: no duplicate-code groups found across ${files} (${pct} duplicated lines).`,
    ],
  };
};

/**
 * Recover the CLI's own diagnostic from a failed analysis spawn.
 *
 * Under `--format json` the CLI writes `{"error":true,"message":..,"exit_code":N}`
 * to stdout and leaves stderr empty, so the rejection carries only
 * "fallow exited with code N" and the actionable message is discarded. Prefer
 * the envelope message when stdout holds one, and fall back to the
 * stderr-derived message otherwise (plain formats, an older CLI, or partial
 * output). Kept pure so the recovery can be unit-tested.
 * `buildCoverageGateMessage` in `coverage-utils.ts` uses it for the same recovery.
 */
export const describeAnalysisFailure = (stdout: string, fallbackMessage: string): string => {
  const trimmed = stdout.trim();
  if (trimmed.length === 0) {
    return fallbackMessage;
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (isStructuredError(parsed) && parsed.message !== undefined && parsed.message.length > 0) {
      return parsed.message;
    }
  } catch {
    // Non-JSON stdout (plain format, older CLI, partial output): use the fallback.
  }
  return fallbackMessage;
};
