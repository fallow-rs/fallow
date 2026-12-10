import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const PRELUDE = readMutationConstant("PRELUDE");
const FIRST_FILE = "test/first.test.ts";
const SECOND_FILE = "test/second.test.ts";
const AFTER_FILE = "test/after.test.ts";
const LOAD_ERROR_FILE = "test/load-error.test.ts";
const TODO_AFTER_FILE = "test/todo-after.test.ts";
const FAIL_AFTER_FILE = "test/fail-after.test.ts";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const hasBun = bun.status === 0;

if (!hasBun && process.env.FALLOW_REQUIRE_BUN === "1") {
  throw new Error("FALLOW_REQUIRE_BUN=1 is set, but bun is not on PATH");
}

const ADAPTERS = [
  {
    runner: "bun-test",
    runtime: "bun",
    testImport: 'import { afterAll, expect, test } from "bun:test";',
    afterHook: "afterAll",
    assertion: "expect(keep(2)).toBe(2)",
    skip: !hasBun || process.platform === "win32",
  },
  {
    runner: "node-test",
    runtime: process.execPath,
    testImport:
      'import assert from "node:assert/strict";\nimport { after, test } from "node:test";',
    afterHook: "after",
    assertion: "assert.equal(keep(2), 2)",
    skip: process.platform === "win32",
  },
];

