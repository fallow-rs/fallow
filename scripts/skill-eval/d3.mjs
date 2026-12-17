import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, openSync, readSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

import { d3Cases, d3Operation } from "./d3-cases.mjs";

const versions = ["v3", "v4"];
const runners = ["claude", "codex"];
const codexApprovalNote =
  "3.x sets read_only_hint = false on analyze, check_changed, find_dupes and check_health. " +
  "On v4 only fix_apply and feedback set it to false. D3 approves Fallow calls through the same guarded proxy on both versions.";

// Different revisions can report the same release version before a version bump.
const identifyBinary = (path) => {
  const version = execFileSync(path, ["--version"], {
    encoding: "utf8",
    timeout: 10000,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, DO_NOT_TRACK: "1" },
  }).trim();
  if (!version) throw new Error(`No version reported by ${path}`);
  const hash = createHash("sha256");
  const buffer = Buffer.alloc(1024 * 1024);
  const fd = openSync(path, "r");
  try {
    let count;
    while ((count = readSync(fd, buffer)) > 0) hash.update(buffer.subarray(0, count));
  } finally {
    closeSync(fd);
  }
  return { path, version, sha256: hash.digest("hex") };
};

export const identifyD3Binaries = ({ fallowBin, mcpBin }) => ({
  fallow: identifyBinary(fallowBin),
  mcp: identifyBinary(mcpBin),
});

export const d3Observation = (
  trace,
  graded,
  { version, expectedTool, expectedOperation },
  finalMessage,
) => {
  const requests = trace.filter((entry) => entry.type === "tool_request");
  const firstTool = requests[0]?.tool ?? null;
  const firstOperation = d3Operation(version, firstTool, requests[0]?.args);
  return {
    firstTool,
    expectedTool,
    firstOperation,
    expectedOperation,
    rightToolFirst:
      firstTool === expectedTool &&
      Object.entries(expectedOperation).every(([key, value]) => firstOperation[key] === value),
    reportObtained: graded.checks.some((check) => check.id === "task-report" && check.passed),
    requestCount: requests.length,
    ...(requests.length === 0 ? { finalMessage: finalMessage ?? null } : {}),
  };
};

const summarize = (rows) => {
  const calls = rows.reduce((sum, row) => sum + row.mcpMetrics.toolCalls, 0);
  const errors = rows.reduce((sum, row) => sum + row.mcpMetrics.errorCalls, 0);
  const rightToolFirst = rows.filter((row) => row.rightToolFirst).length;
  return {
    trials: rows.length,
    reportsObtained: rows.filter((row) => row.reportObtained).length,
    calls,
    errors,
    errorRate: calls ? errors / calls : null,
    rightToolFirst,
    rightToolFirstRate: rows.length ? rightToolFirst / rows.length : null,
  };
};

const trialKey = ({ id, trial }) => `${id}:${trial}`;

export const compareD3 = (results) => {
  const keys = new Set(results.v3.map(trialKey));
  if (
    keys.size !== results.v3.length ||
    results.v4.some((row) => !keys.delete(trialKey(row))) ||
    keys.size
  ) {
    throw new Error("D3 requires one result per version for each task and trial");
  }
  const refusals = { v3: [], v4: [] };
  const invalidTrials = [];
  const noCall = { v3: new Set(), v4: new Set() };
  const modelIds = {};
  for (const version of versions) {
    const rows = results[version];
    modelIds[version] = [...new Set(rows.flatMap((row) => row.modelIds))];
    for (const row of rows) {
      const { id, trial, requestCount, mcpMetrics } = row;
      if (!requestCount) noCall[version].add(trialKey(row));
      const reasons = [];
      if (row.runnerExitCode !== 0 || row.runnerError) reasons.push("runner failed");
      if (!row.modelIds.length) reasons.push("missing model ID");
      if (mcpMetrics.blockedSafetyCalls > 0) reasons.push("blocked call");
      if (requestCount !== mcpMetrics.toolCalls) reasons.push("incomplete proxy trace");
      if (!requestCount && !mcpMetrics.toolsListBytes) reasons.push("no tool discovery");
      if (reasons.length) {
        invalidTrials.push({ version, id, trial, reasons });
      } else if (requestCount === 0) {
        refusals[version].push({ id, trial });
      }
    }
  }

  const calledV3 = (row) => !noCall.v3.has(trialKey(row));
  const calledV4 = (row) => !noCall.v4.has(trialKey(row));
  const v3Rows = results.v3.filter(calledV3);
  const v4Rows = results.v4.filter(calledV4);
  const v4 = summarize(v4Rows);
  const old = summarize(v3Rows.filter(calledV4));
  const current = summarize(v4Rows.filter(calledV3));
  const excludedPairs = noCall.v4.size;
  const maxExcludedPairs = Math.floor((4 * results.v3.length) / 100);
  const checks = {
    validTrials: invalidTrials.length === 0 && current.trials > 0,
    refusalBalance: refusals.v4.length <= refusals.v3.length,
    excludedPairs: excludedPairs <= maxExcludedPairs,
    sameModels: isDeepStrictEqual(new Set(modelIds.v3), new Set(modelIds.v4)),
    reportsObtained: current.trials > 0 && current.reportsObtained >= old.reportsObtained,
    errorRate:
      old.calls > 0 &&
      current.calls > 0 &&
      current.errors * old.calls <= old.errors * current.calls,
    rightToolFirst: v4.trials > 0 && 100 * v4.rightToolFirst >= 95 * v4.trials,
  };
  return {
    valid: checks.validTrials && checks.sameModels,
    passed: Object.values(checks).every(Boolean),
    checks,
    modelIds,
    refusals,
    v3OnlyRefusals: refusals.v3.filter(calledV4),
    excludedPairs,
    maxExcludedPairs,
    invalidTrials,
    paired: { v3: old, v4: current },
    v3: summarize(v3Rows),
    v4,
  };
};

