import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

import { ast } from "./backend.mjs";
import { projectSourceFiles, relativePath } from "./semantic-identity.mjs";

const { isExportDeclaration, isImportDeclaration } = ast;

const MAX_SAMPLES = 5;
const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

const packageNameFromSpecifier = (specifier) => {
  if (specifier.startsWith(".") || specifier.startsWith("/") || specifier.startsWith("node:")) {
    return null;
  }
  if (specifier.startsWith("@")) {
    const parts = specifier.split("/");
    return parts.length >= 2 ? `${parts[0]}/${parts[1]}` : null;
  }
  const slashIndex = specifier.indexOf("/");
  return slashIndex >= 0 ? specifier.slice(0, slashIndex) : specifier;
};

const readJsonQuiet = (filePath) => {
  try {
    return JSON.parse(readFileSync(filePath, "utf8"));
  } catch {
    return null;
  }
};

const declaredTypeTargets = (pkgJson) => {
  const targets = [];
  if (typeof pkgJson.types === "string") targets.push(pkgJson.types);
  if (typeof pkgJson.typings === "string") targets.push(pkgJson.typings);
  const visitExports = (value) => {
    if (!value || typeof value !== "object") return;
    if (typeof value.types === "string") targets.push(value.types);
    for (const child of Object.values(value)) {
      if (child && typeof child === "object") visitExports(child);
    }
  };
  visitExports(pkgJson.exports);
  return targets;
};

const findInstalledPackageDir = (fromDir, root, pkgName) => {
  const resolvedRoot = path.resolve(root);
  let dir = path.resolve(fromDir);
  while (true) {
    const candidate = path.join(dir, "node_modules", pkgName);
    if (existsSync(candidate)) return candidate;
    if (dir === resolvedRoot) return null;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
};

const matchesFileList = (files, pkgName, specifier, sourceFileDir) => {
  if (!files || files.length === 0) return false;
  if (pkgName) {
    const marker = `/node_modules/${pkgName}/`;
    return files.some((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return normalized.includes(marker) || entry.name === pkgName;
    });
  }
  if (specifier.startsWith(".")) {
    const resolved = path.resolve(sourceFileDir, specifier).replaceAll("\\", "/");
    return files.some((entry) => (entry.file ?? "").replaceAll("\\", "/").startsWith(resolved));
  }
  return false;
};

const classifyUnresolvedSpecifier = (root, sourceFileName, specifier, options) => {
  const sourceDir = path.dirname(sourceFileName);
  const pkgName = packageNameFromSpecifier(specifier);
  if (matchesFileList(options.oversizedFiles, pkgName, specifier, sourceDir)) {
    return "too-large";
  }
  if (matchesFileList(options.refusedFiles, pkgName, specifier, sourceDir)) {
    return "out-of-scope";
  }
  if (specifier.startsWith(".") || specifier.startsWith("/")) {
    return "not-found";
  }
  if (!pkgName) return "not-found";

  const installedDir = findInstalledPackageDir(sourceDir, root, pkgName);
  if (!installedDir) {
    return "not-installed";
  }
  const pkgJson = readJsonQuiet(path.join(installedDir, "package.json"));
  if (pkgJson) {
    const typeTargets = declaredTypeTargets(pkgJson);
    if (typeTargets.length > 0) {
      const hasMissingTarget = typeTargets.some(
        (target) => !existsSync(path.resolve(installedDir, target)),
      );
      if (hasMissingTarget) return "not-built";
    }
  }
  return "no-declarations";
};

const hasImportOrExportBinding = (node) => {
  if (isImportDeclaration(node)) {
    // Side-effect imports (`import "pkg"`) do not introduce type/value bindings.
    return node.importClause !== undefined;
  }
  return isExportDeclaration(node);
};

/**
 * Collect unresolved module requests across project-local source files.
 * Returns `null` when every non-side-effect import/re-export resolves.
 */
export const collectUnresolvedRequests = (root, project, options = {}) => {
  const checker = project.checker;
  const unresolved = [];
  const seen = new Set();

  for (const sourceFile of projectSourceFiles(project)) {
    if (sourceFile.isDeclarationFile) continue;
    const relFile = relativePath(root, sourceFile.fileName);
    for (const statement of sourceFile.statements ?? []) {
      if (!hasImportOrExportBinding(statement)) continue;
      const specifierNode = statement.moduleSpecifier;
      if (!specifierNode || typeof specifierNode.text !== "string") continue;
      const specifier = specifierNode.text;
      if (specifier.length === 0) continue;

      const moduleSymbol = checker.getSymbolAtLocation(specifierNode);
      if (moduleSymbol !== undefined) continue;

      const key = `${relFile}\0${specifier}`;
      if (seen.has(key)) continue;
      seen.add(key);

      const cause = classifyUnresolvedSpecifier(root, sourceFile.fileName, specifier, options);
      unresolved.push({ file: relFile, specifier, cause });
    }
  }

  if (unresolved.length === 0) return null;

  unresolved.sort(
    (left, right) =>
      compareText(left.file, right.file) ||
      compareText(left.specifier, right.specifier) ||
      compareText(left.cause, right.cause),
  );

  const causeCounts = new Map();
  for (const entry of unresolved) {
    causeCounts.set(entry.cause, (causeCounts.get(entry.cause) ?? 0) + 1);
  }
  const causes = Object.fromEntries(
    [...causeCounts.entries()].toSorted(([left], [right]) => compareText(left, right)),
  );

  return {
    count: unresolved.length,
    causes,
    samples: unresolved.slice(0, MAX_SAMPLES),
  };
};

/**
 * Format bounded warnings for projects with unresolved module requests.
 */
export const unresolvedRequestWarnings = (states) => {
  const specifiers = new Set();
  let total = 0;
  for (const state of states) {
    const info = state.unresolved_requests;
    if (!info || info.count === 0) continue;
    const outOfScopeCount = info.causes["out-of-scope"] ?? 0;
    const reportable = info.count - outOfScopeCount;
    if (reportable <= 0) continue;
    total += reportable;
    for (const sample of info.samples) {
      if (sample.cause !== "out-of-scope") {
        specifiers.add(sample.specifier);
      }
    }
  }
  if (total === 0) return [];
  const sorted = [...specifiers].toSorted(compareText);
  const shown = sorted.slice(0, MAX_SAMPLES).join(", ");
  const extra = sorted.length > MAX_SAMPLES ? ` (+${sorted.length - MAX_SAMPLES} more)` : "";
  return [
    `type-aware analysis found ${total} unresolved module request(s) (${shown}${extra}); checker types for those imports are unavailable`,
  ];
};
