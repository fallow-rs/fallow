import { readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { readConfigDocument } from "./project-state.mjs";
import { createRootConfinementCheck, isWithin, resolvesInside } from "./read-scope.mjs";

const MAX_AUTO_PROJECTS = 256;
export const MAX_EXPLICIT_LEAF_PROJECTS = 256;
export const MAX_EXPLICIT_TRAVERSAL_VISITS = 1_024;
const MAX_WALK_STEPS = 4_096;
const MAX_MANIFEST_BYTES = 2 * 1024 * 1024;
const MAX_PATTERNS = 512;
const MAX_PATTERN_LENGTH = 512;
const MAX_BRACE_EXPANSIONS = 32;

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));
const slash = (value) => value.split(path.sep).join("/");

const SKIP_DIRS = new Set([
  ".git",
  ".next",
  ".nuxt",
  ".output",
  ".svelte-kit",
  ".turbo",
  "build",
  "coverage",
  "dist",
  "node_modules",
  "target",
]);

const realOrResolved = (file) => {
  try {
    return realpathSync(file);
  } catch {
    return path.resolve(file);
  }
};

const statOrNull = (file) => {
  try {
    return statSync(file);
  } catch {
    return null;
  }
};

const isInsideRoot = (realRoot, candidate) => isWithin(realRoot, realOrResolved(candidate));

const isExistingFile = (file) => statOrNull(file)?.isFile() === true;

const isExistingDirectory = (dir) => statOrNull(dir)?.isDirectory() === true;

const readBoundedRootFile = (realRoot, filePath) => {
  if (!isInsideRoot(realRoot, filePath)) return null;
  const stats = statOrNull(filePath);
  if (!stats?.isFile() || stats.size > MAX_MANIFEST_BYTES) return null;
  try {
    return readFileSync(filePath, "utf8");
  } catch {
    return null;
  }
};

const readBoundedConfigDocument = (isAllowed, filePath) => {
  if (!isAllowed(filePath)) return undefined;
  const stats = statOrNull(filePath);
  if (!stats?.isFile() || stats.size > MAX_MANIFEST_BYTES) return undefined;
  return readConfigDocument(filePath);
};

const normalizePattern = (raw) => {
  if (typeof raw !== "string" || raw.length > MAX_PATTERN_LENGTH) return null;
  let value = raw.trim().replaceAll("\\", "/");
  if (!value) return null;
  const negated = value.startsWith("!");
  if (negated) value = value.slice(1).trim();
  while (value.startsWith("./")) value = value.slice(2);
  while (value.endsWith("/")) value = value.slice(0, -1);
  if (!value) return null;
  return { negated, pattern: value };
};

const readPackageJsonWorkspaces = (root, realRoot) => {
  const text = readBoundedRootFile(realRoot, path.join(root, "package.json"));
  if (text === null) return [];
  try {
    const manifest = JSON.parse(text);
    if (Array.isArray(manifest?.workspaces)) return manifest.workspaces;
    if (Array.isArray(manifest?.workspaces?.packages)) return manifest.workspaces.packages;
  } catch {
    return [];
  }
  return [];
};

const parseYamlScalar = (raw) => {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("'") && trimmed.length >= 2) {
    const end = trimmed.indexOf("'", 1);
    return end === -1 ? null : trimmed.slice(1, end).replaceAll("''", "'");
  }
  if (trimmed.startsWith('"') && trimmed.length >= 2) {
    let escaped = false;
    for (let index = 1; index < trimmed.length; index += 1) {
      const char = trimmed[index];
      if (escaped) {
        escaped = false;
        continue;
      }
      if (char === "\\") {
        escaped = true;
        continue;
      }
      if (char === '"') {
        try {
          return JSON.parse(trimmed.slice(0, index + 1));
        } catch {
          return trimmed.slice(1, index);
        }
      }
    }
    return null;
  }
  const commentIndex = trimmed.search(/\s#/u);
  const value = commentIndex === -1 ? trimmed : trimmed.slice(0, commentIndex).trim();
  return value || null;
};

