import type { CombinedOutput, SecurityOutput } from "../src/generated/output-contract.js";

const envelope = {
  protocol_version: 1,
  schema_version: 1,
  version: "4.0.0",
  elapsed_ms: 0,
  exit_code: 0,
  type_aware: { enabled: false, version: null },
} as const;

const orphan = { path: "src/orphan.ts" };
const index = { path: "src/index.ts", line: 1, col: 0 };
const manifest = { path: "package.json", line: 1 };
const deadCodeCounts = { "unused-file": 1, "unused-export": 1, "unused-optional-dependency": 1 };
const cloneCounts = { "code-duplication": 1 };

export const combinedReport = {
  ...envelope,
  kind: "combined",
  summary: { by_rule: { ...deadCodeCounts, ...cloneCounts }, total_findings: 4 },
  dead_code: {
    schema_version: 1,
    version: envelope.version,
    elapsed_ms: 0,
    total_findings: 3,
    summary: {
      by_rule: deadCodeCounts,
      total_findings: 3,
      unused_files: 1,
      unused_exports: 1,
      unused_types: 0,
      private_type_leaks: 0,
      deprecated_exports_in_use: 0,
      unused_dependencies: 1,
      unused_enum_members: 0,
      unused_class_members: 0,
      unresolved_imports: 0,
      unlisted_dependencies: 0,
      duplicate_exports: 0,
      type_only_dependencies: 0,
      test_only_dependencies: 0,
      dev_dependencies_in_production: 0,
      stale_suppressions: 0,
      unused_catalog_entries: 0,
      empty_catalog_groups: 0,
      unresolved_catalog_references: 0,
      unused_dependency_overrides: 0,
      misconfigured_dependency_overrides: 0,
    },
    findings: [
      {
        rule: "unused-file",
        finding_id: "unused-file:orphan",
        location: orphan,
        severity: "warn",
        actions: [],
        details: orphan,
      },
      {
        rule: "unused-export",
        finding_id: "unused-export:unusedExport",
        location: index,
        severity: "warn",
        actions: [],
        details: {
          ...index,
          export_name: "unusedExport",
          is_type_only: false,
          is_re_export: false,
          span_start: 0,
        },
      },
      {
        rule: "unused-optional-dependency",
        finding_id: "unused-optional-dependency:fsevents",
        location: manifest,
        severity: "warn",
        actions: [],
        details: { ...manifest, package_name: "fsevents", location: "optionalDependencies" },
      },
    ],
  },
  architecture: {
    schema_version: 1,
    total_findings: 0,
    summary: {
      total_findings: 0,
      circular_dependencies: 0,
      re_export_cycles: 0,
      package_cycles: 0,
      boundary_violations: 0,
      boundary_coverage_violations: 0,
      boundary_call_violations: 0,
      policy_violations: 0,
      by_rule: {},
    },
    findings: [],
  },
  duplication: {
    schema_version: 1,
    summary: { by_rule: cloneCounts, total_findings: 1 },
    findings: [
      {
        rule: "code-duplication",
        finding_id: "code-duplication:duplicateName",
        location: { path: "src/first.ts", line: 1, col: 0 },
        severity: "warn",
        actions: [],
        details: {
          instances: [
            { file: "src/first.ts", start_line: 1, end_line: 1, start_col: 0, end_col: 31 },
            { file: "src/second.ts", start_line: 7, end_line: 7, start_col: 0, end_col: 31 },
          ],
          token_count: 6,
          line_count: 1,
          fingerprint: "duplicateName",
          spread: 2,
        },
      },
    ],
    near_clone_groups: [],
    clone_families: [],
    stats: {
      total_files: 4,
      files_with_clones: 2,
      total_lines: 10,
      duplicated_lines: 2,
      total_tokens: 24,
      duplicated_tokens: 12,
      clone_groups: 1,
      clone_families: 0,
      clone_instances: 2,
      duplication_percentage: 20,
    },
  },
} satisfies CombinedOutput;

export const securityReport = {
  ...envelope,
  kind: "security",
  config: {
    rules: { "dangerous-html": { configured: null, effective: "warn", opt_in: false } },
    candidates: [],
  },
  summary: { by_rule: { "dangerous-html": 1 }, total_findings: 1 },
  findings: [
    {
      rule: "dangerous-html",
      finding_id: "dangerous-html:fixture",
      location: index,
      severity: "low",
      actions: [],
      details: {
        ...index,
        kind: "tainted-sink",
        category: "dangerous-html",
        cwe: 79,
        severity: "low",
        evidence: "untrusted input reaches innerHTML",
        trace: [],
        candidate: {
          sink: { ...index, category: "dangerous-html", cwe: 79 },
          boundary: { client_server: false, cross_module: false },
        },
      },
    },
  ],
  unresolved_edge_files: 0,
  unresolved_callee_sites: 0,
} satisfies SecurityOutput;
