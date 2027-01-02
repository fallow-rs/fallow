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
const { parse: parseFrame, stringify: stringifyFrame } = JSON;
const toWellFormed = String.prototype.toWellFormed
  ? Function.prototype.call.bind(String.prototype.toWellFormed)
  : null;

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
  return typeof value === "string" && toWellFormed ? toWellFormed(value) : value;
}

function sendFrame(payload) {
  const frame = { __proto__: null, n: sessionNonce, ...payload };
  // Start every frame with a leading newline so partial raw fd-1 writes from a
  // child process cannot glue onto the beginning of a protocol frame.
  rawStdoutWrite(`\n${stringifyFrame(frame, wellFormed)}\n`);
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
      const end = text.indexOf("*/", i + 2);
      if (end === -1) {
        // JSON.parse then rejects the truncated file.
        out += text.slice(i);
        break;
      }
      // The space keeps the tokens on both sides of the comment apart.
      out += " ";
      i = end + 2;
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

const MAX_GLOB_BRACE_DEPTH = 32;
const NFA_MATCH = 0;
const NFA_SPLIT = 1;
const NFA_LIT = 2;
const NFA_NON_SLASH = 3;
const NFA_ANY = 4;
const NFA_CLASS = 5;
const SLASH_CODE = 47;

/**
 * Parse a glob character-class body into single characters and valid ranges.
 * Inverted ranges such as `[z-a]` match nothing instead of throwing.
 */
function compileCharClass(body, negated) {
  const singles = [];
  const ranges = [];
  let i = 0;
  while (i < body.length) {
    if (i + 2 < body.length && body[i + 1] === "-") {
      const lo = body.charCodeAt(i);
      const hi = body.charCodeAt(i + 2);
      if (lo <= hi) {
        ranges.push([lo, hi]);
      }
      i += 3;
    } else {
      singles.push(body.charCodeAt(i));
      i += 1;
    }
  }
  return (code) => {
    let matched = singles.includes(code);
    if (!matched) {
      for (let r = 0; r < ranges.length; r += 1) {
        const [lo, hi] = ranges[r];
        if (code >= lo && code <= hi) {
          matched = true;
          break;
        }
      }
    }
    return negated ? !matched && code !== SLASH_CODE : matched;
  };
}

function addNfaState(states, state) {
  const id = states.length;
  states.push(state);
  return id;
}

/**
 * Compile a glob fragment into Thompson NFA states leading into `targetState`.
 */
function compileGlobFragment(states, norm, targetState, braceDepth) {
  const atoms = [];
  let i = 0;
  const len = norm.length;
  while (i < len) {
    const ch = norm[i];
    if (ch === "*") {
      if (norm[i + 1] === "*") {
        if (norm[i + 2] === "/") {
          atoms.push({ type: "dir_star" });
          i += 3;
        } else {
          atoms.push({ type: "any_star" });
          i += 2;
        }
      } else {
        atoms.push({ type: "seg_star" });
        i += 1;
      }
    } else if (ch === "?") {
      atoms.push({ type: "non_slash" });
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
        const body = norm.slice(i + 1 + (negated ? 1 : 0), j);
        atoms.push({ type: "class", pred: compileCharClass(body, negated) });
        i = j + 1;
      } else {
        atoms.push({ type: "lit", code: ch.charCodeAt(0) });
        i += 1;
      }
    } else if (ch === "{") {
      const close = findMatchingBrace(norm, i);
      if (close > i) {
        if (braceDepth >= MAX_GLOB_BRACE_DEPTH) {
          throw new Error("ctx.fs.glob pattern exceeds maximum brace nesting depth");
        }
        atoms.push({ type: "brace", parts: splitBraceParts(norm.slice(i + 1, close)) });
        i = close + 1;
      } else {
        atoms.push({ type: "lit", code: ch.charCodeAt(0) });
        i += 1;
      }
    } else {
      atoms.push({ type: "lit", code: ch.charCodeAt(0) });
      i += 1;
    }
  }

  let next = targetState;
  for (let idx = atoms.length - 1; idx >= 0; idx -= 1) {
    const atom = atoms[idx];
    if (atom.type === "lit") {
      next = addNfaState(states, { kind: NFA_LIT, ch: atom.code, next });
    } else if (atom.type === "non_slash") {
      next = addNfaState(states, { kind: NFA_NON_SLASH, next });
    } else if (atom.type === "class") {
      next = addNfaState(states, { kind: NFA_CLASS, pred: atom.pred, next });
    } else if (atom.type === "seg_star") {
      const split = addNfaState(states, { kind: NFA_SPLIT, targets: [next] });
      const step = addNfaState(states, { kind: NFA_NON_SLASH, next: split });
      states[split].targets.push(step);
      next = split;
    } else if (atom.type === "any_star") {
      const split = addNfaState(states, { kind: NFA_SPLIT, targets: [next] });
      const step = addNfaState(states, { kind: NFA_ANY, next: split });
      states[split].targets.push(step);
      next = split;
    } else if (atom.type === "dir_star") {
      const slash = addNfaState(states, { kind: NFA_LIT, ch: SLASH_CODE, next });
      const loop = addNfaState(states, { kind: NFA_SPLIT, targets: [slash] });
      const any = addNfaState(states, { kind: NFA_ANY, next: loop });
      states[loop].targets.push(any);
      next = addNfaState(states, { kind: NFA_SPLIT, targets: [next, loop] });
    } else if (atom.type === "brace") {
      const targets = atom.parts.map((part) =>
        compileGlobFragment(states, part, next, braceDepth + 1),
      );
      next = addNfaState(states, { kind: NFA_SPLIT, targets });
    }
  }
  return next;
}