const parseYamlFlowList = (text) => {
  const items = [];
  let quote = null;
  let escaped = false;
  let start = 1;
  for (let index = 1; index < text.length; index += 1) {
    const char = text[index];
    if (quote === "'") {
      if (char === "'") {
        if (text[index + 1] === "'") index += 1;
        else quote = null;
      }
      continue;
    }
    if (quote === '"') {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') quote = null;
      continue;
    }
    if (char === "'" || char === '"') {
      quote = char;
      continue;
    }
    if (char === "," || char === "]") {
      const parsed = parseYamlScalar(text.slice(start, index));
      if (parsed) items.push(parsed);
      if (char === "]") break;
      start = index + 1;
    }
  }
  return items;
};

const readPnpmWorkspacePatterns = (root, realRoot) => {
  const raw = readBoundedRootFile(realRoot, path.join(root, "pnpm-workspace.yaml"));
  if (raw === null) return [];
  const lines = raw.replace(/^\uFEFF/u, "").split(/\r?\n/u);
  const patterns = [];
  let inPackages = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const indent = line.length - line.trimStart().length;
    if (inPackages && /^-(?:\s+|$)/u.test(trimmed)) {
      const parsed = parseYamlScalar(trimmed.slice(1));
      if (parsed) patterns.push(parsed);
      continue;
    }
    if (indent === 0) {
      const match = /^packages\s*:(.*)$/u.exec(trimmed);
      if (!match) {
        if (inPackages) break;
        continue;
      }
      inPackages = true;
      const inline = match[1].trim();
      if (inline.startsWith("[")) {
        patterns.push(...parseYamlFlowList(inline));
        break;
      }
      continue;
    }
  }
  return patterns;
};

const readDenoWorkspacePatterns = (root, realRoot) => {
  const inRoot = (candidate) => isInsideRoot(realRoot, candidate);
  for (const name of ["deno.json", "deno.jsonc"]) {
    const document = readBoundedConfigDocument(inRoot, path.join(root, name));
    if (Array.isArray(document?.workspace)) return document.workspace;
    if (Array.isArray(document?.workspace?.members)) return document.workspace.members;
  }
  return [];
};

const expandBraces = (pattern) => {
  const open = pattern.indexOf("{");
  if (open === -1) return [pattern];
  const close = pattern.indexOf("}", open + 1);
  if (close === -1) return [pattern];
  const prefix = pattern.slice(0, open);
  const suffix = pattern.slice(close + 1);
  const alternatives = pattern.slice(open + 1, close).split(",");
  const expanded = [];
  for (const alt of alternatives) {
    for (const tail of expandBraces(suffix)) {
      expanded.push(`${prefix}${alt}${tail}`);
      if (expanded.length >= MAX_BRACE_EXPANSIONS) return expanded;
    }
  }
  return expanded;
};

const matchCharClass = (pattern, start, char) => {
  let index = start + 1;
  let negate = false;
  if (pattern[index] === "!" || pattern[index] === "^") {
    negate = true;
    index += 1;
  }
  let matched = false;
  let first = true;
  while (index < pattern.length) {
    const current = pattern[index];
    if (current === "]" && !first) {
      return { end: index + 1, matched: negate ? !matched : matched };
    }
    first = false;
    if (index + 2 < pattern.length && pattern[index + 1] === "-" && pattern[index + 2] !== "]") {
      if (char >= current && char <= pattern[index + 2]) matched = true;
      index += 3;
      continue;
    }
    if (char === current) matched = true;
    index += 1;
  }
  return null;
};

// Linear-time glob matcher for one path segment (`*`, `?`, `[...]`).
const matchSegment = (pattern, value) => {
  let pi = 0;
  let vi = 0;
  let starPi = -1;
  let starVi = -1;
  while (vi < value.length) {
    if (pi < pattern.length && pattern[pi] === "*") {
      starPi = pi;
      starVi = vi;
      pi += 1;
    } else if (pi < pattern.length && pattern[pi] === "?") {
      pi += 1;
      vi += 1;
    } else if (pi < pattern.length && pattern[pi] === "[") {
      const cls = matchCharClass(pattern, pi, value[vi]);
      if (cls && cls.matched) {
        pi = cls.end;
        vi += 1;
      } else if (cls === null && value[vi] === "[") {
        pi += 1;
        vi += 1;
      } else if (starPi !== -1) {
        starVi += 1;
        vi = starVi;
        pi = starPi + 1;
      } else {
        return false;
      }
    } else if (pi < pattern.length && pattern[pi] === value[vi]) {
      pi += 1;
      vi += 1;
    } else if (starPi !== -1) {
      starVi += 1;
      vi = starVi;
      pi = starPi + 1;
    } else {
      return false;
    }
  }
  while (pi < pattern.length && pattern[pi] === "*") pi += 1;
  return pi === pattern.length;
};

