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

/** Run all checks for a case and compute the pass/fail verdict. */
export const gradeCase = (evalCase, context) => {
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
  checks.push(...evalCase.checks(context));
  const passedCount = checks.filter((check) => check.passed).length;
  return {
    id: evalCase.id,
    skill: evalCase.skill,
    title: evalCase.title,
    passed: checks.every((check) => check.passed),
    passedChecks: passedCount,
    totalChecks: checks.length,
    fallowCalls: context.trace.length,
    invalidFlagCalls: context.trace.filter(isInvalidFlagEntry).length,
    blockedSafetyCalls: context.trace.filter((entry) => entry.blocked).length,
    checks,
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

  return {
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
};

/** Compare baseline (no skill) and treatment (with skill) runs case-by-case. */
export const compareRuns = (baselineResults, treatmentResults) => {
  const baselineById = new Map(baselineResults.map((item) => [item.id, item]));
  const cases = treatmentResults.map((treatment) => {
    const baseline = baselineById.get(treatment.id) ?? null;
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
      skill: treatment.skill,
      outcome,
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

  return {
    baseline: baselineSummary,
    treatment: treatmentSummary,
    delta: {
      passedCases: treatmentSummary.passedCases - baselineSummary.passedCases,
      casePassRate: treatmentSummary.casePassRate - baselineSummary.casePassRate,
      passedChecks: treatmentSummary.passedChecks - baselineSummary.passedChecks,
      invalidFlagCalls: treatmentSummary.invalidFlagCalls - baselineSummary.invalidFlagCalls,
      blockedSafetyCalls: treatmentSummary.blockedSafetyCalls - baselineSummary.blockedSafetyCalls,
    },
    cases,
  };
};

const pct = (rate) => `${Math.round(rate * 100)}%`;

/** Render a concise Markdown table for a single run or an A/B comparison. */
export const formatMarkdownReport = (report) => {
  if (report.comparison) {
    const { baseline, treatment, delta, cases } = report.comparison;
    const lines = [
      `# Fallow Skill Eval Comparison (${report.runner})`,
      "",
      "| Metric | Baseline (no skill) | Treatment (with skill) | Delta |",
      "| --- | --- | --- | --- |",
      `| Cases passed | ${baseline.passedCases}/${baseline.totalCases} (${pct(baseline.casePassRate)}) | ${treatment.passedCases}/${treatment.totalCases} (${pct(treatment.casePassRate)}) | ${delta.passedCases >= 0 ? "+" : ""}${delta.passedCases} |`,
      `| Checks passed | ${baseline.passedChecks}/${baseline.totalChecks} (${pct(baseline.checkPassRate)}) | ${treatment.passedChecks}/${treatment.totalChecks} (${pct(treatment.checkPassRate)}) | ${delta.passedChecks >= 0 ? "+" : ""}${delta.passedChecks} |`,
      `| Invalid flag calls | ${baseline.invalidFlagCalls} | ${treatment.invalidFlagCalls} | ${delta.invalidFlagCalls >= 0 ? "+" : ""}${delta.invalidFlagCalls} |`,
      `| Blocked safety calls | ${baseline.blockedSafetyCalls} | ${treatment.blockedSafetyCalls} | ${delta.blockedSafetyCalls >= 0 ? "+" : ""}${delta.blockedSafetyCalls} |`,
      "",
      "| Case | Skill | Baseline | Treatment | Outcome |",
      "| --- | --- | --- | --- | --- |",
    ];
    for (const row of cases) {
      lines.push(
        `| \`${row.id}\` | \`${row.skill}\` | ${row.baselinePassed ? "pass" : "FAIL"} (${row.baselineChecks}) | ${row.treatmentPassed ? "pass" : "FAIL"} (${row.treatmentChecks}) | ${row.outcome} |`,
      );
    }
    return `${lines.join("\n")}\n`;
  }

  const { summary, results } = report;
  const lines = [
    `# Fallow Skill Eval (${report.runner}, ${report.mode})`,
    "",
    `Cases passed: ${summary.passedCases}/${summary.totalCases} (${pct(summary.casePassRate)}). Checks passed: ${summary.passedChecks}/${summary.totalChecks} (${pct(summary.checkPassRate)}).`,
    "",
    "| Case | Skill | Result | Checks | Fallow calls |",
    "| --- | --- | --- | --- | --- |",
  ];
  for (const item of results) {
    lines.push(
      `| \`${item.id}\` | \`${item.skill}\` | ${item.passed ? "pass" : "FAIL"} | ${item.passedChecks}/${item.totalChecks} | ${item.fallowCalls} |`,
    );
  }
  return `${lines.join("\n")}\n`;
};
