#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import { parseOptions } from "./lib/options.mjs";
import { EVAL_CASES, formatCallSummary, selectCases } from "./skill-eval/cases.mjs";
import { createFixture, snapshotWorkspaceFiles, stageSkillCopy } from "./skill-eval/fixtures.mjs";
import {
  compareRuns,
  formatMarkdownReport,
  gradeCase,
  summarizeRun,
} from "./skill-eval/grader.mjs";
import { runWithClaude, runWithCodex, runWithCustomCommand } from "./skill-eval/runners.mjs";
import { createFallowShim, readTrace } from "./skill-eval/shim.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const VALID_RUNNERS = new Set(["verify", "codex", "claude", "command"]);
const VALID_MODES = new Set(["treatment", "baseline"]);
const VALID_FORMATS = new Set(["human", "json", "markdown"]);

export const helpText = () => `Usage: node scripts/skill-eval.mjs [options]

Behavioral evaluation harness for the released fallow and fallow-setup skills.

Options:
  --verify-cases        Verify every case's reference sequence and negative controls
                        against the real fallow binary (offline, no LLM calls)
  --runner <name>       Runner backend: verify, codex, claude, or command (default: verify)
  --runner-cmd <cmd>    External command when --runner command is selected
  --mode <mode>         Run mode: treatment (with skill) or baseline (no skill)
  --compare             Run both baseline and treatment and print the A/B delta
  --skill <name>        Filter cases to one skill: fallow or fallow-setup
  --case <id>           Filter to a single case id
  --fallow-bin <path>   Path to the fallow binary (default: target/debug/fallow or PATH)
  --model <model>       Optional model name forwarded to codex or claude
  --format <fmt>        Output format: human, json, or markdown (default: human)
  --report-out <path>   Write the full JSON report to this file
  --timeout-ms <ms>     Per-case timeout in milliseconds for live runners (default: 180000)
  --list                List all eval cases and exit 0
  -h, --help            Print this help message
`;

export const resolveFallowBinary = (explicitPath = null, root = ROOT) => {
  if (explicitPath) {
    const resolved = resolve(explicitPath);
    if (!existsSync(resolved)) {
      throw new Error(`fallow binary not found at ${resolved}`);
    }
    return resolved;
  }
  const suffix = process.platform === "win32" ? ".exe" : "";
  const targetDir = process.env.CARGO_TARGET_DIR
    ? resolve(process.env.CARGO_TARGET_DIR)
    : join(root, "target");
  for (const profile of ["debug", "release"]) {
    const candidate = join(targetDir, profile, `fallow${suffix}`);
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  const probe = spawnSync(process.platform === "win32" ? "where" : "which", ["fallow"], {
    encoding: "utf8",
  });
  if (probe.status === 0) {
    const first = (probe.stdout ?? "").trim().split(/\r?\n/u)[0];
    if (first && existsSync(first)) return first;
  }
  throw new Error(
    "fallow binary not found. Build it with `cargo build -p fallow-cli --bin fallow` or pass --fallow-bin <path>.",
  );
};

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

const withEvalSandbox = (evalCase, { fallowBin, mode, repoRoot = ROOT }, fn) => {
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
    const shim = createFallowShim({
      shimDir,
      realBin: fallowBin,
      tracePath,
      tmpDir: fallowTmpDir,
    });
    const runRealFallow = makeRealFallowRunner(fallowBin, workspaceDir, fallowTmpDir);
    const runFallow = makeShimmedFallowRunner(shim, workspaceDir);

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
      runFallow,
      runRealFallow,
    });
  } finally {
    rmSync(sandboxRoot, { recursive: true, force: true });
  }
};

/**
 * Verify every selected case offline against the real fallow binary:
 * - each case's `referenceRun` must pass every check;
 * - each case's `negativeControls` must fail the expected check.
 */
