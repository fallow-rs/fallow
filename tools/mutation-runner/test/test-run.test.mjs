import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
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
  "extra/repeat.test.ts": `import { expect, test } from "vitest";
import { add } from "../src/math";
let first = true;
test("adds in the first repetition only", { repeats: 1 }, () => {
  if (first) {
    first = false;
    expect(add(1, 1)).toBe(2);
  }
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
  "slow/slow.test.ts": `import { expect, test } from "vitest";
import { add } from "../src/math";
test("is slow", async () => {
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(add(1, 1)).toBe(2);
});
`,
  "vitest.short-timeout.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
export default {
  plugins: [fallowMutation()],
  test: { include: ["slow/**/*.test.ts"], testTimeout: 100 },
};
`,
  "extra/plain-source.test.ts": `import { expect, test } from "vitest";
import { add } from "../src/math";
test("the original source loads", () => { expect(add.toString()).not.toContain("__fallow"); });
`,
  "noop-coverage.mjs": `export default {
  getProvider: () => {
    let context;
    return {
      name: "noop",
      initialize: (vitest) => { context = vitest; },
      resolveOptions: () => context.config.coverage,
      clean: () => {},
      onAfterSuiteRun: () => {},
      generateCoverage: () => ({}),
      reportCoverage: () => {},
    };
  },
};
`,
  "vitest.coverage.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
import base from "./vitest.config.mjs";
export default {
  plugins: [fallowMutation()],
  test: {
    ...base.test,
    include: ["test/**/*.test.ts", "extra/**/*.test.ts"],
    coverage: { enabled: true, provider: "custom", customProviderModule: "./noop-coverage.mjs" },
  },
};
`,
  "vitest.coverage-opt-in.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
import base from "./vitest.config.mjs";
export default {
  plugins: [fallowMutation({ coverage: true })],
  test: {
    ...base.test,
    include: ["test/**/*.test.ts", "extra/**/*.test.ts"],
    coverage: { enabled: true, provider: "custom", customProviderModule: "./noop-coverage.mjs" },
  },
};
`,
  "start-api.mjs": `import { startVitest } from "vitest/node";
const [config, ...rest] = process.argv.slice(2);
const options = Object.fromEntries(rest.map((pair) => pair.split("=")).map(([key, value]) => [key, Number(value)]));
const vitest = await startVitest("test", [], { config, run: true, watch: false, ...options });
await vitest?.close();
process.exit(0);
`,
  "vitest.test-run-child-outside.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
export default {
  plugins: [fallowMutation()],
  test: { include: ["child-outside/*.test.ts"] },
};
`,
  "vitest.test-run-parallel-projects.config.mjs": `import { fallowMutation } from ${JSON.stringify(ENTRY)};
