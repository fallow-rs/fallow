// Reuses the pass of a gate when all of its inputs are the same. A pass is one
// file per command in the git folder of the worktree. It holds a digest of the
// inputs, so a change of one input makes the pass unusable.
// See docs/development/quality-gates.md#reused-passes.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { constants, homedir, tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";

/** The refs that can be the base of a branch. The first one that exists counts. */
export const MAIN_REFS = ["origin/main", "upstream/main"];

const FORMAT = 1;
const SHORT_SHA = 12;

const TOOLS = [
  ["rustc", "-Vv"],
  ["cargo", "-Vv"],
  ["cargo", "fmt", "--version"],
  ["cargo", "clippy", "--version"],
  ["cargo", "fallow", "--version"],
];

// The variables that cargo, rustc, Clippy, a C compiler or cargo-fallow read.
const ENV_NAMES =
  /^(?:CARGO|RUST|CLIPPY|FALLOW|CC|CXX|CPP|CFLAGS|CXXFLAGS|AR|ARFLAGS|RANLIB|LD|LDFLAGS|SDKROOT|MACOSX_DEPLOYMENT_TARGET|PKG_CONFIG|HOST_|TARGET_)/u;

// These keys name files outside the repository, which the digest cannot see.
const OUTSIDE_CONFIG = /^\s*(?:include|paths)\b|^\s*\[+\s*["']?patch\b|^\s*patch\b/mu;

const TOOL_CONFIG = /^(?:\.?(?:rustfmt|clippy)\.toml|rust-toolchain(?:\.toml)?|Cargo\.toml)$/u;
// Ignored paths in a crate that no Rust gate reads. Any other one blocks a pass.
const UNREAD_IN_CRATE =
  /(?:^|\/)(?:\.DS_Store|[^/]+\.node|(?:\.fallow|node_modules|proptest-regressions|target)\/)$/u;

/** hk passes GIT_DIR and GIT_WORK_TREE to each step, and git must not read them here. */
const withoutGitVariables = (env) =>
  Object.fromEntries(Object.entries(env).filter(([name]) => !name.startsWith("GIT_")));

const output = (command, args, { root, env }) => {
  const result = spawnSync(command, args, {
    cwd: root,
    env: withoutGitVariables(env),
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
  if (result.status !== 0) throw new Error(`${command} ${args.join(" ")} failed`);
  return result.stdout;
};

const gitOutput = (context, ...args) => output("git", ["--no-optional-locks", ...args], context);

const commitOf = (context, name) => {
  try {
    return gitOutput(context, "rev-parse", "--verify", "--quiet", `${name}^{commit}`).trim();
  } catch {
    return null;
  }
};

/** The ref that a branch compares with, or null when the clone has none. */
export const mainRef = (context) =>
  MAIN_REFS.find((name) => commitOf(context, name) !== null) ?? null;

/** The commit that `cargo fallow check --base` compares with. */
const mergeBase = (context) => {
  const ref = mainRef(context);
  if (ref === null) throw new Error("the clone has no main ref");
  return gitOutput(context, "merge-base", "HEAD", ref).trim();
};

/** The Cargo config files of the root, its parent folders and the Cargo home. */
const cargoConfigs = ({ root, env }) => {
  const folders = [env.CARGO_HOME ?? join(env.HOME ?? homedir(), ".cargo")];
  for (let folder = root; ; folder = dirname(folder)) {
    folders.push(join(folder, ".cargo"));
    if (dirname(folder) === folder) break;
  }
  return folders
    .flatMap((folder) => [join(folder, "config.toml"), join(folder, "config")])
    .filter((path) => existsSync(path))
    .map((path) => {
      const text = readFileSync(path, "utf8");
      if (OUTSIDE_CONFIG.test(text)) throw new Error(`${path} names other files`);
      return [path, text];
    });
};

/**
 * Cargo, rustfmt and Clippy also read files that git ignores: a tool config, or
 * a source file in a crate, which Cargo can find as a target. The digest does
 * not hold these files. A folder that git ignores is one entry, with a slash.
 */
const assertNoIgnoredInput = (context) => {
  const list = ["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"];
  const hidden = gitOutput(context, ...list)
    .split("\0")
    .find(
      (path) =>
        TOOL_CONFIG.test(basename(path)) ||
        (path.startsWith("crates/") && !UNREAD_IN_CRATE.test(path)),
    );
  if (hidden !== undefined) throw new Error(`git ignores ${hidden}`);
};

const assertCleanTree = (context) => {
  const status = ["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"];
  if (gitOutput(context, ...status) !== "") throw new Error("the tree has other changes");
  // git status hides an edit in a file with one of these index flags.
  if (/^[^H]/mu.test(gitOutput(context, "ls-files", "-v")))
    throw new Error("a file has the assume-unchanged or skip-worktree flag");
};

/** The tree of HEAD. Throws when the working tree can differ from it. */
const checkedTree = (context) => {
  assertCleanTree(context);
  assertNoIgnoredInput(context);
  return gitOutput(context, "rev-parse", "--verify", "HEAD^{tree}").trim();
};

/**
 * The tree of HEAD and a digest of all inputs of `command`, or null when a pass
 * cannot be reused, for example because the tree has an uncommitted change.
 */
const gateInputs = (command, context) => {
  try {
    if (context.env.CLIPPY_CONF_DIR) return null;
    const tree = checkedTree(context);
    const inputs = {
      format: FORMAT,
      command,
      tree,
      base: mergeBase(context),
      tools: TOOLS.map(([tool, ...args]) => output(tool, args, context)),
      configs: cargoConfigs(context),
      env: Object.entries(context.env)
        .filter(([name]) => ENV_NAMES.test(name))
        .toSorted(([a], [b]) => (a < b ? -1 : 1)),
    };
    // The tool versions take time to read, and somebody can edit a file meanwhile.
    if (checkedTree(context) !== tree) return null;
    return { tree, digest: createHash("sha256").update(JSON.stringify(inputs)).digest("hex") };
  } catch {
    return null;
  }
};

const passFile = (command, context) => {
  const folder = gitOutput(context, "rev-parse", "--absolute-git-dir").trim();
  const name = createHash("sha256").update(JSON.stringify(command)).digest("hex");
  return join(folder, "gate-passes", `${name}.json`);
};

const readPass = (file) => {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch {
    return null;
  }
};

const writePass = (file, pass) => {
  mkdirSync(dirname(file), { recursive: true });
  const draft = `${file}.${process.pid}`;
  writeFileSync(draft, `${JSON.stringify(pass)}\n`);
  renameSync(draft, file);
};

/** True when a tracked file changed after `start`, also when its content is the same again. */
const touchedSince = (start, context) =>
  gitOutput(context, "ls-files", "-z")
    .split("\0")
    .filter(Boolean)
    .some((path) => lstatSync(join(context.root, path)).ctimeMs >= start);

const recordResult = (command, context, { start, before, status, checked }) => {
  const file = passFile(command, context);
  if (status !== 0) {
    rmSync(file, { force: true });
    return;
  }
  if (before === null || !checked || touchedSince(start, context)) return;
  if (gateInputs(command, context)?.digest !== before.digest) return;
  writePass(file, { ...before, time: new Date().toISOString() });
};

/**
 * Runs `command` and returns `{ status, checked }`. A script that cannot run its
 * check, for example without its tool, makes the folder GATE_NOT_RUN and exits
 * with 0. `checked` is then false. The step of hk gets the folder too.
 */
const runChecked = (command, context, run) => {
  const folder = mkdtempSync(join(tmpdir(), "fallow-gate-pass-"));
  const marker = join(folder, "not-run");
  try {
    const status = run(command, { ...context, env: { ...context.env, GATE_NOT_RUN: marker } });
    const checked = !existsSync(marker);
    const outer = context.env.GATE_NOT_RUN;
    if (!checked && outer) mkdirSync(outer, { recursive: true });
    return { status, checked };
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
};

/** The exit status of `command`. A signal gives the status that a shell gives. */
const runCommand = ([name, ...args], { root, env, stdin = "ignore" }) => {
  const result = spawnSync(name, args, { cwd: root, env, stdio: [stdin, "inherit", "inherit"] });
  if (result.error) {
    process.stderr.write(`${result.error.message}\n`);
    return result.error.code === "ENOENT" ? 127 : 1;
  }
  return result.signal === null ? result.status : 128 + constants.signals[result.signal];
};

/**
 * Runs `command` and returns `{ status, checked, pass }`. With `reuse`, a
 * recorded pass with the same inputs replaces the run, and `pass` is
 * `{ tree, time }`. `checked` is false when the command did not run its check.
 *
 * Records a pass only when the inputs were the same before and after the run,
 * and no tracked file changed in between. A failure removes the recorded pass.
 */
export const runGate = (command, context, { reuse, run = runCommand }) => {
  const start = Date.now();
  const before = gateInputs(command, context);
  if (reuse && before !== null) {
    const pass = readPass(passFile(command, context));
    if (pass?.digest === before.digest)
      return { status: 0, checked: true, pass: { tree: before.tree, time: pass.time } };
  }
  const { status, checked } = runChecked(command, context, run);
  try {
    recordResult(command, context, { start, before, status, checked });
  } catch {
    // A pass that cannot be written must not change the result of the gate.
  }
  return { status, checked, pass: null };
};

export const shortTree = (tree) => tree.slice(0, SHORT_SHA);
