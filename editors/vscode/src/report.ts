import type * as Wire from "./generated/output-contract.js";

// The extension still accepts the v3 grouped layout. Keep its field names
// local to this adapter so newer manifests describe only public report codes.
export const LEGACY_COLLECTIONS = {
  "unused-file": "unused_files",
  "unused-export": "unused_exports",
  "unused-type": "unused_types",
  "private-type-leak": "private_type_leaks",
  "deprecated-export-in-use": "deprecated_exports_in_use",
  "unused-dependency": "unused_dependencies",
  "unused-dev-dependency": "unused_dev_dependencies",
  "unused-optional-dependency": "unused_optional_dependencies",
  "type-only-dependency": "type_only_dependencies",
  "test-only-dependency": "test_only_dependencies",
  "dev-dependency-in-production": "dev_dependencies_in_production",
  "unused-enum-member": "unused_enum_members",
  "unused-class-member": "unused_class_members",
  "unused-store-member": "unused_store_members",
  "unused-protected-class-member": "unused_protected_class_members",
  "namespace-escape": "namespace_escapes",
  "test-only-export": "test_only_exports",
  "low-signal-test": "low_signal_tests",
  "unused-namespace-member": "unused_namespace_members",
  "unresolved-import": "unresolved_imports",
  "unlisted-dependency": "unlisted_dependencies",
  "unlisted-binary": "unlisted_binaries",
  "duplicate-export": "duplicate_exports",
  "duplicate-export-alias": "duplicate_export_aliases",
  "circular-dependency": "circular_dependencies",
  "re-export-cycle": "re_export_cycles",
  "package-cycle": "package_cycles",
  "boundary-violation": "boundary_violations",
  "boundary-coverage": "boundary_coverage_violations",
  "boundary-call-violation": "boundary_call_violations",
  "policy-violation": "policy_violations",
  "stale-suppression": "stale_suppressions",
  "unused-catalog-entry": "unused_catalog_entries",
  "empty-catalog-group": "empty_catalog_groups",
  "unresolved-catalog-reference": "unresolved_catalog_references",
  "unused-dependency-override": "unused_dependency_overrides",
  "misconfigured-dependency-override": "misconfigured_dependency_overrides",
  "invalid-client-export": "invalid_client_exports",
  "mixed-client-server-barrel": "mixed_client_server_barrels",
  "misplaced-directive": "misplaced_directives",
  "unprovided-inject": "unprovided_injects",
  "unrendered-component": "unrendered_components",
  "absent-component-prop": "absent_component_props",
  "constant-parameter": "constant_parameters",
  "unused-component-prop": "unused_component_props",
  "unused-component-emit": "unused_component_emits",
  "unused-component-input": "unused_component_inputs",
  "unused-component-output": "unused_component_outputs",
  "unused-svelte-event": "unused_svelte_events",
  "unused-effect-layer": "unused_effect_layers",
  "unused-tagged-error": "unused_tagged_errors",
  "unproduced-catch-tag": "unproduced_catch_tags",
  "unused-server-action": "unused_server_actions",
  "unused-load-data-key": "unused_load_data_keys",
  "prop-drilling": "prop_drilling_chains",
  "thin-wrapper": "thin_wrappers",
  "duplicate-prop-shape": "duplicate_prop_shapes",
  "route-collision": "route_collisions",
  "dynamic-segment-name-conflict": "dynamic_segment_name_conflicts",
} as const satisfies Partial<Record<Wire.CheckFinding["rule"], string>>;

type CheckRow = Wire.CheckFinding;
type CheckRows = {
  [R in keyof typeof LEGACY_COLLECTIONS as (typeof LEGACY_COLLECTIONS)[R]]: Array<
    Extract<
      CheckRow,
      { rule: R extends "stale-suppression" ? R | "missing-suppression-reason" : R }
    >["details"] & {
      actions: Wire.FindingAction[];
      finding_id: string;
    }
  >;
};

