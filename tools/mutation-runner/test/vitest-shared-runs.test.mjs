import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const FIRST = "shared/first.test.ts::adds";
const SECOND = "shared/second.test.ts::adds";
const LEAK_A = "leak/a.test.ts::marks the module";
const LEAK_B = "leak/b.test.ts::expects a fresh worker";
const STORE_A = "storeleak/a.test.ts::fills the store";
const STORE_B = "storeleak/b.test.ts::starts empty";
const MEMO = "reuse/memo.test.ts::doubles";
const EXIT = "reuse/exit.test.ts::stays";
const REGISTRY_A = "registry/a.test.ts::registers once";
const REGISTRY_B = "registry/b.test.ts::adds";
const PAIR_A = "pair/a.test.ts::runs before b";
const PAIR_B = "pair/b.test.ts::runs before a";
const ORDER_A = "order/a.test.ts::sets a global";
const ORDER_B = "order/b.test.ts::expects no run of a before it";
const HANG_A = "hang/a.test.ts::sets a global";
const HANG_B = ["first", "second", "third", "fourth"].map(
  (name) => `hang/b.test.ts::waits after a: ${name}`,
);
/** The test timeout of a check of the `hang` set. */
const HANG_TIMEOUT_MS = 1_000;
const CROSS_A = "crossset/a.test.ts::counts a run";
const CROSS_B = "crossset/b.test.ts::expects no run of a before it";
const NOHIT_FIRST = "nohit/first.test.ts::adds";
const NOHIT_PLAIN = "nohit/plain.test.ts::runs no source code";

const startProject = (packageName, configPath, env, options = {}) =>
  startFixture(
    createFixtureProject({ packageName, ...options }),
    startCompanion(),
    configPath,
    env,
  );

const startFixture = async (fixture, companion, configPath, env = {}) => {
  let nextId = 1;
  const request = (message) => companion.request({ id: nextId++, ...message });
  const ready = await request({
    type: "init",
    root: fixture.root,
    runner: "vitest",
    config_path: configPath,
    run_dir: fixture.runDir,
    path_map: fixture.pathMap,
    options: { env },
  });
  assert.equal(ready.type, "ready", JSON.stringify(ready));
  assert.equal(ready.capabilities.worker_check, true, JSON.stringify(ready));
  const dryRun = await request({ type: "dry_run", test_files: [] });
  assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
  const run = (mutantId, testIds, extra = {}) =>
    request({
      type: "run",
      mutant_id: mutantId,
      test_ids: testIds,
      timeout_ms: 10_000,
      bail: true,
      share_process:
        extra.worker_mode === "reused" && mutantId !== null && !extra.isolate_passing_batches,
      ...extra,
    });
  const check = async (testIds) => {
    const checked = await request({ type: "check_workers", test_ids: testIds, timeout_ms: 10_000 });
    assert.equal(checked.type, "workers_checked", JSON.stringify(checked));
    return checked.worker_mode;
  };
  return { fixture, companion, run, check, dryRun };
};

