import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, afterEach, before, describe, test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";

import { createUnitFiles, unitRefusal } from "../src/adapters/node-test-pool.mjs";
import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const PRELUDE = readMutationConstant("PRELUDE");
const UNIT_ENTRY = "node-test-unit.mjs";
const REFUSAL = unitRefusal(process.versions.node, [], "");
const EXIT_BOUND_MS = 5000;
// The cold runs that a file can need before its mode check on a slow host.
const MAX_WARM_RUNS = 25;
// On a loaded host, a dry run can be too slow for a unit, or a mode check can
// pass its time limit. The file then stays cold until the next dry run.
const MAX_DRY_RUNS = 3;

const testFile = (body, imports = "") =>
  [
    'import assert from "node:assert/strict";',
    'import { appendFileSync } from "node:fs";',
    'import { basename } from "node:path";',
    'import { fileURLToPath } from "node:url";',
    'import { test } from "node:test";',
    'import { add, flag } from "../src/math.mjs";',
    imports,
    "const log = (text) =>",
    "  appendFileSync(process.env.FALLOW_TEST_LOG, `${process.pid} ${basename(fileURLToPath(import.meta.url))} ${text}\\n`);",
    'log("load");',
    body,
    "",
  ].join("\n");

const FILES = {
  "project/package.json": '{"name":"p","type":"module"}\n',
  "project/src/math.mjs": "export const add = (a, b) => a + b;\nexport const flag = () => true;\n",
  "project/test/a.test.mjs": testFile(
    [
      'test("runs", () => {',
      '  log("run");',
      "  assert.ok(Number.isFinite(add(1, 1)));",
      '  assert.equal(typeof flag(), "boolean");',
      '  globalThis.earlierFile = "a";',
      "});",
    ].join("\n"),
  ),
  // The first test fails only after a.test.mjs ran in the same process.
  "project/test/b.test.mjs": testFile(
    [
      'test("alone", () => assert.ok(add(1, 1) === 2 || globalThis.earlierFile === undefined));',
      'test("hidden", () => assert.ok(flag() || globalThis.earlierFile !== undefined));',
      'test("sum", () => assert.equal(add(2, 3), 5));',
    ].join("\n"),
  ),
  "project/test/subtests.test.mjs": testFile(
    [
      'test("outer", async (t) => {',
      '  await t.test("sum", () => assert.equal(add(1, 1), 2));',
      '  await t.test("flag", () => assert.ok(typeof flag() === "boolean"));',
      "});",
    ].join("\n"),
  ),
  // The test waits on timers for as long as the mutant flag1 is active.
  "project/test/wait.test.mjs": testFile(
    'test("waits", async () => { while (!flag()) await sleep(25); });',
    'import { setTimeout as sleep } from "node:timers/promises";',
  ),
  // An in-process run never starts a test that the load of its file awaits.
  "project/test/top-level.test.mjs": testFile(
    'await test("awaited", () => assert.ok(Number.isFinite(add(1, 1))));',
  ),
  "run/files/src/math.mjs": `${PRELUDE}
export const add = (a, b) => (__fallow_m_a("load1") ? (process.exit(0)) : __fallow_m_a("hang1") ? (() => { for (;;); })() : __fallow_m_a("add1") ? (a - b) : (__fallow_m_c("add1"), __fallow_m_c("load1"), (a + b)));
export const flag = () => (__fallow_m_a("flag1") ? (false) : (__fallow_m_c("flag1"), (true)));
`,
};

