#!/usr/bin/env node
// Runs `cargo fallow size --staged --fail-on-growth` when a staged Rust file can
// fail it. The command measures every file of the workspace, which takes about
// 5 seconds, but its gate reads only the staged files. A file can fail only
// when it is over the limit and longer than its version in HEAD. The script
// leaves the verdict on such a file to cargo-fallow.
// hk.pkl calls this script. See docs/development/quality-gates.md#rust-files.

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import { countLines, gitReader, readObjects, stagedPaths } from "./lib/staged.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SIZE_CHECK = ["fallow", "size", "--staged", "--fail-on-growth", "--quiet"];
const LIMIT = /^\[workspace\.metadata\.fallow\.size\]$[^[]*?^max-file-lines = (\d+)$/mu;
// The test files that cargo-fallow does not check.
const TEST_FILE = /(?:^|\/)(?:tests?|snapshots|__snapshots__)\/|(?:^|\/)tests\.rs$|_tests?\.rs$/u;

/** The staged Rust files that are over the limit and longer than in HEAD. */
const grownFiles = (git, limit) => {
  const files = stagedPaths(git, ["--diff-filter=d"]).filter(
    (file) => /\.rs$/iu.test(file) && !TEST_FILE.test(file),
  );
  const linesAt = (ref, paths) =>
    readObjects(
      git,
      paths.map((file) => `${ref}:${file}`),
    ).map((bytes) => (bytes === null ? 0 : countLines(bytes)));
  const staged = linesAt("", files);
  const long = files
    .map((file, index) => ({ file, lines: staged[index] }))
    .filter(({ lines }) => lines > limit);
  const before = linesAt(
    "HEAD",
    long.map(({ file }) => file),
  );
  return long.filter(({ lines }, index) => lines > before[index]);
};

const main = () => {
  const limit = LIMIT.exec(readFileSync(path.join(ROOT, "Cargo.toml"), "utf8"))?.[1];
  // Without a known limit, only cargo-fallow can tell which file is too long.
  if (limit !== undefined && grownFiles(gitReader(ROOT), Number(limit)).length === 0) return 0;
  const options = { cwd: ROOT, stdio: "inherit" };
  const version = spawnSync("cargo", ["fallow", "--version"], { cwd: ROOT, stdio: "ignore" });
  if (version.status !== 0)
    return spawnSync("sh", ["scripts/hook-tool-hint.sh", "cargo-fallow"], options).status ?? 1;
  return spawnSync("cargo", SIZE_CHECK, options).status ?? 1;
};

runCliMain(main);
