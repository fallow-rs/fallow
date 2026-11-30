import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const PLUGIN = fileURLToPath(new URL("../src/test-run/vitest.mjs", import.meta.url));
const ENTRY = fileURLToPath(new URL("../../../npm/fallow/vitest.mjs", import.meta.url));
const MATH = "test/math.test.ts";

const EXTRA_FILES = {
  "extra/fail.test.ts": `import { expect, test } from "vitest";
import { add } from "../src/math";
test("fails", () => { expect(add(1, 1)).toBe(3); });
`,
  "extra/skip.test.ts": `import { describe, expect, test } from "vitest";
import { add } from "../src/math";
describe.skip("later", () => { test("adds", () => { expect(add(1, 1)).toBe(2); }); });
`,
  "extra/retry.test.ts": `import { expect, test } from "vitest";
import { add } from "../src/math";
let attempts = 0;
test("passes on the second attempt", { retry: 1 }, () => {
  attempts += 1;
  expect(add(attempts, 0)).toBe(2);
});
`,
  "extra/nohit.test.ts": `import { expect, test } from "vitest";
import { unused } from "../src/unused";
test("imports and calls nothing", () => { expect(typeof unused).toBe("function"); });
`,
  "vitest.test-run.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
import base from "./vitest.config.mjs";
export default {
  plugins: [fallowMutation()],
  test: { ...base.test, include: ["test/**/*.test.ts", "extra/**/*.test.ts"] },
};
`,
  "vitest.test-run-projects.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
export default {
  plugins: [fallowMutation()],
  test: {
    setupFiles: ["./test/user-setup.ts"],
    projects: [
      { test: { name: "a", include: ["test/math.test.ts", "extra/nohit.test.ts"] } },
      { test: { name: "b", include: ["test/math.test.ts"] } },
    ],
  },
};
`,
};

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`the test run plugin on vitest ${version}`, () => {
    let fixture;
    let count = 0;

    before(() => {
      fixture = createFixtureProject({ packageName });
      for (const [path, text] of Object.entries(EXTRA_FILES)) {
        mkdirSync(dirname(join(fixture.root, path)), { recursive: true });
        writeFileSync(join(fixture.root, path), text);
      }
    });

    after(() => fixture?.cleanup());

    /** Writes a plan, runs Vitest with it, and gives the facts or null. */
    const run = (args, { config = "vitest.test-run.config.mjs", plan = {} } = {}) => {
      count += 1;
      const facts = join(fixture.root, `facts-${count}.json`);
      const planPath = join(fixture.root, `plan-${count}.json`);
      writeFileSync(
        planPath,
        JSON.stringify({
          format: 1,
          plan_id: "plan-1",
          nonce: `nonce-${count}`,
          root: fixture.root,
          run_dir: fixture.runDir,
          path_map: fixture.pathMap,
          projects: [],
          plugin: PLUGIN,
          facts,
          key_parts: {},
          ...plan,
        }),
      );
      const result = spawnSync(
        process.execPath,
        [join(fixture.root, "node_modules/vitest/vitest.mjs"), "run", "--config", config, ...args],
        {
          cwd: fixture.root,
          encoding: "utf8",
          env: { ...process.env, FALLOW_MUTATION_TEST_RUN: planPath, CI: "1" },
        },
      );
      return {
        status: result.status,
        output: `${result.stdout}${result.stderr}`,
        facts: existsSync(facts) ? JSON.parse(readFileSync(facts, "utf8")) : null,
        path: facts,
      };
    };

    test("a plain run gives the facts of a dry run for each file", () => {
      const { facts, output } = run([MATH, "extra/skip.test.ts", "extra/nohit.test.ts"]);
      assert.ok(facts, output);
      assert.deepEqual(facts.unusable, []);
      assert.equal(facts.plan_id, "plan-1");
      assert.equal(facts.runner_version, version);
      assert.equal(facts.runtime_version, process.version);
      assert.equal(facts.capabilities.fresh_modules_per_run, true);
      const math = facts.files[MATH];
      assert.deepEqual(math.unusable, []);
      assert.equal(math.seen, true);
      assert.deepEqual(math.hits[`${MATH}::add > adds numbers`], ["m1"]);
      assert.deepEqual(math.static_hits, ["m3"]);
      assert.ok(math.loaded.includes("src/math.ts"));
      assert.equal(math.tests.find((entry) => entry.test_id === `${MATH}::skipped`).status, "skip");
      const skipped = facts.files["extra/skip.test.ts"];
      assert.deepEqual(skipped.unusable, []);
      assert.ok(skipped.tests.every((entry) => entry.status === "skip"));
      const nohit = facts.files["extra/nohit.test.ts"];
      assert.equal(nohit.seen, false, "a file that runs no instrumented code saw no hit");
      assert.deepEqual(nohit.unusable, []);
    });

    test("a failed test or a retried test marks its file", () => {
      const { facts, status, output } = run(["extra/fail.test.ts", "extra/retry.test.ts", MATH]);
      assert.notEqual(status, 0, "the failed test fails the run of the project");
      assert.ok(facts, output);
      assert.ok(facts.files["extra/fail.test.ts"].unusable.includes("failed-test"));
      assert.ok(facts.files["extra/retry.test.ts"].unusable.includes("retried-test"));
      assert.deepEqual(facts.files[MATH].unusable, []);
    });

    for (const [name, args, reason] of [
      ["a test name filter", ["-t", "adds"], "test-name-filter"],
      ["a run without isolation", ["--no-isolate"], "isolate-false"],
      ["a shard", ["--shard", "1/2"], "shard"],
      ["concurrency on the command line", ["--sequence.concurrent"], "cli-sequence"],
      ["a vm pool", ["--pool", "vmThreads"], "vm-pool"],
    ]) {
      test(`${name} refuses each fact of the run`, () => {
        const { facts, output } = run([MATH, ...args]);
        assert.ok(facts, output);
        assert.ok(facts.unusable.includes(reason), JSON.stringify(facts.unusable));
      });
    }

    test("a bail that stopped the run refuses each fact", () => {
      const { facts, output } = run(["--bail", "1", "extra/fail.test.ts", MATH]);
      assert.ok(facts, output);
      assert.ok(facts.unusable.includes("bail"), JSON.stringify(facts.unusable));
    });

    test("a file in two inline projects is marked, and each project gets the plugin", () => {
      const { facts, output } = run([], { config: "vitest.test-run-projects.config.mjs" });
      assert.ok(facts, output);
      assert.deepEqual(facts.unusable, []);
      assert.ok(facts.files[MATH].unusable.includes("file-in-two-projects"));
      const nohit = facts.files["extra/nohit.test.ts"];
      assert.deepEqual(nohit.unusable, []);
      assert.ok(nohit.tests[0].test_id.startsWith("a::"), nohit.tests[0].test_id);
    });

    test("the facts write replaces a symlink and never writes its target", () => {
      const target = join(fixture.root, "target.json");
      writeFileSync(target, "keep");
      const facts = join(fixture.root, "linked-facts.json");
      symlinkSync(target, facts);
      const result = run([MATH], { plan: { facts } });
      assert.equal(readFileSync(target, "utf8"), "keep", result.output);
      assert.equal(lstatSync(facts).isSymbolicLink(), false);
      assert.equal(JSON.parse(readFileSync(facts, "utf8")).plan_id, "plan-1");
    });

    test("a plan of another format gives no plugin and a warning", () => {
      const { facts, status, output } = run([MATH], { plan: { format: 99 } });
      assert.equal(status, 0, output);
      assert.equal(facts, null);
      assert.match(output, /the test run writes no mutation facts/u);
    });
  });
}

describe("the fallow/vitest entry", () => {
  test("gives no plugin without the plan variable", async () => {
    const saved = process.env.FALLOW_MUTATION_TEST_RUN;
    delete process.env.FALLOW_MUTATION_TEST_RUN;
    try {
      const { fallowMutation } = await import(ENTRY);
      assert.deepEqual(fallowMutation(), []);
    } finally {
      if (saved !== undefined) process.env.FALLOW_MUTATION_TEST_RUN = saved;
    }
  });
});
