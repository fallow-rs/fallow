#!/usr/bin/env node
// Runs a Rust step of the pre-push hook only when it can give a new result.
// The step does not run in these cases:
//   - no pushed commit changes a Rust input against the main branch;
//   - the same command passed before with exactly the same inputs.
// When the script cannot prove one of these cases, it runs the step.
// hk.pkl calls this script. See docs/development/quality-gates.md#hook-parity.
//
// Usage: node scripts/hook-rust-push.mjs <command> [<argument>...]
// Stdin holds the lines that git gives to a pre-push hook:
//   <local ref> <local sha> <remote ref> <remote sha>
// Without a line, for example in `hk run pre-push`, the step always runs.

import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { mainRef, runGate, shortTree } from "./lib/gate-pass.mjs";
import { rustInputMatcher } from "./lib/rust-inputs.mjs";

const SHA = "(?:[0-9a-f]{40}|[0-9a-f]{64})";
const PUSH_LINE = new RegExp(`^\\S+ (${SHA}) \\S+ ${SHA}$`, "u");
const NO_OBJECT = /^0+$/u;

/**
 * The SHAs that a push sends. A line that deletes a ref sends none. Throws on
 * a line with another layout.
 */
const pushedShas = (input) =>
  input
    .split("\n")
    .filter((line) => line !== "")
    .map((line) => {
      const sha = PUSH_LINE.exec(line)?.[1];
      if (sha === undefined) throw new Error("git gave a line with an unknown layout");
      return sha;
    })
    .filter((sha) => !NO_OBJECT.test(sha));

const gitIn = (root, env) => {
  // hk passes GIT_DIR and GIT_WORK_TREE to each step.
  const own = Object.fromEntries(Object.entries(env).filter(([name]) => !name.startsWith("GIT_")));
  return (...args) =>
    execFileSync("git", args, {
      cwd: root,
      env: own,
      encoding: "utf8",
      maxBuffer: 1 << 28,
      stdio: ["ignore", "pipe", "ignore"],
    });
};

/** True when `commit` changes a Rust input after its merge base with `ref`. */
const changesRustInput = (git, ref, commit) => {
  const base = git("merge-base", ref, commit).trim();
  const diff = git("diff-tree", "-r", "-z", "--name-only", "--no-renames", base, commit);
  const paths = diff.split("\0").filter(Boolean);
  if (paths.length === 0) return false;
  // The pushed commit holds the lists, because the working copy can differ from it.
  const isRustInput = rustInputMatcher({
    hkPkl: git("show", `${commit}:hk.pkl`),
    workflow: git("show", `${commit}:.github/workflows/ci.yml`),
  });
  return paths.some(isRustInput);
};

/** Runs a write for the ledger, which must not change the result of the step. */
const attempt = (write) => {
  try {
    write();
  } catch {
    // The ledger then has no reason for this step.
  }
};

/** Tells scripts/gate-log.sh why the step did not run its command. */
const leaveNote = (env, text, { notRun }) => {
  if (!env.GATE_NOT_RUN) return;
  if (notRun) attempt(() => mkdirSync(env.GATE_NOT_RUN));
  if (text !== null) attempt(() => writeFileSync(`${env.GATE_NOT_RUN}.note`, `${text}\n`));
};

/**
 * What the step must do for this push:
 *   - `skip`: the reason to skip the command, or null when it must run;
 *   - `onlyHead`: true when the push sends HEAD and no other commit.
 */
const planPush = (input, context) => {
  const unknown = { skip: null, onlyHead: false };
  if (input === "") return unknown;
  try {
    const git = gitIn(context.root, context.env);
    const shas = pushedShas(input);
    if (shas.length === 0) return { skip: "the push sends no commit", onlyHead: false };
    const commits = shas.map((sha) =>
      git("rev-parse", "--verify", "--quiet", `${sha}^{commit}`).trim(),
    );
    const head = git("rev-parse", "HEAD").trim();
    const onlyHead = commits.every((commit) => commit === head);
    const ref = mainRef(context);
    if (ref === null) throw new Error("the clone has no main ref to compare with");
    const needed = commits.some((commit) => changesRustInput(git, ref, commit));
    return { skip: needed ? null : `no Rust input changed against ${ref}`, onlyHead };
  } catch (error) {
    const [reason] = error.message.split("\n");
    process.stderr.write(`pre-push: ${reason}; running the check.\n`);
    return unknown;
  }
};

const main = (command, input, context) => {
  const text = command.join(" ");
  const { skip, onlyHead } = planPush(input, context);
  if (skip !== null) {
    process.stderr.write(`pre-push: ${skip}; skipping: ${text}\n`);
    // The ledger line names HEAD, so it gets the reason only for a push of HEAD.
    leaveNote(context.env, onlyHead ? skip : null, { notRun: true });
    return 0;
  }
  // A pass is about HEAD, so it says nothing about another pushed commit.
  const { status, pass } = runGate(command, context, { reuse: onlyHead });
  if (pass !== null) {
    const tree = shortTree(pass.tree);
    process.stderr.write(
      `pre-push: tree ${tree} passed at ${pass.time} with the same inputs; skipping: ${text}\n`,
    );
    leaveNote(context.env, `reused the pass of tree ${tree}`, { notRun: false });
  }
  return status;
};

/** The lines on stdin. Without a readable stdin, the push has no known lines. */
const readInput = () => {
  try {
    return readFileSync(0, "utf8");
  } catch {
    return "";
  }
};

// The script has no main guard: a guard that does not match would exit with 0,
// and the hook would then pass without a check.
const command = process.argv.slice(2);
if (command.length === 0) {
  console.error("usage: node scripts/hook-rust-push.mjs <command> [<argument>...]");
  process.exitCode = 2;
} else {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  process.exitCode = main(command, readInput(), { root, env: process.env });
}
