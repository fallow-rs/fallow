import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

import { ast, projectCompilerOptions, projectConfigFileName } from "./backend.mjs";
import { projectSourceFiles, relativePath } from "./semantic-identity.mjs";

const { isExportDeclaration, isImportDeclaration } = ast;

const MAX_SAMPLES = 5;
const URL_SCHEME = /^[a-zA-Z][a-zA-Z0-9+.-]*:/u;
const SCRIPT_EXTENSION = /\.(?:[cm]?[jt]sx?|d\.[cm]?ts)$/u;
const MODULE_EXTENSIONS = [".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs"];
const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

const isRegularFile = (filePath) => {
  try {
    return statSync(filePath).isFile();
  } catch {
    return false;
  }
};

const matchesTsconfigPaths = (specifier, paths) => {
  if (!paths || typeof paths !== "object") return false;
  for (const pattern of Object.keys(paths)) {
    const star = pattern.indexOf("*");
    if (star < 0) {
      if (specifier === pattern) return true;
    } else {
      const prefix = pattern.slice(0, star);
      const suffix = pattern.slice(star + 1);
      if (
        specifier.length >= prefix.length + suffix.length &&
        specifier.startsWith(prefix) &&
        specifier.endsWith(suffix)
      ) {
        return true;
      }
    }
  }
  return false;
};

const packageNameFromSpecifier = (specifier) => {
  if (
    specifier.startsWith(".") ||
    specifier.startsWith("/") ||
    specifier.startsWith("#") ||
    URL_SCHEME.test(specifier)
  ) {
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

const resolveRealOrLexical = (targetPath) => {
  try {
    return realpathSync(targetPath).replaceAll("\\", "/");
  } catch {
    return path.resolve(targetPath).replaceAll("\\", "/");
  }
};

const expandTsconfigPathTargets = (specifier, compilerOptions, configDir) => {
  const paths = compilerOptions?.paths;
  if (!paths || typeof paths !== "object") return [];
  const baseDir =
    typeof compilerOptions.pathsBasePath === "string"
      ? compilerOptions.pathsBasePath
      : typeof compilerOptions.baseUrl === "string"
        ? path.resolve(configDir, compilerOptions.baseUrl)
        : configDir;
  const targets = [];
  for (const [pattern, replacements] of Object.entries(paths)) {
    if (!Array.isArray(replacements)) continue;
    const star = pattern.indexOf("*");
    let wildcard = null;
    if (star < 0) {
      if (specifier !== pattern) continue;
    } else {
      const prefix = pattern.slice(0, star);
      const suffix = pattern.slice(star + 1);
      if (
        specifier.length < prefix.length + suffix.length ||
        !specifier.startsWith(prefix) ||
        !specifier.endsWith(suffix)
      ) {
        continue;
      }
      wildcard = specifier.slice(prefix.length, specifier.length - suffix.length);
    }
    for (const replacement of replacements) {
      if (typeof replacement !== "string") continue;
      const expanded =
        wildcard === null ? replacement : replacement.replaceAll("*", () => wildcard);
      const full = path.resolve(baseDir, expanded);
      targets.push(full.replaceAll("\\", "/"));
      const real = resolveRealOrLexical(full);
      if (real !== full.replaceAll("\\", "/")) targets.push(real);
    }
  }
  return targets;
};

const matchesPathPrefix = (file, prefix) =>
  file === prefix || file.startsWith(`${prefix}.`) || file.startsWith(`${prefix}/`);

const matchingEntries = (files, pkgName, specifier, sourceFileDir, pathTargets = []) => {
  if (!files || files.length === 0) return [];
  if (pathTargets.length > 0) {
    const byPath = files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return pathTargets.some((target) => matchesPathPrefix(normalized, target));
    });
    if (byPath.length > 0) return byPath;
  }
  if (pkgName) {
    const marker = `/node_modules/${pkgName}/`;
    return files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return normalized.includes(marker) || entry.name === pkgName;
    });
  }
  if (specifier.startsWith(".")) {
    const resolved = path.resolve(sourceFileDir, specifier).replaceAll("\\", "/");
    return files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return matchesPathPrefix(normalized, resolved);
    });
  }
  return [];
};

const classifyExistingRelativeTarget = (sourceDir, specifier) => {
  const exact = path.resolve(sourceDir, specifier);
  if (isRegularFile(exact)) {
    return SCRIPT_EXTENSION.test(exact) ? "not-a-module" : "no-declarations";
  }
  const stem = exact.replace(/\.[cm]?js$/u, "");
  for (const ext of MODULE_EXTENSIONS) {
    if (isRegularFile(`${exact}${ext}`) || (stem !== exact && isRegularFile(`${stem}${ext}`))) {
      return "not-a-module";
    }
    if (isRegularFile(path.join(exact, `index${ext}`))) {
      return "not-a-module";
    }
  }
  return "not-found";
};

