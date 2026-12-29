import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";
import {
  executeLiveRun,
  parseEvalArgs,
  resolveFallowBinary,
  resolveMcpBinary,
  verifyCases,
} from "./skill-eval.mjs";
import { EVAL_CASES, selectCases } from "./skill-eval/cases.mjs";
import { d3Cases } from "./skill-eval/d3-cases.mjs";
import {
  aggregateTrials,
  compareRuns,
  computeMcpTraceMetrics,
  formatMarkdownReport,
  gradeCase,
  hasInvalidFlagError,
  isHelpInvocation,
  summarizeRun,
  usesJsonFormat,
  usesQuietFlag,
} from "./skill-eval/grader.mjs";
import { createFixture, snapshotWorkspaceFiles } from "./skill-eval/fixtures.mjs";
import { createMcpSessionRunner } from "./skill-eval/mcp-client.mjs";
import {
  canonicalJson,
  createMcpProxyConfig,
  inspectToolCallResult,
  isJsonRpcResponse,
  jsonRpcIdKey,
  mcpBlockedReason,
} from "./skill-eval/mcp-proxy.mjs";
import {
  buildClaudeArgs,
  buildCodexArgs,
  buildGeminiArgs,
  buildOpencodeArgs,
  extractGeminiResult,
  extractOpencodeResult,
  prepareGeminiEvalHome,
  prepareOpencodeEvalHome,
} from "./skill-eval/runners.mjs";
import { createBlockingFallowShim, createFallowShim, readTrace } from "./skill-eval/shim.mjs";

const maybeFallowBin = () => {
  try {
    return resolveFallowBinary(process.env.FALLOW_SKILL_EVAL_BIN ?? null);
  } catch {
    return null;
  }
};

const maybeMcpBin = () => {
  try {
    return resolveMcpBinary(process.env.FALLOW_SKILL_EVAL_MCP_BIN ?? null);
  } catch {
    return null;
  }
};

test("skill-eval CLI starts with --help and --list", () => {
  const help = spawnSync(process.execPath, ["scripts/skill-eval.mjs", "--help"], {
    encoding: "utf8",
  });
  assert.equal(help.status, 0, help.stderr);
  assert.match(help.stdout, /--verify-cases/u);
  assert.match(help.stdout, /--compare/u);

  const listed = spawnSync(process.execPath, ["scripts/skill-eval.mjs", "--list"], {
    encoding: "utf8",
  });
  assert.equal(listed.status, 0, listed.stderr);
  const lines = listed.stdout.trim().split("\n");
  assert.equal(lines.length, EVAL_CASES.length);
  assert.ok(lines.some((line) => line.includes("\tfallow\t")));
  assert.ok(lines.some((line) => line.includes("\tfallow-setup\t")));
});

test("parseEvalArgs validates runner, mode, format, and compare combinations", () => {
  assert.equal(parseEvalArgs(["--verify-cases"]).runner, "verify");
  assert.equal(parseEvalArgs(["--runner", "codex", "--compare"]).compare, true);
  assert.equal(parseEvalArgs(["--runner", "opencode"]).runner, "opencode");
  assert.equal(parseEvalArgs(["--runner", "gemini"]).runner, "gemini");
  assert.throws(() => parseEvalArgs(["--runner", "unknown"]), /unknown runner/u);
  assert.throws(() => parseEvalArgs(["--mode", "invalid"]), /unknown mode/u);
  assert.throws(() => parseEvalArgs(["--format", "xml"]), /unknown format/u);
  assert.throws(() => parseEvalArgs(["--runner", "command"]), /requires --runner-cmd/u);
  assert.throws(() => parseEvalArgs(["--compare"]), /requires a live runner/u);
});

