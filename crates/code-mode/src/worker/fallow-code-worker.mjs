// Generated from tools/code-worker/src/fallow-code-worker.mjs. Do not edit.
// Fallow code-config worker (protocol v1).
// Runs inside Node (>= 22.6), Bun (>= 1.1), or Deno (>= 2.0) as a short-lived
// or run-scoped child process speaking newline-delimited JSON with a per-session
// nonce prefix on stdout.

import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as moduleApi from "node:module";
import * as path from "node:path";
import * as crypto from "node:crypto";
import { pathToFileURL, fileURLToPath } from "node:url";

const PROTOCOL_VERSION = 1;
let hostFallowVersion = "";

// Save the raw stdout writer before redirecting console and stdout to stderr so
// user console.log() calls inside fallow.config.ts never corrupt the protocol.
const rawStdoutWrite = process.stdout.write.bind(process.stdout);
const rawStderrWrite = process.stderr.write.bind(process.stderr);

process.stdout.write = (chunk, encoding, callback) => rawStderrWrite(chunk, encoding, callback);

for (const method of ["log", "info", "debug", "dir", "table"]) {
  if (typeof console[method] === "function") {
    console[method] = (...args) => console.error(...args);
  }
}

let sessionNonce = "";
let hooksRegistered = false;
const trackedModules = new Set();
let activeFallbackRoots = [];
let bareImportSeen = false;

function detectRuntime() {
  if (typeof globalThis.Deno !== "undefined" && globalThis.Deno?.version?.deno) {
    return { name: "deno", version: String(globalThis.Deno.version.deno) };
  }
  if (typeof globalThis.Bun !== "undefined" && globalThis.Bun?.version) {
    return { name: "bun", version: String(globalThis.Bun.version) };
  }
  return { name: "node", version: process.versions?.node ?? "unknown" };
}

function wellFormed(_key, value) {
  if (typeof value === "string" && typeof value.toWellFormed === "function") {
    return value.toWellFormed();
  }
  return value;
}

function sendFrame(payload) {
  const frame = { n: sessionNonce, ...payload };
  // Start every frame with a leading newline so partial raw fd-1 writes from a
  // child process cannot glue onto the beginning of a protocol frame.
  rawStdoutWrite(`\n${JSON.stringify(frame, wellFormed)}\n`);
}

