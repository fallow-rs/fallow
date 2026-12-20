// Generated from tools/mutation-runner/src/runtime/node-subprocess-preload.mjs. Do not edit.
import { CHILD_TOKEN_ENV } from "./child.mjs";
import { reportChildHitsAtExit } from "./child-coverage.mjs";
import { installFallowMutation } from "./global.mjs";
import { serveOverlay } from "./overlay-hook.mjs";

// The node:test preload and the Vitest setup file add the subprocess preload
// to NODE_OPTIONS (see `subprocess-options.mjs`), so each Node process that a
// test starts loads this file. The overlay path and the active mutant come
// from a global that a `--require` start file sets, or from the query of the
// `--import` URL of this file, because the test environment has no Fallow
// variable. This file removes the global.
// The bun-test adapter also sets this preload in NODE_OPTIONS. Its values
// have no token, because one `bun test` process runs many tests. In a dry
// run, a Node child of a Bun test then takes the token from CHILD_TOKEN_ENV
// (see `bun-test-preload.mjs`). A mutant run has an active mutant and reads no
// hits, so a token that the environment keeps from a dry run does not count.
// In a dry run, the values also hold the token of the test that started this
// process, and this process gives its hits to that test at exit (see
// `child-coverage.mjs`). This process runs no test, so each hit is a
// module-scope hit of the runtime, and all of them belong to the test.
const PARAMS = Symbol.for("fallow.mutation.subprocessParams");
const params = globalThis[PARAMS] ?? Object.fromEntries(new URL(import.meta.url).searchParams);
delete globalThis[PARAMS];
const mutation = installFallowMutation();
mutation.setActive(params.active ?? null);
const overlayPath = params.overlay ?? null;
const loaded = serveOverlay(overlayPath);
const envToken = params.active === undefined ? process.env[CHILD_TOKEN_ENV] : undefined;
reportChildHitsAtExit(overlayPath, params.test ?? envToken ?? null, () => {
  const { hits, staticHits } = mutation.finishTest();
  return { hits: [...new Set([...hits, ...staticHits])], loaded: [...loaded] };
});