const matchPathSegments = (patternSegments, pathSegments) => {
  const memo = new Set();
  const step = (pi, vi) => {
    const key = pi * (pathSegments.length + 1) + vi;
    if (memo.has(key)) return false;
    if (pi === patternSegments.length) return vi === pathSegments.length;
    const segment = patternSegments[pi];
    if (segment === "**") {
      if (step(pi + 1, vi) || (vi < pathSegments.length && step(pi, vi + 1))) return true;
    } else if (vi < pathSegments.length && matchSegment(segment, pathSegments[vi])) {
      if (step(pi + 1, vi + 1)) return true;
    }
    memo.add(key);
    return false;
  };
  return step(0, 0);
};

const hasGlobChars = (segment) =>
  segment.includes("*") || segment.includes("?") || segment.includes("[");

const collapseGlobstars = (segments) => {
  const collapsed = [];
  for (const segment of segments) {
    if (segment === "**" && collapsed[collapsed.length - 1] === "**") continue;
    collapsed.push(segment);
  }
  return collapsed;
};

const listChildDirectories = (dir, budget) => {
  budget.remaining -= 1;
  if (budget.remaining < 0) return [];
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  const children = [];
  for (const entry of entries) {
    if (SKIP_DIRS.has(entry.name)) continue;
    const childPath = path.join(dir, entry.name);
    if (entry.isDirectory() || (entry.isSymbolicLink() && isExistingDirectory(childPath))) {
      children.push({ name: entry.name, fullPath: childPath });
    }
  }
  return children.toSorted((left, right) => compareText(left.name, right.name));
};

const expandWorkspacePattern = (root, realRoot, pattern, budget) => {
  const segments = collapseGlobstars(pattern.split("/").filter(Boolean));
  if (segments.some((segment) => segment === "..")) return [];
  const matches = [];
  const walk = (dir, segmentIndex, visited) => {
    if (budget.remaining <= 0) return;
    budget.remaining -= 1;
    if (segmentIndex === segments.length) {
      if (isInsideRoot(realRoot, dir) && isExistingDirectory(dir)) {
        matches.push(dir);
      }
      return;
    }
    const segment = segments[segmentIndex];
    if (segment === "**") {
      walk(dir, segmentIndex + 1, visited);
      const realDir = realOrResolved(dir);
      const visitKey = `${segmentIndex}:${realDir}`;
      if (visited.has(visitKey)) return;
      visited.add(visitKey);
      for (const child of listChildDirectories(dir, budget)) {
        if (budget.remaining <= 0) break;
        if (!isInsideRoot(realRoot, child.fullPath)) continue;
        walk(child.fullPath, segmentIndex, visited);
      }
      return;
    }
    if (!hasGlobChars(segment)) {
      const next = path.join(dir, segment);
      if (isExistingDirectory(next) && isInsideRoot(realRoot, next)) {
        walk(next, segmentIndex + 1, visited);
      }
      return;
    }
    for (const child of listChildDirectories(dir, budget)) {
      if (budget.remaining <= 0) break;
      if (matchSegment(segment, child.name) && isInsideRoot(realRoot, child.fullPath)) {
        walk(child.fullPath, segmentIndex + 1, visited);
      }
    }
  };
  walk(root, 0, new Set());
  return matches;
};

