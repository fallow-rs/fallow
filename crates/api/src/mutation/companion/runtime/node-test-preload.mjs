// Generated from tools/mutation-runner/src/runtime/node-test-preload.mjs. Do not edit.
import { afterEach, beforeEach } from "node:test";

import { createChildHooks } from "./child-coverage.mjs";
import { installChildHooks } from "./child-hooks.mjs";
import { CHILD_ENV, HITS_DIAGNOSTIC, takeChildEnv } from "./child.mjs";
import { installFallowMutation } from "./global.mjs";
import { serveOverlay } from "./overlay-hook.mjs";
import { RECORD_LIMIT, encodeArgs } from "./replay-value.mjs";
import { setSubprocessPreload } from "./subprocess-options.mjs";

const SUBPROCESS_PRELOAD = new URL("./node-subprocess-preload.mjs", import.meta.url);

const start = (overlayPath) => {
  const active = takeChildEnv(CHILD_ENV.active);
  // The recorder starts before the test file loads, so the exports of each
  // source module get their wrap.
  const mutation = installFallowMutation();
  if (takeChildEnv(CHILD_ENV.record) === "1") mutation.startRecording(encodeArgs, RECORD_LIMIT);
  else mutation.stopRecording();
  const loaded = serveOverlay(overlayPath);
  // A Node process that a test starts (spawn, exec, execFile or fork) also
  // loads the instrumented files with the active mutant.
  const preload = new URL(SUBPROCESS_PRELOAD);
  preload.searchParams.set("overlay", overlayPath);
  if (active !== null) preload.searchParams.set("active", active);
  setSubprocessPreload(preload.href, {});
  // The diagnostic of a test follows its result event, with the same file,
  // line and column. The adapter joins the two.
  installChildHooks({
    overlayPath,
    active,
    beforeEach,
    afterEach,
    // Before each test, the subprocess preload in NODE_OPTIONS gets the
    // token of the test, so the Node children of the test give their hits to
    // it. A mutant run reads no hits, so it needs no token.
    children:
      active === null
        ? createChildHooks(overlayPath, loaded, (test) =>
            setSubprocessPreload(preload.href, { test }),
          )
        : null,
    report: (row, context) => {
      const args = mutation.takeRecords();
      context.diagnostic(
        `${HITS_DIAGNOSTIC}${JSON.stringify({ ...row, loaded: [...loaded], args })}`,
      );
    },
  });
};

// The node:test adapter starts one Node process for each test file with
// `--require` of this file. It runs before the test file loads. A process that
// a test starts with `fork()` inherits the `--require` but not the overlay
// variable. It is not a test process, so it gets no test hooks here. The
// subprocess preload in NODE_OPTIONS serves its files.
const overlayPath = takeChildEnv(CHILD_ENV.overlay);
if (overlayPath !== null) start(overlayPath);
