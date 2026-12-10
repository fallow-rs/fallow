import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { VITEST_MAJORS, createFixtureProject } from "./support/vitest-fixture.mjs";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const hasBun = bun.status === 0;

const FIRST = "progress/a.test.ts";
const SECOND = "progress/b.test.ts";
const VITEST_CONFIG = "vitest.progress.config.mjs";

const writeProjectFile = (root, path, text) => {
  const target = join(root, path);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, text);
};

const firstFileSource = (testImport) => [testImport, 'test("first", () => {});', ""].join("\n");

const gatedSecondFileSource = (testImport, gatePath) =>
  [
    'import { existsSync } from "node:fs";',
    testImport,
    'test("waits for first progress notification", async () => {',
    `  const gate = ${JSON.stringify(gatePath)};`,
    "  const deadline = Date.now() + 10_000;",
    "  while (!existsSync(gate)) {",
    '    if (Date.now() > deadline) throw new Error("first dry_run_progress was not streamed");',
    "    await new Promise((resolve) => setTimeout(resolve, 10));",
    "  }",
    "});",
    "",
  ].join("\n");

const vitestProgressConfig = () => `
import { BaseSequencer } from "vitest/node";
class OrderedSequencer extends BaseSequencer {
  async sort(files) {
    return files.toSorted((left, right) => left.moduleId.localeCompare(right.moduleId));
  }
}
export default {
  test: {
    include: ["progress/*.test.ts"],
    sequence: { sequencer: OrderedSequencer },
  },
};
`;

const ADAPTERS = [
  ...VITEST_MAJORS.map(({ packageName, version }) => ({
    label: `vitest ${version}`,
    runner: "vitest",
    runtime: process.execPath,
    fixture: { packageName },
    configPath: VITEST_CONFIG,
    testImport: 'import { test } from "vitest";',
  })),
  {
    label: "node-test",
    runner: "node-test",
    runtime: process.execPath,
    fixture: { fixture: "node-basic" },
    configPath: null,
    testImport: 'import { test } from "node:test";',
  },
  {
    label: "bun-test",
    runner: "bun-test",
    runtime: "bun",
    fixture: { fixture: "bun-basic" },
    configPath: null,
    testImport: 'import { test } from "bun:test";',
    skip: !hasBun && process.env.FALLOW_REQUIRE_BUN !== "1",
  },
];

for (const adapter of ADAPTERS) {
  describe(
    `${adapter.label} streams per-file dry_run_progress notifications`,
    { skip: adapter.skip },
    () => {
      let project;
      let companion;
      let nextId = 1;
      let dryRunId;
      let gatePath;
      let firstProgress;
      let secondProgress;
      let response;

      const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

      before(async () => {
        project = createFixtureProject(adapter.fixture);
        gatePath = join(project.root, "progress-gate.txt");
        writeProjectFile(project.root, FIRST, firstFileSource(adapter.testImport));
        writeProjectFile(project.root, SECOND, gatedSecondFileSource(adapter.testImport, gatePath));
        if (adapter.configPath !== null) {
          writeProjectFile(project.root, adapter.configPath, vitestProgressConfig());
        }
        companion = startCompanion({ runtime: adapter.runtime });
        const ready = await request({
          type: "init",
          root: project.root,
          runner: adapter.runner,
          config_path: adapter.configPath,
          run_dir: project.runDir,
          path_map: project.pathMap,
          options: { test_files: [FIRST, SECOND], env: {} },
        });
        assert.equal(ready.type, "ready", JSON.stringify(ready));
        dryRunId = nextId++;
        companion.send({
          v: 1,
          id: dryRunId,
          type: "dry_run",
          test_files: [FIRST, SECOND],
        });
        firstProgress = JSON.parse(await companion.nextLine());
        // Release the second file only after receiving the first file's
        // notification, proving progress streams before the batch ends.
        writeFileSync(gatePath, "go\n");
        secondProgress = JSON.parse(await companion.nextLine());
        response = JSON.parse(await companion.nextLine());
      });

      after(async () => {
        await request({ type: "shutdown" }).catch(() => {});
        companion?.stop();
        project?.cleanup();
      });

      test("streams consecutive notifications before dry_run_result", () => {
        assert.deepEqual(firstProgress, {
          v: 1,
          id: dryRunId,
          type: "dry_run_progress",
          file: FIRST,
          completed: 1,
          total: 2,
        });
        assert.deepEqual(secondProgress, {
          v: 1,
          id: dryRunId,
          type: "dry_run_progress",
          file: SECOND,
          completed: 2,
          total: 2,
        });
        assert.equal(response.type, "dry_run_result", JSON.stringify(response));
        assert.deepEqual(
          response.tests.map(({ file, status }) => ({ file, status })),
          [
            { file: FIRST, status: "pass" },
            { file: SECOND, status: "pass" },
          ],
        );
      });
    },
  );
}