const createProject = () => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-node-unit-"));
  for (const [path, text] of Object.entries(FILES)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  const log = join(workspace, "log.txt");
  return {
    workspace,
    log,
    /** Takes the log as `{ pid, file, text }` rows and clears it. */
    takeLog: () => {
      if (!existsSync(log)) return [];
      const lines = readFileSync(log, "utf8").trim().split("\n");
      rmSync(log);
      return lines.map((line) => {
        const [pid, file, text] = line.split(" ");
        return { pid, file, text };
      });
    },
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

const id = (file, name) => `test/${file}.test.mjs::${name}`;
const filesByPid = (rows) => {
  const loads = rows.filter((row) => row.text === "load");
  return Object.values(Object.groupBy(loads, (row) => row.pid)).map((group) =>
    group.map((row) => row.file),
  );
};

/** Starts a companion on the project and gives a `run()` helper after its dry run. */
const startRunner = async (project, setEnv = {}) => {
  const companion = startCompanion({ detached: true, setEnv });
  let nextId = 1;
  const request = (message) => companion.request({ id: nextId++, ...message });
  const ready = await request({
    type: "init",
    root: join(project.workspace, "project"),
    runner: "node-test",
    config_path: null,
    run_dir: join(project.workspace, "run"),
    path_map: { "src/math.mjs": "files/src/math.mjs" },
    options: { env: { FALLOW_TEST_LOG: project.log } },
  });
  assert.equal(ready.type, "ready", JSON.stringify(ready));
  const dryRun = async () => {
    const result = await request({ type: "dry_run" });
    assert.equal(result.type, "dry_run_result", JSON.stringify(result));
    assert.deepEqual(result.unhandled_errors, []);
    project.takeLog();
  };
  await dryRun();
  const run = async (mutantId, testIds, fields = {}) => {
    const result = await request({
      type: "run",
      mutant_id: mutantId,
      test_ids: testIds,
      timeout_ms: 10_000,
      bail: true,
      share_process: true,
      ...fields,
    });
    assert.equal(result.type, "run_result", JSON.stringify(result));
    return { result, processes: filesByPid(project.takeLog()) };
  };
  /** Runs with no mutant until the test files share a process, so each one can join a unit. */
  const warm = async (testIds) => {
    for (let count = 1; count <= MAX_DRY_RUNS * MAX_WARM_RUNS; count += 1) {
      const { processes } = await run(null, testIds);
      if (processes.length === 1 && processes[0].length === testIds.length) return;
      if (count % MAX_WARM_RUNS === 0) await dryRun();
    }
    assert.fail("the files never shared a process");
  };
  return { companion, request, run, warm };
};

describe("node-test units", { skip: REFUSAL === null ? false : REFUSAL }, () => {
  const both = [id("a", "runs"), id("b", "sum")];
  let project;
  let runner;

  before(async () => {
    project = createProject();
    runner = await startRunner(project);
    await runner.warm(both);
  });

  after(async () => {
    await runner?.request({ type: "shutdown" }).catch(() => {});
    runner?.companion.stop();
    project?.cleanup();
  });

  test("the files of a mutant share one process, and two mutants share none", async () => {
    const pids = [];
    for (const mutant of ["flag1", "other"]) {
      const result = await runner.request({
        type: "run",
        mutant_id: mutant,
        test_ids: both,
        timeout_ms: 10_000,
        bail: true,
        share_process: true,
      });
      assert.equal(result.status, "survived", JSON.stringify(result));
      const rows = project.takeLog();
      assert.deepEqual(filesByPid(rows), [["a.test.mjs", "b.test.mjs"]]);
      pids.push(rows[0].pid);
    }
    assert.notEqual(pids[0], pids[1]);
  });

  test("the first file runs its tests before the next file loads", async () => {
    await runner.request({
      type: "run",
      mutant_id: "flag1",
      test_ids: both,
      timeout_ms: 10_000,
      bail: true,
      share_process: true,
    });
    assert.deepEqual(
      project.takeLog().map(({ file, text }) => `${file} ${text}`),
      ["a.test.mjs load", "a.test.mjs run", "b.test.mjs load"],
    );
  });

  test("a failed test of the first file decides the run", async () => {
    const { result, processes } = await runner.run("add1", [id("b", "sum"), id("a", "runs")]);
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, id("b", "sum"));
    assert.match(result.tests[0].message, /^AssertionError: /u);
    assert.match(result.tests[0].message, /test\/b\.test\.mjs:\d+/u);
    assert.equal(processes.length, 1);
  });

  test("a failed test that the run did not request does not end the unit", async () => {
    const tests = [id("subtests", "outer > flag"), id("a", "runs")];
    await runner.warm(tests);
    const { result, processes } = await runner.run("add1", tests);
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.deepEqual(processes, [["subtests.test.mjs", "a.test.mjs"]]);
  });

  test("a failure that an earlier file causes is no kill", async () => {
    const { result, processes } = await runner.run("add1", [id("a", "runs"), id("b", "alone")]);
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.deepEqual(processes, [["a.test.mjs", "b.test.mjs"], ["b.test.mjs"], ["a.test.mjs"]]);
  });

  test("a kill after the first file runs only the file of the kill again", async () => {
    const { result, processes } = await runner.run("add1", [id("a", "runs"), id("b", "sum")]);
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, id("b", "sum"));
    assert.deepEqual(processes, [["a.test.mjs", "b.test.mjs"], ["b.test.mjs"]]);
  });

  test("the retry of a survivor finds a kill that an earlier file hides", async () => {
    const tests = [id("a", "runs"), id("b", "hidden")];
    const first = await runner.run("flag1", tests);
    assert.equal(first.result.status, "survived", JSON.stringify(first.result));
    assert.equal(first.result.shared_process, true);
    const retry = await runner.run("flag1", tests, { isolate_passing_batches: true });
    assert.equal(retry.result.status, "killed", JSON.stringify(retry.result));
    assert.equal(retry.result.killed_by, id("b", "hidden"));
    assert.deepEqual(retry.processes, [["a.test.mjs"], ["b.test.mjs"]]);
  });

  test("a run that does not allow a shared process runs each file alone", async () => {
    const { result, processes } = await runner.run("flag1", both, { share_process: undefined });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.shared_process, undefined);
    assert.deepEqual(processes, [["a.test.mjs"], ["b.test.mjs"]]);
  });

  test("a unit whose process ends early gets the result of the runs of each file alone", async () => {
    const { result, processes } = await runner.run("load1", both, { bail: false });
    // `process.exit(0)` in a test file process drops the results of its tests.
    assert.equal(result.status, "runtime_error", JSON.stringify(result));
    assert.deepEqual(processes, [["a.test.mjs"], ["a.test.mjs"], ["b.test.mjs"]]);
  });

  test("a file that fails its mode check never joins a unit", async () => {
    const tests = [id("a", "runs"), id("top-level", "awaited")];
    let last;
    for (let count = 0; count < 6; count += 1) last = await runner.run("flag1", tests);
    assert.equal(last.result.status, "survived", JSON.stringify(last.result));
    assert.deepEqual(last.processes, [["a.test.mjs"], ["top-level.test.mjs"]]);
  });
});

