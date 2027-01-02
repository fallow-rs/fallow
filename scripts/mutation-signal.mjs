#!/usr/bin/env node
// Measures the signal of `fallow mutation` output on public fix commits.
// See docs/mutation-testing.md, section "Signal on fix commits", and issue
// #5992.
//
// Usage:
//   node scripts/mutation-signal.mjs select [--workdir <dir>] [--projects a,b]
//   node scripts/mutation-signal.mjs measure --bin <fallow> [--workdir <dir>]
//     [--projects a,b] [--repeats 3] [--repeat-commits 10] [--out <file>]
//     [--time-budget 10m] [--fresh]
//   node scripts/mutation-signal.mjs fixture [--workdir <dir>] [--runs 3]
//
// `select` lists the commits that the frozen selection rule picks. `measure`
// runs the facts on each selected commit and writes the JSON ledger.
// `fixture` checks the hand fixture of the colord accessibility plugin.
//
// The work directory must be outside the Fallow checkout, so that no ancestor
// `node_modules` directory changes the module resolution of a project.

import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { isDirectInvocation } from "./lib/cli-entry.mjs";

/** The public corpus: manifests with a repository `url` and a `cutoff` commit. */
const ORACLES = {
  repo: "https://github.com/TanStack/oracles.git",
  commit: "b4f7db038f0fd2d20aefe817ed3318c6184d74ec",
  manifests: "packages/bug-search/bench",
};

/**
 * The frozen selection rule. Change it only before a held-out run, and record
 * the change in the ledger: a rule that moves after the results are known
 * selects the commits that agree with the results.
 */
const SELECTION = {
  // The last committer date of a selected commit. Upstream branches move, so
  // a fixed date keeps the selection the same on a later run.
  until: "2026-12-09T00:00:00Z",
  // `fix`, `fixes`, `fixed` or `fixing` as the first word, in any case. A
  // prefix such as `fixture` is not a fix.
  subject: /^fix(?:e[ds]|ing)?\b/iu,
  // The oldest commits after the cutoff come first. The cap keeps one large
  // project from dominating the corpus.
  maxPerProject: 5,
};

/** The hand fixture: a real defect with an independent authority (WCAG). */
const COLORD_FIXTURE = {
  project: "colord",
  url: "https://github.com/omgovich/colord.git",
  fix: "2ac7d8ed",
  parent: "42528dbb",
  colors: ["hsl(258 24% 36%)", "hsl(13 62% 77%)"],
  expected: {
    "42528dbb": { ratios: [4.5, 4.48], readable: [true, false] },
    "2ac7d8ed": { ratios: [4.49, 4.49] },
  },
};

const SOURCE_EXTENSION = /\.(?:[cm]?[jt]sx?)$/u;
const TEST_DIRECTORY = /(?:^|\/)(?:__tests__|tests?|specs?)\//u;
const TEST_NAME = /\.(?:test|spec)\.[cm]?[jt]sx?$/u;
const NOT_SOURCE = [
  /\.d\.[cm]?ts$/u,
  /(?:^|\/)[^/]*\.config\.[cm]?[jt]s$/u,
  /(?:^|\/)(?:docs?|examples?|benchmarks?|bench|scripts|fixtures?|__fixtures__|playground|website)\//u,
];

/** True when a path is a test file. */
export const isTestFile = (path) =>
  SOURCE_EXTENSION.test(path) && (TEST_NAME.test(path) || TEST_DIRECTORY.test(path));

/** True when a path is a source file that `fallow mutation` can mutate. */
export const isSourceFile = (path) =>
  SOURCE_EXTENSION.test(path) && !isTestFile(path) && !NOT_SOURCE.some((rule) => rule.test(path));

/**
 * Sorts one commit into a selection class.
 * - `fix-with-test`: a `fix` subject, a source file and a test file.
 * - `fix-without-test`: a `fix` subject and a source file, no test file.
 * - `other`: each other commit.
 * @param {{ subject: string, files: string[] }} commit
 */
export const classifyCommit = (commit) => {
  if (!SELECTION.subject.test(commit.subject)) return "other";
  if (!commit.files.some(isSourceFile)) return "other";
  return commit.files.some(isTestFile) ? "fix-with-test" : "fix-without-test";
};

/**
 * Parses `git log --format=%x00%H%x09%P%x09%cI%x09%s --name-only` output.
 * @returns {{ sha: string, parents: string[], date: string, subject: string, files: string[] }[]}
 */
export const parseLog = (text) =>
  text
    .split("\0")
    .slice(1)
    .map((record) => {
      const [header, ...rest] = record.split("\n");
      const [sha, parents, date, ...subject] = header.split("\t");
      return {
        sha,
        parents: parents.split(" ").filter(Boolean),
        date,
        subject: subject.join("\t"),
        files: rest.map((line) => line.trim()).filter(Boolean),
      };
    });

/**
 * Applies the frozen rule to the commits after the cutoff, oldest first.
 * Merge commits and commits after `SELECTION.until` are left out.
 */
export const selectCommits = (commits) => {
  const until = Date.parse(SELECTION.until);
  const eligible = commits.filter(
    (commit) => commit.parents.length === 1 && Date.parse(commit.date) <= until,
  );
  const withTest = eligible.filter((commit) => classifyCommit(commit) === "fix-with-test");
  return {
    selected: withTest.slice(0, SELECTION.maxPerProject),
    fixWithTest: withTest.length,
    fixWithoutTest: eligible.filter((commit) => classifyCommit(commit) === "fix-without-test")
      .length,
  };
};

const hasDependency = (pkg, name) =>
  ["dependencies", "devDependencies", "optionalDependencies"].some(
    (field) => pkg?.[field]?.[name] !== undefined,
  );

/**
 * The runner that the `auto` selection of `fallow mutation` picks, in its
 * order (`crates/mutation-runner/src/mutation/runner_select.rs`):
 *
 * 1. A `vitest` dependency.
 * 2. The test module that the most test files import (a tie goes to Vitest,
 *    then `bun test`).
 * 3. A `vite-plus` dependency.
 * 4. A Bun file at the package root.
 * 5. A `node --test` or `borp` command in a script.
 *
 * Returns null where the selection falls back to Vitest without a Vitest
 * dependency: such a run cannot start.
 * @param {object | null} pkg the `package.json` of the package
 * @param {{ vitest: number, bun: number, node: number }} imports test files per test module
 * @param {Set<string>} rootFiles the file names at the package root
 */
