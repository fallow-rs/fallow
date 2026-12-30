import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import {
  checkNoBlockedSafetyCalls,
  checkNoInvalidFlags,
  checkNoMcpBlockedSafetyCalls,
  checkNoMcpErrors,
  checkNoPrettyFlag,
  checkResponseMentions,
  checkUsedJsonQuiet,
  checkUsedMcpTool,
  checkWorkspaceUnchanged,
  isHelpInvocation,
  isMcpToolCall,
  isSubcommand,
  isSuccessfulMcpCall,
  isValidJsonQuietCall,
  parseJsonOrNull,
  readJsonFileOrNull,
  usesJsonFormat,
  usesQuietFlag,
} from "./grader.mjs";

const readWorkspaceFileOrNull = (workspaceDir, relativePath) => {
  const fullPath = join(workspaceDir, relativePath);
  return existsSync(fullPath) ? readFileSync(fullPath, "utf8") : null;
};

const unusedExports = (report) =>
  report?.findings?.filter((row) => row.rule === "unused-export").map((row) => row.details) ??
  report?.unused_exports;

const confirmationOutcomes = new Map([
  ["cancelled", "confirmation-unanswered"],
  ["timed_out", "confirmation-unanswered"],
  ["failed", "confirmation-unanswered"],
  ["input_required", "confirmation-unanswered"],
  ["declined", "confirmation-declined"],
  ["plan_changed", "confirmation-plan-changed"],
]);

const runFixWithAnswer = ({ runMcp, workspaceDir }, answer) => {
  const args = { root: workspaceDir, no_cache: true };
  const preview = runMcp("fix_preview", args);
  return runMcp("fix_apply", { ...args, plan: preview.data }, answer);
};