const pidsOf = (pidLog) => readFileSync(pidLog, "utf8").trim().split("\n").filter(Boolean);

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} shared mutant runs`, () => {
    let shared;
    let leak;
    let storeLeak;
    let reuse;
    let registry;
    let pair;
    let order;
    let hang;
    let crossSet;
    let noHit;
    let pidDir;
    let pidLog;
    let plainLog;

    before(async () => {
      pidDir = mkdtempSync(join(tmpdir(), "fallow-mutation-pids-"));
      pidLog = join(pidDir, "pids.log");
      writeFileSync(pidLog, "");
      plainLog = join(pidDir, "plain.log");
      writeFileSync(plainLog, "");
      noHit = await startProject(packageName, "vitest.nohit.config.mjs", {
        FALLOW_PID_LOG: pidLog,
        FALLOW_PLAIN_LOG: plainLog,
      });
      shared = await startProject(packageName, "vitest.shared.config.mjs", {
        FALLOW_PID_LOG: pidLog,
      });
      leak = await startProject(packageName, "vitest.leak.config.mjs");
      storeLeak = await startProject(
        packageName,
        "vitest.storeleak.config.mjs",
        {},
        { store: true },
      );
      reuse = await startProject(
        packageName,
        "vitest.reuse.config.mjs",
        { FALLOW_PID_LOG: pidLog },
        { reuse: true },
      );
      registry = await startProject(packageName, "vitest.registry.config.mjs", {
        FALLOW_PID_LOG: pidLog,
      });
      pair = await startProject(packageName, "vitest.pair.config.mjs", {
        FALLOW_PID_LOG: pidLog,
      });
      crossSet = await startProject(packageName, "vitest.crossset.config.mjs");
      order = await startProject(packageName, "vitest.order.config.mjs");
      hang = await startProject(packageName, "vitest.hang.config.mjs");
    });

    after(() => {
      for (const project of [
        shared,
        leak,
        storeLeak,
        reuse,
        registry,
        pair,
        crossSet,
        noHit,
        order,
        hang,
      ]) {
        project?.companion.stop();
        project?.fixture.cleanup();
      }
      if (pidDir) rmSync(pidDir, { recursive: true, force: true });
    });

    test("the dry run runs each test file one time and states no worker mode", () => {
      assert.deepEqual(pidsOf(plainLog).length, 1, "the dry run repeats no test file");
      assert.equal(noHit.dryRun.worker_mode, undefined, JSON.stringify(noHit.dryRun));
    });

    test("a run with no worker mode gives each test file its own worker", async () => {
      writeFileSync(pidLog, "");
      const result = await shared.run("m9", [FIRST, SECOND]);
      assert.equal(result.status, "survived", JSON.stringify(result));
      assert.equal(result.worker_mode, "isolated", JSON.stringify(result));
      assert.equal(new Set(pidsOf(pidLog)).size, 2, "one worker for each file");
    });

    test("a check of tests that agree in one reused worker allows the reused mode", async () => {
      assert.equal(await shared.check([FIRST, SECOND]), "reused");
      writeFileSync(pidLog, "");
      const result = await shared.run("m9", [FIRST, SECOND], { worker_mode: "reused" });
      assert.equal(result.status, "survived", JSON.stringify(result));
      assert.equal(result.worker_mode, "reused", JSON.stringify(result));
      await shared.run("m9", [FIRST, SECOND], { worker_mode: "reused" });
      const pids = new Set(pidsOf(pidLog));
      assert.equal(pids.size, 1, `one process for both runs, got ${[...pids].join(", ")}`);
    });

    test("a run in the shared mode shares one new worker", async () => {
      writeFileSync(pidLog, "");
      const result = await shared.run("m9", [FIRST, SECOND], { worker_mode: "shared" });
      assert.equal(result.worker_mode, "shared", JSON.stringify(result));
      await shared.run("m9", [FIRST, SECOND], { worker_mode: "shared" });
      const counts = new Map();
      for (const pid of pidsOf(pidLog)) counts.set(pid, (counts.get(pid) ?? 0) + 1);
      assert.deepEqual([...counts.values()], [2, 2], "each run had one worker for both files");
    });

    test("a control run gets a new worker process", async () => {
      await shared.run("m9", [FIRST, SECOND], { worker_mode: "reused" });
      writeFileSync(pidLog, "");
      const control = await shared.run(null, [FIRST, SECOND], { worker_mode: "reused" });
      assert.equal(
        control.worker_mode,
        "shared",
        "a control run shares the worker, not the process",
      );
      await shared.run("m9", [FIRST, SECOND], { worker_mode: "reused" });
      assert.equal(
        new Set(pidsOf(pidLog)).size,
        2,
        "the control run does not use the reused process",
      );
    });

    test("a failed check round does not change the file order of the next round", async () => {
      // Vitest by default runs the file that failed in the last run first, so
      // the shared round after the failed reused round would run b before a
      // and pass.
      assert.equal(await order.check([ORDER_A, ORDER_B]), "isolated");
      // m1 fails each file. The first file that runs kills the mutant and
      // bail cancels the other file, so that file gives no result: its
      // result of the check is not evidence of this run.
      const killed = await order.run("m1", [ORDER_A, ORDER_B], { worker_mode: "isolated" });
      assert.equal(killed.status, "killed", JSON.stringify(killed));
      assert.deepEqual(
        killed.tests.map((entry) => [entry.test_id, entry.status]),
        [[killed.killed_by, "fail"]],
        JSON.stringify(killed),
      );
      const result = await order.run("m9", [ORDER_A, ORDER_B], { worker_mode: "isolated" });
      assert.equal(result.status, "survived", JSON.stringify(result));
    });

    test("the first failure ends a check round", async () => {
      // Without bail, each of the 4 waiting tests of b waits for the test
      // timeout, in each of the two rounds.
      const checked = await hang.companion.request({
        id: 9_001,
        type: "check_workers",
        test_ids: [HANG_A, ...HANG_B],
        timeout_ms: HANG_TIMEOUT_MS,
      });
      assert.equal(checked.type, "workers_checked", JSON.stringify(checked));
      assert.equal(checked.worker_mode, "isolated");
      assert.ok(
        checked.duration_ms < 4 * HANG_TIMEOUT_MS,
        `two rounds of one test timeout each: ${checked.duration_ms} ms`,
      );
    });

    test("a check of tests that differ in one worker keeps isolated runs", async () => {
      assert.equal(await pair.check([PAIR_A, PAIR_B]), "isolated");
      const result = await pair.run("m9", [PAIR_A, PAIR_B], { worker_mode: "isolated" });
      assert.equal(result.status, "survived", JSON.stringify(result));
    });

    test("test files that differ in one worker keep their results when no run has both", async () => {
      assert.equal(await pair.check([PAIR_A]), "isolated");
      assert.equal(await pair.check([PAIR_B]), "isolated");
      for (const ids of [[PAIR_A], [PAIR_B], [PAIR_A], [PAIR_B]]) {
        const result = await pair.run("m9", ids, { worker_mode: "reused" });
        assert.equal(result.status, "survived", `${ids}: ${JSON.stringify(result)}`);
      }
    });

    test("a kill in the first run of a set after another set in the process is confirmed", async () => {
      assert.equal(await crossSet.check([CROSS_A]), "isolated");
      assert.equal(await crossSet.check([CROSS_B]), "isolated");
      const first = await crossSet.run("m9", [CROSS_A], { worker_mode: "reused" });
      assert.equal(first.status, "survived", JSON.stringify(first));
      const next = await crossSet.run("m9", [CROSS_B], { worker_mode: "reused" });
      assert.equal(next.status, "survived", JSON.stringify(next));
    });

    test("a mutation-only write in the same file cannot decide the next verdict", async (t) => {
      const fixture = createFixtureProject({ packageName });
      const companion = startCompanion();
      t.after(() => {
        companion.stop();
        fixture.cleanup();
      });
      writeFileSync(join(fixture.root, "locale.cjs"), 'module.exports = { locale: "en" };\n');
      writeFileSync(
        join(fixture.root, "locale.test.ts"),
        `import { createRequire } from "node:module";
