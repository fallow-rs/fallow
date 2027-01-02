import { existsSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

import { ast, BACKEND, projectCompilerOptions, projectConfigFileName } from "./backend.mjs";
import { classifyInstalledPackage, resolvePackageSubpathTargets } from "./package-targets.mjs";
import {
  createScopeConfinementCheck,
  isWithin,
  mapToActiveBaseSnapshot,
  realOrResolved,
  resolvesInside,
} from "./read-scope.mjs";
import { isJavaScriptFile } from "./reference-names.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES, readRegularFile } from "./regular-file.mjs";
import { projectSourceFiles, relativePath } from "./semantic-identity.mjs";

const {
  isCallExpression,
  isExportDeclaration,
  isExternalModuleReference,
  isImportDeclaration,
  isImportEqualsDeclaration,
  isImportTypeNode,
  isLiteralTypeNode,
  isStringLiteralLikeNode,
} = ast;

const MAX_SAMPLES = 5;
const URL_SCHEME = /^[a-zA-Z][a-zA-Z0-9+.-]*:/u;
const SCRIPT_EXTENSION = /\.(?:[cm]?[jt]sx?|d\.[cm]?ts)$/u;
const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

export const isRegularFile = (filePath) => {
  try {
    return statSync(filePath, { throwIfNoEntry: false })?.isFile() === true;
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

export const packageNameFromSpecifier = (specifier) => {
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

/**
 * The JSON value of a file, or `null` when the file is missing, is not a
 * regular file, is too large or does not parse. With a `root`, a file outside
 * the read scope of that root also gives `null`.
 */
export const readJsonQuiet = (filePath, root = undefined) => {
  if (root !== undefined && !resolvesInside(root, filePath)) return null;
  try {
    return JSON.parse(readRegularFile(filePath, "utf8", MAX_CONFIG_DOCUMENT_BYTES));
  } catch {
    return null;
  }
};

/**
 * The directories from `fromDir` up to `root`, or no directory when `fromDir`
 * is outside `root`. The checker can name a file by its real path while `root`
 * is a link, so the real path of `root` is a bound too.
 */
const directoriesUpToRoot = (fromDir, root) => {
  const start = path.resolve(fromDir);
  const lexicalRoot = path.resolve(root);
  const bound = isWithin(lexicalRoot, start) ? lexicalRoot : realOrResolved(lexicalRoot);
  const dirs = [];
  for (let dir = start; isWithin(bound, dir); dir = path.dirname(dir)) {
    dirs.push(dir);
    if (dir === path.dirname(dir)) break;
  }
  return dirs;
};

/** The installed directory of a package for a file in `fromDir`, not above `root`. */
export const findInstalledPackageDir = (fromDir, root, pkgName) =>
  directoriesUpToRoot(fromDir, root)
    .map((dir) => path.join(dir, "node_modules", pkgName))
    .find((candidate) => existsSync(candidate)) ?? null;

export const resolveRealOrLexical = (targetPath) => {
  try {
    return mapToActiveBaseSnapshot(realpathSync(targetPath)).replaceAll("\\", "/");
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

// The TypeScript files that a JavaScript extension in a specifier can name.
const TYPESCRIPT_EXTENSIONS = new Map([
  [".js", [".ts", ".tsx", ".d.ts"]],
  [".jsx", [".tsx", ".d.ts"]],
  [".mjs", [".mts", ".d.mts"]],
  [".cjs", [".cts", ".d.cts"]],
]);

/** The extensions of a module file, in the order that a path without an extension tries. */
export const RESOLUTION_EXTENSIONS = [
  ".ts",
  ".tsx",
  ".mts",
  ".cts",
  ".d.ts",
  ".d.mts",
  ".d.cts",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
];

const matchesTarget = (file, target) => {
  if (file === target) return true;
  if (
    RESOLUTION_EXTENSIONS.some(
      (ext) => file === `${target}${ext}` || file === `${target}/index${ext}`,
    )
  ) {
    return true;
  }
  const extension = path.posix.extname(target);
  const stem = target.slice(0, target.length - extension.length);
  return (TYPESCRIPT_EXTENSIONS.get(extension) ?? []).some((ext) => file === `${stem}${ext}`);
};

const typesPackageName = (pkgName) =>
  `@types/${pkgName.startsWith("@") ? pkgName.slice(1).replace("/", "__") : pkgName}`;

const ancestorPackageDirs = (fromDir, root, pkgName) =>
  directoriesUpToRoot(fromDir, root).map((dir) => path.join(dir, "node_modules", pkgName));

const packageOversizedTargets = (
  root,
  sourceDir,
  pkgName,
  specifier,
  compilerOptions,
  readManifest,
) => {
  const subpath = `.${specifier.slice(pkgName.length)}`;
  const customConditions = compilerOptions?.customConditions ?? [];
  const installedDirs = [
    findInstalledPackageDir(sourceDir, root, pkgName),
    pkgName.startsWith("@types/")
      ? null
      : findInstalledPackageDir(sourceDir, root, typesPackageName(pkgName)),
  ].filter(Boolean);

  const targets = [];
  const pushTarget = (targetPath) => {
    const normalized = targetPath.replaceAll("\\", "/");
    targets.push(normalized);
    const real = resolveRealOrLexical(targetPath);
    if (real !== normalized) targets.push(real);
  };

  if (installedDirs.length > 0) {
    for (const installedDir of installedDirs) {
      const manifest = readManifest(path.join(installedDir, "package.json"));
      const dirs = [installedDir];
      const realDir = resolveRealOrLexical(installedDir);
      if (realDir !== installedDir.replaceAll("\\", "/")) dirs.push(realDir);
      for (const dir of dirs) {
        for (const target of resolvePackageSubpathTargets(dir, manifest, subpath, {
          compilerOptions,
          customConditions,
          readManifest,
          tsVersion: BACKEND.version,
        })) {
          pushTarget(target);
        }
      }
    }
    return targets;
  }

  const pkgNames = pkgName.startsWith("@types/") ? [pkgName] : [pkgName, typesPackageName(pkgName)];
  for (const name of pkgNames) {
    for (const candidateDir of ancestorPackageDirs(sourceDir, root, name)) {
      const target =
        subpath === "." ? path.join(candidateDir, "index") : path.resolve(candidateDir, subpath);
      pushTarget(target);
    }
  }
  return targets;
};

const matchingOversizedEntries = (
  files,
  root,
  pkgName,
  specifier,
  sourceFileDir,
  compilerOptions,
  readManifest,
  pathTargets = [],
) => {
  if (!files || files.length === 0) return [];
  if (pathTargets.length > 0) {
    const byPath = files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return pathTargets.some((target) => matchesTarget(normalized, target));
    });
    if (byPath.length > 0) return byPath;
  }
  if (pkgName) {
    const pkgTargets = packageOversizedTargets(
      root,
      sourceFileDir,
      pkgName,
      specifier,
      compilerOptions,
      readManifest,
    );
    return files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      const real = resolveRealOrLexical(entry.file ?? "");
      return pkgTargets.some(
        (target) => matchesTarget(normalized, target) || matchesTarget(real, target),
      );
    });
  }
  if (specifier.startsWith(".")) {
    const resolvedDir = path.resolve(sourceFileDir, specifier);
    const targets = [];
    const pushTarget = (targetPath) => {
      const normalized = targetPath.replaceAll("\\", "/");
      targets.push(normalized);
      const real = resolveRealOrLexical(targetPath);
      if (real !== normalized) targets.push(real);
    };
    pushTarget(resolvedDir);
    const dirManifest = readManifest(path.join(resolvedDir, "package.json"));
    if (dirManifest && typeof dirManifest === "object") {
      for (const target of resolvePackageSubpathTargets(resolvedDir, dirManifest, ".", {
        allowExports: false,
        compilerOptions,
        customConditions: compilerOptions?.customConditions ?? [],
        readManifest,
        tsVersion: BACKEND.version,
      })) {
        pushTarget(target);
      }
    }
    return files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      const real = resolveRealOrLexical(entry.file ?? "");
      return targets.some(
        (target) => matchesTarget(normalized, target) || matchesTarget(real, target),
      );
    });
  }
  return [];
};

