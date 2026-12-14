#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { parseOptions } from "./lib/options.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const DEFAULT_OUT_DIR = join(REPO_ROOT, "target", "compare-binaries");
const FIXTURES_RELATIVE = join("benchmarks", "fixtures", "real-world");
const DEFAULT_PROJECTS = ["fastify", "vue-core", "svelte", "next.js"];
// Bare `fallow` does not run the opt-in `security` analysis, so it is listed
// on its own.
const DEFAULT_COMMANDS = ["bare", "security", "health", "dupes"];
const BARE_COMMAND = "bare";
const FIXED_ARGS = ["--format", "json", "--quiet", "--no-cache"];
// JSON Pointers from docs/output-schema.json. A "*" selects array elements only.
// Keep deadlines, clock inputs, estimates and historical timestamps comparable.
const RUN_ID = "/_meta/telemetry/analysis_run_id";
const TIMINGS = [
  "/elapsed_ms",
  "/check/elapsed_ms",
  "/dead_code/elapsed_ms",
  ...["/_meta", "/_meta/check", "/_meta/health"].flatMap((meta) => [
    `${meta}/type_aware/elapsed_ms`,
    `${meta}/type_aware/call_evidence/elapsed_ms`,
    `${meta}/type_aware/phase_timings_ms/project_setup`,
    `${meta}/type_aware/phase_timings_ms/diagnostics`,
    `${meta}/type_aware/phase_timings_ms/symbol_scan`,
  ]),
  "/completion/provider_inference_ms",
  "/replay/duration_ms",
  "/mutants/*/duration_ms",
  "/mutants/*/attempts/*/duration_ms",
  "/runner/worker_modes/checks/duration_ms",
  "/runner/worker_modes/isolated/duration_ms",
  "/runner/worker_modes/reused/duration_ms",
  "/runner/worker_modes/shared/duration_ms",
  "/timings/plan_ms",
  "/timings/setup_ms",
  "/timings/dry_run_ms",
  "/timings/mutants_ms",
  "/timings/retry_ms",
  "/timings/retry_wide_worker_ms",
  "/timings/overlay_ms",
  "/timings/typecheck_ms",
];
const DEFAULT_TIMEOUT_MS = 600_000;
const MAX_BUFFER = 512 * 1024 * 1024;
const TIME_BIN = "/usr/bin/time";

const usage = () => `Usage: node scripts/compare-binaries.mjs --base BIN --head BIN [options]

Runs two fallow binaries on the same projects and compares the JSON output.
Only known run times and the telemetry run ID are normalized.

Options:
  --base BIN        Baseline fallow binary. Required.
  --head BIN        Candidate fallow binary. Required.
  --project DIR     Project root. Repeatable. Default: ${DEFAULT_PROJECTS.join(", ")}
                    under ${FIXTURES_RELATIVE}
  --command CMD     fallow subcommand with optional arguments, for example
                    "dupes --mode semantic". Use "${BARE_COMMAND}" for bare fallow.
                    Repeatable. Default: ${DEFAULT_COMMANDS.join(", ")}
  --out-dir DIR     Normalized output and diffs. Default: target/compare-binaries
  --timeout-ms N    Timeout for one run. Default: ${DEFAULT_TIMEOUT_MS}

Each run uses: --root <project> ${FIXED_ARGS.join(" ")}
SKIP_FALLOW_AGENT_GUARD=1 and FALLOW_SUGGESTIONS=off. The exit code is 1 on
any DIFF, stderr or exit-code mismatch, tool error or missing report.
`;

const OPTION_SPEC = {
  "--base": { key: "base", type: "string" },
  "--head": { key: "head", type: "string" },
  "--project": { key: "projects", type: "string", repeat: true },
  "--command": { key: "commands", type: "string", repeat: true },
  "--out-dir": { key: "outDir", type: "string" },
  "--timeout-ms": { key: "timeoutMs", type: "positiveInt" },
  "--help": { key: "help", type: "flag" },
  "-h": { key: "help", type: "flag" },
};

const applyDefaults = (opts) => {
  if (!opts.base || !opts.head) {
    throw new Error("--base and --head are required");
  }
  if (opts.projects.some((project) => !project.trim())) {
    throw new Error("--project must not be empty");
  }
  if (opts.commands.some((command) => !command.trim())) {
    throw new Error("--command must not be empty");
  }
  opts.base = resolve(opts.base);
  opts.head = resolve(opts.head);
  opts.outDir = resolve(opts.outDir);
  opts.projects =
    opts.projects.length > 0
      ? opts.projects.map((project) => resolve(project))
      : DEFAULT_PROJECTS.map((project) => join(defaultFixturesDir(), project));
  if (opts.commands.length === 0) {
    opts.commands = [...DEFAULT_COMMANDS];
  }
  return opts;
};

