import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";

const FILE = "test/late.test.mjs";

// The observer of `a > b` with the `>=` mutant, as the observe pass calls it.
const ABOVE =
  "const above = (a, b) => globalThis.__fallowMutation.o(a > b, () => [a, b], ['m9', () => a >= b]);";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });

const RUNNERS = [
  {
    runner: "node-test",
    runtime: process.execPath,
    imports: 'import { after, test } from "node:test";',
    hook: "after",
    skip: false,
  },
  {
    runner: "bun-test",
    runtime: "bun",
    imports: 'import { afterAll, test } from "bun:test";',
    hook: "afterAll",
    skip: bun.status === 0 ? false : "bun is not on PATH",
  },
];

for (const { runner, runtime, imports, hook, skip } of RUNNERS) {
  describe(`${runner} with an observation after the last test`, { skip }, () => {
    let workspace;
    let companion;
    let dryRun;
    let nextId = 1;
    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

    before(async () => {
      workspace = mkdtempSync(join(tmpdir(), "fallow-observe-late-"));
      const root = join(workspace, "project");
      mkdirSync(join(root, "test"), { recursive: true });
      mkdirSync(join(workspace, "run"), { recursive: true });
      writeFileSync(join(root, "package.json"), '{"name":"p","type":"module"}\n');
      writeFileSync(
        join(root, FILE),
        [
          imports,
          ABOVE,
          'test("a", () => { above(0, 1); });',
          `${hook}(() => { above(1, 1); for (let n = 199; n >= 100; n--) above(n, 999); });`,
          "",
        ].join("\n"),
      );
      companion = startCompanion({ runtime });
      const ready = await request({
        type: "init",
        root,
        runner,
        config_path: null,
        run_dir: join(workspace, "run"),
        path_map: {},
        options: { env: {} },
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      dryRun = await request({ type: "dry_run", test_files: [FILE] });
      assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    });

    after(async () => {
      await request({ type: "shutdown" }).catch(() => {});
      companion?.stop();
      if (workspace !== undefined) rmSync(workspace, { recursive: true, force: true });
    });

    test("the observation of the last hook belongs to the file, not to a test", () => {
      const testHits = Object.values(dryRun.hits).flat();
      assert.ok(testHits.includes("om9:e"), JSON.stringify(dryRun));
      assert.ok(!testHits.includes("om9:d"), JSON.stringify(dryRun));
      const outside = [...dryRun.static_hits, ...Object.values(dryRun.file_hits ?? {}).flat()];
      assert.ok(outside.includes("om9:d"), JSON.stringify(dryRun));
    });

    test("a hook after the last test adds no operand pair", () => {
      const pairs = [...dryRun.static_hits, ...Object.values(dryRun.file_hits ?? {}).flat()].filter(
        (id) => id.includes(":p:"),
      );
      assert.deepEqual(pairs, [], JSON.stringify(dryRun));
    });
  });
}
