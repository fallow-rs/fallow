import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

// fallow-core reads the same fixtures in its low-signal test ID tests. Each
// JSON file holds the runner test IDs of the tests that ran, in report order.
// For the first fixture, the low-signal test IDs must be these IDs. For the
// second, each exact low-signal test ID must be one of them.
const FIXTURES = ["low-signal-ids", "low-signal-ids-uncertain"].map((name) => ({
  file: `names/${name}.test.ts`,
  expected: JSON.parse(
    readFileSync(new URL(`./fixtures/vitest-basic/names/${name}.json`, import.meta.url), "utf8"),
  ),
}));

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} names the tests of the low-signal ID fixtures`, () => {
    let fixture;
    let companion;
    let nextId = 1;
    const dryRuns = new Map();

    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

    before(async () => {
      fixture = createFixtureProject({ packageName });
      companion = startCompanion();
      const ready = await request({
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.names.config.mjs",
        run_dir: fixture.runDir,
        path_map: fixture.pathMap,
        options: {},
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      for (const { file } of FIXTURES) {
        dryRuns.set(file, await request({ type: "dry_run", test_files: [file] }));
      }
    });

    after(() => {
      companion?.stop();
      fixture?.cleanup();
    });

    for (const { file, expected } of FIXTURES) {
      test(`the dry run of ${file} gives the test IDs of its JSON file`, () => {
        const dryRun = dryRuns.get(file);
        assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
        const ran = dryRun.tests
          .filter((entry) => entry.status === "pass" || entry.status === "fail")
          .map((entry) => entry.test_id);
        assert.deepEqual(
          ran,
          expected.map((name) => `${file}::${name}`),
        );
      });
    }
  });
}