function sha256Hex(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

function normalizePosix(relPath) {
  return relPath.split(path.sep).join("/");
}

function isInsideNodeModules(filePath) {
  const parts = filePath.split(path.sep);
  return parts.includes("node_modules");
}

function tryRegisterModuleHooks() {
  if (hooksRegistered) return true;
  if (typeof moduleApi.registerHooks !== "function") {
    return false;
  }
  try {
    moduleApi.registerHooks({
      resolve(specifier, context, nextResolve) {
        const isBare =
          !specifier.startsWith(".") &&
          !specifier.startsWith("/") &&
          !specifier.startsWith("file:") &&
          !specifier.startsWith("node:") &&
          !specifier.startsWith("bun:") &&
          !specifier.startsWith("npm:") &&
          !specifier.startsWith("jsr:") &&
          !specifier.startsWith("data:");
        if (isBare) {
          bareImportSeen = true;
        }
        try {
          return nextResolve(specifier, context);
        } catch (err) {
          if (isBare && activeFallbackRoots.length > 0) {
            for (const fallbackRoot of activeFallbackRoots) {
              try {
                const parentURL = pathToFileURL(path.join(fallbackRoot, "package.json")).href;
                return nextResolve(specifier, { ...context, parentURL });
              } catch {
                // Try the next fallback root.
              }
            }
          }
          throw err;
        }
      },
      load(url, context, nextLoad) {
        if (typeof url === "string" && url.startsWith("file:")) {
          try {
            const filePath = fileURLToPath(url);
            if (!isInsideNodeModules(filePath)) {
              trackedModules.add(path.resolve(filePath));
            }
          } catch {
            // Ignore unconvertible URLs.
          }
        }
        return nextLoad(url, context);
      },
    });
    hooksRegistered = true;
    return true;
  } catch {
    return false;
  }
}

/**
 * Strip JSONC single-line comments, block comments, and trailing commas outside
 * string literals so `ctx.fs.readJson("tsconfig.json")` works cleanly.
 */
function stripJsonc(text) {
  let out = "";
  let i = 0;
  let inString = false;
  let escaped = false;
  const len = text.length;
  while (i < len) {
    const ch = text[i];
    const next = i + 1 < len ? text[i + 1] : "";
    if (inString) {
      out += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      i += 1;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      i += 2;
      while (i < len && text[i] !== "\n" && text[i] !== "\r") {
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < len && !(text[i] === "*" && text[i + 1] === "/")) {
        i += 1;
      }
      i += 2;
      continue;
    }
    out += ch;
    i += 1;
  }
  // Remove trailing commas before `}` or `]` outside strings.
  let cleaned = "";
  inString = false;
  escaped = false;
  for (let j = 0; j < out.length; j += 1) {
    const ch = out[j];
    if (inString) {
      cleaned += ch;
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
      cleaned += ch;
      continue;
    }
    if (ch === ",") {
      let k = j + 1;
      while (k < out.length && /\s/.test(out[k])) k += 1;
      if (out[k] === "}" || out[k] === "]") {
        continue;
      }
    }
    cleaned += ch;
  }
  return cleaned;
}

/**
 * Split a brace-group body at top-level commas, respecting nested `{...}` and
 * character classes `[...]`.
 */
function splitBraceParts(body) {
  const parts = [];
  let start = 0;
  let braceDepth = 0;
  let inClass = false;
  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i];
    if (inClass) {
      if (ch === "]") {
        inClass = false;
      }
      continue;
    }
    if (ch === "[") {
      inClass = true;
    } else if (ch === "{") {
      braceDepth += 1;
    } else if (ch === "}") {
      if (braceDepth > 0) braceDepth -= 1;
    } else if (ch === "," && braceDepth === 0) {
      parts.push(body.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(body.slice(start));
  return parts;
}

/**
 * Find the matching closing `}` for a `{` at `openIdx`, respecting nested
 * braces and character classes. Returns -1 when unbalanced.
 */
function findMatchingBrace(str, openIdx) {
  let depth = 0;
  let inClass = false;
  for (let i = openIdx; i < str.length; i += 1) {
    const ch = str[i];
    if (inClass) {
      if (ch === "]") inClass = false;
      continue;
    }
    if (ch === "[") {
      inClass = true;
    } else if (ch === "{") {
      depth += 1;
    } else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

/**
 * Compile a glob fragment into regex source (without `^` / `$` anchors).
 */
function compileGlobPart(norm) {
  let re = "";
  let i = 0;
  const len = norm.length;
  while (i < len) {
    const ch = norm[i];
    if (ch === "*") {
      if (norm[i + 1] === "*") {
        if (norm[i + 2] === "/") {
          re += "(?:.*/)?";
          i += 3;
        } else {
          re += ".*";
          i += 2;
        }
      } else {
        re += "[^/]*";
        i += 1;
      }
    } else if (ch === "?") {
      re += "[^/]";
      i += 1;
    } else if (ch === "[") {
      let j = i + 1;
      let negated = false;
      if (j < len && (norm[j] === "!" || norm[j] === "^")) {
        negated = true;
        j += 1;
      }
      if (j < len && norm[j] === "]") {
        j += 1;
      }
      while (j < len && norm[j] !== "]") {
        j += 1;
      }
      if (j < len && norm[j] === "]") {
        const body = norm.slice(i + 1 + (negated ? 1 : 0), j).replace(/\\/g, "\\\\");
        re += negated ? `[^/${body}]` : `[${body}]`;
        i = j + 1;
      } else {
        re += "\\[";
        i += 1;
      }
    } else if (ch === "{") {
      const close = findMatchingBrace(norm, i);
      if (close > i) {
        const parts = splitBraceParts(norm.slice(i + 1, close)).map(compileGlobPart);
        re += `(?:${parts.join("|")})`;
        i = close + 1;
      } else {
        re += "\\{";
        i += 1;
      }
    } else if (".+^$|()\\]".includes(ch)) {
      re += `\\${ch}`;
      i += 1;
    } else {
      re += ch;
      i += 1;
    }
  }
  return re;
}

/**
 * Compile a Fallow-style glob pattern (single `*` stays inside one path
 * segment, `**` crosses directories, `{a,b}` alternation, `[abc]` character
 * classes, `?` single char) to a RegExp over POSIX root-relative paths.
 */
function compileGlob(pattern) {
  const norm = pattern.replace(/\\/g, "/").replace(/^\.\//, "");
  return new RegExp(`^${compileGlobPart(norm)}$`);
}

const DEFAULT_GLOB_EXCLUDES = ["**/node_modules/**", "**/.git/**"];

/**
 * Extract the longest leading literal directory prefix of a normalized POSIX
 * glob pattern (before any segment containing `*`, `?`, `[`, or `{`).
 */
function literalDirPrefix(pattern) {
  const norm = pattern.replace(/\\/g, "/").replace(/^\.\//, "");
  const segments = norm.split("/");
  const literal = [];
  // Keep every leading literal directory segment (never the final segment,
  // which can be a literal file name). Stop before `.`, `..`, or glob tokens.
  for (let i = 0; i < segments.length - 1; i += 1) {
    const seg = segments[i];
    if (!seg || seg === "." || seg === ".." || /[*?[{]/.test(seg)) {
      break;
    }
    literal.push(seg);
  }
  return literal.join("/");
}

/**
 * Deduplicate walk roots so an ancestor prefix subsumes its descendants and
 * an empty prefix (`""`) collapses the walk to the project root once.
 */
function dedupeWalkRoots(patterns) {
  const prefixes = [...new Set(patterns.map(literalDirPrefix))].toSorted();
  if (prefixes.includes("")) {
    return [""];
  }
  const roots = [];
  for (const prefix of prefixes) {
    if (!roots.some((existing) => prefix === existing || prefix.startsWith(`${existing}/`))) {
      roots.push(prefix);
    }
  }
  return roots;
}

function createFsApi(canonicalRoot, recordedFiles, recordedGlobs) {
  async function resolveInsideRoot(relPath) {
    if (typeof relPath !== "string" || relPath.length === 0) {
      throw new Error("ctx.fs path must be a non-empty relative path");
    }
    if (path.isAbsolute(relPath)) {
      throw new Error(`ctx.fs path '${relPath}' must be relative to the project root`);
    }
    const resolved = path.resolve(canonicalRoot, relPath);
    const rel = path.relative(canonicalRoot, resolved);
    if (rel.startsWith("..") || path.isAbsolute(rel)) {
      throw new Error(`ctx.fs path '${relPath}' resolves outside the project root`);
    }
    try {
      const real = await fsp.realpath(resolved);
      const realRel = path.relative(canonicalRoot, real);
      if (realRel.startsWith("..") || path.isAbsolute(realRel)) {
        throw new Error(`ctx.fs path '${relPath}' links outside the project root`);
      }
      return real;
    } catch (err) {
      if (err && err.code === "ENOENT") {
        return resolved;
      }
      throw err;
    }
  }

  return {
    async readText(relPath) {
      const target = await resolveInsideRoot(relPath);
      try {
        const bytes = await fsp.readFile(target);
        recordedFiles.set(target, sha256Hex(bytes));
        return bytes.toString("utf8");
      } catch (err) {
        if (err && err.code === "ENOENT") {
          recordedFiles.set(target, null);
          return undefined;
        }
        throw err;
      }
    },

    async readJson(relPath) {
      const text = await this.readText(relPath);
      if (text === undefined) return undefined;
      const trimmed = text.replace(/^\uFEFF/, "");
      try {
        return JSON.parse(stripJsonc(trimmed));
      } catch (err) {
        throw new Error(`Failed to parse JSON/JSONC in '${relPath}': ${err.message}`, {
          cause: err,
        });
      }
    },

    async exists(relPath) {
      const target = await resolveInsideRoot(relPath);
      try {
        const stat = await fsp.stat(target);
        if (stat.isFile()) {
          const bytes = await fsp.readFile(target);
          recordedFiles.set(target, sha256Hex(bytes));
        } else {
          recordedFiles.set(target, "dir");
        }
        return true;
      } catch (err) {
        if (err && err.code === "ENOENT") {
          recordedFiles.set(target, null);
          return false;
        }
        throw err;
      }
    },

    async glob(patterns, options = {}) {
      const list = Array.isArray(patterns) ? patterns : [patterns];
      for (const pat of list) {
        if (typeof pat !== "string" || pat.length === 0) {
          throw new Error("ctx.fs.glob patterns must be non-empty strings");
        }
        if (path.isAbsolute(pat) || pat.split(/[\\/]/).includes("..")) {
          throw new Error(`ctx.fs.glob pattern '${pat}' must stay inside the project root`);
        }
      }
      const includeMatchers = list.map(compileGlob);
      const excludePatterns =
        options && Array.isArray(options.exclude)
          ? [...DEFAULT_GLOB_EXCLUDES, ...options.exclude]
          : DEFAULT_GLOB_EXCLUDES;
      const excludeMatchers = excludePatterns.map(compileGlob);
      const skipDirNames = new Set(["node_modules", ".git"]);
      const seenMatches = new Set();
      const matches = [];

      async function walk(dir, relPrefix) {
        let entries;
        try {
          entries = await fsp.readdir(dir, { withFileTypes: true });
        } catch {
          return;
        }
        for (const entry of entries) {
          const name = entry.name;
          if (entry.isDirectory() && skipDirNames.has(name)) {
            continue;
          }
          const rel = relPrefix ? `${relPrefix}/${name}` : name;
          if (excludeMatchers.some((re) => re.test(rel))) {
            continue;
          }
          if (entry.isDirectory()) {
            await walk(path.join(dir, name), rel);
          } else if (
            entry.isFile() &&
            !seenMatches.has(rel) &&
            includeMatchers.some((re) => re.test(rel))
          ) {
            seenMatches.add(rel);
            matches.push(rel);
          }
        }
      }

      /**
       * Descend a literal walk prefix one segment at a time via `readdir`,
       * requiring an exact case-sensitive real directory (never a symlink).
       */
      async function resolveWalkPrefixDir(segs) {
        let curDir = canonicalRoot;
        let acc = "";
        for (const seg of segs) {
          if (skipDirNames.has(seg)) {
            return null;
          }
          acc = acc ? `${acc}/${seg}` : seg;
          if (excludeMatchers.some((re) => re.test(acc))) {
            return null;
          }
          let entries;
          try {
            entries = await fsp.readdir(curDir, { withFileTypes: true });
          } catch {
            return null;
          }
          const matched = entries.find(
            (entry) => entry.name === seg && entry.isDirectory() && !entry.isSymbolicLink(),
          );
          if (!matched) {
            return null;
          }
          curDir = path.join(curDir, seg);
        }
        return curDir;
      }

      for (const walkPrefix of dedupeWalkRoots(list)) {
        if (walkPrefix) {
          const segs = walkPrefix.split("/");
          const startDir = await resolveWalkPrefixDir(segs);
          if (startDir !== null) {
            await walk(startDir, walkPrefix);
          }
        } else {
          await walk(canonicalRoot, "");
        }
      }
      matches.sort();
      const key = `${list.join("\0")}\x01${excludePatterns.join("\0")}`;
      recordedGlobs.set(key, sha256Hex(Buffer.from(matches.join("\0"))));
      return matches;
    },
  };
}

function createEnvApi(recordedEnv) {
  return {
    get(name) {
      if (typeof name !== "string" || name.length === 0) {
        return undefined;
      }
      let value;
      if (typeof globalThis.Deno !== "undefined" && globalThis.Deno?.env?.get) {
        value = globalThis.Deno.env.get(name);
      } else {
        value = process.env[name];
      }
      recordedEnv.set(name, value === undefined ? null : sha256Hex(Buffer.from(String(value))));
      return value;
    },
  };
}

const PLUGIN_ARRAY_FIELDS = new Set([
  "enablers",
  "entryPoints",
  "manifestEntries",
  "configPatterns",
  "configDefaultExportOptOut",
  "alwaysUsed",
  "toolingDependencies",
  "usedExports",
  "usedClassMembers",
]);

async function resolveFrameworkPlugins(config, ctx, configRelPath) {
  if (!Array.isArray(config.framework)) {
    return;
  }
  const resolved = [];
  for (let i = 0; i < config.framework.length; i += 1) {
    const entry = config.framework[i];
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      resolved.push(entry);
      continue;
    }
    const { resolve: resolveFn, ...rest } = entry;
    if (typeof resolveFn !== "function") {
      resolved.push(entry);
      continue;
    }
    const contribution = await resolveFn(ctx);
    const merged = { ...rest };
    if (contribution !== undefined && contribution !== null) {
      if (typeof contribution !== "object" || Array.isArray(contribution)) {
        throw new Error(`framework[${i}].resolve() must return an object or undefined`);
      }
      for (const [key, val] of Object.entries(contribution)) {
        if (val === undefined) continue;
        if (PLUGIN_ARRAY_FIELDS.has(key) && Array.isArray(val)) {
          const base = Array.isArray(merged[key]) ? merged[key] : [];
          merged[key] = [...base, ...val];
        } else {
          merged[key] = val;
        }
      }
    }
    // Inline code plugins without explicit enablers or detection activate via
    // the config file itself so authors do not hit silent non-activation.
    const hasEnablers = Array.isArray(merged.enablers) && merged.enablers.length > 0;
    const hasDetection = merged.detection !== undefined && merged.detection !== null;
    if (!hasEnablers && !hasDetection && configRelPath) {
      merged.detection = { type: "fileExists", pattern: configRelPath };
    }
    resolved.push(merged);
  }
  config.framework = resolved;
}

/**
 * Validate that `value` is a plain JSON-compatible object tree and return a
 * clean clone, rejecting functions, symbols, BigInts, non-finite numbers, and
 * circular references with the offending JSON path.
 */
function sanitizeJsonValue(value, jsonPath, seen) {
  if (value === null) return null;
  const kind = typeof value;
  if (kind === "boolean" || kind === "string") return value;
  if (kind === "number") {
    if (!Number.isFinite(value)) {
      throw Object.assign(new Error(`non-finite number at ${jsonPath}`), {
        fallowCode: "invalid_export",
      });
    }
    return value;
  }
  if (kind === "undefined") {
    return undefined;
  }
  if (kind !== "object") {
    throw Object.assign(new Error(`unsupported ${kind} value at ${jsonPath}`), {
      fallowCode: "invalid_export",
    });
  }
  if (seen.has(value)) {
    throw Object.assign(new Error(`circular reference at ${jsonPath}`), {
      fallowCode: "invalid_export",
    });
  }
  seen.add(value);
  try {
    if (Array.isArray(value)) {
      const out = [];
      for (let i = 0; i < value.length; i += 1) {
        const item = sanitizeJsonValue(value[i], `${jsonPath}[${i}]`, seen);
        if (item === undefined) {
          throw Object.assign(new Error(`undefined array element at ${jsonPath}[${i}]`), {
            fallowCode: "invalid_export",
          });
        }
        out.push(item);
      }
      return out;
    }
    if (
      value instanceof RegExp ||
      value instanceof Date ||
      value instanceof Map ||
      value instanceof Set
    ) {
      throw Object.assign(
        new Error(`unsupported ${value.constructor.name} instance at ${jsonPath}`),
        { fallowCode: "invalid_export" },
      );
    }
    const out = {};
    for (const [key, val] of Object.entries(value)) {
      const cleaned = sanitizeJsonValue(val, `${jsonPath}.${key}`, seen);
      if (cleaned !== undefined) {
        out[key] = cleaned;
      }
    }
    return out;
  } finally {
    seen.delete(value);
  }
}

function extractLocation(err, canonicalRoot) {
  if (!err || typeof err.stack !== "string") return null;
  const lines = err.stack.split("\n");
  for (const line of lines) {
    const match =
      line.match(/\((file:\/\/[^)]+|\/[^)]+|[A-Za-z]:\\[^)]+):(\d+):(\d+)\)/) ||
      line.match(/at (file:\/\/\S+|\/\S+|[A-Za-z]:\\\S+):(\d+):(\d+)/);
    if (!match) continue;
    let filePath = match[1];
    if (filePath.startsWith("file://")) {
      try {
        filePath = fileURLToPath(filePath);
      } catch {
        continue;
      }
    }
    if (filePath.endsWith("fallow-code-worker.mjs")) continue;
    if (canonicalRoot && !filePath.startsWith(canonicalRoot)) {
      // Prefer frames inside the project; keep scanning if outside.
      continue;
    }
    return {
      path: filePath,
      line: Number(match[2]),
      col: Number(match[3]),
    };
  }
  return null;
}

function classifyHint(err) {
  const msg = String(err?.message ?? "");
  const code = String(err?.code ?? "");
  if (code === "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX") {
    return "Node native TypeScript stripping accepts erasable syntax only. Replace enums, runtime namespaces, or parameter properties with plain objects or `as const`.";
  }
  if (code === "ERR_MODULE_NOT_FOUND") {
    const match = msg.match(/Cannot find module '([^']+)'/);
    const missingPath = match?.[1] ?? "";
    if (missingPath && !/\.[cm]?[jt]sx?$/.test(missingPath) && !missingPath.endsWith(".json")) {
      const base = path.basename(missingPath);
      return `Node native ESM imports require an explicit file extension (for example './${base}.ts').`;
    }
  }
  if (err instanceof SyntaxError && /does not provide an export named/.test(msg)) {
    return "Import TypeScript types with `import type { ... }` when using native TypeScript stripping.";
  }
  return null;
}

async function handleEvalConfig(req, runtimeInfo) {
  const canonicalRoot = fs.realpathSync(req.root);
  const canonicalConfig = fs.realpathSync(req.config_path);
  const configRelPath = normalizePosix(path.relative(canonicalRoot, canonicalConfig));

  trackedModules.clear();
  trackedModules.add(canonicalConfig);
  bareImportSeen = false;
  activeFallbackRoots = Array.isArray(req.fallback_roots) ? req.fallback_roots : [];

  const recordedFiles = new Map();
  const recordedGlobs = new Map();
  const recordedEnv = new Map();

  const ctx = Object.freeze({
    root: canonicalRoot,
    configPath: canonicalConfig,
    fallowVersion: req.fallow_version ?? hostFallowVersion,
    runtime: Object.freeze({ ...runtimeInfo }),
    workspaces: Object.freeze(
      Array.isArray(req.workspaces)
        ? req.workspaces.map((w) => Object.freeze({ name: w.name, root: w.root }))
        : [],
    ),
    env: Object.freeze(createEnvApi(recordedEnv)),
    fs: Object.freeze(createFsApi(canonicalRoot, recordedFiles, recordedGlobs)),
  });

  try {
    const modUrl = pathToFileURL(canonicalConfig).href;
    const mod = await import(modUrl);
    if (!("default" in mod) || mod.default === undefined || mod.default === null) {
      sendFrame({
        kind: "error",
        id: req.id,
        code: "invalid_export",
        message: "Config module must have a default export (an object or factory function).",
      });
      return;
    }

    let rawConfig = mod.default;
    if (typeof rawConfig === "function") {
      rawConfig = await rawConfig(ctx);
    }
    if (!rawConfig || typeof rawConfig !== "object" || Array.isArray(rawConfig)) {
      sendFrame({
        kind: "error",
        id: req.id,
        code: "invalid_export",
        message: "Config default export must evaluate to a plain object.",
      });
      return;
    }

    const working = { ...rawConfig };
    const manifestRules = [];
    if ("customRules" in working) {
      if (working.customRules !== undefined) {
        if (!Array.isArray(working.customRules)) {
          sendFrame({
            kind: "error",
            id: req.id,
            code: "invalid_export",
            message: "`customRules` must be an array of rule definitions.",
          });
          return;
        }
        for (const rule of working.customRules) {
          if (!rule || typeof rule !== "object") continue;
          manifestRules.push({
            namespace: String(rule.namespace ?? ""),
            id: String(rule.id ?? ""),
            severity: rule.severity ?? "error",
            files: Array.isArray(rule.files) ? rule.files.map(String) : [],
            exclude: Array.isArray(rule.exclude) ? rule.exclude.map(String) : [],
          });
        }
      }
      delete working.customRules;
    }

    await resolveFrameworkPlugins(working, ctx, configRelPath);
    const cleanedConfig = sanitizeJsonValue(working, "config", new Set());

    const moduleEntries = [];
    for (const modPath of [...trackedModules].toSorted()) {
      try {
        const bytes = await fsp.readFile(modPath);
        moduleEntries.push({ path: modPath, sha256: sha256Hex(bytes) });
      } catch {
        moduleEntries.push({ path: modPath, sha256: null });
      }
    }

    const fileEntries = [...recordedFiles.entries()]
      .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([filePath, hash]) => ({ path: filePath, sha256: hash }));

    const globEntries = [...recordedGlobs.entries()]
      .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([pattern, hash]) => ({ pattern, sha256: hash }));

    sendFrame({
      kind: "eval_result",
      id: req.id,
      config: cleanedConfig,
      manifest: {
        rules: manifestRules,
      },
      inputs: {
        modules: moduleEntries,
        files: fileEntries,
        globs: globEntries,
        bare_imports: bareImportSeen,
      },
    });
  } catch (err) {
    const code = err?.fallowCode ?? "eval_failed";
    const hint = classifyHint(err);
    const location = extractLocation(err, canonicalRoot);
    sendFrame({
      kind: "error",
      id: req.id,
      code,
      message: err instanceof Error ? err.message : String(err),
      hint,
      location,
    });
  } finally {
    activeFallbackRoots = [];
  }
}

async function main() {
  const runtimeInfo = detectRuntime();
  const loadHook = tryRegisterModuleHooks();

  let buffer = "";
  let helloReceived = false;

  async function processLine(line) {
    const trimmed = line.trim();
    if (!trimmed) return;
    let msg;
    try {
      msg = JSON.parse(trimmed);
    } catch (err) {
      sendFrame({
        kind: "error",
        id: 0,
        code: "protocol",
        message: `invalid JSON request: ${err.message}`,
      });
      return;
    }

    if (msg.kind === "hello") {
      if (msg.protocol !== PROTOCOL_VERSION) {
        sendFrame({
          kind: "error",
          id: 0,
          code: "protocol",
          message: `protocol mismatch: host ${msg.protocol}, worker ${PROTOCOL_VERSION}`,
        });
        process.exit(2);
      }
      sessionNonce = String(msg.n ?? "");
      hostFallowVersion = String(msg.fallow_version ?? "");
      helloReceived = true;
      sendFrame({
        kind: "ready",
        protocol: PROTOCOL_VERSION,
        runtime: runtimeInfo,
        load_hook: loadHook,
      });
      return;
    }

    if (!helloReceived) {
      sendFrame({
        kind: "error",
        id: msg.id ?? 0,
        code: "protocol",
        message: "expected hello frame before request",
      });
      return;
    }

    if (msg.kind === "eval_config") {
      await handleEvalConfig(msg, runtimeInfo);
      return;
    }

    if (msg.kind === "shutdown") {
      process.exit(0);
    }

    sendFrame({
      kind: "error",
      id: msg.id ?? 0,
      code: "unsupported",
      message: `unsupported request kind '${String(msg.kind)}'`,
    });
  }

  let chain = Promise.resolve();
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => {
    buffer += chunk;
    let idx;
    while ((idx = buffer.indexOf("\n")) !== -1) {
      const line = buffer.slice(0, idx);
      buffer = buffer.slice(idx + 1);
      chain = chain.then(() => processLine(line));
    }
  });
  process.stdin.on("end", () => {
    chain.then(() => process.exit(125));
  });
}

main().catch((err) => {
  rawStderrWrite(`fallow-code-worker fatal: ${err?.stack ?? err}\n`);
  process.exit(1);
});
