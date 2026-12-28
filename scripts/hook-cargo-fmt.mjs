#!/usr/bin/env node
// Checks the format of the staged Rust files. `cargo fmt --all` formats every
// file of the workspace, which takes about 10 seconds. This script gives only
// the staged files to rustfmt, and it reads the staged content. When a file
// that sets the format or the crates is staged, it also runs `cargo fmt --all`.
// The pre-push hook and CI always check the workspace.
// hk.pkl calls this script. See docs/development/quality-gates.md#staged-content.

import { spawn, spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { availableParallelism } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { gitReader, isRegularFile, readBlobs, readObjects, stagedChanges } from "./lib/staged.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const FULL_CHECK = ["fmt", "--all", "--", "--check"];
const FORMAT_CONFIG =
  /(?:^|\/)(?:Cargo\.toml|rust-toolchain(?:\.toml)?|\.?rustfmt\.toml)$|^\.cargo\/config(?:\.toml)?$/u;
const EDITION = /^\[workspace\.package\]$[^[]*?^edition\s*=\s*["'](\d{4})["']/mu;
const MAX_PROCESSES = 8;
const BOM = Buffer.from([0xef, 0xbb, 0xbf]);

/** The nearest folder of `file` that exists. rustfmt looks for its config there. */
const configFolder = (file) => {
  let folder = path.dirname(path.join(ROOT, file));
  while (!existsSync(folder)) folder = path.dirname(folder);
  return folder;
};

/** Runs rustfmt with `source` on stdin. Rejects when rustfmt cannot start. */
const rustfmt = (args, source, cwd) =>
  new Promise((resolve, reject) => {
    const child = spawn("rustfmt", args, { cwd });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (chunk) => stdout.push(chunk));
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    child.on("error", reject);
    // rustfmt can stop before it reads all of stdin. Its exit status tells why.
    child.stdin.on("error", () => {});
    child.on("close", (status) =>
      resolve({ status, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr) }),
    );
    child.stdin.end(source);
  });

/**
 * Returns the problem of one file as text, or null. `rustfmt --check` exits
 * with 0 for a bad format on stdin, so the script compares the output. rustfmt
 * keeps a byte order mark in a file, but not on stdin.
 */
const formatProblem = async (file, blob, edition) => {
  const source = blob.subarray(0, BOM.length).equals(BOM) ? blob.subarray(BOM.length) : blob;
  const args = ["--edition", edition];
  const folder = configFolder(file);
  const label = (text) => text.toString("utf8").replaceAll("<stdin>", file);
  const { status, stdout, stderr } = await rustfmt(args, source, folder);
  if (status !== 0) return `${file}: rustfmt failed\n${label(stderr)}`;
  if (stdout.equals(source)) return null;
  const diff = await rustfmt([...args, "--check"], source, folder);
  return `${file}: the format is not correct\n${label(diff.stdout)}`;
};

const checkFiles = async (files, sources, edition) => {
  const problems = [];
  let next = 0;
  const work = async () => {
    while (next < files.length) {
      const index = next;
      next += 1;
      problems[index] = await formatProblem(files[index], sources[index], edition);
    }
  };
  const count = Math.min(files.length, MAX_PROCESSES, availableParallelism());
  await Promise.all(Array.from({ length: count }, work));
  return problems.filter((problem) => problem !== null);
};

const checkWorkspace = () => {
  const result = spawnSync("cargo", FULL_CHECK, { cwd: ROOT, stdio: "inherit" });
  if (result.error) throw result.error;
  return result.status ?? 1;
};

const main = async () => {
  const git = gitReader(ROOT);
  const changes = stagedChanges(git);
  const files = changes.filter((change) => isRegularFile(change) && change.path.endsWith(".rs"));
  const edition = EDITION.exec(readBlobs(git, [":Cargo.toml"])[0])?.[1];
  if (edition === undefined || changes.some((change) => FORMAT_CONFIG.test(change.path))) {
    const status = checkWorkspace();
    if (status !== 0 || edition === undefined) return status;
  }
  const sources = readObjects(
    git,
    files.map(({ blob }) => blob),
  );
  const problems = await checkFiles(
    files.map((change) => change.path),
    sources,
    edition,
  );
  if (problems.length === 0) return 0;
  for (const problem of problems) console.error(problem);
  console.error("Run `cargo fmt --all`, and stage the result.");
  return 1;
};

try {
  process.exitCode = await main();
} catch (error) {
  console.error(`cargo-fmt: ${error.message}`);
  process.exitCode = 1;
}