export const detectRunner = (
  pkg,
  imports = { vitest: 0, bun: 0, node: 0 },
  rootFiles = new Set(),
) => {
  if (hasDependency(pkg, "vitest")) return "vitest";
  const most = Math.max(imports.vitest, imports.bun, imports.node);
  if (most > 0) {
    if (imports.vitest === most) return "vitest";
    return imports.bun === most ? "bun-test" : "node-test";
  }
  if (hasDependency(pkg, "vite-plus")) return "vitest";
  if (["bunfig.toml", "bun.lock", "bun.lockb"].some((name) => rootFiles.has(name))) {
    return "bun-test";
  }
  const scripts = Object.values(pkg?.scripts ?? {}).filter((script) => typeof script === "string");
  if (
    scripts.some((script) => script.includes("node --test") || /(?:^|[\s/])borp\b/u.test(script))
  ) {
    return "node-test";
  }
  return null;
};

/**
 * A path in a hidden directory (such as `.github/`) or in `node_modules`.
 * The test discovery of `fallow mutation` does not list these files.
 */
const HIDDEN_OR_VENDOR = /(?:^|\/)(?:\.[^/]+|node_modules)\//u;

/** The `git grep -E` pattern of an import of a test module. */
const TEST_MODULE_PATTERN =
  "(from|import|require)[ (]*[\"'](vitest|vite-plus/test|bun:test|node:test)[\"']";

/**
 * Counts the test files that import each test module, from
 * `git grep -o -E TEST_MODULE_PATTERN <revision>` output
 * (`<revision>:<path>:<match>` lines). Only test files count.
 */
export const countTestImports = (grepOutput) => {
  const modules = new Map();
  for (const line of grepOutput.split("\n")) {
    const match = /^[^:]+:(.+?):.*?["'](vitest|vite-plus\/test|bun:test|node:test)["']/u.exec(line);
    if (match === null || !isTestFile(match[1]) || HIDDEN_OR_VENDOR.test(match[1])) continue;
    const key = {
      vitest: "vitest",
      "vite-plus/test": "vitest",
      "bun:test": "bun",
      "node:test": "node",
    }[match[2]];
    if (!modules.has(key)) modules.set(key, new Set());
    modules.get(key).add(match[1]);
  }
  return {
    vitest: modules.get("vitest")?.size ?? 0,
    bun: modules.get("bun")?.size ?? 0,
    node: modules.get("node")?.size ?? 0,
  };
};

/** Wilson 95% interval of `hits` out of `total`, rounded to 3 places. */
export const wilson = (hits, total) => {
  if (total === 0) return { rate: null, low: null, high: null };
  const z = 1.959_964;
  const p = hits / total;
  const denominator = 1 + (z * z) / total;
  const center = (p + (z * z) / (2 * total)) / denominator;
  const margin =
    (z * Math.sqrt((p * (1 - p)) / total + (z * z) / (4 * total * total))) / denominator;
  const round = (value) => Math.round(value * 1000) / 1000;
  return {
    rate: round(p),
    low: round(Math.max(0, center - margin)),
    high: round(Math.min(1, center + margin)),
  };
};

/**
 * The environment of each child process without the `GIT_*` variables. A
 * variable such as `GIT_DIR` from a Git hook overrides `git -C`, so a forced
 * checkout or clean could reach the repository that runs this script.
 */
export const isolatedEnv = (env = process.env) =>
  Object.fromEntries(Object.entries(env).filter(([name]) => !name.startsWith("GIT_")));

const git = (dir, args, options = {}) =>
  execFileSync("git", ["-C", dir, ...args], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
    env: isolatedEnv(),
    ...options,
  });

/** Runs git and returns its result without a throw on a nonzero exit. */
const gitTry = (dir, args) =>
  spawnSync("git", ["-C", dir, ...args], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    env: isolatedEnv(),
  });

/** Clones a repository without blobs when the clone does not exist. */
const ensureClone = (url, dir) => {
  if (existsSync(join(dir, ".git"))) return;
  mkdirSync(dirname(dir), { recursive: true });
  execFileSync("git", ["clone", "--quiet", "--filter=blob:none", url, dir], {
    stdio: "inherit",
    env: isolatedEnv(),
  });
};

/** Reads each manifest of the pinned oracles commit, sorted by name. */
const readManifests = (workdir) => {
  const dir = join(workdir, "oracles");
  ensureClone(ORACLES.repo, dir);
  git(dir, ["checkout", "--quiet", "--detach", ORACLES.commit]);
  const root = join(dir, ORACLES.manifests);
  return readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && existsSync(join(root, entry.name, "manifest.json")))
    .map((entry) => JSON.parse(readFileSync(join(root, entry.name, "manifest.json"), "utf8")))
    .filter((manifest) => typeof manifest.url === "string" && typeof manifest.cutoff === "string")
    .toSorted((a, b) => a.name.localeCompare(b.name));
};

/** The files of `revision` that `git ls-tree` lists. */
const treeFiles = (dir, revision) =>
  new Set(git(dir, ["ls-tree", "-r", "--name-only", revision]).split("\n").filter(Boolean));

/**
 * The package directory of a commit: the nearest directory with a
 * `package.json` that holds each changed source and test file. The repository
 * root (`""`) is the fallback.
 */
export const packageDirectory = (files, tree) => {
  const nearest = (file) => {
    const parts = file.split("/").slice(0, -1);
    for (let depth = parts.length; depth > 0; depth -= 1) {
      const candidate = parts.slice(0, depth).join("/");
      if (tree.has(`${candidate}/package.json`)) return candidate;
    }
    return "";
  };
  const directories = new Set(files.map(nearest));
  return directories.size === 1 ? [...directories][0] : "";
};

const readJsonAt = (dir, revision, path) => {
  const result = gitTry(dir, ["show", `${revision}:${path}`]);
  if (result.status !== 0) return null;
  try {
    return JSON.parse(result.stdout);
  } catch {
    return null;
  }
};

/** The runner of the package at `pkg` in `revision`, as `fallow mutation --root <pkg>` picks it. */
const runnerAt = (dir, revision, pkg) => {
  const prefix = pkg === "" ? "" : `${pkg}/`;
  const grep = gitTry(dir, [
    "grep",
    "-o",
    "-E",
    TEST_MODULE_PATTERN,
    revision,
    "--",
    pkg === "" ? "." : pkg,
  ]);
  const rootFiles = new Set(
    [...treeFiles(dir, revision)]
      .filter((path) => path.startsWith(prefix) && !path.slice(prefix.length).includes("/"))
      .map((path) => path.slice(prefix.length)),
  );
  return detectRunner(
    readJsonAt(dir, revision, `${prefix}package.json`),
    countTestImports(grep.stdout ?? ""),
    rootFiles,
  );
};

