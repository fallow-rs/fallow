#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import { parseOptions } from "./lib/options.mjs";
import { EVAL_CASES, formatCallSummary, selectCases } from "./skill-eval/cases.mjs";
import { d3Cases } from "./skill-eval/d3-cases.mjs";
import { d3Observation, formatD3Report, identifyD3Binaries, runD3 } from "./skill-eval/d3.mjs";
import { createFixture, snapshotWorkspaceFiles, stageSkillCopy } from "./skill-eval/fixtures.mjs";
import {
  aggregateTrials,
  compareRuns,
  formatMarkdownReport,
  gradeCase,
  summarizeRun,
} from "./skill-eval/grader.mjs";
import { createMcpSessionRunner } from "./skill-eval/mcp-client.mjs";
import { createMcpProxyConfig } from "./skill-eval/mcp-proxy.mjs";
import {
  runWithClaude,
  runWithCodex,
  runWithCustomCommand,
  runWithGemini,
  runWithOpencode,
} from "./skill-eval/runners.mjs";
import { createBlockingFallowShim, createFallowShim, readTrace } from "./skill-eval/shim.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const VALID_RUNNERS = new Set(["verify", "codex", "claude", "opencode", "gemini", "command"]);
const VALID_MODES = new Set(["treatment", "baseline"]);
const VALID_SURFACES = new Set(["cli", "mcp"]);
const VALID_FORMATS = new Set(["human", "json", "markdown"]);

export const helpText = () => `Usage: node scripts/skill-eval.mjs [options]

Behavioral evaluation harness for the released fallow and fallow-setup skills
across both the CLI and MCP surfaces.

D3 MCP evaluation (25 tasks, baseline mode):
  --suite d3 --list
  --suite d3 --verify-cases [--d3-version v3|v4] (default: v4, offline)
  --suite d3 --runner both --v3-bin-dir DIR --v4-bin-dir DIR --format json
  Each directory must contain fallow and fallow-mcp. All v3 trials finish
  before v4 starts. The release gate requires both runners and 3 trials
  (default). Use --runner claude or codex or another --trials count for a
  diagnostic comparison. A diagnostic pass exits 0 with gatePassed set
  to null. Each runner fails if v4 has more refusals than v3 or makes
  no call in more than 3 of 75 trials (4% rounded down). All v4 trials
  with calls count toward first-choice accuracy and total tool errors.
  Only pairs with calls on both versions count toward report and
  error-rate comparisons.
  On each runner, v4 must obtain at least as many reports as v3, have no
  higher tool error rate, and choose the right tool first at least 95% of the time.
  The first call must match the reference tool and its kind or target
  type after defaults apply. A first call to code_execute misses this check.
  Each runner must report the same set of model IDs on both versions.
  A blocked call or an incomplete trial invalidates the run.
  JSON includes the version and SHA-256 digest of each binary. The v3 and
  v4 builds of each executable must have different digests.

Options:
  --verify-cases         Verify every case's reference sequence and negative controls
                         against the real fallow / fallow-mcp binary (offline, no LLM calls)
  --surface <name>       Evaluation surface: cli or mcp (default: cli)
  --runner <name>        Runner backend: verify, codex, claude, opencode, gemini, or command (default: verify)
  --runner-cmd <cmd>     External command when --runner command is selected
  --mode <mode>          Run mode: treatment (with skill) or baseline (no skill)
  --compare              Run both baseline and treatment (or arm A vs arm B MCP binaries)
  --trials <n>           Number of repeated trials per arm for live runs (default: 1)
  --skill <name>         Filter cases to one skill: fallow or fallow-setup
  --case <id>            Filter to a single case id
  --fallow-bin <path>    Path to the fallow binary (default: target/debug/fallow or PATH)
  --mcp-bin <path>       Path to the fallow-mcp binary (default: target/debug/fallow-mcp or PATH)
  --arm-a-mcp-bin <path> Arm A fallow-mcp binary for paired A/B comparison
  --arm-b-mcp-bin <path> Arm B fallow-mcp binary for paired A/B comparison
  --model <model>        Optional model name forwarded to codex, claude, opencode, or gemini
  --format <fmt>         Output format: human, json, or markdown (default: human)
  --report-out <path>    Write the full JSON report to this file
  --timeout-ms <ms>      Per-case timeout in milliseconds for live runners (default: 180000)
  --list                 List all eval cases and exit 0
  -h, --help             Print this help message
`;

