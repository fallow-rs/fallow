// Generated from tools/mutation-runner/src/runtime/subprocess-options.mjs. Do not edit.
// This module has no static Node import, because the Vitest setup file loads
// it also in browser mode. Only a Node process calls its functions, so they
// take the Node modules from `process.getBuiltinModule`.

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");

const START_FILE_PREFIX = "fallow-subprocess-";
// A `--require` flag of an earlier call: a quoted path whose file name is a
// start file. Inside quotes, NODE_OPTIONS reads a backslash as an escape.
const EARLIER_REQUIRE = new RegExp(
  `(?:^|\\s+)--require="(?:[^"\\\\]|\\\\.)*${START_FILE_PREFIX}[0-9a-f]{16}\\.cjs"(?=\\s|$)`,
  "gu",
);
// A flag of the project that makes Node load the entry file through the ESM
// loader and that can register module hooks. NODE_OPTIONS also accepts a
// quoted flag.
const PROJECT_LOADER = /(?:^|\s)["']?(?:--import|--loader|--experimental-loader)(?:[=\s"']|$)/u;
const written = new Map();

const builtin = (name) => process.getBuiltinModule(name);

/**
 * Writes the start file of one preload URL, and gives its path. The start
 * file is CommonJS: it puts the query values of the URL in a global, and then
 * it loads the subprocess preload, which reads them. The file name is a hash
 * of the content, so a process writes each file once and never changes it.
 * The file goes next to the overlay file, so the run directory holds it.
 *
 * On Node 22, a `--require` preload also runs in the internal thread of the
 * async loader hooks that `module.register` starts. `registerHooks` throws
 * there, so the start file does nothing in that thread.
 *
 * The start file also does nothing in a Node version without
 * `registerHooks`. The bun-test adapter sets the preload for each Node child
 * of a test, and that child can run an older Node than the companion. The
 * preload imports `registerHooks`, so it would end the child with an error.
 * Bun has no `registerHooks`, but the Bun subprocess preload serves the files
 * with a Bun plugin, so the check passes in Bun.
 */
export const writeStartFile = (url) => {
  const { createHash } = builtin("node:crypto");
  const { existsSync, mkdirSync, renameSync, rmSync, writeFileSync } = builtin("node:fs");
  const { join } = builtin("node:path");
  const { fileURLToPath } = builtin("node:url");
  const { threadId } = builtin("node:worker_threads");
  const base = new URL(url);
  base.search = "";
  const preload = fileURLToPath(base);
  const params = Object.fromEntries(url.searchParams);
  const content = [
    'const hooksReady = process.versions.bun !== undefined || typeof require("node:module").registerHooks === "function";',
    'if (hooksReady && !require("node:worker_threads").isInternalThread) {',
    `  globalThis[Symbol.for("fallow.mutation.subprocessParams")] = ${JSON.stringify(params)};`,
    `  require(${JSON.stringify(preload)});`,
    "}",
    "",
  ].join("\n");
  const known = written.get(content);
  if (known !== undefined) return known;
  const hash = createHash("sha256").update(content).digest("hex").slice(0, 16);
  const dir = `${params.overlay}.preload`;
  const path = join(dir, `${START_FILE_PREFIX}${hash}.cjs`);
  if (!existsSync(path)) {
    mkdirSync(dir, { recursive: true });
    // Parallel test processes, and the worker threads of one process, can
    // write the same file. The rename makes each write complete before a
    // child can read it.
    const temporary = `${path}.${process.pid}-${threadId}.tmp`;
    writeFileSync(temporary, content);
    try {
      renameSync(temporary, path);
    } catch (error) {
      rmSync(temporary, { force: true });
      if (!existsSync(path)) throw error;
    }
  }
  written.set(content, path);
  return path;
};

/** True when `nodeOptions` has a loader flag of the project (see `subprocessPreloadFlag`). */
export const hasProjectLoader = (nodeOptions) => PROJECT_LOADER.test(nodeOptions);

/** The preload URL of `preload` with the query values of `params`; a null value is not added. */
const preloadUrl = (preload, params) => {
  const url = new URL(preload);
  for (const [name, value] of Object.entries(params)) {
    if (value !== null) url.searchParams.set(name, value);
  }
  return url;
};

/**
 * The NODE_OPTIONS flag that loads the subprocess preload with the query
 * values of `preload` and `params`, for a process whose other NODE_OPTIONS
 * are `nodeOptions`.
 *
 * The flag is `--require` of a start file, not `--import`. An `--import`
 * flag makes Node load the entry file of the process through the ESM loader,
 * and that loader does not call a require hook of the project, such as
 * `@babel/register`. A `--require` value is a path, so it cannot carry a
 * query. The start file carries the values instead. The path is quoted,
 * because a path can have a space.
 *
 * When `nodeOptions` has a loader flag of the project, Node uses the ESM
 * loader in any case. The flag is then `--import` of the preload URL, after
 * the loader flag. Node runs each `--require` before each `--import`, so a
 * `--require` would register the overlay hook first. A load hook of the
 * project would then run ahead of it and could serve the original file.
 */
export const subprocessPreloadFlag = (preload, params, nodeOptions) => {
  const url = preloadUrl(preload, params);
  if (hasProjectLoader(nodeOptions)) return `--import=${url.href}`;
  const path = writeStartFile(url);
  return `--require="${path.replace(/[\\"]/gu, "\\$&")}"`;
};

/**
 * Sets the subprocess preload in NODE_OPTIONS, so a Node process that a test
 * starts (spawn, exec, execFile or fork) loads the instrumented files.
 * `preload` is the preload URL with its base query, and `params` adds query
 * values; a null value is not added.
 *
 * The function first removes the flag of an earlier call, because a test
 * process keeps its environment from one test to the next. The existing
 * value comes first, so a loader of the project keeps its order.
 */
export const setSubprocessPreload = (preload, params) => {
  const base = escapeRegExp(preload.split("?", 1)[0]);
  const earlierImport = new RegExp(`(?:^|\\s+)--import=${base}(?:\\?\\S*)?(?=\\s|$)`, "gu");
  const current = (process.env.NODE_OPTIONS ?? "")
    .replace(EARLIER_REQUIRE, "")
    .replace(earlierImport, "")
    .trim();
  const flag = subprocessPreloadFlag(preload, params, current);
  process.env.NODE_OPTIONS = current ? `${current} ${flag}` : flag;
};