// Older CLI versions do not include rule counts.
type CheckSummary = Omit<Wire.CheckSummary, "by_rule"> &
  Partial<Pick<Wire.CheckSummary, "by_rule">>;
export type CheckResult = Omit<Wire.DeadCodeSection, "findings" | "summary"> &
  CheckRows & { summary: CheckSummary };

export function visibleRuleCounts(result: CheckResult) {
  const counts = result.summary?.by_rule;
  if (!counts) return {};
  const visible = Object.entries(counts).filter(([rule]) => {
    const key =
      rule === "missing-suppression-reason"
        ? "stale_suppressions"
        : LEGACY_COLLECTIONS[rule as keyof typeof LEGACY_COLLECTIONS];
    return result[key]?.length;
  });
  return { by_rule: Object.fromEntries(visible) };
}
export type DuplicationResult = Omit<Wire.DuplicationReportPayload, "findings"> & {
  clone_groups: Wire.CloneGroupFinding[];
};
export type HealthReport = Omit<Wire.HealthReport, "findings"> & {
  findings: Wire.HealthFinding[];
};
export type HealthOutput = Omit<Wire.HealthOutput, "findings"> & HealthReport;
export type SecurityOutput = Wire.SecurityOutput & { security_findings: Wire.SecurityFinding[] };
export type CombinedResult = Wire.CombinedOutput & {
  check?: CheckResult;
  duplication?: DuplicationResult;
};

type Row = { rule: string; details: object; actions: unknown[]; finding_id: string };

function expand({ details, actions, finding_id }: Row) {
  return { ...details, actions, finding_id };
}

// The tree groups check results by category and displays only complexity
// rows in the health view. Older CLI builds already return that view.
export function parseReport(text: string): unknown {
  const report = JSON.parse(text);
  for (const section of [report, report.check, report.dead_code, report.architecture]) {
    for (const counts of [section, section?.summary]) {
      if (!counts || !Object.hasOwn(counts, "total_issues")) continue;
      if (report.protocol_version !== undefined || Object.hasOwn(counts, "total_findings")) {
        throw new Error("This report uses total_issues. Update Fallow to use total_findings.");
      }
      counts.total_findings = counts.total_issues;
      delete counts.total_issues;
    }
  }
  if (report.protocol_version === undefined) {
    // The v3 CLI returns the grouped clone view directly.
    if (Object.hasOwn(report, "dupes")) {
      report.duplication = report.dupes;
      delete report.dupes;
    }
    if (report.kind === "dupes") report.kind = "duplication";
    return report;
  }
  if (Object.hasOwn(report, "dupes") || report.kind === "dupes") {
    throw new Error("This report uses dupes. Update Fallow to use duplication.");
  }
  if (report.protocol_version !== 1 || report.schema_version !== 1) {
    throw new Error("Unsupported Fallow report version. Update the Fallow extension.");
  }
  if (report.dead_code) {
    const check = report.dead_code;
    const keys: Record<string, string> = LEGACY_COLLECTIONS;
    for (const key of Object.values(keys)) check[key] = [];
    for (const row of [...check.findings, ...(report.architecture?.findings ?? [])] as Row[]) {
      const key = row.rule === "missing-suppression-reason" ? "stale_suppressions" : keys[row.rule];
      if (key) check[key].push(expand(row));
    }
    check.summary.by_rule = { ...check.summary.by_rule, ...report.architecture?.summary.by_rule };
    report.check = check;
    if (report._meta) report._meta.check = report._meta.dead_code;
  }
  if (report.duplication) {
    report.duplication.clone_groups = report.duplication.findings
      .filter((row: Row) => row.rule === "code-duplication")
      .map(expand);
  }
  if (report.kind === "health") {
    report.findings = report.findings
      .filter((row: Row) =>
        [
          "high-cyclomatic-complexity",
          "high-cognitive-complexity",
          "high-crap-score",
          "long-file",
        ].includes(row.rule),
      )
      .map(expand);
  }
  if (report.kind === "security" && report.findings)
    report.security_findings = report.findings.map(expand);
  return report;
}
