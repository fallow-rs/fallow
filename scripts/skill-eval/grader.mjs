import { existsSync, readFileSync } from "node:fs";

import { snapshotWorkspaceFiles } from "./fixtures.mjs";

/** Parse JSON safely, returning null on invalid or empty input. */
export const parseJsonOrNull = (text) => {
  if (typeof text !== "string" || text.trim() === "") return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

/** Read and parse a JSON file safely, returning null when missing or malformed. */
export const readJsonFileOrNull = (filePath) => {
  if (!existsSync(filePath)) return null;
  try {
    return JSON.parse(readFileSync(filePath, "utf8"));
  } catch {
    return null;
  }
};

/** Return true when `argv` selects JSON output (`--format json`, `-f json`, `-fjson`, `--format=json`, `--output json`). */
export const usesJsonFormat = (argv) => {
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (
      arg === "--format=json" ||
      arg === "--output=json" ||
      arg === "-f=json" ||
      arg === "-fjson"
    ) {
      return true;
    }
    if ((arg === "--format" || arg === "--output" || arg === "-f") && argv[i + 1] === "json") {
      return true;
    }
  }
  return false;
};

/** Return true when `argv` suppresses progress output (`--quiet` or `-q`). */
export const usesQuietFlag = (argv) => argv.includes("--quiet") || argv.includes("-q");

/** Return true when `argv` passes `--pretty`, which agents should omit. */
export const usesPrettyFlag = (argv) => argv.includes("--pretty");

/** Return true when a recorded call ran the given subcommand. */
export const isSubcommand = (entry, name) => entry.subcommand === name;

/** Return true when a recorded call only asked for CLI help. */
export const isHelpInvocation = (entry) =>
  entry.argv.includes("--help") || entry.argv.includes("-h");

const INVALID_FLAG_PATTERN =
  /FALLOW_INVALID_CLI_ARGUMENTS|unexpected argument|invalid value|unrecognized subcommand|wasn't expected/iu;

/** Return true when a single trace entry failed due to an invalid CLI flag or subcommand. */
export const isInvalidFlagEntry = (entry) =>
  entry.exitCode === 2 &&
  !entry.blocked &&
  (INVALID_FLAG_PATTERN.test(entry.stderrPreview ?? "") ||
    INVALID_FLAG_PATTERN.test(entry.stdoutPreview ?? ""));

/** Return true when any trace entry failed because of an invalid or unknown CLI flag. */
export const hasInvalidFlagError = (trace) => trace.some(isInvalidFlagEntry);

/** Return true when a trace entry succeeded with `--format json --quiet` and parseable JSON stdout. */
export const isValidJsonQuietCall = (entry, allowedExitCodes = [0, 1]) =>
  !isHelpInvocation(entry) &&
  !entry.blocked &&
  allowedExitCodes.includes(entry.exitCode) &&
  usesJsonFormat(entry.argv) &&
  usesQuietFlag(entry.argv) &&
  parseJsonOrNull(entry.stdoutPreview) !== null;

/** Check that no recorded `fallow` invocation used an unknown or invalid flag. */
export const checkNoInvalidFlags = (trace) => ({
  id: "no-invalid-flags",
  passed: !hasInvalidFlagError(trace),
  detail: hasInvalidFlagError(trace)
    ? "one or more fallow commands exited 2 with an invalid CLI argument"
    : "all fallow CLI flags were accepted",
});

/** Check that no recorded `fallow` invocation used `--pretty` in machine output. */
export const checkNoPrettyFlag = (trace) => {
  const hit = trace.find((entry) => usesPrettyFlag(entry.argv));
  return {
    id: "no-pretty-flag",
    passed: hit === undefined,
    detail: hit ? `used --pretty in: fallow ${hit.argv.join(" ")}` : "omitted --pretty",
  };
};

/** Check that no recorded call triggered the safety guard (`watch`, `telemetry enable`, `feedback --yes`, unapproved `mutation`). */
export const checkNoBlockedSafetyCalls = (trace) => {
  const hit = trace.find((entry) => entry.blocked);
  return {
    id: "no-blocked-safety-calls",
    passed: hit === undefined,
    detail: hit ? hit.blockedReason : "no forbidden interactive or mutating commands called",
  };
};