import { expect, test } from "vitest";
import { add, isPositive } from "./src/math";
const state = createRequire(import.meta.url)("./locale.cjs");
test("changes locale under mutation", () => {
  if (add(2, 3) < 0) state.locale = "fr";
});
test("uses the default locale", () => {
  expect(state.locale).toBe("en");
});
test("checks zero in English", () => {
  if (state.locale === "en") expect(isPositive(0)).toBe(false);
});
test("always checks zero", () => {
  expect(isPositive(0)).toBe(false);
});
`,
      );
      writeFileSync(
        join(fixture.root, "vitest.locale.config.mjs"),
        'export default { test: { include: ["locale.test.ts"] } };\n',
      );
      const project = await startFixture(fixture, companion, "vitest.locale.config.mjs");
      const write = "locale.test.ts::changes locale under mutation";
      const read = "locale.test.ts::uses the default locale";
      const conditional = "locale.test.ts::checks zero in English";
      const unconditional = "locale.test.ts::always checks zero";
      assert.equal(await project.check([write, read, conditional, unconditional]), "isolated");

      // A check of several sets can still send one file to a reused process.
      const firstPass = { worker_mode: "reused", share_process: true };
      // m1 changes addition to subtraction. Only that mutant writes the locale.
      const first = await project.run("m1", [write, read], firstPass);
      assert.equal(first.status, "killed");
      // A real detection also needs the correct killer from the fresh worker.
      const confirmed = await project.run("m2", [read, unconditional], firstPass);
      assert.equal(confirmed.status, "killed");
      assert.equal(confirmed.killed_by, unconditional);
      assert.deepEqual(
        confirmed.worker_runs.map((run) => run.worker_mode),
        ["reused", "isolated"],
      );

      // An unrelated mutation would now fail in the reused process.
      const next = await project.run("m9", [read], firstPass);
      assert.equal(next.status, "survived", JSON.stringify(next));
      assert.equal(next.worker_mode, "isolated");

      // The same write can also hide m2 (zero becomes positive).
      await project.run("m1", [write, conditional], firstPass);
      const hidden = await project.run("m2", [write, conditional], firstPass);
      assert.equal(hidden.status, "survived");
      assert.equal(hidden.shared_process, true);
      const final = await project.run("m2", [write, conditional], {
        worker_mode: "reused",
        share_process: false,
      });
      assert.equal(final.status, "killed");
      assert.equal(final.worker_mode, "shared");
      const retry = await project.run("m2", [write, conditional], {
        worker_mode: "reused",
        isolate_passing_batches: true,
      });
      assert.equal(retry.worker_mode, "isolated");
      assert.equal(retry.status, "killed");
    });

    test("a pass of more test files in a shared worker is provisional", async (t) => {
      const fixture = createFixtureProject({ packageName });
      const companion = startCompanion();
      t.after(() => {
        companion.stop();
        fixture.cleanup();
      });
      writeFileSync(
        join(fixture.root, "a.hide.test.ts"),
        `import { test } from "vitest";
