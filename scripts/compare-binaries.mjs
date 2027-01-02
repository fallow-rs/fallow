#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { cargoFallowBin, cargoTargetDir } from "./cargo-target.mjs";
import { parseOptions } from "./lib/options.mjs";
import { addWorktree, git, removeWorktree, runLogged } from "./lib/worktree.mjs";
import { isDirectInvocation } from "./lib/cli-entry.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const DEFAULT_OUT_DIR = join(REPO_ROOT, "target", "compare-binaries");
const FIXTURES_RELATIVE = join("benchmarks", "fixtures", "real-world");
const DEFAULT_PROJECTS = ["fastify", "vue-core", "svelte", "next.js"];
// Bare `fallow` does not run the opt-in `security` analysis, so it is listed
// on its own.
const DEFAULT_COMMANDS = ["bare", "security", "health", "duplication"];
// `duplication` reads the token cache, not the parse cache that the probe counts,
// so the replay mode refuses it. Bare fallow runs duplication too.
const DEFAULT_REPLAY_COMMANDS = ["bare", "security", "health"];
const BARE_COMMAND = "bare";
const REPORT_ARGS = ["--format", "json", "--quiet"];
const FIXED_ARGS = [...REPORT_ARGS, "--no-cache"];
// The probe reads the parse cache counts. `dead-code` prints them with
// `--performance`; some commands reject the flag or print other timings.
const PROBE_ARGS = ["dead-code", "--performance"];
// A parse cache with another version is the expected result of a correct
// version bump, so the replay of that cache is NOT_REUSED, not an error.
const VERSION_MISMATCH = "version-mismatch";
const BUILD_COMMAND = ["cargo", ["build", "-p", "fallow-cli", "--bin", "fallow"]];
// JSON Pointers from docs/output-schema.json. A "*" selects array elements only.
// Keep deadlines, clock inputs, estimates and historical timestamps comparable.
const RUN_ID = "/_meta/telemetry/analysis_run_id";
const TIMINGS = [
  "/elapsed_ms",
  "/check/elapsed_ms",
  "/dead_code/elapsed_ms",
  "/architecture/elapsed_ms",
  ...["/_meta", "/_meta/check", "/_meta/architecture", "/_meta/health"].flatMap((meta) => [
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
       node scripts/compare-binaries.mjs --base-ref REF [--head-ref REF] [options]

Runs two fallow binaries on the same projects and compares the JSON output.
Only known run times and the telemetry run ID are normalized.

Options:
  --base BIN        Baseline fallow binary.
  --head BIN        Candidate fallow binary.
  --base-ref REF    Build the baseline from a git ref instead of --base.
  --head-ref REF    Build the candidate from a git ref instead of --head.
                    With --base-ref and no candidate, the script builds the
                    working tree.
  --cache-replay    Check that the candidate reads no stale cache of the
                    baseline. See "Cache replay" below.
  --project DIR     Project root. Repeatable. Default: ${DEFAULT_PROJECTS.join(", ")}
                    under ${FIXTURES_RELATIVE}
  --command CMD     fallow subcommand with optional arguments, for example
                    "duplication --mode loose". Use "${BARE_COMMAND}" for bare fallow.
                    Repeatable. Default: ${DEFAULT_COMMANDS.join(", ")}
                    With --cache-replay: ${DEFAULT_REPLAY_COMMANDS.join(", ")}
  --out-dir DIR     Normalized output and diffs. Default: target/compare-binaries
  --timeout-ms N    Timeout for one run. Default: ${DEFAULT_TIMEOUT_MS}

Each run of the default mode uses: --root <project> ${FIXED_ARGS.join(" ")}
SKIP_FALLOW_AGENT_GUARD=1 and FALLOW_SUGGESTIONS=off. The exit code is 1 on
any DIFF, stderr or exit-code mismatch, tool error or missing report.

A ref build runs "${BUILD_COMMAND[0]} ${BUILD_COMMAND[1].join(" ")}" in a temporary
git worktree with CARGO_TARGET_DIR=<target>/compare-binaries. The script
copies each binary to <out-dir>/bin and writes the build log to
<out-dir>/build.

Cache replay:
  Each project and command pair gets a new cache directory in the system
  temp directory, set as an absolute FALLOW_CACHE_DIR, so the analysis caches
  stay out of the project. A command option that writes a file, such as
  "health --save-snapshot", still writes to the project.
  1. Seed: the baseline runs with the cache on.
  2. Probe: the candidate runs "${PROBE_ARGS.join(" ")}", with the config
     option of the command, on a copy of the seeded cache and with --no-cache.
     Its parse cache counts show if the cache was reused.
  3. Replay: the candidate runs with the cache on, on the seeded cache.
  4. Reference: the candidate runs with --no-cache.
  Result lines: IDENTICAL (each run on the cache equals its cache-free run),
  STALE (the replay or the probe differs), NOT_REUSED (the candidate refused
  the parse cache for its version), ERROR (a run failed, or the replay reused
  no cache). The exit code is 1 on STALE, ERROR or a replay and reference
  exit-code mismatch. The stderr of the replay and the reference is not
  compared. The duplication command is not supported.
`;

const OPTION_SPEC = {
  "--base": { key: "base", type: "string" },
  "--head": { key: "head", type: "string" },
  "--base-ref": { key: "baseRef", type: "string" },
  "--head-ref": { key: "headRef", type: "string" },
  "--cache-replay": { key: "cacheReplay", type: "flag" },
  "--project": { key: "projects", type: "string", repeat: true },
  "--command": { key: "commands", type: "string", repeat: true },
  "--out-dir": { key: "outDir", type: "string" },
  "--timeout-ms": { key: "timeoutMs", type: "positiveInt" },
  "--help": { key: "help", type: "flag" },
  "-h": { key: "help", type: "flag" },
};

/**
 * The binaries to build, as `{ side, ref }`. A `ref` of null is the working
 * tree. A side with a binary path needs no build.
 */
const planBuilds = (opts) => {
  const builds = [];
  for (const side of ["base", "head"]) {
    const ref = opts[`${side}Ref`];
    if (ref === null) continue;
    if (opts[side]) throw new Error(`use --${side} or --${side}-ref, not both`);
    if (!ref.trim()) throw new Error(`--${side}-ref must not be empty`);
    builds.push({ side, ref });
  }
  const headMissing = !opts.head && opts.headRef === null;
  if (opts.baseRef === null && (!opts.base || headMissing)) {
    throw new Error("--base and --head are required");
  }
  if (headMissing) builds.push({ side: "head", ref: null });
  return builds;
};

const applyDefaults = (opts) => {
  opts.builds = planBuilds(opts);
  if (opts.projects.some((project) => !project.trim())) {
    throw new Error("--project must not be empty");
  }
  if (opts.commands.some((command) => !command.trim())) {
    throw new Error("--command must not be empty");
  }
  opts.base = opts.base && resolve(opts.base);
  opts.head = opts.head && resolve(opts.head);
  opts.outDir = resolve(opts.outDir);
  opts.projects =
    opts.projects.length > 0
      ? opts.projects.map((project) => resolve(project))
      : DEFAULT_PROJECTS.map((project) => join(defaultFixturesDir(), project));
  if (
    opts.cacheReplay &&
    opts.commands.some((command) => commandArgs(command)[0] === "duplication")
  ) {
    throw new Error(
      "--cache-replay cannot check the duplication command: the probe reads the parse cache only. Use the bare command, which runs duplication too.",
    );
  }
  if (opts.commands.length === 0) {
    opts.commands = [...(opts.cacheReplay ? DEFAULT_REPLAY_COMMANDS : DEFAULT_COMMANDS)];
  }
  return opts;
};

export const parseArgs = (argv) => {
  const defaults = {
    base: "",
    head: "",
    baseRef: null,
    headRef: null,
    cacheReplay: false,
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

// The next steps read local state, such as the Impact history that each run
// adds to, so the base and head runs can print different steps.
const RUN_ENV = { SKIP_FALLOW_AGENT_GUARD: "1", FALLOW_SUGGESTIONS: "off" };

/** The arguments and environment of a run with the cache off, or on in `cacheDir`. */
const cacheSetup = (cacheDir) =>
  cacheDir
    ? { fixedArgs: REPORT_ARGS, env: { ...process.env, ...RUN_ENV, FALLOW_CACHE_DIR: cacheDir } }
    : { fixedArgs: FIXED_ARGS, env: { ...process.env, ...RUN_ENV } };

/**
 * Run `bin` once on `project`. Without `cacheDir` the run uses --no-cache.
 * With `cacheDir` the cache is on and FALLOW_CACHE_DIR points at it.
 */
const runOnce = (bin, project, args, timeoutMs, cacheDir = null) => {
  const { fixedArgs, env } = cacheSetup(cacheDir);
  const fallowArgs = [...args, "--root", project, ...fixedArgs];
  const timed = existsSync(TIME_BIN);
  const started = process.hrtime.bigint();
  const proc = spawnSync(timed ? TIME_BIN : bin, timed ? ["-p", bin, ...fallowArgs] : fallowArgs, {
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: MAX_BUFFER,
    env,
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
  return result.verdict === "DIFF"
    ? writeDiff(files.base, files.head, join(dir, `${name}.diff`))
    : null;
};

const writeDiff = (from, to, diffPath) => {
  const diff = spawnSync("diff", ["-u", from, to], {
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

const toCacheUse = (doc) => ({
  hits: doc.cache_hits,
  misses: doc.cache_misses,
  rejection: doc.cache_rejection?.reason ?? null,
});

const isTimings = (doc) =>
  doc !== null && typeof doc === "object" && Number.isInteger(doc.cache_hits);

const tryJson = (text) => {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

/**
 * Read the parse cache counts from the `--performance` JSON on stderr.
 * Returns `{ hits, misses, rejection }`, or null when stderr has no such
 * document. The document is one line of stderr, or all of stderr.
 */
export const parseCacheUse = (stderr) => {
  const doc = [...stderr.split(/\r?\n/), stderr].map(tryJson).find(isTimings);
  return doc ? toCacheUse(doc) : null;
};

/**
 * Classify one cache replay. `reuse` is the result of `parseCacheUse` for
 * the probe run, or null when the probe printed no counts. The probe report
 * must equal the report of the cache-free probe: the probe prints every
 * dead-code finding, so it shows stale facts that the command filters out.
 */
export const replayVerdict = ({ seed, probe, probeReference, replay, reference, reuse }) => {
  const runs = [seed, probe, probeReference, replay, reference];
  if (runs.some((run) => run.error || !run.normalized)) return "ERROR";
  const same =
    replay.normalized === reference.normalized && probe.normalized === probeReference.normalized;
  if (reuse?.rejection === VERSION_MISMATCH) return same ? "NOT_REUSED" : "STALE";
  if (!reuse || reuse.rejection || reuse.hits === 0) return "ERROR";
  return same ? "IDENTICAL" : "STALE";
};

const REPLAY_RUNS = ["seed", "replay", "reference", "probe", "probeReference"];
// Each pair of a run on the seeded cache and its cache-free run.
const REPLAY_PAIRS = [
  ["replay", "reference"],
  ["probe", "probeReference"],
];

const formatReuse = (reuse) => {
  if (!reuse) return "reuse unknown";
  if (reuse.rejection) return `reuse refused: ${reuse.rejection}`;
  return `reuse ${reuse.hits} cached ${reuse.misses} parsed`;
};

const replayNote = (result) => {
  const failed = REPLAY_RUNS.find((side) => result[side].error);
  if (failed) return `  ${failed}: ${result[failed].error}`;
  if (result.verdict !== "ERROR") return null;
  if (!result.seededFiles) return "  seed: the baseline wrote no cache";
  return `  probe: the replay reused no cache (${formatReuse(result.reuse)})`;
};

const formatReplayLine = (project, command, result) => {
  const exits = `exit ${result.replay.status}/${result.reference.status}`;
  const mismatch = result.exitMismatch ? " EXIT-MISMATCH" : "";
  return `${result.verdict.padEnd(10)} ${project.padEnd(12)} ${command.padEnd(10)} ${exits}${mismatch}  ${formatReuse(result.reuse)}`;
};

const writeReplayArtifacts = (dir, name, result) => {
  mkdirSync(dir, { recursive: true });
  const files = {};
  for (const side of REPLAY_RUNS) {
    const run = result[side];
    files[side] = join(dir, `${name}.${side}.json`);
    writeFileSync(files[side], run.normalized ?? run.raw);
    writeFileSync(join(dir, `${name}.${side}.stderr.txt`), run.stderr);
  }
  const exits = Object.fromEntries(REPLAY_RUNS.map((side) => [side, result[side].status]));
  const summary = { verdict: result.verdict, exits, reuse: result.reuse };
  writeFileSync(join(dir, `${name}.replay-summary.json`), `${JSON.stringify(summary, null, 2)}\n`);
  if (result.verdict !== "STALE") return [];
  return REPLAY_PAIRS.filter(
    ([cached, free]) => result[cached].normalized !== result[free].normalized,
  ).map(([cached, free]) => {
    const suffix = cached === "replay" ? "diff" : `${cached}.diff`;
    return writeDiff(files[free], files[cached], join(dir, `${name}.${suffix}`));
  });
};

/**
 * The probe arguments for a command with `args`. The config file is part of
 * the cache key, so the probe takes the config option of the command.
 */
export const probeArgs = (args) => {
  const config = [];
  for (const [index, arg] of args.entries()) {
    if (arg === "--config" || arg === "-c") config.push(...args.slice(index, index + 2));
    else if (arg.startsWith("--config=")) config.push(arg);
  }
  return [...PROBE_ARGS, ...config];
};

/** Seed a new cache with the baseline, then replay it with the candidate. */
const replayPair = (opts, project, command) => {
  const args = commandArgs(command);
  // A relative FALLOW_CACHE_DIR resolves inside the project root.
  const work = mkdtempSync(join(resolve(tmpdir()), "compare-binaries-cache-"));
  try {
    const cacheDir = join(work, "cache");
    const probeDir = join(work, "probe");
    mkdirSync(cacheDir);
    const seed = runOnce(opts.base, project, args, opts.timeoutMs, cacheDir);
    const seededFiles = readdirSync(cacheDir).length > 0;
    cpSync(cacheDir, probeDir, { recursive: true });
    const probing = probeArgs(args);
    const probe = runOnce(opts.head, project, probing, opts.timeoutMs, probeDir);
    const probeReference = runOnce(opts.head, project, probing, opts.timeoutMs);
    const replay = runOnce(opts.head, project, args, opts.timeoutMs, cacheDir);
    const reference = runOnce(opts.head, project, args, opts.timeoutMs);
    const reuse = seededFiles ? parseCacheUse(probe.stderr) : null;
    const result = { seed, probe, probeReference, replay, reference, reuse, seededFiles };
    result.verdict = seededFiles ? replayVerdict(result) : "ERROR";
    result.exitMismatch = replay.status !== reference.status;
    return result;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
};

const comparePairReplay = (opts, project, command) => {
  const result = replayPair(opts, project, command);
  const dir = join(opts.outDir, basename(project));
  const diffPaths = writeReplayArtifacts(dir, slug(command), result);
  console.log(formatReplayLine(basename(project), command, result));
  const note = replayNote(result);
  if (note) console.error(note);
  for (const diffPath of diffPaths) console.log(`  diff: ${diffPath}`);
  return ["IDENTICAL", "NOT_REUSED"].includes(result.verdict) && !result.exitMismatch;
};

/**
 * Build the fallow binary of `ref` (null for the working tree of `source`)
 * and copy it to `<outDir>/bin`. A ref build runs in a temporary worktree.
 * Returns the path of the copy.
 */
export const buildBinary = ({
  source,
  side,
  ref,
  outDir,
  build = BUILD_COMMAND,
  env = process.env,
}) => {
  const logPath = join(outDir, "build", `${side}.log`);
  mkdirSync(dirname(logPath), { recursive: true });
  const commit = ref === null ? null : git(source, ["rev-parse", "--verify", `${ref}^{commit}`]);
  const buildEnv =
    commit === null
      ? env
      : { ...env, CARGO_TARGET_DIR: join(cargoTargetDir(source, env), "compare-binaries") };
  const tree = commit === null ? source : addWorktree(source, commit, `compare-binaries-${side}-`);
  try {
    const status = runLogged(build, { cwd: tree, env: buildEnv, logPath });
    if (status !== 0) {
      throw new Error(`build of the ${side} ${ref ?? "working tree"} failed; log: ${logPath}`);
    }
  } finally {
    if (commit !== null) removeWorktree(source, tree);
  }
  const label = commit === null ? "working-tree" : commit.slice(0, 12);
  const bin = join(outDir, "bin", `fallow-${side}-${label}`);
  mkdirSync(dirname(bin), { recursive: true });
  copyFileSync(cargoFallowBin(source, "debug", buildEnv), bin);
  return bin;
};

const buildBinaries = (opts) => {
  for (const { side, ref } of opts.builds) {
    console.error(`building the ${side} binary from ${ref ?? "the working tree"}`);
    opts[side] = buildBinary({ source: REPO_ROOT, side, ref, outDir: opts.outDir });
  }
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
  const compare = opts.cacheReplay ? comparePairReplay : comparePair;
  let ok = true;
  for (const project of opts.projects) {
    for (const command of opts.commands) {
      if (!compare(opts, project, command)) ok = false;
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
  buildBinaries(opts);
  assertInputsExist(opts);
  if (!compareAll(opts)) {
    process.exitCode = 1;
  }
};

if (isDirectInvocation(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
