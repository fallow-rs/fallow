import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { join } from "node:path";
import test from "node:test";

import { createReusedPool } from "../src/adapters/vitest-reuse.mjs";
import { createAdapter } from "../src/adapters/vitest.mjs";
import { captureWorkerState, workerStateChanged } from "../src/runtime/worker-state.mjs";

let processes = [];

/** A fake Vitest pool worker: one emitter per process, with the sent messages. */
class FakeWorker extends EventEmitter {
  constructor() {
    super();
    this.sent = [];
    this.stopped = false;
    processes.push(this);
  }
  async start() {}
  async stop() {
    this.stopped = true;
    // A process reports its exit later, as a child process does.
    await new Promise((resolve) => setTimeout(resolve, 5));
    this.emit("exit", 0, null);
  }
  send(message) {
    this.sent.push(message.type);
    if (message.type === "start") {
      queueMicrotask(() =>
        this.emit("message", { type: "started", __vitest_worker_response__: true }),
      );
    }
  }
  deserialize(message) {
    return message;
  }
}

/**
 * Runs one Vitest run through the pool, as `PoolRunner` does. Vitest does not
 * wait for the stop of a run before it starts the next run, so the stop
 * promise is returned.
 */
const runOnce = async (pool, duringRun) => {
  const worker = pool.createPoolWorker({});
  const messages = [];
  const exits = [];
  worker.on("message", (message) => messages.push(worker.deserialize(message).type));
  worker.on("exit", () => exits.push("exit"));
  await worker.start();
  worker.send({ type: "start" });
  worker.send({ type: "run" });
  duringRun?.(processes.at(-1));
  worker.send({ type: "stop" });
  await new Promise((resolve) => setImmediate(resolve));
  const stopping = worker.stop();
  return { messages, exits, stopping };
};

test("consecutive runs share one process and the pool answers start and stop", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  const first = await runOnce(pool);
  await first.stopping;
  const second = await runOnce(pool);
  await second.stopping;
  assert.equal(processes.length, 1);
  assert.deepEqual(processes[0].sent, ["start", "run", "run"]);
  assert.deepEqual(first.messages, ["started", "stopped"]);
  assert.deepEqual(second.messages, ["started", "stopped"]);
  await pool.close();
});

test("test and suite hook timeouts end reused workers with pending promises", async (t) => {
  processes = [];
  const root = process.cwd();
  const index = { project: "", module: join(root, "a.test.js"), task: "a" };
  const testId = "a.test.js::waits";
  let mutant;
  const project = {
    name: index.project,
    config: { pool: "forks", setupFiles: [] },
    vite: { config: { plugins: [{ name: "fallow-mutation-overlay" }] } },
    provide(key, value) {
      if (key === "fallowActiveMutant") mutant = value;
    },
    createSpecification: (moduleId) => ({ project, moduleId }),
  };
  const vitest = {
    config: {},
    projects: [project],
    globTestSpecifications: () => [],
    close() {},
    async runTestSpecifications([spec]) {
      const pool = project.config.poolRunner;
      const errors = [];
      let result = { state: "passed" };
      let fallowPolluted = false;
      if (pool) {
        const { stopping } = await runOnce(pool, (worker) => {
          assert.equal(worker.pending, undefined);
          if (mutant === "clean") return;
          const baseline = captureWorkerState();
          worker.pending = new Promise(() => {});
          fallowPolluted = workerStateChanged(baseline);
          assert.equal(fallowPolluted, false);
          if (mutant !== "hook") {
            result = { state: "failed", errors: [new Error("Test timed out in 1000ms")] };
          } else {
            result = { state: "skipped" };
            errors.push(new Error("Hook timed out in 1000ms"));
          }
        });
        await stopping;
      }
      if (!pool && mutant === "test") {
        result = { state: "failed", errors: [new Error("Test timed out in 1000ms")] };
      }
      const task = {
        id: index.task,
        fullName: mutant === "renamed" ? "changed" : "waits",
        options: {},
        diagnostic: () => ({}),
        meta: () => ({ fallowPolluted }),
        result: () => result,
      };
      const children = { allTests: () => [task], allSuites: () => [] };
      return { testModules: [{ ...spec, children, errors: () => errors }] };
    },
  };
  const adapter = await createAdapter({ root, run_dir: root, path_map: {} }, () => ({
    version: "5.1.2",
    createVitest: () => vitest,
    workers: { forks: FakeWorker },
  }));
  t.after(() => adapter.close());
  adapter.adopt({ tests: [{ test_id: testId, index }] });
  const run = (mutant_id) =>
    adapter.run({
      mutant_id,
      test_ids: [testId],
      timeout_ms: 1000,
      bail: true,
      worker_mode: "reused",
      share_process: true,
    });
  assert.equal((await run("test")).status, "timeout");
  assert.equal(processes[0].stopped, true);
  const confirmed = await run("hook");
  assert.equal(confirmed.worker_mode, "isolated");
  assert.equal(confirmed.status, "survived");
  assert.deepEqual(
    confirmed.worker_runs.map((entry) => entry.worker_mode),
    ["reused", "isolated"],
  );
  assert.equal(
    confirmed.duration_ms,
    confirmed.worker_runs.reduce((sum, entry) => sum + entry.duration_ms, 0),
  );
  assert.equal(processes[1].stopped, true);
  assert.equal((await run("renamed")).status, "runtime_error");
  assert.equal(processes[2].stopped, true);
  assert.equal((await run("clean")).status, "survived");
  assert.equal(processes.length, 4);
});