const discoverWorkspaceDirectories = (root, realRoot) => {
  const rawPatterns = [
    ...readPackageJsonWorkspaces(root, realRoot),
    ...readPnpmWorkspacePatterns(root, realRoot),
    ...readDenoWorkspacePatterns(root, realRoot),
  ].slice(0, MAX_PATTERNS);
  const parsed = rawPatterns.map(normalizePattern).filter(Boolean);
  if (parsed.length === 0) return [];
  const positive = parsed
    .filter((entry) => !entry.negated)
    .flatMap((entry) => expandBraces(entry.pattern))
    .slice(0, MAX_PATTERNS);
  const negative = parsed
    .filter((entry) => entry.negated)
    .flatMap((entry) => expandBraces(entry.pattern))
    .map((pattern) => collapseGlobstars(pattern.split("/").filter(Boolean)));
  const budget = { remaining: MAX_WALK_STEPS };
  const directories = new Map();
  for (const pattern of positive) {
    if (budget.remaining <= 0) break;
    for (const dir of expandWorkspacePattern(root, realRoot, pattern, budget)) {
      const relSegments = slash(path.relative(root, dir)).split("/").filter(Boolean);
      if (negative.some((negSegments) => matchPathSegments(negSegments, relSegments))) continue;
      const canonical = canonicalFileIdentity(dir);
      if (!directories.has(canonical)) directories.set(canonical, dir);
    }
  }
  return [...directories.values()].toSorted((left, right) =>
    compareText(slash(path.relative(root, left)), slash(path.relative(root, right))),
  );
};

const resolveReferenceConfig = (configFileName, specifier, isAllowed) => {
  if (typeof specifier !== "string" || !specifier.trim()) return undefined;
  const target = path.resolve(path.dirname(configFileName), specifier);
  const candidates = [target, path.join(target, "tsconfig.json"), `${target}.json`];
  return candidates.find((candidate) => isExistingFile(candidate) && isAllowed(candidate));
};

const resolveExplicitReferenceConfig = (configFileName, specifier, isAllowed) => {
  if (typeof specifier !== "string" || !specifier.trim()) return undefined;
  const target = path.resolve(path.dirname(configFileName), specifier);
  const candidates = [target, path.join(target, "tsconfig.json")];
  return candidates.find((candidate) => isExistingFile(candidate) && isAllowed(candidate));
};

/**
 * Expand explicit project configs within their named scope. TypeScript's
 * effective config parsing (`inspectBatch`) decides whether a config has root
 * source files. Configs with source files stay unchanged. Empty configs with
 * `references` expand only their in-root referenced configs with cycle
 * detection and separate traversal and leaf limits.
 */