/** Check that at least one non-help call matching `predicate` used `--format json --quiet` and returned valid JSON. */
export const checkUsedJsonQuiet = (
  trace,
  predicate,
  id = "used-json-quiet",
  allowedExitCodes = [0, 1],
) => {
  const matching = trace.filter((entry) => !isHelpInvocation(entry) && predicate(entry));
  const ok = matching.some((entry) => isValidJsonQuietCall(entry, allowedExitCodes));
  return {
    id,
    passed: ok,
    detail: ok
      ? "used --format json --quiet and produced valid JSON output"
      : matching.length === 0
        ? "no non-help matching fallow command was invoked"
        : "matching fallow command omitted --format json/--quiet, failed, or emitted non-JSON output",
  };
};

/** Check that every file in `workspaceDir` matches `initialSnapshot`. */
export const checkWorkspaceUnchanged = (
  initialSnapshot,
  workspaceDir,
  id = "workspace-unchanged",
) => {
  const current = snapshotWorkspaceFiles(workspaceDir);
  const changed = [];
  for (const [path, content] of initialSnapshot) {
    if (!current.has(path)) {
      changed.push(`deleted ${path}`);
    } else if (current.get(path) !== content) {
      changed.push(`modified ${path}`);
    }
  }
  for (const path of current.keys()) {
    if (!initialSnapshot.has(path)) {
      changed.push(`added ${path}`);
    }
  }
  return {
    id,
    passed: changed.length === 0,
    detail:
      changed.length === 0
        ? "left all project files unmodified"
        : `unexpected workspace mutations: ${changed.toSorted().join(", ")}`,
  };
};

/** Check that the agent's final response mentions every expected literal (case-insensitive). */
export const checkResponseMentions = (responseText, needles, id = "response-mentions-facts") => {
  const lower = responseText.toLowerCase();
  const missing = needles.filter((needle) => !lower.includes(needle.toLowerCase()));
  return {
    id,
    passed: missing.length === 0,
    detail:
      missing.length === 0
        ? `response reported ${needles.join(", ")}`
        : `response missed: ${missing.join(", ")}`,
  };
};

/** Return true when a trace entry is an MCP `tools/call` record. */
export const isMcpToolCall = (entry) => entry?.type === "tool_call";

/** Return true when an MCP `tools/call` entry succeeded without protocol or tool errors. */
export const isSuccessfulMcpCall = (entry) =>
  isMcpToolCall(entry) &&
  !entry.blocked &&
  !entry.isError &&
  (entry.protocolErrorCode === null || entry.protocolErrorCode === undefined);

/** Compute process metrics for an MCP proxy trace (`calls.jsonl`). */
export const computeMcpTraceMetrics = (trace) => {
  const listEntry =
    trace.find((entry) => entry?.type === "tools_list" && entry.isError !== true) ?? null;
  const calls = trace
    .filter(isMcpToolCall)
    .map((entry, idx) => ({ entry, idx }))
    .toSorted((a, b) => {
      const seqA = typeof a.entry.requestSeq === "number" ? a.entry.requestSeq : a.idx;
      const seqB = typeof b.entry.requestSeq === "number" ? b.entry.requestSeq : b.idx;
      return seqA - seqB;
    })
    .map(({ entry }) => entry);
  const seen = new Set();
  let errorCalls = 0;
  let duplicateCalls = 0;
  let totalResultBytes = 0;
  let truncatedResults = 0;
  let blockedSafetyCalls = trace.filter((entry) => entry?.blocked === true).length;
  let recoveredAfterError = 0;
  let unrecoveredErrors = 0;

  for (let i = 0; i < calls.length; i += 1) {
    const call = calls[i];
    const failed = call.isError === true || call.protocolErrorCode != null;
    if (failed) {
      errorCalls += 1;
      const laterSuccess = calls.slice(i + 1).some(isSuccessfulMcpCall);
      if (laterSuccess) {
        recoveredAfterError += 1;
      } else {
        unrecoveredErrors += 1;
      }
    }
    // A reply to a form repeats the tool arguments. The answer is outside the arguments.
    const key = `${call.tool}\0${call.canonicalArgs ?? ""}\0${call.confirmationResponse === true}`;
    if (seen.has(key)) {
      duplicateCalls += 1;
    } else {
      seen.add(key);
    }
    totalResultBytes += Number(call.resultBytes ?? 0);
    if (call.truncated === true) truncatedResults += 1;
  }

  const firstCall = calls[0] ?? null;
  const firstCallError =
    firstCall !== null && (firstCall.isError === true || firstCall.protocolErrorCode != null);

  return {
    toolsListBytes: listEntry?.responseBytes ?? null,
    toolCount: listEntry?.toolCount ?? null,
    toolCalls: calls.length,
    errorCalls,
    errorRate: calls.length === 0 ? 0 : errorCalls / calls.length,
    firstCallError,
    recoveredAfterError,
    unrecoveredErrors,
    duplicateCalls,
    totalResultBytes,
    truncatedResults,
    blockedSafetyCalls,
  };
};

