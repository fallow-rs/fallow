#!/usr/bin/env node
/**
 * Prove that a warm run equals a cold run after any change of a project.
 *
 * Each sequence starts from one project state and an empty cache directory:
 * a first run fills the cache, then each step changes the project or the
 * invocation, and a run with the cache must give the report of a run with
 * `--no-cache`. A difference is a stale result. The harness confirms it,
 * removes the steps that it does not need, and prints the smallest sequence.
 *
 *   node scripts/warm-parity.mjs --bin target/release/fallow --work /tmp/wp \
 *     --project monorepo --project tests/fixtures/nextjs-project \
 *     --sequences 2000 --seed 1 --jobs 4 --report report.json
 *
 * `--project monorepo` is the built-in workspace project of
 * `scripts/lib/warm-parity-monorepo.mjs`. Another value is a directory, which
 * the harness copies. `--work` must have no `node_modules` above it.
 *
 * `--singles` runs each mutation alone. `--replay '<json>'` runs one sequence
 * that a failure printed. `--other-bin` gives the second binary for the steps
 * that share one cache directory between two fallow versions.
 * `--warnings` also compares the warning lines of stderr.
 * `--compare last` compares only after the last step, for a large project.
 */

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { parseArgs, stripVTControlCharacters } from "node:util";

import { MONOREPO_FILES } from "./lib/warm-parity-monorepo.mjs";
import {
  MUTATION_NAMES,
  MUTATION_POOL,
  MUTATIONS,
  writeOtherBranch,
} from "./lib/warm-parity-mutations.mjs";
import {
  ProjectTree,
  Rng,
  damageCacheFile,
  inventory,
  mixSeed,
} from "./lib/warm-parity-project.mjs";

/** The age after which a cache trusts a file timestamp, plus a margin. */
const SETTLE_MS = 3200;
const RUN_TIMEOUT_MS = 300_000;
const COMMANDS = [["dead-code"], [], ["dead-code", "--production"], ["--production"]];
/** Report fields that hold a time or a random id. */
const VOLATILE = /^(?:elapsed_ms|analysis_run_id|.*_ms|timestamp|generated_at)$/;

const { values: options } = parseArgs({
  options: {
    bin: { type: "string" },
    compare: { default: "every", type: "string" },
    jobs: { default: "4", type: "string" },
    "max-failures": { default: "40", type: "string" },
    "other-bin": { type: "string" },
    project: { multiple: true, type: "string" },
    replay: { type: "string" },
    report: { type: "string" },
    seed: { default: "1", type: "string" },
    sequences: { default: "100", type: "string" },
    singles: { default: false, type: "boolean" },
    start: { default: "0", type: "string" },
    warnings: { default: false, type: "boolean" },
    threads: { default: "2", type: "string" },
    work: { type: "string" },
  },
});

const fail = (message) => {
  console.error(message);
  process.exit(2);
};
if (!options.bin || !options.work || !options.project)
  fail("--bin, --work and --project are required");

const seed = Number(options.seed);
const jobs = Number(options.jobs);
const work = resolve(options.work);
const binary = resolve(options.bin);
const otherBinary = options["other-bin"] && resolve(options["other-bin"]);

const run = (command, args) => {
  const result = spawnSync(command, args, { encoding: "utf8" });
  if (result.status !== 0) fail(`${command} ${args.join(" ")}: ${result.stderr}`);
  return result.stdout;
};

const copyTree = (from, to) => {
  if (process.platform === "darwin") run("cp", ["-cR", from, to]);
  else run("cp", ["-R", "--reflink=auto", from, to]);
};

const canonical = (value) => {
  if (Array.isArray(value)) return value.map((item) => canonical(item));
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value)
        .filter(([key]) => !VOLATILE.test(key))
        .map(([key, item]) => [key, canonical(item)]),
    );
  return value;
};

/** The warning lines of stderr. Lines about the cache itself differ by design. */
const warnings = (stderr) =>
  stripVTControlCharacters(stderr)
    .split("\n")
    .filter(
      (line) => /\b(?:WARN|ERROR|warning|error|panicked)\b/.test(line) && !/cache/i.test(line),
    )
    .map((line) => line.replace(/^\s*[\d.]+s\s+/, ""))
    .toSorted();

/** Two runs are the same when their exit code and report are the same. */
const differs = (left, right) =>
  left.hash !== right.hash ||
  (options.warnings && left.warnings.join("\n") !== right.warnings.join("\n"));

const differences = ({ hash: _warm, ...warm }, { hash: _cold, ...cold }) =>
  valueDifferences(warm, cold);

