// Generated from tools/mutation-runner/src/runtime/overlay-hook.mjs. Do not edit.
import { readFileSync, statSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { extname } from "node:path";
import { fileURLToPath } from "node:url";
import { compileFunction } from "node:vm";

import { readOverlay, realPath, recordOverlayError } from "./child.mjs";

const SCRIPT_FORMATS = new Set(["module", "commonjs", "module-typescript", "commonjs-typescript"]);
const JAVASCRIPT_FORMATS = new Set(["module", "commonjs"]);
// Node type stripping does not accept JSX, so a `.tsx` file is not here.
const TYPESCRIPT_EXTENSIONS = new Set([".ts", ".mts", ".cts"]);
const COMMONJS_LOAD_FORMATS = new Set([undefined, null, "commonjs"]);
const COMMONJS_PARAMETERS = ["exports", "require", "module", "__filename", "__dirname"];
const HASHBANG = /^#!.*/;
const IS_NODE_22 = process.versions.node.startsWith("22.");
const NULL_LOAD_SOURCE = /for the "source" from the "load" hook but got (?:null|undefined)\.?$/u;

const isNullCommonJsSource = (error, url, format) =>
  IS_NODE_22 &&
  error instanceof Error &&
  error.code === "ERR_INVALID_RETURN_PROPERTY_VALUE" &&
  url.startsWith("file:") &&
  COMMONJS_LOAD_FORMATS.has(format) &&
  NULL_LOAD_SOURCE.test(error.message);

/**
 * Calls `nextLoad`, supplying the file bytes when Node 22 rejects the nullish
 * source that the default async loader returns for a CommonJS file.
 *
 * Node 22.18 to 22.22 then run the file in the CommonJS wrapper of the ESM
 * loader. Its `require` has no `require.cache`, and it does not load JSON or a
 * file that a loader such as tsx compiles. Node 22.23 and later return the
 * source, so this fallback does not run there. The node-test runner refuses
 * Node before 22.23, so only a Vitest run on Node 22 gets here (#5909).
 */
const loadNext = (url, context, nextLoad) => {
  try {
    return nextLoad(url, context);
  } catch (error) {
    if (!isNullCommonJsSource(error, url, context.format)) throw error;
    return { format: "commonjs", source: readFileSync(fileURLToPath(url)), shortCircuit: true };
  }
};

/**
 * Calls `stripTypeScriptTypes` without its ExperimentalWarning. The warning
 * goes to stderr of the process, and a test can assert on that stream.
 */
export const stripTypes = (code) => {
  const emitWarning = process.emitWarning;
  process.emitWarning = () => {};
  try {
    const mode = process.features.typescript === "transform" ? "transform" : "strip";
    return stripTypeScriptTypes(code, { mode });
  } finally {
    process.emitWarning = emitWarning;
  }
};

/**
 * Throws when the code does not compile as a CommonJS module. A project loader
 * that compiles ESM-syntax TypeScript to CommonJS gives format `commonjs`, but
 * type stripping keeps `import` and `export` in the mutant.
 */
const assertCommonJs = (code) => {
  try {
    compileFunction(code.replace(HASHBANG, ""), COMMONJS_PARAMETERS);
  } catch (error) {
    throw new Error(
      `the project loader gives format \`commonjs\`, but the mutant does not compile as CommonJS (${error.message})`,
      { cause: error },
    );
  }
};

/**
 * Gives the source to serve for an overlay entry, as a Result. A TypeScript
 * target in a JavaScript format comes from a project loader that compiles
 * TypeScript before this hook. The hook replaces that output with the
 * mutant, so the hook strips the types of the mutant. The error names the
 * syntax that type stripping does not accept, for example an `enum`, or ESM
 * syntax in a mutant that the project loader gives as CommonJS.
 */
const serveTarget = (entry, format) => {
  const source = readFileSync(entry.target, "utf8");
  if (!JAVASCRIPT_FORMATS.has(format) || !TYPESCRIPT_EXTENSIONS.has(extname(entry.target))) {
    return { ok: true, source };
  }
  try {
    const stripped = stripTypes(source);
    if (format === "commonjs") assertCommonJs(stripped);
    return { ok: true, source: stripped };
  } catch (error) {
    return { ok: false, error: `Cannot serve the mutant of ${entry.source}: ${error.message}` };
  }
};

/**
 * Indexes the source file of each overlay entry by its size. A run with reach
 * selection has a copy of each reached file in the overlay, and each Node
 * child process of a test builds this index. So the index reads no file: a
 * lookup reads only the sources with the size of the loaded text, once.
 */
const indexSources = (overlay) => {
  const index = new Map();
  for (const [path, entry] of overlay) {
    const size = statSync(path).size;
    const candidates = index.get(size) ?? [];
    candidates.push({ path, entry, bytes: null });
    index.set(size, candidates);
  }
  return index;
};

/** The overlay entries in `index` whose source has the text `bytes`. */
const sourceMatches = (index, bytes) =>
  (index.get(bytes.length) ?? []).filter((candidate) => {
    candidate.bytes ??= readFileSync(candidate.path);
    return candidate.bytes.equals(bytes);
  });

/**
 * Serves the instrumented file of each overlay entry in place of its source
 * file. `onLoad(entry)` runs for each served file.
 *
 * A synchronous hook runs in this thread for `import` and `require`. It keeps
 * the format of the original file. For a TypeScript file in a TypeScript
 * format, Node strips the types as it does without the overlay. A project
 * loader that compiles TypeScript itself gives a JavaScript format, so the
 * hook strips the types of the mutant (see `serveTarget`).
 */
export const registerOverlayHook = (overlay, onLoad, onIncomplete) => {
  let sources;
  const overlayEntry = (url, result) => {
    if (!url.startsWith("file:")) return undefined;
    const path = realPath(fileURLToPath(url));
    const direct = overlay.get(path);
    if (direct !== undefined) return direct;
    if (!SCRIPT_FORMATS.has(result.format) || result.source == null) return undefined;
    sources ??= indexSources(overlay);
    const bytes = ArrayBuffer.isView(result.source)
      ? Buffer.from(result.source.buffer, result.source.byteOffset, result.source.byteLength)
      : Buffer.from(result.source);
    const matches = sourceMatches(sources, bytes);
    if (matches.length > 1) {
      const candidates = matches.map(({ entry }) => entry.source).join(", ");
      onIncomplete(`Ambiguous copied-source execution at ${path}: matches ${candidates}`);
    }
    return matches.length === 1 ? matches[0].entry : undefined;
  };
  registerHooks({
    load(url, context, nextLoad) {
      const result = loadNext(url, context, nextLoad);
      const entry = overlayEntry(url, result);
      if (entry === undefined) return result;
      const served = serveTarget(entry, result.format);
      if (!served.ok) {
        onIncomplete(served.error);
        return result;
      }
      onLoad(entry);
      return { ...result, source: served.source, shortCircuit: true };
    },
  });
};

/**
 * Serves the instrumented files of the overlay file in this process, and
 * gives the set of the source paths that the process loaded. A file that
 * the hook cannot serve for certain goes into the integrity log.
 */
export const serveOverlay = (overlayPath) => {
  const loaded = new Set();
  registerOverlayHook(
    readOverlay(overlayPath),
    (entry) => loaded.add(entry.source),
    (message) => recordOverlayError(overlayPath, message),
  );
  return loaded;
};