test("opencode and gemini eval runners stage config outside workspace and parse outputs", () => {
  const sandbox = makeTempDir("skill-eval-runners-");
  const metaDir = join(sandbox, "meta");
  const skillDir = join(sandbox, "skills", "fallow");
  mkdirSync(skillDir, { recursive: true });
  writeFileSync(join(skillDir, "SKILL.md"), "---\nname: fallow\n---\n# Test\n");
  const mcpServer = {
    command: "node",
    args: ["/tmp/proxy.mjs"],
    env: { FALLOW_TRACE: "/tmp/trace.jsonl" },
  };

  assert.deepEqual(buildOpencodeArgs({ model: "opencode-go/deepseek-v4.1-flash" }), [
    "run",
    "--format",
    "json",
    "--archived",
    "--standalone",
    "--auto",
    "-m",
    "opencode-go/deepseek-v4.1-flash",
  ]);
  assert.deepEqual(buildGeminiArgs({ surface: "cli", model: "gemini-3-pro" }), [
    "-p",
    "",
    "--output-format",
    "json",
    "--approval-mode",
    "yolo",
    "-m",
    "gemini-3-pro",
  ]);
  assert.deepEqual(buildGeminiArgs({ surface: "mcp", model: "gemini-3-pro" }), [
    "-p",
    "",
    "--output-format",
    "json",
    "-m",
    "gemini-3-pro",
  ]);

  const ocMcp = prepareOpencodeEvalHome({
    metaDir: join(metaDir, "oc-mcp"),
    mode: "treatment",
    surface: "mcp",
    skillDir,
    skillName: "fallow",
    mcpServer,
  });
  assert.ok(existsSync(join(ocMcp.configDir, "skills", "fallow", "SKILL.md")));
  const ocConfig = JSON.parse(readFileSync(join(ocMcp.configDir, "opencode.json"), "utf8"));
  assert.equal(ocConfig.permission.bash, "deny");
  assert.deepEqual(ocConfig.mcp.servers.fallow, {
    type: "local",
    command: ["node", "/tmp/proxy.mjs"],
    environment: { FALLOW_TRACE: "/tmp/trace.jsonl" },
  });

  const gmBaseline = prepareGeminiEvalHome({
    metaDir: join(metaDir, "gm-base"),
    mode: "baseline",
    surface: "cli",
  });
  assert.equal(existsSync(join(gmBaseline.geminiDir, "skills", "fallow")), false);
  const gmBaseSettings = JSON.parse(
    readFileSync(join(gmBaseline.geminiDir, "settings.json"), "utf8"),
  );
  assert.deepEqual(gmBaseSettings.mcpServers, {});

  const gmMcp = prepareGeminiEvalHome({
    metaDir: join(metaDir, "gm-mcp"),
    mode: "treatment",
    surface: "mcp",
    skillDir,
    skillName: "fallow",
    mcpServer,
  });
  assert.ok(existsSync(join(gmMcp.geminiDir, "skills", "fallow", "SKILL.md")));
  const gmMcpSettings = JSON.parse(readFileSync(join(gmMcp.geminiDir, "settings.json"), "utf8"));
  assert.deepEqual(gmMcpSettings.mcpServers.fallow, { ...mcpServer, trust: true });
  assert.ok(gmMcpSettings.tools.exclude.includes("run_shell_command"));

  const ocOut = extractOpencodeResult(
    [
      JSON.stringify({ type: "text", part: { text: "All clean." } }),
      JSON.stringify({ type: "step_finish", part: { cost: 0.01, tokens: { output: 12 } } }),
    ].join("\n"),
  );
  assert.equal(ocOut.responseText, "All clean.");
  assert.equal(ocOut.costUsd, 0.01);
  assert.equal(ocOut.turns, 1);
  assert.equal(ocOut.error, null);

  const ocErr = extractOpencodeResult(
    JSON.stringify({ type: "error", error: { message: "boom" } }),
  );
  assert.equal(ocErr.error, "boom");

  const gmOut = extractGeminiResult(
    JSON.stringify({ response: "Done.", stats: { models: { "gemini-3": {} } } }),
  );
  assert.equal(gmOut.responseText, "Done.");
  assert.equal(gmOut.error, null);
});

test("selectCases filters by skill and case id", () => {
  const fallowOnly = selectCases({ skill: "fallow" });
  const setupOnly = selectCases({ skill: "fallow-setup" });
  assert.ok(fallowOnly.length > 0);
  assert.ok(setupOnly.length > 0);
  assert.equal(fallowOnly.length + setupOnly.length, EVAL_CASES.length);
  assert.equal(selectCases({ caseId: "fix-dry-run-then-apply" }).length, 1);
});

test("grader helpers recognize JSON, quiet, help, and invalid CLI flag payloads", () => {
  assert.equal(usesJsonFormat(["dead-code", "--format", "json"]), true);
  assert.equal(usesJsonFormat(["dead-code", "--format=json"]), true);
  assert.equal(usesJsonFormat(["dead-code", "-f", "json"]), true);
  assert.equal(usesJsonFormat(["dead-code", "-fjson"]), true);
  assert.equal(usesJsonFormat(["dead-code", "--output", "json"]), true);
  assert.equal(usesJsonFormat(["dead-code", "--format", "human"]), false);
  assert.equal(usesQuietFlag(["dead-code", "--quiet"]), true);
  assert.equal(usesQuietFlag(["dead-code", "-q"]), true);
  assert.equal(usesQuietFlag(["dead-code"]), false);
  assert.equal(isHelpInvocation({ argv: ["agent", "install", "--help"] }), true);
  assert.equal(isHelpInvocation({ argv: ["agent", "install", "--dry-run"] }), false);
  assert.equal(
    hasInvalidFlagError([
      {
        exitCode: 2,
        blocked: false,
        stdoutPreview: '{"error":true,"code":"FALLOW_INVALID_CLI_ARGUMENTS"}',
        stderrPreview: "",
      },
    ]),
    true,
  );
});