const createSignalProject = ({ runner, testImport, afterHook, assertion }) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-signal-"));
  const root = join(workspace, "project");
  const runDir = join(workspace, "run");
  const trigger = join(workspace, "sigkill.flag");
  const files = {
    "project/package.json": '{"name":"p","type":"module"}\n',
    "project/src/keep.ts": "export const keep = (value: number): number => value;\n",
    [`project/${FIRST_FILE}`]: [
      testImport,
      'import { keep } from "../src/keep.ts";',
      `test("passes", () => { ${assertion}; });`,
      "",
    ].join("\n"),
    [`project/${SECOND_FILE}`]: [
      'import { existsSync } from "node:fs";',
      testImport,
      'import { keep } from "../src/keep.ts";',
      'test("runs", () => {',
      `  if (existsSync(${JSON.stringify(trigger)})) process.kill(process.pid, "SIGKILL");`,
      `  ${assertion};`,
      "});",
      "",
    ].join("\n"),
    [`project/${AFTER_FILE}`]: [
      'import { existsSync } from "node:fs";',
      testImport,
      'import { keep } from "../src/keep.ts";',
      'test("passes before signal", () => {',
      `  ${assertion};`,
      "});",
      `${afterHook}(async () => {`,
      "  await new Promise((resolve) => setImmediate(resolve));",
      `  if (existsSync(${JSON.stringify(trigger)})) process.kill(process.pid, "SIGKILL");`,
      "});",
      "",
    ].join("\n"),
    [`project/${LOAD_ERROR_FILE}`]: [
      'import { existsSync } from "node:fs";',
      testImport,
      'import { keep } from "../src/keep.ts";',
      `if (existsSync(${JSON.stringify(trigger)})) throw new Error("load failure");`,
      `test("loads", () => { ${assertion}; });`,
      "",
    ].join("\n"),
    "run/files/src/keep.ts": `// @ts-nocheck
${PRELUDE}
export const keep = (value: number): number => (__fallow_m_a("m1") ? value : (__fallow_m_c("m1"), value));
`,
  };
  if (runner === "node-test") {
    files[`project/${TODO_AFTER_FILE}`] = [
      'import { existsSync } from "node:fs";',
      testImport,
      'import { keep } from "../src/keep.ts";',
      'test.todo("passes before signal", () => { throw new Error("TODO"); });',
      'test("passes before signal", () => {',
      `  ${assertion};`,
      "});",
      `${afterHook}(async () => {`,
      "  await new Promise((resolve) => setImmediate(resolve));",
      `  if (existsSync(${JSON.stringify(trigger)})) process.kill(process.pid, "SIGKILL");`,
      "});",
      "",
    ].join("\n");
    files[`project/${FAIL_AFTER_FILE}`] = [
      'import { existsSync } from "node:fs";',
      testImport,
      'import { keep } from "../src/keep.ts";',
      'test("fails before signal", () => {',
      `  if (existsSync(${JSON.stringify(trigger)})) assert.equal(1, 2);`,
      `  ${assertion};`,
      "});",
      `${afterHook}(async () => {`,
      "  await new Promise((resolve) => setImmediate(resolve));",
      `  if (existsSync(${JSON.stringify(trigger)})) process.kill(process.pid, "SIGKILL");`,
      "});",
      "",
    ].join("\n");
  }
  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  return {
    root,
    runDir,
    trigger,
    pathMap: { "src/keep.ts": "files/src/keep.ts" },
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

for (const adapter of ADAPTERS) {
  describe(
    `${adapter.runner} adapter on a signal-terminated test process`,
    { skip: adapter.skip },
    () => {
      let project;
      let companion;
      let nextId = 1;
      const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

      before(async () => {
        project = createSignalProject(adapter);
        companion = startCompanion({ runtime: adapter.runtime });
        const ready = await request({
          type: "init",
          root: project.root,
          runner: adapter.runner,
          config_path: null,
          run_dir: project.runDir,
          path_map: project.pathMap,
          options: { env: {} },
        });
        assert.equal(ready.type, "ready", JSON.stringify(ready));
        const dryFiles = [FIRST_FILE, SECOND_FILE, AFTER_FILE, LOAD_ERROR_FILE];
        if (adapter.runner === "node-test") dryFiles.push(TODO_AFTER_FILE, FAIL_AFTER_FILE);
        const dryRun = await request({ type: "dry_run", test_files: dryFiles });
        assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
        assert.deepEqual(dryRun.unhandled_errors, [], JSON.stringify(dryRun));
        writeFileSync(project.trigger, "1");
      });

      after(async () => {
        await request({ type: "shutdown" }).catch(() => {});
        companion?.stop();
        project?.cleanup();
      });

      test("SIGKILL on the first test file is a runtime_error, not killed", async () => {
        const result = await request({
          type: "run",
          mutant_id: "m1",
          test_ids: [`${SECOND_FILE}::runs`],
          timeout_ms: 10_000,
          bail: true,
        });
        assert.equal(result.type, "run_result", JSON.stringify(result));
        assert.equal(result.status, "runtime_error", JSON.stringify(result));
        assert.equal(result.killed_by, null);
        assert.equal(result.tests_executed, 0);
        assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
        assert.equal(result.unhandled_errors[0].file, SECOND_FILE);
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
      });

      test("SIGKILL on a second test file after one passing test is a runtime_error, not killed", async () => {
        const result = await request({
          type: "run",
          mutant_id: "m1",
          test_ids: [`${FIRST_FILE}::passes`, `${SECOND_FILE}::runs`],
          timeout_ms: 10_000,
          bail: true,
        });
        assert.equal(result.type, "run_result", JSON.stringify(result));
        assert.equal(result.status, "runtime_error", JSON.stringify(result));
        assert.equal(result.killed_by, null);
        assert.equal(result.tests_executed, 1);
        assert.deepEqual(result.tests, [{ test_id: `${FIRST_FILE}::passes`, status: "pass" }]);
        assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
        assert.equal(result.unhandled_errors[0].file, SECOND_FILE);
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
      });

      test("SIGKILL in an after hook after the requested test passes is a runtime_error, not killed or survived", async () => {
        const result = await request({
          type: "run",
          mutant_id: "m1",
          test_ids: [`${AFTER_FILE}::passes before signal`],
          timeout_ms: 10_000,
          bail: true,
        });
        assert.equal(result.type, "run_result", JSON.stringify(result));
        assert.equal(result.status, "runtime_error", JSON.stringify(result));
        assert.equal(result.killed_by, null);
        if (adapter.runner === "node-test") {
          assert.equal(result.tests_executed, 1, JSON.stringify(result));
        }
        assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
        assert.equal(result.unhandled_errors[0].file, AFTER_FILE);
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
      });

      test("with bail false, a load error in file A followed by SIGKILL in file B puts the signal error first", async () => {
        const result = await request({
          type: "run",
          mutant_id: "m1",
          test_ids: [`${LOAD_ERROR_FILE}::loads`, `${SECOND_FILE}::runs`],
          timeout_ms: 10_000,
          bail: false,
        });
        assert.equal(result.type, "run_result", JSON.stringify(result));
        assert.equal(result.status, "runtime_error", JSON.stringify(result));
        assert.equal(result.killed_by, null);
        assert.equal(result.unhandled_errors.length, 2, JSON.stringify(result));
        assert.equal(result.unhandled_errors[0].file, SECOND_FILE);
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
        assert.equal(result.unhandled_errors[1].file, LOAD_ERROR_FILE);
      });

      test("dry_run still reports a SIGKILL-terminated test file in unhandled_errors", async () => {
        const result = await request({
          type: "dry_run",
          test_files: [SECOND_FILE],
        });
        assert.equal(result.type, "dry_run_result", JSON.stringify(result));
        assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
        assert.equal(result.unhandled_errors[0].file, SECOND_FILE);
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
      });

      if (adapter.runner === "node-test") {
        test("SIGKILL after a failing todo test and a passing test is still runtime_error, not survived", async () => {
          for (const bail of [true, false]) {
            const result = await request({
              type: "run",
              mutant_id: "m1",
              test_ids: [`${TODO_AFTER_FILE}::passes before signal (2)`],
              timeout_ms: 10_000,
              bail,
            });
            assert.equal(result.type, "run_result", JSON.stringify(result));
            assert.equal(result.status, "runtime_error", JSON.stringify(result));
            assert.equal(result.killed_by, null);
            assert.equal(result.tests_executed, 1, JSON.stringify(result));
            assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
            assert.equal(result.unhandled_errors[0].file, TODO_AFTER_FILE);
            assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
          }
        });

        test("with bail false, SIGKILL after a failing test records the signal in unhandled_errors", async () => {
          const result = await request({
            type: "run",
            mutant_id: "m1",
            test_ids: [`${FAIL_AFTER_FILE}::fails before signal`],
            timeout_ms: 10_000,
            bail: false,
          });
          assert.equal(result.type, "run_result", JSON.stringify(result));
          assert.equal(result.status, "killed", JSON.stringify(result));
          assert.equal(result.killed_by, `${FAIL_AFTER_FILE}::fails before signal`);
          assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
          assert.equal(result.unhandled_errors[0].file, FAIL_AFTER_FILE);
          assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
        });
      }
    },
  );
}