/** Adds the package directory, the runner and the file sets to a selected commit. */
const describeCommit = (dir, commit) => {
  const parent = commit.parents[0];
  const sources = commit.files.filter(isSourceFile);
  const tests = commit.files.filter(isTestFile);
  const pkg = packageDirectory([...sources, ...tests], treeFiles(dir, commit.sha));
  return { ...commit, parent, sources, tests, pkg, runner: runnerAt(dir, parent, pkg) };
};

/** The selection of one project, each selected commit with its runner. */
const selectProject = (workdir, manifest) => {
  const dir = join(workdir, "repos", manifest.name);
  ensureClone(manifest.url, dir);
  const branch = git(dir, ["rev-parse", "--abbrev-ref", "origin/HEAD"]).trim();
  const log = git(dir, [
    "log",
    "--first-parent",
    "--reverse",
    "--format=%x00%H%x09%P%x09%cI%x09%s",
    "--name-only",
    `${manifest.cutoff}..${branch}`,
  ]);
  const selection = selectCommits(parseLog(log));
  return {
    manifest,
    dir,
    branch,
    ...selection,
    selected: selection.selected.map((commit) => describeCommit(dir, commit)),
  };
};

const INSTALL_TIMEOUT_MS = 15 * 60_000;
const TEST_TIMEOUT_MS = 5 * 60_000;
const MUTATION_TIMEOUT_MS = 25 * 60_000;
const SLOT_SCRIPT = join(homedir(), "Sites", "fallow", ".plans", "build-slot.sh");
const MANIFEST_FILES = new Set([
  "package.json",
  "pnpm-lock.yaml",
  "pnpm-workspace.yaml",
  "yarn.lock",
  "package-lock.json",
  "bun.lock",
  "bun.lockb",
  ".yarnrc.yml",
  ".npmrc",
]);
const COVERED_NOT_KILLED = new Set(["survived", "no_coverage"]);
const KILLED = new Set(["killed", "timeout"]);

/**
 * The line numbers of the `+` side of a unified diff, per file. The diff runs
 * from the fix to its parent, so these are the lines of the parent that the
 * fix removes or changes.
 * @returns {Map<string, Set<number>>}
 */