export const parseArgs = (argv) => {
  const defaults = {
    base: "",
    head: "",
    projects: [],
    commands: [],
    outDir: DEFAULT_OUT_DIR,
    timeoutMs: DEFAULT_TIMEOUT_MS,
    help: false,
  };
  const opts = parseOptions(argv, OPTION_SPEC, defaults);
  return opts.help ? opts : applyDefaults(opts);
};

// A worktree has no downloaded fixtures, so fall back to the main checkout.
const defaultFixturesDir = () => {
  const local = join(REPO_ROOT, FIXTURES_RELATIVE);
  if (existsSync(local)) {
    return local;
  }
  const proc = spawnSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  if (proc.status === 0) {
    const shared = join(dirname(proc.stdout.trim()), FIXTURES_RELATIVE);
    if (existsSync(shared)) {
      return shared;
    }
  }
  return local;
};

/** Split a `--command` value into fallow arguments. `bare` gives no arguments. */
export const commandArgs = (command) => {
  const parts = command.trim().split(/\s+/).filter(Boolean);
  return parts.length === 1 && parts[0] === BARE_COMMAND ? [] : parts;
};

const sortKeys = (value) => {
  if (Array.isArray(value)) {
    return value.map(sortKeys);
  }
  if (value === null || typeof value !== "object") {
    return value;
  }
  return Object.fromEntries(
    Object.keys(value)
      .toSorted()
      .map((key) => [key, sortKeys(value[key])]),
  );
};

const mask = (value, [key, ...rest], replace) => {
  if (key === "*") {
    if (Array.isArray(value)) {
      for (const item of value) mask(item, rest, replace);
    }
    return;
  }
  if (!value || typeof value !== "object" || !Object.hasOwn(value, key)) return;
  if (rest.length) mask(value[key], rest, replace);
  else value[key] = replace(value[key]);
};

const maskRunId = (id) => (typeof id === "string" && id.length > 0 ? "<run-id>" : id);
const maskTime = (ms) => (Number.isFinite(ms) && ms >= 0 ? 0 : ms);

/** Preserve missing fields, nulls and changes to the type of a measurement. */
export const normalize = (value) => {
  const out = sortKeys(value);
  mask(out, RUN_ID.slice(1).split("/"), maskRunId);
  for (const pointer of TIMINGS) mask(out, pointer.slice(1).split("/"), maskTime);
  return out;
};

// Only the final time -p block belongs to the wrapper. The tool can write
// similar lines or omit its final newline.
const TIME_SUFFIX = /real[ \t]+[\d.]+\r?\nuser[ \t]+([\d.]+)\r?\nsys[ \t]+[\d.]+\r?\n?$/;
export const parseUserCpu = (stderr) => {
  const match = TIME_SUFFIX.exec(stderr);
  return match ? Number(match[1]) : null;
};

const HEADER_KEYS = new Set([
  "kind",
  "schema_version",
  "version",
  "_meta",
  "elapsed_ms",
  "skipped",
]);

const checkReport = (report) => {
  if (report.error || report.status === "error") {
    throw new Error(report.message ?? "tool returned an error report");
  }
  if (report.skipped === true || report.status === "skipped") {
    throw new Error("tool skipped the analysis");
  }
  if (!Object.keys(report).some((key) => !HEADER_KEYS.has(key))) {
    throw new Error("empty report");
  }
};

// Findings can fail a gate with exit 1, or exit 8 for security --gate.
const isReportExit = (status, report) =>
  status === 0 ||
  status === 1 ||
  (status === 8 && report.kind === "security" && report.gate?.verdict === "fail");

const readReport = (proc) => {
  if (proc.error) throw proc.error;
  const report = JSON.parse(proc.stdout);
  if (!report || typeof report !== "object" || Array.isArray(report)) {
    throw new Error("expected a JSON report object");
  }
  checkReport(report);
  if (!isReportExit(proc.status, report)) {
    throw new Error(`unexpected tool exit: ${proc.signal ?? proc.status}`);
  }
  return `${JSON.stringify(normalize(report), null, 2)}\n`;
};

