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

/** Parses the lines of the local log. A line that is cut or edited is left out. */
export const parseLog = (text) =>
  text
    .split("\n")
    .map((line) => line.split("\t"))
    .filter((fields) => fields.length === 6 && !Number.isNaN(Date.parse(fields[0])))
    .map(([time, gate, commit, result, worktree, reason]) => ({
      time,
      gate,
      commit,
      result,
      worktree,
      reason,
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
