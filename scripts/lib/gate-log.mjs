// Reads the local gate log that scripts/gate-log.sh writes.
// See docs/development/quality-gates.md#local-half.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

/** The folder of the log and the CI cache. All worktrees of a clone share it. */
export const ledgerFolder = () => {
  const args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
  return join(execFileSync("git", args, { encoding: "utf8" }).trim(), "gate-ledger");
};

/**
 * Parses the lines of the local log. A line that is cut or edited is left out.
 * A line with 6 fields has no tree state and no exit status.
 */
export const parseLog = (text) =>
  text
    .split("\n")
    .map((line) => line.split("\t"))
    .filter((fields) => [6, 8].includes(fields.length) && !Number.isNaN(Date.parse(fields[0])))
    .map(([time, gate, commit, result, worktree, reason, tree = "", exit = ""]) => ({
      time,
      gate,
      commit,
      result,
      worktree,
      reason,
      tree,
      exit: exit === "" ? null : Number(exit),
    }));

/** All lines of the log in `folder`. A log that does not exist has no lines. */
export const readLog = (folder) => {
  try {
    return parseLog(readFileSync(join(folder, "log.tsv"), "utf8"));
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return [];
  }
};

const PRE_PUSH = "pre-push";
/** A command that scripts/gate-run.sh started. */
const COMMAND_GATE = /^run\//u;

/**
 * The gates that need a receipt: the pre-push steps of `hkPkl`, the text of
 * hk.pkl. Only these steps check a commit that exists, and a CI job repeats
 * each of them.
 */
export const requiredGates = (hkPkl) => {
  const block = new RegExp(`^ {2}\\["${PRE_PUSH}"\\] \\{$(.*?)^ {2}\\}$`, "msu").exec(hkPkl)?.[1];
  const steps = [...(block ?? "").matchAll(/^ {6}\["([^"]+)"\]/gmu)].map(([, step]) => step);
  if (steps.length === 0) throw new Error(`hk.pkl has no ${PRE_PUSH} steps in the known layout`);
  return steps.map((step) => `${PRE_PUSH}/${step}`);
};

const RUN_VERDICTS = { pass: "passed", fail: "failed", aborted: "not run" };

/** A run that checked the commit. A pass also needs its exit status as proof. */
const isReceipt = ({ tree, result, exit }) =>
  tree === "clean" && result in RUN_VERDICTS && (result !== "pass" || exit === 0);

const NOT_RUN_REASONS = {
  dirty: "the tree had uncommitted or untracked files",
  changed: "the commit or the tree changed during the run",
  staged: "the run checked staged content, not a commit",
};

const notRunReason = (line) => {
  if (line === undefined) return "no run for this commit";
  if (line.result === "not-run") return "the gate had no tool or nothing to check";
  if (line.result === "aborted") return "the run ended with the status of a signal";
  return NOT_RUN_REASONS[line.tree] ?? "the run has no tree state";
};

const verdictOf = (gate, lines) => {
  const skipsHook = (line) => line.gate === `${PRE_PUSH}/*` && line.result === "skip";
  const own = lines.filter(
    (line) => line.gate === gate || (gate.startsWith(`${PRE_PUSH}/`) && skipsHook(line)),
  );
  const run = own.findLast(isReceipt);
  if (run) {
    const verdict = RUN_VERDICTS[run.result];
    const reason = verdict === "not run" ? notRunReason(run) : run.reason;
    return { gate, verdict, exit: run.exit, time: run.time, reason };
  }
  const skip = own.findLast(({ result }) => result === "skip");
  const last = skip ?? own.at(-1);
  // scripts/hook-rust-push.mjs gives a reason only when the pushed commit has
  // nothing that the gate checks.
  if (last?.result === "not-run" && last.reason !== "" && last.tree === "clean")
    return { gate, verdict: "not needed", exit: last.exit, time: last.time, reason: last.reason };
  return {
    gate,
    verdict: skip ? "skipped" : "not run",
    exit: last?.exit ?? null,
    time: last?.time ?? null,
    reason: skip ? skip.reason : notRunReason(last),
  };
};

/**
 * The verdict of each gate for `commit`: `passed`, `failed`, `skipped`,
 * `not needed` or `not run`. The last run on the clean commit decides. A skip or a run on
 * another tree cannot cancel it. The result holds each gate of `required`, and
 * each command that scripts/gate-run.sh ran for the commit.
 */
export const receiptsOf = (lines, commit, required) => {
  const own = lines.filter((line) => line.commit === commit);
  const commands = own.map(({ gate }) => gate).filter((gate) => COMMAND_GATE.test(gate));
  return [...new Set([...required, ...commands])].map((gate) => ({
    ...verdictOf(gate, own),
    required: required.includes(gate),
  }));
};

/** The counts of the gates that need a receipt for this commit. */
export const summaryOf = (receipts) => {
  const required = receipts.filter(
    (receipt) => receipt.required && receipt.verdict !== "not needed",
  );
  const passed = required.filter(({ verdict }) => verdict === "passed");
  return { required: required.length, passed: passed.length };
};
