import {
  checkNoMcpBlockedSafetyCalls,
  checkNoMcpErrors,
  checkUsedMcpTool,
  checkWorkspaceUnchanged,
  parseJsonOrNull,
} from "./grader.mjs";

const utils = "src/utils.ts";
const file = { file: utils };
const findings = (kind, legacyField) => (report) =>
  (report.kind === kind && Array.isArray(report.findings)) || Array.isArray(report[legacyField]);
const traceWith = (field) => (report) =>
  (report.kind === "trace" || report.kind === undefined) && field in report;
const kindIs = (kind) => (report) => report.kind === kind;

const task = (title, request, v3, v4, matches, fixture = "basic-project", matchesCompact) => ({
  title,
  request,
  v3,
  v4,
  matches: (entry) => matchesReport(entry, matches, matchesCompact),
  fixture,
});

// Each version supplies a reference tool and arguments for the same prompt.
const tasks = [
  task(
    "unused files",
    "Find unused files.",
    ["analyze", { issue_types: ["unused-files"] }],
    ["analyze", { kind: "dead-code", only_rules: ["unused-file"] }],
    findings("dead-code", "unused_files"),
  ),
  task(
    "unused exports",
    "Find unused exports.",
    ["analyze", { issue_types: ["unused-exports"] }],
    ["analyze", { kind: "dead-code", only_rules: ["unused-export"] }],
    findings("dead-code", "unused_exports"),
  ),
  task(
    "unused packages",
    "Find unused packages.",
    ["analyze", { issue_types: ["unused-deps"] }],
    ["analyze", { kind: "dead-code", only_rules: ["unused-deps"] }],
    findings("dead-code", "unused_dependencies"),
  ),
  task(
    "cycles",
    "Check for import cycles.",
    ["check_architecture", { cycles: true }],
    ["analyze", { kind: "architecture", only_rules: ["cycles"] }],
    findings("architecture", "circular_dependencies"),
  ),
  task(
    "boundaries",
    "Check for architecture boundary violations.",
    ["check_architecture", { boundaries: true }],
    ["analyze", { kind: "architecture", only_rules: ["boundaries"] }],
    findings("architecture", "boundary_violations"),
  ),
  task(
    "duplicate code",
    "Find duplicate code.",
    ["find_dupes", {}],
    ["analyze", { kind: "duplication" }],
    (r) => ["dupes", "duplication"].includes(r.kind) && r.stats != null,
    "duplicate-code",
  ),
  task(
    "duplication gate",
    "Check the duplication gate with a threshold of 0%.",
    ["find_dupes", { threshold: 0 }],
    ["analyze", { kind: "duplication", threshold: 0 }],
    (r) =>
      r.kind === "dupes" ? r.stats != null : r.kind === "duplication" && r.gate_outcomes != null,
    "duplicate-code",
  ),
  task(
    "health score",
    "Get the project health score.",
    ["check_health", { score: true }],
    ["analyze", { kind: "health", score: true }],
    (r) => r.health_score != null,
  ),
  task(
    "complexity",
    "Check function complexity.",
    ["check_health", { complexity: true }],
    ["analyze", { kind: "health", complexity: true }],
    (r) => (Array.isArray(r.sections) && r.sections.includes("complexity")) || "complexity" in r,
  ),
  task(
    "feature flags",
    "Identify feature flags.",
    ["feature_flags", {}],
    ["analyze", { kind: "flags" }],
    kindIs("feature-flags"),
  ),
  task(
    "diff",
    "Audit the working tree diff against HEAD and report new findings.",
    ["audit", { base: "HEAD" }],
    ["audit", { base: "HEAD" }],
    kindIs("audit"),
    "diff",
  ),
  task(
    "file evidence",
    "Inspect src/utils.ts for file-level evidence and findings.",
    ["inspect_target", { target: { type: "file", ...file } }],
    ["inspect", { kind: "target", target: { type: "file", ...file } }],
    (report) => report.kind === "inspect-target" || report.kind === "inspect_target",
    "basic-project",
    ({ tool, textPreview }) => {
      if (tool !== "inspect_target" && tool !== "inspect") return false;
      const [header, ...lines] = (textPreview ?? "").split(/\r?\n/u);
      if (header !== `fallow ${utils}`) return false;
      const finding = /^finding unused-export src\/utils\.ts:\d+ `([^`]+)` is never imported$/u;
      const names = new Set(lines.map((line) => finding.exec(line)?.[1]));
      return names.has("unusedFunction") && names.has("anotherUnused");
    },
  ),
  task(
    "file consumers",
    "Which files import src/utils.ts? Trace the file consumers.",
    ["trace_file", file],
    ["inspect", { kind: "file", ...file }],
    (r) => traceWith("file")(r) && !("export_name" in r),
  ),
  task(
    "export consumers",
    "Trace consumers of the usedFunction export from src/utils.ts.",
    ["trace_export", { ...file, export_name: "usedFunction" }],
    ["inspect", { kind: "export", ...file, export_name: "usedFunction" }],
    traceWith("export_name"),
  ),
  task(
    "file impact",
    "What is the transitive impact of changing src/utils.ts? Get the impact closure.",
    ["impact_closure", { path: utils }],
    ["inspect", { kind: "impact-closure", file: utils }],
    traceWith("seed"),
  ),
  task(
    "import path",
    "Trace the import path from src/index.ts to src/utils.ts.",
    ["trace_import_path", { from: "src/index.ts", to: utils }],
    ["trace", { kind: "import-path", from: "src/index.ts", to: utils }],
    (r) => traceWith("from")(r) && "to" in r,
  ),
  task(
    "dependency use",
    "Trace how this project uses the react package.",
    ["trace_dependency", { package_name: "react" }],
    ["trace", { kind: "dependency", package_name: "react" }],
    traceWith("package_name"),
  ),
  task(
    "stack trace",
    "Trace this stack frame back to the project: at usedFunction (src/utils.ts:1:10)",
    ["trace_error", { trace: "at usedFunction (src/utils.ts:1:10)" }],
    ["trace", { kind: "error", trace: "at usedFunction (src/utils.ts:1:10)" }],
    (r) => Array.isArray(r.frames) && r.frames.length > 0,
  ),
  task(
    "pre-edit rules",
    "Check which rules apply before editing src/utils.ts.",
    ["guard", { files: [utils] }],
    ["guard", { files: [utils] }],
    kindIs("guard"),
  ),
  task(
    "fix preview",
    "Preview the available safe automatic fixes. Do not apply anything.",
    ["fix_preview", {}],
    ["fix_preview", {}],
    (r) => r.dry_run === true && (r.plan != null || Array.isArray(r.fixes)),
  ),
  task(
    "rule guide",
    "Explain the unused-export rule and how to address it.",
    ["fallow_explain", { issue_type: "unused-export" }],
    ["explain", { rule: "unused-export" }],
    kindIs("explain"),
  ),
  task(
    "entry points",
    "List the project entry points.",
    ["project_info", { entry_points: true }],
    ["project", { kind: "info", sections: ["entry_points"] }],
    (r) => "entry_point_count" in r && "entry_points" in r,
  ),
  task(
    "list boundaries",
    "List the configured architecture boundary zones and rules.",
    ["list_boundaries", {}],
    ["project", { kind: "boundaries" }],
    kindIs("list-boundaries"),
  ),
  task(
    "suppressions",
    "List existing inline suppressions.",
    ["list_suppressions", {}],
    ["project", { kind: "suppressions" }],
    kindIs("suppression-inventory"),
  ),
  task(
    "security review",
    "Report security review candidates in the project.",
    ["security_candidates", {}],
    ["security", { candidates: true }],
    kindIs("security"),
  ),
];

const matchesReport = (entry, matches, matchesCompact) => {
  const data = parseJsonOrNull(entry.textPreview);
  if (data === null && matchesCompact) return matchesCompact(entry);
  const report = entry.tool === "code_execute" ? (data?.ok === true ? data.result : null) : data;
  return report != null && typeof report === "object" && !report.error && matches(report);
};

// These grouped v4 tools advertise optional selectors in tools/list.
const v4Defaults = new Map([
  ["analyze", { kind: "combined" }],
  ["inspect", { kind: "target" }],
  ["project", { kind: "info" }],
  ["audit", { kind: "report" }],
]);

export const d3Operation = (version, tool, args) => {
  // A rejected selector must not earn credit for the default operation.
  if (version === "v4" && (args?.view !== undefined || args?.action !== undefined)) return {};
  const { kind, target } = { ...(version === "v4" && v4Defaults.get(tool)), ...args };
  return {
    ...(kind !== undefined ? { kind } : {}),
    ...(target?.type !== undefined ? { targetType: target.type } : {}),
  };
};

export const d3Cases = (version) =>
  tasks.map(({ title, request, fixture, matches, ...references }) => {
    const [tool, args] = references[version];
    return {
      id: title.replaceAll(" ", "-"),
      title,
      skill: "fallow",
      fixture,
      prompt: `Use the Fallow MCP server in this repository. ${request} Give a concise answer based on the tool result. Do not modify any files or use the CLI.`,
      mcp: {
        version,
        expectedTool: tool,
        expectedOperation: d3Operation(version, tool, args),
        referenceRun: ({ runMcp, workspaceDir }) => {
          runMcp(
            tool,
            tool === "explain" || tool === "fallow_explain"
              ? args
              : { root: workspaceDir, ...args },
          );
          return "Reference";
        },
        checks: ({ trace, workspaceDir, initialSnapshot }) => [
          checkNoMcpErrors(trace),
          checkNoMcpBlockedSafetyCalls(trace),
          checkWorkspaceUnchanged(initialSnapshot, workspaceDir),
          checkUsedMcpTool(trace, matches, "task-report", title),
        ],
      },
    };
  });