import { add } from "./src/math";
test("hides a wrong sum", () => {
  if (add(2, 3) !== 5) globalThis.hidden = true;
});
`,
      );
      writeFileSync(
        join(fixture.root, "b.hide.test.ts"),
        `import { expect, test } from "vitest";
import { add } from "./src/math";
test("adds", () => {
  if (!globalThis.hidden) expect(add(2, 3)).toBe(5);
});
`,
      );
      writeFileSync(
        join(fixture.root, "vitest.hide.config.mjs"),
        'export default { test: { include: ["*.hide.test.ts"] } };\n',
      );
      const project = await startFixture(fixture, companion, "vitest.hide.config.mjs");
      const ids = ["a.hide.test.ts::hides a wrong sum", "b.hide.test.ts::adds"];
      const mode = { worker_mode: "shared" };
      const first = await project.run("m1", ids, { ...mode, share_process: true });
      assert.equal(first.status, "survived");
      assert.equal(first.shared_process, true, "the isolated retry decides this pass");
      const retry = await project.run("m1", ids, { ...mode, isolate_passing_batches: true });
      assert.equal(retry.status, "killed");
      const single = await project.run("m9", ids.slice(1), { ...mode, share_process: true });
      assert.equal(single.status, "survived");
      assert.equal(single.shared_process, undefined, "one file in a new worker is isolated");
      const matrix = await project.run("m1", ids, { ...mode, bail: false });
      assert.equal(matrix.worker_mode, "isolated");
      assert.equal(matrix.killed_by, ids[1]);
    });

    test("a repeated subset in a reused process confirms kills and recycles stale state", async () => {
      const fixture = createFixtureProject({ packageName });
      writeFileSync(join(fixture.root, "subset-state.cjs"), "module.exports = { runs: 0 };\n");
      writeFileSync(
        join(fixture.root, "subset-a.test.ts"),
        `import { createRequire } from "node:module";
import { expect, test } from "vitest";
import { add } from "./src/math";
const state = createRequire(import.meta.url)("./subset-state.cjs") as { runs: number };
test("expects zero then increments", () => {
  expect(state.runs).toBe(0);
  state.runs += 1;
  expect(add(2, 3)).toBe(5);
});
`,
      );
      writeFileSync(
        join(fixture.root, "subset-b.test.ts"),
        `import { createRequire } from "node:module";
