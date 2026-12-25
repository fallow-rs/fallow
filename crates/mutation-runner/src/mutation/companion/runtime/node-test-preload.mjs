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

/**
 * Prepares this process for test files: it installs the mutation runtime and
 * serves the files of the overlay. The result goes to `startTestFile`.
 */
export const prepareTestProcess = (overlayPath) => {
  const mutation = installFallowMutation();
  return { overlayPath, mutation, loaded: serveOverlay(overlayPath) };
};

/**
 * Sets the active mutant and registers the test hooks of one test file. Call
 * it before the file loads. `collectHits` adds the hits of the Node children
 * of each test, which only a run with no active mutant reads.
 */
export const startTestFile = (
  { overlayPath, mutation, loaded },
  { active, loopBudgetMs, collectHits },
) => {
  // A Node process that a test starts (spawn, exec, execFile or fork) also
  // loads the instrumented files with the active mutant.
  const preload = new URL(SUBPROCESS_PRELOAD);
  preload.searchParams.set("overlay", overlayPath);
  if (active !== null) preload.searchParams.set("active", active);
  setSubprocessPreload(preload.href, {});
  // `node:test` runs `afterEach` hooks in registration order, so a hook
  // registered here runs before a test file's own `afterEach` hooks. Deferring
  // `finishTest` to `context.after` keeps the loop budget active through
  // project `afterEach` and test `t.after` hooks while keeping the test's
  // diagnostic location.
  const afterTest = (callback) =>
    afterEach((context) => {
      if (typeof context?.after === "function") context.after(callback);
      else callback(context);
    });

  // The diagnostic of a test follows its result event, with the same file,
  // line and column. The adapter joins the two.
  installChildHooks({
    overlayPath,
    active,
    loopBudgetMs,
    beforeEach,
    afterEach: afterTest,
    // Before each test, the subprocess preload in NODE_OPTIONS gets the
    // token of the test, so the Node children of the test give their hits to
    // it.
    children: collectHits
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

const start = (overlayPath) => {
  const active = takeChildEnv(CHILD_ENV.active);
  const loopBudget = takeChildEnv(CHILD_ENV.loopBudget);
  const child = prepareTestProcess(overlayPath);
  // The recorder starts before the test file loads, so the exports of each
  // source module get their wrap.
  if (takeChildEnv(CHILD_ENV.record) === "1") {
    child.mutation.startRecording(encodeArgs, RECORD_LIMIT);
  } else {
    child.mutation.stopRecording();
  }
  startTestFile(child, {
    active,
    loopBudgetMs: loopBudget === null ? null : Number(loopBudget),
    collectHits: active === null,
  });
};

// The node:test adapter starts one Node process for each test file with
// `--require` of this file. It runs before the test file loads. A process that
// a test starts with `fork()` inherits the `--require` but not the overlay
// variable. It is not a test process, so it gets no test hooks here. The
// subprocess preload in NODE_OPTIONS serves its files. A unit child imports
// this module without the variable and calls the exports itself.
const overlayPath = takeChildEnv(CHILD_ENV.overlay);
if (overlayPath !== null) start(overlayPath);
