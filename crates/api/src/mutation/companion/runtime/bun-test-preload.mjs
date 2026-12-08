// Generated from tools/mutation-runner/src/runtime/bun-test-preload.mjs. Do not edit.
import { appendFileSync } from "node:fs";

import { afterEach, beforeEach } from "bun:test";

import { serveBunOverlay } from "./bun-overlay.mjs";
import { CHILD_ENV, readOverlay, takeChildEnv, writeChildToken } from "./child.mjs";
import { createChildHooks } from "./child-coverage.mjs";
import { installChildHooks } from "./child-hooks.mjs";

// The bun-test adapter starts one `bun test` process for each test file with
// `--preload` of this file. It runs before the test file loads.
const overlayPath = takeChildEnv(CHILD_ENV.overlay);
const active = takeChildEnv(CHILD_ENV.active);
const hitsFile = takeChildEnv(CHILD_ENV.hits);
const loaded = serveBunOverlay(readOverlay(overlayPath));

// In a dry run, the Bun children of a test read the child token of this
// process from a file (see `bun-subprocess-preload.mjs`). A mutant run reads
// no hits, so it needs no token.
const children =
  active === null && overlayPath !== null
    ? createChildHooks(overlayPath, loaded, (token) =>
        writeChildToken(overlayPath, process.pid, token),
      )
    : null;

// A Bun hook gets no test context. The adapter joins the lines to the test
// results by their order.
installChildHooks({
  overlayPath,
  active,
  beforeEach,
  afterEach,
  children,
  report: (row) => {
    if (hitsFile === null) return;
    appendFileSync(hitsFile, `${JSON.stringify({ ...row, loaded: [...loaded] })}\n`);
  },
});
