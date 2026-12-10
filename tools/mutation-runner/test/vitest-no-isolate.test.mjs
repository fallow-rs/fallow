import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { testRunParts } from "../src/adapters/vitest.mjs";
import { startCompanion } from "./support/companion-process.mjs";
import {
  VITEST_MAJORS,
  createFixtureProject,
  readMutationConstant,
} from "./support/vitest-fixture.mjs";

const PRELUDE = readMutationConstant("PRELUDE");
const REUSE_MODULE_URL = pathToFileURL(
  fileURLToPath(new URL("../src/adapters/vitest-reuse.mjs", import.meta.url)),
).href;

const MATH = "test/math.test.ts";
const DUPLICATES = "test/Duplicates.test.ts";
const id = (name, file = MATH) => `${file}::${name}`;

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} without module isolation`, () => {
    let fixture;
    let companion;
    let ready;
    let nextId = 1;

    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

    before(async () => {
      fixture = createFixtureProject({ packageName });
      companion = startCompanion();
      ready = await request({
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.no-isolate.config.mjs",
        run_dir: fixture.runDir,
        path_map: fixture.pathMap,
        options: {},
      });
    });

    after(() => {
      companion?.stop();
      fixture?.cleanup();
    });

    test("modules are not fresh per run and reload invalidates in place", async () => {
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      assert.equal(ready.capabilities.fresh_modules_per_run, false);
      const pid = companion.child.pid;
      const reloaded = await request({ type: "reload" });
      assert.equal(reloaded.method, "invalidate");
      assert.equal(companion.child.pid, pid);
      assert.equal(companion.child.exitCode, null);
    });

    test("ready lists the test files in code-unit order", () => {
      assert.deepEqual(ready.test_files, [
        DUPLICATES,
        "test/concurrent.test.ts",
        "test/faults.test.ts",
        MATH,
        "test/unhandled.test.ts",
      ]);
    });

    test("two tests with the same name get two distinct ids", async () => {
      const result = await request({ type: "dry_run", test_files: [DUPLICATES, MATH] });
      assert.equal(result.type, "dry_run_result", JSON.stringify(result));
      assert.deepEqual(
        result.tests.filter((entry) => entry.file === DUPLICATES).map((entry) => entry.test_id),
        [id("repeats", DUPLICATES), id("repeats (2)", DUPLICATES)],
      );
      assert.deepEqual(result.hits[id("repeats (2)", DUPLICATES)], ["m1"]);
    });

    test("the active mutant switches between runs in the cached module", async () => {
      const killed = await request({
        type: "run",
        mutant_id: "m1",
        test_ids: [id("repeats (2)", DUPLICATES)],
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(killed.status, "killed", JSON.stringify(killed));
      assert.equal(killed.killed_by, id("repeats (2)", DUPLICATES));
      const survived = await request({
        type: "run",
        mutant_id: "m9",
        test_ids: [id("repeats (2)", DUPLICATES), id("add > adds numbers")],
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(survived.status, "survived", JSON.stringify(survived));
      assert.equal(survived.tests_executed, 2);
    });

    test("consecutive static mutants and a follow-up control run evaluate fresh modules on one companion", async () => {
      const staticFixture = createFixtureProject({ packageName });
      const origSrc = join(staticFixture.root, "src/static.ts");
      const runSrc = join(staticFixture.runDir, "src/static.ts");
      const origLeaf = join(staticFixture.root, "src/leaf.cjs");
      const runLeaf = join(staticFixture.runDir, "src/leaf.cjs");
      const origWrapper = join(staticFixture.root, "src/wrapper.cjs");
      mkdirSync(dirname(runSrc), { recursive: true });
      writeFileSync(origSrc, "export const FIRST = 1;\nexport const SECOND = 2;\n");
      writeFileSync(
        runSrc,
        `// @ts-nocheck\n${PRELUDE}\n` +
          `if (__fallow_m_a("s3")) { globalThis.__fallowLeaked = true; throw new Error("static load boom"); }\n` +
          `__fallow_m_c("s3");\n` +
          `export const FIRST = (__fallow_m_a("s1") ? 10 : (__fallow_m_c("s1"), 1));\n` +
          `export const SECOND = (__fallow_m_a("s2") ? 20 : (__fallow_m_c("s2"), 2));\n`,
      );
      writeFileSync(origLeaf, "module.exports = { value: 3 };\n");
      writeFileSync(
        runLeaf,
        `${PRELUDE}\nmodule.exports = { value: (__fallow_m_a("s4") ? 30 : (__fallow_m_c("s4"), 3)) };\n`,
      );
      writeFileSync(
        origWrapper,
        `const { value } = require("./leaf.cjs");\nmodule.exports = { wrapped: value };\n`,
      );
      writeFileSync(
        join(staticFixture.root, "test/static.test.ts"),
        `import { createRequire } from "node:module";\n` +
          `import { expect, test } from "vitest";\n` +
          `import { FIRST, SECOND } from "../src/static";\n` +
          `const req = createRequire(import.meta.url);\n` +
          `const { wrapped } = req("../src/wrapper.cjs");\n` +
          `test("first", () => { expect(globalThis.__fallowLeaked).toBeUndefined(); expect(FIRST).toBe(1); });\n` +
          `test("second", () => { expect(SECOND).toBe(2); });\n` +
          `test("wrapped", () => { expect(wrapped).toBe(3); });\n`,
      );
      writeFileSync(
        join(staticFixture.root, "vitest.static.config.mjs"),
        `export default { test: { include: ["test/static.test.ts"], isolate: false } };\n`,
      );
      const proc = startCompanion();
      let reqId = 1;
      const send = (message) => proc.request({ v: 1, id: reqId++, ...message });
      try {
        const init = await send({
          type: "init",
          root: staticFixture.root,
          runner: "vitest",
          config_path: "vitest.static.config.mjs",
          run_dir: staticFixture.runDir,
          path_map: {
            ...staticFixture.pathMap,
            "src/static.ts": "src/static.ts",
            "src/leaf.cjs": "src/leaf.cjs",
          },
          options: {},
        });
        assert.equal(init.type, "ready", JSON.stringify(init));
        assert.equal(init.capabilities.fresh_modules_per_run, false);
        const pid = proc.child.pid;

        const dry = await send({ type: "dry_run", test_files: ["test/static.test.ts"] });
        assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
        const firstId = "test/static.test.ts::first";
        const secondId = "test/static.test.ts::second";
        const wrappedId = "test/static.test.ts::wrapped";
        assert.deepEqual(
          dry.tests.map((entry) => entry.test_id),
          [firstId, secondId, wrappedId],
        );

        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const firstRun = await send({
          type: "run",
          mutant_id: "s1",
          test_ids: [firstId, secondId, wrappedId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(firstRun.status, "killed", JSON.stringify(firstRun));
        assert.equal(firstRun.killed_by, firstId);
        assert.deepEqual(
          firstRun.tests.map((entry) => [entry.test_id, entry.status]),
          [
            [firstId, "fail"],
            [secondId, "pass"],
            [wrappedId, "pass"],
          ],
        );

        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const secondRun = await send({
          type: "run",
          mutant_id: "s2",
          test_ids: [firstId, secondId, wrappedId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(secondRun.status, "killed", JSON.stringify(secondRun));
        assert.equal(secondRun.killed_by, secondId);
        assert.deepEqual(
          secondRun.tests.map((entry) => [entry.test_id, entry.status]),
          [
            [firstId, "pass"],
            [secondId, "fail"],
            [wrappedId, "pass"],
          ],
        );

        // Unmapped CommonJS wrapper re-exporting a mapped CommonJS leaf must
        // re-evaluate in a fresh worker for both the mutant and the control run.
        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const wrappedRun = await send({
          type: "run",
          mutant_id: "s4",
          test_ids: [firstId, secondId, wrappedId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(wrappedRun.status, "killed", JSON.stringify(wrappedRun));
        assert.equal(wrappedRun.killed_by, wrappedId);

        // A mutant that mutates a global and throws during module load must not
        // contaminate the unmutated control run that follows reload.
        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const loadThrow = await send({
          type: "run",
          mutant_id: "s3",
          test_ids: [firstId, secondId, wrappedId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(loadThrow.status, "killed", JSON.stringify(loadThrow));

        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const control = await send({
          type: "run",
          mutant_id: null,
          test_ids: [firstId, secondId, wrappedId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(control.status, "survived", JSON.stringify(control));
        assert.equal(control.tests_executed, 3);
        assert.equal(proc.child.pid, pid);
        assert.equal(proc.child.exitCode, null);
      } finally {
        proc.stop();
        staticFixture.cleanup();
      }
    });

    test("custom pool with isolate: false asks for restart_required even in a mixed config", async () => {
      const poolFixture = createFixtureProject({ packageName });
      writeFileSync(
        join(poolFixture.root, "vitest.custom-pool.config.mjs"),
        `import { ForksPoolWorker } from "vitest/node";\n` +
          `import { createReusedPool } from ${JSON.stringify(REUSE_MODULE_URL)};\n` +
          `const pool = createReusedPool("fallow-test-persistent", ForksPoolWorker);\n` +
          `export default {\n` +
          `  test: {\n` +
          `    projects: [\n` +
          `      { test: { name: "isolated", include: ["test/math.test.ts"], isolate: true } },\n` +
          `      {\n` +
          `        test: {\n` +
          `          name: "custom",\n` +
          `          include: ["test/Duplicates.test.ts"],\n` +
          `          isolate: false,\n` +
          `          pool: pool.name,\n` +
          `          poolRunner: pool,\n` +
          `        },\n` +
          `      },\n` +
          `    ],\n` +
          `  },\n` +
          `};\n`,
      );
      const proc = startCompanion();
      let reqId = 1;
      const send = (message) => proc.request({ v: 1, id: reqId++, ...message });
      try {
        const init = await send({
          type: "init",
          root: poolFixture.root,
          runner: "vitest",
          config_path: "vitest.custom-pool.config.mjs",
          run_dir: poolFixture.runDir,
          path_map: poolFixture.pathMap,
          options: {},
        });
        assert.equal(init.type, "ready", JSON.stringify(init));
        assert.equal(init.capabilities.fresh_modules_per_run, false);
        const reloaded = await send({ type: "reload" });
        assert.equal(reloaded.method, "restart_required");
      } finally {
        proc.stop();
        poolFixture.cleanup();
      }
    });

    test("default sequencer keeps baseline file order after a mutant failure with cache: false", async () => {
      const orderFixture = createFixtureProject({ packageName });
      const origSrc = join(orderFixture.root, "src/order.ts");
      const runSrc = join(orderFixture.runDir, "src/order.ts");
      mkdirSync(dirname(runSrc), { recursive: true });
      writeFileSync(
        origSrc,
        "export const FIRST = 1;\nexport const SECOND = 2;\nexport const store = { ready: false };\n",
      );
      writeFileSync(
        runSrc,
        `// @ts-nocheck\n${PRELUDE}\n` +
          `export const FIRST = (__fallow_m_a("s1") ? 10 : (__fallow_m_c("s1"), 1));\n` +
          `export const SECOND = (__fallow_m_a("s2") ? 20 : (__fallow_m_c("s2"), 2));\n` +
          `export const store = { ready: false };\n`,
      );
      // Pad test/a.test.ts so it is larger than test/b.test.ts; both Vitest 4
      // (code-unit order) and Vitest 5 (size-first fallback) then run a before b.
      const padding = `// ${"x".repeat(240)}\n`;
      writeFileSync(
        join(orderFixture.root, "test/a.test.ts"),
        `${padding}import { expect, test } from "vitest";\n` +
          `import { FIRST, store } from "../src/order";\n` +
          `test("a", () => { store.ready = true; expect(FIRST).toBe(1); });\n`,
      );
      writeFileSync(
        join(orderFixture.root, "test/b.test.ts"),
        `import { expect, test } from "vitest";\n` +
          `import { SECOND, store } from "../src/order";\n` +
          `test("b", () => { expect(store.ready).toBe(true); expect(SECOND).toBe(2); });\n`,
      );
      writeFileSync(
        join(orderFixture.root, "vitest.order.config.mjs"),
        `export default {\n` +
          `  test: {\n` +
          `    include: ["test/a.test.ts", "test/b.test.ts"],\n` +
          `    isolate: false,\n` +
          `    cache: false,\n` +
          `    sequence: { shuffle: { files: false, tests: true } },\n` +
          `  },\n` +
          `};\n`,
      );
      const proc = startCompanion();
      let reqId = 1;
      const send = (message) => proc.request({ v: 1, id: reqId++, ...message });
      try {
        const init = await send({
          type: "init",
          root: orderFixture.root,
          runner: "vitest",
          config_path: "vitest.order.config.mjs",
          run_dir: orderFixture.runDir,
          path_map: { ...orderFixture.pathMap, "src/order.ts": "src/order.ts" },
          options: {},
        });
        assert.equal(init.type, "ready", JSON.stringify(init));
        const aId = "test/a.test.ts::a";
        const bId = "test/b.test.ts::b";

        const dry = await send({
          type: "dry_run",
          test_files: ["test/a.test.ts", "test/b.test.ts"],
        });
        assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
        assert.deepEqual(
          dry.tests.map((entry) => [entry.test_id, entry.status]),
          [
            [aId, "pass"],
            [bId, "pass"],
          ],
        );

        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const killed = await send({
          type: "run",
          mutant_id: "s2",
          test_ids: [aId, bId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(killed.status, "killed", JSON.stringify(killed));
        assert.equal(killed.killed_by, bId);

        // Without preserving baseline order, Vitest's BaseSequencer puts the
        // previously failed file (b) ahead of a, causing b to observe store.ready === false.
        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const followUp = await send({
          type: "run",
          mutant_id: null,
          test_ids: [aId, bId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(followUp.status, "survived", JSON.stringify(followUp));
        assert.equal(followUp.tests_executed, 2);
      } finally {
        proc.stop();
        orderFixture.cleanup();
      }
    });

    test("root parallel setupFiles are serialized before inline project user setup", async () => {
      const setupFixture = createFixtureProject({ packageName });
      const origSrc = join(setupFixture.root, "src/static.ts");
      const runSrc = join(setupFixture.runDir, "src/static.ts");
      mkdirSync(dirname(runSrc), { recursive: true });
      writeFileSync(origSrc, "export const FIRST = 1;\n");
      writeFileSync(
        runSrc,
        `// @ts-nocheck\n${PRELUDE}\n` +
          `export const FIRST = (__fallow_m_a("s1") ? 10 : (__fallow_m_c("s1"), 1));\n`,
      );
      writeFileSync(
        join(setupFixture.root, "test/static-user-setup.ts"),
        `import { FIRST } from "../src/static";\n` +
          `(globalThis as { __setupFirst?: number }).__setupFirst = FIRST;\n`,
      );
      writeFileSync(
        join(setupFixture.root, "test/setup-order.test.ts"),
        `import { expect, test } from "vitest";\n` +
          `test("user setup saw active mutant", () => {\n` +
          `  expect((globalThis as { __setupFirst?: number }).__setupFirst).toBe(1);\n` +
          `});\n`,
      );
      writeFileSync(
        join(setupFixture.root, "vitest.parallel-setup.config.mjs"),
        `export default {\n` +
          `  test: {\n` +
          `    sequence: { setupFiles: "parallel" },\n` +
          `    projects: [\n` +
          `      {\n` +
          `        test: {\n` +
          `          name: "unit",\n` +
          `          isolate: false,\n` +
          `          include: ["test/setup-order.test.ts"],\n` +
          `          setupFiles: ["./test/static-user-setup.ts"],\n` +
          `        },\n` +
          `      },\n` +
          `    ],\n` +
          `  },\n` +
          `};\n`,
      );
      const proc = startCompanion();
      let reqId = 1;
      const send = (message) => proc.request({ v: 1, id: reqId++, ...message });
      try {
        const init = await send({
          type: "init",
          root: setupFixture.root,
          runner: "vitest",
          config_path: "vitest.parallel-setup.config.mjs",
          run_dir: setupFixture.runDir,
          path_map: { ...setupFixture.pathMap, "src/static.ts": "src/static.ts" },
          options: {},
        });
        assert.equal(init.type, "ready", JSON.stringify(init));
        const dry = await send({ type: "dry_run", test_files: ["test/setup-order.test.ts"] });
        assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
        assert.equal(dry.incomplete_files, undefined, JSON.stringify(dry));
        const testId = "test/setup-order.test.ts::user setup saw active mutant";
        assert.equal((await send({ type: "reload" })).method, "invalidate");
        const killed = await send({
          type: "run",
          mutant_id: "s1",
          test_ids: [testId],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(killed.status, "killed", JSON.stringify(killed));
        assert.equal(killed.killed_by, testId);
      } finally {
        proc.stop();
        setupFixture.cleanup();
      }
    });

    test("custom sequencer with isolate: false asks for restart_required", async () => {
      const seqFixture = createFixtureProject({ packageName });
      writeFileSync(
        join(seqFixture.root, "vitest.custom-sequencer.config.mjs"),
        `import { BaseSequencer } from "vitest/node";\n` +
          `class CustomSequencer extends BaseSequencer {\n` +
          `  async sort(files) { return super.sort(files); }\n` +
          `}\n` +
          `export default {\n` +
          `  test: {\n` +
          `    include: ["test/math.test.ts"],\n` +
          `    isolate: false,\n` +
          `    sequence: { sequencer: CustomSequencer },\n` +
          `  },\n` +
          `};\n`,
      );
      const proc = startCompanion();
      let reqId = 1;
      const send = (message) => proc.request({ v: 1, id: reqId++, ...message });
      try {
        const init = await send({
          type: "init",
          root: seqFixture.root,
          runner: "vitest",
          config_path: "vitest.custom-sequencer.config.mjs",
          run_dir: seqFixture.runDir,
          path_map: seqFixture.pathMap,
          options: {},
        });
        assert.equal(init.type, "ready", JSON.stringify(init));
        assert.equal(init.capabilities.fresh_modules_per_run, false);
        assert.equal((await send({ type: "reload" })).method, "restart_required");
      } finally {
        proc.stop();
        seqFixture.cleanup();
      }
    });
  });
}

test("effective isolation respects Vitest 4 browser.isolate when browser mode is enabled", () => {
  assert.equal(
    testRunParts.isProjectIsolated({
      config: { isolate: true, browser: { enabled: true, isolate: false } },
    }),
    false,
  );
  assert.equal(
    testRunParts.isProjectIsolated({
      config: { isolate: true, browser: { enabled: true, isolate: true } },
    }),
    true,
  );
  assert.equal(
    testRunParts.isProjectIsolated({
      config: { isolate: true, browser: { enabled: false, isolate: false } },
    }),
    true,
  );
  assert.equal(
    testRunParts.isProjectIsolated({
      config: { isolate: false, browser: { enabled: true, isolate: true } },
    }),
    false,
  );
});

let fixture;

before(() => {
  fixture = createFixtureProject();
});

after(() => {
  fixture?.cleanup();
});

test("a config path that does not exist gives config-load-failed", async () => {
  const other = startCompanion();
  try {
    const response = await other.request({
      v: 1,
      id: 1,
      type: "init",
      root: fixture.root,
      runner: "vitest",
      config_path: "missing.config.mjs",
      run_dir: fixture.runDir,
      path_map: {},
      options: {},
    });
    assert.deepEqual([response.type, response.error?.code], ["error", "config-load-failed"]);
  } finally {
    other.stop();
  }
});

test("a test file that is not a Vitest test file gives test-file-missing", async () => {
  const other = startCompanion();
  try {
    const response = await other.request({
      v: 1,
      id: 1,
      type: "init",
      root: fixture.root,
      runner: "vitest",
      config_path: "vitest.config.mjs",
      run_dir: fixture.runDir,
      path_map: {},
      options: { test_files: ["test/missing.test.ts"] },
    });
    assert.deepEqual([response.type, response.error?.code], ["error", "test-file-missing"]);
  } finally {
    other.stop();
  }
});

test("a path map value outside the run directory is a bad request", async () => {
  const other = startCompanion();
  try {
    const response = await other.request({
      v: 1,
      id: 1,
      type: "init",
      root: fixture.root,
      runner: "vitest",
      config_path: "vitest.config.mjs",
      run_dir: fixture.runDir,
      path_map: { "src/math.ts": "../project/src/math.ts" },
      options: {},
    });
    assert.deepEqual([response.type, response.error?.code], ["error", "bad-request"]);
  } finally {
    other.stop();
  }
});