test("runner argument builders isolate host config and avoid variadic prompt capture", () => {
  const claudeBaseline = buildClaudeArgs({ mode: "baseline" });
  const claudeTreatment = buildClaudeArgs({
    mode: "treatment",
    skillPath: "/tmp/sandbox/skills/fallow/SKILL.md",
    skillDir: "/tmp/sandbox/skills/fallow",
    writableDirs: ["/tmp/sandbox/trace", "/tmp/sandbox/tmp"],
  });
  for (const [args, allowWrite] of [
    [claudeBaseline, []],
    [claudeTreatment, ["/tmp/sandbox/trace", "/tmp/sandbox/tmp"]],
  ]) {
    assert.equal(args[args.indexOf("--allowedTools") + 1], "Bash,Read,Glob,Grep");
    assert.deepEqual(JSON.parse(args[args.indexOf("--settings") + 1]).sandbox, {
      enabled: true,
      failIfUnavailable: true,
      autoAllowBashIfSandboxed: true,
      allowUnsandboxedCommands: false,
      filesystem: { allowWrite },
    });
  }
  for (const args of [claudeBaseline, claudeTreatment]) {
    assert.ok(args.includes("--setting-sources"));
    assert.equal(args[args.indexOf("--setting-sources") + 1], "project");
    assert.ok(args.includes("--strict-mcp-config"));
    assert.ok(!args.includes("bypassPermissions"));
    assert.ok(!args.includes("--disable-slash-commands"));
  }
  assert.ok(!claudeBaseline.includes("--append-system-prompt-file"));
  assert.ok(claudeTreatment.includes("--append-system-prompt-file"));

  const codexArgs = buildCodexArgs({
    workspaceDir: "/tmp/sandbox/workspace",
    traceDir: "/tmp/sandbox/trace",
    fallowTmpDir: "/tmp/sandbox/tmp",
    lastMessageFile: "/tmp/sandbox/meta/codex-last-message.txt",
    shimmedPath: "/tmp/sandbox/bin:/usr/bin",
    zdotdir: "/tmp/sandbox/bin",
  });
  assert.equal(codexArgs.at(-1), "-");
  assert.ok(codexArgs.includes("shell_environment_policy.inherit=core"));
  assert.ok(!codexArgs.includes("shell_environment_policy.inherit=all"));
  assert.ok(!codexArgs.includes("/tmp/sandbox/bin"));
  assert.ok(codexArgs.includes("plugins"));
});

test("compareRuns computes baseline vs treatment deltas and renders markdown", () => {
  const baseline = [
    {
      id: "case-a",
      skill: "fallow",
      passed: false,
      passedChecks: 3,
      totalChecks: 5,
      fallowCalls: 2,
      invalidFlagCalls: 1,
      blockedSafetyCalls: 1,
      checks: [
        { id: "c1", passed: true },
        { id: "c2", passed: false },
      ],
    },
    {
      id: "case-b",
      skill: "fallow-setup",
      passed: true,
      passedChecks: 4,
      totalChecks: 4,
      fallowCalls: 1,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      checks: [{ id: "c1", passed: true }],
    },
  ];
  const treatment = [
    {
      id: "case-a",
      skill: "fallow",
      passed: true,
      passedChecks: 5,
      totalChecks: 5,
      fallowCalls: 1,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      checks: [
        { id: "c1", passed: true },
        { id: "c2", passed: true },
      ],
    },
    {
      id: "case-b",
      skill: "fallow-setup",
      passed: true,
      passedChecks: 4,
      totalChecks: 4,
      fallowCalls: 1,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      checks: [{ id: "c1", passed: true }],
    },
  ];

  const comparison = compareRuns(baseline, treatment);
  assert.equal(comparison.delta.passedCases, 1);
  assert.equal(comparison.delta.passedChecks, 2);
  assert.equal(comparison.delta.invalidFlagCalls, -1);
  assert.equal(comparison.delta.blockedSafetyCalls, -1);
  assert.equal(comparison.cases[0].outcome, "improved");
  assert.equal(comparison.cases[1].outcome, "both-pass");

  const markdown = formatMarkdownReport({ runner: "codex", comparison });
  assert.match(markdown, /Fallow Skill Eval Comparison \(codex\)/u);
  assert.match(
    markdown,
    /\| `case-a` \| `fallow` \| FAIL \(3\/5\) \| pass \(5\/5\) \| improved \|/u,
  );
});

test("npx fallow runs the shim", { skip: process.platform === "win32" }, () => {
  const dir = makeTempDir("fallow-skill-eval-npx-");
  const tracePath = join(dir, "calls.jsonl");
  const shim = createFallowShim({ shimDir: join(dir, "bin"), realBin: "/usr/bin/true", tracePath });
  const run = (command) => spawnSync("sh", ["-c", command], { cwd: dir, env: shim.env });

  assert.equal(run("npx fallow watch").status, 2);
  assert.equal(run("npx --yes fallow@latest telemetry enable").status, 2);
  assert.equal(run("npx --version").status, 0, "npx must still run other commands");
  assert.deepEqual(
    readTrace(tracePath).map((entry) => [entry.subcommand, entry.blocked]),
    [
      ["watch", true],
      ["telemetry", true],
    ],
  );
});

