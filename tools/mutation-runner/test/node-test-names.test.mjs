import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const PRELUDE = readMutationConstant("PRELUDE");
const FILE = "test/names.test.mjs";
const SKIPPED_FILE = "test/skipped.test.mjs";
const SUBTEST_FILE = "test/subtest.test.mjs";
const SUITE_FILE = "test/suite.test.mjs";
const id = (name) => `${FILE}::${name}`;

/** A project with test names that hold a lone UTF-16 surrogate or a Unicode line break. */
const createProject = () => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-node-names-"));
  const files = {
    "project/package.json": '{"name":"p","type":"module"}\n',
    "project/src/add.mjs": "export const add = (a, b) => a + b;\n",
    [`project/${FILE}`]: [
      'import assert from "node:assert/strict";',
      'import { test } from "node:test";',
      'import { add } from "../src/add.mjs";',
      'test("lone \\uD800", () => assert.equal(add(1, 2), 3));',
      'test("lone \\uD801", () => assert.equal(add(2, 2), 4));',
      'test("pair \\uD83D\\uDE00", () => assert.equal(add(3, 2), 5));',
      'test("line\\u202812", () => assert.equal(add(4, 2), 6));',
      'test("paragraph\\u202912", () => assert.equal(add(5, 2), 7));',
      "",
    ].join("\n"),
    [`project/${SKIPPED_FILE}`]: [
      'import { test } from "node:test";',
      'test("twin", { todo: true }, () => {});',
      'test("twin", { skip: true }, () => {});',
      'test("solo", () => {});',
      "",
    ].join("\n"),
    [`project/${SUBTEST_FILE}`]: [
      'import assert from "node:assert/strict";',
      'import { describe, test } from "node:test";',
      'import { add } from "../src/add.mjs";',
      'describe("suite", () => {',
      '  test("parent", async (t) => {',
      '    await t.test("broken", () => assert.fail("fails without a mutant"));',
      '    await t.test("nested", async (t) => {',
      '      await t.test("leaf", () => assert.equal(add(1, 2), 3));',
      "    });",
      "  });",
      "});",
      "",
    ].join("\n"),
    [`project/${SUITE_FILE}`]: [
      'import assert from "node:assert/strict";',
      'import { describe, test } from "node:test";',
      'import { add } from "../src/add.mjs";',
      'test("same", () => { if (add(1, 2) !== 3) process.exit(1); });',
      'describe("same", () => {',
      '  test("leaf", () => assert.ok(add));',
      "});",
      "",
    ].join("\n"),
    "run/files/src/add.mjs": `${PRELUDE}
export const add = (a, b) => (__fallow_m_a("m1") ? (a - b) : (__fallow_m_c("m1"), (a + b)));
`,
  };
  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  return {
    root: join(workspace, "project"),
    runDir: join(workspace, "run"),
    pathMap: { "src/add.mjs": "files/src/add.mjs" },
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

describe("node-test adapter that selects tests by name", () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ id: nextId++, ...message });

  before(async () => {
    project = createProject();
    companion = startCompanion();
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "node-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: project.pathMap,
      options: { env: {} },
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
  });

  after(() => {
    companion?.stop();
    project?.cleanup();
  });

  test("a run selects each test by the id that the dry run gave", async () => {
    const dryRun = await request({ type: "dry_run", test_files: [FILE] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    const ids = [
      id("lone �"),
      id("lone � (2)"),
      id("pair 😀"),
      id("line\u202812"),
      id("paragraph\u202912"),
    ];
    assert.deepEqual(
      dryRun.tests.map((entry) => entry.test_id),
      ids,
    );
    assert.deepEqual(dryRun.duplicate_test_ids, [id("lone �"), id("lone � (2)")]);
    const result = await request({
      type: "run",
      mutant_id: "m1",
      test_ids: ids,
      timeout_ms: 10_000,
      bail: false,
    });
    assert.equal(result.type, "run_result", JSON.stringify(result));
    assert.deepEqual(
      result.tests.map((entry) => [entry.test_id, entry.status]),
      ids.map((testId) => [testId, "fail"]),
    );
  });

  // The parent test fails too, so the scheduler drops it from each request.
  // Without the parent in the name pattern, `node:test` runs no subtest.
  test("a subtest runs without its failed parent in the request", async () => {
    const dryRun = await request({ type: "dry_run", test_files: [SUBTEST_FILE] });
    const leaf = `${SUBTEST_FILE}::suite > parent > nested > leaf`;
    assert.deepEqual(
      dryRun.tests.filter((entry) => entry.status === "pass").map((entry) => entry.test_id),
      [leaf, `${SUBTEST_FILE}::suite > parent > nested`],
    );
    const run = { type: "run", test_ids: [leaf], timeout_ms: 10_000, bail: true };
    const control = await request({ ...run, mutant_id: null });
    assert.deepEqual([control.status, control.tests_executed], ["survived", 1]);
    const mutant = await request({ ...run, mutant_id: "m1" });
    assert.deepEqual([mutant.status, mutant.killed_by], ["killed", leaf]);
  });

  test("a test with the name of a suite is no parent of the tests in the suite", async () => {
    await request({ type: "dry_run", test_files: [SUITE_FILE] });
    const leaf = `${SUITE_FILE}::same > leaf`;
    const run = { type: "run", test_ids: [leaf], timeout_ms: 10_000, bail: true };
    const mutant = await request({ ...run, mutant_id: "m1" });
    assert.deepEqual([mutant.status, mutant.tests_executed], ["survived", 1]);
  });

  test("skipped or todo twins are not duplicates", async () => {
    const dryRun = await request({ type: "dry_run", test_files: [SKIPPED_FILE] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    assert.deepEqual(dryRun.duplicate_test_ids, []);
  });
});