export default {
  plugins: [fallowMutation()],
  test: {
    sequence: { setupFiles: "parallel" },
    projects: [{ test: { name: "a", include: ["test/math.test.ts"] } }],
  },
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

    /** The facts files that a run wrote to `dir`. */
    const readFacts = (dir) =>
      existsSync(dir)
        ? readdirSync(dir)
            .filter((name) => /^facts-.*\.json$/u.test(name))
            .map((name) => JSON.parse(readFileSync(join(dir, name), "utf8")))
        : [];

    /**
     * Writes a plan, runs Vitest with it, and gives the facts of the one
     * Vitest process, or null. `command` replaces the Vitest command line.
     */
    const run = (args, { config = "vitest.test-run.config.mjs", plan = {}, command } = {}) => {
      count += 1;
      const factsDir = join(fixture.root, `facts-${count}`);
      mkdirSync(factsDir, { recursive: true });
      const planPath = join(fixture.root, `plan-${count}.json`);
      writeFileSync(
        planPath,
        JSON.stringify({
          format: 2,
          plan_id: "plan-1",
          nonce: `nonce-${count}`,
          root: fixture.root,
          run_dir: fixture.runDir,
          path_map: fixture.pathMap,
          projects: [],
          plugin: PLUGIN,
          facts_dir: factsDir,
          key_parts: {},
          ...plan,
        }),
      );
      const result = spawnSync(
        process.execPath,
        command ?? [
          join(fixture.root, "node_modules/vitest/vitest.mjs"),
          "run",
          "--config",
          config,
          ...args,
        ],
        {
          cwd: fixture.root,
          encoding: "utf8",
          env: { ...process.env, FALLOW_MUTATION_TEST_RUN: planPath, CI: "1" },
        },
      );
      const written = readFacts(plan.facts_dir ?? factsDir);
      assert.ok(written.length <= 1, "one Vitest process writes one facts file");
      return {
        status: result.status,
        output: `${result.stdout}${result.stderr}`,
        facts: written[0] ?? null,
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
      ["a shard", ["extra/nohit.test.ts", "--shard", "1/2"], "shard"],
      ["concurrency on the command line", ["--sequence.concurrent"], "cli-option"],
      ["a test timeout on the command line", ["--testTimeout", "5000"], "cli-option"],
      ["an environment on the command line", ["--environment", "node"], "cli-option"],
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

    test("a file of a plain run owns its probes", () => {
      const { facts, output } = run([MATH]);
      assert.ok(facts, output);
      assert.equal(facts.files[MATH].own_probes, true, output);
    });

    test("the Node children outside each test give their hits to the file", () => {
      const { facts, output } = run([], { config: "vitest.test-run-child-outside.config.mjs" });
      assert.ok(facts, output);
      const file = (name) => facts.files[`child-outside/${name}.test.ts`];
      assert.deepEqual(file("before").static_hits, ["b1", "rbefore"], output);
      assert.deepEqual(file("late").static_hits, ["rlate"], output);
      assert.equal(file("plain").own_probes, true, output);
      assert.equal(file("killed").own_probes, false, "a lost child leaves the record incomplete");
    });

    test("a root setting for parallel setup files takes the probes of an inline project", () => {
      // Vitest 4.1 runs the setup files of each project in the order of the
      // root config, so a project that does not set the order itself still
      // runs its setup files in parallel.
      const { facts, output } = run([], { config: "vitest.test-run-parallel-projects.config.mjs" });
      assert.ok(facts, output);
      assert.equal(facts.files[MATH].own_probes, false, output);
    });

    test("a run with coverage serves the original code and gives no facts", () => {
      const { status, output, facts } = run(["extra/plain-source.test.ts", MATH], {
        config: "vitest.coverage.config.mjs",
      });
      assert.equal(status, 0, output);
      assert.ok(facts, output);
      assert.deepEqual(facts.unusable, ["coverage-enabled"]);
      assert.deepEqual(facts.files, {});
      assert.match(output, /fallow: wrote no usable mutation facts \(coverage-enabled\)/u);
    });

    test("a run with coverage and the opt-in serves the instrumented code", () => {
      const { status, output, facts } = run(["extra/plain-source.test.ts", MATH], {
        config: "vitest.coverage-opt-in.config.mjs",
      });
      assert.notEqual(status, 0, "the plain-source test sees the instrumented copy");
      assert.ok(facts, output);
      assert.ok(facts.unusable.includes("coverage-custom"), JSON.stringify(facts.unusable));
      assert.ok(!facts.unusable.includes("coverage-enabled"), JSON.stringify(facts.unusable));
      assert.equal(facts.files[MATH].seen, true);
    });

    test("a facts directory that cannot be written keeps a green run green", () => {
      const missing = join(fixture.root, "no-such-dir", "deeper");
      const { status, output, facts } = run([MATH], { plan: { facts_dir: missing } });
      assert.equal(status, 0, output);
      assert.equal(facts, null);
      assert.match(output, /fallow: the mutation facts write failed .*writes no mutation facts/u);
    });

    test("the run says how many test files got facts", () => {
      const { output } = run([MATH, "extra/fail.test.ts"]);
      assert.match(
        output,
        /fallow: recorded the mutation facts of 1 test file \(1 unusable: failed-test 1\)/u,
      );
    });

    test("a refused run says why", () => {
      const { output } = run([MATH, "--testTimeout", "5000"]);
      assert.match(output, /fallow: wrote no usable mutation facts \(cli-option: --testTimeout\)/u);
    });

    test("the facts name the projects, the config and the root of the run", () => {
      const { facts, output } = run(["--project", "a"], {
        config: "vitest.test-run-projects.config.mjs",
      });
      assert.ok(facts, output);
      assert.deepEqual(facts.projects, ["a"]);
      assert.deepEqual(facts.project_filter, ["a"]);
      assert.equal(facts.config_option, true);
      assert.ok(
        facts.config_file.endsWith("vitest.test-run-projects.config.mjs"),
        facts.config_file,
      );
      assert.equal(facts.root_option, false);
      assert.equal(realpathSync(facts.cwd), realpathSync(fixture.root));
    });

    test("each test says whether it recorded a hit", () => {
      const { facts, output } = run([MATH]);
      assert.ok(facts, output);
      const seen = Object.fromEntries(
        facts.files[MATH].tests.map((entry) => [entry.test_id, entry.seen]),
      );
      assert.equal(seen[`${MATH}::add > adds numbers`], true);
      assert.equal(seen[`${MATH}::noise`], false);
    });

    test("a repeated test keeps the hits of each repetition", () => {
      // The hit of the first repetition is the only one. When a later
      // repetition replaced the hits of the task, a test that saw a hit
      // reported none, and the reader refused each fact of the run.
      const file = "extra/repeat.test.ts";
      const { facts, output } = run([file]);
      assert.ok(facts, output);
      assert.deepEqual(facts.files[file].unusable, []);
      const id = `${file}::adds in the first repetition only`;
      assert.deepEqual(facts.files[file].hits[id], ["m1"]);
      assert.equal(facts.files[file].tests.find((entry) => entry.test_id === id)?.seen, true);
    });

    test("a run that a tool starts through the API takes the same allow list", () => {
      const api = join(fixture.root, "start-api.mjs");
      const plain = run([], { command: [api, "vitest.short-timeout.config.mjs"] });
      assert.ok(plain.facts, plain.output);
      assert.deepEqual(plain.facts.unusable, []);
      assert.equal(plain.facts.config_option, true);
      const wide = run([], {
        command: [api, "vitest.short-timeout.config.mjs", "testTimeout=5000"],
      });
      assert.ok(wide.facts, wide.output);
      assert.deepEqual(wide.facts.unusable, ["cli-option"]);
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