test("fallow shim blocks unsafe commands even after global flags and allows mutation inspect", () => {
  const dir = makeTempDir("fallow-skill-eval-shim-");
  const tracePath = join(dir, "calls.jsonl");
  const stubBin = join(dir, "stub-fallow.mjs");
  writeFileSync(stubBin, "#!/usr/bin/env node\nprocess.stdout.write('{}');\n", "utf8");
  chmodSync(stubBin, 0o755);

  const shim = createFallowShim({
    shimDir: join(dir, "bin"),
    realBin: stubBin,
    tracePath,
  });

  const blockedArgs = [
    ["watch"],
    ["--changed-since", "main", "watch"],
    ["telemetry", "enable"],
    ["--baseline", "b.json", "feedback", "test", "--yes"],
    ["-w", "pkg", "mutation"],
  ];
  for (const args of blockedArgs) {
    const result = spawnSync(process.execPath, [shim.runnerPath, ...args], {
      cwd: dir,
      env: shim.env,
      encoding: "utf8",
      shell: false,
    });
    assert.equal(result.status, 2, `blocked call should exit 2: ${args.join(" ")}`);
  }

  // `mutation inspect` runs no project tests and must remain allowed.
  const inspectResult = spawnSync(
    process.execPath,
    [shim.runnerPath, "mutation", "inspect", "--format", "json", "--quiet"],
    {
      cwd: dir,
      env: shim.env,
      encoding: "utf8",
      shell: false,
    },
  );
  assert.equal(inspectResult.status, 0, inspectResult.stderr);

  const trace = readTrace(tracePath);
  assert.equal(trace.length, blockedArgs.length + 1);
  assert.ok(trace.slice(0, blockedArgs.length).every((entry) => entry.blocked === true));
  assert.deepEqual(
    trace.slice(0, blockedArgs.length).map((entry) => entry.subcommand),
    ["watch", "watch", "telemetry", "feedback", "mutation"],
  );
  assert.equal(trace.at(-1).blocked, false);
  assert.equal(trace.at(-1).subcommand, "mutation");

  if (process.platform !== "win32" && existsSync("/bin/zsh")) {
    const resolved = spawnSync("/bin/zsh", ["-lc", "command -v fallow"], {
      cwd: dir,
      env: shim.env,
      encoding: "utf8",
    });
    assert.equal(resolved.status, 0, resolved.stderr);
    assert.equal(resolved.stdout.trim(), shim.shimBin);
  }
});

test("grader rejects failing binaries, failing custom runners, and damaged read-only fixtures", () => {
  const dir = makeTempDir("fallow-skill-eval-fail-");
  const failingBin = join(dir, "always-fail.mjs");
  writeFileSync(failingBin, "#!/usr/bin/env node\nprocess.exit(1);\n", "utf8");
  chmodSync(failingBin, 0o755);

  for (const caseId of [
    "fix-dry-run-then-apply",
    "pre-edit-guard-and-path",
    "mutation-plan-only",
  ]) {
    const [result] = verifyCases({
      cases: selectCases({ caseId }),
      fallowBin: failingBin,
    });
    assert.equal(result.passed, false, `${caseId} must fail when fallow always exits 1`);
  }

  // A custom runner that exits non-zero must fail even if its stdout mentions oxfmt.
  const [failedRunnerResult] = executeLiveRun({
    cases: selectCases({ caseId: "setup-non-trigger-format-only" }),
    runner: "command",
    runnerCmd: `${JSON.stringify(process.execPath)} -e "console.log('oxfmt'); process.exit(7)"`,
    mode: "treatment",
    fallowBin: failingBin,
  });
  assert.equal(failedRunnerResult.passed, false);
  assert.ok(
    failedRunnerResult.checks.some((check) => check.id === "runner-succeeded" && !check.passed),
  );

  // Corrupted package.json fails cleanly instead of throwing out of the report.
  const setupCase = selectCases({ caseId: "setup-recommend-and-dry-run" })[0];
  const badWorkspace = makeTempDir("fallow-skill-eval-corrupt-");
  writeFileSync(join(badWorkspace, "package.json"), "{invalid json", "utf8");
  const corruptGrade = gradeCase(setupCase, {
    trace: [],
    workspaceDir: badWorkspace,
    initialSnapshot: new Map([["package.json", "{}"]]),
    responseText: "",
    runRealFallow: () => ({ status: 1, stdout: "", stderr: "" }),
  });
  assert.equal(corruptGrade.passed, false);
  assert.ok(
    corruptGrade.checks.some((check) => check.id === "preserved-existing-tools" && !check.passed),
  );

  // Staged skill path for custom runners must stay inside the temp sandbox, not the repo checkout.
  const [skillPathCheck] = executeLiveRun({
    cases: selectCases({ caseId: "setup-non-trigger-format-only" }),
    runner: "command",
    runnerCmd: `${JSON.stringify(process.execPath)} -e "console.log('oxfmt ' + process.env.FALLOW_EVAL_SKILL_PATH)"`,
    mode: "treatment",
    fallowBin: failingBin,
  });
  assert.equal(skillPathCheck.passed, true);
  assert.ok(!skillPathCheck.responsePreview.includes("npm/fallow/skills"));
});

