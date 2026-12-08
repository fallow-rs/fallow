import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { createFixtureProject } from "./support/vitest-fixture.mjs";

const CHILD_TEST = "child/child.test.ts";
const SPAWN_ID = `${CHILD_TEST}::adds in a Bun.spawn child`;
const EXEC_ID = `${CHILD_TEST}::adds in a node:child_process child`;
const NESTED_ID = `${CHILD_TEST}::adds in a grandchild`;
const PLAIN_ID = `${CHILD_TEST}::starts no child`;

// Each child imports `src/math.ts` and prints `add(2, 2)`. A child that loads
// the original file prints 4 also when the parent runs mutant m1.
const CHILD_SOURCE = `import { add } from "./src/math"; console.log(add(2, 2));`;

const CHILD_TEST_FILE = `import { execFileSync } from "node:child_process";
import { expect, test } from "bun:test";

const cwd = \`\${import.meta.dir}/..\`;
const script = ${JSON.stringify(CHILD_SOURCE)};

test("adds in a Bun.spawn child", async () => {
  const child = Bun.spawn([process.execPath, "-e", script], { cwd, stdout: "pipe" });
  expect((await new Response(child.stdout).text()).trim()).toBe("4");
});

test("adds in a node:child_process child", () => {
  const output = execFileSync(process.execPath, ["-e", script], { cwd, encoding: "utf8" });
  expect(output.trim()).toBe("4");
});

test("adds in a grandchild", () => {
  const nested = \`const r = Bun.spawnSync([process.execPath, "-e", \${JSON.stringify(script)}]); process.stdout.write(r.stdout);\`;
  const output = Bun.spawnSync([process.execPath, "-e", nested], { cwd }).stdout.toString();
  expect(output.trim()).toBe("4");
});

test("starts no child", () => {
  expect(true).toBe(true);
});
`;

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const SKIP = bun.status === 0 ? false : "bun is not on PATH";

describe(
  "bun-test adapter with a test that imports a source file in a Bun child",
  {
    skip: SKIP,
  },
  () => {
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
        options: { env: {} },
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
        [SPAWN_ID, EXEC_ID, NESTED_ID, PLAIN_ID].map((test_id) => ({ test_id, status: "pass" })),
      );
      assert.deepEqual(dryRun.incomplete_files ?? [], []);
    });

    test("the hits of each child go to the test that starts it", () => {
      for (const testId of [SPAWN_ID, EXEC_ID, NESTED_ID]) {
        // m3 is in module scope, so each child that loads the file hits it.
        assert.deepEqual(
          dryRun.hits[testId],
          ["m1", "m3"],
          `${testId}: ${JSON.stringify(dryRun.hits)}`,
        );
      }
      assert.equal(dryRun.hits[PLAIN_ID], undefined, JSON.stringify(dryRun.hits));
    });

    for (const testId of [SPAWN_ID, EXEC_ID, NESTED_ID]) {
      test(`the child of "${testId}" runs the active mutant`, async () => {
        const result = await run("m1", testId);
        assert.equal(result.status, "killed", JSON.stringify(result));
        assert.equal(result.killed_by, testId);
      });
    }

    test("the child of the next run gets the next mutant", async () => {
      const result = await run("m3", SPAWN_ID);
      assert.equal(result.status, "survived", JSON.stringify(result));
    });
  },
);
