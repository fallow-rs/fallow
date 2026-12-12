import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const hasBun = bun.status === 0;
if (!hasBun && process.env.FALLOW_REQUIRE_BUN === "1") {
  throw new Error("FALLOW_REQUIRE_BUN=1 is set, but bun is not on PATH");
}

const PRELUDE = readMutationConstant("PRELUDE");
const FILE_A = "test/a.test.ts";
const FILE_B = "test/b.test.ts";
const FILE_C = "test/c.test.ts";
const FILE_DUP = "test/dup.test.ts";
const FILE_LOAD_ERR = "test/load-err.test.ts";
const FILE_LEAD_SPACE = "test/lead-space.test.ts";
const FILE_EMPTY_SUITE = "test/empty-suite.test.ts";
const FILE_SYMLINK = "test/sym.test.ts";
const FILE_TRANSIENT_KILL = "test/transient-kill.test.ts";
const FILE_ASYNC_ERR = "test/async-err.test.ts";
const FILE_LEAK = "test/leak.test.ts";
const FILE_VICTIM = "test/victim.test.ts";
const FILE_HIDDEN = "test/hidden.test.ts";
const FILE_HIDDEN_VICTIM = "test/hidden-victim.test.ts";
const FILE_FALLBACK = "test/fallback.test.ts";
const FILE_GUARDED = "test/guarded.test.ts";
const PKG_A = "packages/pkg/src/p1.test.ts";
const PKG_B = "packages/pkg/src/p2.test.ts";
const PKG_FAIL = "packages/pkg/src/p-fail.test.ts";
const RAND_D = "packages/rand/src/d.test.ts";
const RAND_A = "packages/rand/src/a.test.ts";
const RAND_C = "packages/rand/src/c.test.ts";
const RAND_B = "packages/rand/src/b.test.ts";

const readLog = (path) =>
  existsSync(path)
    ? readFileSync(path, "utf8")
        .split("\n")
        .filter((line) => line.length > 0)
    : [];

