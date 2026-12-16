import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, openSync, readSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

import { d3Cases, d3Operation } from "./d3-cases.mjs";

const versions = ["v3", "v4"];
const runners = ["claude", "codex"];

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

export const d3Observation = (trace, graded, { version, expectedTool, expectedOperation }) => {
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
  };
};

const summarize = (rows) => {
  const calls = rows.reduce((sum, row) => sum + row.mcpMetrics.toolCalls, 0);
  const errors = rows.reduce((sum, row) => sum + row.mcpMetrics.errorCalls, 0);
  const rightToolFirst = rows.filter((row) => row.requestCount > 0 && row.rightToolFirst).length;
  return {
    trials: rows.length,
    reportsObtained: rows.filter((row) => row.requestCount > 0 && row.reportObtained).length,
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
  const excluded = new Set();
  const modelIds = {};
  for (const version of versions) {
    const rows = results[version];
    modelIds[version] = [...new Set(rows.flatMap((row) => row.modelIds))];
    for (const row of rows) {
      const { id, trial, requestCount, mcpMetrics } = row;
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
        excluded.add(trialKey(row));
      }
    }
  }

  // A refusal removes the full pair, including retries on the other version.
  const paired = (rows) => summarize(rows.filter((row) => !excluded.has(trialKey(row))));
  const v3 = paired(results.v3);
  const v4 = paired(results.v4);
  const maxExcludedPairs = Math.floor((4 * results.v3.length) / 100);
  const checks = {
    validTrials: invalidTrials.length === 0 && v4.trials > 0,
    refusalBalance: refusals.v4.length <= refusals.v3.length,
    excludedPairs: excluded.size <= maxExcludedPairs,
    sameModels: isDeepStrictEqual(new Set(modelIds.v3), new Set(modelIds.v4)),
    reportsObtained: v4.trials > 0 && v4.reportsObtained >= v3.reportsObtained,
    errorRate: v3.calls > 0 && v4.calls > 0 && v4.errors * v3.calls <= v3.errors * v4.calls,
    rightToolFirst: v4.trials > 0 && 100 * v4.rightToolFirst >= 95 * v4.trials,
  };
  return {
    valid: checks.validTrials && checks.sameModels,
    passed: Object.values(checks).every(Boolean),
    checks,
    modelIds,
    refusals,
    excludedPairs: excluded.size,
    maxExcludedPairs,
    invalidTrials,
    v3,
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
  if (report.failure) {
    const { runner, version, trial, message } = report.failure;
    lines.push(`- Invalid ${runner} ${version} trial ${trial}: ${message}`);
  }
  for (const [runner, comparison] of Object.entries(report.comparisons)) {
    lines.push("", `## ${runner} ${comparison.passed ? "PASS" : "FAIL"}`);
    lines.push(
      `- Excluded pairs: ${comparison.excludedPairs} (limit ${comparison.maxExcludedPairs})`,
    );
    for (const version of versions) {
      const m = comparison[version];
      const refused = comparison.refusals[version].map(trialKey);
      lines.push(
        `- ${version} models: ${comparison.modelIds[version].join(", ") || "unknown"}`,
        `- ${version} refusals: ${refused.length} ${refused.join(", ")}`.trimEnd(),
        `- ${version} reports: ${m.reportsObtained}/${m.trials}, tool errors: ${m.errors}/${m.calls}, right tool first: ${m.rightToolFirst}/${m.trials}`,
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
