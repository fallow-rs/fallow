#!/usr/bin/env node
// Checks the format of the staged Rust files. `cargo fmt --all` formats every
// file of the workspace, which takes about 10 seconds. This script gives only
// the staged files to rustfmt, and it reads the staged content. When a file
// that sets the format or the crates is staged, it runs `cargo fmt --all`.
// The pre-push hook and CI always check the workspace.
// hk.pkl calls this script. See docs/development/quality-gates.md#staged-content.

import { spawn, spawnSync } from "node:child_process";
import { availableParallelism } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { gitReader, readBlobs, readObjects, stagedPaths } from "./lib/staged.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const FULL_CHECK = ["fmt", "--all", "--", "--check"];
const FORMAT_CONFIG =
  /(?:^|\/)(?:Cargo\.toml|rust-toolchain(?:\.toml)?|\.?rustfmt\.toml)$|^\.cargo\//u;
const EDITION = /^\[workspace\.package\]$[^[]*?^edition = "(\d{4})"$/mu;
const MAX_PROCESSES = 8;

/** Runs rustfmt with `source` on stdin. Rejects when rustfmt cannot start. */
const rustfmt = (args, source) =>
  new Promise((resolve, reject) => {
    const child = spawn("rustfmt", args, { cwd: ROOT });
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
 * with 0 for a bad format on stdin, so the script compares the output.
 */
const formatProblem = async (file, source, edition) => {
  const args = ["--edition", edition];
  const label = (text) => text.toString("utf8").replaceAll("<stdin>", file);
  const { status, stdout, stderr } = await rustfmt(args, source);
  if (status !== 0) return `${file}: rustfmt failed\n${label(stderr)}`;
  if (stdout.equals(source)) return null;
  const diff = await rustfmt([...args, "--check"], source);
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

const main = async () => {
  const git = gitReader(ROOT);
  if (stagedPaths(git).some((file) => FORMAT_CONFIG.test(file))) {
    const result = spawnSync("cargo", FULL_CHECK, { cwd: ROOT, stdio: "inherit" });
    if (result.error) throw result.error;
    return result.status ?? 1;
  }
  const files = stagedPaths(git, ["--diff-filter=ACM"]).filter((file) => file.endsWith(".rs"));
  if (files.length === 0) return 0;
  const [manifest] = readBlobs(git, [":Cargo.toml"]);
  const edition = EDITION.exec(manifest)?.[1];
  if (edition === undefined) throw new Error("Cargo.toml has no edition in [workspace.package]");
  const sources = readObjects(
    git,
    files.map((file) => `:${file}`),
  );
  const problems = await checkFiles(files, sources, edition);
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