const matchingEntries = (files, pkgName, specifier, sourceFileDir, pathTargets = []) => {
  if (!files || files.length === 0) return [];
  if (pathTargets.length > 0) {
    const byPath = files.filter((entry) => {
      const normalized = (entry.file ?? "").replaceAll("\\", "/");
      return pathTargets.some((target) => matchesTarget(normalized, target));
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
      return matchesTarget(normalized, resolved);
    });
  }
  return [];
};

const classifyExistingRelativeTarget = (sourceDir, specifier, isReadable) => {
  const isFile = (file) => isReadable(file) && isRegularFile(file);
  const exact = path.resolve(sourceDir, specifier);
  if (isFile(exact)) {
    return SCRIPT_EXTENSION.test(exact) ? "not-a-module" : "no-declarations";
  }
  const stem = exact.replace(/\.[cm]?js$/u, "");
  for (const ext of RESOLUTION_EXTENSIONS) {
    if (isFile(`${exact}${ext}`) || (stem !== exact && isFile(`${stem}${ext}`))) {
      return "not-a-module";
    }
    if (isFile(path.join(exact, `index${ext}`))) {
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
  { readManifest, isReadable },
) => {
  const sourceDir = path.dirname(sourceFileName);
  const pkgName = packageNameFromSpecifier(specifier);
  const pathTargets = expandTsconfigPathTargets(specifier, compilerOptions, configDir);
  const oversizedMatches = matchingOversizedEntries(
    options.oversizedFiles,
    root,
    pkgName,
    specifier,
    sourceDir,
    compilerOptions,
    readManifest,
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
      cause: classifyExistingRelativeTarget(sourceDir, specifier, isReadable),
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
  const cause = classifyInstalledPackage(
    installedDir,
    readManifest(path.join(installedDir, "package.json")),
    `.${specifier.slice(pkgName.length)}`,
    { customConditions: compilerOptions?.customConditions, isReadable },
  );
  return { cause, oversizedMatches: [] };
};

const hasImportOrExportBinding = (node) => {
  if (isImportDeclaration(node)) {
    // Side-effect imports (`import "pkg"`) do not introduce type/value bindings.
    return node.importClause !== undefined;
  }
  return isExportDeclaration(node);
};

// A file without `import` or `require` and a call parenthesis has no
// expression-level request, so the collection does not visit its nodes.
const EXPRESSION_REQUEST_KEYWORD = /\b(?:import|require)\b/u;

const expressionRequestSpecifier = (node, sourceFile) => {
  if (isImportTypeNode(node)) {
    return isLiteralTypeNode(node.argument) ? node.argument.literal : undefined;
  }
  if (isImportEqualsDeclaration(node)) {
    return isExternalModuleReference(node.moduleReference)
      ? node.moduleReference.expression
      : undefined;
  }
  // The checker gives `require("name")` a module symbol only in JavaScript.
  if (!isCallExpression(node)) return undefined;
  const callee = node.expression.getText(sourceFile);
  return callee === "import" || (callee === "require" && isJavaScriptFile(sourceFile))
    ? node.arguments[0]
    : undefined;
};

const expressionRequestSpecifiers = (sourceFile) => {
  if (!sourceFile.text.includes("(") || !EXPRESSION_REQUEST_KEYWORD.test(sourceFile.text)) {
    return [];
  }
  const specifiers = [];
  const visit = (node) => {
    const specifier = expressionRequestSpecifier(node, sourceFile);
    if (specifier) specifiers.push(specifier);
    node.forEachChild((child) => {
      visit(child);
      return undefined;
    });
  };
  visit(sourceFile);
  return specifiers;
};

const requestSpecifiers = (sourceFile) =>
  [
    ...(sourceFile.statements ?? [])
      .filter(hasImportOrExportBinding)
      .map((statement) => statement.moduleSpecifier),
    ...expressionRequestSpecifiers(sourceFile),
  ].filter((node) => node && isStringLiteralLikeNode(node) && node.text.length > 0);

/**
 * Collect unresolved module requests across project-local source files,
 * along with the oversized files actually requested by this project, the
 * pre-cap reportable specifiers for warnings, and `hidden`: each request with
 * the paths that it can name (see unresolved-uses.mjs).
 */
export const collectProjectUnresolvedRequests = (root, project, options = {}) => {
  const candidates = [];
  for (const sourceFile of projectSourceFiles(project)) {
    if (sourceFile.isDeclarationFile) continue;
    const relFile = relativePath(root, sourceFile.fileName);
    for (const specifierNode of requestSpecifiers(sourceFile)) {
      candidates.push({
        relFile,
        fileName: sourceFile.fileName,
        specifier: specifierNode.text,
        specifierNode,
      });
    }
  }

  if (candidates.length === 0) {
    return { unresolvedRequests: null, matchedOversized: [], warningSpecifiers: [], hidden: [] };
  }

  const symbols = project.checker.getSymbolAtLocation(candidates.map((item) => item.specifierNode));
  const compilerOptions = projectCompilerOptions(project);
  const cfgFile = projectConfigFileName(project);
  const configDir = cfgFile ? path.dirname(cfgFile) : path.resolve(root);
  const unresolved = [];
  const hidden = [];
  const seen = new Set();
  const matchedOversizedByFile = new Map();
  const warningSpecifiersSet = new Set();
  const manifestCache = new Map();
  // An installed package can be a link into a global package store, which only
  // the read scope of the checker can verify.
  const isReadable = options.readScope?.inScope ?? createScopeConfinementCheck(root);
  const readManifest = (manifestPath) => {
    if (!manifestCache.has(manifestPath)) {
      manifestCache.set(
        manifestPath,
        isReadable(manifestPath) ? readJsonQuiet(manifestPath) : null,
      );
    }
    return manifestCache.get(manifestPath);
  };

  for (let index = 0; index < candidates.length; index += 1) {
    if (symbols[index] != null) continue;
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
      { readManifest, isReadable },
    );
    for (const entry of oversizedMatches) {
      matchedOversizedByFile.set(entry.file, entry);
    }
    if (cause !== "out-of-scope") {
      warningSpecifiersSet.add(specifier);
    }
    unresolved.push({ file: relFile, specifier, cause });
    hidden.push({
      fileName,
      specifier,
      cause,
      pathTargets: expandTsconfigPathTargets(specifier, compilerOptions, configDir),
    });
  }

  if (unresolved.length === 0) {
    return { unresolvedRequests: null, matchedOversized: [], warningSpecifiers: [], hidden: [] };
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
    hidden,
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
