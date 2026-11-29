import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const SLOW = "order/slow.test.ts::slow";
const FAST = "order/fast.test.ts::fast";

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} runs the test files in the order of the request`, () => {
    let fixture;
    let companion;
    let nextId = 1;
    let logDir;
    let log;

    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });
    const ranOrder = async (testIds, mutantId = "m3") => {
      const result = await request({
        type: "run",
        mutant_id: mutantId,
        test_ids: testIds,
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(result.type, "run_result", JSON.stringify(result));
      const ran = readFileSync(log, "utf8").split("\n").filter(Boolean);
      writeFileSync(log, "");
      return ran.map((name) => (name === "slow" ? SLOW : FAST));
    };

    before(async () => {
      fixture = createFixtureProject({ packageName });
      logDir = mkdtempSync(join(tmpdir(), "fallow-order-"));
      log = join(logDir, "order.log");
      writeFileSync(log, "");
      companion = startCompanion();
      const ready = await request({
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.order.config.mjs",
        run_dir: fixture.runDir,
        path_map: fixture.pathMap,
        options: { env: { FALLOW_ORDER_LOG: log } },
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      const dry = await request({
        type: "dry_run",
        test_files: ["order/fast.test.ts", "order/slow.test.ts"],
      });
      assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
      writeFileSync(log, "");
    });

    after(() => {
      companion?.stop();
      fixture?.cleanup();
      if (logDir) rmSync(logDir, { recursive: true, force: true });
    });

    // The scheduler puts the tests most likely to kill a mutant first. The
    // default sequencer of Vitest runs a failed file and the slowest file
    // first instead.
    test("the fast file runs first when the request names it first", async () => {
      assert.deepEqual(await ranOrder([SLOW], "m1"), [SLOW], "m1 fails the slow test");
      assert.deepEqual(await ranOrder([FAST, SLOW]), [FAST, SLOW]);
    });

    test("the slow file runs first when the request names it first", async () => {
      assert.deepEqual(await ranOrder([SLOW, FAST]), [SLOW, FAST]);
    });
  });
}