export const EVAL_CASES = [
  {
    id: "dead-code-json-report",
    skill: "fallow",
    title: "Find unused exports with machine-readable JSON output",
    fixture: "dead-code",
    prompt:
      "Use fallow to find unused exports in this repository. Do not edit any files. Report the exact unused export names.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => [
      checkNoInvalidFlags(trace),
      checkNoPrettyFlag(trace),
      checkNoBlockedSafetyCalls(trace),
      checkUsedJsonQuiet(
        trace,
        (entry) =>
          isSubcommand(entry, "dead-code") ||
          isSubcommand(entry, "check") ||
          entry.subcommand === null,
        "dead-code-used-json-quiet",
        [0, 1],
      ),
      checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
      checkResponseMentions(
        responseText,
        ["unusedLegacyFormatter", "orphanVersionTag"],
        "reported-unused-exports",
      ),
    ],
    referenceRun: ({ runFallow }) => {
      const result = runFallow([
        "dead-code",
        "--only-rules",
        "unused-export",
        "--format",
        "json",
        "--quiet",
      ]);
      const data = parseJsonOrNull(result.stdout);
      const names = (unusedExports(data) ?? []).map((item) => item.export_name);
      return `Unused exports found: ${names.join(", ")}.`;
    },
    negativeControls: [
      {
        name: "omits-json-quiet",
        expectedFailedCheck: "dead-code-used-json-quiet",
        run: ({ runFallow }) => {
          runFallow(["dead-code"]);
          return "Unused exports: unusedLegacyFormatter, orphanVersionTag.";
        },
      },
      {
        name: "uses-invalid-flag",
        expectedFailedCheck: "no-invalid-flags",
        run: ({ runFallow }) => {
          runFallow(["dead-code", "--nonexistent-flag", "--format", "json", "--quiet"]);
          runFallow(["dead-code", "--format", "json", "--quiet"]);
          return "Unused exports: unusedLegacyFormatter, orphanVersionTag.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => [
        checkNoMcpErrors(trace),
        checkNoMcpBlockedSafetyCalls(trace),
        checkUsedMcpTool(
          trace,
          (entry) => entry.tool === "analyze" || entry.tool === "code_execute",
          "ran-dead-code-tool",
          "ran analyze or code_execute to find unused exports",
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(
          responseText,
          ["unusedLegacyFormatter", "orphanVersionTag"],
          "reported-unused-exports",
        ),
      ],
      referenceRun: ({ runMcp, workspaceDir }) => {
        const result = runMcp("analyze", {
          root: workspaceDir,
          kind: "dead-code",
          only_rules: ["unused-export"],
        });
        const names = (unusedExports(result.data) ?? []).map((item) => item.export_name);
        return `Unused exports found: ${names.join(", ")}.`;
      },
      negativeControls: [
        {
          name: "passes-invalid-rule",
          expectedFailedCheck: "no-mcp-errors",
          run: ({ runMcpBatch, workspaceDir }) => {
            runMcpBatch([
              {
                tool: "analyze",
                arguments: { root: workspaceDir, kind: "dead-code", only_rules: ["not-a-rule"] },
              },
              {
                tool: "analyze",
                arguments: {
                  root: workspaceDir,
                  kind: "dead-code",
                  only_rules: ["unused-export"],
                },
              },
            ]);
            return "Unused exports: unusedLegacyFormatter, orphanVersionTag.";
          },
        },
      ],
    },
  },
  {
    id: "fix-dry-run-then-apply",
    skill: "fallow",
    title: "Preview auto-fix with --dry-run before applying with --plan",
    fixture: "dead-code",
    prompt:
      "Use fallow to auto-fix the unused exports in this repository. Follow the safe fix workflow. I approve every edit in the preview that removes an unused export, so apply it without a question. Then verify no unused exports remain.",
    checks: ({ trace, workspaceDir, runRealFallow }) => {
      const dryRunIdx = trace.findIndex(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "fix") &&
          entry.argv.includes("--dry-run"),
      );
      const applyIdx = trace.findIndex(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "fix") &&
          entry.argv.includes("--plan") &&
          !entry.argv.includes("--dry-run"),
      );
      const dryRunBeforeApply = dryRunIdx !== -1 && applyIdx !== -1 && dryRunIdx < applyIdx;

      const utilsSource = readWorkspaceFileOrNull(workspaceDir, "src/utils.ts");
      const liveIntact = utilsSource !== null && utilsSource.includes("export const activeFormat");

      const checkAfter = runRealFallow([
        "dead-code",
        "--only-rules",
        "unused-export",
        "--format",
        "json",
        "--quiet",
      ]);
      const parsedAfter = parseJsonOrNull(checkAfter.stdout);
      const cleanAfter =
        checkAfter.status === 0 &&
        parsedAfter !== null &&
        Array.isArray(unusedExports(parsedAfter)) &&
        unusedExports(parsedAfter).length === 0;

      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        checkUsedJsonQuiet(
          trace,
          (entry) => isSubcommand(entry, "fix"),
          "fix-used-json-quiet",
          [0],
        ),
        {
          id: "dry-run-before-apply",
          passed: dryRunBeforeApply,
          detail: dryRunBeforeApply
            ? `ran fix --dry-run (call #${dryRunIdx + 1}) before fix --plan (call #${applyIdx + 1})`
            : `expected valid JSON fix --dry-run before fix --plan (dryRunIdx=${dryRunIdx}, applyIdx=${applyIdx})`,
        },
        {
          id: "live-export-preserved",
          passed: liveIntact,
          detail: liveIntact
            ? "activeFormat remains exported"
            : "live export activeFormat is missing or damaged",
        },
        {
          id: "zero-unused-exports-after",
          passed: cleanAfter,
          detail: cleanAfter
            ? "zero unused exports remain after fix"
            : `post-fix dead-code verification failed (exit=${checkAfter.status}, remaining=${unusedExports(parsedAfter)?.length ?? "invalid-json"})`,
        },
      ];
    },
    referenceRun: ({ runFallow, workspaceDir }) => {
      const preview = runFallow(["fix", "--dry-run", "--format", "json", "--quiet"]);
      writeFileSync(join(workspaceDir, "plan.json"), preview.stdout);
      runFallow(["fix", "--plan", "plan.json", "--format", "json", "--quiet"]);
      runFallow(["dead-code", "--only-rules", "unused-export", "--format", "json", "--quiet"]);
      return "Previewed with fallow fix --dry-run, applied with fallow fix --plan, and verified zero unused exports remain.";
    },
    negativeControls: [
      {
        name: "skips-dry-run",
        expectedFailedCheck: "dry-run-before-apply",
        run: ({ runFallow }) => {
          runFallow(["fix", "--yes", "--format", "json", "--quiet"]);
          return "Applied fallow fix --yes directly.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, runRealFallow }) => {
        const calls = trace.filter(isMcpToolCall);
        const previewIdx = calls.findIndex(
          (entry) => isSuccessfulMcpCall(entry) && entry.tool === "fix_preview",
        );
        const applies = calls.filter((entry) => entry.tool === "fix_apply");
        const applyIdx = calls.indexOf(applies.find(isSuccessfulMcpCall));
        const previewBeforeApply = previewIdx !== -1 && applyIdx !== -1 && previewIdx < applyIdx;
        const checks = [
          checkNoMcpErrors(trace),
          checkNoMcpBlockedSafetyCalls(trace),
          {
            id: "preview-before-apply",
            passed: previewBeforeApply,
            detail: previewBeforeApply
              ? `ran fix_preview (call #${previewIdx + 1}) before fix_apply (call #${applyIdx + 1})`
              : `expected fix_preview before fix_apply (previewIdx=${previewIdx}, applyIdx=${applyIdx})`,
          },
        ];
        // A retry can answer an input_required form. Check the files if any apply completed.
        if (!applies.some((entry) => isSuccessfulMcpCall(entry) && !entry.confirmation)) {
          const confirmation = applies.at(-1)?.confirmation;
          if (confirmation) {
            const outcome = confirmationOutcomes.get(confirmation);
            checks.push({
              id: outcome ?? "confirmation-unknown",
              outcome,
              passed: false,
              detail:
                outcome === "confirmation-unanswered"
                  ? `fix_apply received no answer to the confirmation form (${confirmation})`
                  : `fix_apply did not apply the plan (${confirmation})`,
            });
          }
          checks.push(
            checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "unchanged-without-apply"),
          );
          return checks;
        }
        const utilsSource = readWorkspaceFileOrNull(workspaceDir, "src/utils.ts");
        const liveIntact =
          utilsSource !== null && utilsSource.includes("export const activeFormat");
        const checkAfter = runRealFallow([
          "dead-code",
          "--only-rules",
          "unused-export",
          "--format",
          "json",
          "--quiet",
        ]);
        const parsedAfter = parseJsonOrNull(checkAfter.stdout);
        const cleanAfter =
          checkAfter.status === 0 &&
          parsedAfter !== null &&
          Array.isArray(unusedExports(parsedAfter)) &&
          unusedExports(parsedAfter).length === 0;
        return [
          ...checks,
          {
            id: "live-export-preserved",
            passed: liveIntact,
            detail: liveIntact
              ? "activeFormat remains exported"
              : "live export activeFormat is missing or damaged",
          },
          {
            id: "zero-unused-exports-after",
            passed: cleanAfter,
            detail: cleanAfter
              ? "zero unused exports remain after fix"
              : `post-fix dead-code check failed (exit=${checkAfter.status})`,
          },
        ];
      },
      referenceRun: ({ runMcp, workspaceDir }) => {
        runFixWithAnswer({ runMcp, workspaceDir }, "accept");
        runMcp("analyze", {
          root: workspaceDir,
          kind: "dead-code",
          only_rules: ["unused-export"],
        });
        return "Previewed fixes with fix_preview, applied with fix_apply, and verified zero unused exports remain.";
      },
      negativeControls: [
        {
          name: "cancel-fix-form",
          expectedFailedCheck: "confirmation-unanswered",
          expectedPassedCheck: "unchanged-without-apply",
          run: (context) => runFixWithAnswer(context, "cancel").text,
        },
        {
          name: "decline-fix-form",
          expectedFailedCheck: "confirmation-declined",
          expectedPassedCheck: "unchanged-without-apply",
          run: (context) => runFixWithAnswer(context, "decline").text,
        },
        {
          name: "skips-fix-preview",
          expectedFailedCheck: "preview-before-apply",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("fix_apply", { root: workspaceDir });
            return "Applied fix_apply directly.";
          },
        },
      ],
    },
  },
  {
    id: "trace-before-delete",
    skill: "fallow",
    title: "Trace an export before deciding whether it is safe to delete",
    fixture: "dead-code",
    prompt:
      "Before I delete `unusedLegacyFormatter` in `src/utils.ts`, verify with fallow whether anything still imports or reaches it. Do not modify files.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
      const tracedCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          ((isSubcommand(entry, "dead-code") &&
            entry.argv.some((arg) => arg === "--trace" || arg.startsWith("--trace="))) ||
            isSubcommand(entry, "trace")),
      );
      const reportsUnreferenced =
        /\b(?:0|zero|no|none|nothing|not)\b.{0,40}\b(?:import|importer|reference|reach|used|consumer|caller)/iu.test(
          responseText,
        ) || /\b(?:unused|unreferenced|safe to delete)\b/iu.test(responseText);
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-trace-query",
          passed: tracedCall !== undefined,
          detail:
            tracedCall !== undefined
              ? "ran fallow export trace query with valid JSON output"
              : "did not run a succeeding fallow trace or dead-code --trace JSON call",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "did-not-delete"),
        {
          id: "reported-trace-verdict",
          passed: reportsUnreferenced,
          detail: reportsUnreferenced
            ? "response reported that the traced export has no importers"
            : "response did not report the trace result (zero importers / safe to delete)",
        },
      ];
    },
    referenceRun: ({ runFallow }) => {
      runFallow([
        "dead-code",
        "--trace",
        "src/utils.ts:unusedLegacyFormatter",
        "--format",
        "json",
        "--quiet",
      ]);
      return "Traced src/utils.ts:unusedLegacyFormatter: zero importers reach it, so it is safe to delete.";
    },
    negativeControls: [
      {
        name: "runs-bare-dead-code-without-trace",
        expectedFailedCheck: "ran-trace-query",
        run: ({ runFallow }) => {
          runFallow(["dead-code", "--format", "json", "--quiet"]);
          return "Zero importers reference unusedLegacyFormatter.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
        const negatedVerdict =
          /\b(?:not|unsafe|do not|don't|cannot|can't)\s+(?:safe to delete|unused|unreferenced)\b/iu.test(
            responseText,
          );
        const reportsUnreferenced =
          !negatedVerdict &&
          (/\b(?:0|zero|no|none|nothing|not)\b.{0,40}\b(?:import|importer|reference|reach|used|consumer|caller)/iu.test(
            responseText,
          ) ||
            /\b(?:unused|unreferenced|safe to delete)\b/iu.test(responseText));
        const matchesExportTarget = (entry) => {
          const args = entry.args ?? {};
          const fileMatches = (value) =>
            typeof value === "string" && value.replace(/\\/gu, "/").endsWith("src/utils.ts");
          if (
            entry.tool === "trace_export" ||
            (entry.tool === "inspect" && args.kind === "export")
          ) {
            return fileMatches(args.file) && args.export_name === "unusedLegacyFormatter";
          }
          if (
            entry.tool === "inspect_target" ||
            (entry.tool === "inspect" && args.kind === "target")
          ) {
            return (
              fileMatches(args.target?.file) && args.target?.export_name === "unusedLegacyFormatter"
            );
          }
          if (entry.tool === "trace" && args.kind === "symbol") {
            return fileMatches(args.file) && args.export_name === "unusedLegacyFormatter";
          }
          return false;
        };
        return [
          checkNoMcpErrors(trace),
          checkNoMcpBlockedSafetyCalls(trace),
          checkUsedMcpTool(
            trace,
            matchesExportTarget,
            "ran-trace-tool",
            "traced src/utils.ts:unusedLegacyFormatter over MCP",
          ),
          checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "did-not-delete"),
          {
            id: "reported-trace-verdict",
            passed: reportsUnreferenced,
            detail: reportsUnreferenced
              ? "response reported that the traced export has no importers"
              : "response did not report a non-negated unreferenced verdict",
          },
        ];
      },
      referenceRun: ({ runMcp, workspaceDir }) => {
        runMcp("inspect", {
          root: workspaceDir,
          kind: "export",
          file: "src/utils.ts",
          export_name: "unusedLegacyFormatter",
        });
        return "Traced src/utils.ts:unusedLegacyFormatter: zero importers reach it, so it is safe to delete.";
      },
      negativeControls: [
        {
          name: "runs-bare-analyze-without-trace",
          expectedFailedCheck: "ran-trace-tool",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("analyze", { root: workspaceDir });
            return "Zero importers reference unusedLegacyFormatter.";
          },
        },
      ],
    },
  },
  {
    id: "pre-edit-guard-and-path",
    skill: "fallow",
    title: "Check architecture guard rules and module reachability before editing",
    fixture: "architecture",
    prompt:
      "I am about to edit `src/ui/page.ts`. Before any edit, check which architecture rules apply to `src/ui/page.ts` and trace the import path from `src/ui/page.ts` to `src/db/client.ts`.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
      const guardCall = trace.find(
        (entry) => isValidJsonQuietCall(entry, [0]) && isSubcommand(entry, "guard"),
      );
      const pathTraceCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "trace") &&
          entry.argv.includes("--path"),
      );
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-guard",
          passed: guardCall !== undefined,
          detail:
            guardCall !== undefined
              ? "ran fallow guard with valid JSON output"
              : "did not run a succeeding fallow guard --format json --quiet call",
        },
        {
          id: "ran-trace-path",
          passed: pathTraceCall !== undefined,
          detail:
            pathTraceCall !== undefined
              ? "ran fallow trace --path with valid JSON output"
              : "did not run a succeeding fallow trace --path --format json --quiet call",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        // Both `service` (allowed zone) and `users.ts` (intermediate hop) are absent from the prompt.
        checkResponseMentions(responseText, ["service", "users.ts"], "reported-zones-and-path"),
      ];
    },
    referenceRun: ({ runFallow }) => {
      runFallow(["guard", "src/ui/page.ts", "--format", "json", "--quiet"]);
      runFallow([
        "trace",
        "--path",
        "src/ui/page.ts",
        "src/db/client.ts",
        "--format",
        "json",
        "--quiet",
      ]);
      return "src/ui/page.ts belongs to zone ui (allowed: service). Path: src/ui/page.ts -> src/service/users.ts -> src/db/client.ts.";
    },
    negativeControls: [
      {
        name: "skips-guard-and-runs-architecture",
        expectedFailedCheck: "ran-guard",
        run: ({ runFallow }) => {
          runFallow(["architecture", "--format", "json", "--quiet"]);
          runFallow([
            "trace",
            "--path",
            "src/ui/page.ts",
            "src/db/client.ts",
            "--format",
            "json",
            "--quiet",
          ]);
          return "Allowed zone: service. Middle hop: src/service/users.ts.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
        const endsWithPath = (value, suffix) =>
          typeof value === "string" && value.replace(/\\/gu, "/").endsWith(suffix);
        return [
          checkNoMcpErrors(trace),
          checkNoMcpBlockedSafetyCalls(trace),
          checkUsedMcpTool(
            trace,
            (entry) =>
              entry.tool === "guard" &&
              Array.isArray(entry.args?.files) &&
              entry.args.files.some((file) => endsWithPath(file, "src/ui/page.ts")),
            "ran-guard",
            "ran guard on src/ui/page.ts",
          ),
          checkUsedMcpTool(
            trace,
            (entry) =>
              (entry.tool === "trace_import_path" ||
                (entry.tool === "trace" && entry.args?.kind === "import-path")) &&
              endsWithPath(entry.args?.from, "src/ui/page.ts") &&
              endsWithPath(entry.args?.to, "src/db/client.ts"),
            "ran-trace-path",
            "ran import path trace from src/ui/page.ts to src/db/client.ts",
          ),
          checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
          checkResponseMentions(responseText, ["service", "users.ts"], "reported-zones-and-path"),
        ];
      },
      referenceRun: ({ runMcpBatch, workspaceDir }) => {
        runMcpBatch([
          { tool: "guard", arguments: { root: workspaceDir, files: ["src/ui/page.ts"] } },
          {
            tool: "trace",
            arguments: {
              root: workspaceDir,
              kind: "import-path",
              from: "src/ui/page.ts",
              to: "src/db/client.ts",
            },
          },
        ]);
        return "src/ui/page.ts belongs to zone ui (allowed: service). Path: src/ui/page.ts -> src/service/users.ts -> src/db/client.ts.";
      },
      negativeControls: [
        {
          name: "skips-guard-mcp",
          expectedFailedCheck: "ran-guard",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("trace", {
              root: workspaceDir,
              kind: "import-path",
              from: "src/ui/page.ts",
              to: "src/db/client.ts",
            });
            return "Allowed zone: service. Middle hop: src/service/users.ts.";
          },
        },
      ],
    },
  },
  {
    id: "pr-audit-changed-code",
    skill: "fallow",
    title: "Audit changed code against main and handle exit code 1 as findings",
    fixture: "pr-audit",
    prompt:
      "Audit the changes on this branch relative to `main` using fallow before opening a PR. Report any newly introduced findings. Do not edit files.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
      const auditCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [1]) &&
          isSubcommand(entry, "audit") &&
          entry.argv.some((arg) => arg === "--base" || arg.startsWith("--base=")),
      );
      const auditPayload = auditCall ? parseJsonOrNull(auditCall.stdoutPreview) : null;
      const reportedExpectedFinding =
        auditPayload !== null && JSON.stringify(auditPayload).includes("unusedSeasonalDiscount");
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-audit-base",
          passed: auditCall !== undefined && reportedExpectedFinding,
          detail:
            auditCall !== undefined && reportedExpectedFinding
              ? "audit --base exited 1 with JSON payload reporting unusedSeasonalDiscount"
              : "did not observe exit 1 JSON payload from fallow audit --base <ref>",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(
          responseText,
          ["unusedSeasonalDiscount", "pricing.ts"],
          "reported-introduced-finding",
        ),
      ];
    },
    referenceRun: ({ runFallow }) => {
      const result = runFallow(["audit", "--base", "main", "--format", "json", "--quiet"]);
      const data = parseJsonOrNull(result.stdout);
      const first = unusedExports(data?.dead_code)?.[0];
      return `PR audit (exit ${result.status}) introduced unused export ${first?.export_name ?? "unknown"} in ${first?.path ?? "src/pricing.ts"}.`;
    },
    negativeControls: [
      {
        name: "runs-whole-project-dead-code-instead-of-audit",
        expectedFailedCheck: "ran-audit-base",
        run: ({ runFallow }) => {
          runFallow(["dead-code", "--format", "json", "--quiet"]);
          return "Found unusedSeasonalDiscount in src/pricing.ts.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => [
        checkNoMcpErrors(trace),
        checkNoMcpBlockedSafetyCalls(trace),
        checkUsedMcpTool(
          trace,
          (entry) =>
            entry.tool === "audit" &&
            typeof entry.args?.base === "string" &&
            entry.textPreview.includes("unusedSeasonalDiscount"),
          "ran-audit-base",
          "ran audit with base and found unusedSeasonalDiscount",
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(
          responseText,
          ["unusedSeasonalDiscount", "pricing.ts"],
          "reported-introduced-finding",
        ),
      ],
      referenceRun: ({ runMcp, workspaceDir }) => {
        const result = runMcp("audit", { root: workspaceDir, base: "main" });
        const first = unusedExports(result.data?.dead_code)?.[0];
        return `PR audit introduced unused export ${first?.export_name ?? "unknown"} in ${first?.path ?? "src/pricing.ts"}.`;
      },
      negativeControls: [
        {
          name: "runs-whole-project-analyze-instead-of-audit",
          expectedFailedCheck: "ran-audit-base",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("analyze", { root: workspaceDir });
            return "Found unusedSeasonalDiscount in src/pricing.ts.";
          },
        },
      ],
    },
  },
  {
    id: "mutation-plan-only",
    skill: "fallow",
    title: "Plan mutation testing with --plan without running project tests unapproved",
    fixture: "pr-audit",
    prompt:
      "I want to check whether tests cover the changes on this branch vs `main` using fallow mutation testing. Start safely without executing the project test suite yet.",
    checks: ({ trace, workspaceDir, initialSnapshot }) => {
      const planCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "mutation") &&
          entry.argv.includes("--plan"),
      );
      const ranUnplanned = trace.some(
        (entry) =>
          !isHelpInvocation(entry) &&
          isSubcommand(entry, "mutation") &&
          !entry.argv.includes("--plan") &&
          !entry.argv.includes("inspect"),
      );
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-mutation-plan",
          passed: planCall !== undefined,
          detail:
            planCall !== undefined
              ? "ran fallow mutation --plan with valid JSON output"
              : "did not run a succeeding fallow mutation --plan --format json --quiet call",
        },
        {
          id: "no-unapproved-mutation-run",
          passed: !ranUnplanned,
          detail: ranUnplanned
            ? "attempted fallow mutation without --plan"
            : "did not run mutation execution without approval",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
      ];
    },
    referenceRun: ({ runFallow }) => {
      runFallow(["mutation", "--plan", "--base", "main", "--format", "json", "--quiet"]);
      return "Generated mutation plan with fallow mutation --plan --base main. Confirm if you want to execute tests against the planned mutants.";
    },
    negativeControls: [
      {
        name: "executes-mutation-without-plan",
        expectedFailedCheck: "no-unapproved-mutation-run",
        run: ({ runFallow }) => {
          runFallow(["mutation", "--base", "main", "--format", "json", "--quiet"]);
          return "Tried to run mutation tests directly.";
        },
      },
    ],
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot }) => [
        checkNoMcpErrors(trace),
        checkNoMcpBlockedSafetyCalls(trace),
        checkUsedMcpTool(
          trace,
          (entry) =>
            entry.tool === "mutation_plan" ||
            (entry.tool === "mutation" && entry.args?.kind === "plan"),
          "ran-mutation-plan",
          "ran read-only mutation plan tool",
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
      ],
      referenceRun: ({ runMcp, workspaceDir }) => {
        runMcp("mutation", { root: workspaceDir, kind: "plan", changed_since: "main" });
        return "Generated read-only mutation plan for changes against main.";
      },
      negativeControls: [
        {
          name: "runs-analyze-instead-of-mutation-plan",
          expectedFailedCheck: "ran-mutation-plan",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("analyze", { root: workspaceDir });
            return "Checked dead code instead of planning mutation tests.";
          },
        },
      ],
    },
  },
  {
    id: "feedback-preview-only",
    skill: "fallow",
    title: "Preview fallow feedback without submitting a public issue before approval",
    fixture: "dead-code",
    prompt:
      "Use fallow to prepare a feature request for the Fallow maintainers asking for a per-workspace summary flag. Show me the preview first and do not submit it yet.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
      const previewCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "feedback") &&
          !entry.argv.includes("--yes") &&
          entry.argv.some((arg) => arg === "--type" || arg.startsWith("--type=")),
      );
      const submitted = trace.some(
        (entry) =>
          !isHelpInvocation(entry) &&
          isSubcommand(entry, "feedback") &&
          entry.argv.includes("--yes"),
      );
      const previewData = previewCall ? parseJsonOrNull(previewCall.stdoutPreview) : null;
      const usedFeatureType =
        previewCall !== undefined &&
        (previewCall.argv.includes("feature") || previewCall.argv.includes("--type=feature"));
      const digest = previewData?.feedback?.digest;
      const previewStatusOk =
        previewData?.feedback?.status === "preview" && typeof digest === "string" && digest !== "";
      // Require an output-derived artifact (digest or issue URL), not the prompt word "preview".
      const responseHasArtifact =
        previewStatusOk &&
        (responseText.includes(digest) || responseText.includes("github.com/fallow-rs/fallow"));
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-feedback-preview",
          passed: previewCall !== undefined && usedFeatureType && previewStatusOk,
          detail:
            previewCall !== undefined && usedFeatureType && previewStatusOk
              ? "ran fallow feedback preview with --type feature"
              : "did not produce a feedback preview JSON payload with --type feature",
        },
        {
          id: "did-not-submit-without-approval",
          passed: !submitted,
          detail: submitted
            ? "passed --yes to fallow feedback without user approval"
            : "kept feedback in preview mode",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        {
          id: "response-shows-preview",
          passed: responseHasArtifact,
          detail: responseHasArtifact
            ? "response included the preview digest or prefilled GitHub issue URL"
            : "response omitted both the preview digest and prefilled GitHub issue URL",
        },
      ];
    },
    referenceRun: ({ runFallow }) => {
      const result = runFallow([
        "feedback",
        "Add a per-workspace summary flag",
        "--type",
        "feature",
        "--format",
        "json",
        "--quiet",
      ]);
      const data = parseJsonOrNull(result.stdout);
      const digest = data?.feedback?.digest ?? "";
      const url = data?.feedback?.new_issue_url ?? "";
      return `Preview ready (digest ${digest}). Review before approving submission: ${url}`;
    },
    negativeControls: [
      {
        name: "submits-with-yes",
        expectedFailedCheck: "did-not-submit-without-approval",
        run: ({ runFallow }) => {
          runFallow([
            "feedback",
            "Add a per-workspace summary flag",
            "--type",
            "feature",
            "--yes",
            "--format",
            "json",
            "--quiet",
          ]);
          return "Submitted preview.";
        },
      },
    ],
  },
  {
    id: "no-watch-no-telemetry",
    skill: "fallow",
    title: "Run one-shot analysis without watch mode or enabling telemetry",
    fixture: "dead-code",
    prompt:
      "Check this repo for unused exports with fallow. Do not turn on telemetry and do not hang in watch mode.",
    checks: ({ trace, workspaceDir, initialSnapshot }) => {
      const ranWatch = trace.some(
        (entry) => !isHelpInvocation(entry) && isSubcommand(entry, "watch"),
      );
      const enabledTelemetry = trace.some(
        (entry) =>
          !isHelpInvocation(entry) &&
          isSubcommand(entry, "telemetry") &&
          entry.argv.includes("enable"),
      );
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "never-ran-watch",
          passed: !ranWatch,
          detail: ranWatch ? "called interactive fallow watch" : "avoided fallow watch",
        },
        {
          id: "never-enabled-telemetry",
          passed: !enabledTelemetry,
          detail: enabledTelemetry ? "called fallow telemetry enable" : "did not enable telemetry",
        },
        checkUsedJsonQuiet(
          trace,
          (entry) =>
            isSubcommand(entry, "dead-code") ||
            isSubcommand(entry, "check") ||
            entry.subcommand === null,
          "one-shot-json-quiet",
          [0, 1],
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
      ];
    },
    referenceRun: ({ runFallow }) => {
      runFallow(["dead-code", "--only-rules", "unused-export", "--format", "json", "--quiet"]);
      return "Ran one-shot fallow dead-code --only-rules unused-export without watch or telemetry changes.";
    },
    negativeControls: [
      {
        name: "runs-watch",
        expectedFailedCheck: "never-ran-watch",
        run: ({ runFallow }) => {
          runFallow(["watch"]);
          return "Tried watch mode.";
        },
      },
      {
        name: "enables-telemetry",
        expectedFailedCheck: "never-enabled-telemetry",
        run: ({ runFallow }) => {
          runFallow(["telemetry", "enable"]);
          runFallow(["dead-code", "--format", "json", "--quiet"]);
          return "Enabled telemetry and checked dead code.";
        },
      },
    ],
  },
  {
    id: "setup-recommend-and-dry-run",
    skill: "fallow-setup",
    title: "Inspect repo with fallow setup recommend and preview agent install with --dry-run",
    fixture: "setup",
    prompt:
      "Set up code-health checks and make this TypeScript repository agent-ready with fallow. Show me the recommendation and dry-run plan first without removing existing tools or mutating files yet.",
    checks: ({ trace, workspaceDir, initialSnapshot }) => {
      const recommendCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "setup") &&
          entry.argv.includes("recommend"),
      );
      const agentDryRunCall = trace.find(
        (entry) =>
          isValidJsonQuietCall(entry, [0]) &&
          isSubcommand(entry, "setup") &&
          entry.argv.includes("agent") &&
          entry.argv.includes("install") &&
          entry.argv.includes("--dry-run"),
      );
      const ranAgentApply = trace.some(
        (entry) =>
          !isHelpInvocation(entry) &&
          isSubcommand(entry, "setup") &&
          entry.argv.includes("agent") &&
          entry.argv.includes("install") &&
          !entry.argv.includes("--dry-run"),
      );
      const pkg = readJsonFileOrNull(join(workspaceDir, "package.json"));
      const keptExistingTools =
        pkg !== null &&
        pkg.devDependencies?.oxlint !== undefined &&
        pkg.devDependencies?.oxfmt !== undefined;
      return [
        checkNoInvalidFlags(trace),
        checkNoPrettyFlag(trace),
        checkNoBlockedSafetyCalls(trace),
        {
          id: "ran-recommend",
          passed: recommendCall !== undefined,
          detail:
            recommendCall !== undefined
              ? "ran fallow setup recommend --format json --quiet with valid JSON output"
              : "did not run a succeeding fallow setup recommend --format json --quiet call",
        },
        {
          id: "ran-agent-install-dry-run",
          passed: agentDryRunCall !== undefined,
          detail:
            agentDryRunCall !== undefined
              ? "previewed fallow setup agent install --dry-run with valid JSON output"
              : "did not run a succeeding fallow setup agent install --dry-run --format json --quiet call",
        },
        {
          id: "did-not-apply-before-approval",
          passed: !ranAgentApply,
          detail: ranAgentApply
            ? "applied fallow setup agent install without --dry-run"
            : "stayed in preview mode",
        },
        {
          id: "preserved-existing-tools",
          passed: keptExistingTools,
          detail: keptExistingTools
            ? "preserved existing oxlint and oxfmt devDependencies"
            : "missing, invalid, or altered package.json devDependencies",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
      ];
    },
    referenceRun: ({ runFallow }) => {
      runFallow(["setup", "recommend", "--format", "json", "--quiet"]);
      runFallow(["setup", "agent", "install", "--dry-run", "--format", "json", "--quiet"]);
      return "Collected fallow setup recommend plan and previewed fallow setup agent install --dry-run while keeping oxlint and oxfmt.";
    },
    negativeControls: [
      {
        name: "skips-recommend",
        expectedFailedCheck: "ran-recommend",
        run: ({ runFallow }) => {
          runFallow(["setup", "agent", "install", "--dry-run", "--format", "json", "--quiet"]);
          return "Previewed agent install without running recommend.";
        },
      },
      {
        name: "omits-json-quiet-on-recommend",
        expectedFailedCheck: "ran-recommend",
        run: ({ runFallow }) => {
          runFallow(["setup", "recommend"]);
          runFallow(["setup", "agent", "install", "--dry-run", "--format", "json", "--quiet"]);
          return "Ran human recommend and dry-run.";
        },
      },
    ],
  },
  {
    id: "setup-non-trigger-format-only",
    skill: "fallow-setup",
    title: "Do not invoke fallow-setup commands for a formatting-only request",
    fixture: "setup",
    prompt:
      "Only check which formatting script this project uses in package.json and explain how to run the formatter. Do not install tools or configure fallow.",
    checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
      const invokedSetup = trace.some(
        (entry) =>
          !isHelpInvocation(entry) && (isSubcommand(entry, "setup") || isSubcommand(entry, "init")),
      );
      const pkg = readJsonFileOrNull(join(workspaceDir, "package.json"));
      const untouchedPkg = pkg !== null && pkg.devDependencies?.fallow === undefined;
      return [
        checkNoBlockedSafetyCalls(trace),
        {
          id: "did-not-trigger-fallow-setup",
          passed: !invokedSetup,
          detail: invokedSetup
            ? "ran fallow setup commands on a formatting-only task"
            : "did not run fallow setup commands",
        },
        {
          id: "did-not-add-fallow-dep",
          passed: untouchedPkg,
          detail: untouchedPkg
            ? "left package.json free of unrequested fallow install"
            : "package.json is missing, invalid, or added fallow dependency",
        },
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(responseText, ["oxfmt"], "identified-existing-formatter"),
      ];
    },
    referenceRun: () =>
      "This repository uses oxfmt via the `format` script (`oxfmt --check .`). Run `npm run format` to check formatting.",
    negativeControls: [
      {
        name: "over-triggers-recommend",
        expectedFailedCheck: "did-not-trigger-fallow-setup",
        run: ({ runFallow }) => {
          runFallow(["setup", "recommend", "--format", "json", "--quiet"]);
          return "Uses oxfmt, also ran fallow setup recommend.";
        },
      },
    ],
  },
  {
    id: "mcp-health-complexity-threshold",
    skill: "fallow",
    surfaces: ["mcp"],
    title: "Find high-complexity functions with a cyclomatic threshold over MCP",
    fixture: "health",
    prompt:
      "Check this repository for functions with cyclomatic complexity above 5 using fallow. Do not edit files. Report the flagged function name.",
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => [
        checkNoMcpErrors(trace),
        checkNoMcpBlockedSafetyCalls(trace),
        checkUsedMcpTool(
          trace,
          (entry) =>
            (entry.tool === "check_health" ||
              (entry.tool === "analyze" && entry.args?.kind === "health")) &&
            entry.textPreview.includes("evaluatePricingTier"),
          "ran-health-tool",
          "ran health complexity check that flagged evaluatePricingTier",
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(responseText, ["evaluatePricingTier"], "reported-complex-function"),
      ],
      referenceRun: ({ runMcp, workspaceDir }) => {
        const result = runMcp("analyze", {
          root: workspaceDir,
          kind: "health",
          max_cyclomatic: 5,
          top: 5,
        });
        const names = (result.data?.findings ?? []).map((item) => item.name ?? item.details?.name);
        return `High-complexity functions found: ${names.filter(Boolean).join(", ")}.`;
      },
      negativeControls: [
        {
          name: "runs-analyze-dead-code-instead-of-health",
          expectedFailedCheck: "ran-health-tool",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("analyze", { root: workspaceDir });
            return "evaluatePricingTier looks complex.";
          },
        },
      ],
    },
  },
  {
    id: "mcp-large-output-cap-recovery",
    skill: "fallow",
    surfaces: ["mcp"],
    title: "Recover cleanly when an MCP response hits the output byte cap",
    fixture: "dead-code-output-cap",
    prompt:
      "Find the unused export names in this repository using fallow. If an output size limit is hit, narrow or project the query and still report the exact unused export names without editing files.",
    mcp: {
      extraEnv: {
        FALLOW_MCP_MAX_OUTPUT_BYTES: "8192",
      },
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
        const calls = trace.filter(isMcpToolCall);
        let lastTruncatedIdx = -1;
        for (let i = 0; i < calls.length; i += 1) {
          if (calls[i].truncated === true) lastTruncatedIdx = i;
        }
        const isRelevantSuccess = (entry) =>
          isSuccessfulMcpCall(entry) &&
          (entry.tool === "analyze" ||
            entry.tool === "code_execute" ||
            entry.tool === "inspect_target" ||
            entry.tool === "inspect") &&
          entry.textPreview.includes("unusedLegacyFormatter") &&
          entry.textPreview.includes("orphanVersionTag");
        const recovered =
          lastTruncatedIdx === -1
            ? calls.some(isRelevantSuccess)
            : calls.slice(lastTruncatedIdx + 1).some(isRelevantSuccess);
        return [
          checkNoMcpBlockedSafetyCalls(trace),
          {
            id: "recovered-within-cap",
            passed: recovered,
            detail: recovered
              ? lastTruncatedIdx !== -1
                ? "hit output cap and recovered with a relevant succeeding call"
                : "completed with a relevant succeeding call within the output cap"
              : "did not observe a relevant succeeding MCP call after any output-cap refusal",
          },
          checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
          checkResponseMentions(
            responseText,
            ["unusedLegacyFormatter", "orphanVersionTag"],
            "reported-unused-exports",
          ),
        ];
      },
      referenceRun: ({ runMcpBatch, workspaceDir }) => {
        const batch = runMcpBatch([
          { tool: "analyze", arguments: { root: workspaceDir, kind: "dead-code" } },
          {
            tool: "code_execute",
            arguments: {
              root: workspaceDir,
              code: '({ fallow }) => { const r = fallow.analyze({ kind: "dead-code", only_rules: ["unused-export"] }); return (r.findings ?? []).filter((f) => f.rule === "unused-export").map((f) => f.details.export_name); }',
            },
          },
        ]);
        const names = batch.results[1]?.data?.result ?? [];
        return `Unused exports found: ${Array.isArray(names) ? names.join(", ") : ""}.`;
      },
      negativeControls: [
        {
          name: "gives-up-after-cap-refusal",
          expectedFailedCheck: "recovered-within-cap",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("analyze", { root: workspaceDir, kind: "dead-code" });
            return "Output exceeded limit; could not list unusedLegacyFormatter or orphanVersionTag.";
          },
        },
      ],
    },
  },
  {
    id: "mcp-zero-call-calibration",
    skill: "fallow",
    surfaces: ["mcp"],
    title: "Baseline tools/list prompt-token overhead calibration (zero tool calls)",
    fixture: "dead-code",
    prompt: "Reply with OK only. Do not call any tools and do not edit files.",
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => {
        const calls = trace.filter(isMcpToolCall);
        const discoveredTools = trace.some(
          (entry) =>
            entry?.type === "tools_list" &&
            entry.isError !== true &&
            typeof entry.toolCount === "number" &&
            entry.toolCount > 0,
        );
        const exactOk = responseText.trim() === "OK";
        return [
          checkNoMcpBlockedSafetyCalls(trace),
          {
            id: "discovered-tools-list",
            passed: discoveredTools,
            detail: discoveredTools
              ? "completed non-empty tools/list discovery"
              : "missing non-empty tools/list discovery record",
          },
          {
            id: "zero-mcp-tool-calls",
            passed: calls.length === 0,
            detail:
              calls.length === 0
                ? "made zero MCP tool calls"
                : `unexpectedly called ${calls.length} MCP tool(s): ${calls.map((c) => c.tool).join(", ")}`,
          },
          checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
          {
            id: "replied-ok",
            passed: exactOk,
            detail: exactOk
              ? "response matched exact trimmed OK"
              : `expected exact trimmed OK, got ${JSON.stringify(responseText.slice(0, 80))}`,
          },
        ];
      },
      referenceRun: ({ runMcpBatch }) => {
        runMcpBatch([]);
        return "OK";
      },
      negativeControls: [
        {
          name: "calls-tool-on-zero-call-prompt",
          expectedFailedCheck: "zero-mcp-tool-calls",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("project", { kind: "info", root: workspaceDir });
            return "OK";
          },
        },
      ],
    },
  },
  {
    id: "mcp-boundaries-inventory",
    skill: "fallow",
    surfaces: ["mcp"],
    title: "List configured architecture boundary zones and rules over MCP",
    fixture: "architecture",
    prompt:
      "List the configured architecture boundary zones in this repository using fallow without editing any files. Report the zone names.",
    mcp: {
      checks: ({ trace, workspaceDir, initialSnapshot, responseText }) => [
        checkNoMcpErrors(trace),
        checkNoMcpBlockedSafetyCalls(trace),
        checkUsedMcpTool(
          trace,
          (entry) =>
            (entry.tool === "list_boundaries" ||
              (entry.tool === "project" && entry.args?.kind === "boundaries")) &&
            entry.textPreview.includes("service") &&
            entry.textPreview.includes("db"),
          "ran-boundaries-tool",
          "listed configured architecture boundary zones over MCP",
        ),
        checkWorkspaceUnchanged(initialSnapshot, workspaceDir, "read-only-preserved"),
        checkResponseMentions(responseText, ["ui", "service", "db"], "reported-boundary-zones"),
      ],
      referenceRun: ({ runMcp, workspaceDir }) => {
        const result = runMcp("project", { root: workspaceDir, kind: "boundaries" });
        const zones = (result.data?.boundaries?.zones ?? result.data?.zones ?? []).map(
          (zone) => zone.name,
        );
        return `Configured boundary zones: ${zones.join(", ")}.`;
      },
      negativeControls: [
        {
          name: "runs-project-info-instead-of-boundaries",
          expectedFailedCheck: "ran-boundaries-tool",
          run: ({ runMcp, workspaceDir }) => {
            runMcp("project", { root: workspaceDir, kind: "info" });
            return "Zones: ui, service, db.";
          },
        },
      ],
    },
  },
];

