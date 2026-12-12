import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { createFixtureProject } from "./support/vitest-fixture.mjs";

const CHILD_TEST = "child/child.test.ts";
const KILLED_TEST = "child/killed.test.ts";
const id = (name) => `${CHILD_TEST}::${name}`;
const SPAWN_ID = id("adds in a Bun.spawn child");
const EXEC_ID = id("adds in a node:child_process child");
const NESTED_ID = id("adds in a grandchild");
const SHELL_ID = id("adds in a Bun child of a shell");
const STRICT_ID = id("adds in a Bun child with strict code generation");
const LEFT_ID = id("starts a Bun child and does not wait");
const WAITER_ID = id("waits for the child of the earlier test");
const PLAIN_ID = id("starts no child");
const CHILD_IDS = [SPAWN_ID, EXEC_ID, NESTED_ID, SHELL_ID, STRICT_ID];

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

// The shell runs a second command after Bun, so it does not exec Bun.
test("adds in a Bun child of a shell", async () => {
  const child = Bun.spawn(["sh", "-c", '"$0" child/add.ts; true', process.execPath], { cwd, stdout: "pipe" });
  expect((await new Response(child.stdout).text()).trim()).toBe("4");
});

// Bun refuses the onLoad contents of a plugin under this flag (issue #6294).
test("adds in a Bun child with strict code generation", async () => {
  const flag = "--disallow-code-generation-from-strings=strict";
  const child = Bun.spawn([process.execPath, flag, "-e", script], { cwd, stdout: "pipe", stderr: "pipe" });
  const [out, err] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text()]);
  expect(err).toBe("");
  expect(out.trim()).toBe("4");
});

test("starts a Bun child and does not wait", () => {
  globalThis.leftChild = Bun.spawn([process.execPath, "-e", script], { cwd, stdout: "ignore" });
});

test("waits for the child of the earlier test", async () => {
  await globalThis.leftChild.exited;
});

test("starts no child", () => {
  expect(true).toBe(true);
});
`;

const KILLED_TEST_FILE = `import { test } from "bun:test";

test("kills a Bun child at once", async () => {
  const child = Bun.spawn([process.execPath, "-e", "setInterval(() => {}, 1000)"]);
  child.kill();
  await child.exited;
});
`;

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const SKIP = bun.status === 0 ? false : "bun is not on PATH";

/**
 * The suite of one companion environment. `hostile` starts the companion with
 * a temp directory whose path has a space, and gives the project a
 * BUN_OPTIONS preload that imports the source file before each test.
 */
const suite = (name, { hostile }) => {
  describe(`bun-test adapter with Bun children of a test (${name})`, { skip: SKIP }, () => {
    let project;
    let spacedTemp = null;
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
      writeFileSync(join(project.root, KILLED_TEST), KILLED_TEST_FILE);
      writeFileSync(
        join(project.root, "child/add.ts"),
        CHILD_SOURCE.replace("./src/math", "../src/math"),
      );
      const env = {};
      const setEnv = {};
      if (hostile) {
        const preload = join(project.root, "project-preload.ts");
        writeFileSync(preload, 'import { add } from "./src/math";\nadd(0, 0);\n');
        env.BUN_OPTIONS = `--preload=${preload}`;
        spacedTemp = join(mkdtempSync(join(tmpdir(), "fallow-bun-child-")), "with space");
        mkdirSync(spacedTemp);
        Object.assign(setEnv, { TMPDIR: spacedTemp, TMP: spacedTemp, TEMP: spacedTemp });
      }
      companion = startCompanion({ runtime: "bun", setEnv });
      const ready = await request({
        type: "init",
        root: project.root,
        runner: "bun-test",
        config_path: null,
        run_dir: project.runDir,
        path_map: project.pathMap,
        options: { env },
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      dryRun = await request({ type: "dry_run", test_files: [CHILD_TEST, KILLED_TEST] });
      assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    });

    after(async () => {
      await request({ type: "shutdown" }).catch(() => {});
      companion?.stop();
      project?.cleanup();
      if (spacedTemp !== null) rmSync(join(spacedTemp, ".."), { recursive: true, force: true });
    });

    test("the dry run passes", () => {
      assert.deepEqual(dryRun.errors ?? [], []);
      assert.deepEqual(
        dryRun.tests.map(({ test_id, status }) => ({ test_id, status })),
        [
          ...CHILD_IDS,
          LEFT_ID,
          WAITER_ID,
          PLAIN_ID,
          `${KILLED_TEST}::kills a Bun child at once`,
        ].map((test_id) => ({ test_id, status: "pass" })),
      );
    });

    test("the hits of each child go to the test that starts it", () => {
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

    test("a child that exits after its test gives its hits to the file", () => {
      // The child of the earlier test still has the token of that test, so the
      // test that waits for it gets no hit.
      assert.equal(dryRun.hits[WAITER_ID], undefined, JSON.stringify(dryRun.hits));
      assert.ok(dryRun.static_hits.includes("m1"), JSON.stringify(dryRun.static_hits));
    });

    test("a Bun child that a signal ends makes the record incomplete", () => {
      assert.deepEqual(dryRun.incomplete_files ?? [], [KILLED_TEST]);
    });

    for (const testId of CHILD_IDS) {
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
  });
};

suite("plain environment", { hostile: false });
suite("project BUN_OPTIONS and a temp path with a space", { hostile: true });
