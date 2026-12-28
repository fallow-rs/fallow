#!/usr/bin/env node
// Runs `cargo fallow size --staged --fail-on-growth` when a staged Rust file can
// fail it. The command measures every file of the workspace, which takes about
// 5 seconds, but its gate reads only the staged files. A file can fail only
// when it is over the limit and longer than its version in HEAD. The script
// leaves the verdict on such a file to cargo-fallow.
// hk.pkl calls this script. See docs/development/quality-gates.md#rust-files.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import {
  countLines,
  gitReader,
  isRegularFile,
  readBlobs,
  readObjects,
  stagedChanges,
} from "./lib/staged.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SIZE_CHECK = ["fallow", "size", "--staged", "--fail-on-growth", "--quiet"];
const LIMIT = /^\[workspace\.metadata\.fallow\.size\]$[^[]*?^max-file-lines = (\d+)$/mu;
// The test files that cargo-fallow does not check.
const TEST_FILE = /(?:^|\/)(?:tests?|snapshots|__snapshots__)\/|(?:^|\/)tests\.rs$|_tests?\.rs$/u;

const lineCounts = (git, blobs) => readObjects(git, blobs).map(countLines);

/** True when a staged Rust file is over the limit and longer than in HEAD. */
const hasGrownFile = (git, limit) => {
  const files = stagedChanges(git).filter(
    (change) =>
      isRegularFile(change) && /\.rs$/iu.test(change.path) && !TEST_FILE.test(change.path),
  );
  const lines = lineCounts(
    git,
    files.map(({ blob }) => blob),
  );
  const long = files
    .map(({ oldBlob }, index) => ({ oldBlob, lines: lines[index] }))
    .filter((file) => file.lines > limit);
  const known = long.filter(({ oldBlob }) => oldBlob !== null);
  const before = lineCounts(
    git,
    known.map(({ oldBlob }) => oldBlob),
  );
  return known.length < long.length || known.some((file, index) => file.lines > before[index]);
};

const run = (command, args) => {
  const result = spawnSync(command, args, { cwd: ROOT, stdio: "inherit" });
  if (result.error) throw result.error;
  return result.status ?? 1;
};

const main = () => {
  const git = gitReader(ROOT);
  const limit = LIMIT.exec(readBlobs(git, [":Cargo.toml"])[0])?.[1];
  // Without a known limit, only cargo-fallow can tell which file is too long.
  if (limit !== undefined && !hasGrownFile(git, Number(limit))) return 0;
  const lookup = spawnSync("sh", ["-c", "command -v cargo-fallow"], { cwd: ROOT, stdio: "ignore" });
  if (lookup.error) throw lookup.error;
  return lookup.status === 0
    ? run("cargo", SIZE_CHECK)
    : run("sh", ["scripts/hook-tool-hint.sh", "cargo-fallow"]);
};

runCliMain(main);
