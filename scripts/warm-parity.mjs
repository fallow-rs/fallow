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
 * the harness copies. The copies go into a new folder in `--work`, which the
 * harness removes at the end. `--work` must have no `node_modules` above it.
 *
 * `--singles` runs each mutation alone. `--replay '<json>'` runs one sequence
 * that a failure printed. `--other-bin` gives the second binary for the steps
 * that share one cache directory between two fallow versions.
 * `--warnings` also compares the warning lines of stderr.
 * `--compare last` compares only after the last step, for a large project.
 * `--report` writes the failures, with the warm and the cold report of each
 * distinct one.
 *
 * A run that crashes, times out or does not start is a failure, also when the
 * warm and the cold run give the same error. The harness also fails when the
 * second run on an unchanged project does not use the cache.
 */

import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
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
  isWithin,
  mixSeed,
  planDamage,
  removeInside,
} from "./lib/warm-parity-project.mjs";

/** The age after which a cache trusts a file timestamp, plus a margin. */
const SETTLE_MS = 3200;
const RUN_TIMEOUT_MS = 300_000;
/** The length of the path of the run folder, for a `--work` path below it. */
const RUN_FOLDER_LENGTH = 180;
const COMMANDS = [["dead-code"], [], ["dead-code", "--production"], ["--production"]];
/** The start of each warning about the state of the cache itself. */
const CACHE_MESSAGE =
  /^WARN (?:Graph cache |Cache (?:file |format |header |was built )|Single cache entry |Parse cache is full|Cannot decode cached |Failed to save (?:duplication token )?cache)/;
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
        .toSorted(([left], [right]) => (left < right ? -1 : 1))
        .map(([key, item]) => [key, canonical(item)]),
    );
  return value;
};

/**
 * The warning lines of stderr. A line about the cache itself differs by
 * design: only a warm run reads a cache file. The pattern names the start of
 * these messages, because a path in another message can hold the word.
 */
const warnings = (stderr) =>
  stripVTControlCharacters(stderr)
    .split("\n")
    .map((line) => line.replace(/^\s*[\d.]+s\s+/, ""))
    .filter(
      (line) => /\b(?:WARN|ERROR|warning|error|panicked)\b/.test(line) && !CACHE_MESSAGE.test(line),
    )
    .toSorted();

/**
 * What a run gave: a `report`, a `refusal` of the project (such as a config
 * file that does not parse), or `broken`. A broken run started wrong, crashed
 * or timed out, so it proves nothing, also when the other run is equal.
 */
const outcome = ({ code, report }) => {
  if (!report || typeof report !== "object") return "broken";
  if (report.error !== true) return code === 0 || code === 1 ? "report" : "broken";
  return code === 2 && report.code !== "FALLOW_INVALID_CLI_ARGUMENTS" ? "refusal" : "broken";
};

const describeBroken = ({ code, report, stderr }) =>
  `exit ${code}: ${(report?.message ?? (stderr || String(report))).trim().slice(0, 300)}`;

/** Two runs are the same when their exit code and report are the same. */
const differs = (left, right) =>
  left.hash !== right.hash ||
  (options.warnings && left.warnings.join("\n") !== right.warnings.join("\n"));

const compared = ({ code, report, warnings: lines }) => ({ code, report, warnings: lines });

