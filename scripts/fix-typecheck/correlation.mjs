import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative, resolve } from "node:path";

const SIDE_EFFECT_IMPORT = /(?:^|[;\n])\s*import\s*["']([^"']+)["']/g;
const FROM_CLAUSE_IMPORT = /(?:^|[;\n])\s*(?:import|export)\b[^;]*?\bfrom\s*["']([^"']+)["']/g;
const REEXPORT_FROM_CLAUSE = /(?:^|[;\n])\s*export\b[^;]*?\bfrom\s*["']([^"']+)["']/g;
const DYNAMIC_IMPORT_SPECIFIER = /\b(?:import|require)\s*\(\s*["']([^"']+)["']\s*\)/g;
const SINGLE_QUOTED = /'([^'\n]{1,120})'/g;
const DOUBLE_QUOTED = /"([^"\n]{1,120})"/g;

const SOURCE_EXTENSIONS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".d.ts"];
const JS_TO_TS_EXTENSIONS = {
  ".js": [".ts", ".tsx", ".d.ts", ".js"],
  ".jsx": [".tsx", ".jsx"],
  ".mjs": [".mts", ".d.mts", ".mjs"],
  ".cjs": [".cts", ".d.cts", ".cjs"],
};

const toPosix = (value) => value.replaceAll("\\", "/");

const isFile = (candidate) => {
  try {
    return existsSync(candidate) && statSync(candidate).isFile();
  } catch {
    return false;
  }
};

/**
 * Replaces JS/TS line and block comments with whitespace while preserving
 * string and template literals so commented-out imports are ignored.
 */
export const stripJsComments = (source) => {
  let out = "";
  let index = 0;
  while (index < source.length) {
    const ch = source[index];
    const next = source[index + 1];

    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      out += ch;
      index += 1;
      while (index < source.length) {
        const cur = source[index];
        out += cur;
        index += 1;
        if (cur === "\\" && index < source.length) {
          out += source[index];
          index += 1;
          continue;
        }
        if (cur === quote) {
          break;
        }
      }
      continue;
    }

    if (ch === "/" && next === "/") {
      index += 2;
      while (index < source.length && source[index] !== "\n") {
        index += 1;
      }
      continue;
    }

    if (ch === "/" && next === "*") {
      index += 2;
      while (index < source.length && !(source[index] === "*" && source[index + 1] === "/")) {
        out += source[index] === "\n" ? "\n" : " ";
        index += 1;
      }
      index += 2;
      continue;
    }

    out += ch;
    index += 1;
  }
  return out;
};

const collectPatternMatches = (source, patterns) => {
  const specifiers = new Set();
  for (const pattern of patterns) {
    pattern.lastIndex = 0;
    let match = pattern.exec(source);
    while (match) {
      if (match[1]) {
        specifiers.add(match[1]);
      }
      match = pattern.exec(source);
    }
  }
  return [...specifiers];
};

/** Extracts module specifiers from static imports, re-exports, and dynamic imports. */
export const extractImportSpecifiers = (source) =>
  collectPatternMatches(stripJsComments(source), [
    SIDE_EFFECT_IMPORT,
    FROM_CLAUSE_IMPORT,
    DYNAMIC_IMPORT_SPECIFIER,
  ]);

const extractReexportSpecifiers = (source) =>
  collectPatternMatches(stripJsComments(source), [REEXPORT_FROM_CLAUSE]);

const candidatePathsForSpecifier = (basePath) => {
  const ext = extname(basePath);
  const candidates = [];
  if (ext && Object.hasOwn(JS_TO_TS_EXTENSIONS, ext)) {
    const stem = basePath.slice(0, -ext.length);
    for (const replacement of JS_TO_TS_EXTENSIONS[ext]) {
      candidates.push(`${stem}${replacement}`);
    }
  }
  candidates.push(basePath);
  for (const suffix of SOURCE_EXTENSIONS) {
    candidates.push(`${basePath}${suffix}`);
  }
  for (const suffix of SOURCE_EXTENSIONS) {
    candidates.push(join(basePath, `index${suffix}`));
  }
  return candidates;
};