const runOnce = (bin, project, args, timeoutMs) => {
  const fallowArgs = [...args, "--root", project, ...FIXED_ARGS];
  const timed = existsSync(TIME_BIN);
  const started = process.hrtime.bigint();
  const proc = spawnSync(timed ? TIME_BIN : bin, timed ? ["-p", bin, ...fallowArgs] : fallowArgs, {
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: MAX_BUFFER,
    // The next steps read local state, such as the Impact history that each
    // run adds to, so the base and head runs can print different steps.
    env: { ...process.env, SKIP_FALLOW_AGENT_GUARD: "1", FALLOW_SUGGESTIONS: "off" },
  });
  const wallMs = Number(process.hrtime.bigint() - started) / 1e6;
  const rawStderr = proc.stderr ?? "";
  const stderr = timed ? rawStderr.replace(TIME_SUFFIX, "") : rawStderr;
  const run = {
    status: proc.status,
    userCpu: timed ? parseUserCpu(rawStderr) : null,
    wallMs,
    raw: proc.stdout ?? "",
    stderr,
  };
  try {
    return { ...run, normalized: readReport(proc), error: null };
  } catch (error) {
    return { ...run, normalized: null, error: `invalid report: ${error.message}` };
  }
};

/** Classify one base/head pair. */
export const verdict = (base, head) => {
  if (base.error || head.error || !base.normalized || !head.normalized) {
    return "ERROR";
  }
  return base.normalized === head.normalized ? "IDENTICAL" : "DIFF";
};

const formatCpu = (seconds) => (seconds === null ? "n/a" : `${seconds.toFixed(2)}s`);

const formatLine = (project, command, result) => {
  const exits = `exit ${result.base.status}/${result.head.status}`;
  const cpu = `user ${formatCpu(result.base.userCpu)} -> ${formatCpu(result.head.userCpu)}`;
  const mismatch = result.exitMismatch ? " EXIT-MISMATCH" : "";
  const stderr = result.stderrMismatch ? " STDERR-MISMATCH" : "";
  return `${result.verdict.padEnd(9)} ${project.padEnd(12)} ${command.padEnd(10)} ${exits}${mismatch}${stderr}  ${cpu}`;
};

const slug = (command) => command.trim().replace(/[^A-Za-z0-9._-]+/g, "_");

const writeArtifacts = (dir, name, result) => {
  mkdirSync(dir, { recursive: true });
  const files = {};
  for (const side of ["base", "head"]) {
    const run = result[side];
    files[side] = join(dir, `${name}.${side}.json`);
    writeFileSync(files[side], run.normalized ?? run.raw);
    if (run.error || result.stderrMismatch) {
      writeFileSync(join(dir, `${name}.${side}.stderr.txt`), run.stderr);
    }
  }
  return result.verdict === "DIFF" ? writeDiff(files, join(dir, `${name}.diff`)) : null;
};

const writeDiff = (files, diffPath) => {
  const diff = spawnSync("diff", ["-u", files.base, files.head], {
    encoding: "utf8",
    maxBuffer: MAX_BUFFER,
  });
  if (diff.status !== 1 || !diff.stdout) {
    throw new Error(`diff failed: ${diff.error?.message ?? (diff.stderr || diff.status)}`);
  }
  writeFileSync(diffPath, diff.stdout);
  return diffPath;
};

const comparePair = (opts, project, command) => {
  const args = commandArgs(command);
  const base = runOnce(opts.base, project, args, opts.timeoutMs);
  const head = runOnce(opts.head, project, args, opts.timeoutMs);
  const result = {
    base,
    head,
    verdict: verdict(base, head),
    exitMismatch: base.status !== head.status,
    stderrMismatch: base.stderr !== head.stderr,
  };
  const diffPath = writeArtifacts(join(opts.outDir, basename(project)), slug(command), result);
  console.log(formatLine(basename(project), command, result));
  if (base.error) console.error(`  base: ${base.error}`);
  if (head.error) console.error(`  head: ${head.error}`);
  if (diffPath) console.log(`  diff: ${diffPath}`);
  return result.verdict === "IDENTICAL" && !result.exitMismatch && !result.stderrMismatch;
};

const assertInputsExist = (opts) => {
  const missing = [opts.base, opts.head].filter((bin) => !existsSync(bin));
  if (missing.length > 0) {
    throw new Error(`binary not found: ${missing.join(", ")}`);
  }
  const missingProjects = opts.projects.filter((project) => !existsSync(project));
  if (missingProjects.length > 0) {
    throw new Error(
      `project not found: ${missingProjects.join(", ")}\nRun node benchmarks/download-fixtures.mjs or pass --project.`,
    );
  }
};

/** Compare every project and command pair. Returns true when all pairs match. */
const compareAll = (opts) => {
  if (!opts.projects.length || !opts.commands.length) {
    throw new Error("no comparisons selected");
  }
  let ok = true;
  for (const project of opts.projects) {
    for (const command of opts.commands) {
      if (!comparePair(opts, project, command)) ok = false;
    }
  }
  console.log(`output: ${opts.outDir}`);
  return ok;
};

const main = () => {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    console.log(usage());
    return;
  }
  assertInputsExist(opts);
  if (!compareAll(opts)) {
    process.exitCode = 1;
  }
};

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