test("the process ends after the run limit, and its exit does not reach the next run", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker, { maxRuns: 2 });
  await (
    await runOnce(pool)
  ).stopping;
  const second = await runOnce(pool);
  // The next run is active while the closed process still exits.
  const next = pool.createPoolWorker({});
  const exits = [];
  next.on("exit", () => exits.push("exit"));
  await next.start();
  await second.stopping;
  assert.equal(processes[0].stopped, true);
  assert.equal(processes.length, 2);
  assert.deepEqual(exits, [], "the closed process reported its exit to the next run");
  await next.stop();
  await pool.close();
});

test("a process that exits by itself is replaced, and the run sees the exit", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  const worker = pool.createPoolWorker({});
  const exits = [];
  worker.on("exit", () => exits.push("exit"));
  await worker.start();
  processes[0].emit("exit", 1, null);
  assert.deepEqual(exits, ["exit"]);
  await (
    await runOnce(pool)
  ).stopping;
  assert.equal(processes.length, 2);
  await pool.close();
});

test("another key closes the process", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  await pool.prepare("5000");
  await (
    await runOnce(pool)
  ).stopping;
  await pool.prepare("5000");
  await (
    await runOnce(pool)
  ).stopping;
  await pool.prepare("10000");
  await (
    await runOnce(pool)
  ).stopping;
  assert.equal(processes.length, 2);
  assert.equal(processes[0].stopped, true);
  await pool.close();
});

test("a run in another environment gets a new process", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  const node = pool.createPoolWorker({ environment: { name: "node", options: null } });
  await node.start();
  await node.stop();
  const jsdom = pool.createPoolWorker({ environment: { name: "jsdom", options: null } });
  await jsdom.start();
  assert.equal(processes.length, 2);
  assert.equal(processes[0].stopped, true);
  await pool.close();
});

test("the stopped reply reaches the runner that asked, after the next run started", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  const first = pool.createPoolWorker({});
  const replies = [];
  first.on("message", (message) => replies.push(first.deserialize(message).type));
  await first.start();
  first.send({ type: "start" });
  await new Promise((resolve) => setImmediate(resolve));
  first.send({ type: "stop" });
  const stopping = first.stop();
  const next = pool.createPoolWorker({});
  await next.start();
  await new Promise((resolve) => setImmediate(resolve));
  await stopping;
  assert.deepEqual(replies, ["started", "stopped"]);
  await pool.close();
});

test("a stop without a stop message ends the process", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  const worker = pool.createPoolWorker({});
  await worker.start();
  await worker.stop();
  assert.equal(processes[0].stopped, true);
  await (
    await runOnce(pool)
  ).stopping;
  assert.equal(processes.length, 2);
  await pool.close();
});

test("a message between runs makes the next run use a new process", async () => {
  processes = [];
  const pool = createReusedPool("fallow-reused-forks", FakeWorker);
  await (
    await runOnce(pool)
  ).stopping;
  processes[0].emit("message", { type: "late" });
  await (
    await runOnce(pool)
  ).stopping;
  assert.equal(processes.length, 2);
  assert.equal(processes[0].stopped, true);
  await pool.close();
});

