import type * as Wire from "./generated/output-contract.js";

// Map report rule codes to the collections used by the sidebar.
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
  "unused-frozen-object-member": "unused_frozen_object_members",
  "namespace-escape": "namespace_escapes",
  "test-only-export": "test_only_exports",
  "test-only-file": "test_only_files",
  "unconsumed-workspace-export": "unconsumed_workspace_exports",
  "unused-package-import": "unused_package_imports",
  "missing-package-target": "missing_package_targets",
  "low-signal-test": "low_signal_tests",
  "missing-unique-constraint": "missing_unique_constraints",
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
  "write-outside-transaction": "writes_outside_transaction",
  "unrendered-component": "unrendered_components",
  "absent-component-prop": "absent_component_props",
  "constant-parameter": "constant_parameters",
  "unused-return-key": "unused_return_keys",
  "unused-argument-key": "unused_argument_keys",
  "absent-component-slot": "absent_component_slots",
  "absent-component-listener": "absent_component_listeners",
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

export type CheckResult = Omit<Wire.DeadCodeSection, "findings" | "summary"> &
  CheckRows & { summary: Wire.CheckSummary & Partial<Wire.ArchitectureSummary> };

export function visibleRuleCounts(result: CheckResult) {
  const counts = result.summary.by_rule;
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

// A function over several limits has one row for each limit. The rows have the
// same metrics and contributions, so the editor shows the first one.
function oneRowPerFunction(rows: Wire.HealthFinding[]): Wire.HealthFinding[] {
  const byFunction = new Map<string, Wire.HealthFinding>();
  for (const row of rows) {
    const key = JSON.stringify([row.path, row.line, row.col, row.name]);
    if (!byFunction.has(key)) byFunction.set(key, row);
  }
  return [...byFunction.values()];
}

// The tree groups check results by category and displays only complexity
// rows in the health view.
export function parseReport(text: string): unknown {
  const report = JSON.parse(text);
  if (report.protocol_version !== 1 || report.schema_version !== 1) {
    throw new Error("Unsupported Fallow report version. Update the Fallow extension.");
  }
  for (const section of [report, report.check, report.dead_code, report.architecture]) {
    if (section && ("total_issues" in section || "total_issues" in (section.summary ?? {}))) {
      throw new Error("This report uses total_issues. Update Fallow to use total_findings.");
    }
  }
  if (Object.hasOwn(report, "dupes") || report.kind === "dupes") {
    throw new Error("This report uses dupes. Update Fallow to use duplication.");
  }
  // A run without the dead-code report has the shared analysis in `architecture`.
  const check = report.dead_code ?? report.architecture;
  if (check) {
    const architecture = report.dead_code ? report.architecture : undefined;
    const keys: Record<string, string> = LEGACY_COLLECTIONS;
    for (const key of Object.values(keys)) check[key] = [];
    for (const row of [...check.findings, ...(architecture?.findings ?? [])] as Row[]) {
      const key = row.rule === "missing-suppression-reason" ? "stale_suppressions" : keys[row.rule];
      if (key) check[key].push(expand(row));
    }
    check.summary.by_rule = { ...check.summary.by_rule, ...architecture?.summary.by_rule };
    report.check = check;
    if (report._meta)
      report._meta.check = report.dead_code ? report._meta.dead_code : report._meta.architecture;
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
    report.findings = oneRowPerFunction(report.findings);
  }
  if (report.kind === "security" && report.findings)
    report.security_findings = report.findings.map(expand);
  return report;
}