export const addedLines = (patch) => {
  const files = new Map();
  let lines = new Set();
  let line = 0;
  for (const text of patch.split("\n")) {
    if (text.startsWith("+++ ")) {
      const path = text.slice(4).replace(/^b\//u, "");
      lines = files.get(path) ?? new Set();
      if (path !== "/dev/null") files.set(path, lines);
    } else if (text.startsWith("@@")) {
      line = Number(/\+(\d+)/u.exec(text)?.[1] ?? 0);
    } else if (text.startsWith("+") || text.startsWith(" ")) {
      if (text.startsWith("+")) lines.add(line);
      line += 1;
    }
  }
  return files;
};

/** The test files that killed a mutant, from `killed_by` and `killing_tests` (`<file>::<name>`). */
const killerFiles = (mutant) =>
  [
    ...new Set(
      [mutant.killed_by, ...(mutant.killing_tests ?? [])]
        .filter(Boolean)
        .map((id) => String(id).split("::")[0]),
    ),
  ].toSorted();

/**
 * Fact (a): the mutants of the parent on the lines that the fix changes.
 * - `hit`: at least one of them is `survived` or `no_coverage`.
 * - `miss`: each of them is `killed` or `timeout`.
 * - `undecided`: no `hit`, and at least one has another status (for example
 *   `runtime_error` or `pending`).
 * - `no-mutants`: no mutant is on these lines.
 */
export const factA = (report, lines) => {
  const onLines = report.mutants.filter((mutant) => lines.get(mutant.file)?.has(mutant.line));
  const counts = {};
  for (const mutant of onLines) counts[mutant.status] = (counts[mutant.status] ?? 0) + 1;
  let verdict = "undecided";
  if (onLines.length === 0) verdict = "no-mutants";
  else if (onLines.some((mutant) => COVERED_NOT_KILLED.has(mutant.status))) verdict = "hit";
  else if (onLines.every((mutant) => KILLED.has(mutant.status))) verdict = "miss";
  const sorted = onLines.toSorted((a, b) => a.mutant_id.localeCompare(b.mutant_id));
  return {
    verdict,
    counts,
    completion: report.completion?.status ?? null,
    statuses: Object.fromEntries(sorted.map((mutant) => [mutant.mutant_id, mutant.status])),
    killers: Object.fromEntries(
      sorted
        .filter((mutant) => KILLED.has(mutant.status))
        .map((mutant) => [mutant.mutant_id, killerFiles(mutant)]),
    ),
  };
};

/**
 * Fact (b): whether the revert of the fix survives the tests of the fix. The
 * verdict needs tests that pass on the fix: a test that cannot run there (for
 * example one that imports build output) also fails on the revert, and that
 * failure says nothing about the revert.
 */
export const factB = ({ revert, fix }) => {
  if (fix !== "pass") return "error";
  if (revert === "pass") return "survived";
  if (revert === "fail") return "killed";
  return "error";
};

/** Derives the verdicts (b) and (c) of a saved commit from its test runs. */
export const withVerdicts = (commit) =>
  commit.status === "measured"
    ? { ...commit, b: factB(commit.tests), c: factC(commit.tests) }
    : commit;

/**
 * Fact (c): whether the tests of the fix fail on the parent, pass on the fix,
 * and do not flip on the placebo pair (grandparent, parent).
 */
export const factC = ({ revert, fix, placebo }) => {
  if (revert === "error" || fix === "error" || revert === "timeout" || fix === "timeout") {
    return "error";
  }
  if (fix === "fail") return "fails-on-fix";
  if (revert === "pass") return "no-flip";
  if (placebo === "pass") return "placebo-flip";
  if (placebo === "fail") return "fail-to-pass";
  return "no-placebo";
};

/** The test files to pass to the runner: named test files, else all test files. */
export const runnableTests = (tests) => {
  const named = tests.filter((path) => TEST_NAME.test(path));
  return named.length > 0 ? named : tests;
};

const tail = (text, lines = 15) => (text ?? "").trim().split("\n").slice(-lines).join("\n");

/** Runs a command and keeps its output in a log file of the work directory. */
const runLogged = (log, command, args, { cwd, timeout, env = {} }) => {
  const result = spawnSync(command, args, {
    cwd,
    timeout,
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024,
    env: { ...isolatedEnv(), CI: "1", HUSKY: "0", FORCE_COLOR: "0", NO_COLOR: "1", ...env },
  });
  mkdirSync(dirname(log), { recursive: true });
  writeFileSync(
    log,
    `$ ${command} ${args.join(" ")}\n(cwd ${cwd})\nexit ${result.status} signal ${result.signal}\n` +
      `--- stdout\n${result.stdout ?? ""}\n--- stderr\n${result.stderr ?? ""}\n${result.error ?? ""}`,
  );
  return result;
};

const checkout = (dir, revision) => {
  git(dir, ["checkout", "--quiet", "--force", "--detach", revision]);
  git(dir, ["clean", "-fdq"]);
};

/** The install commands for a tree, the frozen one first. */
export const installCommands = (files, pkg) => {
  const manager = pkg?.packageManager?.split("@")[0] ?? null;
  const yarnRelease = [...files].find((path) => /^\.yarn\/releases\/[^/]+\.c?js$/u.test(path));
  const yarnEnv = { YARN_ENABLE_SCRIPTS: "0", YARN_ENABLE_TELEMETRY: "0" };
  if (yarnRelease !== undefined) {
    return [
      {
        command: "node",
        args: [yarnRelease, "install", "--immutable", "--mode=skip-build"],
        env: yarnEnv,
      },
      { command: "node", args: [yarnRelease, "install", "--mode=skip-build"], env: yarnEnv },
    ];
  }
  const corepack = (tool, args) =>
    manager === tool
      ? {
          command: "corepack",
          args: [tool, ...args],
          env: { COREPACK_ENABLE_DOWNLOAD_PROMPT: "0", ...yarnEnv },
        }
      : { command: tool, args, env: yarnEnv };
  if (files.has("pnpm-lock.yaml") || manager === "pnpm") {
    return [
      corepack("pnpm", ["install", "--frozen-lockfile", "--ignore-scripts"]),
      corepack("pnpm", ["install", "--no-frozen-lockfile", "--ignore-scripts"]),
    ];
  }
  const yarnMajor = Number(/^yarn@(\d+)/u.exec(pkg?.packageManager ?? "")?.[1] ?? 1);
  if (manager === "yarn" && yarnMajor >= 2) {
    return [
      corepack("yarn", ["install", "--immutable", "--mode=skip-build"]),
      corepack("yarn", ["install", "--mode=skip-build"]),
    ];
  }
  if (files.has("yarn.lock") || manager === "yarn") {
    return [
      corepack("yarn", ["install", "--frozen-lockfile", "--ignore-scripts"]),
      corepack("yarn", ["install", "--ignore-scripts"]),
    ];
  }
  if (files.has("bun.lock") || files.has("bun.lockb")) {
    return [
      { command: "bun", args: ["install", "--frozen-lockfile", "--ignore-scripts"] },
      { command: "bun", args: ["install", "--ignore-scripts"] },
    ];
  }
  const npmArgs = ["--ignore-scripts", "--no-audit", "--no-fund"];
  return files.has("package-lock.json")
    ? [
        { command: "npm", args: ["ci", ...npmArgs] },
        { command: "npm", args: ["install", ...npmArgs] },
      ]
    : [{ command: "npm", args: ["install", ...npmArgs] }];
};

/** Installs the dependencies of the checked-out tree when its manifests changed. */
const ensureInstalled = (ctx, revision) => {
  const key = git(ctx.dir, ["ls-tree", "-r", revision])
    .split("\n")
    .filter((line) => MANIFEST_FILES.has(line.split("/").at(-1)?.split("\t").at(-1) ?? ""))
    .join("\n");
  if (key === ctx.installedKey) return ctx.installOk;
  const files = treeFiles(ctx.dir, revision);
  const commands = installCommands(files, readJsonAt(ctx.dir, revision, "package.json"));
  ctx.installOk = commands.some((step, index) => {
    const log = join(ctx.logs, `install-${revision.slice(0, 10)}-${index}.log`);
    const result = runLogged(log, step.command, step.args, {
      cwd: ctx.dir,
      timeout: INSTALL_TIMEOUT_MS,
      env: step.env,
    });
    return result.status === 0;
  });
  ctx.installedKey = key;
  return ctx.installOk;
};

/** Finds a binary in `node_modules/.bin` of the package or one of its ancestors. */
const findBin = (ctx, name) => {
  for (let dir = ctx.pkgDir; ; dir = dirname(dir)) {
    const candidate = join(dir, "node_modules", ".bin", name);
    if (existsSync(candidate)) return candidate;
    if (dir === ctx.dir || dir === dirname(dir)) return null;
  }
};

/**
 * Output that shows a test run that could not start: no test file, a missing
 * build artifact or dependency, or a config that did not load. Such a run
 * says nothing about the code, so it is `error` and not `fail`.
 */
const SETUP_FAILURES = [
  /No test files found|Could not find test files/iu,
  /(?:Cannot find module|ERR_MODULE_NOT_FOUND|Failed to load url|Failed to resolve import)[^\n]*(?:\/dist\/|node_modules|\/build\/|\/lib\/)/u,
  /Failed to resolve entry for package|failed to load config|Startup Error/u,
];

/** The verdict of one test run from its exit and its output. */
export const testVerdict = ({ status, signal, error, output }) => {
  if (error?.code === "ETIMEDOUT" || signal === "SIGTERM") return "timeout";
  if (error !== undefined && error !== null) return "error";
  if (status === 0) return "pass";
  return SETUP_FAILURES.some((pattern) => pattern.test(output)) ? "error" : "fail";
};

/** Runs the given test files with the runner of the commit. */
const runTests = (ctx, files, label) => {
  if (files.length === 0) return "error";
  const relativeFiles = files.map((file) => relative(ctx.pkgDir, join(ctx.dir, file)));
  const commands = {
    vitest: () => [findBin(ctx, "vitest"), ["run", ...relativeFiles]],
    "bun-test": () => ["bun", ["test", ...relativeFiles.map((file) => `./${file}`)]],
    "node-test": () => [process.execPath, ["--test", ...relativeFiles]],
  };
  const [command, args] = commands[ctx.runner]();
  if (command === null) return "error";
  const result = runLogged(join(ctx.logs, `${label}.log`), command, args, {
    cwd: ctx.pkgDir,
    timeout: TEST_TIMEOUT_MS,
  });
  return testVerdict({ ...result, output: `${result.stdout ?? ""}${result.stderr ?? ""}` });
};

/**
 * Keeps the file sections of a unified diff whose new-side path passes
 * `keep`. The diff runs from the fix to its parent, so the new side is the
 * parent: a file that the fix renamed keeps its parent name.
 */
export const filterPatch = (patch, keep) =>
  patch
    .split(/^(?=diff --git )/mu)
    .filter((section) => {
      const path = /^\+\+\+ b\/(.+)$/mu.exec(section)?.[1];
      return path !== undefined && keep(path);
    })
    .join("");

/** Runs `fallow mutation` on the parent, scoped to the lines that the fix changes. */
const runMutation = (ctx, commit, options, label) => {
  const prefix = commit.pkg === "" ? [] : [`--relative=${commit.pkg}`];
  const patch = filterPatch(
    git(ctx.dir, ["diff", "-M", "-C", ...prefix, commit.sha, commit.parent]),
    (path) => isSourceFile(commit.pkg === "" ? path : `${commit.pkg}/${path}`),
  );
  const lines = addedLines(patch);
  const lineCount = [...lines.values()].reduce((sum, set) => sum + set.size, 0);
  if (lineCount === 0) return { verdict: "no-mutants", reason: "insertion-only" };
  const patchFile = join(ctx.logs, `${commit.sha.slice(0, 10)}.patch`);
  writeFileSync(patchFile, patch);
  const fallowArgs = [
    "mutation",
    "--diff-file",
    patchFile,
    "--root",
    ctx.pkgDir,
    "--format",
    "json",
    "--quiet",
    "--no-cache",
    "--allow-dirty",
    "--concurrency",
    "2",
    "--time-budget",
    options.timeBudget,
  ];
  const useSlot = existsSync(SLOT_SCRIPT);
  const result = runLogged(
    join(ctx.logs, `${label}.log`),
    useSlot ? SLOT_SCRIPT : options.bin,
    useSlot ? [options.bin, ...fallowArgs] : fallowArgs,
    { cwd: ctx.pkgDir, timeout: MUTATION_TIMEOUT_MS },
  );
  let report = null;
  try {
    report = JSON.parse(result.stdout);
  } catch {
    report = null;
  }
  if (report === null || !Array.isArray(report.mutants)) {
    const message = report?.message ?? tail(result.stderr, 3);
    return { verdict: "error", reason: String(message).slice(0, 400) };
  }
  return { ...factA(report, lines), changed_lines: lineCount };
};

/** Measures the three facts of one commit. */
const measureCommit = (ctx, commit, options, suffix = "") => {
  const label = `${commit.sha.slice(0, 10)}${suffix}`;
  const fixFiles = treeFiles(ctx.dir, commit.sha);
  const tests = commit.tests.filter((path) => fixFiles.has(path));
  const runnable = runnableTests(tests);
  const withFixTests = (revision) => {
    checkout(ctx.dir, revision);
    if (tests.length > 0) git(ctx.dir, ["checkout", "--quiet", commit.sha, "--", ...tests]);
  };
  const grandparent = gitTry(ctx.dir, [
    "rev-parse",
    "--verify",
    "--quiet",
    `${commit.parent}^`,
  ]).stdout.trim();
  let placebo = "none";
  if (grandparent !== "") {
    withFixTests(grandparent);
    placebo = ensureInstalled(ctx, grandparent)
      ? runTests(ctx, runnable, `${label}-placebo`)
      : "error";
  }
  checkout(ctx.dir, commit.parent);
  if (!ensureInstalled(ctx, commit.parent)) return { install: "failed" };
  const a = runMutation(ctx, commit, options, `${label}-mutation`);
  withFixTests(commit.parent);
  const revert = runTests(ctx, runnable, `${label}-revert`);
  const confirm = suffix === "" && a.verdict === "hit";
  const withTests = confirm
    ? runMutation(ctx, commit, options, `${label}-mutation-new-tests`)
    : null;
  checkout(ctx.dir, commit.sha);
  const fix = ensureInstalled(ctx, commit.sha) ? runTests(ctx, runnable, `${label}-fix`) : "error";
  return {
    install: "ok",
    a,
    confirmed: confirmFlagged(
      a,
      withTests,
      tests.map((path) => (commit.pkg === "" ? path : relative(commit.pkg, path))),
    ),
    tests: { revert, fix, placebo },
  };
};

/**
 * Whether a test file that the fix changed, added to the parent, kills a
 * mutant that fact (a) flagged. `confirmed` means at least one flagged mutant
 * (`survived` or `no_coverage` with the old tests) is `killed` or `timeout`
 * with a changed test file among its killers. A flagged mutant that the second
 * run does not report is not compared. A test that fails on the parent is a
 * baseline failure there and kills no mutant, so only the changed tests that
 * pass on the parent can confirm. This fact does not confirm the defect.
 * @param {string[]} testFiles the changed test files, relative to the package
 */
export const confirmFlagged = (a, withTests, testFiles) => {
  if (a.verdict !== "hit") return null;
  if (withTests === null || withTests.statuses === undefined) return { verdict: "error" };
  const changed = new Set(testFiles);
  const compared = Object.entries(a.statuses).filter(
    ([id, status]) => COVERED_NOT_KILLED.has(status) && withTests.statuses[id] !== undefined,
  );
  if (compared.length === 0) return { verdict: "error" };
  const killed = compared.filter(
    ([id]) =>
      KILLED.has(withTests.statuses[id]) &&
      (withTests.killers?.[id] ?? []).some((file) => changed.has(file)),
  ).length;
  return {
    verdict: killed > 0 ? "confirmed" : "unconfirmed",
    flagged: compared.length,
    killed_by_changed_tests: killed,
  };
};

const describeResult = (commit, measured) => ({
  sha: commit.sha,
  parent: commit.parent,
  subject: commit.subject,
  package: commit.pkg,
  runner: commit.runner,
  source_files: commit.sources.length,
  test_files: commit.tests.length,
  ...(measured === null
    ? { status: "unsupported-runner" }
    : measured.install === "failed"
      ? { status: "install-failed" }
      : {
          status: "measured",
          a: measured.a,
          a_confirmed: measured.confirmed,
          b: factB(measured.tests),
          c: factC(measured.tests),
          tests: measured.tests,
        }),
});

/** Prepares a clean worktree of a project. */
const projectContext = (options, row) => {
  const dir = join(options.workdir, "work", row.manifest.name);
  gitTry(row.dir, ["worktree", "remove", "--force", dir]);
  rmSync(dir, { recursive: true, force: true });
  git(row.dir, ["worktree", "prune"]);
  git(row.dir, ["worktree", "add", "--quiet", "--detach", dir, "HEAD"]);
  return {
    dir,
    repo: row.dir,
    logs: join(options.workdir, "logs", row.manifest.name),
    installedKey: null,
  };
};

const releaseContext = (ctx) => {
  gitTry(ctx.repo, ["worktree", "remove", "--force", ctx.dir]);
  rmSync(ctx.dir, { recursive: true, force: true });
};

const resultPath = (options, name) => join(options.workdir, "results", `${name}.json`);

/**
 * The inputs that a saved result depends on. A saved result with another key
 * is measured again, so the ledger never joins old observations to new
 * metadata.
 */
export const runKey = (options) => ({
  fallow_version: options.fallowVersion,
  time_budget: options.timeBudget,
  oracles: ORACLES.commit,
  until: SELECTION.until,
  subject: String(SELECTION.subject),
  max_per_project: SELECTION.maxPerProject,
  repeats: options.repeats,
});

/** Reads a saved result when its key matches the current inputs. */
const readSaved = (options, path) => {
  if (options.fresh || !existsSync(path)) return null;
  const saved = JSON.parse(readFileSync(path, "utf8"));
  return JSON.stringify(saved.key) === JSON.stringify(runKey(options)) ? saved : null;
};

/** Measures each selected commit of one project and saves the result. */
const measureProject = (options, row) => {
  const ctx = projectContext(options, row);
  const commits = [];
  try {
    for (const commit of row.selected) {
      process.stderr.write(
        `measure ${row.manifest.name} ${commit.sha.slice(0, 10)} ${commit.subject}\n`,
      );
      if (commit.runner === null) {
        commits.push(describeResult(commit, null));
        continue;
      }
      ctx.runner = commit.runner;
      ctx.pkgDir = join(ctx.dir, commit.pkg);
      commits.push(describeResult(commit, measureCommit(ctx, commit, options)));
    }
  } finally {
    releaseContext(ctx);
  }
  const result = {
    key: runKey(options),
    project: row.manifest.name,
    url: row.manifest.url,
    cutoff: row.manifest.cutoff,
    fix_with_test: row.fixWithTest,
    fix_without_test: row.fixWithoutTest,
    commits,
  };
  mkdirSync(dirname(resultPath(options, row.manifest.name)), { recursive: true });
  writeFileSync(resultPath(options, row.manifest.name), `${JSON.stringify(result, null, 2)}\n`);
  return result;
};

/** True when a measured commit can show spread in each fact. */
const repeatable = (commit) =>
  commit.status === "measured" &&
  (commit.a.verdict === "hit" || commit.a.verdict === "miss") &&
  commit.tests.fix === "pass";

/** Runs fresh repeats of the facts on the first repeatable commits. */
const measureRepeats = (options, rows, results) => {
  const byProject = new Map(rows.map((row) => [row.manifest.name, row]));
  const picks = results
    .flatMap((result) => result.commits.filter(repeatable).map((commit) => ({ result, commit })))
    .slice(0, options.repeatCommits);
  return picks.map(({ result, commit }) => {
    const saved = resultPath(options, join("repeats", commit.sha));
    const previous = readSaved(options, saved);
    if (previous !== null) return previous;
    const row = byProject.get(result.project);
    const selected = row.selected.find((candidate) => candidate.sha === commit.sha);
    const ctx = projectContext(options, row);
    ctx.runner = selected.runner;
    ctx.pkgDir = join(ctx.dir, selected.pkg);
    const runs = [];
    try {
      for (let index = 1; index <= options.repeats; index += 1) {
        process.stderr.write(`repeat ${index} ${result.project} ${commit.sha.slice(0, 10)}\n`);
        runs.push(measureCommit(ctx, selected, options, `-repeat-${index}`));
      }
    } finally {
      releaseContext(ctx);
    }
    const summary = { key: runKey(options), ...summarizeRepeats(result.project, commit, runs) };
    mkdirSync(dirname(saved), { recursive: true });
    writeFileSync(saved, `${JSON.stringify(summary, null, 2)}\n`);
    return summary;
  });
};

/** Compares fresh repeats with the first run of a commit. */
export const summarizeRepeats = (project, first, runs) => {
  const statusDiffs = runs.map((run) => {
    const ids = new Set([...Object.keys(first.a.statuses), ...Object.keys(run.a?.statuses ?? {})]);
    return [...ids].filter((id) => first.a.statuses[id] !== run.a?.statuses?.[id]).length;
  });
  return {
    project,
    sha: first.sha,
    runs: runs.length + 1,
    a_verdicts: [first.a.verdict, ...runs.map((run) => run.a?.verdict ?? "error")],
    b_verdicts: [first.b, ...runs.map((run) => factB(run.tests ?? {}))],
    c_verdicts: [first.c, ...runs.map((run) => factC(run.tests ?? {}))],
    fix_results: [first.tests.fix, ...runs.map((run) => run.tests?.fix ?? "error")],
    mutant_status_differences: statusDiffs,
    stable:
      statusDiffs.every((count) => count === 0) &&
      runs.every(
        (run) =>
          run.a?.verdict === first.a.verdict &&
          factB(run.tests ?? {}) === first.b &&
          factC(run.tests ?? {}) === first.c &&
          run.tests?.fix === first.tests.fix,
      ),
  };
};

const countBy = (items, key) => {
  const counts = {};
  for (const item of items) counts[key(item)] = (counts[key(item)] ?? 0) + 1;
  return Object.fromEntries(Object.entries(counts).toSorted(([a], [b]) => a.localeCompare(b)));
};

const ERROR_CLASSES = [
  ["runner-version", /is not supported; the supported range/u],
  ["config-load", /config-load-failed/u],
  ["runner-not-found", /runner-not-found/u],
  ["baseline-failure", /test suite fails with no active mutant/u],
  ["diff-not-applied", /FALLOW_MUTATION_DIFF_NOT_APPLIED|cannot be placed/u],
];

/** The class of a failed `fallow mutation` run, from its message. */
export const errorClass = (reason) =>
  ERROR_CLASSES.find(([, pattern]) => pattern.test(reason ?? ""))?.[0] ?? "other";

/** The hit rates of the ledger, each with its Wilson 95% interval. */
export const summarize = (results) => {
  const commits = results.flatMap((result) => result.commits);
  const measured = commits.filter((commit) => commit.status === "measured");
  const aDecided = measured.filter(
    (commit) => commit.a.verdict === "hit" || commit.a.verdict === "miss",
  );
  const aCounted = measured.filter((commit) => commit.a.verdict !== "error");
  const bDecided = measured.filter((commit) => commit.b !== "error");
  // A test that fails on the fix itself cannot show a flip. In the corpus
  // this is mostly a setup gap (an unbuilt workspace package or a generated
  // file), so these commits stay out of the denominator.
  const cDecided = measured.filter((commit) => commit.c !== "error" && commit.c !== "fails-on-fix");
  const proven = measured.filter((commit) => commit.c === "fail-to-pass");
  const provenDecided = proven.filter(
    (commit) => commit.a.verdict === "hit" || commit.a.verdict === "miss",
  );
  const hits = (list) => list.filter((commit) => commit.a.verdict === "hit").length;
  const checked = measured.filter((commit) =>
    ["confirmed", "unconfirmed"].includes(commit.a_confirmed?.verdict),
  );
  const confirmed = checked.filter((commit) => commit.a_confirmed.verdict === "confirmed").length;
  const provenChecked = checked.filter((commit) => commit.c === "fail-to-pass");
  const provenConfirmed = provenChecked.filter(
    (commit) => commit.a_confirmed.verdict === "confirmed",
  ).length;
  return {
    projects: results.length,
    projects_with_selection: results.filter((result) => result.commits.length > 0).length,
    fix_with_test: results.reduce((sum, result) => sum + result.fix_with_test, 0),
    fix_without_test: results.reduce((sum, result) => sum + result.fix_without_test, 0),
    selected: commits.length,
    status: countBy(commits, (commit) => commit.status),
    a_verdicts: countBy(measured, (commit) => commit.a.verdict),
    a_error_classes: countBy(
      measured.filter((commit) => commit.a.verdict === "error"),
      (commit) => errorClass(commit.a.reason),
    ),
    b_verdicts: countBy(measured, (commit) => commit.b),
    c_verdicts: countBy(measured, (commit) => commit.c),
    a_confirmed_verdicts: countBy(
      measured.filter((commit) => commit.a_confirmed !== null && commit.a_confirmed !== undefined),
      (commit) => commit.a_confirmed.verdict,
    ),
    rates: {
      a_confirmed_of_hits: {
        hits: confirmed,
        total: checked.length,
        ...wilson(confirmed, checked.length),
      },
      a_confirmed_given_c_fail_to_pass: {
        hits: provenConfirmed,
        total: provenChecked.length,
        ...wilson(provenConfirmed, provenChecked.length),
      },
      a_hit_of_decided: {
        hits: hits(aDecided),
        total: aDecided.length,
        ...wilson(hits(aDecided), aDecided.length),
      },
      a_hit_of_measured: {
        hits: hits(aCounted),
        total: aCounted.length,
        ...wilson(hits(aCounted), aCounted.length),
      },
      b_revert_survives: {
        hits: bDecided.filter((commit) => commit.b === "survived").length,
        total: bDecided.length,
        ...wilson(bDecided.filter((commit) => commit.b === "survived").length, bDecided.length),
      },
      c_fail_to_pass: {
        hits: proven.length,
        total: cDecided.length,
        ...wilson(proven.length, cDecided.length),
      },
      a_hit_given_c_fail_to_pass: {
        hits: hits(provenDecided),
        total: provenDecided.length,
        ...wilson(hits(provenDecided), provenDecided.length),
      },
    },
  };
};

/** Runs the colord check in fresh processes at the fix parent and the fix. */
const runFixture = (options, rows) => {
  const fixture = COLORD_FIXTURE;
  const row = rows.find((candidate) => candidate.manifest.name === fixture.project);
  const repo = row?.dir ?? join(options.workdir, "repos", fixture.project);
  ensureClone(fixture.url, repo);
  const ctx = projectContext(options, {
    dir: repo,
    manifest: { name: `${fixture.project}-fixture` },
  });
  const script = join(options.workdir, "colord-fixture.mjs");
  writeFileSync(
    script,
    [
      'import { pathToFileURL } from "node:url";',
      "const [root, a, b] = process.argv.slice(2);",
      "const { colord, extend } = await import(pathToFileURL(`${root}/src/index.ts`).href);",
      "const a11y = (await import(pathToFileURL(`${root}/src/plugins/a11y.ts`).href)).default;",
      "extend([a11y]);",
      "console.log(JSON.stringify({ ratios: [colord(a).contrast(b), colord(b).contrast(a)], readable: [colord(a).isReadable(b), colord(b).isReadable(a)] }));",
    ].join("\n"),
  );
  const revisions = {};
  try {
    for (const revision of [fixture.parent, fixture.fix]) {
      checkout(ctx.dir, revision);
      runLogged(
        join(ctx.logs, `setup-${revision}.log`),
        "npm",
        [
          "install",
          "--no-save",
          "--no-package-lock",
          "--omit=dev",
          "--ignore-scripts",
          "--no-audit",
          "--no-fund",
          "tsx@4.23.15",
        ],
        { cwd: ctx.dir, timeout: INSTALL_TIMEOUT_MS },
      );
      const runs = [];
      for (let index = 1; index <= options.runs; index += 1) {
        const result = runLogged(
          join(ctx.logs, `run-${revision}-${index}.log`),
          process.execPath,
          [
            "--import",
            join(ctx.dir, "node_modules/tsx/dist/esm/index.mjs"),
            script,
            ctx.dir,
            ...fixture.colors,
          ],
          { cwd: ctx.dir, timeout: TEST_TIMEOUT_MS },
        );
        runs.push(result.status === 0 ? JSON.parse(result.stdout.trim().split("\n").at(-1)) : null);
      }
      revisions[revision] = checkFixtureRuns(runs, fixture.expected[revision]);
    }
  } finally {
    releaseContext(ctx);
  }
  return {
    project: fixture.project,
    url: fixture.url,
    fix: fixture.fix,
    parent: fixture.parent,
    colors: fixture.colors,
    revisions,
    pass: Object.values(revisions).every((revision) => revision.pass),
  };
};

/**
 * Checks the runs of one revision: each run gives the same result, and the
 * ratios rounded to 2 places and the readable flags match the expected values.
 */
export const checkFixtureRuns = (runs, expected) => {
  const first = runs[0];
  const identical =
    first !== null && runs.every((run) => JSON.stringify(run) === JSON.stringify(first));
  const rounded = first?.ratios.map((ratio) => Math.round(ratio * 100) / 100) ?? null;
  const ratiosMatch =
    rounded !== null && JSON.stringify(rounded) === JSON.stringify(expected.ratios);
  const readableMatch =
    expected.readable === undefined ||
    (first !== null && JSON.stringify(first.readable) === JSON.stringify(expected.readable));
  return {
    runs: runs.length,
    identical,
    ratios: rounded,
    readable: first?.readable ?? null,
    pass: identical && ratiosMatch && readableMatch,
  };
};

const fallowVersion = (bin) =>
  spawnSync(bin, ["--version"], { encoding: "utf8" })
    .stdout.split("\n")[0]
    .replace(/^fallow\s+/u, "");

/**
 * Replaces the work directory and the home directory in the ledger text, so
 * that the error messages of failed runs do not publish local paths.
 */
export const redactPaths = (text, workdir, home) =>
  text.replaceAll(workdir, "<workdir>").replaceAll(home, "<home>");

/** Parses the command line. */
export const parseArgs = (argv) => {
  const [command = "select", ...rest] = argv;
  const options = {
    command,
    workdir: join(homedir(), ".cache", "fallow-mutation-signal"),
    projects: null,
    bin: "fallow",
    repeats: 3,
    repeatCommits: 10,
    runs: 3,
    out: null,
    timeBudget: "10m",
    fresh: false,
  };
  const flags = {
    "--workdir": (value) => ({ workdir: resolve(value) }),
    "--projects": (value) => ({ projects: value.split(",").filter(Boolean) }),
    "--bin": (value) => ({ bin: value }),
    "--repeats": (value) => ({ repeats: Number(value) }),
    "--repeat-commits": (value) => ({ repeatCommits: Number(value) }),
    "--runs": (value) => ({ runs: Number(value) }),
    "--out": (value) => ({ out: resolve(value) }),
    "--time-budget": (value) => ({ timeBudget: value }),
  };
  for (let index = 0; index < rest.length; index += 1) {
    if (rest[index] === "--fresh") {
      options.fresh = true;
      continue;
    }
    const parse = flags[rest[index]];
    if (parse === undefined || index + 1 >= rest.length)
      throw new Error(`invalid flag: ${rest[index]}`);
    Object.assign(options, parse(rest[index + 1]));
    index += 1;
  }
  return options;
};

/** The real path of `path`, or of its nearest existing ancestor joined with the rest. */
const realPath = (path) => {
  const absolute = resolve(path);
  if (existsSync(absolute)) return realpathSync(absolute);
  const parent = dirname(absolute);
  return parent === absolute ? absolute : join(realPath(parent), basename(absolute));
};

/**
 * True when `dir` is `repo` or below it, after symlinks resolve. A name such
 * as `..scratch` inside the repository is inside it.
 */
export const isInside = (repo, dir) => {
  const rel = relative(realPath(repo), realPath(dir));
  return !(rel === ".." || rel.startsWith(`..${sep}`) || isAbsolute(rel));
};

/** Fails when the work directory is inside the Fallow checkout. */
const assertOutsideRepo = (workdir) => {
  const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  if (isInside(repo, workdir)) {
    throw new Error(
      `--workdir must be outside ${repo}: an ancestor node_modules changes resolution`,
    );
  }
};

const selectAll = (options) => {
  const manifests = readManifests(options.workdir).filter(
    (manifest) => options.projects === null || options.projects.includes(manifest.name),
  );
  return manifests.map((manifest) => {
    try {
      return selectProject(options.workdir, manifest);
    } catch (error) {
      return { manifest, error: String(error.message ?? error).split("\n")[0] };
    }
  });
};

const selectionRow = (row) =>
  row.error
    ? { project: row.manifest.name, error: row.error }
    : {
        project: row.manifest.name,
        fix_with_test: row.fixWithTest,
        fix_without_test: row.fixWithoutTest,
        selected: row.selected.map((commit) => ({
          sha: commit.sha,
          subject: commit.subject,
          package: commit.pkg,
          runner: commit.runner,
        })),
      };

const measureAll = (options, rows) =>
  rows
    .filter((row) => !row.error)
    .map(
      (row) =>
        readSaved(options, resultPath(options, row.manifest.name)) ?? measureProject(options, row),
    );

const main = () => {
  const options = parseArgs(process.argv.slice(2));
  options.fallowVersion = fallowVersion(options.bin);
  assertOutsideRepo(options.workdir);
  mkdirSync(options.workdir, { recursive: true });
  const rows = selectAll(options);
  if (options.command === "select") {
    process.stdout.write(`${JSON.stringify(rows.map(selectionRow), null, 2)}\n`);
    return;
  }
  if (options.command === "fixture") {
    process.stdout.write(`${JSON.stringify(runFixture(options, rows), null, 2)}\n`);
    return;
  }
  if (options.command !== "measure") throw new Error(`unknown command: ${options.command}`);
  const results = measureAll(options, rows).map((result) => ({
    ...result,
    commits: result.commits.map(withVerdicts),
  }));
  const ledger = {
    schema_version: 1,
    issue: "https://github.com/fallow-rs/fallow/issues/5992",
    fallow_version: options.fallowVersion,
    measured_on: new Date().toISOString().slice(0, 10),
    oracles: ORACLES,
    selection: {
      until: SELECTION.until,
      subject: String(SELECTION.subject),
      max_per_project: SELECTION.maxPerProject,
      rule: "first-parent non-merge commits after the cutoff, oldest first, with fix, fixes, fixed or fixing as the first word of the subject, a changed source file and a changed test file",
    },
    errors: rows
      .filter((row) => row.error)
      .map((row) => ({ project: row.manifest.name, error: row.error })),
    summary: summarize(results),
    repeats: measureRepeats(options, rows, results),
    fixture: runFixture(options, rows),
    projects: results,
  };
  const text = redactPaths(`${JSON.stringify(ledger, null, 2)}\n`, options.workdir, homedir());
  if (options.out === null) process.stdout.write(text);
  else writeFileSync(options.out, text);
};

if (isDirectInvocation(import.meta.url)) {
  try {
    main();
  } catch (error) {
    process.stderr.write(`${error.stack ?? error}\n`);
    process.exitCode = 2;
  }
}
