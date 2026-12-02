import assert from "node:assert/strict";
import * as nodeModule from "node:module";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const BEFORE = "child-outside/before.test.ts";
const LATE = "child-outside/late.test.ts";
const KILLED = "child-outside/killed.test.ts";
const PLAIN = "child-outside/plain.test.ts";
const FILES = [BEFORE, KILLED, LATE, PLAIN];

// A Node child of a test gets the subprocess preload only with the
// synchronous module hooks of Node.
const SKIP = typeof nodeModule.registerHooks === "function" ? false : "no registerHooks";

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} with Node child processes outside each test`, { skip: SKIP }, () => {
    let fixture;
    let companion;
    let dryRun;
    let nextId = 1;
    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });
    const hitsOf = (file) => dryRun.hits[`${file}::a`] ?? [];

    before(async () => {
      fixture = createFixtureProject({ packageName });
      companion = startCompanion();
      const ready = await request({
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.child-outside.config.mjs",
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

    test("each test passes", () => {
      assert.deepEqual(dryRun.unhandled_errors ?? [], []);
      assert.deepEqual(
        dryRun.tests
          .map(({ file, status }) => ({ file, status }))
          .toSorted((a, b) => a.file.localeCompare(b.file)),
        FILES.map((file) => ({ file, status: "pass" })),
      );
    });

    test("the probes of a child outside each test belong to the file that started it", () => {
      assert.ok(hitsOf(BEFORE).includes("rbefore"), JSON.stringify(dryRun.hits));
      assert.ok(hitsOf(LATE).includes("rlate"), JSON.stringify(dryRun.hits));
      for (const file of [KILLED, PLAIN]) {
        assert.ok(!hitsOf(file).some((id) => id === "rbefore" || id === "rlate"), file);
      }
    });

    test("the mutant hits of a child outside each test are static hits", () => {
      assert.deepEqual(dryRun.static_hits, ["b1"]);
    });

    test("a child that writes no hits makes the record of its file incomplete", () => {
      assert.deepEqual(dryRun.incomplete_files, [KILLED]);
    });
  });
}
