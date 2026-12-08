import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";
import { executeLiveRun, parseEvalArgs, resolveFallowBinary, verifyCases } from "./skill-eval.mjs";
import { EVAL_CASES, selectCases } from "./skill-eval/cases.mjs";
import {
  compareRuns,
  formatMarkdownReport,
  gradeCase,
  hasInvalidFlagError,
  isHelpInvocation,
  summarizeRun,
  usesJsonFormat,
  usesQuietFlag,
} from "./skill-eval/grader.mjs";
import { buildClaudeArgs, buildCodexArgs } from "./skill-eval/runners.mjs";
import { createFallowShim, readTrace } from "./skill-eval/shim.mjs";

const maybeFallowBin = () => {
  try {
    return resolveFallowBinary(process.env.FALLOW_SKILL_EVAL_BIN ?? null);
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
  assert.throws(() => parseEvalArgs(["--runner", "unknown"]), /unknown runner/u);
  assert.throws(() => parseEvalArgs(["--mode", "invalid"]), /unknown mode/u);
  assert.throws(() => parseEvalArgs(["--format", "xml"]), /unknown format/u);
  assert.throws(() => parseEvalArgs(["--runner", "command"]), /requires --runner-cmd/u);
  assert.throws(() => parseEvalArgs(["--compare"]), /requires a live runner/u);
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
  });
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