const classifyUnresolvedSpecifier = (
  root,
  sourceFileName,
  specifier,
  compilerOptions,
  configDir,
  options,
) => {
  const sourceDir = path.dirname(sourceFileName);
  const pkgName = packageNameFromSpecifier(specifier);
  const pathTargets = expandTsconfigPathTargets(specifier, compilerOptions, configDir);
  const oversizedMatches = matchingEntries(
    options.oversizedFiles,
    pkgName,
    specifier,
    sourceDir,
    pathTargets,
  );
  if (oversizedMatches.length > 0) {
    return { cause: "too-large", oversizedMatches };
  }
  if (
    matchingEntries(options.refusedFiles, pkgName, specifier, sourceDir, pathTargets).length > 0
  ) {
    return { cause: "out-of-scope", oversizedMatches: [] };
  }
  if (specifier.startsWith(".") || specifier.startsWith("/")) {
    return {
      cause: classifyExistingRelativeTarget(sourceDir, specifier),
      oversizedMatches: [],
    };
  }
  if (URL_SCHEME.test(specifier)) {
    return { cause: "virtual-module", oversizedMatches: [] };
  }
  if (specifier.startsWith("#") || matchesTsconfigPaths(specifier, compilerOptions?.paths)) {
    return { cause: "not-found", oversizedMatches: [] };
  }
  if (!pkgName) {
    return { cause: "not-found", oversizedMatches: [] };
  }

  const installedDir = findInstalledPackageDir(sourceDir, root, pkgName);
  if (!installedDir) {
    return { cause: "not-installed", oversizedMatches: [] };
  }
  const pkgJson = readJsonQuiet(path.join(installedDir, "package.json"));
  if (pkgJson) {
    const typeTargets = declaredTypeTargets(pkgJson);
    if (typeTargets.length > 0) {
      const hasMissingTarget = typeTargets.some(
        (target) => !existsSync(path.resolve(installedDir, target)),
      );
      if (hasMissingTarget) return { cause: "not-built", oversizedMatches: [] };
    }
  }
  return { cause: "no-declarations", oversizedMatches: [] };
};

const hasImportOrExportBinding = (node) => {
  if (isImportDeclaration(node)) {
    // Side-effect imports (`import "pkg"`) do not introduce type/value bindings.
    return node.importClause !== undefined;
  }
  return isExportDeclaration(node);
};

/**
 * Collect unresolved module requests across project-local source files,
 * along with the oversized files actually requested by this project and the
 * pre-cap reportable specifiers for warnings.
 */
export const collectProjectUnresolvedRequests = (root, project, options = {}) => {
  const candidates = [];
  for (const sourceFile of projectSourceFiles(project)) {
    if (sourceFile.isDeclarationFile) continue;
    const relFile = relativePath(root, sourceFile.fileName);
    for (const statement of sourceFile.statements ?? []) {
      if (!hasImportOrExportBinding(statement)) continue;
      const specifierNode = statement.moduleSpecifier;
      if (!specifierNode || typeof specifierNode.text !== "string") continue;
      const specifier = specifierNode.text;
      if (specifier.length === 0) continue;
      candidates.push({ relFile, fileName: sourceFile.fileName, specifier, specifierNode });
    }
  }

  if (candidates.length === 0) {
    return { unresolvedRequests: null, matchedOversized: [], warningSpecifiers: [] };
  }

  const symbols = project.checker.getSymbolAtLocation(candidates.map((item) => item.specifierNode));
  const compilerOptions = projectCompilerOptions(project);
  const cfgFile = projectConfigFileName(project);
  const configDir = cfgFile ? path.dirname(cfgFile) : path.resolve(root);
  const unresolved = [];
  const seen = new Set();
  const matchedOversizedByFile = new Map();
  const warningSpecifiersSet = new Set();

  for (let index = 0; index < candidates.length; index += 1) {
    if (symbols[index] !== undefined) continue;
    const { relFile, fileName, specifier } = candidates[index];
    const key = `${relFile}\0${specifier}`;
    if (seen.has(key)) continue;
    seen.add(key);

    const { cause, oversizedMatches } = classifyUnresolvedSpecifier(
      root,
      fileName,
      specifier,
      compilerOptions,
      configDir,
      options,
    );
    for (const entry of oversizedMatches) {
      matchedOversizedByFile.set(entry.file, entry);
    }
    if (cause !== "out-of-scope") {
      warningSpecifiersSet.add(specifier);
    }
    unresolved.push({ file: relFile, specifier, cause });
  }

  if (unresolved.length === 0) {
    return { unresolvedRequests: null, matchedOversized: [], warningSpecifiers: [] };
  }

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
    unresolvedRequests: {
      count: unresolved.length,
      causes,
      samples: unresolved.slice(0, MAX_SAMPLES),
    },
    matchedOversized: [...matchedOversizedByFile.values()],
    warningSpecifiers: [...warningSpecifiersSet].toSorted(compareText),
  };
};

/**
 * Collect unresolved module requests across project-local source files.
 * Returns `null` when every non-side-effect import/re-export resolves.
 */
export const collectUnresolvedRequests = (root, project, options = {}) =>
  collectProjectUnresolvedRequests(root, project, options).unresolvedRequests;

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
    if (Array.isArray(state._unresolvedWarningSpecifiers)) {
      for (const specifier of state._unresolvedWarningSpecifiers) {
        specifiers.add(specifier);
      }
    } else {
      for (const sample of info.samples) {
        if (sample.cause !== "out-of-scope") {
          specifiers.add(sample.specifier);
        }
      }
    }
  }
  if (total === 0) return [];
  const sorted = [...specifiers].toSorted(compareText);
  const shown = sorted.slice(0, MAX_SAMPLES).join(", ");
  const extra = sorted.length > MAX_SAMPLES ? ` (+${sorted.length - MAX_SAMPLES} more)` : "";
  const detail = shown.length > 0 ? ` (${shown}${extra})` : "";
  return [
    `type-aware analysis found ${total} unresolved module request(s)${detail}; checker types for those imports are unavailable`,
  ];
};