export const expandExplicitProjects = (
  root,
  projects,
  inspectBatch,
  { maxLeaves = MAX_EXPLICIT_LEAF_PROJECTS, maxVisited = MAX_EXPLICIT_TRAVERSAL_VISITS } = {},
) => {
  const withinRoot = createRootConfinementCheck(root);
  const isAllowedExplicit = (candidate) => resolvesInside(root, candidate);
  const isAllowedRef = (candidate) => withinRoot(candidate) && resolvesInside(root, candidate);
  const selected = new Map();
  const hasFilesCache = new Map();
  const warnings = [];
  const rootEntries = [];
  let frontier = [];
  let visitedCount = 0;
  let leafCapHit = false;
  let traversalCapHit = false;

  for (const project of projects) {
    const configPath = project.absolutePath;
    if (!isExistingFile(configPath) || !isAllowedExplicit(configPath)) continue;
    const rootEntry = {
      path: project.path,
      visited: new Set([canonicalFileIdentity(configPath)]),
      isSolution: false,
      leafCount: 0,
    };
    rootEntries.push(rootEntry);
    frontier.push({ configPath, rootEntry, isExplicitTopLevel: true });
  }

  while (frontier.length > 0) {
    const uncached = [];
    const seenInBatch = new Set();
    for (const item of frontier) {
      const canonical = canonicalFileIdentity(item.configPath);
      if (hasFilesCache.has(canonical) || seenInBatch.has(canonical)) continue;
      seenInBatch.add(canonical);
      uncached.push(item.configPath);
    }
    if (uncached.length > 0) {
      const batchResults = inspectBatch(uncached);
      for (const configPath of uncached) {
        hasFilesCache.set(canonicalFileIdentity(configPath), batchResults.get(configPath) === true);
      }
    }

    const nextFrontier = [];
    for (const item of frontier) {
      const { configPath, rootEntry, isExplicitTopLevel } = item;
      const canonical = canonicalFileIdentity(configPath);
      if (hasFilesCache.get(canonical) === true) {
        if (!selected.has(canonical)) {
          if (selected.size >= maxLeaves) {
            leafCapHit = true;
          } else {
            selected.set(canonical, configPath);
          }
        }
        rootEntry.leafCount += 1;
        continue;
      }

      const isAllowedDoc = isExplicitTopLevel ? isAllowedExplicit : isAllowedRef;
      const document = readBoundedConfigDocument(isAllowedDoc, configPath);
      const references = Array.isArray(document?.references) ? document.references : [];
      if (references.length === 0) continue;

      rootEntry.isSolution = true;
      for (const reference of references) {
        const resolved = resolveExplicitReferenceConfig(configPath, reference?.path, isAllowedRef);
        if (!resolved) continue;
        const refCanonical = canonicalFileIdentity(resolved);
        if (rootEntry.visited.has(refCanonical)) continue;
        if (visitedCount >= maxVisited) {
          traversalCapHit = true;
          break;
        }
        rootEntry.visited.add(refCanonical);
        visitedCount += 1;
        nextFrontier.push({ configPath: resolved, rootEntry, isExplicitTopLevel: false });
      }
    }

    frontier = nextFrontier;
  }

  for (const rootEntry of rootEntries) {
    if (rootEntry.isSolution && rootEntry.leafCount === 0) {
      warnings.push(
        `Explicit solution config '${rootEntry.path}' references no valid leaf tsconfig files inside the project root. Select a leaf tsconfig that includes project source files.`,
      );
    }
  }
  if (leafCapHit) {
    warnings.push(
      `Explicit project expansion reached the ${maxLeaves}-project limit. Some referenced tsconfig files were skipped.`,
    );
  }
  if (traversalCapHit) {
    warnings.push(
      `Explicit project reference traversal reached the ${maxVisited}-config limit. Some referenced tsconfig files were skipped.`,
    );
  }

  return {
    projects: [...selected.values()],
    warnings,
  };
};

/**
 * Discover the conventional TypeScript project configs for auto mode:
 * root `tsconfig.json`, workspace `tsconfig.json` files declared in
 * `package.json`, `pnpm-workspace.yaml`, or `deno.json(c)`, and any
 * in-root configs transitively linked through `references`.
 *
 * Opening every workspace's conventional project keeps the project set and
 * `project_config_hash` stable when a workspace gains or loses its last
 * type-aware candidate (https://github.com/fallow-rs/fallow/issues/6373).
 */
export const discoverConventionalProjects = (root) => {
  const realRoot = realOrResolved(root);
  const inRoot = (candidate) => isInsideRoot(realRoot, candidate);
  const discovered = new Map();
  const queue = [];

  const enqueue = (configPath) => {
    if (discovered.size >= MAX_AUTO_PROJECTS) return;
    if (!isExistingFile(configPath) || !inRoot(configPath)) return;
    const canonical = canonicalFileIdentity(configPath);
    if (discovered.has(canonical)) return;
    discovered.set(canonical, configPath);
    queue.push(configPath);
  };

  enqueue(path.join(root, "tsconfig.json"));
  for (const dir of discoverWorkspaceDirectories(root, realRoot)) {
    enqueue(path.join(dir, "tsconfig.json"));
  }

  for (let index = 0; index < queue.length && discovered.size < MAX_AUTO_PROJECTS; index += 1) {
    const configPath = queue[index];
    const document = readBoundedConfigDocument(inRoot, configPath);
    if (!Array.isArray(document?.references)) continue;
    for (const reference of document.references) {
      const resolved = resolveReferenceConfig(configPath, reference?.path, inRoot);
      if (resolved) enqueue(resolved);
    }
  }

  return [...discovered.values()].toSorted((left, right) =>
    compareText(slash(path.relative(root, left)), slash(path.relative(root, right))),
  );
};
