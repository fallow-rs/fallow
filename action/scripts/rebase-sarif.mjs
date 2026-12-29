#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  lstatSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SKIP_KEYS = new Set([
  "tool",
  "properties",
  "partialFingerprints",
  "fingerprints",
  "automationDetails",
  "originalUriBaseIds",
]);

const HAS_AUTHORITY_SCHEME_RE = /^[A-Za-z][A-Za-z0-9+.-]*:\/\//;
const HAS_WINDOWS_DRIVE_RE = /^[A-Za-z]:[/\\]/;
const HAS_COLON_SCHEME_RE = /^[A-Za-z][A-Za-z0-9+.-]*:/;

// Keep this list equal to AMBIENT_GIT_ENV_VARS in crates/engine/src/git_env.rs.
export const AMBIENT_GIT_ENV_VARS = [
  "GIT_DIR",
  "GIT_WORK_TREE",
  "GIT_INDEX_FILE",
  "GIT_OBJECT_DIRECTORY",
  "GIT_COMMON_DIR",
  "GIT_PREFIX",
];

const nativeRealpathSync = realpathSync.native ?? realpathSync;

function canonicalPath(targetPath, baseDir = process.cwd()) {
  const raw = isAbsolute(targetPath) ? targetPath : `${baseDir}/${targetPath}`;
  try {
    return nativeRealpathSync(raw);
  } catch {
    return resolve(baseDir, targetPath);
  }
}

function relativeInside(baseDir, childDir) {
  const rel = relative(baseDir, childDir).replace(/\\/g, "/");
  if (rel === "" || rel === ".") return "";
  if (rel === ".." || rel.startsWith("../") || isAbsolute(rel)) return null;
  return rel.replace(/^\/+|\/+$/g, "");
}

function gitToplevel(rootDir) {
  // With GIT_DIR and GIT_WORK_TREE set, Git reports that work tree and ignores the -C directory.
  const env = { ...process.env };
  for (const name of AMBIENT_GIT_ENV_VARS) delete env[name];
  try {
    const out = execFileSync("git", ["-C", rootDir, "rev-parse", "--show-toplevel"], {
      encoding: "utf8",
      env,
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 5000,
    }).replace(/\r?\n$/, "");
    return out.length > 0 ? canonicalPath(out) : null;
  } catch {
    return null;
  }
}

function rejectAsciiControls(value, name) {
  for (const char of value) {
    const code = char.charCodeAt(0);
    if (code < 0x20 || code === 0x7f) {
      throw new Error(`${name} must not contain ASCII control characters.`);
    }
  }
}

export function normalizePrefixSegments(prefix) {
  if (typeof prefix !== "string" || prefix.length === 0) return [];
  rejectAsciiControls(prefix, "SARIF path prefix");
  const segments = [];
  for (const raw of prefix.replace(/\\/g, "/").split("/")) {
    if (raw.length === 0 || raw === ".") continue;
    if (raw === "..") {
      throw new Error("SARIF path prefix must not contain parent directory segments.");
    }
    segments.push(raw);
  }
  return segments;
}

export function resolveSarifPrefix({
  root = ".",
  explicitPrefixSet = false,
  explicitPrefix = "",
  workspace = "",
  cwd = process.cwd(),
} = {}) {
  const cwdDir = canonicalPath(cwd);
  const rootDir = canonicalPath(root || ".", cwdDir);

  if (explicitPrefixSet) {
    const segments = normalizePrefixSegments(explicitPrefix);
    return { prefix: segments.join("/"), rootDir };
  }

  const toplevel = gitToplevel(rootDir);
  if (typeof workspace === "string" && workspace.length > 0 && existsSync(workspace)) {
    const wsDir = canonicalPath(workspace, cwdDir);
    const workspacePrefix = relativeInside(wsDir, rootDir);
    if (workspacePrefix !== null) {
      const repoPrefix =
        toplevel !== null && relativeInside(wsDir, toplevel) !== null
          ? relativeInside(toplevel, rootDir)
          : null;
      return {
        prefix: repoPrefix ?? workspacePrefix,
        rootDir,
        checkoutPath: repoPrefix === null ? undefined : toplevel,
      };
    }
    // When cwd is inside GITHUB_WORKSPACE, a root outside the workspace does
    // not belong to the checkout that upload-sarif resolves against.
    if (relativeInside(wsDir, cwdDir) !== null) {
      return { prefix: "", rootDir };
    }
  }

  if (toplevel !== null && relativeInside(toplevel, cwdDir) !== null) {
    const rel = relativeInside(toplevel, rootDir);
    if (rel !== null) {
      return { prefix: rel, rootDir };
    }
  }

  const rel = relativeInside(cwdDir, rootDir);
  if (rel !== null) {
    return { prefix: rel, rootDir };
  }

  return { prefix: "", rootDir };
}

