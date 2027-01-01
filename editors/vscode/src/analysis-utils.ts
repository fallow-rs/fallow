import type {
  DuplicationMode,
  FallowCheckResult,
  FallowDuplicationResult,
  RuleConfig,
} from "./types.js";
import { appendTypeAwareArgs, type TypeAwareArgsOptions } from "./type-aware-utils.js";
import {
  appendAllowRemoteExtends,
  appendCommonScopeArgs,
  isStructuredError,
} from "./cli-args-utils.js";

interface AnalysisArgsOptions {
  /**
   * Production-mode override: `true` forwards `--production`, `false` forwards
   * `--no-production` (force off), `undefined` forwards neither
   * so the run defers to the project config. Mirrors the LSP init option so the
   * sidebar tree and editor squiggles agree (issue #1055).
   */
  readonly production: boolean | undefined;
  readonly changedSince: string;
  /**
   * `false` forwards `--no-package-baselines`, so the sidebar
   * matches the editor diagnostics when `fallow.packageBaselines` is off.
   */
  readonly packageBaselines: boolean;
  /**
   * Monorepo workspace scope (a package name). When non-empty, forwarded as
   * `--workspace <name>` so the combined run analyzes only that package.
   */
  readonly workspace: string;
  readonly configPath: string;
  /**
   * `true` forwards `--allow-remote-extends`, so the sidebar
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
}

export const appendProductionArgs = (args: string[], production: boolean | undefined): void => {
  if (production !== undefined) args.push(production ? "--production" : "--no-production");
};

export const buildAnalysisArgs = (options: AnalysisArgsOptions) => {
  const args = ["--format", "json", "--quiet", "--skip-analyses", "health"];
  appendProductionArgs(args, options.production);
  if (!options.packageBaselines) args.push("--no-package-baselines");
  appendAllowRemoteExtends(args, options.allowRemoteExtends);
  appendCommonScopeArgs(args, options);
  appendTypeAwareArgs(args, options.typeAware);

  // The combined run reads duplication settings from the project config.
  const needsDuplicationConfig =
    options.duplicationMode !== undefined ||
    options.duplicationNear === true ||
    options.duplicationThreshold !== undefined ||
    options.duplicationMinTokens !== undefined ||
    options.duplicationMinLines !== undefined ||
    options.minOccurrences !== undefined ||
    options.duplicationSkipLocal === true ||
    options.duplicationCrossLanguage === true ||
    options.duplicationIgnoreImports !== undefined ||
    options.duplicationIgnoreSymlinks !== undefined;
  return { args, needsDuplicationConfig };
};

/** Keys of the check result arrays that hold findings. */
export type CheckFindingKey = {
  [K in keyof FallowCheckResult]-?: NonNullable<FallowCheckResult[K]> extends ReadonlyArray<unknown>
    ? K
    : never;
}[keyof FallowCheckResult];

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
  "unused_frozen_object_members",
  "namespace_escapes",
  "test_only_exports",
  "test_only_files",
  "unconsumed_workspace_exports",
  "unused_package_imports",
  "missing_package_targets",
  "low_signal_tests",
  "missing_unique_constraints",
  "unused_store_members",
  "unused_server_actions",
  "unused_load_data_keys",
  "unused_component_props",
  "absent_component_props",
  "constant_parameters",
  "unused_return_keys",
  "unused_argument_keys",
  "absent_component_slots",
  "absent_component_listeners",
  "unused_component_emits",
  "unused_component_inputs",
  "unused_component_outputs",
  "unused_svelte_events",
  "unused_effect_layers",
  "unused_tagged_errors",
  "unproduced_catch_tags",
  "unrendered_components",
  "unprovided_injects",
  "writes_outside_transaction",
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

export const countFindings = (
  result: FallowCheckResult,
  keys: ReadonlyArray<CheckFindingKey>,
): number => keys.reduce((total, key) => total + (result[key]?.length ?? 0), 0);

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
  ["unused_frozen_object_members", "unused-frozen-object-member"],
  ["namespace_escapes", "namespace-escape"],
  ["test_only_exports", "test-only-export"],
  ["test_only_files", "test-only-file"],
  ["unconsumed_workspace_exports", "unconsumed-workspace-export"],
  ["unused_package_imports", "unused-package-import"],
  ["missing_package_targets", "missing-package-target"],
  ["low_signal_tests", "low-signal-test"],
  ["missing_unique_constraints", "missing-unique-constraint"],
  ["unused_store_members", "unused-store-member"],
  ["unused_server_actions", "unused-server-action"],
  ["unused_load_data_keys", "unused-load-data-key"],
  ["unused_component_props", "unused-component-prop"],
  ["absent_component_props", "absent-component-prop"],
  ["constant_parameters", "constant-parameter"],
  ["unused_return_keys", "unused-return-key"],
  ["unused_argument_keys", "unused-argument-key"],
  ["absent_component_slots", "absent-component-slot"],
  ["absent_component_listeners", "absent-component-listener"],
  ["unused_component_emits", "unused-component-emit"],
  ["unused_component_inputs", "unused-component-input"],
  ["unused_component_outputs", "unused-component-output"],
  ["unused_svelte_events", "unused-svelte-event"],
  ["unused_effect_layers", "unused-effect-layer"],
  ["unused_tagged_errors", "unused-tagged-error"],
  ["unproduced_catch_tags", "unproduced-catch-tag"],
  ["unrendered_components", "unrendered-component"],
  ["unprovided_injects", "unprovided-inject"],
  ["writes_outside_transaction", "write-outside-transaction"],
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
 * stderr-derived message otherwise (plain formats or partial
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
    // Non-JSON stdout (plain format or partial output): use the fallback.
  }
  return fallbackMessage;
};