test("includeTaskLocation is enabled only for dry runs and confirmation runs report worker_runs", async (t) => {
  processes = [];
  const root = process.cwd();
  const moduleId = join(root, "loc.test.js");
  const testId = "loc.test.js::adds";
  const observedLocations = [];
  let mutant = null;
  const project = {
    name: "",
    config: { pool: "forks", setupFiles: [] },
    vite: { config: { plugins: [{ name: "fallow-mutation-overlay" }] } },
    provide(key, value) {
      if (key === "fallowActiveMutant") mutant = value;
    },
    createSpecification: (id) => ({ project, moduleId: id }),
  };
  const spec = { project, moduleId };
  const vitest = {
    config: {},
    projects: [project],
    globTestSpecifications: () => [spec],
    close() {},
    async runTestSpecifications(specs) {
      observedLocations.push({
        root: vitest.config.includeTaskLocation,
        project: project.config.includeTaskLocation,
        pool: project.config.pool,
      });
      const failed = mutant === "m1";
      const task = {
        id: "t1",
        fullName: "adds",
        project,
        options: {},
        location: project.config.includeTaskLocation ? { line: 4 } : undefined,
        diagnostic: () => ({ duration: 1 }),
        meta: () => ({ fallowHits: ["m1"], fallowStaticHits: [], fallowLoaded: [] }),
        result: () =>
          failed
            ? {
                state: "failed",
                errors: [Object.assign(new Error("boom"), { name: "AssertionError" })],
              }
            : { state: "passed" },
      };
      const children = { allTests: () => [task], allSuites: () => [] };
      return {
        testModules: specs.map((s) => ({
          ...s,
          children,
          diagnostic: () => ({ duration: 1 }),
          meta: () => ({}),
          errors: () => [],
        })),
      };
    },
  };
  const adapter = await createAdapter({ root, run_dir: root, path_map: {} }, () => ({
    version: "5.1.2",
    createVitest: () => vitest,
    workers: { forks: FakeWorker },
  }));
  t.after(() => adapter.close());

  const dry = await adapter.dryRun({ test_files: [] });
  assert.equal(dry.tests[0].line, 4);
  assert.equal(observedLocations[0].root, true);
  assert.equal(observedLocations[0].project, true);

  const mode = await adapter.checkWorkers({ test_ids: [testId], timeout_ms: 1000 });
  assert.equal(mode.worker_mode, "isolated");
  assert.equal(observedLocations.length, 1, "a single file needs no check runs");

  const killed = await adapter.run({
    mutant_id: "m1",
    test_ids: [testId],
    timeout_ms: 1000,
    bail: true,
    worker_mode: "reused",
    share_process: true,
    confirm_reused_kills: true,
  });
  assert.equal(killed.status, "killed");
  assert.equal(killed.worker_mode, "isolated");
  assert.deepEqual(
    killed.worker_runs.map((entry) => entry.worker_mode),
    ["reused", "isolated"],
  );
  assert.equal(
    killed.duration_ms,
    killed.worker_runs.reduce((sum, entry) => sum + entry.duration_ms, 0),
  );
  for (const entry of observedLocations.slice(1)) {
    assert.equal(entry.root, false);
    assert.equal(entry.project, false);
  }
});

test("explicit project includeTaskLocation: true is preserved on mutant runs", async (t) => {
  processes = [];
  const root = process.cwd();
  const moduleId = join(root, "loc-explicit.test.js");
  const testId = "loc-explicit.test.js::reads location";
  const observedLocations = [];
  const project = {
    name: "",
    config: { pool: "forks", setupFiles: [], includeTaskLocation: true },
    vite: { config: { plugins: [{ name: "fallow-mutation-overlay" }] } },
    provide() {},
    createSpecification: (id) => ({ project, moduleId: id }),
  };
  const spec = { project, moduleId };
  const vitest = {
    config: { includeTaskLocation: true },
    projects: [project],
    globTestSpecifications: () => [spec],
    close() {},
    async runTestSpecifications(specs) {
      observedLocations.push({
        root: vitest.config.includeTaskLocation,
        project: project.config.includeTaskLocation,
      });
      const task = {
        id: "t1",
        fullName: "reads location",
        project,
        options: {},
        location: project.config.includeTaskLocation ? { line: 7 } : undefined,
        diagnostic: () => ({ duration: 1 }),
        meta: () => ({ fallowHits: ["m1"], fallowStaticHits: [], fallowLoaded: [] }),
        result: () => ({ state: "passed" }),
      };
      const children = { allTests: () => [task], allSuites: () => [] };
      return {
        testModules: specs.map((s) => ({
          ...s,
          children,
          diagnostic: () => ({ duration: 1 }),
          meta: () => ({}),
          errors: () => [],
        })),
      };
    },
  };
  const adapter = await createAdapter({ root, run_dir: root, path_map: {} }, () => ({
    version: "5.1.2",
    createVitest: () => vitest,
    workers: { forks: FakeWorker },
  }));
  t.after(() => adapter.close());

  const dry = await adapter.dryRun({ test_files: [] });
  assert.equal(dry.tests[0].line, 7);
  const result = await adapter.run({
    mutant_id: "m1",
    test_ids: [testId],
    timeout_ms: 1000,
    bail: true,
    worker_mode: "isolated",
  });
  assert.equal(result.status, "survived");
  assert.deepEqual(observedLocations, [
    { root: true, project: true },
    { root: true, project: true },
  ]);
});
