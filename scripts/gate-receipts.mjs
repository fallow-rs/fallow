// Prints which gates passed for a commit, from the runs in the local gate log.
// A run counts only when it checked that commit with a clean tree.
// The script only reports: a missing receipt does not change the exit status.
// See docs/development/quality-gates.md#gate-receipts.

import { execFileSync } from "node:child_process";
import { parseArgs } from "node:util";

import { ledgerFolder, readLog, receiptsOf, requiredGates, summaryOf } from "./lib/gate-log.mjs";

const USAGE = `Usage: node scripts/gate-receipts.mjs [<commit>] [--markdown [--commands] | --json]

<commit> is HEAD when it is absent.
--markdown prints a table for a pull request or a report. It leaves out the
note of a skip and the commands of scripts/gate-run.sh, because they are free
text. --commands adds the commands. Read them before you publish the table.`;

const git = (...args) => execFileSync("git", args, { encoding: "utf8", stdio: "pipe" }).trim();

const resolveCommit = (name) => {
  try {
    return git("rev-parse", "--verify", "--quiet", "--end-of-options", `${name}^{commit}`);
  } catch (error) {
    throw new Error(`${name} is not a commit of this repository`, { cause: error });
  }
};

/** The skip flag without the note that a person added after it. */
const withoutNote = (receipt) =>
  receipt.verdict === "skipped" ? { ...receipt, reason: receipt.reason.split(": ")[0] } : receipt;

const detailOf = ({ exit, time, reason }) =>
  [reason, exit === null ? "" : `exit ${exit}`, time ?? ""].filter(Boolean).join(", ");

const summaryLine = ({ required, passed }) =>
  `${passed} of ${required} required gates passed on this commit.`;

const formatText = ({ commit, receipts, summary }) => {
  const width = Math.max(...receipts.map(({ gate }) => gate.length));
  const rows = receipts.map(
    (receipt) =>
      `  ${receipt.verdict.padEnd(10)}  ${receipt.gate.padEnd(width)}  ${detailOf(receipt)}`,
  );
  return [`Gate receipts for ${commit}`, "", ...rows, "", summaryLine(summary)].join("\n");
};

const cell = (text) => text.replaceAll("|", "\\|");

const formatMarkdown = ({ commit, receipts, summary }, commands) => {
  const shown = receipts.filter(({ required }) => required || commands).map(withoutNote);
  const rows = shown.map(
    (receipt) => `| \`${cell(receipt.gate)}\` | ${receipt.verdict} | ${cell(detailOf(receipt))} |`,
  );
  return [
    `Local gate receipts for ${commit}:`,
    "",
    "| Gate | Result | Detail |",
    "| --- | --- | --- |",
    ...rows,
    "",
    summaryLine(summary),
  ].join("\n");
};

const main = (argv) => {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      json: { type: "boolean", default: false },
      markdown: { type: "boolean", default: false },
      commands: { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false },
    },
  });
  if (values.help) return USAGE;
  if (positionals.length > 1) throw new Error("give one commit");
  if (values.json && values.markdown) throw new Error("--json and --markdown exclude each other");
  if (values.commands && !values.markdown) throw new Error("--commands needs --markdown");
  const commit = resolveCommit(positionals[0] ?? "HEAD");
  const required = requiredGates(git("show", `${commit}:hk.pkl`));
  const receipts = receiptsOf(readLog(ledgerFolder()), commit, required);
  const report = { commit, summary: summaryOf(receipts), receipts };
  if (values.json) return JSON.stringify(report, null, 2);
  return values.markdown ? formatMarkdown(report, values.commands) : formatText(report);
};

try {
  console.log(main(process.argv.slice(2)));
} catch (error) {
  console.error(`gate-receipts: ${error.message}`);
  process.exitCode = 1;
}