const createProject = () => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-bun-batch-"));
  const root = join(workspace, "project");
  const runDir = join(workspace, "run");
  const eventsLog = join(workspace, "events.log");
  const killOnceFlag = join(workspace, "kill-once.flag");
  const asyncErrFlag = join(workspace, "async-err.flag");
  const logLine = (tag) =>
    `appendFileSync(${JSON.stringify(eventsLog)}, ${JSON.stringify(`${tag}\n`)});`;

  const files = {
    "project/package.json": '{"name":"p","private":true,"type":"module"}\n',
    "project/bunfig.toml": '[test]\npreload = ["./root-preload.ts"]\n',
    "project/root-preload.ts": [
      'import { appendFileSync } from "node:fs";',
      logLine("root-preload"),
      "",
    ].join("\n"),
    "project/src/setup.ts": [
      'import { appendFileSync } from "node:fs";',
      logLine("shared-setup"),
      "export const READY = true;",
      "",
    ].join("\n"),
    "project/src/calc.ts": [
      "export const add = (a: number, b: number): number => a + b;",
      "export const mul = (a: number, b: number): number => a * b;",
      "export const identity = (n: number): number => n;",
      "",
    ].join("\n"),
    [`project/${FILE_A}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { describe, expect, test } from "bun:test";',
      'import { READY } from "../src/setup";',
      'import { add, identity, mul } from "../src/calc";',
      'describe("math", () => {',
      '  test("adds", () => {',
      `    ${logLine("run:a:adds")}`,
      "    expect(READY).toBe(true);",
      "    expect(add(2, 3)).toBe(5);",
      "  });",
      "});",
      'test("shared title", () => {',
      `  ${logLine("run:a:shared")}`,
      "  expect(identity(1)).toBe(1);",
      "});",
      'test("unrequested in a", () => {',
      `  ${logLine("run:a:unrequested")}`,
      "  expect(mul(2, 3)).toBe(6);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_B}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { describe, expect, test } from "bun:test";',
      'import { READY } from "../src/setup";',
      'import { add, identity, mul } from "../src/calc";',
      'test("multiplies", () => {',
      `  ${logLine("run:b:multiplies")}`,
      "  expect(READY).toBe(true);",
      "  expect(mul(2, 3)).toBe(6);",
      "});",
      'test("shared title", () => {',
      `  ${logLine("run:b:shared")}`,
      "  expect(identity(2)).toBe(2);",
      "});",
      // Flat space-separated name that matches `describe("math") > test("adds")` under `-t`.
      'test("math adds", () => {',
      `  ${logLine("run:b:math-adds")}`,
      "  expect(add(1, 1)).toBe(2);",
      "});",
      'describe("nested", () => {',
      '  test("checks identity", () => {',
      `    ${logLine("run:b:nested")}`,
      "    expect(identity(3)).toBe(3);",
      "  });",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_C}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { READY } from "../src/setup";',
      'import { identity } from "../src/calc";',
      'test("only in c", () => {',
      `  ${logLine("run:c:only")}`,
      "  expect(READY).toBe(true);",
      "  expect(identity(4)).toBe(4);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_DUP}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("twin", () => {',
      `  ${logLine("run:dup:twin1")}`,
      "  expect(identity(1)).toBe(1);",
      "});",
      'test("twin", () => {',
      `  ${logLine("run:dup:twin2")}`,
      "  expect(identity(2)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_LOAD_ERR}`]: [
      'import { expect, test } from "bun:test";',
      'import { add } from "../src/calc";',
      'if (add(1, 1) !== 2) throw new Error("load broken by mutant");',
      'test("after load", () => {',
      "  expect(add(1, 1)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_LEAD_SPACE}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test(" foo", () => {',
      `  ${logLine("run:lead-space:foo")}`,
      "  expect(identity(1)).toBe(1);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_EMPTY_SUITE}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { describe, expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'describe("", () => {',
      '  test("foo", () => {',
      `    ${logLine("run:empty-suite:unwanted")}`,
      '    throw new Error("unwanted empty-suite test ran");',
      "  });",
      "});",
      'test("f oo", () => {',
      `  ${logLine("run:empty-suite:wanted")}`,
      "  expect(identity(2)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    "project/test/actual-target.ts": [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("from symlink", () => {',
      `  ${logLine("run:symlink:target")}`,
      "  expect(identity(5)).toBe(5);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_TRANSIENT_KILL}`]: [
      'import { existsSync, unlinkSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("kills once", () => {',
      `  if (existsSync(${JSON.stringify(killOnceFlag)})) {`,
      `    unlinkSync(${JSON.stringify(killOnceFlag)});`,
      '    process.kill(process.pid, "SIGKILL");',
      "  }",
      "  expect(identity(1)).toBe(1);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_ASYNC_ERR}`]: [
      'import { existsSync } from "node:fs";',
      'import { afterAll, expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("passes then throws async", () => {',
      "  expect(identity(1)).toBe(1);",
      "});",
      "afterAll(async () => {",
      `  if (!existsSync(${JSON.stringify(asyncErrFlag)})) return;`,
      '  setTimeout(() => { throw new Error("outside B"); }, 1);',
      "  await new Promise((resolve) => setTimeout(resolve, 25));",
      "});",
      "",
    ].join("\n"),
    // The file leaves a global value that a later file in the same process
    // reads. Each file passes in a process of its own.
    [`project/${FILE_LEAK}`]: [
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("leaves production mode", () => {',
      '  process.env.FALLOW_TEST_MODE = "production";',
      "  expect(identity(1)).toBe(1);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_VICTIM}`]: [
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("needs development mode", () => {',
      "  expect(process.env.FALLOW_TEST_MODE).toBeUndefined();",
      "  expect(identity(2)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    // The file sets a global value when it loads. With the `m_mul` mutant
    // it registers no test, so the JUnit report of a batch does not list it.
    [`project/${FILE_HIDDEN}`]: [
      'import { expect, test } from "bun:test";',
      'import { mul } from "../src/calc";',
      'process.env.FALLOW_TEST_HIDDEN = "set";',
      "if (mul(2, 3) === 6) {",
      '  test("registers without the mutant", () => {',
      "    expect(mul(2, 3)).toBe(6);",
      "  });",
      "}",
      "",
    ].join("\n"),
    [`project/${FILE_HIDDEN_VICTIM}`]: [
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("needs no hidden value", () => {',
      "  expect(process.env.FALLOW_TEST_HIDDEN).toBeUndefined();",
      "  expect(identity(2)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    // The file leaves a global value that hides the `m_add` mutant from a
    // later file of the same process. Alone, the later file kills it.
    [`project/${FILE_FALLBACK}`]: [
      'import { expect, test } from "bun:test";',
      'import { identity } from "../src/calc";',
      'test("turns the fallback on", () => {',
      '  process.env.FALLOW_TEST_FALLBACK = "on";',
      "  expect(identity(1)).toBe(1);",
      "});",
      "",
    ].join("\n"),
    [`project/${FILE_GUARDED}`]: [
      'import { expect, test } from "bun:test";',
      'import { add } from "../src/calc";',
      'test("adds unless the fallback is on", () => {',
      '  expect(process.env.FALLOW_TEST_FALLBACK === "on" || add(2, 3) === 5).toBe(true);',
      "});",
      "",
    ].join("\n"),
    "project/packages/pkg/bunfig.toml": '[test]\npreload = ["./pkg-preload.ts"]\n',
    "project/packages/pkg/pkg-preload.ts": [
      'import { appendFileSync } from "node:fs";',
      logLine("pkg-preload"),
      "",
    ].join("\n"),
    [`project/${PKG_A}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../../../src/calc";',
      'test("pkg one", () => {',
      `  ${logLine("run:pkg:p1")}`,
      "  expect(identity(1)).toBe(1);",
      "});",
      "",
    ].join("\n"),
    [`project/${PKG_B}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { identity } from "../../../src/calc";',
      'test("pkg two", () => {',
      `  ${logLine("run:pkg:p2")}`,
      "  expect(identity(2)).toBe(2);",
      "});",
      "",
    ].join("\n"),
    [`project/${PKG_FAIL}`]: [
      'import { appendFileSync } from "node:fs";',
      'import { expect, test } from "bun:test";',
      'import { mul } from "../../../src/calc";',
      'test("pkg multiplies", () => {',
      `  ${logLine("run:pkg:fail")}`,
      "  expect(mul(2, 3)).toBe(6);",
      "});",
      "",
    ].join("\n"),
    "project/packages/rand/bunfig.toml": "[test]\nrandomize = true\n",
    ...[RAND_D, RAND_A, RAND_C, RAND_B].reduce((acc, filePath) => {
      const label = filePath.split("/").at(-1);
      acc[`project/${filePath}`] = [
        'import { expect, test } from "bun:test";',
        'import { mul } from "../../../src/calc";',
        `test(${JSON.stringify(label)}, () => { expect(mul(2, 3)).toBe(6); });`,
        "",
      ].join("\n");
      return acc;
    }, {}),
    // m_add breaks add(), m_mul breaks mul(), m_noop keeps original behavior.
    "run/files/src/calc.ts": `// @ts-nocheck
${PRELUDE}
export const add = (a: number, b: number): number => (__fallow_m_a("m_add") ? a - b : (__fallow_m_c("m_add"), a + b));
export const mul = (a: number, b: number): number => (__fallow_m_a("m_mul") ? a + b : (__fallow_m_c("m_mul"), a * b));
export const identity = (n: number): number => (__fallow_m_a("m_noop") ? n : (__fallow_m_c("m_noop"), n));
`,
  };

  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  let hasSymlink = false;
  if (process.platform !== "win32") {
    symlinkSync(join(root, "test/actual-target.ts"), join(root, FILE_SYMLINK));
    hasSymlink = true;
  }

  return {
    root,
    runDir,
    eventsLog,
    killOnceFlag,
    asyncErrFlag,
    hasSymlink,
    pathMap: { "src/calc.ts": "files/src/calc.ts" },
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

describe("bun-test adapter batches covering test files per mutant", { skip: !hasBun }, () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });
  const resetLog = () => rmSync(project.eventsLog, { force: true });

  before(async () => {
    project = createProject();
    companion = startCompanion({ runtime: "bun" });
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "bun-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: project.pathMap,
      options: { env: {} },
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
    const dryFiles = [
      FILE_A,
      FILE_B,
      FILE_C,
      FILE_DUP,
      FILE_LOAD_ERR,
      FILE_LEAD_SPACE,
      FILE_EMPTY_SUITE,
      ...(project.hasSymlink ? [FILE_SYMLINK] : []),
      FILE_TRANSIENT_KILL,
      FILE_ASYNC_ERR,
      FILE_LEAK,
      FILE_VICTIM,
      FILE_HIDDEN,
      FILE_HIDDEN_VICTIM,
      FILE_FALLBACK,
      FILE_GUARDED,
      PKG_A,
      PKG_B,
      PKG_FAIL,
      RAND_D,
      RAND_A,
      RAND_C,
      RAND_B,
    ];
    const dryRun = await request({
      type: "dry_run",
      test_files: dryFiles,
    });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    assert.deepEqual(dryRun.unhandled_errors, [], JSON.stringify(dryRun));
  });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  test("covering files under one bunfig run in one bun test process with one setup init", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      test_ids: [
        `${FILE_C}::only in c`,
        `${FILE_B}::nested > checks identity`,
        `${FILE_A}::shared title`,
        `${FILE_B}::shared title`,
      ],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 4, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      1,
      `expected one bun test process: ${JSON.stringify(events)}`,
    );
    assert.equal(
      events.filter((event) => event === "shared-setup").length,
      1,
      `expected one shared setup init: ${JSON.stringify(events)}`,
    );
    assert.deepEqual(
      events.filter((event) => event.startsWith("run:")),
      ["run:c:only", "run:b:shared", "run:b:nested", "run:a:shared"],
    );
  });

  test("a colliding unrequested test name splits the batch so the unrequested test does not run", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      // FILE_A requests `shared title` while FILE_B has an unrequested `shared title`.
      test_ids: [`${FILE_A}::shared title`, `${FILE_B}::multiplies`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      2,
      `expected split across two processes: ${JSON.stringify(events)}`,
    );
    assert.ok(
      !events.includes("run:b:shared"),
      `unrequested test in FILE_B must not run: ${JSON.stringify(events)}`,
    );
  });

  test("a describe + test name colliding with a flat space-separated test name splits the batch", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      // FILE_A requests `math > adds`; FILE_B has unrequested `math adds`.
      test_ids: [`${FILE_A}::math > adds`, `${FILE_B}::multiplies`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      2,
      `expected split across two processes: ${JSON.stringify(events)}`,
    );
    assert.ok(
      !events.includes("run:b:math-adds"),
      `unrequested flat test in FILE_B must not run: ${JSON.stringify(events)}`,
    );
  });

  test("bail stops on the first failing file and skips later files in the batch", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_B}::multiplies`, `${FILE_C}::only in c`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${FILE_B}::multiplies`);
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      1,
      `expected one bun test process: ${JSON.stringify(events)}`,
    );
    assert.ok(
      !events.includes("run:c:only"),
      `later file in batch must be skipped on bail: ${JSON.stringify(events)}`,
    );
  });

  test("contiguous files under different bunfig.toml folders batch per folder", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      test_ids: [
        `${FILE_C}::only in c`,
        `${FILE_A}::shared title`,
        `${PKG_A}::pkg one`,
        `${PKG_B}::pkg two`,
      ],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 4, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      1,
      `expected one root process: ${JSON.stringify(events)}`,
    );
    assert.equal(
      events.filter((event) => event === "pkg-preload").length,
      1,
      `expected one package process: ${JSON.stringify(events)}`,
    );
  });

  test("interleaved bunfig.toml folders keep request order for bail", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_C}::only in c`, `${PKG_FAIL}::pkg multiplies`, `${FILE_B}::multiplies`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${PKG_FAIL}::pkg multiplies`, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.ok(!events.includes("run:b:multiplies"), JSON.stringify(events));
  });

  test("randomize=true bunfig keeps file request order for bail", async () => {
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [
        `${RAND_D}::d.test.ts`,
        `${RAND_A}::a.test.ts`,
        `${RAND_C}::c.test.ts`,
        `${RAND_B}::b.test.ts`,
      ],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${RAND_D}::d.test.ts`, JSON.stringify(result));
  });

  test("a leading-space requested test splits from an empty-describe unrequested test", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      test_ids: [`${FILE_LEAD_SPACE}:: foo`, `${FILE_EMPTY_SUITE}::f oo`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.ok(
      !events.includes("run:empty-suite:unwanted"),
      `unwanted empty-suite test must not run: ${JSON.stringify(events)}`,
    );
  });

  test(
    "a symlinked test file maps back to its discovered path in a batch",
    { skip: process.platform === "win32" },
    async () => {
      resetLog();
      const result = await request({
        type: "run",
        mutant_id: "m_noop",
        test_ids: [`${FILE_SYMLINK}::from symlink`, `${FILE_C}::only in c`],
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(result.status, "survived", JSON.stringify(result));
      assert.equal(result.tests_executed, 2, JSON.stringify(result));
      const events = readLog(project.eventsLog);
      assert.equal(
        events.filter((event) => event === "root-preload").length,
        1,
        `expected one bun test process: ${JSON.stringify(events)}`,
      );
    },
  );

  test(
    "a transient SIGKILL on a multi-file batch still reports runtime_error when retries pass",
    {
      skip: process.platform === "win32",
    },
    async () => {
      writeFileSync(project.killOnceFlag, "1");
      try {
        const result = await request({
          type: "run",
          mutant_id: "m_noop",
          test_ids: [`${FILE_C}::only in c`, `${FILE_TRANSIENT_KILL}::kills once`],
          timeout_ms: 10_000,
          bail: true,
        });
        assert.equal(result.status, "runtime_error", JSON.stringify(result));
        assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
        assert.match(result.unhandled_errors[0].message, /SIGKILL/u);
      } finally {
        rmSync(project.killOnceFlag, { force: true });
      }
    },
  );

  test("an async outside-test error in the second file attributes the error to that file", async () => {
    writeFileSync(project.asyncErrFlag, "1");
    try {
      const result = await request({
        type: "run",
        mutant_id: "m_noop",
        test_ids: [`${FILE_C}::only in c`, `${FILE_ASYNC_ERR}::passes then throws async`],
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(result.status, "killed", JSON.stringify(result));
      assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
      assert.equal(result.unhandled_errors[0].file, FILE_ASYNC_ERR);
      assert.match(result.unhandled_errors[0].message, /outside B/u);
    } finally {
      rmSync(project.asyncErrFlag, { force: true });
    }
  });

  test("with bail false, a load error in file A and assertion failure in file B report both", async () => {
    const result = await request({
      type: "run",
      mutant_id: "m_add",
      test_ids: [`${FILE_LOAD_ERR}::after load`, `${FILE_A}::math > adds`],
      timeout_ms: 10_000,
      bail: false,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${FILE_A}::math > adds`);
    assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
    assert.equal(result.unhandled_errors[0].file, FILE_LOAD_ERR);
    assert.match(result.unhandled_errors[0].message, /load broken by mutant/u);
  });

  test("a load error in one file of a multi-file batch attributes the error to that file", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_add",
      test_ids: [`${FILE_C}::only in c`, `${FILE_LOAD_ERR}::after load`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, null);
    assert.equal(result.unhandled_errors.length, 1, JSON.stringify(result));
    assert.equal(result.unhandled_errors[0].file, FILE_LOAD_ERR);
    assert.match(result.unhandled_errors[0].message, /load broken by mutant/u);
  });

  test("a later file requesting a test that collides with an earlier file's unrequested test splits the batch", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      // FILE_A has unrequested `shared title`; FILE_B requests `shared title`.
      test_ids: [`${FILE_A}::unrequested in a`, `${FILE_B}::shared title`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      2,
      `expected split across two processes: ${JSON.stringify(events)}`,
    );
    assert.ok(
      !events.includes("run:a:shared"),
      `unrequested test in FILE_A must not run: ${JSON.stringify(events)}`,
    );
  });

  test("a failing test in a later file of one batch kills the mutant after a run of each file alone", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_C}::only in c`, `${FILE_B}::multiplies`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${FILE_B}::multiplies`);
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      3,
      `expected the batch and one process for each file: ${JSON.stringify(events)}`,
    );
  });

  test("a failure that only an earlier file of the batch causes is no kill", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_LEAK}::leaves production mode`, `${FILE_VICTIM}::needs development mode`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
  });

  test("a failure after a first file with no reported test is no kill of the later file", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [
        `${FILE_HIDDEN}::registers without the mutant`,
        `${FILE_HIDDEN_VICTIM}::needs no hidden value`,
      ],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.notEqual(
      result.killed_by,
      `${FILE_HIDDEN_VICTIM}::needs no hidden value`,
      JSON.stringify(result),
    );
  });

  test("a batch that passes keeps the survivor without isolate_passing_batches", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_add",
      test_ids: [
        `${FILE_FALLBACK}::turns the fallback on`,
        `${FILE_GUARDED}::adds unless the fallback is on`,
      ],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.isolated_after_pass, undefined, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(events.filter((event) => event === "root-preload").length, 1);
  });

  test("a batch that passes runs each file alone with isolate_passing_batches", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_add",
      test_ids: [
        `${FILE_FALLBACK}::turns the fallback on`,
        `${FILE_GUARDED}::adds unless the fallback is on`,
      ],
      timeout_ms: 10_000,
      bail: true,
      isolate_passing_batches: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${FILE_GUARDED}::adds unless the fallback is on`);
    assert.equal(result.isolated_after_pass, true, JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      3,
      `expected the batch and one process for each file: ${JSON.stringify(events)}`,
    );
  });

  test("a kill in a later batch of the run gets no isolated_after_pass mark", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_C}::only in c`, `${FILE_A}::shared title`, `${PKG_FAIL}::pkg multiplies`],
      timeout_ms: 10_000,
      bail: true,
      isolate_passing_batches: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.killed_by, `${PKG_FAIL}::pkg multiplies`);
    assert.equal(result.isolated_after_pass, undefined, JSON.stringify(result));
  });

  test("a batch with a kill in its first file does not run again with isolate_passing_batches", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_mul",
      test_ids: [`${FILE_B}::multiplies`, `${FILE_C}::only in c`],
      timeout_ms: 10_000,
      bail: false,
      isolate_passing_batches: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
    assert.equal(result.isolated_after_pass, undefined, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(events.filter((event) => event === "root-preload").length, 1);
  });

  test("duplicate test names inside one file keep per-file suffixes when batched", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: "m_noop",
      test_ids: [`${FILE_DUP}::twin`, `${FILE_DUP}::twin (2)`, `${FILE_C}::only in c`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 3, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(
      events.filter((event) => event === "root-preload").length,
      1,
      `expected one bun test process: ${JSON.stringify(events)}`,
    );
  });

  test("a control run with null mutant_id batches files cleanly", async () => {
    resetLog();
    const result = await request({
      type: "run",
      mutant_id: null,
      test_ids: [`${FILE_C}::only in c`, `${FILE_B}::multiplies`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "survived", JSON.stringify(result));
    assert.equal(result.tests_executed, 2, JSON.stringify(result));
    const events = readLog(project.eventsLog);
    assert.equal(events.filter((event) => event === "root-preload").length, 1);
  });
});

describe("bun-test batch resets loop_budget_ms at each file boundary", { skip: !hasBun }, () => {
  const bunHasThreadClock =
    hasBun &&
    spawnSync("bun", ["-e", "process.stdout.write(typeof process.threadCpuUsage)"], {
      encoding: "utf8",
    }).stdout.trim() === "function";
  let workspace;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  before(async () => {
    workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-bun-batch-loop-"));
    const root = join(workspace, "project");
    const runDir = join(workspace, "run");
    const preloadLog = join(workspace, "preload.log");
    const files = {
      "project/package.json": '{"name":"p","type":"module"}\n',
      "project/bunfig.toml": '[test]\npreload = ["./preload.ts"]\n',
      "project/preload.ts": `import { appendFileSync } from "node:fs";\nappendFileSync(${JSON.stringify(preloadLog)}, "init\\n");\n`,
      "project/src/work.ts": "export function burn(_ms: number): number { return 1; }\n",
      "project/test/first.test.ts": [
        'import { expect, test } from "bun:test";',
        'import { burn } from "../src/work";',
        'test("first work", () => { expect(burn(80)).toBe(1); });',
        "",
      ].join("\n"),
      "project/test/second.test.ts": [
        'import { expect, test } from "bun:test";',
        'import { burn } from "../src/work";',
        'test("second work", () => { expect(burn(80)).toBe(1); });',
        'test("second endless", () => { expect(burn(2_000)).toBe(1); });',
        "",
      ].join("\n"),
      "run/files/src/work.ts": `// @ts-nocheck