const differences = (warm, cold) => valueDifferences(compared(warm), compared(cold));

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
    this.scope = join(shape.folder, String(index));
    mkdirSync(join(this.scope, "home"), { recursive: true });
    this.tree = new ProjectTree(this.scope);
    this.cache = join(this.scope, "cache");
    this.oldCache = join(this.scope, "old-cache");
    if (shape.source) {
      copyTree(shape.source, this.tree.root);
      // The `.git` file of a worktree points at the repository of the original.
      for (const name of [".fallow", ".git"]) removeInside(this.scope, this.tree.path(name));
    } else
      for (const [path, content] of Object.entries(shape.files)) {
        mkdirSync(dirname(this.tree.path(path)), { recursive: true });
        writeFileSync(this.tree.path(path), content);
      }
    this.prepareGit();
    this.files = inventory(this.tree.root);
    this.baselines = new Map();
    this.graphMisses = new Set();
    this.lastChange = Date.now();
  }

  git(...args) {
    const result = this.tree.git(...args);
    if (result.status !== 0) fail(`git ${args.join(" ")}: ${result.stderr}`);
  }

  /** Give the project a start branch and a second branch for `git-branch`. */
  prepareGit() {
    this.git("init", "-q");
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
      // The CLI refuses a flag that occurs two times.
      ...state.flags.filter(([flag]) => !args.includes(flag)).flat(),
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
      child.on("error", (error) => err.push(Buffer.from(String(error))));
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
          stderr,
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

  /**
   * Damage one cache file. The step keeps the damage, so a replay and `shrink`
   * change the same bytes.
   */
  damageCache(step) {
    const rng = new Rng(step.seed);
    const name = step.damage?.file ?? relative(this.cache, rng.pick(this.cacheFiles()) ?? "");
    const path = join(this.cache, name);
    if (!existsSync(path) || statSync(path).size === 0) return null;
    step.damage ??= { file: name, ...planDamage(statSync(path).size, rng) };
    return `${name}: ${damageCacheFile(path, step.damage)}`;
  }

  restoreOldCache() {
    if (!existsSync(this.oldCache)) return null;
    removeInside(this.scope, this.cache);
    copyTree(this.oldCache, this.cache);
    return "restore the cache of the first run";
  }

  /** The reason why a run on the unchanged project did not use the cache, or null. */
  async cacheProblem(state) {
    if (this.cacheFiles().every((path) => basename(path) === ".gitignore"))
      return "the first run wrote no cache file";
    const { stderr } = await this.fallow(
      { ...state, flags: [...state.flags, ["--performance"]] },
      { cached: true },
    );
    const line = stderr.split("\n").find((text) => text.startsWith('{"discover_files_ms"'));
    if (!line) return "the run printed no --performance line";
    const result = JSON.parse(line);
    const graph = result.graph_cache_rejection?.reason;
    if (!result.cache_hits || result.cache_rejection)
      return `cache hits: ${result.cache_hits}, rejection: ${JSON.stringify(result.cache_rejection)}`;
    // A command with two analyses can leave the graph of the other analysis in
    // the cache. Its second run still reads the parse cache, so the sequence
    // goes on, and the summary names the command.
    if (graph === "mode-mismatch") this.graphMisses.add(state.args.join(" "));
    else if (graph) return `graph cache rejection: ${graph}`;
    return null;
  }

  /** Compare the warm runs of `state` with the cold run. */
  async compare(state) {
    const warmRuns = state.parallel ? 2 : 1;
    const [cold, ...warm] = await Promise.all([
      this.fallow(state, { cached: false }),
      ...Array.from({ length: warmRuns }, () => this.fallow(state, { cached: true })),
    ]);
    state.parallel = false;
    const broken = [cold, ...warm].find((result) => outcome(result) === "broken");
    const stale = warm.find((result) => differs(result, cold));
    // A crash of the warm run alone is a difference. An equal crash is not a pass.
    if (broken && !stale) return { broken: describeBroken(broken), cold };
    if (!stale) return { cold };
    const again = await this.fallow(state, { cached: false });
    if (differs(again, cold))
      return { cold, pair: { again, cold }, unstable: differences(cold, again) };
    return { cold, pair: { cold, warm: stale }, stale: differences(stale, cold) };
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
      removeInside(this.scope, this.cache);
      removeInside(this.scope, this.oldCache);
      const first = await this.fallow(state, { cached: true });
      const key = args.join(" ");
      if (!this.baselines.has(key)) {
        const baseline = await this.fallow(state, { cached: false });
        for (const result of [baseline, first])
          if (outcome(result) !== "report")
            return { at: -1, broken: `no start report, ${describeBroken(result)}`, trail };
        const problem = await this.cacheProblem(state);
        if (problem) return { at: -1, broken: `the warm run is not warm, ${problem}`, trail };
        this.baselines.set(key, baseline);
      }
      let previous = this.baselines.get(key);
      if (differs(first, previous)) {
        const now = await this.fallow(state, { cached: false });
        if (differs(now, previous))
          throw new Error(
            `undo did not restore ${this.scope}: ${differences(now, previous).join("; ")}`,
          );
        return {
          at: -1,
          pair: { cold: previous, warm: first },
          stale: differences(first, previous),
          trail,
        };
      }
      if (steps.some((step) => step.name === "old-cache") && existsSync(this.cache))
        copyTree(this.cache, this.oldCache);

      for (const [index, step] of steps.entries()) {
        let broken = null;
        const description = await applyMutation(step.name, {
          damageCache: () => this.damageCache(step),
          files: this.files,
          focus,
          otherBinary,
          restoreOldCache: () => this.restoreOldCache(),
          rng: new Rng(step.seed),
          run: state,
          settle: () => this.settle(),
          settleAfterChange: () => {
            this.lastChange = Date.now();
            return this.settle();
          },
          tree: this.tree,
          warm: async (other, bin) => {
            const result = await this.fallow(state, { args: other, bin, cached: true });
            if (outcome(result) === "broken") broken = describeBroken(result);
          },
        });
        if (broken) return { at: index, broken: `${step.name}, ${broken}`, trail };
        if (step.name !== "settle") this.lastChange = Date.now();
        trail.push(`${step.name}: ${description ?? "(does not apply)"}`);
        const last = index === steps.length - 1;
        if (description === null && !last) continue;
        if (!everyStep && !last) {
          const between = await this.fallow(state, { cached: true });
          if (outcome(between) === "broken")
            return { at: index, broken: describeBroken(between), trail };
          continue;
        }
        const result = await this.compare(state);
        if (stats) {
          const entry = (stats[step.name] ??= { applied: 0, changed: 0, refused: 0 });
          if (description !== null) entry.applied += 1;
          if (outcome(result.cold) === "refusal") entry.refused += 1;
          if (result.cold.hash !== previous.hash) entry.changed += 1;
        }
        previous = result.cold;
        if (result.stale || result.unstable || result.broken)
          return { at: index, ...result, trail };
      }
      const repeat = await this.fallow(state, { cached: true });
      if (differs(repeat, previous))
        return {
          at: steps.length,
          pair: { cold: previous, warm: repeat },
          stale: differences(repeat, previous),
          trail,
        };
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
      // Another difference is another failure, so the step has to stay.
      if (result?.stale && firstField(result) === firstField(seen)) {
        smallest = candidate;
        seen = result;
      }
    }
    return { confirmed: true, failure: seen, sequence: smallest };
  }
}

