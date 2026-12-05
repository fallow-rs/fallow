// Generated from tools/mutation-runner/src/runtime/node-subprocess-preload.mjs. Do not edit.
import { reportChildHitsAtExit } from "./child-coverage.mjs";
import { installFallowMutation } from "./global.mjs";
import { serveOverlay } from "./overlay-hook.mjs";

// The node:test preload and the Vitest setup file add a `--require` flag of a
// start file to NODE_OPTIONS (see `subprocess-options.mjs`), so each Node
// process that a test starts loads this file. The start file puts the overlay
// path and the active mutant in a global before it loads this file, because
// the test environment has no Fallow variable. This file removes the global.
// In a dry run, the values also hold the token of the test that started this
// process, and this process gives its hits to that test at exit (see
// `child-coverage.mjs`). This process runs no test, so each hit is a
// module-scope hit of the runtime, and all of them belong to the test.
const PARAMS = Symbol.for("fallow.mutation.subprocessParams");
const params = globalThis[PARAMS] ?? {};
delete globalThis[PARAMS];
const mutation = installFallowMutation();
mutation.setActive(params.active ?? null);
const overlayPath = params.overlay ?? null;
const loaded = serveOverlay(overlayPath);
reportChildHitsAtExit(overlayPath, params.test ?? null, () => {
  const { hits, staticHits } = mutation.finishTest();
  return { hits: [...new Set([...hits, ...staticHits])], loaded: [...loaded] };
});
