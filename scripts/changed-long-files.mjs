#!/usr/bin/env node
// Prints each .mjs and .ts file that can fail the file-length gate: a changed
// file near or over the limit that has more lines than at the base commit. The
// gate config is also in the list when it changed. scripts/hook-file-length.sh
// skips `fallow audit` when the list is empty, because the audit then has no
// file to report. The limit is in scripts/fallow-file-length.json.
// See docs/development/quality-gates.md#javascript-and-typescript-files.
//
// Usage: node scripts/changed-long-files.mjs <base commit>

import { existsSync, readFileSync } from "node:fs";

import { runCliMain } from "./cli-main.mjs";
import { countLines, gitReader, pathList, readObjects } from "./lib/staged.mjs";

const GATE_CONFIG = "scripts/fallow-file-length.json";
const CONFIGS = [".fallowrc.json", GATE_CONFIG];

/** The one line limit of the gate config. Throws when it has more than one. */
const lineLimit = () => {
  const { thresholdOverrides } = JSON.parse(readFileSync(GATE_CONFIG, "utf8")).health;
  const limits = thresholdOverrides.map((entry) => entry.maxFileLines).filter((limit) => limit > 0);
  if (limits.length !== 1) throw new Error(`${GATE_CONFIG} has no single line limit`);
  return limits[0];
};

const main = () => {
  const [base] = process.argv.slice(2);
  const git = gitReader(process.cwd());
  const limit = lineLimit();
  // The audit reads the working tree, and untracked files count.
  const paths = ["--", "*.mjs", "*.ts", ...CONFIGS];
  const changed = [
    ...pathList(
      git(["diff", "--name-only", "--no-renames", "--no-ext-diff", "-z", base, ...paths]),
    ),
    ...pathList(git(["ls-files", "--others", "--exclude-standard", "-z", ...paths])),
  ];
  const configs = changed.filter((file) => CONFIGS.includes(file));
  // One line of margin covers another count of the last line.
  const long = changed
    .filter((file) => !CONFIGS.includes(file) && existsSync(file))
    .map((file) => ({ file, lines: countLines(readFileSync(file)) }))
    .filter(({ lines }) => lines >= limit);
  const before = readObjects(
    git,
    long.map(({ file }) => `${base}:${file}`),
  );
  const grown = long.filter(
    ({ lines }, index) => before[index] === null || lines > countLines(before[index]),
  );
  for (const file of [...configs, ...grown.map((entry) => entry.file)]) console.log(file);
  return 0;
};

runCliMain(main);