${PRELUDE}
const threadMs = () => {
  if (typeof process.threadCpuUsage === "function") {
    const { user, system } = process.threadCpuUsage();
    return (user + system) / 1000;
  }
  return performance.now();
};
export function burn(ms: number): number {
  const start = threadMs();
  let total = 0;
  while (threadMs() - start < ms) {
    total += (__fallow_m_a("mb1") ? 1 : (__fallow_m_c("mb1"), 1));
  }
  return total > 0 ? 1 : 0;
}
`,
    };
    for (const [path, text] of Object.entries(files)) {
      const target = join(workspace, path);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, text);
    }
    workspace = { dir: workspace, root, runDir, preloadLog };
    companion = startCompanion({ runtime: "bun" });
    const ready = await request({
      type: "init",
      root,
      runner: "bun-test",
      config_path: null,
      run_dir: runDir,
      path_map: { "src/work.ts": "files/src/work.ts" },
      options: { env: {} },
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
    const dry = await request({
      type: "dry_run",
      test_files: ["test/first.test.ts", "test/second.test.ts"],
    });
    assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
  });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    if (workspace?.dir) rmSync(workspace.dir, { recursive: true, force: true });
  });

  test("two batched files each get the full loop_budget_ms while an overrun still times out", async () => {
    writeFileSync(workspace.preloadLog, "");
    const passed = await request({
      type: "run",
      mutant_id: "mb1",
      test_ids: ["test/first.test.ts::first work", "test/second.test.ts::second work"],
      timeout_ms: 10_000,
      loop_budget_ms: 130,
      bail: false,
    });
    assert.equal(passed.status, "survived", JSON.stringify(passed));
    assert.equal(passed.tests_executed, 2, JSON.stringify(passed));
    assert.equal(
      readLog(workspace.preloadLog).length,
      1,
      "both files must run in one batched bun test process",
    );

    const timedOut = await request({
      type: "run",
      mutant_id: "mb1",
      test_ids: ["test/first.test.ts::first work", "test/second.test.ts::second endless"],
      timeout_ms: 60_000,
      loop_budget_ms: 130,
      bail: true,
    });
    assert.equal(timedOut.status, "timeout", JSON.stringify(timedOut));
    assert.equal(timedOut.loop_timeout, bunHasThreadClock || undefined, JSON.stringify(timedOut));
  });
});
