// Generated from tools/mutation-runner/src/runtime/child-hooks.mjs. Do not edit.
import { appendFileSync } from "node:fs";

import { tailProbesPath } from "./child.mjs";
import { installFallowMutation } from "./global.mjs";

/**
 * Installs the runtime for one test file process and its test hooks. The
 * process loads one test file, so each module-scope hit belongs to this
 * file. The active mutant is set before the test file imports a source file.
 *
 * `report(row, context)` gets `{ hits, static_hits, overlap }` for each
 * finished test, with the argument of the `afterEach` hook. `overlap` is true
 * when tests ran at the same time (for example concurrent tests). The hits
 * then cannot name their test, so the adapter gives each test of the file
 * the hits of the file.
 *
 * `children` is the optional child coverage of the Node processes that a
 * test starts: `startTest()` runs before each test, and the hits that
 * `finishTest()` gives join the hits of the test.
 */
export const installChildHooks = ({
  active,
  loopBudgetMs = null,
  overlayPath,
  beforeEach,
  afterEach,
  report,
  children = null,
}) => {
  const mutation = installFallowMutation();
  mutation.startFile();
  mutation.setActive(active);
  mutation.setLoopBudget(loopBudgetMs);
  const reported = new Set();
  const reportLateProbe = (id) => {
    if (reported.has(id)) return;
    appendFileSync(tailProbesPath(overlayPath), `${id}\n`);
    reported.add(id);
  };
  let running = 0;
  let overlap = false;

  beforeEach(() => {
    running += 1;
    overlap ||= running > 1;
    children?.startTest();
    mutation.startTest();
  });

  // A rest parameter keeps the function length at 0. Bun reads a hook with a
  // parameter as a hook that waits for a `done` callback.
  afterEach((...args) => {
    running = Math.max(0, running - 1);
    // Setup is already in the first test report. After that report a probe
    // can fire in teardown or a timer without another hook to flush it.
    const { hits, staticHits } = mutation.finishTest(active === null ? reportLateProbe : null);
    const childHits = children?.finishTest() ?? [];
    report(
      { hits: [...new Set([...hits, ...childHits])], static_hits: staticHits, overlap },
      args[0],
    );
  });

  return {
    startFile: () => {
      if (running === 0) mutation.startFile();
    },
  };
};
