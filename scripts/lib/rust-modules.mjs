// Module structure helpers for the Rust source checks. They find the items
// and files that only a test build compiles, so that a check can skip them.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";

import { stripComments, stripLiterals } from "./rust-source.mjs";

const CRATE_ENTRY_ROOTS = new Set(["lib.rs", "main.rs", "build.rs"]);
const CFG_ATTRIBUTE = /#\[\s*cfg\s*\(([^\]]*)\)\s*\]/dg;
const TEST_ITEM =
  /^\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe)\s+)*(?:mod|fn|impl)\b/;
const MOD_DECLARATION = /((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;/g;
// Blanked literals cannot make a declaration, but a blanked comment can: the
// comment in `mod /* note */ name;` becomes spaces.
const MAYBE_MOD_DECLARATION = /\bmod(?:\s|\/[/*])/;
const PATH_ATTRIBUTE = /#\[\s*path\s*=\s*"([^"]+)"\s*\]/;

const splitArguments = (text) => {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < text.length; index += 1) {
    if (text[index] === "(") depth += 1;
    if (text[index] === ")") depth -= 1;
    if (text[index] === "," && depth === 0) {
      parts.push(text.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(text.slice(start));
  return parts.map((part) => part.trim()).filter(Boolean);
};

const CALL = /^(all|any|not)\s*\(([\s\S]*)\)$/;
const FEATURE_TESTING = /^feature\s*=\s*"testing"$/;

/**
 * Returns true when a `cfg(...)` predicate holds only in a test build, for
 * example `test`, `all(test, not(miri))` or `any(test, feature = "testing")`.
 * A `not(test)` item is production code. So is `any(test, feature = "x")` for
 * each other feature, because a release build can enable that feature.
 */
export const isTestPredicate = (predicate) => {
  const text = predicate.trim();
  if (text === "test") return true;
  const call = CALL.exec(text);
  if (!call) return false;
  const args = splitArguments(call[2]);
  if (call[1] === "all") return args.some(isTestPredicate);
  if (call[1] === "any") {
    return (
      args.some(isTestPredicate) &&
      args.every((arg) => isTestPredicate(arg) || FEATURE_TESTING.test(arg))
    );
  }
  return false;
};

/**
 * Returns the `[start, end)` offsets of each test-only `cfg` attribute. `code`
 * has comments and literals blanked, so an attribute in a string does not
 * count. `withoutComments` has the same offsets and keeps the feature names.
 */
const testCfgAttributes = (code, withoutComments) =>
  [...code.matchAll(CFG_ATTRIBUTE)]
    .filter((attribute) => isTestPredicate(withoutComments.slice(...attribute.indices[1])))
    .map((attribute) => attribute.indices[0]);

const closingBrace = (code, open) => {
  let depth = 0;
  const brace = /[{}]/g;
  brace.lastIndex = open;
  for (let match = brace.exec(code); match !== null; match = brace.exec(code)) {
    depth += match[0] === "{" ? 1 : -1;
    if (depth === 0) return match.index + 1;
  }
  return code.length;
};

/**
 * Returns the `[start, end)` offsets of each `#[cfg(test)]` module, function
 * or impl block. `code` is the result of `stripLiterals` for a source, and
 * `withoutComments` is the result of `stripComments` for the same source.
 */
export const testRegions = (code, withoutComments) => {
  const regions = [];
  for (const [start, after] of testCfgAttributes(code, withoutComments)) {
    if (!TEST_ITEM.test(code.slice(after, after + 300))) continue;
    const open = code.indexOf("{", after);
    const semicolon = code.indexOf(";", after);
    if (open === -1 || (semicolon !== -1 && semicolon < open)) continue;
    regions.push([start, closingBrace(code, open)]);
  }
  return regions;
};

/** True when `offset` is inside one of `regions`. */
export const inRegions = (regions, offset) =>
  regions.some(([start, end]) => offset >= start && offset < end);

/**
 * Returns the `mod name;` declarations of `source` as `{ name, path,
 * testOnly }`. `path` is the value of a `#[path = "..."]` attribute or null.
 * A declaration is test-only when its attributes have a test `cfg`, or when
 * it is inside a `#[cfg(test)]` item.
 */
export const moduleDeclarations = (source) => {
  if (!MAYBE_MOD_DECLARATION.test(source)) return [];
  const code = stripLiterals(source);
  const withoutComments = stripComments(source);
  const regions = testRegions(code, withoutComments);
  return [...code.matchAll(MOD_DECLARATION)].map((match) => {
    const range = [match.index, match.index + match[1].length];
    const attributes = withoutComments.slice(...range);
    return {
      name: match[2],
      path: PATH_ATTRIBUTE.exec(attributes)?.[1] ?? null,
      testOnly:
        testCfgAttributes(match[1], attributes).length > 0 || inRegions(regions, match.index),
    };
  });
};

/** True for a file that Cargo compiles without a `mod` declaration. */
const isCrateEntryRoot = (relative) =>
  CRATE_ENTRY_ROOTS.has(path.posix.basename(relative)) ||
  path.posix.basename(path.posix.dirname(relative)) === "bin" ||
  relative.startsWith("fuzz/fuzz_targets/");

/** True for a file whose child modules are in the folder of the file. */
const isModuleRoot = (relative) =>
  isCrateEntryRoot(relative) || path.posix.basename(relative) === "mod.rs";

/** Returns the files that a declaration in `relative` can name. */
const childCandidates = (relative, declaration) => {
  const folder = path.posix.dirname(relative);
  if (declaration.path) return [path.posix.normalize(`${folder}/${declaration.path}`)];
  const base = isModuleRoot(relative)
    ? folder
    : `${folder}/${path.posix.basename(relative, ".rs")}`;
  return [`${base}/${declaration.name}.rs`, `${base}/${declaration.name}/mod.rs`];
};

/**
 * Returns the set of files that only a test build compiles: each file that a
 * parent declares under a test `cfg`, and each file below such a file. A file
 * that a production declaration also reaches from a crate root is left out.
 */
export const testOnlyFiles = (sources) => {
  const children = childModules(sources);
  const testRoots = [...children.values()]
    .flat()
    .filter((entry) => entry.testOnly)
    .map((entry) => entry.child);
  const testFiles = reachableFiles(children, testRoots, () => true);
  const productionFiles = reachableFiles(
    children,
    [...sources.keys()].filter(isCrateEntryRoot),
    (entry) => !entry.testOnly,
  );
  for (const file of productionFiles) testFiles.delete(file);
  return testFiles;
};

/** Maps each file to the files that its `mod name;` declarations name. */
const childModules = (sources) => {
  const children = new Map();
  for (const [relative, source] of sources) {
    const entries = moduleDeclarations(source).flatMap((declaration) =>
      childCandidates(relative, declaration)
        .filter((child) => sources.has(child))
        .map((child) => ({ child, testOnly: declaration.testOnly })),
    );
    if (entries.length > 0) children.set(relative, entries);
  }
  return children;
};

/**
 * Returns the files in `roots` and every file below them in `children` that
 * the entries accepted by `follows` lead to.
 */
const reachableFiles = (children, roots, follows) => {
  const queue = [...roots];
  const reached = new Set();
  while (queue.length > 0) {
    const file = queue.pop();
    if (reached.has(file)) continue;
    reached.add(file);
    for (const entry of children.get(file) ?? []) {
      if (follows(entry)) queue.push(entry.child);
    }
  }
  return reached;
};

const SKIPPED_FOLDERS = new Set(["target", "node_modules", "tests", "benches", "fixtures"]);

const rustFiles = (root, folder) => {
  if (!existsSync(path.join(root, folder))) return [];
  const files = [];
  for (const entry of readdirSync(path.join(root, folder), { withFileTypes: true })) {
    const relative = `${folder}/${entry.name}`;
    if (entry.isDirectory()) {
      if (!SKIPPED_FOLDERS.has(entry.name)) files.push(...rustFiles(root, relative));
    } else if (entry.name.endsWith(".rs")) {
      files.push(relative);
    }
  }
  return files;
};

/**
 * Returns the production Rust sources below `folders` of `root` as a map from
 * the root-relative path to the content. Files in a `tests/`, `benches/` or
 * `fixtures/` folder, and files that only a test build compiles, are left
 * out.
 */
export const productionRustSources = (root, folders) => {
  const sources = new Map(
    folders
      .flatMap((folder) => rustFiles(root, folder))
      .map((relative) => [relative, readFileSync(path.join(root, relative), "utf8")]),
  );
  const testOnly = testOnlyFiles(sources);
  for (const relative of testOnly) sources.delete(relative);
  return sources;
};

/** The 1-based line of `offset` in `source`. */
export const lineOf = (source, offset) => source.slice(0, offset).split("\n").length;

/**
 * True when line `line` (1-based) holds `marker`, or when the line above is a
 * comment line that holds it.
 */
export const allowedByMarker = (lines, line, marker) => {
  const above = lines[line - 2]?.trim() ?? "";
  return lines[line - 1].includes(marker) || (above.startsWith("//") && above.includes(marker));
};
