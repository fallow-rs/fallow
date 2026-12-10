import assert from "node:assert/strict";
import test from "node:test";

import { childProcessAdapter } from "../src/adapters/child-process.mjs";
import { groupRequestedTests } from "../src/adapters/common.mjs";

// The scheduler sends the covering tests of a mutant fastest first (issue
// #5315). The child-process runner must start the file processes in that
// order. A slow file with a name that sorts first must not run before the
// fast file that kills the mutant.

const SLOW = "test/a-slow.test.ts";
const FAST = "test/b-fast.test.ts";

const testOf = (file, name, status) => ({
  testId: `${file}::${name}`,
  name,
  parts: [name],
  line: 1,
  durationMs: 1,
  status,
  failureKind: status === "fail" ? "assertion" : null,
  error: null,
  hits: [],
});

const fileResult = (tests) => ({
  tests,
  staticHits: [],
  loaded: [],
  shared: false,
  timedOut: false,
  errors: [],
  durationMs: 1,
});

const fakeAdapter = () => {
  const started = [];
  const runFile = async (file, options) => {
    if (options.mutantId !== null) started.push(file);
    const status = options.mutantId !== null && file === FAST ? "fail" : "pass";
    return fileResult([testOf(file, file === FAST ? "fast" : "slow", status)]);
  };
  const adapter = childProcessAdapter({
    runnerName: "bun",
    init: { root: "/project", run_dir: "/project", path_map: {} },
    version: "0.0.0",
    testFiles: [SLOW, FAST],
    workDir: { remove: () => {} },
    runFile,
  });
  return { adapter, started };
};

test("a run starts the file processes in request order", async () => {
  const { adapter, started } = fakeAdapter();
  await adapter.dryRun({});
  const result = await adapter.run({
    mutant_id: "m1",
    test_ids: [`${FAST}::fast`, `${SLOW}::slow`],
    timeout_ms: 5000,
    bail: true,
  });
  assert.equal(result.status, "killed");
  assert.equal(result.killed_by, `${FAST}::fast`);
  assert.deepEqual(started, [FAST], "bail stops the run before the slow file");
});

test("a run without bail runs each file in request order", async () => {
  const { adapter, started } = fakeAdapter();
  await adapter.dryRun({});
  await adapter.run({
    mutant_id: "m1",
    test_ids: [`${FAST}::fast`, `${SLOW}::slow`],
    timeout_ms: 5000,
    bail: false,
  });
  assert.deepEqual(started, [FAST, SLOW]);
});

test("only a loop timeout on the first failing test sets loop_timeout", async () => {
  const seenBudgets = [];
  const makeAdapter = (resultsByFile) =>
    childProcessAdapter({
      runnerName: "node-test",
      init: { root: "/project", run_dir: "/project", path_map: {} },
      version: "0.0.0",
      testFiles: [FAST, SLOW],
      workDir: { remove: () => {} },
      runFile: async (file, options) => {
        if (options.mutantId !== null) seenBudgets.push(options.loopBudgetMs);
        const name = file === FAST ? "fast" : "slow";
        if (options.mutantId === null) return fileResult([testOf(file, name, "pass")]);
        return fileResult([{ ...testOf(file, name, "fail"), ...resultsByFile[file] }]);
      },
    });

  const nonLoopFirst = makeAdapter({
    [FAST]: { failureKind: "timeout", loopTimeout: false },
    [SLOW]: { failureKind: "timeout", loopTimeout: true },
  });
  await nonLoopFirst.dryRun({});
  const firstResult = await nonLoopFirst.run({
    mutant_id: "m1",
    test_ids: [`${FAST}::fast`, `${SLOW}::slow`],
    timeout_ms: 5000,
    loop_budget_ms: 300,
    bail: false,
  });
  assert.equal(firstResult.status, "timeout");
  assert.equal(firstResult.loop_timeout, undefined);
  assert.deepEqual(seenBudgets, [300, 300]);

  const loopFirst = makeAdapter({
    [FAST]: { failureKind: "timeout", loopTimeout: true },
    [SLOW]: { failureKind: "timeout", loopTimeout: false },
  });
  await loopFirst.dryRun({});
  const secondResult = await loopFirst.run({
    mutant_id: "m1",
    test_ids: [`${FAST}::fast`, `${SLOW}::slow`],
    timeout_ms: 5000,
    loop_budget_ms: 300,
    bail: false,
  });
  assert.equal(secondResult.status, "timeout");
  assert.equal(secondResult.loop_timeout, true);
});

test("the file groups keep the order of the first request of each file", () => {
  const index = new Map([
    ["z::1", { file: "z.test.ts", parts: ["1"] }],
    ["a::1", { file: "a.test.ts", parts: ["1"] }],
    ["z::2", { file: "z.test.ts", parts: ["2"] }],
  ]);
  const groups = groupRequestedTests(["z::1", "a::1", "z::2"], index);
  assert.deepEqual(
    groups.map(({ file, entries }) => [file, entries.map((entry) => entry.testId)]),
    [
      ["z.test.ts", ["z::1", "z::2"]],
      ["a.test.ts", ["a::1"]],
    ],
  );
});
