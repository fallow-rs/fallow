import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";

const BEFORE = "test/before.test.mjs";
const LATE = "test/late.test.mjs";
const KILLED = "test/killed.test.mjs";
const PLAIN = "test/plain.test.mjs";
const ORPHAN = "test/orphan.test.mjs";
const NEXT = "test/next.test.mjs";

// The child records the ids of its arguments like the instrumented code of a
// source file does, and exits. With `wait`, it waits for a signal. With
// `delay`, it exits after its test ended.
const CHILD = [
  "for (const id of process.argv.slice(2)) if (!['wait', 'delay', 'orphan'].includes(id)) globalThis.__fallowMutation?.c(id);",
  "if (process.argv.includes('wait')) { process.stdout.write('ready\\n'); setInterval(() => {}, 1000); }",
  "if (process.argv.includes('delay')) setTimeout(() => {}, 200);",
  "if (process.argv.includes('orphan')) setTimeout(() => {}, 1000);",
  "",
].join("\n");

const HEADER = [
  'import assert from "node:assert/strict";',
  'import { execFileSync, spawn } from "node:child_process";',
  'import { once } from "node:events";',
  'import { after, before, test } from "node:test";',
  'import { fileURLToPath } from "node:url";',
  'const child = fileURLToPath(new URL("../child.mjs", import.meta.url));',
  "const run = (...ids) => execFileSync(process.execPath, [child, ...ids]);",
  "",
].join("\n");

/**
 * A project whose test files start Node child processes outside each test:
 * in a `before` hook, in an `after` hook, and a child that an `after` hook
 * stops with a signal.
 */
const createProject = () => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-node-child-outside-"));
  const files = {
    "project/package.json": '{"name":"p","type":"module"}\n',
    "project/child.mjs": CHILD,
    [`project/${BEFORE}`]: `${HEADER}before(() => run("rbefore", "b1"));\ntest("a", () => assert.ok(true));\n`,
    [`project/${LATE}`]: [
      HEADER,
      "let inside;",
      'test("a", () => {',
      '  inside = spawn(process.execPath, [child, "rinside", "delay"]);',
      "});",
      "after(async () => {",
      '  await once(inside, "exit");',
      '  run("rlate");',
      "});",
      "",
    ].join("\n"),
    [`project/${KILLED}`]: [
      HEADER,
      "let server;",
      "before(async () => {",
      '  server = spawn(process.execPath, [child, "rkilled", "wait"]);',
      '  await once(server.stdout, "data");',
      "});",
      'test("a", () => assert.ok(true));',
      "after(async () => {",
      "  server.kill();",
      '  await once(server, "exit");',
      "});",
      "",
    ].join("\n"),
    [`project/${PLAIN}`]: `${HEADER}test("a", () => assert.ok(true));\n`,
    [`project/${ORPHAN}`]: [
      HEADER,
      'test("a", () => {',
      '  spawn(process.execPath, [child, "rorphan", "orphan"], { stdio: "ignore" }).unref();',
      "});",
      "",
    ].join("\n"),
    [`project/${NEXT}`]: [
      HEADER,
      'test("a", async () => {',
      "  await new Promise((resolve) => setTimeout(resolve, 1500));",
      "});",
      "",
    ].join("\n"),
  };
  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  mkdirSync(join(workspace, "run"), { recursive: true });
  return {
    root: join(workspace, "project"),
    runDir: join(workspace, "run"),
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

describe("node-test adapter with Node child processes outside each test", () => {
  let project;
  let companion;
  let dryRun;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  before(async () => {
    project = createProject();
    companion = startCompanion();
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "node-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: {},
      options: { env: {} },
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
    dryRun = await request({ type: "dry_run", test_files: [BEFORE, LATE, KILLED, PLAIN] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
  });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  test("each test passes", () => {
    assert.deepEqual(dryRun.unhandled_errors, []);
    assert.deepEqual(
      dryRun.tests.map(({ file, status }) => ({ file, status })),
      [BEFORE, KILLED, LATE, PLAIN].map((file) => ({ file, status: "pass" })),
    );
  });

  test("the probes of a child outside each test belong to the file that started it", () => {
    assert.deepEqual(dryRun.file_hits, { [BEFORE]: ["rbefore"], [LATE]: ["rinside", "rlate"] });
  });

  test("the mutant hits of a child outside each test are static hits", () => {
    assert.deepEqual(dryRun.static_hits, ["b1"]);
  });

  test("a child that writes no hits makes the record of its file incomplete", () => {
    assert.deepEqual(dryRun.incomplete_files, [KILLED]);
  });

  test("a child that outlives its test file gives no hits to the next file", async () => {
    const result = await request({ type: "dry_run", test_files: [ORPHAN, NEXT] });
    assert.equal(result.type, "dry_run_result", JSON.stringify(result));
    assert.deepEqual(result.incomplete_files, [ORPHAN]);
    assert.equal(result.file_hits, undefined, JSON.stringify(result.file_hits));
    assert.deepEqual(result.static_hits, []);
  });
});
