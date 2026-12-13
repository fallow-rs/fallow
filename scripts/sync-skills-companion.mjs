#!/usr/bin/env node
/**
 * Prepare one companion commit that publishes the released Fallow skills.
 *
 * The CI job "Public skills contract" compares `npm/fallow/skills` with the
 * companion repository `fallow-rs/fallow-skills`. When a change to the skill
 * lands on `main`, the companion needs a commit that:
 *
 * 1. copies the skill contract from a fallow commit on `origin/main` (the pin),
 * 2. raises the patch version in the four companion version fields,
 * 3. sets `commit` in `source-lock.json` to the pin,
 * 4. passes the checks of the companion.
 *
 * This script makes that commit. It does not push. The pin is HEAD, or the
 * commit that `--pin` names. The script reads the skill from the tree of the
 * pin, not from the working tree.
 *
 * Usage:
 *   node scripts/sync-skills-companion.mjs [--pin <sha>] [--message <text>] [--dry-run] [--no-gpg-sign]
 *   node scripts/sync-skills-companion.mjs --help
 *
 * `FALLOW_SKILLS_DIR` may point to the companion checkout, as for
 * `scripts/vendor-skills.mjs`.
 *
 * `--no-gpg-sign` is for `.github/workflows/skills-companion-sync.yml`. The CI
 * runner has no signing key, and the companion does not require signatures.
 */

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { devNull, tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { RELEASED_SKILLS_ROOT } from "./released-skills.mjs";
import {
  GIT_LOCATION_VARIABLES,
  companionSkillsRoot,
  diffTrees,
  releasedSkillPairs,
  runVendor,
} from "./vendor-skills.mjs";

const REPO_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const PREFIX = "sync-skills-companion";
const SKILLS_PATH = RELEASED_SKILLS_ROOT.join("/");
const SOURCE_LOCK = "source-lock.json";
const MAIN = "main";
const ORIGIN_MAIN = "refs/remotes/origin/main";
const SHORT_SHA_LENGTH = 12;
const OLD_VERSION_ARG = "<old version>";

const MARKETPLACE = ".claude-plugin/marketplace.json";
/** The plugin manifests that each companion has. Each holds one version field. */
const PLUGIN_MANIFESTS = [
  "fallow/.codex-plugin/plugin.json",
  "fallow/.claude-plugin/plugin.json",
  "fallow/.cursor-plugin/plugin.json",
];
/** The manifest of the Claude-only `fallow-mod` plugin. A companion before that plugin has none. */
const MOD_MANIFEST = "fallow-mod/.claude-plugin/plugin.json";

const readJson = (companion, path) => JSON.parse(readFileSync(join(companion, path), "utf8"));

/**
 * Each companion file that holds the plugin version, with its count of version fields. The
 * marketplace holds its own version and one version for each plugin that it lists.
 */
const versionFiles = (companion) => {
  const plugins = readJson(companion, MARKETPLACE).plugins;
  const manifests = existsSync(join(companion, MOD_MANIFEST))
    ? [...PLUGIN_MANIFESTS, MOD_MANIFEST]
    : PLUGIN_MANIFESTS;
  return [
    ...manifests.map((path) => ({ path, count: 1 })),
    { path: MARKETPLACE, count: 1 + (Array.isArray(plugins) ? plugins.length : 0) },
  ];
};

/**
 * The checks of the companion validate workflow that run locally without
 * network access. The workflow runs more steps, for example the plugin
 * validation, and its order differs. Each check runs in the companion
 * checkout with `FALLOW_SOURCE_DIR` set to a checkout of the pin. The first
 * failure stops the sync before the commit.
 */
const COMPANION_CHECKS = [
  ["node", "scripts/check-source-contract.mjs"],
  ["python3", "scripts/plugin_release.py", "newer-than", OLD_VERSION_ARG],
  ["python3", "scripts/validate_skill_frontmatter.py", "."],
  ["python3", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"],
  ["node", "--test", "scripts/*.test.mjs"],
];

/**
 * The modules that the companion checks import. A missing module fails a
 * check only after the sync staged its changes, so the sync tests them first.
 */
const CHECK_PREREQUISITES = [
  {
    command: ["python3", "-c", "import yaml"],
    fix: "install PyYAML (python3 -m pip install pyyaml). If pip refuses an externally managed Python, run python3 -m venv <dir>, then <dir>/bin/pip install pyyaml, and put <dir>/bin first on PATH",
  },
];

const USAGE = `Usage:
  node scripts/sync-skills-companion.mjs [--pin <sha>] [--message <text>] [--dry-run] [--no-gpg-sign]

Options:
  --pin <sha>       publish the skill of this commit on origin/main (default: HEAD)
  --message <text>  use this commit message in the companion
  --dry-run         do the checks, show the changes, and write nothing
  --no-gpg-sign     commit without a signature (the DCO sign-off stays)
  -h, --help        show this help`;

class UsageError extends Error {}

/** A failed precondition. The script stops and tells the maintainer what to do. */
class Refusal extends Error {}

const parseArgs = (argv) => {
  const options = { pin: undefined, message: undefined, dryRun: false, sign: true, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--pin" || arg === "--message") {
      const value = argv[index + 1];
      if (value === undefined || value.startsWith("-")) {
        throw new UsageError(`${arg} needs a value`);
      }
      options[arg.slice(2)] = value;
      index += 1;
    } else if (arg === "--dry-run") {
      options.dryRun = true;
    } else if (arg === "--no-gpg-sign") {
      options.sign = false;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      throw new UsageError(`unknown argument: ${arg}`);
    }
  }
  return options;
};

const cleanEnv = (env) => {
  const result = { ...env };
  for (const name of GIT_LOCATION_VARIABLES) {
    delete result[name];
  }
  return result;
};

const makeGit = (env) => {
  const git = (cwd, ...args) =>
    execFileSync("git", args, {
      cwd,
      env,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  git.succeeds = (cwd, ...args) =>
    spawnSync("git", args, { cwd, env, stdio: "ignore" }).status === 0;
  return git;
};

/**
 * Return the pull request numbers in commit subjects, in order, each once.
 *
 * @param {string[]} subjects
 * @returns {string[]}
 */
export const prNumbers = (subjects) => [
  ...new Set(subjects.flatMap((subject) => [...subject.matchAll(/\(#(\d+)\)/gu)].map((m) => m[1]))),
];

/**
 * @param {{ numbers: string[], pin: string }} input
 * @returns {string}
 */
export const commitMessage = ({ numbers, pin }) =>
  numbers.length > 0
    ? `docs: sync the Fallow skill from fallow (${numbers.map((n) => `#${n}`).join(", ")})`
    : `docs: sync the Fallow skill from fallow ${pin.slice(0, SHORT_SHA_LENGTH)}`;

const checkCompanion = (git, companion) => {
  if (!existsSync(join(companion, SOURCE_LOCK))) {
    throw new Refusal(
      `no companion checkout at ${companion}. Set FALLOW_SKILLS_DIR to the fallow-skills checkout.`,
    );
  }
  if (git(companion, "status", "--porcelain") !== "") {
    throw new Refusal(
      `${companion} has uncommitted changes. Commit or remove them, then run again.`,
    );
  }
  const branch = git.succeeds(companion, "symbolic-ref", "--quiet", "HEAD")
    ? git(companion, "symbolic-ref", "--short", "HEAD")
    : "";
  if (branch !== MAIN) {
    throw new Refusal(`${companion} is not on ${MAIN}. Run: git -C ${companion} switch ${MAIN}`);
  }
  git(companion, "fetch", "--quiet", "origin", MAIN);
  const head = git(companion, "rev-parse", "HEAD");
  const upstream = git(companion, "rev-parse", ORIGIN_MAIN);
  if (head === upstream) {
    return;
  }
  if (git.succeeds(companion, "merge-base", "--is-ancestor", head, upstream)) {
    throw new Refusal(
      `${companion} is behind origin/main. Run: git -C ${companion} pull --ff-only origin ${MAIN}`,
    );
  }
  throw new Refusal(
    `${companion} has commits that are not on origin/main. Push or remove them, then run again.`,
  );
};

const resolvePin = (git, repoRoot, requested) => {
  git(repoRoot, "fetch", "--quiet", "origin", MAIN);
  const ref = requested ?? "HEAD";
  if (!git.succeeds(repoRoot, "rev-parse", "--verify", "--quiet", `${ref}^{commit}`)) {
    throw new Refusal(`${ref} is not a commit in ${repoRoot}.`);
  }
  const pin = git(repoRoot, "rev-parse", "--verify", `${ref}^{commit}`);
  if (!git.succeeds(repoRoot, "merge-base", "--is-ancestor", pin, ORIGIN_MAIN)) {
    throw new Refusal(
      `${pin} is not on origin/main. The companion checks out the pin, so merge the change ` +
        "first, or name a commit on origin/main with --pin.",
    );
  }
  // A pin from --pin reads the committed tree, so local edits do not count.
  if (requested === undefined && git(repoRoot, "status", "--porcelain", "--", SKILLS_PATH) !== "") {
    throw new Refusal(
      `${SKILLS_PATH} has uncommitted changes. Commit or remove them, or name a commit with --pin.`,
    );
  }
  return pin;
};

/**
 * Check out the skills of the pin in a temp clone. The clone shares the
 * objects of the fallow repository, so it is fast and needs no network. Cone
 * mode also checks out `npm/fallow/package.json`, which pins the launchers.
 */
const checkoutPin = (git, repoRoot, pin) => {
  const dir = mkdtempSync(join(tmpdir(), `${PREFIX}-`));
  try {
    git(dir, "clone", "--quiet", "--shared", "--no-checkout", repoRoot, dir);
    git(dir, "sparse-checkout", "set", "--cone", SKILLS_PATH);
    git(dir, "-c", `core.hooksPath=${devNull}`, "checkout", "--quiet", "--detach", pin);
    return dir;
  } catch (caught) {
    rmSync(dir, { recursive: true, force: true });
    throw caught;
  }
};

const readVersion = (companion, files) => {
  const versions = files.flatMap(({ path }) => {
    const json = readJson(companion, path);
    if (path !== MARKETPLACE) return [json.version];
    const plugins = Array.isArray(json.plugins) ? json.plugins : [];
    return [json.metadata?.version, ...plugins.map((plugin) => plugin?.version)];
  });
  if (new Set(versions).size !== 1) {
    throw new Refusal(
      `the companion versions differ: ${versions.join(", ")}. Make them equal first.`,
    );
  }
  const match = /^(\d+)\.(\d+)\.(\d+)$/u.exec(versions[0] ?? "");
  if (match === null) {
    throw new Refusal(`the companion version ${String(versions[0])} is not MAJOR.MINOR.PATCH.`);
  }
  const [, major, minor, patch] = match;
  return { old: versions[0], next: `${major}.${minor}.${(Number(patch) + 1).toString()}` };
};

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");

const valuePattern = (key, value) =>
  new RegExp(`("${key}"\\s*:\\s*)"${escapeRegExp(value)}"`, "gu");

/** Refuse unless `file` holds `expected` copies of the `key` value `value`. */
const expectValueCount = (file, key, value, expected) => {
  const count = readFileSync(file, "utf8").match(valuePattern(key, value))?.length ?? 0;
  if (count !== expected) {
    throw new Refusal(
      `expected ${expected.toString()} "${key}" value(s) "${value}" in ${file}, found ${count.toString()}`,
    );
  }
};

/** Replace one JSON string value in place, so the file keeps its format. */
const replaceValue = (file, key, oldValue, newValue, expected) => {
  expectValueCount(file, key, oldValue, expected);
  const content = readFileSync(file, "utf8");
  const pattern = valuePattern(key, oldValue);
  const updated = content.replace(pattern, `$1"${newValue}"`);
  JSON.parse(updated);
  writeFileSync(file, updated);
};

const subjectsBetween = (git, repoRoot, from, to) => {
  try {
    return git(repoRoot, "log", "--format=%s", `${from}..${to}`, "--", SKILLS_PATH)
      .split("\n")
      .filter(Boolean)
      .toReversed();
  } catch {
    // The old pin may be missing from this clone. The message then names the new pin.
    return [];
  }
};

const checkPrerequisites = (env, skipChecks) => {
  if (skipChecks) {
    return;
  }
  for (const {
    command: [command, ...args],
    fix,
  } of CHECK_PREREQUISITES) {
    const result = spawnSync(command, args, { env, stdio: "ignore" });
    if (result.status !== 0) {
      throw new Refusal(
        `the companion checks need \`${[command, ...args].join(" ")}\` to pass. Fix: ${fix}.`,
      );
    }
  }
};

/**
 * The folders that the companion builds from its plugin. `claude-directory/`
 * holds the skills-only copy that the Claude plugin directory lists, and the
 * companion CI fails when it differs from the plugin. The sync rebuilds each
 * folder that exists after it writes the skills and the version.
 */
const COMPANION_BUILDS = [
  {
    path: "claude-directory",
    command: ["python3", "scripts/plugin_release.py", "directory-bundle"],
  },
];

/** Rebuilds each companion build folder that exists, and returns the folders to stage. */
export const runCompanionBuilds = (companion, env, log) =>
  COMPANION_BUILDS.filter(({ path }) => existsSync(join(companion, path))).map(
    ({ path, command }) => {
      const [program, ...args] = command;
      log(`${PREFIX}: build: ${command.join(" ")}`);
      const result = spawnSync(program, args, { cwd: companion, env, stdio: "inherit" });
      if (result.status !== 0) {
        throw new Refusal(
          `the companion build failed: ${command.join(" ")}. Fix the cause in ${companion}.`,
        );
      }
      return path;
    },
  );

const runChecks = (companion, source, oldVersion, env, log) => {
  for (const [command, ...args] of COMPANION_CHECKS) {
    const resolved = args.map((arg) => (arg === OLD_VERSION_ARG ? oldVersion : arg));
    const line = [command, ...resolved].join(" ");
    log(`${PREFIX}: check: ${line}`);
    const result = spawnSync(command === "node" ? process.execPath : command, resolved, {
      cwd: companion,
      env: { ...env, FALLOW_SOURCE_DIR: source },
      stdio: "inherit",
    });
    if (result.status !== 0) {
      throw new Refusal(
        `the companion check failed: ${line}. The sync changes stay staged in ${companion}. ` +
          `Fix the cause, or discard them with: git -C ${companion} reset --quiet ` +
          `&& git -C ${companion} checkout -- . && git -C ${companion} clean -fd -- fallow`,
      );
    }
  }
};

/**
 * The pin of `source-lock.json` when it is a descendant of `pin`. A sync to
 * such a pin would roll the companion back to an older skill, for example
 * when another sync published a later merge first.
 */
const newerPublishedPin = (git, repoRoot, companion, pin) => {
  let lock;
  try {
    lock = JSON.parse(readFileSync(join(companion, SOURCE_LOCK), "utf8"));
  } catch {
    throw new Refusal(`${companion}/${SOURCE_LOCK} is not valid JSON. Fix it, then run again.`);
  }
  const published = lock?.commit;
  if (typeof published !== "string" || published === pin) {
    return null;
  }
  // Without the published commit, the ancestry check below cannot tell an
  // older pin from a newer one, so the sync could roll the companion back.
  if (!git.succeeds(repoRoot, "rev-parse", "--verify", "--quiet", `${published}^{commit}`)) {
    throw new Refusal(
      `the published commit ${published} is not in ${repoRoot}. ` +
        `Run git -C ${repoRoot} fetch --unshallow origin, or fetch that commit, then run again.`,
    );
  }
  return git.succeeds(repoRoot, "merge-base", "--is-ancestor", pin, published) ? published : null;
};

const syncCompanion = ({ options, repoRoot, env, skipChecks, log, git }) => {
  const companion = companionSkillsRoot({ env, repoRoot });
  checkCompanion(git, companion);
  checkPrerequisites(env, skipChecks);
  const pin = resolvePin(git, repoRoot, options.pin);
  const newerPin = newerPublishedPin(git, repoRoot, companion, pin);
  if (newerPin !== null) {
    log(
      `${PREFIX}: nothing to sync. The companion already publishes a newer commit ` +
        `(${newerPin}), which contains ${pin}.`,
    );
    return 0;
  }
  const source = checkoutPin(git, repoRoot, pin);
  try {
    const pairs = releasedSkillPairs(source, companion);
    const drift = pairs.map((pair) => ({ ...pair, ...diffTrees(pair.canonical, pair.published) }));
    const changes = drift.flatMap(({ name, missing, extra, changed }) => [
      ...missing.map((path) => `  ${name}: add ${path}`),
      ...changed.map((path) => `  ${name}: update ${path}`),
      ...extra.map((path) => `  ${name}: remove ${path}`),
    ]);
    if (changes.length === 0) {
      log(`${PREFIX}: nothing to sync. The companion matches ${pin}.`);
      return 0;
    }
    const files = versionFiles(companion);
    const version = readVersion(companion, files);
    const lockFile = join(companion, SOURCE_LOCK);
    const oldPin = JSON.parse(readFileSync(lockFile, "utf8")).commit;
    const message =
      options.message ??
      commitMessage({ numbers: prNumbers(subjectsBetween(git, repoRoot, oldPin, pin)), pin });
    log(`${PREFIX}: changes from ${pin}:`);
    for (const line of changes) {
      log(line);
    }
    log(`${PREFIX}: version ${version.old} -> ${version.next}`);
    log(`${PREFIX}: source-lock commit ${oldPin} -> ${pin}`);
    log(`${PREFIX}: commit message: ${message}`);
    if (options.dryRun) {
      log(`${PREFIX}: dry run, wrote nothing.`);
      return 0;
    }

    // Check every value to replace before the first write, so a refusal
    // leaves the companion clean.
    for (const { path, count } of files) {
      expectValueCount(join(companion, path), "version", version.old, count);
    }
    expectValueCount(lockFile, "commit", oldPin, 1);

    for (const { canonical, published } of pairs) {
      runVendor(canonical, published);
    }
    for (const { path, count } of files) {
      replaceValue(join(companion, path), "version", version.old, version.next, count);
    }
    replaceValue(lockFile, "commit", oldPin, pin, 1);
    const builds = runCompanionBuilds(companion, env, log);

    // Stage before the checks: the private-data guard of the companion reads
    // `git ls-files`, so it does not see a new file that is still untracked.
    const paths = [
      ...pairs.map(({ published }) => relative(companion, published)),
      ...files.map(({ path }) => path),
      SOURCE_LOCK,
      ...builds,
    ];
    git(companion, "add", "-A", "--", ...paths);
    if (!skipChecks) {
      runChecks(companion, source, version.old, env, log);
    }
    git(companion, "commit", options.sign ? "-S" : "--no-gpg-sign", "-s", "--quiet", "-m", message);
    log(`${PREFIX}: committed ${git(companion, "rev-parse", "--short", "HEAD")} in ${companion}.`);
    // The companion main branch is protected, so the commit lands through a pull request.
    const branch = `docs/sync-fallow-${pin.slice(0, 9)}`;
    log("Publish it through a pull request:");
    log(`  git -C ${companion} push origin HEAD:refs/heads/${branch}`);
    // `gh pr create --fill` reads the local branch, and the push creates only the remote one.
    const title = shellQuote(git(companion, "log", "-1", "--format=%s"));
    const body = shellQuote(
      `Syncs the released Fallow skill from fallow-rs/fallow@${pin.slice(0, 9)}.`,
    );
    log(
      `  gh pr create --repo fallow-rs/fallow-skills --base ${MAIN} --head ${branch} --title ${title} --body ${body}`,
    );
    log(
      `After the merge: git -C ${companion} fetch origin && git -C ${companion} reset --hard ${ORIGIN_MAIN}`,
    );
    log(
      'Then run the failed "Public skills contract" job on fallow main again: wait until the CI run of the pin is complete, because GitHub refuses a job rerun while its run is in progress, then run gh run rerun <run-id> --failed.',
    );
    return 0;
  } finally {
    rmSync(source, { recursive: true, force: true });
  }
};

/** Quote `value` as one POSIX shell word. */
const shellQuote = (value) => `'${value.replaceAll("'", "'\\''")}'`;

/**
 * Run the sync. Return the exit code: 0 on success or when nothing changed,
 * 1 on a refusal, 2 on a usage error.
 *
 * @param {{
 *   argv?: string[],
 *   repoRoot?: string,
 *   env?: Record<string, string | undefined>,
 *   skipChecks?: boolean,
 *   log?: (line: string) => void,
 *   error?: (line: string) => void,
 * }} [input] `skipChecks` exists for the tests of this script only.
 * @returns {number}
 */
export const run = ({
  argv = process.argv.slice(2),
  repoRoot = REPO_ROOT,
  env = process.env,
  skipChecks = false,
  log = console.log,
  error = console.error,
} = {}) => {
  let options;
  try {
    options = parseArgs(argv);
  } catch (caught) {
    if (caught instanceof UsageError) {
      error(`${PREFIX}: ${caught.message}\n${USAGE}`);
      return 2;
    }
    throw caught;
  }
  if (options.help) {
    log(USAGE);
    return 0;
  }
  const gitEnv = cleanEnv(env);
  try {
    return syncCompanion({ options, repoRoot, env: gitEnv, skipChecks, log, git: makeGit(gitEnv) });
  } catch (caught) {
    if (caught instanceof Refusal) {
      error(`${PREFIX}: ${caught.message}`);
      return 1;
    }
    throw caught;
  }
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = run();
  } catch (caught) {
    console.error(`${PREFIX}: ${caught.message}`);
    process.exitCode = 2;
  }
}