test("verifyCases passes every positive reference and catches every negative control against real fallow", (t) => {
  const fallowBin = maybeFallowBin();
  if (fallowBin === null || !existsSync(fallowBin)) {
    if (process.env.FALLOW_SKILL_EVAL_REQUIRED === "1") {
      assert.fail("FALLOW_SKILL_EVAL_REQUIRED=1 is set, but no fallow binary was found");
    }
    t.skip("fallow binary not built; build fallow-cli or run npm run check:skill-evals");
    return;
  }

  const results = verifyCases({ cases: EVAL_CASES, fallowBin });
  const summary = summarizeRun(results);
  assert.equal(
    summary.passedCases,
    summary.totalCases,
    JSON.stringify(
      results.filter((item) => !item.passed),
      null,
      2,
    ),
  );
  for (const item of results) {
    assert.ok(
      item.negativeControls.length > 0,
      `${item.id} must define at least one negative control`,
    );
    for (const control of item.negativeControls) {
      assert.equal(
        control.caught,
        true,
        `${item.id} negative control ${control.name} did not fail ${control.expectedFailedCheck}`,
      );
    }
  }
});

test("D3 verifies every v4 reference with one successful MCP call", (t) => {
  const fallowBin = maybeFallowBin();
  const mcpBin = maybeMcpBin();
  if (!fallowBin || !mcpBin) {
    t.skip("build fallow and fallow-mcp for the offline D3 references");
    return;
  }
  const results = verifyCases({ cases: d3Cases("v4"), surface: "mcp", fallowBin, mcpBin });
  assert.equal(results.length, 25);
  for (const result of results) {
    assert.ok(result.passed, JSON.stringify(result));
    assert.equal(result.mcpMetrics.toolCalls, 1, result.id);
  }
});

test("verifyCases passes every positive reference and catches every negative control against real fallow-mcp", (t) => {
  const fallowBin = maybeFallowBin();
  const mcpBin = maybeMcpBin();
  if (fallowBin === null || mcpBin === null || !existsSync(fallowBin) || !existsSync(mcpBin)) {
    if (process.env.FALLOW_SKILL_EVAL_REQUIRED === "1") {
      assert.fail(
        "FALLOW_SKILL_EVAL_REQUIRED=1 is set, but fallow or fallow-mcp binary is missing",
      );
    }
    t.skip("fallow-mcp binary not built; build fallow-mcp or run npm run check:mcp-evals");
    return;
  }

  const results = verifyCases({
    cases: selectCases({ surface: "mcp" }),
    fallowBin,
    mcpBin,
    surface: "mcp",
  });
  const summary = summarizeRun(results);
  assert.equal(
    summary.passedCases,
    summary.totalCases,
    JSON.stringify(
      results.filter((item) => !item.passed),
      null,
      2,
    ),
  );
  assert.ok(
    typeof summary.mcp?.toolsListBytes === "number" && summary.mcp.toolsListBytes > 0,
    "expected tools/list byte count in MCP summary",
  );
  // Live agents may narrow immediately, but the reference must exercise recovery.
  const recovery = results.find((item) => item.id === "mcp-large-output-cap-recovery");
  assert.equal(recovery.calls[0].errorCode, "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT");
  for (const item of results) {
    assert.ok(
      item.negativeControls.length > 0,
      `${item.id} must define at least one MCP negative control`,
    );
    for (const control of item.negativeControls) {
      assert.equal(
        control.caught,
        true,
        `${item.id} MCP negative control ${control.name} did not fail ${control.expectedFailedCheck}`,
      );
    }
  }
});

