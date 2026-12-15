import { RESULT_KEYS } from "./generated/rules.js";
import type * as Wire from "./generated/output-contract.js";

type CheckRow = Wire.CheckFinding;
type CheckRows = {
  [R in keyof typeof RESULT_KEYS as (typeof RESULT_KEYS)[R]]: Array<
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
        : RESULT_KEYS[rule as keyof typeof RESULT_KEYS];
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
    const keys: Record<string, string> = RESULT_KEYS;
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
      .filter((row: Row) => row.rule === "complexity" || row.rule === "file-lines")
      .map(expand);
  }
  if (report.kind === "security" && report.findings)
    report.security_findings = report.findings.map(expand);
  return report;
}