const valueDifferences = (warm, cold, path = "", found = []) => {
  if (found.length >= 12 || JSON.stringify(warm) === JSON.stringify(cold)) return found;
  const bothObjects = warm && cold && typeof warm === "object" && typeof cold === "object";
  if (!bothObjects || Array.isArray(warm) !== Array.isArray(cold)) {
    found.push(
      `${path}: warm ${JSON.stringify(warm)?.slice(0, 200)} | cold ${JSON.stringify(cold)?.slice(0, 200)}`,
    );
    return found;
  }
  for (const key of new Set([...Object.keys(warm), ...Object.keys(cold)]))
    valueDifferences(warm[key], cold[key], `${path}/${key}`, found);
  return found;
};

/** One project copy with its own cache, and the runs over it. */
class Worker {
  constructor(shape, index) {
    this.scope = join(work, shape.name, String(index));
    rmSync(this.scope, { force: true, recursive: true });
    mkdirSync(join(this.scope, "home"), { recursive: true });
    this.tree = new ProjectTree(this.scope);
    this.cache = join(this.scope, "cache");
    this.oldCache = join(this.scope, "old-cache");
    if (shape.source) {
      copyTree(shape.source, this.tree.root);
      rmSync(this.tree.path(".fallow"), { force: true, recursive: true });
    } else
      for (const [path, content] of Object.entries(shape.files)) {
        mkdirSync(dirname(this.tree.path(path)), { recursive: true });
        writeFileSync(this.tree.path(path), content);
      }
    this.prepareGit();
    this.files = inventory(this.tree.root);
    this.baselines = new Map();
    this.lastChange = Date.now();
  }

  git(...args) {
    const settings = [
      "user.name=parity",
      "user.email=parity@example.com",
      "commit.gpgsign=false",
      "core.hooksPath=/dev/null",
      "gc.auto=0",
      "core.excludesFile=/dev/null",
    ];
    run("env", [
      "GIT_AUTHOR_DATE=2026-01-01T00:00:00Z",
      "GIT_COMMITTER_DATE=2026-01-01T00:00:00Z",
      "git",
      "-C",
      this.tree.root,
      ...settings.flatMap((setting) => ["-c", setting]),
      ...args,
    ]);
  }

  /** Give the project a start branch and a second branch for `git-branch`. */
  prepareGit() {
    if (!existsSync(this.tree.path(".git"))) this.git("init", "-q");
    this.git("checkout", "-q", "-B", "warm-parity-start");
    this.git("add", "-A");
    this.git("commit", "-q", "--allow-empty", "--no-verify", "-m", "start");
    this.git("checkout", "-q", "-B", "warm-parity-other");
    writeOtherBranch(this.tree, inventory(this.tree.root), new Rng(mixSeed(seed, 0x6272)));
    this.git("add", "-A");
    this.git("commit", "-q", "--allow-empty", "--no-verify", "-m", "other");
    this.tree.undo();
    this.git("checkout", "-q", "-f", "warm-parity-start");
  }

  workingDirectory(place) {
    if (place === "above") return [this.scope, this.tree.name];
    const below = this.files.packageDirs.find((dir) => dir && existsSync(this.tree.path(dir)));
    if (place === "below" && below) return [this.tree.path(below), this.tree.root];
    return [this.tree.root, null];
  }

  fallow(state, { args = state.args, bin = binary, cached }) {
    const [cwd, root] = this.workingDirectory(state.cwd);
    const command = [
      ...args,
      ...state.flags.flat(),
      "--format",
      "json",
      ...(root ? ["--root", root] : []),
      ...(state.flags.some(([flag]) => flag === "--threads") ? [] : ["--threads", options.threads]),
      ...(cached ? [] : ["--no-cache"]),
    ];
    const env = {
      DO_NOT_TRACK: "1",
      FALLOW_CACHE_DIR: this.cache,
      FALLOW_UPDATE_CHECK: "off",
      HOME: join(this.scope, "home"),
      PATH: process.env.PATH,
      TMPDIR: process.env.TMPDIR ?? "/tmp",
      ...state.env,
    };
    return new Promise((done) => {
      const child = spawn(bin, command, {
        cwd,
        env,
        stdio: ["ignore", "pipe", "pipe"],
        timeout: RUN_TIMEOUT_MS,
      });
      const out = [];
      const err = [];
      child.stdout.on("data", (chunk) => out.push(chunk));
      child.stderr.on("data", (chunk) => err.push(chunk));
      child.on("close", (code, signal) => {
        const stdout = Buffer.concat(out).toString("utf8");
        const stderr = Buffer.concat(err).toString("utf8");
        let report = stdout;
        try {
          report = canonical(JSON.parse(stdout));
        } catch {
          // Text that is no JSON is compared as text.
        }
        const result = { code: signal ?? code, report };
        done({
          ...result,
          hash: createHash("sha256").update(JSON.stringify(result)).digest("hex"),
          warnings: warnings(stderr),
        });
      });
    });
  }