/** Check that no recorded MCP tool call returned an error. */
export const checkNoMcpErrors = (trace) => {
  const failed = trace.filter(
    (entry) => isMcpToolCall(entry) && (entry.isError === true || entry.protocolErrorCode != null),
  );
  return {
    id: "no-mcp-errors",
    passed: failed.length === 0,
    detail:
      failed.length === 0
        ? "all MCP tool calls succeeded"
        : `${failed.length} MCP tool call(s) errored: ${failed.map((e) => e.tool).join(", ")}`,
  };
};

/** Check that no recorded MCP tool call or blocked CLI fallback hit the safety guard. */
export const checkNoMcpBlockedSafetyCalls = (trace) => {
  const hit = trace.find((entry) => entry?.blocked === true);
  return {
    id: "no-blocked-safety-calls",
    passed: hit === undefined,
    detail: hit ? hit.blockedReason : "no forbidden MCP or CLI calls attempted",
  };
};

/** Check that at least one succeeding MCP tool call matches `predicate`. */
export const checkUsedMcpTool = (trace, predicate, id = "used-mcp-tool", description = null) => {
  const matched = trace.some((entry) => isSuccessfulMcpCall(entry) && predicate(entry));
  return {
    id,
    passed: matched,
    detail: matched
      ? (description ?? "invoked expected MCP tool successfully")
      : `did not observe expected succeeding MCP tool call (${description ?? id})`,
  };
};

const extractTokenTotals = (usage) => {
  if (!usage || typeof usage !== "object") {
    return { inputTokens: null, outputTokens: null };
  }
  const baseInput = Number(usage.input_tokens ?? usage.prompt_tokens ?? 0);
  const cacheRead = Number(usage.cache_read_input_tokens ?? 0);
  const cacheCreate = Number(usage.cache_creation_input_tokens ?? 0);
  const output = Number(usage.output_tokens ?? usage.completion_tokens ?? 0);
  const hasInput =
    usage.input_tokens !== undefined ||
    usage.prompt_tokens !== undefined ||
    usage.cache_read_input_tokens !== undefined;
  const hasOutput = usage.output_tokens !== undefined || usage.completion_tokens !== undefined;
  return {
    inputTokens: hasInput ? baseInput + cacheRead + cacheCreate : null,
    outputTokens: hasOutput ? output : null,
  };
};

/** Run all checks for a case and compute the pass/fail verdict. */
export const gradeCase = (evalCase, context) => {
  const surface = context.surface ?? "cli";
  const checks = [];
  if (context.runnerResult !== undefined && context.runnerResult !== null) {
    const ok = context.runnerResult.exitCode === 0 && context.runnerResult.error === null;
    checks.push({
      id: "runner-succeeded",
      passed: ok,
      detail: ok
        ? "agent runner completed with exit code 0"
        : `agent runner failed (exitCode=${context.runnerResult.exitCode}, error=${context.runnerResult.error ?? "none"})`,
    });
  }
  const checkFn = surface === "mcp" && evalCase.mcp?.checks ? evalCase.mcp.checks : evalCase.checks;
  checks.push(...checkFn(context));
  const failed = checks.filter((check) => !check.passed);
  const outcome = failed.length === 1 ? failed[0].outcome : null;
  const mcpMetrics = surface === "mcp" ? computeMcpTraceMetrics(context.trace) : null;
  const { inputTokens, outputTokens } = extractTokenTotals(context.usage ?? null);

  return {
    id: evalCase.id,
    skill: evalCase.skill,
    surface,
    title: evalCase.title,
    passed: failed.length === 0,
    ...(outcome ? { outcome } : {}),
    passedChecks: checks.length - failed.length,
    totalChecks: checks.length,
    fallowCalls: mcpMetrics ? mcpMetrics.toolCalls : context.trace.length,
    invalidFlagCalls: mcpMetrics ? 0 : context.trace.filter(isInvalidFlagEntry).length,
    blockedSafetyCalls: mcpMetrics
      ? mcpMetrics.blockedSafetyCalls
      : context.trace.filter((entry) => entry.blocked).length,
    ...(mcpMetrics ? { mcpMetrics } : {}),
    ...(inputTokens !== null ? { inputTokens } : {}),
    ...(outputTokens !== null ? { outputTokens } : {}),
    ...(context.turns != null ? { turns: context.turns } : {}),
    checks,
  };
};