const resolveRelativeSpecifier = (projectRoot, fromAbsoluteFile, specifier) => {
  if (!specifier.startsWith(".")) {
    return null;
  }
  const basePath = resolve(dirname(fromAbsoluteFile), specifier);
  for (const candidate of candidatePathsForSpecifier(basePath)) {
    if (isFile(candidate)) {
      return toPosix(relative(projectRoot, candidate));
    }
  }
  return null;
};

const readSourceIfPresent = (absoluteFile) => {
  if (!isFile(absoluteFile)) {
    return null;
  }
  try {
    return readFileSync(absoluteFile, "utf8");
  } catch {
    return null;
  }
};

/**
 * Resolves relative imports from `relativeFile` inside `projectRoot` and
 * follows transitive relative re-export chains through barrel modules.
 */
export const resolveImportedFiles = (projectRoot, relativeFile) => {
  if (!relativeFile) {
    return new Set();
  }
  const startAbsolute = resolve(projectRoot, relativeFile);
  const startSource = readSourceIfPresent(startAbsolute);
  if (startSource === null) {
    return new Set();
  }

  const imported = new Set();
  const queue = [];

  for (const specifier of extractImportSpecifiers(startSource)) {
    const resolved = resolveRelativeSpecifier(projectRoot, startAbsolute, specifier);
    if (resolved && !imported.has(resolved)) {
      imported.add(resolved);
      queue.push(resolved);
    }
  }

  while (queue.length > 0) {
    const currentRel = queue.shift();
    const currentAbs = resolve(projectRoot, currentRel);
    const currentSource = readSourceIfPresent(currentAbs);
    if (currentSource === null) {
      continue;
    }
    for (const specifier of extractReexportSpecifiers(currentSource)) {
      const resolved = resolveRelativeSpecifier(projectRoot, currentAbs, specifier);
      if (resolved && !imported.has(resolved)) {
        imported.add(resolved);
        queue.push(resolved);
      }
    }
  }

  return imported;
};

/** Normalizes a raw `fallow fix` JSON entry into a compact edit record. */
export const normalizeFixEdit = (entry) => {
  const file = typeof entry.path === "string" ? entry.path : entry.file;
  const record = {
    type: typeof entry.type === "string" ? entry.type : "unknown",
    file: typeof file === "string" ? toPosix(file) : "",
  };
  if (typeof entry.line === "number") {
    record.line = entry.line;
  }
  if (typeof entry.name === "string") {
    record.name = entry.name;
  }
  if (typeof entry.parent === "string") {
    record.parent = entry.parent;
  }
  if (typeof entry.package === "string") {
    record.package = entry.package;
  }
  if (typeof entry.location === "string") {
    record.location = entry.location;
  }
  return record;
};

const extractQuotedTokens = (message) => {
  const tokens = new Set();
  for (const pattern of [SINGLE_QUOTED, DOUBLE_QUOTED]) {
    pattern.lastIndex = 0;
    let match = pattern.exec(message);
    while (match) {
      tokens.add(match[1]);
      match = pattern.exec(message);
    }
  }
  return tokens;
};

const editMentionsToken = (edit, tokens) => {
  if (tokens.size === 0) {
    return false;
  }
  if (edit.name && tokens.has(edit.name)) {
    return true;
  }
  if (edit.parent && tokens.has(edit.parent)) {
    return true;
  }
  if (edit.package && tokens.has(edit.package)) {
    return true;
  }
  return false;
};

/**
 * Finds applied edits related to a new diagnostic: edits in the same file,
 * edits in imported or transitively re-exported files, and edits touching a
 * symbol or package named in the diagnostic message.
 */
export const correlateNearbyEdits = (diagnostic, appliedEdits, projectRoot) => {
  const importedFiles = resolveImportedFiles(projectRoot, diagnostic.file);
  const messageTokens = extractQuotedTokens(diagnostic.message);
  const nearby = [];

  for (const edit of appliedEdits) {
    let relation = null;
    if (diagnostic.file && edit.file === diagnostic.file) {
      relation = "same_file";
    } else if (edit.file && importedFiles.has(edit.file)) {
      relation = "imported_file";
    } else if (editMentionsToken(edit, messageTokens)) {
      relation = "mentioned_symbol";
    }

    if (relation) {
      nearby.push({ ...edit, relation });
    }
  }

  return nearby;
};
