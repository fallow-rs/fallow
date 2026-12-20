import assert from "node:assert/strict";
import test from "node:test";

import { runResult } from "../src/adapters/common.mjs";
import { testRunParts } from "../src/adapters/vitest.mjs";

test("a failed test decides before runner faults and host errors", () => {
  const result = (tests, runtimeError) =>
    runResult({
      mutantId: "m1",
      tests,
      runtimeError,
      errors: [{ origin: "module" }, { origin: "host" }],
      requestedCount: 1,
      durationMs: 1,
    });
  const failure = { test_id: "a", status: "fail" };
  assert.equal(result([failure], true).status, "killed");
  assert.equal(result([{ ...failure, failure_kind: "timeout" }], true).status, "timeout");
  assert.equal(result([], true).status, "runtime_error");
  assert.equal(result([], false).status, "host_failure");
});

test("Vitest recognizes worker errors by name, code or message prefix", () => {
  const module = {
    moduleId: "/project/a.test.ts",
    children: { allSuites: () => [] },
    errors: () => [
      { name: "WorkerExitedError", message: "lost" },
      { code: "ERR_IPC_CHANNEL_CLOSED", message: "lost" },
      { message: "Worker out of memory" },
      { message: "RPC timeout to worker" },
      { message: '[birpc] timeout on calling "run"' },
      { message: "[birpc] rpc is closed, cannot call" },
      { message: "Test failed because the worker exited" },
    ],
  };
  const errors = testRunParts.moduleErrors(module, "/project");
  assert.deepEqual(
    errors.map(({ origin }) => origin),
    ["host", "host", "host", "host", "host", "host", "module"],
  );
});