export const runD3 = (
  { runner, trials, binaries, model, timeoutMs },
  execute,
  identify = identifyD3Binaries,
) => {
  const builds = { v3: identify(binaries.v3), v4: identify(binaries.v4) };
  for (const key of ["fallow", "mcp"]) {
    if (builds.v3[key].sha256 === builds.v4[key].sha256) {
      throw new Error(`D3 found identical ${key} binaries for v3 and v4`);
    }
  }
  const selected = runner === "both" ? runners : [runner];
  const results = Object.fromEntries(selected.map((name) => [name, { v3: [], v4: [] }]));
  const gate = runner === "both" && trials === 3;
  const report = { suite: "d3", surface: "mcp", mode: "baseline", runner, trials, builds, results };
  if (selected.includes("codex")) report.codexApprovalNote = codexApprovalNote;

  // The synchronous runner must finish every trial on v3 before v4 starts.
  for (const version of versions) {
    const cases = d3Cases(version);
    for (const name of selected) {
      for (let trial = 1; trial <= trials; trial += 1) {
        try {
          const rows = execute({
            runner: name,
            cases,
            surface: "mcp",
            mode: "baseline",
            ...binaries[version],
            model,
            timeoutMs,
          });
          if (rows.length !== 25 || cases.some((item, index) => rows[index]?.id !== item.id)) {
            throw new Error("Incomplete D3 trial");
          }
          results[name][version].push(...rows.map((row) => ({ ...row, trial })));
        } catch (error) {
          return {
            ...report,
            passed: false,
            gatePassed: gate ? false : null,
            comparisons: {},
            failure: { runner: name, version, trial, message: error.message },
          };
        }
      }
    }
  }
  const comparisons = Object.fromEntries(selected.map((name) => [name, compareD3(results[name])]));
  const passed = selected.every((name) => comparisons[name].passed);
  return {
    ...report,
    gatePassed: gate ? passed : null,
    passed,
    comparisons,
  };
};

export const formatD3Report = (report) => {
  const verdict = report.passed ? "PASS" : "FAIL";
  const unit = report.trials === 1 ? "trial" : "trials";
  const lines = [
    `D3 MCP (${report.trials} ${unit} per task): ${verdict}${report.gatePassed === null ? " (diagnostic only)" : ""}`,
  ];
  for (const version of versions) {
    const { fallow, mcp } = report.builds[version];
    lines.push(`- ${version} binaries: ${fallow.version}, ${mcp.version}`);
  }
  if (report.codexApprovalNote) lines.push(`- Codex approvals: ${report.codexApprovalNote}`);
  if (report.failure) {
    const { runner, version, trial, message } = report.failure;
    lines.push(`- Invalid ${runner} ${version} trial ${trial}: ${message}`);
  }
  for (const [runner, comparison] of Object.entries(report.comparisons)) {
    lines.push("", `## ${runner} ${comparison.passed ? "PASS" : "FAIL"}`);
    lines.push(
      `- Excluded pairs (no v4 call): ${comparison.excludedPairs} (limit ${comparison.maxExcludedPairs})`,
      `- 3.x-only refusals (outside limit): ${comparison.v3OnlyRefusals.map(trialKey).join(", ") || "none"}`,
    );
    for (const version of versions) {
      const m = comparison[version];
      const pair = comparison.paired[version];
      const refused = comparison.refusals[version].map(trialKey);
      lines.push(
        `- ${version} models: ${comparison.modelIds[version].join(", ") || "unknown"}`,
        `- ${version} refusals: ${refused.length} ${refused.join(", ")}`.trimEnd(),
        `- ${version} paired reports: ${pair.reportsObtained}/${pair.trials}, paired tool errors: ${pair.errors}/${pair.calls}`,
        `- ${version} all trials with calls: tool errors: ${m.errors}/${m.calls}, right tool first: ${m.rightToolFirst}/${m.trials}`,
      );
    }
    for (const row of comparison.invalidTrials) {
      lines.push(`- Invalid ${row.version} ${trialKey(row)}: ${row.reasons.join(", ")}`);
    }
    for (const [name, passed] of Object.entries(comparison.checks)) {
      if (!passed) lines.push(`- Failed: ${name}`);
    }
  }
  return `${lines.join("\n")}\n`;
};
