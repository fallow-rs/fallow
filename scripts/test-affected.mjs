#!/usr/bin/env node
// Runs the Rust tests that a change can affect, for a fast local loop.
//
// The script lists the files that differ from the merge base with
// `origin/main`: commits, the working tree and untracked files. When each
// file is in a workspace package, it tests those packages and each package
// that depends on them. A file outside the packages selects the whole
// workspace, because Rust tests read fixtures, docs, schemas and scripts
// from the repository root. The nextest `local` profile leaves out the
// slowest tests. CI runs the full suite on each pull request.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_BASE = "origin/main";
const MCP_BINARIES = ["fallow", "fallow-connect", "fallow-coverage"];
const TARGET_FLAGS = ["--lib", "--bins", "--tests", "--examples"];

export const USAGE = `Usage: npm run test:affected -- [options] [-- <nextest arguments>]

Runs the Rust tests of the workspace packages that a change can affect.

Options:
  --base <ref>  Compare with the merge base of this ref (default: ${DEFAULT_BASE})
  --all         Test the whole workspace
  --slow        Include the slow tests that the nextest local profile leaves out
  --dry-run     Print the selection and the command, and run nothing
  -h, --help    Print this help
`;

export const parseArgs = (argv) => {
  const options = { base: DEFAULT_BASE, all: false, slow: false, dryRun: false, help: false };
  const separator = argv.indexOf("--");
  const own = separator === -1 ? argv : argv.slice(0, separator);
  options.nextestArgs = separator === -1 ? [] : argv.slice(separator + 1);
  for (let index = 0; index < own.length; index += 1) {
    const arg = own[index];
    if (arg === "--base") {
      const value = own[index + 1];
      if (value === undefined || value.startsWith("-")) {
        throw new Error("--base needs a ref");
      }
      options.base = value;
      index += 1;
    } else if (arg === "--all") {
      options.all = true;
    } else if (arg === "--slow") {
      options.slow = true;
    } else if (arg === "--dry-run") {
      options.dryRun = true;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
};

/**
 * Read the workspace packages from `cargo metadata --no-deps` output.
 *
 * @returns {{ name: string, dir: string, deps: Set<string>, devDeps: Set<string> }[]}
 *   `dir` is relative to `root`, with `/` separators. `deps` holds the normal
 *   and build dependencies inside the workspace.
 */
export const workspacePackages = (metadata, root) => {
  const names = new Set(metadata.packages.map((pkg) => pkg.name));
  return metadata.packages.map((pkg) => {
    const internal = pkg.dependencies.filter((dep) => names.has(dep.name));
    return {
      name: pkg.name,
      dir: path.relative(root, path.dirname(pkg.manifest_path)).split(path.sep).join("/"),
      deps: new Set(internal.filter((dep) => dep.kind !== "dev").map((dep) => dep.name)),
      devDeps: new Set(internal.filter((dep) => dep.kind === "dev").map((dep) => dep.name)),
    };
  });
};

/** The package whose folder holds `file`, or null. The deepest folder wins. */
export const packageOfFile = (file, packages) => {
  let found = null;
  for (const pkg of packages) {
    if (file.startsWith(`${pkg.dir}/`) && (found === null || pkg.dir.length > found.dir.length)) {
      found = pkg;
    }
  }
  return found;
};

/**
 * The packages whose tests a change in `changed` can affect: the changed
 * packages, each package that depends on them through normal or build
 * dependencies, and each package with a dev-dependency on one of those.
 */
export const affectedPackages = (changed, packages) => {
  const dependents = new Map(packages.map((pkg) => [pkg.name, []]));
  for (const pkg of packages) {
    for (const dep of pkg.deps) dependents.get(dep).push(pkg.name);
  }
  const affected = new Set(changed);
  const queue = [...changed];
  while (queue.length > 0) {
    for (const next of dependents.get(queue.pop()) ?? []) {
      if (!affected.has(next)) {
        affected.add(next);
        queue.push(next);
      }
    }
  }
  for (const pkg of packages) {
    if ([...pkg.devDeps].some((dep) => affected.has(dep))) affected.add(pkg.name);
  }
  return affected;
};

/**
 * Decide what to test for the changed files.
 *
 * @returns {{ scope: "workspace", reason: string } | { scope: "packages", packages: string[] }}
 */
export const selectTests = (files, packages) => {
  if (files.length === 0) {
    return { scope: "workspace", reason: "no changed files" };
  }
  const changed = new Set();
  for (const file of files) {
    const pkg = packageOfFile(file, packages);
    if (pkg === null) {
      return { scope: "workspace", reason: `${file} is outside the workspace packages` };
    }
    changed.add(pkg.name);
  }
  return { scope: "packages", packages: [...affectedPackages(changed, packages)].toSorted() };
};

export const nextestArgs = (selection, { slow, extra }) => [
  "nextest",
  "run",
  "--profile",
  "local",
  ...(selection.scope === "workspace"
    ? ["--workspace"]
    : selection.packages.flatMap((name) => ["-p", name])),
  ...TARGET_FLAGS,
  "--no-tests=pass",
  ...(slow ? ["--ignore-default-filter"] : []),
  ...extra,
];

/**
 * The build that the MCP tests need. They start the CLI and both extension
 * executables, and a test run does not build executables of other packages.
 */
export const mcpBinaryArgs = (selection) =>
  selection.scope === "workspace" || selection.packages.includes("fallow-mcp")
    ? ["build", "--locked", "--workspace", ...MCP_BINARIES.flatMap((name) => ["--bin", name])]
    : null;

const run = (command, args) =>
  spawnSync(command, args, { cwd: ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });

const lines = (text) => text.split("\n").filter((line) => line !== "");

const changedFiles = (base) => {
  const mergeBase = run("git", ["merge-base", base, "HEAD"]);
  if (mergeBase.status !== 0) {
    throw new Error(`cannot find the merge base of ${base} and HEAD; pass --base or --all`);
  }
  const diff = run("git", ["diff", "--name-only", mergeBase.stdout.trim()]);
  const untracked = run("git", ["ls-files", "--others", "--exclude-standard"]);
  if (diff.status !== 0 || untracked.status !== 0) {
    throw new Error(`git failed: ${diff.stderr}${untracked.stderr}`);
  }
  return [...new Set([...lines(diff.stdout), ...lines(untracked.stdout)])].toSorted();
};

const readPackages = () => {
  const metadata = run("cargo", ["metadata", "--format-version", "1", "--no-deps"]);
  if (metadata.status !== 0) {
    throw new Error(`cargo metadata failed: ${metadata.stderr}`);
  }
  return workspacePackages(JSON.parse(metadata.stdout), ROOT);
};

const describe = (selection) =>
  selection.scope === "workspace"
    ? `the whole workspace (${selection.reason})`
    : `${selection.packages.length} packages: ${selection.packages.join(", ")}`;

const main = () => {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    process.stdout.write(USAGE);
    return 0;
  }
  const selection = options.all
    ? { scope: "workspace", reason: "--all" }
    : selectTests(changedFiles(options.base), readPackages());
  const args = nextestArgs(selection, { slow: options.slow, extra: options.nextestArgs });
  process.stderr.write(`test:affected: testing ${describe(selection)}\n`);
  if (!options.slow) {
    process.stderr.write(
      "test:affected: the slow tests stay out (see .config/nextest.toml); --slow includes them\n",
    );
  }
  for (const step of [mcpBinaryArgs(selection), args]) {
    if (step === null) continue;
    process.stderr.write(`test:affected: cargo ${step.join(" ")}\n`);
    if (options.dryRun) continue;
    const result = spawnSync("cargo", step, { cwd: ROOT, stdio: "inherit" });
    if (result.error !== undefined) {
      process.stderr.write(`${result.error.message}\n`);
      return 1;
    }
    if (result.status !== 0) return result.status ?? 1;
  }
  return 0;
};

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = main();
  } catch (error) {
    process.stderr.write(`test:affected: ${error instanceof Error ? error.message : error}\n`);
    process.exitCode = 2;
  }
}
