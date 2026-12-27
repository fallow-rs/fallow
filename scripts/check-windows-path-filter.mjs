#!/usr/bin/env node
// A Rust file with Windows-specific code must start a Windows CI job, and the
// Windows Clippy step must lint its crate. The workflow policy test checks
// every file in CI. This check applies the same rules to the staged files, or
// to every file when ci.yml is staged, so a gap shows before the push. It
// reads the index, not the working tree.
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import {
  hasWindowsSpecificCode,
  manifestOf,
  matchesListedPath,
  packageName,
  windowsFilterPaths,
  windowsLintedPackages,
} from "./lib/windows-path-filter.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const CI_WORKFLOW = ".github/workflows/ci.yml";

const gitReader =
  (root) =>
  (args, input = "") =>
    execFileSync("git", args, { cwd: root, input, maxBuffer: 1 << 30 });

const pathList = (output) => output.toString("utf8").split("\0").filter(Boolean);

/** Returns the text of each object name in `names`, in order. */
const readBlobs = (git, names) => {
  if (names.length === 0) return [];
  const output = git(["cat-file", "--batch"], `${names.join("\n")}\n`);
  let offset = 0;
  return names.map((name) => {
    const headerEnd = output.indexOf(10, offset);
    const size = Number(output.subarray(offset, headerEnd).toString("utf8").split(" ")[2]);
    if (!Number.isInteger(size)) throw new Error(`git has no blob for ${name}`);
    const start = headerEnd + 1;
    offset = start + size + 1;
    return output.subarray(start, start + size).toString("utf8");
  });
};

const isCrateSource = (file) => file.startsWith("crates/") && file.endsWith(".rs");

/** Returns one message for each rule that the index of `root` breaks. */
export const findFilterGaps = (root) => {
  const git = gitReader(root);
  const [workflow] = readBlobs(git, [`:${CI_WORKFLOW}`]);
  const filterPaths = windowsFilterPaths(workflow);
  const staged = pathList(git(["diff", "--cached", "--name-only", "--diff-filter=d", "-z"]));
  // A staged workflow can remove a filter entry or a linted crate, which
  // affects files that the commit does not change.
  const candidates = staged.includes(CI_WORKFLOW)
    ? pathList(git(["ls-files", "-z", "--", "crates"]))
    : staged;
  const sources = candidates.filter(isCrateSource);
  const blobs = readBlobs(
    git,
    sources.map((file) => `:${file}`),
  );
  const windowsFiles = sources.filter((_, index) => hasWindowsSpecificCode(blobs[index]));

  const manifests = [...new Set(windowsFiles.map(manifestOf))];
  const packages = readBlobs(
    git,
    manifests.map((file) => `:${file}`),
  ).map(packageName);
  const linted = windowsLintedPackages(workflow);

  const entries = filterPaths.filter((entry) => !entry.endsWith("/**"));
  const tracked = new Set(pathList(git(["ls-files", "-z", "--", ...entries])));

  return [
    ...windowsFiles
      .filter((file) => !matchesListedPath(filterPaths, file))
      .map(
        (file) =>
          `${file} has Windows-specific code. Add - '${file}' to the windows-rust path filter in ${CI_WORKFLOW}.`,
      ),
    ...packages
      .filter((name) => !linted.has(name))
      .map(
        (name) =>
          `${name} has Windows-specific code. Add -p ${name} to the windows-clippy step in ${CI_WORKFLOW}.`,
      ),
    ...entries
      .filter((entry) => !tracked.has(entry))
      .map(
        (entry) =>
          `${entry} does not exist. Remove or rename its Windows path filter entry in ${CI_WORKFLOW}.`,
      ),
  ];
};

const main = () => {
  const gaps = findFilterGaps(ROOT);
  for (const gap of gaps) console.error(`windows-path-filter: ${gap}`);
  return gaps.length === 0 ? 0 : 1;
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runCliMain(main);
}