/** The place of the first difference in the report, without list positions. */
const firstField = ({ broken, stale, unstable }) =>
  broken ?? (stale ?? unstable)[0]?.split(":")[0].replace(/\d+/g, "#");

/** The errors of a tree that cannot take a step, such as a write below a file. */
const TREE_ERRORS = new Set([
  "EACCES",
  "EEXIST",
  "EINVAL",
  "EISDIR",
  "ELOOP",
  "ENOENT",
  "ENOTDIR",
  "ENOTEMPTY",
  "EPERM",
]);

/** A step that the current tree cannot take does not apply. */
const applyMutation = async (name, context) => {
  try {
    return await MUTATIONS[name](context);
  } catch (error) {
    if (TREE_ERRORS.has(error.code)) return null;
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
  `${sequence.steps.map((step) => step.name).join(",")} ${firstField(failure)}`;

/** The options that a replay needs to give the same runs. */
const replayOptions = () => [
  ...(options.warnings ? ["--warnings"] : []),
  ...(options.compare === "every" ? [] : ["--compare", options.compare]),
  ...(otherBinary ? ["--other-bin", otherBinary] : []),
  ...(options.threads === "2" ? [] : ["--threads", options.threads]),
];

const failureKind = ({ confirmed, failure }) => {
  if (failure.broken) return "INVALID RUN";
  if (failure.unstable) return "COLD RUNS DIFFER";
  return confirmed ? "STALE" : "STALE ONCE";
};

const runShape = async (shape) => {
  const workers = [];
  for (let index = 0; index < jobs; index += 1) workers.push(new Worker(shape, index));
  const { files } = workers[0];
  let plans;
  let first = 0;
  if (options.replay) plans = [JSON.parse(options.replay)];
  else if (options.singles) plans = planSingles(files);
  else {
    first = Number(options.start);
    plans = Array.from({ length: Number(options.sequences) }, (_, at) =>
      planSequence(first + at, files),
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
          const number = first + index;
          // One pair of reports for each distinct failure keeps `--report` small.
          if (seen.has(key)) delete result.failure.pair;
          failures.push({ index: number, key, ...result });
          if (!seen.has(key)) {
            seen.add(key);
            console.log(
              [
                `${failureKind(result)} in ${shape.name}, sequence ${number} (seed ${seed}), command "${result.sequence.args.join(" ") || "(bare)"}"`,
                ...result.failure.trail.map((line) => `  step ${line}`),
                ...[result.failure.broken ?? result.failure.stale ?? result.failure.unstable]
                  .flat()
                  .slice(0, 6)
                  .map((line) => `  ${line}`),
                `  ${[...replayOptions(), "--replay", `'${JSON.stringify(result.sequence)}'`].join(" ")}`,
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
  const graphMisses = [...new Set(workers.flatMap((worker) => [...worker.graphMisses]))];
  if (graphMisses.length > 0)
    console.log(
      `${shape.name}: the second run does not reuse the graph cache for "${graphMisses.join('", "')}"`,
    );
  return { done, failures, graphMisses, name: shape.name, seed, stats };
};

/** The real directory of `--project`, so a copy never starts from a link. */
const projectSource = (name) => {
  const path = resolve(name);
  if (!existsSync(path) || !statSync(path).isDirectory())
    fail(`--project ${name} is not a directory`);
  return realpathSync(path);
};

/**
 * Make a new folder in `--work` for this run. Nothing in it exists before the
 * run, so no link of an earlier run or of the user can lead out of it.
 */
const createRunFolder = (sources) => {
  const path = resolve(options.work);
  mkdirSync(path, { recursive: true });
  if (lstatSync(path).isSymbolicLink()) fail(`--work ${path} is a symbolic link`);
  const work = realpathSync(path);
  if (sources.some((source) => isWithin(source, work))) fail("--work is inside the project");
  for (let dir = work; dir !== dirname(dir); dir = dirname(dir))
    if (existsSync(join(dir, "node_modules")))
      fail(`${dir} has a node_modules directory above the project copies`);
  // A cache holds the absolute root, so its length follows the path length. The
  // padding gives each run the same length, and a seed damages the same bytes.
  const padding = "x".repeat(Math.max(0, RUN_FOLDER_LENGTH - work.length - "/run--123456".length));
  const folder = mkdtempSync(join(work, `run-${padding}-`));
  process.once("exit", () => rmSync(folder, { force: true, maxRetries: 3, recursive: true }));
  for (const signal of ["SIGINT", "SIGTERM"]) process.once(signal, () => process.exit(130));
  return folder;
};

const projects = options.project.map((name) =>
  name === "monorepo"
    ? { files: MONOREPO_FILES, name }
    : { name: basename(resolve(name)), source: projectSource(name) },
);
const runFolder = createRunFolder(projects.flatMap(({ source }) => source ?? []));
const shapes = projects.map((project, index) => ({
  ...project,
  folder: join(runFolder, String(index)),
}));

const results = [];
for (const shape of shapes) results.push(await runShape(shape));
if (options.report)
  writeFileSync(options.report, `${JSON.stringify({ binary, results }, null, 2)}\n`);
process.exit(results.some((result) => result.failures.length > 0) ? 1 : 0);
