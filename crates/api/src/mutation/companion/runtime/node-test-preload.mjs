// Generated from tools/mutation-runner/src/runtime/node-test-preload.mjs. Do not edit.
import { writeFileSync } from "node:fs";
import { afterEach, beforeEach } from "node:test";

import { createChildCoverage } from "./child-coverage.mjs";
import { installChildHooks } from "./child-hooks.mjs";
import { CHILD_ENV, HITS_DIAGNOSTIC, fileChildHitsPath, takeChildEnv } from "./child.mjs";
import { installFallowMutation } from "./global.mjs";
import { serveOverlay } from "./overlay-hook.mjs";
import { RECORD_LIMIT, encodeArgs } from "./replay-value.mjs";
import { setSubprocessPreload } from "./subprocess-options.mjs";

const SUBPROCESS_PRELOAD = new URL("./node-subprocess-preload.mjs", import.meta.url);

/**
 * Gives the child coverage of a dry run to the test hooks. Before each test,
 * the subprocess preload in NODE_OPTIONS gets the token of the test, so the
 * Node children of the test give their hits to it. Outside each test, the
 * preload gets the file token. At exit, after the `after` hooks, the process
 * writes the reports of the file token and the late reports of its test
 * tokens to one file, and the adapter reads it. The paths that a child loads
 * join `loaded`. A mutant run reads no hits, so it needs none.
 */
const childHooks = (preload, overlayPath, loaded) => {
  const coverage = createChildCoverage(overlayPath);
  const share = () => setSubprocessPreload(preload, { test: coverage.childToken() });
  share();
  process.on("exit", () => {
    const children = coverage.finishFile();
    if (children.hits.length === 0 && children.loaded.length === 0 && !children.lost) return;
    try {
      writeFileSync(fileChildHitsPath(overlayPath), JSON.stringify(children));
    } catch {
      // The exit code of the test file stays as it is.
    }
  });
  return {
    startTest: () => {
      coverage.startTest();
      share();
    },
    finishTest: () => {
      const children = coverage.finishTest();
      share();
      for (const source of children.loaded) loaded.add(source);
      return children.hits;
    },
  };
};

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
    children: active === null ? childHooks(preload.href, overlayPath, loaded) : null,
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
