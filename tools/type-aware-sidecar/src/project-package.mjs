import { existsSync } from "node:fs";
import path from "node:path";

import { projectCompilerOptions, projectConfigFileName } from "./backend.mjs";
import { createScopeConfinementCheck } from "./read-scope.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES, readRegularFile } from "./regular-file.mjs";

const pathWithin = (root, candidate) =>
  candidate === root || candidate.startsWith(`${root}${path.sep}`);

const packageAt = (directory, isAllowed) => {
  const packageFile = path.join(directory, "package.json");
  // A manifest that links outside the read scope counts as one without content.
  if (!isAllowed(packageFile)) return { root: directory, json: {} };
  if (!existsSync(packageFile)) return undefined;
  try {
    const text = readRegularFile(packageFile, "utf8", MAX_CONFIG_DOCUMENT_BYTES);
    return { root: directory, json: JSON.parse(text) };
  } catch {
    return { root: directory, json: {} };
  }
};

/** The nearest package.json at or above the project config, inside `root`. */
export const projectPackage = (root, project) => {
  const normalizedRoot = path.resolve(root);
  const isAllowed = createScopeConfinementCheck(normalizedRoot);
  // The compiler gives the config path with `/` on Windows, while
  // `normalizedRoot` has the separators of the platform.
  let current = path.dirname(path.normalize(projectConfigFileName(project)));
  while (pathWithin(normalizedRoot, current)) {
    const found = packageAt(current, isAllowed);
    if (found) return found;
    if (current === normalizedRoot) break;
    current = path.dirname(current);
  }
  return { root: normalizedRoot, json: {} };
};

/** The `compilerOptions.paths` targets that map the package name. */
export const packagePathTargets = (project, packageJson) => {
  const packageName = packageJson.name;
  if (typeof packageName !== "string") return [];
  return projectCompilerOptions(project).paths?.[packageName] ?? [];
};

// JavaScript output suffixes of a build, as in the core rule.
const OUTPUT_SUFFIX = /(?:\.d\.[cm]?ts|\.[cm]?js|\.jsx)$/u;

/**
 * A regular expression for the source files of a wildcard package target.
 * Every `*` of a Node subpath pattern stands for the same substring, and that
 * substring can contain `/`: `./src/*.ts` matches `src/nested/deep.ts`. A
 * build output target with a `*` in its first path segment, such as `./*.js`,
 * keeps a capture of one path segment, so it does not make every test and
 * config file of the package an entry.
 */
export const wildcardPattern = (target) => {
  const relative = target.replace(/^\.\//u, "");
  const sourceTarget = relative
    .replace(/^dist\//u, "src/")
    .replace(/(?:\.d)?\.[cm]?[jt]sx?$/u, ".ts");
  const rootOutput = relative.split("/")[0].includes("*") && OUTPUT_SUFFIX.test(relative);
  const capture = rootOutput ? "([^/]+)" : "(.+)";
  const escaped = sourceTarget
    .split("*")
    .map((part) => part.replace(/[\\^$.*+?()[\]{}|]/gu, "\\$&"))
    .map((part, index) => (index === 0 ? part : `${index === 1 ? capture : "(?:\\1)"}${part}`))
    .join("");
  return new RegExp(`^${escaped}$`, "u");
};
