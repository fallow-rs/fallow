// The source files that an API query uses as entry points.
//
// A caller can name the entry points. Without them, the entry points of a
// project are the targets of its nearest package.json and the
// `compilerOptions.paths` targets that map the package name.

import path from "node:path";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { packagePathTargets, projectPackage, wildcardPattern } from "./project-package.mjs";
import { projectSourceFiles, relativePath, sourceFileIdentity } from "./semantic-identity.mjs";

const packageTargets = (value, targets) => {
  if (typeof value === "string") {
    targets.add(value);
    return;
  }
  packageTargetChildren(value).forEach((entry) => packageTargets(entry, targets));
};

const packageTargetChildren = (value) => {
  if (Array.isArray(value)) return value;
  if (value === null || typeof value !== "object") return [];
  return Object.values(value);
};

const sourceCandidatesForTarget = (root, target) => {
  const normalized = target.replace(/^\.\//u, "");
  const extensionless = normalized.replace(/(?:\.d)?\.[cm]?[jt]sx?$/u, "");
  const withoutDist = extensionless.replace(/^dist\//u, "src/");
  return [normalized, extensionless, withoutDist]
    .flatMap((entry) => [entry, `${entry}.ts`, `${entry}.tsx`, `${entry}/index.ts`])
    .map((entry) => path.resolve(root, entry));
};

const ancestorRoots = (root, start) => {
  const normalizedRoot = path.resolve(root);
  const roots = [];
  let current = path.resolve(start);
  while (current === normalizedRoot || current.startsWith(`${normalizedRoot}${path.sep}`)) {
    roots.push(current);
    if (current === normalizedRoot) break;
    current = path.dirname(current);
  }
  return roots;
};

const sourceFileIndex = (project) =>
  new Map(
    projectSourceFiles(project).map((sourceFile) => [sourceFileIdentity(sourceFile), sourceFile]),
  );

const requestedEntryPoints = (requested, sourceFiles) =>
  requested
    .map((entry) => sourceFiles.get(canonicalFileIdentity(entry.absolutePath)))
    .filter(Boolean);

const packageEntryTargets = (packageJson) => {
  const targets = new Set();
  ["exports", "types", "typings", "module", "main"].forEach((field) =>
    packageTargets(packageJson[field], targets),
  );
  if (targets.size === 0) targets.add("src/index.ts");
  return targets;
};

const addEntry = (entries, sourceFile) => {
  if (sourceFile && !entries.includes(sourceFile)) entries.push(sourceFile);
};

const addWildcardEntries = (entries, sourceFiles, packageRoot, target) => {
  const pattern = wildcardPattern(target);
  for (const sourceFile of sourceFiles.values()) {
    if (pattern.test(relativePath(packageRoot, sourceFile.fileName))) {
      addEntry(entries, sourceFile);
    }
  }
};

const addDirectEntry = (entries, sourceFiles, packageRoot, target) => {
  const sourceFile = sourceCandidatesForTarget(packageRoot, target)
    .map((candidate) => sourceFiles.get(canonicalFileIdentity(candidate)))
    .find(Boolean);
  addEntry(entries, sourceFile);
};

const addPackageEntry = (entries, sourceFiles, packageRoot, target) => {
  if (target.includes("*")) {
    addWildcardEntries(entries, sourceFiles, packageRoot, target);
    return;
  }
  addDirectEntry(entries, sourceFiles, packageRoot, target);
};

const addPathEntry = (entries, sourceFiles, roots, target) => {
  roots.forEach((candidateRoot) =>
    sourceCandidatesForTarget(candidateRoot, target).forEach((candidate) =>
      addEntry(entries, sourceFiles.get(canonicalFileIdentity(candidate))),
    ),
  );
};

export const discoverEntryPoints = (root, project, requested) => {
  const sourceFiles = sourceFileIndex(project);
  if (requested.length > 0) return requestedEntryPoints(requested, sourceFiles);
  const packageInfo = projectPackage(root, project);
  const entries = [];
  packageEntryTargets(packageInfo.json).forEach((target) =>
    addPackageEntry(entries, sourceFiles, packageInfo.root, target),
  );
  const roots = ancestorRoots(root, packageInfo.root);
  packagePathTargets(project, packageInfo.json).forEach((target) =>
    addPathEntry(entries, sourceFiles, roots, target),
  );
  return entries;
};
