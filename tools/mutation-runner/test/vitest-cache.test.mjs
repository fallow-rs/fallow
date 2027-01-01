import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import Module from "node:module";
import { join } from "node:path";
import { after, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const FILE = "test/math.test.ts";
const id = (name) => `${FILE}::${name}`;

/** The name prefix of each shared transform cache folder in the run directory. */
const TRANSFORMS = "vitest-transforms-";

/** The shared transform cache folders of the run directory. */
const cacheFolders = (runDir) => readdirSync(runDir).filter((name) => name.startsWith(TRANSFORMS));

/** The text of each file below `dir`, or an empty list for no folder. */
const cachedTexts = (dir) =>
  existsSync(dir)
    ? readdirSync(dir, { recursive: true, withFileTypes: true })
        .filter((entry) => entry.isFile())
        .map((entry) => readFileSync(join(entry.parentPath, entry.name), "utf8"))
    : [];

/** The dry-run facts that a cached transform must not change. */
const facts = (dry) => ({
  tests: dry.tests.map(({ test_id, status }) => ({ test_id, status })),
  hits: dry.hits,
  static_hits: dry.static_hits,
  unloaded_paths: dry.unloaded_paths,
});

for (const { packageName, version } of VITEST_MAJORS) {
  describe(`vitest ${version}`, () => {
    const fixture = createFixtureProject({ packageName });
    after(() => fixture.cleanup());

    const dryRunWithNewCompanion = async (configPath = "vitest.cache.config.mjs", options = {}) => {
      const companion = startCompanion();
      try {
        const ready = await companion.request({
          id: 1,
          type: "init",
          root: fixture.root,
          runner: "vitest",
          config_path: configPath,
          run_dir: fixture.runDir,
          path_map: fixture.pathMap,
          options: { test_files: [FILE], ...options },
        });
        assert.equal(ready.type, "ready", JSON.stringify(ready));
        return await companion.request({ id: 2, type: "dry_run", test_files: [FILE] });
      } finally {
        companion.stop();
      }
    };

    test("a new companion on the same project reads the current run directory, not a cached transform", async () => {
      const first = await dryRunWithNewCompanion();
      assert.deepEqual(first.hits[id("add > adds numbers")], ["m1"], JSON.stringify(first));

      fixture.renameMutants("b");
      const second = await dryRunWithNewCompanion();
      assert.deepEqual(second.hits, {
        [id("add > adds numbers")]: ["m1b"],
        [id("add > adds again")]: ["m1b"],
        [id("positive without an assertion")]: ["m2b"],
      });
      assert.deepEqual(second.static_hits, ["m3b"]);
      assert.deepEqual(second.unloaded_paths, ["src/faults.ts", "src/unused.ts"]);
    });

    test("the companions of a run share the transforms of the files that the overlay does not serve", async () => {
      const first = await dryRunWithNewCompanion("vitest.config.mjs");
      const folders = cacheFolders(fixture.runDir);
      assert.equal(folders.length, 1, JSON.stringify(folders));
      const cached = cachedTexts(join(fixture.runDir, folders[0]));
      assert.ok(cached.length > 0, "the dry run writes its transforms to the run directory");
      assert.ok(
        cached.some((text) => text.includes("adds numbers")),
        "the test file is in the shared cache",
      );
      assert.ok(
        cached.every((text) => !/__fallow_m_[ac]\("m\d/u.test(text)),
        "no instrumented run-dir file is in the shared cache",
      );

      const second = await dryRunWithNewCompanion("vitest.config.mjs");
      assert.deepEqual(facts(second), facts(first));
      assert.deepEqual(first.unloaded_paths, ["src/faults.ts", "src/unused.ts"]);
    });

    test("a changed lockfile gives a new cache folder, so Vitest never clears a folder that another companion reads", async () => {
      const first = await dryRunWithNewCompanion("vitest.config.mjs");
      const before = cacheFolders(fixture.runDir);
      writeFileSync(
        join(fixture.root, "node_modules", ".package-lock.json"),
        `{"v":${Date.now()}}`,
      );
      const second = await dryRunWithNewCompanion("vitest.config.mjs");
      const later = cacheFolders(fixture.runDir);
      assert.equal(later.length, before.length + 1, JSON.stringify({ before, later }));
      for (const folder of before) {
        assert.ok(
          cachedTexts(join(fixture.runDir, folder)).length > 0,
          `${folder} keeps its entries`,
        );
      }
      assert.deepEqual(facts(second), facts(first));
    });

    test("an inline project with its own cache folder uses the cache folder of the run directory", async () => {
      const dry = await dryRunWithNewCompanion("vitest.cache-projects.config.mjs");
      assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
      assert.deepEqual(cachedTexts(join(fixture.root, "user-cache")), []);
      const texts = cacheFolders(fixture.runDir).flatMap((folder) =>
        cachedTexts(join(fixture.runDir, folder)),
      );
      assert.ok(
        texts.some((text) => text.includes("adds numbers")),
        "the test file is in the run-dir cache",
      );
    });

    /** Gives each mutant id of the run-dir files the suffix `suffix`. */
    const renameAll = (suffix) => {
      for (const target of Object.values(fixture.pathMap)) {
        const path = join(fixture.runDir, target);
        writeFileSync(
          path,
          readFileSync(path, "utf8").replace(/"(m\d+)[a-z]*"/gu, `"$1${suffix}"`),
        );
      }
    };

    test("a copy with only entry probes enters the shared cache under a key of its own text", async () => {
      renameAll("p");
      const probeOnly = { probe_only_files: ["src/math.ts"] };
      const first = await dryRunWithNewCompanion("vitest.config.mjs", probeOnly);
      assert.deepEqual(first.hits[id("add > adds numbers")], ["m1p"], JSON.stringify(first));
      const texts = cacheFolders(fixture.runDir).flatMap((folder) =>
        cachedTexts(join(fixture.runDir, folder)),
      );
      assert.ok(
        texts.some((text) => text.includes('__fallow_m_c("m1p")')),
        "the probe-only copy is in the shared cache",
      );

      renameAll("q");
      const second = await dryRunWithNewCompanion("vitest.config.mjs", probeOnly);
      assert.deepEqual(second.hits[id("add > adds numbers")], ["m1q"], JSON.stringify(second));
    });
  });
}

test("Vitest 5 forks share bytecode without exporting the cache path to test children", async (t) => {
  if (!Module.flushCompileCache) return t.skip("Node has no compile cache flush API");
  const fixture = createFixtureProject();
  t.after(() => fixture.cleanup());
  const file = "test/compile-cache.test.ts";
  const log = join(fixture.root, "worker.json");
  writeFileSync(
    join(fixture.root, file),
    `
import { writeFileSync } from "node:fs";
import Module from "node:module";
import { test, expect } from "vitest";
import { add } from "../src/math";
test("adds", () => {
  writeFileSync("worker.json", JSON.stringify({
    cache: Module.getCompileCacheDir?.(),
    env: process.env.NODE_COMPILE_CACHE,
    pid: process.pid,
  }));
  expect(add(2, 3)).toBe(5);
});
`,
  );
  const worker = () => JSON.parse(readFileSync(log, "utf8"));
  const companion = startCompanion({
    setEnv: { TMPDIR: fixture.runDir, TEMP: fixture.runDir, TMP: fixture.runDir },
    unsetEnv: ["NODE_COMPILE_CACHE", "NODE_DISABLE_COMPILE_CACHE", "NODE_V8_COVERAGE"],
  });
  t.after(() => companion.stop());
  let nextId = 1;
  const request = (message) => companion.request({ id: nextId++, ...message });
  const ready = await request({
    type: "init",
    root: fixture.root,
    runner: "vitest",
    config_path: "vitest.config.mjs",
    run_dir: fixture.runDir,
    path_map: fixture.pathMap,
    options: { test_files: [file] },
  });
  assert.equal(ready.type, "ready", JSON.stringify(ready));
  const dry = await request({ type: "dry_run", test_files: [file] });
  assert.equal(dry.tests[0].status, "pass", JSON.stringify(dry));
  const first = worker();
  assert.equal(first.env, undefined);
  const killed = await request({
    type: "run",
    mutant_id: "m1",
    test_ids: [dry.tests[0].test_id],
    timeout_ms: 10_000,
    bail: true,
  });
  assert.equal(killed.status, "killed", JSON.stringify(killed));
  const second = worker();
  assert.notEqual(first.pid, second.pid);
  assert.equal(second.cache, first.cache);
  assert.equal(second.env, undefined);
  assert.ok(first.cache);
  assert.ok(readdirSync(first.cache).length > 0);
  companion.send({ id: nextId, type: "shutdown" });
  assert.deepEqual(await companion.exited, { code: 0, signal: null });
  assert.equal(existsSync(first.cache), false);
});
