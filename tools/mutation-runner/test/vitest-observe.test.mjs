import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} with observers in a suite hook`, () => {
    let fixture;
    let companion;
    let dryRun;
    let nextId = 1;
    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

    before(async () => {
      fixture = createFixtureProject({ packageName });
      companion = startCompanion();
      const ready = await request({
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.observe.config.mjs",
        run_dir: fixture.runDir,
        path_map: fixture.pathMap,
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      dryRun = await request({ type: "dry_run" });
      assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    });

    after(async () => {
      await request({ type: "shutdown" }).catch(() => {});
      companion?.stop();
      fixture?.cleanup();
    });

    test("an observation of the last afterAll hook is a static hit of the file", () => {
      const testHits = Object.values(dryRun.hits).flat();
      assert.ok(testHits.includes("om9:e"), JSON.stringify(dryRun));
      assert.ok(!testHits.includes("om9:d"), JSON.stringify(dryRun));
      assert.ok(dryRun.static_hits.includes("om9:d"), JSON.stringify(dryRun));
    });
  });
}