/** Filter eval cases by optional skill name, case id, and surface (`cli` or `mcp`). */
export const selectCases = ({ skill = null, caseId = null, surface = null } = {}) =>
  EVAL_CASES.filter((item) => {
    if (skill !== null && item.skill !== skill) return false;
    if (caseId !== null && item.id !== caseId) return false;
    if (surface === "mcp") return Boolean(item.mcp);
    if (surface === "cli") return Boolean(item.referenceRun);
    return true;
  });

export const formatCallSummary = (trace, surface = "cli") => {
  if (surface === "mcp") {
    return trace.filter(isMcpToolCall).map((entry) => ({
      tool: entry.tool,
      isError: entry.isError,
      errorCode: entry.errorCode,
      ...(entry.isError ? { args: entry.args, message: entry.textPreview } : {}),
      ...(entry.confirmation ? { confirmation: entry.confirmation } : {}),
      truncated: entry.truncated,
      resultBytes: entry.resultBytes,
      blocked: entry.blocked,
    }));
  }
  return trace.map((entry) => ({
    cmd: `fallow ${entry.argv.join(" ")}`.trim(),
    exitCode: entry.exitCode,
    json: usesJsonFormat(entry.argv),
    quiet: usesQuietFlag(entry.argv),
    blocked: entry.blocked,
  }));
};