function normalizeFallowUri(pathStr) {
  return pathStr.replace(/\\/g, "/").replace(/\[/g, "%5B").replace(/\]/g, "%5D");
}

function encodeFallowUri(pathStr) {
  return pathStr.replace(/\\/g, "/").split("/").map(encodePathSegment).join("/");
}

function safeDecodeSegment(segment) {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

function encodePathSegment(segment) {
  return encodeURIComponent(segment).replace(
    /%40|%2B|%21|%24|%26|%27|%28|%29|%2A|%2C|%3D/gi,
    (match) => decodeURIComponent(match),
  );
}

function normalizeSegments(uri, transform) {
  const normalized = [];
  for (const raw of uri.replace(/\\/g, "/").split("/")) {
    const seg = transform(raw);
    if (seg.length === 0 || seg === ".") continue;
    if (seg === "..") {
      if (normalized.length > 0 && normalized[normalized.length - 1] !== "..") {
        normalized.pop();
      } else {
        normalized.push("..");
      }
    } else {
      normalized.push(seg);
    }
  }
  return normalized;
}

function decodeFallowBrackets(segment) {
  return segment.replace(/%5B/g, "[").replace(/%5D/g, "]");
}

function startsWithSegments(segments, prefixSegments) {
  return (
    segments.length >= prefixSegments.length &&
    prefixSegments.every((seg, index) => segments[index] === seg)
  );
}

function existsUnder(rootDir, segments) {
  return (
    typeof rootDir === "string" &&
    rootDir.length > 0 &&
    segments.length > 0 &&
    segments[0] !== ".." &&
    existsSync(join(rootDir, ...segments))
  );
}

function resolveMixedBracketSegments(rootDir, rawSegments) {
  if (
    typeof rootDir !== "string" ||
    rootDir.length === 0 ||
    rawSegments.length === 0 ||
    rawSegments[0] === ".."
  ) {
    return null;
  }
  if (!rawSegments.some((seg) => seg.includes("%5B") || seg.includes("%5D"))) {
    return null;
  }
  let current = rootDir;
  const resolved = [];
  for (const seg of rawSegments) {
    if (!seg.includes("%5B") && !seg.includes("%5D")) {
      const next = join(current, seg);
      if (!existsSync(next)) return null;
      resolved.push(seg);
      current = next;
      continue;
    }
    let entries;
    try {
      entries = readdirSync(current);
    } catch {
      return null;
    }
    const matches = entries.filter((entry) => normalizeFallowUri(entry) === seg);
    if (matches.length !== 1) return null;
    resolved.push(matches[0]);
    current = join(current, matches[0]);
  }
  return resolved;
}

function addSetEntry(map, key, value) {
  let set = map.get(key);
  if (!set) {
    set = new Set();
    map.set(key, set);
  }
  set.add(value);
}

function recordResultPath(index, rawPath, findingId, line) {
  if (typeof rawPath !== "string" || rawPath.length === 0) return;
  const clean = rawPath.replace(/\\/g, "/").replace(/^\.\//, "");
  const encodedUri = encodeFallowUri(clean);
  const normalizedUri = normalizeFallowUri(clean);
  index.rawPaths.add(clean);
  addSetEntry(index.byEncodedUri, encodedUri, clean);
  addSetEntry(index.byNormalizedUri, normalizedUri, clean);
  if (typeof findingId === "string" && findingId.length > 0) {
    index.byFindingId.set(findingId, clean);
  }
  if (Number.isInteger(line) && line > 0) {
    addSetEntry(index.byEncodedUriAndLine, `${encodedUri}:${line}`, clean);
    addSetEntry(index.byUriAndLine, `${normalizedUri}:${line}`, clean);
  }
}

export function buildResultsPathIndex(resultsDoc) {
  const index = {
    rawPaths: new Set(),
    byFindingId: new Map(),
    byEncodedUri: new Map(),
    byEncodedUriAndLine: new Map(),
    byNormalizedUri: new Map(),
    byUriAndLine: new Map(),
  };
  if (!resultsDoc || typeof resultsDoc !== "object") return index;

  const visit = (node) => {
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }
    if (!node || typeof node !== "object") return;

    const findingId = typeof node.finding_id === "string" ? node.finding_id : null;
    const line = Number.isInteger(node.line)
      ? node.line
      : Number.isInteger(node.start_line)
        ? node.start_line
        : null;

    if (typeof node.path === "string") {
      recordResultPath(index, node.path, findingId, line);
    }
    if (typeof node.file === "string") {
      recordResultPath(index, node.file, findingId, line);
    }
    if (
      node.location &&
      typeof node.location === "object" &&
      typeof node.location.path === "string"
    ) {
      const locLine = Number.isInteger(node.location.line) ? node.location.line : line;
      recordResultPath(index, node.location.path, findingId, locLine);
    }

    for (const value of Object.values(node)) {
      if (value && typeof value === "object") visit(value);
    }
  };
  visit(resultsDoc);
  return index;
}

function loadResultsPathIndex(resultsPath) {
  if (typeof resultsPath !== "string" || resultsPath.length === 0) return null;
  try {
    const stat = lstatSync(resultsPath);
    if (stat.isSymbolicLink() || !stat.isFile()) return null;
    return buildResultsPathIndex(JSON.parse(readFileSync(resultsPath, "utf8")));
  } catch {
    return null;
  }
}

function resolveFromResultsIndex(rawUri, context, allowLegacy = false) {
  const index = context?.resultsIndex;
  if (!index) return null;
  const cleanRaw = rawUri.replace(/\\/g, "/").replace(/^\.\//, "");
  if (context.findingId) {
    const exact = index.byFindingId.get(context.findingId);
    if (exact && (encodeFallowUri(exact) === cleanRaw || normalizeFallowUri(exact) === cleanRaw)) {
      return exact;
    }
  }
  if (Number.isInteger(context.startLine) && context.startLine > 0) {
    const encodedCandidates = index.byEncodedUriAndLine.get(`${cleanRaw}:${context.startLine}`);
    if (encodedCandidates && encodedCandidates.size === 1) {
      return [...encodedCandidates][0];
    }
    if (allowLegacy) {
      const candidates = index.byUriAndLine.get(`${cleanRaw}:${context.startLine}`);
      if (candidates && candidates.size === 1) {
        return [...candidates][0];
      }
    }
  }
  const byEncoded = index.byEncodedUri.get(cleanRaw);
  if (byEncoded && byEncoded.size === 1) {
    return [...byEncoded][0];
  }
  if (allowLegacy) {
    const byUri = index.byNormalizedUri.get(cleanRaw);
    if (byUri && byUri.size === 1) {
      return [...byUri][0];
    }
  }
  return null;
}

function combinePrefixAndSegments(prefixSegments, segments) {
  if (segments.length === 0) return [...prefixSegments];
  if (segments[0] === "..") {
    const resolved = [...prefixSegments];
    let index = 0;
    while (index < segments.length && segments[index] === ".." && resolved.length > 0) {
      resolved.pop();
      index += 1;
    }
    return [...resolved, ...segments.slice(index)];
  }
  return [...prefixSegments, ...segments];
}

export function rebaseArtifactUri(uri, prefixSegments, rootDir = "", context = null) {
  if (typeof uri !== "string" || uri.length === 0 || prefixSegments.length === 0) {
    return uri;
  }
  if (
    HAS_AUTHORITY_SCHEME_RE.test(uri) ||
    HAS_WINDOWS_DRIVE_RE.test(uri) ||
    uri.startsWith("/") ||
    uri.startsWith("\\")
  ) {
    return uri;
  }

  const rawSegments = normalizeSegments(uri, (seg) => seg);
  const bracketSegments = normalizeSegments(uri, decodeFallowBrackets);
  const uriDecodedSegments = normalizeSegments(uri, safeDecodeSegment);
  const indexedPath = resolveFromResultsIndex(
    uri,
    context,
    !existsUnder(rootDir, uriDecodedSegments),
  );

  if (HAS_COLON_SCHEME_RE.test(uri)) {
    const isLocalFile =
      indexedPath !== null ||
      existsUnder(rootDir, rawSegments) ||
      existsUnder(rootDir, bracketSegments) ||
      existsUnder(rootDir, uriDecodedSegments);
    if (!isLocalFile) {
      return uri;
    }
  }

  let finalSegments;
  if (indexedPath !== null) {
    finalSegments = combinePrefixAndSegments(
      prefixSegments,
      normalizeSegments(indexedPath, (seg) => seg),
    );
  } else if (rawSegments.length === 0) {
    finalSegments = [...prefixSegments];
  } else if (uriDecodedSegments[0] === "..") {
    const baseSegments = existsUnder(rootDir, uriDecodedSegments)
      ? uriDecodedSegments
      : existsUnder(rootDir, rawSegments)
        ? rawSegments
        : uriDecodedSegments;
    finalSegments = combinePrefixAndSegments(prefixSegments, baseSegments);
  } else if (existsUnder(rootDir, uriDecodedSegments)) {
    finalSegments = [...prefixSegments, ...uriDecodedSegments];
  } else if (existsUnder(rootDir, rawSegments)) {
    finalSegments = [...prefixSegments, ...rawSegments];
  } else if (existsUnder(rootDir, bracketSegments)) {
    finalSegments = [...prefixSegments, ...bracketSegments];
  } else {
    const mixedBracket = resolveMixedBracketSegments(rootDir, rawSegments);
    if (mixedBracket !== null) {
      finalSegments = [...prefixSegments, ...mixedBracket];
    } else if (startsWithSegments(uriDecodedSegments, prefixSegments)) {
      finalSegments = uriDecodedSegments;
    } else if (startsWithSegments(bracketSegments, prefixSegments)) {
      finalSegments = bracketSegments;
    } else {
      finalSegments = [...prefixSegments, ...uriDecodedSegments];
    }
  }

  return finalSegments.map(encodePathSegment).join("/");
}

function rebaseArtifactLocation(loc, prefixSegments, rootDir, context) {
  if (!loc || typeof loc !== "object" || Array.isArray(loc)) return;
  if (typeof loc.uriBaseId === "string" && loc.uriBaseId.length > 0) return;
  if (typeof loc.uri === "string") {
    loc.uri = rebaseArtifactUri(loc.uri, prefixSegments, rootDir, context);
  }
}

function walkSarifNode(node, prefixSegments, rootDir, context) {
  if (Array.isArray(node)) {
    for (const item of node) {
      walkSarifNode(item, prefixSegments, rootDir, context);
    }
    return;
  }
  if (!node || typeof node !== "object") return;

  let nextContext = context;
  if (node.physicalLocation && typeof node.physicalLocation === "object") {
    const startLine = node.physicalLocation.region?.startLine;
    if (Number.isInteger(startLine)) {
      nextContext = { ...context, startLine };
    }
  }

  for (const [key, value] of Object.entries(node)) {
    if (SKIP_KEYS.has(key)) continue;
    if (key === "artifactLocation" || key === "analysisTarget") {
      rebaseArtifactLocation(value, prefixSegments, rootDir, nextContext);
    } else if (key === "relatedLocations" || key === "codeFlows") {
      // Primary finding IDs belong only to the primary result location, never
      // to related callers or code-flow hops in other files.
      walkSarifNode(value, prefixSegments, rootDir, {
        ...nextContext,
        findingId: null,
        startLine: null,
      });
    } else if (key === "results" && Array.isArray(value)) {
      for (const result of value) {
        const findingId = result?.partialFingerprints?.["fallowFinding/v1"] ?? null;
        walkSarifNode(result, prefixSegments, rootDir, { ...nextContext, findingId });
      }
    } else {
      walkSarifNode(value, prefixSegments, rootDir, nextContext);
    }
  }
}

export function rebaseSarifDocument(doc, prefix, rootDir = "", resultsIndex = null) {
  const prefixSegments = normalizePrefixSegments(prefix);
  if (prefixSegments.length === 0) return false;
  if (!doc || typeof doc !== "object" || !Array.isArray(doc.runs)) return false;

  const baseContext = { resultsIndex, findingId: null, startLine: null };
  for (const run of doc.runs) {
    if (!run || typeof run !== "object") continue;
    if (Array.isArray(run.artifacts)) {
      for (const artifact of run.artifacts) {
        if (artifact && typeof artifact === "object") {
          rebaseArtifactLocation(artifact.location, prefixSegments, rootDir, baseContext);
        }
      }
    }
    walkSarifNode(run, prefixSegments, rootDir, baseContext);
  }
  return true;
}

export function rebaseSarifFile(sarifPath, options = {}) {
  const stat = lstatSync(sarifPath);
  if (stat.isSymbolicLink() || !stat.isFile()) {
    throw new Error("SARIF file path must be a regular file.");
  }

  const { prefix, rootDir, checkoutPath } = resolveSarifPrefix(options);
  if (checkoutPath && options.githubOutput) {
    rejectAsciiControls(checkoutPath, "The checkout path");
    // The upload action trims its inputs. A final separator protects spaces in the folder name.
    const uploadPath = /\s$/.test(checkoutPath) ? `${checkoutPath}/` : checkoutPath;
    appendFileSync(options.githubOutput, `sarif_checkout_path=${uploadPath}\n`);
  }
  if (prefix.length === 0) {
    return false;
  }

  const resultsIndex = loadResultsPathIndex(options.resultsPath);
  const doc = JSON.parse(readFileSync(sarifPath, "utf8"));
  if (!rebaseSarifDocument(doc, prefix, rootDir, resultsIndex)) {
    return false;
  }

  const tmpPath =
    typeof options.tmpPath === "string" && options.tmpPath.length > 0
      ? options.tmpPath
      : `${sarifPath}.rebase.${process.pid}.${randomBytes(8).toString("hex")}.tmp`;
  let created = false;
  try {
    writeFileSync(tmpPath, `${JSON.stringify(doc, null, 2)}\n`, {
      encoding: "utf8",
      flag: "wx",
    });
    created = true;
    renameSync(tmpPath, sarifPath);
  } catch (error) {
    if (created) {
      rmSync(tmpPath, { force: true });
    }
    throw error;
  }
  return true;
}

const isEntryPoint =
  process.argv[1] &&
  canonicalPath(process.argv[1]) === canonicalPath(fileURLToPath(import.meta.url));

if (isEntryPoint) {
  const sarifPath = process.argv[2];
  if (!sarifPath) {
    console.error("Usage: rebase-sarif.mjs <sarif-file>");
    process.exit(2);
  }
  try {
    rebaseSarifFile(sarifPath, {
      root: process.env.FALLOW_SARIF_ROOT || ".",
      explicitPrefixSet: process.env.FALLOW_SARIF_PREFIX_SET === "1",
      explicitPrefix: process.env.FALLOW_SARIF_PREFIX || "",
      resultsPath: process.env.FALLOW_SARIF_RESULTS_FILE || "",
      workspace: process.env.GITHUB_WORKSPACE || "",
      githubOutput: process.env.GITHUB_OUTPUT,
      cwd: process.cwd(),
    });
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