export const verifyCases = ({ cases, fallowBin, repoRoot = ROOT }) => {
  const results = [];
  for (const evalCase of cases) {
    const positive = withEvalSandbox(
      evalCase,
      { fallowBin, mode: "treatment", repoRoot },
      ({ workspaceDir, initialSnapshot, tracePath, runFallow, runRealFallow }) => {
        const responseText = evalCase.referenceRun({ runFallow, workspaceDir });
        const trace = readTrace(tracePath);
        return {
          ...gradeCase(evalCase, {
            trace,
            workspaceDir,
            initialSnapshot,
            responseText,
            runRealFallow,
          }),
          calls: formatCallSummary(trace),
        };
      },
    );

    const negativeControls = evalCase.negativeControls.map((control) =>
      withEvalSandbox(
        evalCase,
        { fallowBin, mode: "baseline", repoRoot },
        ({ workspaceDir, initialSnapshot, tracePath, runFallow, runRealFallow }) => {
          const responseText = control.run({ runFallow, workspaceDir });
          const trace = readTrace(tracePath);
          const graded = gradeCase(evalCase, {
            trace,
            workspaceDir,
            initialSnapshot,
            responseText,
            runRealFallow,
          });
          const targetCheck = graded.checks.find(
            (check) => check.id === control.expectedFailedCheck,
          );
          const caught = targetCheck !== undefined && !targetCheck.passed;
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
  mode,
  fallowBin,
  model = null,
  timeoutMs = 180_000,
  repoRoot = ROOT,
}) =>
  cases.map((evalCase) =>
    withEvalSandbox(
      evalCase,
      { fallowBin, mode, repoRoot },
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
        runRealFallow,
      }) => {
        const execution =
          runner === "codex"
            ? runWithCodex({
                prompt: evalCase.prompt,
                workspaceDir,
                traceDir,
                metaDir,
                codexHomeDir,
                fallowTmpDir,
                skillDir,
                skillName: evalCase.skill,
                mode,
                shim,
                model,
                timeoutMs,
              })
            : runner === "claude"
              ? runWithClaude({
                  prompt: evalCase.prompt,
                  workspaceDir,
                  env: shim.env,
                  mode,
                  skillPath,
                  skillDir,
                  model,
                  timeoutMs,
                })
              : runWithCustomCommand({
                  runnerCmd,
                  prompt: evalCase.prompt,
                  workspaceDir,
                  skillPath,
                  mode,
                  env: shim.env,
                  timeoutMs,
                });

        const trace = readTrace(tracePath);
        const graded = gradeCase(evalCase, {
          trace,
          workspaceDir,
          initialSnapshot,
          responseText: execution.responseText,
          runRealFallow,
          runnerResult: { exitCode: execution.exitCode, error: execution.error },
        });

        return {
          ...graded,
          mode,
          durationMs: execution.durationMs,
          runnerExitCode: execution.exitCode,
          runnerError: execution.error,
          usage: execution.usage ?? null,
          responsePreview: execution.responseText.slice(0, 600),
          calls: formatCallSummary(trace),
        };
      },
    ),
  );

const formatHumanReport = (report) => {
  if (report.comparison) {
    return formatMarkdownReport(report);
  }
  const lines = [
    `skill-eval (${report.runner}, ${report.mode}): ${report.summary.passedCases}/${report.summary.totalCases} cases passed (${report.summary.passedChecks}/${report.summary.totalChecks} checks)`,
  ];
  for (const item of report.results) {
    const status = item.passed ? "PASS" : "FAIL";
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
  "--verify-cases": { key: "verifyCases", type: "flag" },
  "--runner": { key: "runner", type: "string" },
  "--runner-cmd": { key: "runnerCmd", type: "string" },
  "--mode": { key: "mode", type: "string" },
  "--compare": { key: "compare", type: "flag" },
  "--skill": { key: "skill", type: "string" },
  "--case": { key: "caseId", type: "string" },
  "--fallow-bin": { key: "fallowBin", type: "string" },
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
    runner: "verify",
    runnerCmd: null,
    mode: "treatment",
    compare: false,
    skill: null,
    caseId: null,
    fallowBin: null,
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
  if (!VALID_RUNNERS.has(options.runner)) {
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
  if (options.compare && options.runner === "verify") {
    throw new Error("--compare requires a live runner (--runner codex|claude|command)");
  }
  return options;
};

export const main = (argv = process.argv.slice(2)) => {
  const options = parseEvalArgs(argv);
  if (options.help) {
    process.stdout.write(helpText());
    return 0;
  }
  if (options.list) {
    for (const item of EVAL_CASES) {
      process.stdout.write(`${item.id}\t${item.skill}\t${item.title}\n`);
    }
    return 0;
  }

  const cases = selectCases({ skill: options.skill, caseId: options.caseId });
  if (cases.length === 0) {
    throw new Error("no eval cases matched the provided filters");
  }

  const fallowBin = resolveFallowBinary(options.fallowBin);
  let report;
  let exitCode = 0;

  if (options.runner === "verify") {
    const results = verifyCases({ cases, fallowBin });
    const summary = summarizeRun(results);
    report = { runner: "verify", mode: "verify-cases", summary, results };
    exitCode = summary.passedCases === summary.totalCases ? 0 : 1;
  } else if (options.compare) {
    const baselineResults = executeLiveRun({
      cases,
      runner: options.runner,
      runnerCmd: options.runnerCmd,
      mode: "baseline",
      fallowBin,
      model: options.model,
      timeoutMs: options.timeoutMs,
    });
    const treatmentResults = executeLiveRun({
      cases,
      runner: options.runner,
      runnerCmd: options.runnerCmd,
      mode: "treatment",
      fallowBin,
      model: options.model,
      timeoutMs: options.timeoutMs,
    });
    const comparison = compareRuns(baselineResults, treatmentResults);
    report = {
      runner: options.runner,
      mode: "compare",
      model: options.model,
      comparison,
      baselineResults,
      treatmentResults,
    };
    exitCode = comparison.treatment.passedCases === comparison.treatment.totalCases ? 0 : 1;
  } else {
    const results = executeLiveRun({
      cases,
      runner: options.runner,
      runnerCmd: options.runnerCmd,
      mode: options.mode,
      fallowBin,
      model: options.model,
      timeoutMs: options.timeoutMs,
    });
    const summary = summarizeRun(results);
    report = {
      runner: options.runner,
      mode: options.mode,
      model: options.model,
      summary,
      results,
    };
    exitCode = summary.passedCases === summary.totalCases ? 0 : 1;
  }

  if (options.reportOut) {
    const target = resolve(options.reportOut);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, `${JSON.stringify(report, null, 2)}\n`, "utf8");
  }

  if (options.format === "json") {
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  } else if (options.format === "markdown") {
    process.stdout.write(formatMarkdownReport(report));
  } else {
    process.stdout.write(formatHumanReport(report));
  }

  return exitCode;
};

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runCliMain(main);
}
