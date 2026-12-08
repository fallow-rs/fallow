// Generated from tools/mutation-runner/src/runtime/bun-subprocess-preload.mjs. Do not edit.
import { serveBunOverlay } from "./bun-overlay.mjs";
import { readChildToken, readOverlay, writeChildToken } from "./child.mjs";
import { reportChildHitsAtExit } from "./child-coverage.mjs";
import { installFallowMutation } from "./global.mjs";

// The bun-test adapter starts each `bun test` process with BUN_OPTIONS that
// preload a start file, which sets the values of this file and loads it.
// Bun reads BUN_OPTIONS in each `bun` process, and `Bun.spawn` gives a child
// the environment of the process start, so each Bun process that a test
// starts loads this file and serves the instrumented files with the active
// mutant (issue #6027).
//
// The values are `overlay`, `active` and `parent`, the process id of the
// companion. The test process itself also reads BUN_OPTIONS, before its own
// preload. Its parent is the companion, so this file does nothing there.
//
// `Bun.spawn` ignores a change of `process.env` after the start, so a token
// in the environment cannot name the running test. In a dry run, the test
// process writes the child token to a file with its process id as the name.
// This process reads the token of its parent, and writes it for its own
// children.
const PARAMS = Symbol.for("fallow.mutation.subprocessParams");
const params = globalThis[PARAMS] ?? {};
delete globalThis[PARAMS];

const start = (overlayPath) => {
  const mutation = installFallowMutation();
  mutation.setActive(params.active ?? null);
  const loaded = serveBunOverlay(readOverlay(overlayPath));
  const token = readChildToken(overlayPath, process.ppid);
  if (token !== null) writeChildToken(overlayPath, process.pid, token);
  reportChildHitsAtExit(overlayPath, token, () => {
    const { hits, staticHits } = mutation.finishTest();
    return { hits: [...new Set([...hits, ...staticHits])], loaded: [...loaded] };
  });
};

if (typeof params.overlay === "string" && params.parent !== String(process.ppid)) {
  start(params.overlay);
}