  async settle() {
    const wait = this.lastChange + SETTLE_MS - Date.now();
    if (wait > 0) await new Promise((done) => setTimeout(done, wait));
  }

  cacheFiles(dir = this.cache) {
    if (!existsSync(dir)) return [];
    return readdirSync(dir, { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => join(entry.parentPath, entry.name))
      .toSorted();
  }

  damageCache(rng) {
    const path = rng.pick(this.cacheFiles());
    if (!path || statSync(path).size === 0) return null;
    return `${damageCacheFile(path, rng)} ${basename(path)}`;
  }

  restoreOldCache() {
    if (!existsSync(this.oldCache)) return null;
    rmSync(this.cache, { force: true, recursive: true });
    copyTree(this.oldCache, this.cache);
    return "restore the cache of the first run";
  }

  /** Compare the warm runs of `state` with the cold run. */
  async compare(state) {
    const warmRuns = state.parallel ? 2 : 1;
    const [cold, ...warm] = await Promise.all([
      this.fallow(state, { cached: false }),
      ...Array.from({ length: warmRuns }, () => this.fallow(state, { cached: true })),
    ]);
    state.parallel = false;
    const stale = warm.find((result) => differs(result, cold));
    if (!stale) return { cold };
    const again = await this.fallow(state, { cached: false });
    if (differs(again, cold)) return { cold, unstable: differences(cold, again) };
    return { cold, stale: differences(stale, cold) };
  }

  /**
   * Run one sequence and give the tree back. The result names the step after
   * which the warm run was stale.
   */
  async sequence({ args, focus, steps }, stats) {
    const state = { args, cwd: "root", env: {}, flags: [], parallel: false };
    const trail = [];
    const everyStep = options.compare === "every";
    try {
      await this.settle();
      rmSync(this.cache, { force: true, recursive: true });
      rmSync(this.oldCache, { force: true, recursive: true });
      const first = await this.fallow(state, { cached: true });
      const key = args.join(" ");
      if (!this.baselines.has(key))
        this.baselines.set(key, await this.fallow(state, { cached: false }));
      let previous = this.baselines.get(key);
      if (differs(first, previous)) {
        const now = await this.fallow(state, { cached: false });
        if (differs(now, previous))
          throw new Error(
            `undo did not restore ${this.scope}: ${differences(now, previous).join("; ")}`,
          );
        return { at: -1, stale: differences(first, previous), trail };
      }
      if (steps.some((step) => step.name === "old-cache") && existsSync(this.cache))
        copyTree(this.cache, this.oldCache);

      for (const [index, step] of steps.entries()) {
        const description = await applyMutation(step.name, {
          damageCache: (rng) => this.damageCache(rng),
          files: this.files,
          focus,
          otherBinary,
          restoreOldCache: () => this.restoreOldCache(),
          rng: new Rng(step.seed),
          run: state,
          settle: () => this.settle(),
          tree: this.tree,
          warm: (other, bin) => this.fallow(state, { args: other, bin, cached: true }),
        });
        if (step.name !== "settle") this.lastChange = Date.now();
        trail.push(`${step.name}: ${description ?? "(does not apply)"}`);
        const last = index === steps.length - 1;
        if (description === null && !last) continue;
        if (!everyStep && !last) {
          await this.fallow(state, { cached: true });
          continue;
        }
        const result = await this.compare(state);
        if (stats) {
          const entry = (stats[step.name] ??= { applied: 0, changed: 0 });
          if (description !== null) entry.applied += 1;
          if (result.cold.hash !== previous.hash) entry.changed += 1;
        }
        previous = result.cold;
        if (result.stale || result.unstable) return { at: index, ...result, trail };
      }
      const repeat = await this.fallow(state, { cached: true });
      if (differs(repeat, previous))
        return { at: steps.length, stale: differences(repeat, previous), trail };
      return null;
    } finally {
      this.tree.undo();
      this.lastChange = Date.now();
    }
  }

  /** Remove each step that the failure does not need. */
  async shrink(sequence, failure) {
    let smallest = { ...sequence, steps: sequence.steps.slice(0, failure.at + 1) };
    let seen = await this.sequence(smallest);
    if (!seen?.stale) return { confirmed: false, failure, sequence };
    for (
      let index = smallest.steps.length - 1;
      index >= 0 && smallest.steps.length > 1;
      index -= 1
    ) {
      const candidate = { ...smallest, steps: smallest.steps.filter((_, at) => at !== index) };
      const result = await this.sequence(candidate);
      if (result?.stale) {
        smallest = candidate;
        seen = result;
      }
    }
    return { confirmed: true, failure: seen, sequence: smallest };
  }
}

/** A step that the current tree cannot take, such as a write below a file, does not apply. */
const applyMutation = async (name, context) => {
  try {
    return await MUTATIONS[name](context);
  } catch (error) {
    if (error.syscall) return null;
    throw error;
  }
};

const planSequence = (index, files) => {
  const rng = new Rng(mixSeed(seed, index));
  const length = 3 + rng.below(4);
  return {
    args: rng.pick(COMMANDS),
    focus: rng.pick(files.packageDirs.filter(Boolean)),
    steps: Array.from({ length }, () => ({ name: rng.pick(MUTATION_POOL), seed: rng.next() })),
  };
};

/** Each mutation alone, with four targets, for each command. */
const planSingles = (files) =>
  MUTATION_NAMES.flatMap((name, at) =>
    Array.from({ length: 16 }, (_, variant) => {
      const rng = new Rng(mixSeed(mixSeed(seed, at), variant));
      return {
        args: COMMANDS[variant % COMMANDS.length],
        focus: rng.pick(files.packageDirs.filter(Boolean)),
        steps: [{ name, seed: rng.next() }],
      };
    }),
  );

const signature = ({ failure, sequence }) =>
  `${sequence.steps.map((step) => step.name).join(",")} ${(failure.stale ?? failure.unstable ?? [])
    .slice(0, 1)
    .map((line) => line.split(":")[0].replace(/\d+/g, "#"))}`;

const runShape = async (shape) => {
  const workers = [];
  for (let index = 0; index < jobs; index += 1) workers.push(new Worker(shape, index));
  const { files } = workers[0];
  let plans;
  if (options.replay) plans = [JSON.parse(options.replay)];
  else if (options.singles) plans = planSingles(files);
  else {
    const start = Number(options.start);
    plans = Array.from({ length: Number(options.sequences) }, (_, at) =>
      planSequence(start + at, files),
    );
  }
  const stats = {};
  const failures = [];
  const seen = new Set();
  let next = 0;
  let done = 0;
  const started = Date.now();
  const progress = setInterval(
    () =>
      console.error(
        `${shape.name}: ${done}/${plans.length} sequences, ${failures.length} failures, ${Math.round((Date.now() - started) / 1000)} s`,
      ),
    30_000,
  );
  const limit = Number(options["max-failures"]);
  await Promise.all(
    workers.map(async (worker) => {
      while (next < plans.length && seen.size < limit) {
        const index = next;
        next += 1;
        const failure = await worker.sequence(plans[index], stats);
        if (failure) {
          const result = failure.stale
            ? await worker.shrink(plans[index], failure)
            : { confirmed: true, failure, sequence: plans[index] };
          const key = signature(result);
          failures.push({ index, key, ...result });
          if (!seen.has(key)) {
            seen.add(key);
            const kind = failure.stale
              ? result.confirmed
                ? "STALE"
                : "STALE ONCE"
              : "COLD RUNS DIFFER";
            console.log(
              [
                `${kind} in ${shape.name}, sequence ${index} (seed ${seed}), command "${result.sequence.args.join(" ") || "(bare)"}"`,
                ...result.failure.trail.map((line) => `  step ${line}`),
                ...(result.failure.stale ?? result.failure.unstable)
                  .slice(0, 6)
                  .map((line) => `  ${line}`),
                `  --replay '${JSON.stringify(result.sequence)}'`,
              ].join("\n"),
            );
          }
        }
        done += 1;
      }
    }),
  );
  clearInterval(progress);
  console.log(
    `${shape.name}: ${done} sequences, ${failures.length} failures, ${seen.size} distinct, seed ${seed}, ${Math.round((Date.now() - started) / 1000)} s`,
  );
  return { done, failures, name: shape.name, seed, stats };
};

const shapes = options.project.map((name) =>
  name === "monorepo"
    ? { files: MONOREPO_FILES, name }
    : { name: basename(resolve(name)), source: resolve(name) },
);
mkdirSync(work, { recursive: true });
for (let dir = dirname(work); dir !== dirname(dir); dir = dirname(dir))
  if (existsSync(join(dir, "node_modules")))
    fail(`${dir} has a node_modules directory above --work`);

const results = [];
for (const shape of shapes) results.push(await runShape(shape));
if (options.report)
  writeFileSync(options.report, `${JSON.stringify({ binary, results }, null, 2)}\n`);
process.exit(results.some((result) => result.failures.length > 0) ? 1 : 0);