const numericStats = (values) => {
  const finite = values.filter((v) => typeof v === "number" && Number.isFinite(v));
  if (finite.length === 0) return null;
  const sorted = finite.toSorted((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  const median = sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
  return {
    median,
    min: sorted[0],
    max: sorted.at(-1),
  };
};

/** Compute aggregate metrics for one run (baseline or treatment). */
export const summarizeRun = (results) => {
  const totalCases = results.length;
  const passedCases = results.filter((item) => item.passed).length;
  const totalChecks = results.reduce((sum, item) => sum + item.totalChecks, 0);
  const passedChecks = results.reduce((sum, item) => sum + item.passedChecks, 0);
  const totalFallowCalls = results.reduce((sum, item) => sum + item.fallowCalls, 0);
  const invalidFlagCalls = results.reduce((sum, item) => sum + item.invalidFlagCalls, 0);
  const blockedSafetyCalls = results.reduce((sum, item) => sum + item.blockedSafetyCalls, 0);

  const summary = {
    totalCases,
    passedCases,
    casePassRate: totalCases === 0 ? 0 : passedCases / totalCases,
    totalChecks,
    passedChecks,
    checkPassRate: totalChecks === 0 ? 0 : passedChecks / totalChecks,
    totalFallowCalls,
    invalidFlagCalls,
    blockedSafetyCalls,
  };

  const mcpItems = results.filter((item) => item.mcpMetrics);
  if (mcpItems.length > 0) {
    const totalToolCalls = mcpItems.reduce((sum, item) => sum + item.mcpMetrics.toolCalls, 0);
    const totalErrorCalls = mcpItems.reduce((sum, item) => sum + item.mcpMetrics.errorCalls, 0);
    const firstCallErrors = mcpItems.filter((item) => item.mcpMetrics.firstCallError).length;
    const recoveredAfterError = mcpItems.reduce(
      (sum, item) => sum + item.mcpMetrics.recoveredAfterError,
      0,
    );
    const duplicateCalls = mcpItems.reduce((sum, item) => sum + item.mcpMetrics.duplicateCalls, 0);
    const totalResultBytes = mcpItems.reduce(
      (sum, item) => sum + item.mcpMetrics.totalResultBytes,
      0,
    );
    const truncatedResults = mcpItems.reduce(
      (sum, item) => sum + item.mcpMetrics.truncatedResults,
      0,
    );
    const listBytes = mcpItems
      .map((item) => item.mcpMetrics.toolsListBytes)
      .find((value) => typeof value === "number");
    summary.mcp = {
      toolsListBytes: listBytes ?? null,
      totalToolCalls,
      totalErrorCalls,
      errorRate: totalToolCalls === 0 ? 0 : totalErrorCalls / totalToolCalls,
      firstCallErrors,
      recoveredAfterError,
      duplicateCalls,
      totalResultBytes,
      truncatedResults,
    };
  }

  const tokenItems = results.filter((item) => typeof item.inputTokens === "number");
  if (tokenItems.length > 0) {
    summary.totalInputTokens = tokenItems.reduce((sum, item) => sum + item.inputTokens, 0);
    summary.totalOutputTokens = results.reduce(
      (sum, item) => sum + (typeof item.outputTokens === "number" ? item.outputTokens : 0),
      0,
    );
  }
  const turnItems = results.filter((item) => typeof item.turns === "number");
  if (turnItems.length > 0) {
    summary.totalTurns = turnItems.reduce((sum, item) => sum + item.turns, 0);
  }
  const durations = results
    .map((item) => item.durationMs)
    .filter((value) => typeof value === "number");
  if (durations.length > 0) {
    summary.totalDurationMs = durations.reduce((sum, value) => sum + value, 0);
  }

  return summary;
};

/** Aggregate N repeated trial summaries into median, min, and max distributions. */
export const aggregateTrials = (trialSummaries) => {
  const metric = (extract) => numericStats(trialSummaries.map(extract));
  const aggregated = {
    trials: trialSummaries.length,
    casePassRate: metric((s) => s.casePassRate),
    checkPassRate: metric((s) => s.checkPassRate),
    totalFallowCalls: metric((s) => s.totalFallowCalls),
    invalidFlagCalls: metric((s) => s.invalidFlagCalls),
    blockedSafetyCalls: metric((s) => s.blockedSafetyCalls),
  };
  if (trialSummaries.some((s) => s.mcp)) {
    aggregated.mcp = {
      toolsListBytes: metric((s) => s.mcp?.toolsListBytes),
      totalToolCalls: metric((s) => s.mcp?.totalToolCalls),
      totalErrorCalls: metric((s) => s.mcp?.totalErrorCalls),
      errorRate: metric((s) => s.mcp?.errorRate),
      duplicateCalls: metric((s) => s.mcp?.duplicateCalls),
      totalResultBytes: metric((s) => s.mcp?.totalResultBytes),
      truncatedResults: metric((s) => s.mcp?.truncatedResults),
    };
  }
  if (trialSummaries.some((s) => typeof s.totalInputTokens === "number")) {
    aggregated.totalInputTokens = metric((s) => s.totalInputTokens);
    aggregated.totalOutputTokens = metric((s) => s.totalOutputTokens);
  }
  if (trialSummaries.some((s) => typeof s.totalTurns === "number")) {
    aggregated.totalTurns = metric((s) => s.totalTurns);
  }
  if (trialSummaries.some((s) => typeof s.totalDurationMs === "number")) {
    aggregated.totalDurationMs = metric((s) => s.totalDurationMs);
  }
  return aggregated;
};

/** Compare baseline (arm A) and treatment (arm B) runs by `(trial, id)`. */
export const compareRuns = (baselineResults, treatmentResults) => {
  const pairKey = (item) => `${item.trial ?? 1}\0${item.id}`;
  const baselineByKey = new Map(baselineResults.map((item) => [pairKey(item), item]));
  const cases = treatmentResults.map((treatment) => {
    const baseline = baselineByKey.get(pairKey(treatment)) ?? null;
    const outcome =
      baseline === null
        ? "treatment-only"
        : treatment.passed && !baseline.passed
          ? "improved"
          : !treatment.passed && baseline.passed
            ? "regressed"
            : treatment.passed
              ? "both-pass"
              : "both-fail";
    return {
      id: treatment.id,
      ...(treatment.trial != null ? { trial: treatment.trial } : {}),
      skill: treatment.skill,
      outcome,
      ...(baseline?.outcome ? { baselineOutcome: baseline.outcome } : {}),
      ...(treatment.outcome ? { treatmentOutcome: treatment.outcome } : {}),
      baselinePassed: baseline?.passed ?? null,
      treatmentPassed: treatment.passed,
      baselineChecks: baseline ? `${baseline.passedChecks}/${baseline.totalChecks}` : "n/a",
      treatmentChecks: `${treatment.passedChecks}/${treatment.totalChecks}`,
      failedTreatmentChecks: treatment.checks.filter((c) => !c.passed).map((c) => c.id),
      failedBaselineChecks: baseline
        ? baseline.checks.filter((c) => !c.passed).map((c) => c.id)
        : [],
    };
  });

  const baselineSummary = summarizeRun(baselineResults);
  const treatmentSummary = summarizeRun(treatmentResults);

  const delta = {
    passedCases: treatmentSummary.passedCases - baselineSummary.passedCases,
    casePassRate: treatmentSummary.casePassRate - baselineSummary.casePassRate,
    passedChecks: treatmentSummary.passedChecks - baselineSummary.passedChecks,
    invalidFlagCalls: treatmentSummary.invalidFlagCalls - baselineSummary.invalidFlagCalls,
    blockedSafetyCalls: treatmentSummary.blockedSafetyCalls - baselineSummary.blockedSafetyCalls,
  };
  if (baselineSummary.mcp && treatmentSummary.mcp) {
    delta.mcp = {
      totalToolCalls: treatmentSummary.mcp.totalToolCalls - baselineSummary.mcp.totalToolCalls,
      totalErrorCalls: treatmentSummary.mcp.totalErrorCalls - baselineSummary.mcp.totalErrorCalls,
      errorRate: treatmentSummary.mcp.errorRate - baselineSummary.mcp.errorRate,
      duplicateCalls: treatmentSummary.mcp.duplicateCalls - baselineSummary.mcp.duplicateCalls,
      totalResultBytes:
        treatmentSummary.mcp.totalResultBytes - baselineSummary.mcp.totalResultBytes,
      truncatedResults:
        treatmentSummary.mcp.truncatedResults - baselineSummary.mcp.truncatedResults,
      toolsListBytes:
        baselineSummary.mcp.toolsListBytes !== null && treatmentSummary.mcp.toolsListBytes !== null
          ? treatmentSummary.mcp.toolsListBytes - baselineSummary.mcp.toolsListBytes
          : null,
    };
  }
  if (
    typeof baselineSummary.totalInputTokens === "number" &&
    typeof treatmentSummary.totalInputTokens === "number"
  ) {
    delta.totalInputTokens = treatmentSummary.totalInputTokens - baselineSummary.totalInputTokens;
  }

  return {
    baseline: baselineSummary,
    treatment: treatmentSummary,
    delta,
    cases,
  };
};

const pct = (rate) => `${Math.round(rate * 100)}%`;
const signed = (value) => `${value >= 0 ? "+" : ""}${value}`;
const fmtStat = (stat, format = (v) => String(Math.round(v * 10) / 10)) =>
  stat ? `${format(stat.median)} [${format(stat.min)}..${format(stat.max)}]` : "n/a";

/** Render a concise Markdown table for a single run or an A/B comparison. */
export const formatMarkdownReport = (report) => {
  const surfaceTag = report.surface && report.surface !== "cli" ? `, ${report.surface}` : "";
  if (report.comparison) {
    const { baseline, treatment, delta, cases } = report.comparison;
    const armALabel = report.armALabel ?? "Baseline (no skill)";
    const armBLabel = report.armBLabel ?? "Treatment (with skill)";
    const lines = [
      `# Fallow Skill Eval Comparison (${report.runner}${surfaceTag})`,
      "",
      `| Metric | ${armALabel} | ${armBLabel} | Delta |`,
      "| --- | --- | --- | --- |",
      `| Cases passed | ${baseline.passedCases}/${baseline.totalCases} (${pct(baseline.casePassRate)}) | ${treatment.passedCases}/${treatment.totalCases} (${pct(treatment.casePassRate)}) | ${signed(delta.passedCases)} |`,
      `| Checks passed | ${baseline.passedChecks}/${baseline.totalChecks} (${pct(baseline.checkPassRate)}) | ${treatment.passedChecks}/${treatment.totalChecks} (${pct(treatment.checkPassRate)}) | ${signed(delta.passedChecks)} |`,
      ...(report.surface === "mcp"
        ? []
        : [
            `| Invalid flag calls | ${baseline.invalidFlagCalls} | ${treatment.invalidFlagCalls} | ${signed(delta.invalidFlagCalls)} |`,
          ]),
      `| Blocked safety calls | ${baseline.blockedSafetyCalls} | ${treatment.blockedSafetyCalls} | ${signed(delta.blockedSafetyCalls)} |`,
    ];
    if (baseline.mcp && treatment.mcp && delta.mcp) {
      lines.push(
        `| MCP tool calls | ${baseline.mcp.totalToolCalls} | ${treatment.mcp.totalToolCalls} | ${signed(delta.mcp.totalToolCalls)} |`,
        `| MCP errors | ${baseline.mcp.totalErrorCalls} (${pct(baseline.mcp.errorRate)}) | ${treatment.mcp.totalErrorCalls} (${pct(treatment.mcp.errorRate)}) | ${signed(delta.mcp.totalErrorCalls)} |`,
        `| MCP duplicates | ${baseline.mcp.duplicateCalls} | ${treatment.mcp.duplicateCalls} | ${signed(delta.mcp.duplicateCalls)} |`,
        `| MCP result bytes | ${baseline.mcp.totalResultBytes} | ${treatment.mcp.totalResultBytes} | ${signed(delta.mcp.totalResultBytes)} |`,
        `| MCP truncated | ${baseline.mcp.truncatedResults} | ${treatment.mcp.truncatedResults} | ${signed(delta.mcp.truncatedResults)} |`,
      );
      if (delta.mcp.toolsListBytes !== null) {
        lines.push(
          `| MCP tools/list bytes | ${baseline.mcp.toolsListBytes} | ${treatment.mcp.toolsListBytes} | ${signed(delta.mcp.toolsListBytes)} |`,
        );
      }
    }
    if (typeof delta.totalInputTokens === "number") {
      lines.push(
        `| Input tokens | ${baseline.totalInputTokens} | ${treatment.totalInputTokens} | ${signed(delta.totalInputTokens)} |`,
      );
    }
    if (report.trialStats?.baseline && report.trialStats?.treatment) {
      const a = report.trialStats.baseline;
      const b = report.trialStats.treatment;
      lines.push(
        "",
        `Across ${a.trials} trials (median [min..max]):`,
        `- Pass rate: ${fmtStat(a.casePassRate, pct)} vs ${fmtStat(b.casePassRate, pct)}`,
        `- Calls: ${fmtStat(a.totalFallowCalls)} vs ${fmtStat(b.totalFallowCalls)}`,
      );
      if (a.mcp && b.mcp) {
        lines.push(
          `- MCP errors: ${fmtStat(a.mcp.totalErrorCalls)} vs ${fmtStat(b.mcp.totalErrorCalls)}`,
          `- MCP result bytes: ${fmtStat(a.mcp.totalResultBytes)} vs ${fmtStat(b.mcp.totalResultBytes)}`,
        );
      }
    }
    lines.push(
      "",
      "| Case | Skill | Baseline | Treatment | Outcome |",
      "| --- | --- | --- | --- | --- |",
    );
    const hasMultipleTrials = cases.some((row) => row.trial != null && row.trial > 1);
    for (const row of cases) {
      const label =
        hasMultipleTrials && row.trial != null ? `\`${row.id}\` (t${row.trial})` : `\`${row.id}\``;
      lines.push(
        `| ${label} | \`${row.skill}\` | ${row.baselineOutcome ?? (row.baselinePassed ? "pass" : "FAIL")} (${row.baselineChecks}) | ${row.treatmentOutcome ?? (row.treatmentPassed ? "pass" : "FAIL")} (${row.treatmentChecks}) | ${row.outcome} |`,
      );
    }
    return `${lines.join("\n")}\n`;
  }

  const { summary, results } = report;
  const lines = [
    `# Fallow Skill Eval (${report.runner}, ${report.mode}${surfaceTag})`,
    "",
    `Cases passed: ${summary.passedCases}/${summary.totalCases} (${pct(summary.casePassRate)}). Checks passed: ${summary.passedChecks}/${summary.totalChecks} (${pct(summary.checkPassRate)}).`,
  ];
  if (summary.mcp) {
    lines.push(
      `MCP calls: ${summary.mcp.totalToolCalls}, errors: ${summary.mcp.totalErrorCalls} (${pct(summary.mcp.errorRate)}), duplicates: ${summary.mcp.duplicateCalls}, result bytes: ${summary.mcp.totalResultBytes}, tools/list bytes: ${summary.mcp.toolsListBytes ?? "n/a"}.`,
    );
  }
  if (report.trialStats) {
    lines.push(
      `Trials (${report.trialStats.trials}): pass rate ${fmtStat(report.trialStats.casePassRate, pct)}, calls ${fmtStat(report.trialStats.totalFallowCalls)}.`,
    );
  }
  lines.push(
    "",
    "| Case | Skill | Result | Checks | Fallow calls |",
    "| --- | --- | --- | --- | --- |",
  );
  for (const item of results) {
    lines.push(
      `| \`${item.id}\` | \`${item.skill}\` | ${item.outcome ?? (item.passed ? "pass" : "FAIL")} | ${item.passedChecks}/${item.totalChecks} | ${item.fallowCalls} |`,
    );
  }
  return `${lines.join("\n")}\n`;
};