const resolveNamedBinary = (binaryName, buildHint, explicitPath = null, root = ROOT) => {
  if (explicitPath) {
    const resolved = resolve(explicitPath);
    if (!existsSync(resolved)) {
      throw new Error(`${binaryName} binary not found at ${resolved}`);
    }
    return resolved;
  }
  const suffix = process.platform === "win32" ? ".exe" : "";
  const targetDir = process.env.CARGO_TARGET_DIR
    ? resolve(process.env.CARGO_TARGET_DIR)
    : join(root, "target");
  for (const profile of ["debug", "release"]) {
    const candidate = join(targetDir, profile, `${binaryName}${suffix}`);
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  const probe = spawnSync(process.platform === "win32" ? "where" : "which", [binaryName], {
    encoding: "utf8",
  });
  if (probe.status === 0) {
    const first = (probe.stdout ?? "").trim().split(/\r?\n/u)[0];
    if (first && existsSync(first)) return first;
  }
  throw new Error(`${binaryName} binary not found. ${buildHint}`);
};

export const resolveFallowBinary = (explicitPath = null, root = ROOT) =>
  resolveNamedBinary(
    "fallow",
    "Build it with `cargo build -p fallow-cli --bin fallow` or pass --fallow-bin <path>.",
    explicitPath,
    root,
  );

export const resolveMcpBinary = (explicitPath = null, root = ROOT) =>
  resolveNamedBinary(
    "fallow-mcp",
    "Build it with `cargo build -p fallow-mcp --bin fallow-mcp` or pass --mcp-bin <path>.",
    explicitPath,
    root,
  );

const makeRealFallowRunner = (realBin, workspaceDir, tmpDir) => (args) => {
  const result = spawnSync(realBin, args, {
    cwd: workspaceDir,
    encoding: "utf8",
    env: {
      ...process.env,
      DO_NOT_TRACK: "1",
      TMPDIR: tmpDir,
      TMP: tmpDir,
      TEMP: tmpDir,
    },
    maxBuffer: 16 * 1024 * 1024,
  });
  return {
    status: result.status ?? (result.error ? 2 : 1),
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
};

// Invoke the Node shim script directly with an argv array (`shell: false`) so
// multi-word arguments and paths with spaces stay intact on Windows and Unix.
const makeShimmedFallowRunner = (shim, workspaceDir) => (args) => {
  const result = spawnSync(process.execPath, [shim.runnerPath, ...args], {
    cwd: workspaceDir,
    encoding: "utf8",
    env: shim.env,
    shell: false,
    maxBuffer: 16 * 1024 * 1024,
  });
  return {
    status: result.status ?? (result.error ? 2 : 1),
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
};

const withEvalSandbox = (
  evalCase,
  { fallowBin, mcpBin = null, surface = "cli", mode, repoRoot = ROOT, timeoutMs = 180_000 },
  fn,
) => {
  const sandboxRoot = realpathSync(mkdtempSync(join(tmpdir(), "fallow-skill-eval-")));
  try {
    const workspaceDir = join(sandboxRoot, "workspace");
    const shimDir = join(sandboxRoot, "bin");
    const traceDir = join(sandboxRoot, "trace");
    const metaDir = join(sandboxRoot, "meta");
    const codexHomeDir = join(sandboxRoot, "codex-home");
    const skillRoot = join(sandboxRoot, "skills");
    const fallowTmpDir = join(sandboxRoot, "tmp");
    for (const dir of [traceDir, metaDir, codexHomeDir, fallowTmpDir]) {
      mkdirSync(dir, { recursive: true });
    }
    const tracePath = join(traceDir, "calls.jsonl");

    createFixture(evalCase.fixture, workspaceDir);
    const initialSnapshot = snapshotWorkspaceFiles(workspaceDir);
    const stagedSkill =
      mode === "treatment"
        ? stageSkillCopy({ repoRoot, skillRoot, skillName: evalCase.skill })
        : null;
    const shim =
      surface === "mcp"
        ? createBlockingFallowShim({ shimDir, tracePath })
        : createFallowShim({
            shimDir,
            realBin: fallowBin,
            tracePath,
            tmpDir: fallowTmpDir,
          });
    const runRealFallow = makeRealFallowRunner(fallowBin, workspaceDir, fallowTmpDir);
    const runFallow = makeShimmedFallowRunner(shim, workspaceDir);

    let mcpServer = null;
    let mcpRunner = null;
    if (surface === "mcp") {
      mcpServer = createMcpProxyConfig({
        d3: Boolean(evalCase.mcp?.expectedTool),
        metaDir,
        mcpBin,
        fallowBin,
        tracePath,
        workspaceDir,
        extraEnv: evalCase.mcp?.extraEnv ?? {},
      });
      mcpRunner = createMcpSessionRunner({
        proxyConfig: mcpServer,
        workspaceDir,
        timeoutMs,
      });
    }

    return fn({
      workspaceDir,
      initialSnapshot,
      shimDir,
      traceDir,
      metaDir,
      codexHomeDir,
      fallowTmpDir,
      tracePath,
      skillDir: stagedSkill?.skillDir ?? null,
      skillPath: stagedSkill?.skillMdPath ?? null,
      shim,
      mcpServer,
      runFallow,
      runRealFallow,
      runMcp: mcpRunner?.runMcp ?? null,
      runMcpBatch: mcpRunner?.runMcpBatch ?? null,
    });
  } finally {
    rmSync(sandboxRoot, { recursive: true, force: true });
  }
};

/**
 * Verify every selected case offline against the real fallow / fallow-mcp binary:
 * - each case's `referenceRun` must pass every check;
 * - each case's `negativeControls` must fail the expected check.
 */
export const verifyCases = ({
  cases,
  fallowBin,
  mcpBin = null,
  surface = "cli",
  repoRoot = ROOT,
}) => {
  const results = [];
  const runnable = cases.filter((item) =>
    surface === "mcp" ? Boolean(item.mcp?.referenceRun) : Boolean(item.referenceRun),
  );
  for (const evalCase of runnable) {
    const surfaceDef = surface === "mcp" ? evalCase.mcp : evalCase;
    const positive = withEvalSandbox(
      evalCase,
      { fallowBin, mcpBin, surface, mode: "treatment", repoRoot },
      ({
        workspaceDir,
        initialSnapshot,
        tracePath,
        runFallow,
        runRealFallow,
        runMcp,
        runMcpBatch,
      }) => {
        const responseText = surfaceDef.referenceRun({
          runFallow,
          runMcp,
          runMcpBatch,
          workspaceDir,
        });
        const trace = readTrace(tracePath);
        return {
          ...gradeCase(evalCase, {
            surface,
            trace,
            workspaceDir,
            initialSnapshot,
            responseText,
            runRealFallow,
          }),
          calls: formatCallSummary(trace, surface),
        };
      },
    );

    const negativeControls = (surfaceDef.negativeControls ?? []).map((control) =>
      withEvalSandbox(
        evalCase,
        { fallowBin, mcpBin, surface, mode: "baseline", repoRoot },
        ({
          workspaceDir,
          initialSnapshot,
          tracePath,
          runFallow,
          runRealFallow,
          runMcp,
          runMcpBatch,
        }) => {
          const responseText = control.run({ runFallow, runMcp, runMcpBatch, workspaceDir });
          const trace = readTrace(tracePath);
          const graded = gradeCase(evalCase, {
            surface,
            trace,
            workspaceDir,
            initialSnapshot,
            responseText,
            runRealFallow,
          });
          const targetCheck = graded.checks.find(
            (check) => check.id === control.expectedFailedCheck,
          );
          const caught =
            targetCheck !== undefined &&
            !targetCheck.passed &&
            (!control.expectedPassedCheck ||
              graded.checks.some(
                (check) => check.id === control.expectedPassedCheck && check.passed,
              ));
          return {
            name: control.name,
            expectedFailedCheck: control.expectedFailedCheck,
            caught,
            failedChecks: graded.checks.filter((check) => !check.passed).map((check) => check.id),
          };
        },
      ),
    );

    const allNegativesCaught = negativeControls.every((item) => item.caught);
    results.push({
      ...positive,
      passed: positive.passed && allNegativesCaught,
      negativeControls,
    });
  }
  return results;
};

/** Run the selected cases through a live agent runner in one mode (`baseline` or `treatment`). */
export const executeLiveRun = ({
  cases,
  runner,
  runnerCmd = null,
  surface = "cli",
  mode,
  fallowBin,
  mcpBin = null,
  model = null,
  timeoutMs = 180_000,
  repoRoot = ROOT,
}) =>
  cases.map((evalCase) =>
    withEvalSandbox(
      evalCase,
      { fallowBin, mcpBin, surface, mode, repoRoot, timeoutMs },
      ({
        workspaceDir,
        initialSnapshot,
        traceDir,
        metaDir,
        codexHomeDir,
        fallowTmpDir,
        tracePath,
        skillDir,
        skillPath,
        shim,
        mcpServer,
        runRealFallow,
      }) => {
        const liveEnv = shim.env;
        const execution =
          runner === "codex"
            ? runWithCodex({
                prompt: evalCase.prompt,
                recordSession: Boolean(evalCase.mcp?.expectedTool),
                workspaceDir,
                traceDir,
                metaDir,
                codexHomeDir,
                fallowTmpDir,
                skillDir,
                skillName: evalCase.skill,
                mode,
                surface,
                shim,
                mcpServer,
                model,
                timeoutMs,
              })
            : runner === "claude"
              ? runWithClaude({
                  prompt: evalCase.prompt,
                  workspaceDir,
                  env: liveEnv,
                  mode,
                  surface,
                  mcpServer,
                  skillPath,
                  skillDir,
                  model,
                  writableDirs: [traceDir, fallowTmpDir],
                  timeoutMs,
                })
              : runner === "opencode"
                ? runWithOpencode({
                    prompt: evalCase.prompt,
                    workspaceDir,
                    metaDir,
                    env: liveEnv,
                    mode,
                    surface,
                    mcpServer,
                    skillDir,
                    skillName: evalCase.skill,
                    model,
                    timeoutMs,
                  })
                : runner === "gemini"
                  ? runWithGemini({
                      prompt: evalCase.prompt,
                      workspaceDir,
                      metaDir,
                      env: liveEnv,
                      mode,
                      surface,
                      mcpServer,
                      skillDir,
                      skillName: evalCase.skill,
                      model,
                      timeoutMs,
                    })
                  : runWithCustomCommand({
                      runnerCmd,
                      prompt: evalCase.prompt,
                      workspaceDir,
                      skillPath,
                      mode,
                      surface,
                      mcpServer,
                      tracePath,
                      env: liveEnv,
                      timeoutMs,
                    });

        const trace = readTrace(tracePath);
        const graded = gradeCase(evalCase, {
          surface,
          trace,
          workspaceDir,
          initialSnapshot,
          responseText: execution.responseText,
          runRealFallow,
          usage: execution.usage ?? null,
          turns: execution.turns ?? null,
          runnerResult: { exitCode: execution.exitCode, error: execution.error },
        });

        return {
          ...graded,
          ...(evalCase.mcp?.expectedTool
            ? d3Observation(trace, graded, evalCase.mcp, execution.responseText)
            : {}),
          modelIds: execution.modelIds ?? [],
          mode,
          durationMs: execution.durationMs,
          runnerExitCode: execution.exitCode,
          runnerError: execution.error,
          usage: execution.usage ?? null,
          responsePreview: execution.responseText.slice(0, 600),
          calls: formatCallSummary(trace, surface),
        };
      },
    ),
  );

const runTrials = (trials, runOnce) => {
  const trialRuns = [];
  for (let i = 0; i < trials; i += 1) {
    const trial = i + 1;
    const results = runOnce(i).map((item) => (trials > 1 ? { ...item, trial } : item));
    trialRuns.push({
      trial,
      summary: summarizeRun(results),
      results,
    });
  }
  return {
    trialRuns,
    results: trialRuns.flatMap((entry) => entry.results),
    trialStats: trials > 1 ? aggregateTrials(trialRuns.map((entry) => entry.summary)) : null,
  };
};

const formatHumanReport = (report) => {
  if (report.comparison) {
    return formatMarkdownReport(report);
  }
  const surfaceTag = report.surface && report.surface !== "cli" ? `, ${report.surface}` : "";
  const lines = [
    `skill-eval (${report.runner}, ${report.mode}${surfaceTag}): ${report.summary.passedCases}/${report.summary.totalCases} cases passed (${report.summary.passedChecks}/${report.summary.totalChecks} checks)`,
  ];
  if (report.summary.mcp) {
    const mcp = report.summary.mcp;
    lines.push(
      `  mcp: ${mcp.totalToolCalls} calls, ${mcp.totalErrorCalls} errors, ${mcp.duplicateCalls} duplicates, ${mcp.totalResultBytes} result bytes, tools/list=${mcp.toolsListBytes ?? "n/a"} bytes`,
    );
  }
  for (const item of report.results) {
    const status = item.outcome ?? (item.passed ? "PASS" : "FAIL");
    lines.push(
      `  [${status}] ${item.id} (${item.skill}) - ${item.passedChecks}/${item.totalChecks} checks, ${item.fallowCalls} fallow calls`,
    );
    for (const check of item.checks.filter((candidate) => !candidate.passed)) {
      lines.push(`      failed ${check.id}: ${check.detail}`);
    }
    for (const control of (item.negativeControls ?? []).filter((candidate) => !candidate.caught)) {
      lines.push(
        `      negative control ${control.name} did not fail expected check ${control.expectedFailedCheck} (failed: ${control.failedChecks.join(", ") || "none"})`,
      );
    }
  }
  return `${lines.join("\n")}\n`;
};

const SPEC = {
  "--suite": { key: "suite", type: "string" },
  "--v3-bin-dir": { key: "v3Dir", type: "string" },
  "--v4-bin-dir": { key: "v4Dir", type: "string" },
  "--d3-version": { key: "d3Version", type: "string" },
  "--verify-cases": { key: "verifyCases", type: "flag" },
  "--surface": { key: "surface", type: "string" },
  "--runner": { key: "runner", type: "string" },
  "--runner-cmd": { key: "runnerCmd", type: "string" },
  "--mode": { key: "mode", type: "string" },
  "--compare": { key: "compare", type: "flag" },
  "--trials": { key: "trials", type: "positiveInt" },
  "--skill": { key: "skill", type: "string" },
  "--case": { key: "caseId", type: "string" },
  "--fallow-bin": { key: "fallowBin", type: "string" },
  "--mcp-bin": { key: "mcpBin", type: "string" },
  "--arm-a-mcp-bin": { key: "armAMcpBin", type: "string" },
  "--arm-b-mcp-bin": { key: "armBMcpBin", type: "string" },
  "--model": { key: "model", type: "string" },
  "--format": { key: "format", type: "string" },
  "--report-out": { key: "reportOut", type: "string" },
  "--timeout-ms": { key: "timeoutMs", type: "positiveInt" },
  "--list": { key: "list", type: "flag" },
  "--help": { key: "help", type: "flag" },
  "-h": { key: "help", type: "flag" },
};

export const parseEvalArgs = (argv) => {
  const options = parseOptions(argv, SPEC, {
    verifyCases: false,
    surface: null,
    runner: "verify",
    runnerCmd: null,
    mode: null,
    compare: false,
    trials: null,
    skill: null,
    caseId: null,
    fallowBin: null,
    mcpBin: null,
    armAMcpBin: null,
    armBMcpBin: null,
    model: null,
    format: "human",
    reportOut: null,
    timeoutMs: 180_000,
    list: false,
    help: false,
  });

  if (options.verifyCases) {
    options.runner = "verify";
  }
  if (options.suite !== undefined && options.suite !== "d3") {
    throw new Error(`unknown suite: ${options.suite}`);
  }
  const d3 = options.suite === "d3";
  options.surface ??= d3 ? "mcp" : "cli";
  options.mode ??= d3 ? "baseline" : "treatment";
  options.trials ??= d3 ? 3 : 1;
  if (d3) {
    if (
      options.surface !== "mcp" ||
      options.mode !== "baseline" ||
      options.compare ||
      options.armAMcpBin ||
      options.armBMcpBin ||
      options.skill ||
      options.caseId ||
      options.runnerCmd ||
      options.runner === "command"
    ) {
      throw new Error(
        "D3 requires all 25 MCP cases in baseline mode with verify, claude, codex or both",
      );
    }
    if (options.runner === "verify") {
      options.d3Version ??= "v4";
      if (!["v3", "v4"].includes(options.d3Version) || options.v3Dir || options.v4Dir) {
        throw new Error("D3 verification uses --d3-version v3|v4 with --fallow-bin and --mcp-bin");
      }
    } else if (
      !options.v3Dir ||
      !options.v4Dir ||
      options.d3Version ||
      options.fallowBin ||
      options.mcpBin
    ) {
      throw new Error(
        "D3 live runs require --v3-bin-dir and --v4-bin-dir for the two binary pairs",
      );
    }
    if (options.runner === "both" && options.model) {
      throw new Error("--model requires a single runner");
    }
  } else if (options.v3Dir || options.v4Dir || options.d3Version) {
    throw new Error("version options require --suite d3");
  }
  if (!VALID_SURFACES.has(options.surface)) {
    throw new Error(`unknown surface: ${options.surface}`);
  }
  if (!VALID_RUNNERS.has(options.runner) && !(d3 && options.runner === "both")) {
    throw new Error(`unknown runner: ${options.runner}`);
  }
  if (!VALID_MODES.has(options.mode)) {
    throw new Error(`unknown mode: ${options.mode}`);
  }
  if (!VALID_FORMATS.has(options.format)) {
    throw new Error(`unknown format: ${options.format}`);
  }
  if (options.runner === "command" && !options.runnerCmd) {
    throw new Error("--runner command requires --runner-cmd <cmd>");
  }
  if (Boolean(options.armAMcpBin) !== Boolean(options.armBMcpBin)) {
    throw new Error("--arm-a-mcp-bin and --arm-b-mcp-bin must be provided together");
  }
  if (options.armAMcpBin && options.armBMcpBin) {
    options.surface = "mcp";
    options.compare = true;
  }
  if (options.compare && options.runner === "verify") {
    throw new Error("--compare requires a live runner (--runner codex|claude|command)");
  }
  return options;
};

const d3Binaries = (directory) => {
  const suffix = process.platform === "win32" ? ".exe" : "";
  return {
    fallowBin: resolveFallowBinary(join(directory, `fallow${suffix}`)),
    mcpBin: resolveMcpBinary(join(directory, `fallow-mcp${suffix}`)),
  };
};

export const main = (argv = process.argv.slice(2)) => {
  const options = parseEvalArgs(argv);
  if (options.help) {
    process.stdout.write(helpText());
    return 0;
  }
  const d3 = options.suite === "d3";
  if (options.list) {
    const listed = d3
      ? d3Cases(options.d3Version ?? "v4")
      : argv.includes("--surface") || argv.some((arg) => arg.startsWith("--surface="))
        ? selectCases({ surface: options.surface })
        : EVAL_CASES;
    for (const item of listed) {
      process.stdout.write(`${item.id}\t${item.skill}\t${item.title}\n`);
    }
    return 0;
  }

  if (d3 && options.runner !== "verify") {
    const binaries = { v3: d3Binaries(options.v3Dir), v4: d3Binaries(options.v4Dir) };
    for (const name of ["fallowBin", "mcpBin"]) {
      if (realpathSync(binaries.v3[name]) === realpathSync(binaries.v4[name])) {
        throw new Error("D3 needs distinct v3 and v4 binaries");
      }
    }
    const report = runD3({ ...options, binaries }, executeLiveRun);
    writeReport(report, options);
    return report.passed ? 0 : 1;
  }

  const cases = d3
    ? d3Cases(options.d3Version)
    : selectCases({
        skill: options.skill,
        caseId: options.caseId,
        surface: options.surface,
      });
  if (cases.length === 0) {
    throw new Error("no eval cases matched the provided filters");
  }

  const fallowBin = resolveFallowBinary(options.fallowBin);
  const hasPairedMcpBins = Boolean(options.armAMcpBin && options.armBMcpBin);
  const mcpBin =
    options.surface === "mcp" && !hasPairedMcpBins ? resolveMcpBinary(options.mcpBin) : null;
  const armAMcpBin = hasPairedMcpBins ? resolveMcpBinary(options.armAMcpBin) : mcpBin;
  const armBMcpBin = hasPairedMcpBins ? resolveMcpBinary(options.armBMcpBin) : mcpBin;
  let report;
  let exitCode = 0;

  if (options.runner === "verify") {
    const results = verifyCases({ cases, fallowBin, mcpBin, surface: options.surface });
    const summary = summarizeRun(results);
    report = {
      runner: "verify",
      ...(d3
        ? {
            suite: "d3",
            version: options.d3Version,
            builds: { [options.d3Version]: identifyD3Binaries({ fallowBin, mcpBin }) },
          }
        : {}),
      surface: options.surface,
      mode: "verify-cases",
      summary,
      results,
    };
    exitCode = summary.passedCases === summary.totalCases ? 0 : 1;
  } else if (options.compare) {
    const armAMode = hasPairedMcpBins ? options.mode : "baseline";
    const armBMode = hasPairedMcpBins ? options.mode : "treatment";
    const baselineRun = runTrials(options.trials, () =>
      executeLiveRun({
        cases,
        runner: options.runner,
        runnerCmd: options.runnerCmd,
        surface: options.surface,
        mode: armAMode,
        fallowBin,
        mcpBin: armAMcpBin,
        model: options.model,
        timeoutMs: options.timeoutMs,
      }),
    );
    const treatmentRun = runTrials(options.trials, () =>
      executeLiveRun({
        cases,
        runner: options.runner,
        runnerCmd: options.runnerCmd,
        surface: options.surface,
        mode: armBMode,
        fallowBin,
        mcpBin: armBMcpBin,
        model: options.model,
        timeoutMs: options.timeoutMs,
      }),
    );
    const comparison = compareRuns(baselineRun.results, treatmentRun.results);
    report = {
      runner: options.runner,
      surface: options.surface,
      mode: "compare",
      trials: options.trials,
      model: options.model,
      ...(hasPairedMcpBins ? { armALabel: "Arm A", armBLabel: "Arm B" } : {}),
      comparison,
      ...(options.trials > 1
        ? {
            trialStats: {
              baseline: baselineRun.trialStats,
              treatment: treatmentRun.trialStats,
            },
          }
        : {}),
      baselineResults: baselineRun.results,
      treatmentResults: treatmentRun.results,
    };
    const baselineRan = baselineRun.results.every((result) => result.runnerExitCode === 0);
    const treatmentPassed = comparison.treatment.passedCases === comparison.treatment.totalCases;
    exitCode = baselineRan && treatmentPassed ? 0 : 1;
  } else {
    const run = runTrials(options.trials, () =>
      executeLiveRun({
        cases,
        runner: options.runner,
        runnerCmd: options.runnerCmd,
        surface: options.surface,
        mode: options.mode,
        fallowBin,
        mcpBin,
        model: options.model,
        timeoutMs: options.timeoutMs,
      }),
    );
    const summary = summarizeRun(run.results);
    report = {
      runner: options.runner,
      surface: options.surface,
      mode: options.mode,
      trials: options.trials,
      model: options.model,
      summary,
      ...(run.trialStats ? { trialStats: run.trialStats } : {}),
      results: run.results,
    };
    exitCode = summary.passedCases === summary.totalCases ? 0 : 1;
  }

  writeReport(report, options);
  return exitCode;
};

const writeReport = (report, options) => {
  if (options.reportOut) {
    const target = resolve(options.reportOut);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  }

  if (options.format === "json") {
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  } else if (report.comparisons) {
    process.stdout.write(formatD3Report(report));
  } else if (options.format === "markdown") {
    process.stdout.write(formatMarkdownReport(report));
  } else {
    process.stdout.write(formatHumanReport(report));
  }
};

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runCliMain(main);
}