describe(
  "the unit children of a companion",
  {
    skip: REFUSAL ?? (process.platform === "win32" && "the test reads the process table with ps"),
  },
  () => {
    let project;
    let runner;

    /** The unit children whose overlay file is in the workspace of the test. */
    const unitChildren = (marker) =>
      execFileSync("ps", ["-eo", "pid=,args="], { encoding: "utf8", maxBuffer: 2 ** 26 })
        .split("\n")
        .filter((line) => line.includes(UNIT_ENTRY) && line.includes(marker))
        .map((line) => Number.parseInt(line, 10));

    const waitForCount = async (marker, count) => {
      const deadline = Date.now() + EXIT_BOUND_MS;
      while (Date.now() < deadline && unitChildren(marker).length !== count) await sleep(25);
      return unitChildren(marker).length;
    };

    /** Starts a companion whose overlay file is in `temp`, with one spare child. */
    const startWithSpare = async (testIds = [id("a", "runs"), id("b", "sum")]) => {
      project = createProject();
      const temp = join(project.workspace, "temp");
      mkdirSync(temp);
      runner = await startRunner(project, { TMPDIR: temp });
      await runner.warm(testIds);
      assert.equal(await waitForCount(temp, 1), 1, "one spare child waits for the next unit");
      return temp;
    };

    afterEach(() => {
      try {
        process.kill(-runner.companion.child.pid, "SIGKILL");
      } catch {
        // The process group is gone.
      }
      project?.cleanup();
    });

    const endings = {
      shutdown: ({ request }) => request({ type: "shutdown" }).catch(() => {}),
      "the end of stdin": ({ companion }) => companion.child.stdin.end(),
      SIGTERM: ({ companion }) => companion.child.kill("SIGTERM"),
      SIGKILL: ({ companion }) => companion.child.kill("SIGKILL"),
    };
    for (const [name, end] of Object.entries(endings)) {
      test(`no spare child remains after ${name}`, async () => {
        const temp = await startWithSpare();
        end(runner);
        await runner.companion.exited;
        assert.equal(await waitForCount(temp, 0), 0);
      });
    }

    test("no child remains after SIGKILL during a test that waits", async () => {
      const testIds = [id("a", "runs"), id("wait", "waits")];
      const temp = await startWithSpare(testIds);
      runner.companion.send({
        id: 1000,
        type: "run",
        mutant_id: "flag1",
        test_ids: testIds,
        timeout_ms: 60_000,
        bail: true,
        share_process: true,
      });
      assert.equal(await waitForCount(temp, 2), 2, "the unit runs next to a spare child");
      const deadline = Date.now() + EXIT_BOUND_MS;
      while (Date.now() < deadline && !existsSync(project.log)) await sleep(25);
      assert.ok(existsSync(project.log), "the unit runs its first file");
      endings.SIGKILL(runner);
      await runner.companion.exited;
      assert.equal(await waitForCount(temp, 0), 0);
    });

    for (const name of ["the end of stdin", "SIGTERM"]) {
      test(`no child remains after ${name} during a unit that never ends`, async () => {
        const temp = await startWithSpare();
        runner.companion.send({
          id: 1000,
          type: "run",
          mutant_id: "hang1",
          test_ids: [id("a", "runs")],
          timeout_ms: 60_000,
          bail: true,
          share_process: true,
        });
        assert.equal(await waitForCount(temp, 2), 2, "the unit runs next to a spare child");
        endings[name](runner);
        await runner.companion.exited;
        assert.equal(await waitForCount(temp, 0), 0);
      });
    }
  },
);

