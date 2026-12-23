#!/usr/bin/env node
// The cache of the plugin and script stage is correct only when it knows each
// file, folder and missing path that the stage read. So production code of the
// stage reads the file system through one module that records each call. This
// check fails on a direct call. Clippy `disallowed-methods` applies to a whole
// crate, and other parts of `fallow-core` may read directly, so a text check
// does it.
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import { parseOptions } from "./lib/options.mjs";
import {
  allowedByMarker,
  inRegions,
  lineOf,
  productionRustSources,
  testRegions,
} from "./lib/rust-modules.mjs";
import { stripLiterals } from "./lib/rust-source.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SCAN_FOLDERS = ["crates/core/src/plugins", "crates/core/src/scripts"];
const ALLOW_MARKER = "stage-reads: allow";
const PATH_METHODS =
  "is_file|is_dir|exists|try_exists|is_symlink|metadata|symlink_metadata|canonicalize|read_dir|read_link";

const READ_PATTERNS = [
  // `fs::read(..)`, `std::fs::metadata(..)`, `File::open(..)`.
  /\bfs\s*::\s*\w+\s*\(|\bFile\s*::\s*open\s*\(/g,
  // `path.is_file()`, and `Path::is_file` as a function value.
  new RegExp(String.raw`\.\s*(?:${PATH_METHODS})\s*\(\s*\)`, "g"),
  new RegExp(String.raw`\bPath(?:Buf)?\s*::\s*(?:${PATH_METHODS})\b`, "g"),
  /\bdunce\s*::\s*\w+\s*\(|\bcanonical_cache\s*::\s*\w+\s*\(|\bread_guard\s*::\s*\w+\s*\(/g,
  /\bWalkBuilder\s*::\s*new\s*\(|\bWalkDir\s*::\s*new\s*\(/g,
  // Loaders of `fallow-config` that read a file or a folder.
  /\bPackageJson\s*::\s*(?:load|read)\w*\s*\(/g,
  /\bfallow_config\s*::\s*(?:load|read|find|discover|expand|may_probe)\w*\s*\(/g,
];

/**
 * Returns each direct file system call in `source` as `{ line, text }`. A call
 * inside a comment, a string or a `#[cfg(test)]` item does not count. A line
 * with a `stage-reads: allow` comment on it, or below a comment line with the
 * marker, does not count.
 */
export const findStageReads = (source) => {
  const code = stripLiterals(source);
  const regions = testRegions(code);
  const lines = source.split("\n");
  return READ_PATTERNS.flatMap((pattern) => [...code.matchAll(pattern)])
    .filter((match) => !inRegions(regions, match.index))
    .toSorted((left, right) => left.index - right.index)
    .map((match) => ({
      line: lineOf(source, match.index),
      text: match[0].replaceAll(/\s+/g, ""),
    }))
    .filter(({ line }) => !allowedByMarker(lines, line, ALLOW_MARKER));
};

/** Returns each direct call in the stage below `root` as `file:line: text`. */
export const scanStage = (root) =>
  [...productionRustSources(root, SCAN_FOLDERS)].flatMap(([relative, source]) =>
    findStageReads(source).map(({ line, text }) => `${relative}:${line}: ${text}`),
  );

export const main = (args = process.argv.slice(2)) => {
  const { root } = parseOptions(
    args,
    { "--root": { key: "root", type: "string" } },
    { root: ROOT },
  );
  const findings = scanStage(path.resolve(root));
  if (findings.length === 0) {
    console.log("stage read check passed");
    return 0;
  }
  for (const finding of findings) console.error(`stage-reads: ${finding}`);
  console.error(`${findings.length} direct file system calls in the plugin and script stage`);
  return 1;
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runCliMain(main);
}