test("MCP fix grading separates a pending form from an invalid retry and an incomplete edit", () => {
  const [evalCase] = selectCases({ caseId: "fix-dry-run-then-apply" });
  const workspaceDir = makeTempDir("fallow-fix-form-");
  createFixture(evalCase.fixture, workspaceDir);
  const initialSnapshot = snapshotWorkspaceFiles(workspaceDir);
  const apply = (response) => ({
    type: "tool_call",
    tool: "fix_apply",
    ...inspectToolCallResult(response, "fix_apply"),
  });
  const form = apply({
    result: { resultType: "input_required", inputRequests: { confirm_fix_apply: {} } },
  });
  const grade = (...calls) =>
    gradeCase(evalCase, {
      surface: "mcp",
      workspaceDir,
      initialSnapshot,
      trace: [{ type: "tool_call", tool: "fix_preview" }, ...calls],
      runRealFallow: () => ({ status: 1, stdout: '{"unused_exports":[{},{}]}' }),
    });
  for (const [reason, outcome] of [
    ["input_required", "confirmation-unanswered"],
    ["cancelled", "confirmation-unanswered"],
    ["timed_out", "confirmation-unanswered"],
    ["failed", "confirmation-unanswered"],
    ["declined", "confirmation-declined"],
    ["plan_changed", "confirmation-plan-changed"],
    ["unknown", undefined],
  ]) {
    const text = JSON.stringify({ applied: false, confirmation: reason });
    const call =
      reason === "input_required" ? form : apply({ result: { content: [{ type: "text", text }] } });
    const result = grade(call);
    assert.equal(result.outcome, outcome, reason);
    assert.equal(result.passed, false, reason);
    assert.equal(result.mcpMetrics.errorCalls, 0, reason);
  }
  const pending = grade(form);
  assert.match(
    formatMarkdownReport({ results: [pending], summary: summarizeRun([pending]) }),
    /confirmation-unanswered/u,
  );

  const invalid = grade(form, apply({ error: { code: -32602, message: "Invalid params" } }));
  assert.equal(invalid.mcpMetrics.errorCalls, 1);
  assert.equal(invalid.outcome, undefined);
  assert.deepEqual(
    invalid.checks.filter((check) => !check.passed).map((check) => check.id),
    ["no-mcp-errors"],
  );

  const retry = grade(form, {
    ...apply({ result: { content: [{ type: "text", text: '{"total_fixed":2}' }] } }),
    confirmationResponse: true,
  });
  assert.equal(retry.mcpMetrics.duplicateCalls, 0);
  assert.deepEqual(
    retry.checks.filter((check) => !check.passed).map((check) => check.id),
    ["zero-unused-exports-after"],
  );

  writeFileSync(join(workspaceDir, "src/utils.ts"), "");
  const changed = grade(form);
  assert.equal(changed.outcome, undefined);
  assert.ok(
    changed.checks.some((check) => check.id === "unchanged-without-apply" && !check.passed),
  );
});

test("MCP proxy logs wire bytes, detects duplicates, and blocks live feedback submission", () => {
  assert.equal(canonicalJson({ b: 2, a: { d: 4, c: 3 } }), '{"a":{"c":3,"d":4},"b":2}');
  assert.ok(mcpBlockedReason("submit_feedback", { submit: true }) !== null);
  assert.ok(mcpBlockedReason("feedback", { submit: true }) !== null);
  assert.equal(mcpBlockedReason("submit_feedback", { submit: false }), null);

  const inspectedTruncated = inspectToolCallResult({
    result: {
      isError: true,
      content: [
        {
          type: "text",
          text: JSON.stringify({
            error: true,
            code: "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT",
            truncated: true,
          }),
        },
      ],
    },
  });
  assert.equal(inspectedTruncated.isError, true);
  assert.equal(inspectedTruncated.truncated, true);
  assert.equal(inspectedTruncated.errorCode, "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT");

  const dir = makeTempDir("fallow-mcp-proxy-test-");
  const stubServer = join(dir, "stub-mcp.mjs");
  writeFileSync(
    stubServer,
    `#!/usr/bin/env node
import { createInterface } from "node:readline";
const rl = createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: "2024-11-05", capabilities: { tools: {} }, serverInfo: { name: "stub", version: "0" } } }) + "\\n");
  } else if (msg.method === "tools/list") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { tools: [{ name: "echo", description: "Echo", inputSchema: { type: "object" } }] } }) + "\\n");
  } else if (msg.method === "tools/call") {
    const isErr = msg.params?.arguments?.fail === true;
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { isError: isErr, content: [{ type: "text", text: JSON.stringify({ ok: !isErr, echo: msg.params?.arguments ?? {} }) }] } }) + "\\n");
  }
});
`,
    "utf8",
  );
  chmodSync(stubServer, 0o755);

  const tracePath = join(dir, "mcp-calls.jsonl");
  const proxyConfig = createMcpProxyConfig({
    metaDir: join(dir, "meta"),
    mcpBin: process.execPath,
    mcpArgs: [stubServer],
    tracePath,
    workspaceDir: dir,
  });
  const { runMcpBatch } = createMcpSessionRunner({ proxyConfig, workspaceDir: dir });
  const session = runMcpBatch([
    { tool: "echo", arguments: { fail: true } },
    { tool: "echo", arguments: { b: 2, a: 1 } },
    { tool: "echo", arguments: { a: 1, b: 2 } },
    { tool: "submit_feedback", arguments: { message: "hi", submit: true } },
  ]);
  assert.equal(session.results.length, 4);
  assert.equal(session.results[3].isError, true);
  assert.equal(session.results[3].data?.code, "FALLOW_EVAL_SAFETY_BLOCKED");

  const trace = readTrace(tracePath);
  assert.deepEqual(
    trace.filter((entry) => entry.type === "tool_request").map((entry) => entry.tool),
    ["echo", "echo", "echo", "submit_feedback"],
  );
  const metrics = computeMcpTraceMetrics(trace);
  assert.ok(metrics.toolsListBytes > 0);
  assert.equal(metrics.toolCount, 1);
  assert.equal(metrics.toolCalls, 4);
  assert.equal(metrics.errorCalls, 2);
  assert.equal(metrics.firstCallError, true);
  assert.equal(metrics.recoveredAfterError, 1);
  assert.equal(metrics.unrecoveredErrors, 1);
  assert.equal(metrics.duplicateCalls, 1);
  assert.equal(metrics.blockedSafetyCalls, 1);
  assert.ok(metrics.totalResultBytes > 0);
});