/**
 * Compile a Fallow-style glob pattern (single `*` stays inside one path
 * segment, `**` crosses directories, `{a,b}` alternation, `[abc]` character
 * classes, `?` single char) to a linear-time Thompson NFA matcher over POSIX
 * root-relative paths.
 */
function compileGlob(pattern) {
  const norm = pattern.replace(/\\/g, "/").replace(/^\.\//, "");
  const states = [];
  const matchState = addNfaState(states, { kind: NFA_MATCH });
  const startState = compileGlobFragment(states, norm, matchState, 0);
  const visited = new Int32Array(states.length);
  const stack = [];
  let stamp = 0;
  let current = [];
  let nextSet = [];

  function nextStamp() {
    stamp += 1;
    if (stamp === 0x7fffffff) {
      visited.fill(0);
      stamp = 1;
    }
  }

  function addEpsilon(list, stateId) {
    stack.push(stateId);
    while (stack.length > 0) {
      const id = stack.pop();
      if (visited[id] === stamp) continue;
      visited[id] = stamp;
      const st = states[id];
      if (st.kind === NFA_SPLIT) {
        for (let t = 0; t < st.targets.length; t += 1) {
          stack.push(st.targets[t]);
        }
      } else {
        list.push(id);
      }
    }
  }

  return {
    test(str) {
      nextStamp();
      current.length = 0;
      addEpsilon(current, startState);
      for (let i = 0; i < str.length && current.length > 0; i += 1) {
        const code = str.charCodeAt(i);
        nextStamp();
        nextSet.length = 0;
        for (let c = 0; c < current.length; c += 1) {
          const st = states[current[c]];
          if (
            (st.kind === NFA_LIT && code === st.ch) ||
            (st.kind === NFA_NON_SLASH && code !== SLASH_CODE) ||
            st.kind === NFA_ANY ||
            (st.kind === NFA_CLASS && st.pred(code))
          ) {
            addEpsilon(nextSet, st.next);
          }
        }
        const swap = current;
        current = nextSet;
        nextSet = swap;
      }
      return current.includes(matchState);
    },
  };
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

// Match Rust `fallow_io::read_guard::DEFAULT_MAX_READ_BYTES` (16 MiB) so
// memoization hashes stay aligned between worker reads and host invalidation.
const MAX_CTX_READ_BYTES = 16 * 1024 * 1024;

function hashFileStreaming(target) {
  return new Promise((resolve, reject) => {
    const hash = crypto.createHash("sha256");
    const stream = fs.createReadStream(target);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("end", () => resolve(hash.digest("hex")));
    stream.on("error", reject);
  });
}

function createFsApi(canonicalRoot, recordedFiles, recordedGlobs, isSealed) {
  function assertOpen(method) {
    if (isSealed()) {
      throw new Error(
        `ctx.fs.${method}() cannot be called after config evaluation (for example inside a custom rule's check()). Read files in the config factory and close over the values instead.`,
      );
    }
  }

  function outsideRoot(rel) {
    return rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel);
  }

  async function verifyAncestorsInsideRoot(resolved, relPath) {
    let cursor = path.dirname(resolved);
    while (true) {
      try {
        const realAncestor = await fsp.realpath(cursor);
        if (outsideRoot(path.relative(canonicalRoot, realAncestor))) {
          throw new Error(`ctx.fs path '${relPath}' links outside the project root`);
        }
        return;
      } catch (err) {
        if (!err || err.code !== "ENOENT") throw err;
        try {
          const lstat = await fsp.lstat(cursor);
          if (lstat.isSymbolicLink()) {
            throw new Error(`ctx.fs path '${relPath}' links outside the project root`, {
              cause: err,
            });
          }
        } catch (lstatErr) {
          if (!lstatErr || lstatErr.code !== "ENOENT") throw lstatErr;
        }
        const parent = path.dirname(cursor);
        if (parent === cursor) {
          throw new Error(`ctx.fs path '${relPath}' resolves outside the project root`, {
            cause: err,
          });
        }
        cursor = parent;
      }
    }
  }

  async function resolveInsideRoot(relPath) {
    if (typeof relPath !== "string" || relPath.length === 0) {
      throw new Error("ctx.fs path must be a non-empty relative path");
    }
    if (path.isAbsolute(relPath)) {
      throw new Error(`ctx.fs path '${relPath}' must be relative to the project root`);
    }
    const resolved = path.resolve(canonicalRoot, relPath);
    const rel = path.relative(canonicalRoot, resolved);
    if (outsideRoot(rel)) {
      throw new Error(`ctx.fs path '${relPath}' resolves outside the project root`);
    }
    try {
      const real = await fsp.realpath(resolved);
      const realRel = path.relative(canonicalRoot, real);
      if (outsideRoot(realRel)) {
        throw new Error(`ctx.fs path '${relPath}' links outside the project root`);
      }
      return real;
    } catch (err) {
      if (err && err.code === "ENOENT") {
        try {
          const lstat = await fsp.lstat(resolved);
          if (lstat.isSymbolicLink()) {
            throw new Error(`ctx.fs path '${relPath}' links outside the project root`, {
              cause: err,
            });
          }
        } catch (lstatErr) {
          if (!lstatErr || lstatErr.code !== "ENOENT") throw lstatErr;
        }
        await verifyAncestorsInsideRoot(resolved, relPath);
        return resolved;
      }
      throw err;
    }
  }

  return {
    async readText(relPath) {
      assertOpen("readText");
      const target = await resolveInsideRoot(relPath);
      const openFlags = fs.constants.O_RDONLY | (fs.constants.O_NONBLOCK || 0);
      let fh;
      try {
        fh = await fsp.open(target, openFlags);
      } catch (err) {
        if (err && err.code === "ENOENT") {
          recordedFiles.set(target, null);
          return undefined;
        }
        throw err;
      }
      try {
        const stat = fs.fstatSync(fh.fd);
        if (!stat.isFile()) {
          throw new Error(`ctx.fs.readText('${relPath}') requires a regular file`);
        }
        if (stat.size > MAX_CTX_READ_BYTES) {
          throw new Error(
            `ctx.fs.readText('${relPath}') exceeds the ${MAX_CTX_READ_BYTES}-byte limit`,
          );
        }
        const bytes = await fh.readFile();
        if (bytes.length > MAX_CTX_READ_BYTES) {
          throw new Error(
            `ctx.fs.readText('${relPath}') exceeds the ${MAX_CTX_READ_BYTES}-byte limit`,
          );
        }
        recordedFiles.set(target, sha256Hex(bytes));
        return bytes.toString("utf8");
      } finally {
        await fh.close();
      }
    },

    async readJson(relPath) {
      assertOpen("readJson");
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
      assertOpen("exists");
      const target = await resolveInsideRoot(relPath);
      try {
        const stat = await fsp.stat(target);
        if (stat.isFile()) {
          recordedFiles.set(target, await hashFileStreaming(target));
        } else if (stat.isDirectory()) {
          recordedFiles.set(target, "dir");
        } else {
          throw new Error(
            `ctx.fs.exists('${relPath}') supports only regular files and directories`,
          );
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
      assertOpen("glob");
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

function createEnvApi(recordedEnv, isSealed, initialEnv) {
  return {
    get(name) {
      if (isSealed()) {
        throw new Error(
          "ctx.env.get() cannot be called after config evaluation (for example inside a custom rule's check()). Read ctx.env.get() in the config factory and close over the value instead.",
        );
      }
      if (typeof name !== "string" || name.length === 0) {
        return undefined;
      }
      let value;
      if (typeof globalThis.Deno !== "undefined" && globalThis.Deno?.env?.get) {
        value = globalThis.Deno.env.get(name);
      } else {
        value = process.env[name];
      }
      // Record the host environment value from before the config imported any
      // module (for example `dotenv/config`), so host memo checks compare
      // against the environment the host process actually sees.
      const hostValue = Object.prototype.hasOwnProperty.call(initialEnv, name)
        ? initialEnv[name]
        : undefined;
      recordedEnv.set(
        name,
        hostValue === undefined ? null : sha256Hex(Buffer.from(String(hostValue))),
      );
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
        // A plain assignment to the key `__proto__` changes the prototype.
        Object.defineProperty(out, key, {
          value: cleaned,
          enumerable: true,
          writable: true,
          configurable: true,
        });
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

const MAX_HOST_QUERY_FRAMES = 256;
const MAX_QUERIES_PER_FRAME = 64;

let loadedCustomRules = [];
let loadedCanonicalRoot = "";
let loadedWorkspaces = Object.freeze([]);
let nextHostQueryId = 1;
const pendingHostQueries = new Map();

function normalizeRuleFinding(rule, raw, canonicalRoot) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error(`custom rule '${rule.namespace}/${rule.id}' reported a non-object finding`);
  }
  if (typeof raw.path !== "string" || raw.path.trim().length === 0) {
    throw new Error(`custom rule '${rule.namespace}/${rule.id}' reported a finding without a path`);
  }
  let relPath = normalizePosix(raw.path);
  if (path.isAbsolute(raw.path)) {
    relPath = normalizePosix(path.relative(canonicalRoot, raw.path));
  } else {
    relPath = relPath.replace(/^\.\//, "");
  }
  const line =
    typeof raw.line === "number" && Number.isFinite(raw.line) && raw.line >= 1
      ? Math.min(0xffffffff, Math.floor(raw.line))
      : 1;
  const col =
    typeof raw.col === "number" && Number.isFinite(raw.col) && raw.col >= 0
      ? Math.min(0xffffffff, Math.floor(raw.col))
      : 0;
  return {
    namespace: rule.namespace,
    id: rule.id,
    path: relPath,
    line,
    col,
    matched: raw.matched === undefined || raw.matched === null ? null : String(raw.matched),
    message:
      raw.message === undefined || raw.message === null
        ? (rule.message ?? null)
        : String(raw.message),
  };
}

async function handleEvalConfig(req, runtimeInfo) {
  // The root check of `ctx.fs` compares these paths with `fsp.realpath` results.
  // Plain `fs.realpathSync` keeps Windows short names (`RUNNER~1`) and `\\?\`
  // prefixes that the native call resolves, so files in the root look outside it.
  const canonicalRoot = fs.realpathSync.native(req.root);
  const canonicalConfig = fs.realpathSync.native(req.config_path);
  const configRelPath = normalizePosix(path.relative(canonicalRoot, canonicalConfig));

  trackedModules.clear();
  trackedModules.add(canonicalConfig);
  bareImportSeen = false;
  activeFallbackRoots = Array.isArray(req.fallback_roots) ? req.fallback_roots : [];
  loadedCustomRules = [];
  loadedCanonicalRoot = canonicalRoot;

  const recordedFiles = new Map();
  const recordedGlobs = new Map();
  const recordedEnv = new Map();
  const initialEnv =
    typeof globalThis.Deno !== "undefined" && globalThis.Deno?.env?.toObject
      ? globalThis.Deno.env.toObject()
      : { ...process.env };
  let evalSealed = false;
  const isSealed = () => evalSealed;

  const workspaces = Object.freeze(
    Array.isArray(req.workspaces)
      ? req.workspaces.map((w) => Object.freeze({ name: w.name, root: w.root }))
      : [],
  );
  loadedWorkspaces = workspaces;

  const ctx = Object.freeze({
    root: canonicalRoot,
    configPath: canonicalConfig,
    fallowVersion: req.fallow_version ?? hostFallowVersion,
    runtime: Object.freeze({ ...runtimeInfo }),
    workspaces,
    env: Object.freeze(createEnvApi(recordedEnv, isSealed, initialEnv)),
    fs: Object.freeze(createFsApi(canonicalRoot, recordedFiles, recordedGlobs, isSealed)),
  });

  async function collectInputs() {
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

    const envEntries = [...recordedEnv.entries()]
      .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([name, hash]) => ({ name, sha256: hash }));

    return {
      modules: moduleEntries,
      files: fileEntries,
      globs: globEntries,
      env: envEntries,
      bare_imports: bareImportSeen,
    };
  }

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
        for (let i = 0; i < working.customRules.length; i += 1) {
          const rule = working.customRules[i];
          if (!rule || typeof rule !== "object" || Array.isArray(rule)) {
            sendFrame({
              kind: "error",
              id: req.id,
              code: "invalid_export",
              message: `\`customRules[${i}]\` must be a rule object.`,
            });
            return;
          }
          if (typeof rule.check !== "function") {
            sendFrame({
              kind: "error",
              id: req.id,
              code: "invalid_export",
              message: `\`customRules[${i}]\` (${String(rule.namespace ?? "")}/${String(rule.id ?? "")}) must define a \`check(ctx)\` function.`,
            });
            return;
          }
          const severity =
            rule.severity === undefined || rule.severity === null ? null : String(rule.severity);
          if (severity !== null && !["error", "warn", "off"].includes(severity)) {
            sendFrame({
              kind: "error",
              id: req.id,
              code: "invalid_export",
              message: `\`customRules[${i}].severity\` must be "error", "warn", or "off".`,
            });
            return;
          }
          if (
            rule.files !== undefined &&
            (!Array.isArray(rule.files) || rule.files.some((item) => typeof item !== "string"))
          ) {
            sendFrame({
              kind: "error",
              id: req.id,
              code: "invalid_export",
              message: `\`customRules[${i}].files\` must be an array of glob strings.`,
            });
            return;
          }
          if (
            rule.exclude !== undefined &&
            (!Array.isArray(rule.exclude) || rule.exclude.some((item) => typeof item !== "string"))
          ) {
            sendFrame({
              kind: "error",
              id: req.id,
              code: "invalid_export",
              message: `\`customRules[${i}].exclude\` must be an array of glob strings.`,
            });
            return;
          }
          const meta = {
            namespace: String(rule.namespace ?? ""),
            id: String(rule.id ?? ""),
            severity,
            files: Array.isArray(rule.files) ? rule.files : [],
            exclude: Array.isArray(rule.exclude) ? rule.exclude : [],
          };
          manifestRules.push(meta);
          loadedCustomRules.push({
            ...meta,
            message:
              rule.message === undefined || rule.message === null ? null : String(rule.message),
            check: rule.check,
          });
        }
      }
      delete working.customRules;
    }

    await resolveFrameworkPlugins(working, ctx, configRelPath);
    const cleanedConfig = sanitizeJsonValue(working, "config", new Set());

    sendFrame({
      kind: "eval_result",
      id: req.id,
      config: cleanedConfig,
      manifest: {
        rules: manifestRules,
      },
      inputs: await collectInputs(),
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
      inputs: await collectInputs(),
    });
  } finally {
    evalSealed = true;
    activeFallbackRoots = [];
  }
}

async function handleRunRules(req) {
  let framesSent = 0;
  let totalQueries = 0;
  let pendingBatch = [];
  let flushScheduled = false;

  function flushBatch() {
    flushScheduled = false;
    if (pendingBatch.length === 0) return;
    const batch = pendingBatch;
    pendingBatch = [];

    for (let offset = 0; offset < batch.length; offset += MAX_QUERIES_PER_FRAME) {
      const chunk = batch.slice(offset, offset + MAX_QUERIES_PER_FRAME);
      if (framesSent >= MAX_HOST_QUERY_FRAMES) {
        const limitErr = new Error(
          `custom rules exceeded the ${MAX_HOST_QUERY_FRAMES}-frame host query limit`,
        );
        for (const item of chunk) {
          item.reject(limitErr);
        }
        continue;
      }
      framesSent += 1;
      const qid = nextHostQueryId;
      nextHostQueryId += 1;
      const promise = new Promise((resolve, reject) => {
        pendingHostQueries.set(qid, { resolve, reject });
      });
      try {
        sendFrame({
          kind: "host_query",
          id: qid,
          request: req.id,
          queries: chunk.map((item) => ({ op: item.op, params: item.params })),
        });
      } catch (err) {
        pendingHostQueries.delete(qid);
        for (const item of chunk) {
          item.reject(err instanceof Error ? err : new Error(String(err)));
        }
        continue;
      }
      void (async () => {
        try {
          const results = await promise;
          for (let i = 0; i < chunk.length; i += 1) {
            const entry = results[i];
            if (
              entry &&
              typeof entry === "object" &&
              typeof entry.__fallow_query_error === "string"
            ) {
              chunk[i].reject(new Error(entry.__fallow_query_error));
            } else {
              chunk[i].resolve(entry);
            }
          }
        } catch (err) {
          for (const item of chunk) {
            item.reject(err);
          }
        }
      })();
    }
  }

  function batchQuery(op, params) {
    totalQueries += 1;
    return new Promise((resolve, reject) => {
      pendingBatch.push({ op, params: params ?? {}, resolve, reject });
      if (!flushScheduled) {
        flushScheduled = true;
        queueMicrotask(flushBatch);
      }
    });
  }

  const graphApi = Object.freeze({
    modules: (filter) => batchQuery("graph.modules", filter ?? {}),
    importers: (targetPath, filter) =>
      batchQuery("graph.importers", { ...filter, path: targetPath }),
    imports: (targetPath, filter) => batchQuery("graph.imports", { ...filter, path: targetPath }),
    cycles: (filter) => batchQuery("graph.cycles", filter ?? {}),
    shortestPath: (from, to, options) => batchQuery("graph.shortestPath", { ...options, from, to }),
    impactClosure: (files) => batchQuery("graph.impactClosure", { files }),
    affectedWorkspaces: (files) => batchQuery("graph.affectedWorkspaces", { files }),
  });

  const factsApi = Object.freeze({
    imports: (filter) => batchQuery("facts.imports", filter ?? {}),
    exports: (filter) => batchQuery("facts.exports", filter ?? {}),
    callees: (filter) => batchQuery("facts.callees", filter ?? {}),
    dependencies: (filter) => batchQuery("facts.dependencies", filter ?? {}),
    complexity: (filter) => batchQuery("facts.complexity", filter ?? {}),
  });

  const requestedKeys =
    Array.isArray(req.rules) && req.rules.length > 0
      ? new Set(req.rules.map((r) => `${r.namespace}/${r.id}`))
      : null;

  const allFindings = [];
  const allStats = [];

  for (const rule of loadedCustomRules) {
    if (requestedKeys && !requestedKeys.has(`${rule.namespace}/${rule.id}`)) {
      continue;
    }
    const startMs = Date.now();
    const queriesBefore = totalQueries;
    const ruleFindings = [];
    const report = (finding) => {
      ruleFindings.push(normalizeRuleFinding(rule, finding, loadedCanonicalRoot));
    };
    const ruleCtx = Object.freeze({
      root: loadedCanonicalRoot,
      workspaces: loadedWorkspaces,
      graph: graphApi,
      facts: factsApi,
      report,
    });
    try {
      const returned = await rule.check(ruleCtx);
      if (Array.isArray(returned)) {
        for (const item of returned) {
          report(item);
        }
      }
    } catch (err) {
      const location = extractLocation(err, loadedCanonicalRoot);
      sendFrame({
        kind: "error",
        id: req.id,
        code: "rule_failed",
        message: `custom rule '${rule.namespace}/${rule.id}' failed: ${err instanceof Error ? err.message : String(err)}`,
        location,
      });
      return;
    }
    allFindings.push(...ruleFindings);
    allStats.push({
      namespace: rule.namespace,
      id: rule.id,
      ms: Date.now() - startMs,
      queries: totalQueries - queriesBefore,
    });
  }

  sendFrame({
    kind: "rules_result",
    id: req.id,
    findings: allFindings,
    stats: allStats,
  });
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
      msg = parseFrame(trimmed);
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

    if (msg.kind === "run_rules") {
      await handleRunRules(msg);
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
      const trimmed = line.trim();
      if (!trimmed) continue;
      let parsed = null;
      try {
        parsed = parseFrame(trimmed);
      } catch {
        // Defer malformed JSON handling to processLine so error framing stays uniform.
      }
      if (parsed && parsed.kind === "host_result") {
        const pending = pendingHostQueries.get(parsed.id);
        if (pending) {
          pendingHostQueries.delete(parsed.id);
          pending.resolve(Array.isArray(parsed.results) ? parsed.results : []);
        }
        continue;
      }
      if (parsed && parsed.kind === "shutdown") {
        process.exit(0);
      }
      chain = chain.then(() => processLine(line));
    }
  });
  process.stdin.on("end", () => {
    for (const pending of pendingHostQueries.values()) {
      pending.reject(new Error("host closed stdin while waiting for host_result"));
    }
    pendingHostQueries.clear();
    chain.then(() => process.exit(125));
  });
}

main().catch((err) => {
  rawStderrWrite(`fallow-code-worker fatal: ${err?.stack ?? err}\n`);
  process.exit(1);
});
