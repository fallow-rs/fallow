// Generated from tools/mutation-runner/src/runtime/node-replay.mjs. Do not edit.
import { AsyncLocalStorage } from "node:async_hooks";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire, findPackageJSON } from "node:module";
import { pathToFileURL } from "node:url";
import { isModuleNamespaceObject } from "node:util/types";

import { installFallowMutation } from "./global.mjs";
import { runCall } from "./replay.mjs";

// The node:test adapter starts this file once for each replay call, so each
// call has a new process and new module instances. The subprocess preload in
// NODE_OPTIONS serves the instrumented files and sets the active mutant of
// the side, also for each Node process that the call starts. The arguments
// are the request file, the side and the result file.
const [requestPath, side, resultPath] = process.argv.slice(2);

/** True when Node loads the file through the CommonJS loader by default. */
const isCommonJsScope = (path) => {
  if (/\.m[jt]s$/u.test(path)) return false;
  if (/\.c[jt]s$/u.test(path)) return true;
  const manifest = findPackageJSON(pathToFileURL(path));
  return manifest === undefined || JSON.parse(readFileSync(manifest, "utf8")).type !== "module";
};

/** The value of `import()` for the exports of a module that `require()` gave. */
const asNamespace = (exports) => {
  if (isModuleNamespaceObject(exports)) return exports;
  const named =
    exports !== null && (typeof exports === "object" || typeof exports === "function")
      ? exports
      : {};
  return { ...named, default: exports };
};

const REQUIRE_FALLBACK = new Set(["ERR_REQUIRE_ASYNC_MODULE", "ERR_REQUIRE_ESM"]);

/**
 * Loads the source module the way a test file in its scope loads it. In a
 * CommonJS scope, `require()` loads it, so a require hook of the project,
 * such as `@babel/register`, compiles it. The ESM loader of `import()` does
 * not call that hook. A module that `require()` cannot load, for example one
 * with top-level await, loads through `import()`.
 */
const loadModule = async (path) => {
  if (isCommonJsScope(path)) {
    try {
      return asNamespace(createRequire(path)(path));
    } catch (error) {
      if (!REQUIRE_FALLBACK.has(error?.code)) throw error;
    }
  }
  return import(pathToFileURL(path).href);
};
const request = JSON.parse(readFileSync(requestPath, "utf8"));
const control = installFallowMutation();
control.enableContext(new AsyncLocalStorage());
const result = await runCall(request, side, {
  control,
  load: () => loadModule(request.module_path),
});
writeFileSync(resultPath, JSON.stringify(result));
// A timer or a socket of the call must not keep the process alive.
process.exit(0);