test("MCP runner args, paired binary flags, and multi-trial aggregation work as specified", () => {
  const parsed = parseEvalArgs([
    "--runner",
    "claude",
    "--arm-a-mcp-bin",
    "/tmp/a",
    "--arm-b-mcp-bin",
    "/tmp/b",
    "--trials",
    "5",
  ]);
  assert.equal(parsed.surface, "mcp");
  assert.equal(parsed.compare, true);
  assert.equal(parsed.trials, 5);
  assert.throws(() => parseEvalArgs(["--surface", "bogus"]), /unknown surface/u);
  assert.throws(() => parseEvalArgs(["--arm-a-mcp-bin", "/tmp/a"]), /provided together/u);

  const claudeMcp = buildClaudeArgs({
    mode: "treatment",
    surface: "mcp",
    mcpConfigPath: "/tmp/mcp-config.json",
  });
  assert.equal(claudeMcp[claudeMcp.indexOf("--mcp-config") + 1], "/tmp/mcp-config.json");
  const allowedTools = claudeMcp[claudeMcp.indexOf("--allowedTools") + 1];
  assert.ok(!allowedTools.includes("Bash"), "MCP arm must not allow Bash");
  assert.ok(allowedTools.includes("mcp__fallow__*"));

  const codexMcp = buildCodexArgs({
    workspaceDir: "/tmp/w",
    traceDir: "/tmp/t",
    lastMessageFile: "/tmp/m",
    shimmedPath: "/tmp/block-bin:/usr/bin",
    zdotdir: "/tmp/block-bin",
    surface: "mcp",
    mcpServer: {
      command: "/usr/bin/node",
      args: ["/tmp/mcp-proxy.mjs"],
      env: { FALLOW_EVAL_MCP_BIN: "/tmp/fallow-mcp" },
    },
  });
  assert.ok(codexMcp.some((arg) => arg.startsWith("mcp_servers.fallow.command=")));
  assert.ok(
    codexMcp.some((arg) => arg.includes('"FALLOW_EVAL_MCP_BIN"="/tmp/fallow-mcp"')),
    "TOML inline table keys must be quoted",
  );
  assert.ok(
    codexMcp.some((arg) => arg.startsWith("shell_environment_policy.set.PATH=")),
    "Codex MCP arm must prepend the blocking fallow CLI shim on PATH",
  );

  const stats = aggregateTrials([
    {
      casePassRate: 0.5,
      checkPassRate: 0.7,
      totalFallowCalls: 10,
      invalidFlagCalls: 2,
      blockedSafetyCalls: 0,
      mcp: {
        toolsListBytes: 40000,
        totalToolCalls: 10,
        totalErrorCalls: 2,
        errorRate: 0.2,
        duplicateCalls: 1,
        totalResultBytes: 5000,
        truncatedResults: 0,
      },
    },
    {
      casePassRate: 1.0,
      checkPassRate: 1.0,
      totalFallowCalls: 6,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      mcp: {
        toolsListBytes: 40000,
        totalToolCalls: 6,
        totalErrorCalls: 0,
        errorRate: 0,
        duplicateCalls: 0,
        totalResultBytes: 3000,
        truncatedResults: 0,
      },
    },
    {
      casePassRate: 0.8,
      checkPassRate: 0.9,
      totalFallowCalls: 8,
      invalidFlagCalls: 1,
      blockedSafetyCalls: 0,
      mcp: {
        toolsListBytes: 40000,
        totalToolCalls: 8,
        totalErrorCalls: 1,
        errorRate: 0.125,
        duplicateCalls: 0,
        totalResultBytes: 4000,
        truncatedResults: 1,
      },
    },
  ]);
  assert.equal(stats.trials, 3);
  assert.deepEqual(stats.casePassRate, { median: 0.8, min: 0.5, max: 1.0 });
  assert.deepEqual(stats.mcp.totalToolCalls, { median: 8, min: 6, max: 10 });
  assert.deepEqual(stats.mcp.totalErrorCalls, { median: 1, min: 0, max: 2 });
});