describe("unit refusal", () => {
  const cases = [
    ["24.23.0", [], "", null],
    ["26.12.0", [], "--max-old-space-size=4096", null],
    ["26.12.0", ["--conditions", "dev"], "", null],
    ["22.23.0", [], "", "unsupported-node"],
    ["24.22.0", [], "", "unsupported-node"],
    ["25.9.0", [], "", "unsupported-node"],
    ["26.11.0", [], "", "unsupported-node"],
    ["26.12.0", ["--require", "./hook.cjs"], "", "require-hook"],
    ["26.12.0", [], "-r ./hook.cjs", "require-hook"],
    ["26.12.0", ["--import", "tsx"], "", "loader-flag"],
    ["26.12.0", [], "--max-old-space-size=4096 --import=tsx", "loader-flag"],
    ["26.12.0", ["--experimental-loader", "./loader.mjs"], "", "loader-flag"],
  ];
  for (const [version, flags, nodeOptions, reason] of cases) {
    test(`Node ${version} ${[...flags, nodeOptions].join(" ")} gives ${reason}`, () => {
      assert.equal(unitRefusal(version, flags, nodeOptions), reason);
    });
  }

  const passed = (file, hits, fields = {}) => ({
    errors: [],
    timedOut: false,
    signalled: false,
    shared: false,
    tests: [{ testId: `${file}::t`, status: "pass", hits }],
    staticHits: new Set(),
    loaded: new Set(["src/a.mjs"]),
    durationMs: 10,
    ...fields,
  });
  const same = passed("a", ["m2", "m1"]);
  const states = [
    ["the same facts", { completed: true, results: [same] }, "unit"],
    [
      "other hits",
      { completed: true, results: [passed("a", ["m1"])] },
      "refused(mode-check-mismatch)",
    ],
    [
      "other loaded files",
      { completed: true, results: [{ ...same, loaded: new Set() }] },
      "refused(mode-check-mismatch)",
    ],
    ["a child that ends early", { completed: false, results: [same] }, "refused(child-fault)"],
  ];
  for (const [name, check, state] of states) {
    test(`a mode check with ${name} gives ${state}`, async () => {
      const files = createUnitFiles({ refusal: null, runCheck: async () => check });
      files.record("a", passed("a", ["m1", "m2"]));
      await files.checkDue("a");
      assert.equal(files.stateOf("a"), "cold", "the check waits for a cold run");
      files.noteColdRun("a");
      await files.checkDue("a");
      assert.equal(files.stateOf("a"), state);
      assert.equal(files.checkedAlone("a"), state === "unit");
    });
  }

  test("a joint mode check passes only the files that ran as in the dry run", async () => {
    const names = ["a", "b", "c", "d"];
    const files = createUnitFiles({
      refusal: null,
      // The child ends in `c`, so `d` does not start.
      runCheck: async () => ({
        completed: false,
        results: [passed("a", ["m1"], { loaded: new Set() }), passed("b", []), passed("c", ["m1"])],
      }),
    });
    for (const name of names) files.record(name, passed(name, ["m1"]));
    await files.checkTogether(["a", "b"]);
    assert.equal(files.stateOf("a"), "cold", "two files get no joint check");
    await files.checkTogether(names);
    assert.deepEqual(names.map(files.stateOf), ["unit", "cold", "cold", "cold"]);
    assert.equal(files.checkedAlone("a"), false);
  });
});
