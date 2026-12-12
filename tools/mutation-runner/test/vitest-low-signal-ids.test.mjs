import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const FILE = "names/low-signal-ids.test.ts";
// fallow-core reads the same file in its low-signal test ID test, so the two
// builders of a test ID must give these IDs.
const EXPECTED = JSON.parse(
  readFileSync(
    new URL("./fixtures/vitest-basic/names/low-signal-ids.json", import.meta.url),
    "utf8",
  ),
);

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} names the tests of the low-signal ID fixture`, () => {
    let fixture;
    let companion;
    let nextId = 1;
    let dryRun;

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
      dryRun = await request({ type: "dry_run", test_files: [FILE] });
    });

    after(() => {
      companion?.stop();
      fixture?.cleanup();
    });

    test("the dry run gives the test IDs of the shared fixture", () => {
      assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
      const ran = dryRun.tests
        .filter((entry) => entry.status === "pass" || entry.status === "fail")
        .map((entry) => entry.test_id);
      assert.deepEqual(
        ran,
        EXPECTED.map((name) => `${FILE}::${name}`),
      );
    });
  });
}