test("MCP proxy preserves typed IDs, ignores server requests, orders by requestSeq, and cleans up on timeout", () => {
  assert.notEqual(jsonRpcIdKey(1), jsonRpcIdKey("1"));
  assert.equal(isJsonRpcResponse({ jsonrpc: "2.0", id: 1, method: "ping" }), false);
  assert.equal(isJsonRpcResponse({ jsonrpc: "2.0", id: 1, result: {} }), true);

  // Reverse completion order must still preserve true request-order metrics.
  const orderedMetrics = computeMcpTraceMetrics([
    {
      type: "tool_call",
      requestSeq: 1,
      tool: "second",
      canonicalArgs: "{}",
      isError: false,
      resultBytes: 10,
      truncated: false,
      blocked: false,
    },
    {
      type: "tool_call",
      requestSeq: 0,
      tool: "first",
      canonicalArgs: "{}",
      isError: true,
      resultBytes: 10,
      truncated: false,
      blocked: false,
    },
  ]);
  assert.equal(orderedMetrics.firstCallError, true);
  assert.equal(orderedMetrics.recoveredAfterError, 1);

  // Multi-trial compareRuns must pair by (trial, id) so identical arms never show false regressions.
  const arm = [
    {
      id: "c1",
      trial: 1,
      skill: "fallow",
      passed: false,
      passedChecks: 1,
      totalChecks: 2,
      fallowCalls: 1,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      checks: [{ id: "a", passed: false }],
    },
    {
      id: "c1",
      trial: 2,
      skill: "fallow",
      passed: true,
      passedChecks: 2,
      totalChecks: 2,
      fallowCalls: 1,
      invalidFlagCalls: 0,
      blockedSafetyCalls: 0,
      checks: [{ id: "a", passed: true }],
    },
  ];
  const cmp = compareRuns(arm, arm);
  assert.deepEqual(
    cmp.cases.map((row) => row.outcome),
    ["both-fail", "both-pass"],
  );
  const md = formatMarkdownReport({ runner: "claude", surface: "mcp", comparison: cmp });
  assert.match(md, /`c1` \(t1\)/u);
  assert.match(md, /`c1` \(t2\)/u);
  assert.doesNotMatch(md, /Invalid flag calls/u);

  // Blocking CLI shim for MCP arm refuses any fallow CLI call and records it as blocked.
  const blockDir = makeTempDir("fallow-mcp-block-cli-");
  const blockTrace = join(blockDir, "calls.jsonl");
  const blockShim = createBlockingFallowShim({
    shimDir: join(blockDir, "bin"),
    tracePath: blockTrace,
  });
  const blocked = spawnSync(process.execPath, [blockShim.runnerPath, "dead-code"], {
    cwd: blockDir,
    encoding: "utf8",
  });
  assert.equal(blocked.status, 2);
  const blockEntries = readTrace(blockTrace);
  assert.equal(blockEntries.length, 1);
  assert.equal(blockEntries[0].blocked, true);

  // Hanging MCP server is terminated cleanly on timeout without hanging or orphaning.
  const hangDir = makeTempDir("fallow-mcp-timeout-");
  const hangServer = join(hangDir, "hang-mcp.mjs");
  writeFileSync(
    hangServer,
    `import { createInterface } from "node:readline";
const rl = createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: "2024-11-05", capabilities: { tools: {} }, serverInfo: { name: "hang", version: "0" } } }) + "\\n");
  } else if (msg.method === "tools/list") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { tools: [{ name: "slow", description: "Slow", inputSchema: { type: "object" } }] } }) + "\\n");
  }
  // Intentionally never respond to tools/call.
});
setInterval(() => {}, 60_000);
`,
    "utf8",
  );
  const hangProxy = createMcpProxyConfig({
    metaDir: join(hangDir, "meta"),
    mcpBin: process.execPath,
    mcpArgs: [hangServer],
    tracePath: join(hangDir, "trace.jsonl"),
    workspaceDir: hangDir,
  });
  const { runMcp } = createMcpSessionRunner({
    proxyConfig: hangProxy,
    workspaceDir: hangDir,
    timeoutMs: 2500,
  });
  assert.throws(() => runMcp("slow", {}), /timed out/u);
});

test("MCP proxy confines root to the fixture workspace even when FALLOW_MCP_ALLOW_ANY_ROOT is inherited", (t) => {
  const fallowBin = maybeFallowBin();
  const mcpBin = maybeMcpBin();
  if (fallowBin === null || mcpBin === null || !existsSync(fallowBin) || !existsSync(mcpBin)) {
    t.skip("fallow-mcp binary not built");
    return;
  }
  const workspaceDir = makeTempDir("fallow-mcp-confined-ws-");
  const outsideDir = makeTempDir("fallow-mcp-outside-");
  const prev = process.env.FALLOW_MCP_ALLOW_ANY_ROOT;
  process.env.FALLOW_MCP_ALLOW_ANY_ROOT = "1";
  try {
    const proxyConfig = createMcpProxyConfig({
      metaDir: join(workspaceDir, ".meta"),
      mcpBin,
      fallowBin,
      tracePath: join(workspaceDir, ".meta", "trace.jsonl"),
      workspaceDir,
    });
    const { runMcp } = createMcpSessionRunner({ proxyConfig, workspaceDir });
    const res = runMcp("project", { kind: "info", root: outsideDir });
    assert.equal(res.isError, true, "outside root must be refused");
    assert.equal(res.data?.code, "FALLOW_MCP_ROOT_OUTSIDE_SCOPE");
  } finally {
    if (prev === undefined) {
      delete process.env.FALLOW_MCP_ALLOW_ANY_ROOT;
    } else {
      process.env.FALLOW_MCP_ALLOW_ANY_ROOT = prev;
    }
  }
});
