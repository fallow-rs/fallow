import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import {
  VITEST_MAJORS,
  createFixtureProject,
  readMutationConstant,
} from "./support/vitest-fixture.mjs";

const SOURCE = "source-query/double.ts";
const TEST_ID = "source-query/double.test.ts::reads the text and the url of a source file";

const INSTRUMENTED = `// @ts-nocheck
${readMutationConstant("PRELUDE")}
export const double = (value: number): number => (__fallow_m_a("m60") ? (value / 2) : (__fallow_m_c("m60"), (value * 2)));
`;

// Vite gives the text of a file for `?raw` and its address for `?url`. An
// instrumented file must give the same values, not the exports of its copy.
for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version} with a raw and a url import of an instrumented file`, () => {
    test("the imports give the text and the url, and the module import gives the copy", async (t) => {
      const fixture = createFixtureProject({ packageName });
      t.after(() => fixture.cleanup());
      const target = `files/${SOURCE}`;
      mkdirSync(join(fixture.runDir, "files/source-query"), { recursive: true });
      writeFileSync(join(fixture.runDir, target), INSTRUMENTED);
      const companion = startCompanion();
      t.after(() => companion.stop());
      const ready = await companion.request({
        v: 1,
        id: 1,
        type: "init",
        root: fixture.root,
        runner: "vitest",
        config_path: "vitest.source-query.config.mjs",
        run_dir: fixture.runDir,
        path_map: { ...fixture.pathMap, [SOURCE]: target },
        options: {},
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      const dryRun = await companion.request({ v: 1, id: 2, type: "dry_run" });
      assert.deepEqual(
        dryRun.tests.map(({ test_id, status }) => [test_id, status]),
        [[TEST_ID, "pass"]],
        JSON.stringify(dryRun),
      );
      const result = await companion.request({
        v: 1,
        id: 3,
        type: "run",
        mutant_id: "m60",
        test_ids: [TEST_ID],
        timeout_ms: 5000,
        bail: false,
      });
      assert.equal(result.status, "killed", JSON.stringify(result));
    });
  });
}