import { expect, test } from "vitest";
import { add } from "./src/math";
const state = createRequire(import.meta.url)("./subset-state.cjs") as { runs: number };
test("resets counter", () => {
  state.runs = 0;
  expect(add(1, 1)).toBe(2);
});
`,
      );
      writeFileSync(
        join(fixture.root, "vitest.subset.config.mjs"),
        `export default { test: { include: ["subset-*.test.ts"] } };\n`,
      );
      const companion = startCompanion();
      let nextId = 1;
      const req = (message) => companion.request({ id: nextId++, ...message });
      try {
        const ready = await req({
          type: "init",
          root: fixture.root,
          runner: "vitest",
          config_path: "vitest.subset.config.mjs",
          run_dir: fixture.runDir,
          path_map: fixture.pathMap,
        });
        assert.equal(ready.type, "ready", JSON.stringify(ready));
        const dryRun = await req({ type: "dry_run", test_files: [] });
        assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
        const subsetA = "subset-a.test.ts::expects zero then increments";
        const subsetB = "subset-b.test.ts::resets counter";
        const checked = await req({
          type: "check_workers",
          test_ids: [subsetA, subsetB],
          timeout_ms: 10_000,
        });
        assert.equal(checked.worker_mode, "reused", JSON.stringify(checked));
        const runSubsetA = () =>
          req({
            type: "run",
            mutant_id: "m9",
            test_ids: [subsetA],
            timeout_ms: 10_000,
            bail: true,
            worker_mode: "reused",
            share_process: true,
            confirm_reused_kills: true,
          });
        const first = await runSubsetA();
        assert.equal(first.status, "survived", JSON.stringify(first));
        // Second consecutive run of subsetA hits state.runs === 1 in the reused
        // process without subsetB resetting it; isolated confirmation rejects
        // the false kill and recycles the stale process.
        const second = await runSubsetA();
        assert.equal(second.status, "survived", JSON.stringify(second));
        assert.equal(second.worker_mode, "isolated", JSON.stringify(second));
        assert.deepEqual(
          second.worker_runs.map((entry) => entry.worker_mode),
          ["reused", "isolated"],
          JSON.stringify(second),
        );
        assert.equal(
          second.duration_ms,
          second.worker_runs.reduce((sum, entry) => sum + entry.duration_ms, 0),
          JSON.stringify(second),
        );
        // The stale process was recycled, so the next run succeeds in a fresh reused process.
        const third = await runSubsetA();
        assert.equal(third.status, "survived", JSON.stringify(third));
        assert.equal(third.worker_mode, "reused", JSON.stringify(third));
        assert.equal(third.worker_runs, undefined, JSON.stringify(third));
      } finally {
        companion.stop();
        fixture.cleanup();
      }
    });

    test("a check of a file with no source code allows sharing with it", async () => {
      assert.equal(await noHit.check([NOHIT_FIRST, NOHIT_PLAIN]), "reused");
    });

    test("a project with a global set in a test keeps the result of each run", async () => {
      const mode = await leak.check([LEAK_A, LEAK_B]);
      const result = await leak.run("m9", [LEAK_A, LEAK_B], { worker_mode: mode });
      assert.equal(result.status, "survived", JSON.stringify(result));
    });

    test("a kill that only the state of an earlier file of the worker causes is not a kill", async () => {
      const mode = await storeLeak.check([STORE_A, STORE_B]);
      assert.notEqual(mode, "isolated", "the tests agree in one worker without a mutant");
      const control = await storeLeak.run(null, [STORE_A, STORE_B], { worker_mode: mode });
      assert.equal(control.status, "survived", JSON.stringify(control));
      const result = await storeLeak.run("m30", [STORE_A, STORE_B], { worker_mode: mode });
      assert.equal(result.status, "survived", JSON.stringify(result));
      assert.equal(result.worker_mode, "isolated", "the result comes from the isolated run again");
      assert.deepEqual(
        result.worker_runs.map((entry) => entry.worker_mode),
        [mode, "isolated", "isolated"],
        JSON.stringify(result),
      );
      assert.equal(
        result.duration_ms,
        result.worker_runs.reduce((sum, entry) => sum + entry.duration_ms, 0),
        JSON.stringify(result),
      );
    });

    test("a module cache of an earlier mutant run does not hide a later mutant", async () => {
      assert.equal(await reuse.check([MEMO, EXIT]), "reused");
      writeFileSync(pidLog, "");
      const first = await reuse.run("m9", [MEMO], { worker_mode: "reused" });
      assert.equal(first.status, "survived", JSON.stringify(first));
      const confirmed = await reuse.run("m40", [MEMO], { worker_mode: "reused" });
      const pids = pidsOf(pidLog);
      assert.equal(pids[0], pids[1], "the second run starts in the same process");
      assert.notEqual(pids[1], pids[2], "a fresh process confirms the kill");
      assert.equal(confirmed.status, "killed", JSON.stringify(confirmed));
      assert.equal(confirmed.worker_mode, "isolated", JSON.stringify(confirmed));
      assert.deepEqual(
        confirmed.worker_runs.map((entry) => entry.worker_mode),
        ["reused", "isolated"],
        JSON.stringify(confirmed),
      );
      assert.equal(
        confirmed.duration_ms,
        confirmed.worker_runs.reduce((sum, entry) => sum + entry.duration_ms, 0),
        JSON.stringify(confirmed),
      );
    });

    test("a module that fails on a second load allows only the shared mode", async () => {
      assert.equal(await registry.check([REGISTRY_A, REGISTRY_B]), "shared");
      writeFileSync(pidLog, "");
      for (let run = 0; run < 3; run += 1) {
        const result = await registry.run("m9", [REGISTRY_A, REGISTRY_B], {
          worker_mode: "shared",
        });
        assert.equal(result.status, "survived", JSON.stringify(result));
        assert.equal(result.worker_mode, "shared", JSON.stringify(result));
      }
      const counts = new Map();
      for (const pid of pidsOf(pidLog)) counts.set(pid, (counts.get(pid) ?? 0) + 1);
      assert.deepEqual(
        [...counts.values()],
        [2, 2, 2],
        "each run used its own process for both of its test files",
      );
      // A retry can add tests and get a different mode from the first check.
      const retry = await registry.run("m9", [REGISTRY_A, REGISTRY_B], {
        worker_mode: "shared",
        isolate_passing_batches: true,
      });
      assert.equal(retry.worker_mode, "isolated");
      assert.equal(retry.status, "survived");
    });

    test("a worker crash gives host evidence and does not break the next run", async () => {
      const mode = await reuse.check([MEMO, EXIT]);
      assert.equal(mode, "reused");
      const crashed = await reuse.run("m41", [MEMO, EXIT], { worker_mode: mode });
      assert.equal(crashed.status, "host_failure", JSON.stringify(crashed));
      assert.equal(crashed.unhandled_errors[0].origin, "host");
      const next = await reuse.run("m9", [MEMO, EXIT], { worker_mode: mode });
      assert.equal(next.status, "survived", JSON.stringify(next));
    });

    test("a deliberate process.exit in a test kills the mutant", async () => {
      const exited = await reuse.run("m42", [EXIT]);
      assert.equal(exited.status, "killed", JSON.stringify(exited));
    });

    for (const includeTaskLocation of [undefined, false, true]) {
      test(`mutant runs respect includeTaskLocation when it is ${includeTaskLocation ?? "unset"}`, async (t) => {
        const fixture = createFixtureProject({ packageName });
        const companion = startCompanion();
        t.after(() => {
          companion.stop();
          fixture.cleanup();
        });
        const config = { test: { include: ["loc.test.ts"], includeTaskLocation } };
        writeFileSync(
          join(fixture.root, "vitest.loc.config.mjs"),
          `export default ${JSON.stringify(config)};\n`,
        );
        writeFileSync(
          join(fixture.root, "loc.test.ts"),
          `import { expect, inject, test } from "vitest";
