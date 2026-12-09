import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { createFixtureProject } from "./support/vitest-fixture.mjs";

const CHILD_TEST = "child/node-child.test.ts";
const id = (name) => `${CHILD_TEST}::${name}`;
const SPAWN_ID = id("adds in a Bun.spawn Node child");
const EXEC_ID = id("adds in a node:child_process Node child");
const ENV_ID = id("adds in a Node child with its own env");
const PLAIN_ID = id("starts no child");
const CHILD_IDS = [SPAWN_ID, EXEC_ID, ENV_ID];

// Each child is a Node process that imports `src/math.ts` and prints
// `add(2, 2)`. A child that loads the original file prints 4 also when the
// parent runs mutant m1.
const CHILD_SOURCE = `import { add } from "./src/math.ts"; console.log(add(2, 2));`;

const CHILD_TEST_FILE = `import { execFileSync } from "node:child_process";
import { expect, test } from "bun:test";

const cwd = \`\${import.meta.dir}/..\`;
const args = ["--input-type=module", "-e", ${JSON.stringify(CHILD_SOURCE)}];

test("adds in a Bun.spawn Node child", async () => {
  const child = Bun.spawn(["node", ...args], { cwd, stdout: "pipe" });
  const output = await new Response(child.stdout).text();
  // A child that still runs at the end of the file makes the record incomplete.
  await child.exited;
  expect(output.trim()).toBe("4");
});

test("adds in a node:child_process Node child", () => {
  const output = execFileSync("node", args, { cwd, encoding: "utf8" });
  expect(output.trim()).toBe("4");
});

test("adds in a Node child with its own env", () => {
  const env = { PATH: process.env.PATH, NODE_OPTIONS: process.env.NODE_OPTIONS };
  const output = Bun.spawnSync(["node", ...args], { cwd, env }).stdout.toString();
  expect(output.trim()).toBe("4");
});

test("starts no child", () => {
  expect(true).toBe(true);
});
`;

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
// The child imports a TypeScript file, and the subprocess preload needs the
// synchronous module hooks of Node.
const node = spawnSync(
  "node",
  [
    "--input-type=module",
    "-e",
    'import m from "node:module"; process.exit(typeof m.registerHooks === "function" && process.features.typescript ? 0 : 1)',
  ],
  { encoding: "utf8" },
);
const SKIP =
  bun.status !== 0
    ? "bun is not on PATH"
    : node.status !== 0
      ? "node on PATH has no synchronous module hooks or type stripping"
      : false;

describe("bun-test adapter with Node children of a test", { skip: SKIP }, () => {
  let project;
  let companion;
  let dryRun;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });
  const run = (mutantId, testId) =>
    request({
      type: "run",
      mutant_id: mutantId,
      test_ids: [testId],
      timeout_ms: 10_000,
      bail: true,
    });

  before(async () => {
    project = createFixtureProject({ fixture: "bun-basic" });
    mkdirSync(join(project.root, "child"), { recursive: true });
    writeFileSync(join(project.root, CHILD_TEST), CHILD_TEST_FILE);
    companion = startCompanion({ runtime: "bun" });
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "bun-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: project.pathMap,
      options: {},
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
    dryRun = await request({ type: "dry_run", test_files: [CHILD_TEST] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
  });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  test("the dry run passes", () => {
    assert.deepEqual(dryRun.errors ?? [], []);
    assert.deepEqual(
      dryRun.tests.map(({ test_id, status }) => ({ test_id, status })),
      [...CHILD_IDS, PLAIN_ID].map((test_id) => ({ test_id, status: "pass" })),
    );
    assert.deepEqual(dryRun.incomplete_files ?? [], []);
  });

  test("the hits of each Node child go to the test that starts it", () => {
    for (const testId of CHILD_IDS) {
      // m3 is in module scope, so each child that loads the file hits it.
      assert.deepEqual(
        dryRun.hits[testId],
        ["m1", "m3"],
        `${testId}: ${JSON.stringify(dryRun.hits)}`,
      );
    }
    assert.equal(dryRun.hits[PLAIN_ID], undefined, JSON.stringify(dryRun.hits));
  });

  for (const testId of CHILD_IDS) {
    test(`the Node child of "${testId}" runs the active mutant`, async () => {
      const result = await run("m1", testId);
      assert.equal(result.status, "killed", JSON.stringify(result));
      assert.equal(result.killed_by, testId);
    });
  }

  test("the Node child of the next run gets the next mutant", async () => {
    const result = await run("m3", SPAWN_ID);
    assert.equal(result.status, "survived", JSON.stringify(result));
  });
});

// The Node child imports an unplanned copy of `src/math.ts`. The planned file
// `src/unused.ts` has the same bytes, so the overlay hook cannot tell which
// planned file the copy is.
const AMBIGUOUS_TEST = "child/ambiguous.test.ts";
const AMBIGUOUS_TEST_FILE = `import { expect, test } from "bun:test";

test("adds in a Node child of a copy", () => {
  const script = 'import { add } from "./copy.ts"; console.log(add(2, 2));';
  const cwd = \`\${import.meta.dir}/..\`;
  Bun.spawnSync(["node", "--input-type=module", "-e", script], { cwd });
  expect(true).toBe(true);
});
`;

describe("bun-test adapter with an ambiguous copy in a Node child", { skip: SKIP }, () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  test("the dry run fails with overlay-incomplete", async () => {
    project = createFixtureProject({ fixture: "bun-basic" });
    mkdirSync(join(project.root, "child"), { recursive: true });
    writeFileSync(join(project.root, AMBIGUOUS_TEST), AMBIGUOUS_TEST_FILE);
    copyFileSync(join(project.root, "src/math.ts"), join(project.root, "src/unused.ts"));
    copyFileSync(join(project.root, "src/math.ts"), join(project.root, "copy.ts"));
    companion = startCompanion({ runtime: "bun" });
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "bun-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: project.pathMap,
      options: {},
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
    const dryRun = await request({ type: "dry_run", test_files: [AMBIGUOUS_TEST] });
    assert.equal(dryRun.type, "error", JSON.stringify(dryRun));
    assert.equal(dryRun.error.code, "overlay-incomplete");
    assert.match(dryRun.error.message, /ambiguous.*src\/math\.ts.*src\/unused\.ts/iu);
  });
});