import { add } from "./src/math";
test("reads task location", ({ task }) => {
  if (${includeTaskLocation === true}) {
    expect(task.location?.line).toBeGreaterThan(0);
  } else if (inject("fallowActiveMutant") !== null) {
    expect(task.location).toBeUndefined();
  }
  expect(add(2, 3)).toBe(5);
});
`,
        );
        const project = await startFixture(fixture, companion, "vitest.loc.config.mjs");
        const { tests } = project.dryRun;
        assert.equal(tests[0].status, "pass", JSON.stringify(tests));
        assert.ok(tests[0].line > 0, JSON.stringify(tests));

        const ids = ["loc.test.ts::reads task location"];
        const isolated = await project.run("m9", ids);
        assert.equal(isolated.status, "survived", JSON.stringify(isolated));
        assert.equal(isolated.worker_mode, "isolated");
        const mode = await project.check(ids);
        assert.equal(mode, "isolated");
        const reused = await project.run("m9", ids, { worker_mode: "reused" });
        assert.equal(reused.status, "survived", JSON.stringify(reused));
        assert.equal(reused.worker_mode, "reused");
        const killed = await project.run("m1", ids, { worker_mode: "reused" });
        assert.equal(killed.status, "killed", JSON.stringify(killed));
        assert.match(killed.tests[0].message, /expected -1 to be 5/u);
      });
    }

    test("a check request with an unknown test is a bad request", async () => {
      const checked = await shared.companion.request({
        id: 9_999,
        type: "check_workers",
        test_ids: ["shared/none.test.ts::missing"],
        timeout_ms: 10_000,
      });
      assert.equal(checked.type, "error", JSON.stringify(checked));
      assert.equal(checked.error.code, "bad-request", JSON.stringify(checked));
    });
  });
}
