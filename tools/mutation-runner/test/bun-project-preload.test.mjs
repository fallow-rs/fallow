import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const skip = bun.status !== 0;

const TEST_FILE = "src/a.test.ts";
const TEST_ID = `${TEST_FILE}::inRange checks bounds`;

/**
 * Creates a project with a project preload that imports the source file
 * `src/a.ts`. `bunfig` is the text of `bunfig.toml`, or null for no file.
 */
const createProject = (bunfig, extraFiles = {}) => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-bun-preload-"));
  const files = {
    "project/package.json": '{"name":"p","private":true,"type":"module"}\n',
    "project/setup.ts": 'import "./src/a";\n',
    "project/src/a.ts":
      "export const inRange = (n: number): boolean => n > 0 && n < 10 && globalThis.FLAG === 'set';\n",
    [`project/${TEST_FILE}`]: [
      'import { expect, test } from "bun:test";',
      'import { inRange } from "./a";',
      'test("inRange checks bounds", () => {',
      "  expect(inRange(0)).toBe(false);",
      "  expect(inRange(5)).toBe(true);",
      "});",
      "",
    ].join("\n"),
    "run/files/src/a.ts": `${readMutationConstant("PRELUDE")}
export const inRange = (n: number): boolean => (__fallow_m_a("e1") ? (true) : (__fallow_m_c("e1"), (n > 0 && n < 10 && globalThis.FLAG === 'set')));
`,
  };
  if (bunfig !== null) files["project/bunfig.toml"] = bunfig;
  for (const [path, text] of Object.entries(extraFiles)) files[`project/${path}`] = text;
  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  return {
    root: join(workspace, "project"),
    runDir: join(workspace, "run"),
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

// The project sets `globalThis.FLAG` through `[define]` or a preload, so the
// test passes only when the other settings of `bunfig.toml` still apply.
const CASES = [
  {
    name: "a bunfig.toml preload",
    bunfig: [
      'preload = ["./top-level-is-not-for-bun-test.ts"]',
      "[define]",
      '"globalThis.FLAG" = "\'set\'"',
      "[test]",
      'preload = ["./setup.ts"]',
      "",
    ].join("\n"),
    env: {},
  },
  {
    name: "a bunfig.toml preload as one string",
    bunfig: '[define]\n"globalThis.FLAG" = "\'set\'"\n[test]\npreload = "./setup.ts"\n',
    env: {},
  },
  {
    name: "a BUN_OPTIONS preload",
    bunfig: '[define]\n"globalThis.FLAG" = "\'set\'"\n',
    env: { BUN_OPTIONS: "--preload=./setup.ts" },
  },
  {
    name: "a BUN_OPTIONS preload with no bunfig.toml",
    bunfig: null,
    env: { BUN_OPTIONS: "--preload=./setup.ts --define=globalThis.FLAG:'set'" },
  },
  {
    name: "a bunfig.toml with a large float, a DEL character and dates",
    bunfig: [
      "max = 1e20",
      'marker = "\\u007F"',
      "published = 1979-05-27",
      "stamp = 1979-05-27T07:32:00+02:00",
      "at = 07:32:00",
      "[define]",
      '"globalThis.FLAG" = "\'set\'"',
      "[test]",
      'preload = ["./setup.ts"]',
      "",
    ].join("\n"),
    env: {},
  },
  {
    name: "a config file that a BUN_OPTIONS --config names",
    bunfig: '[define]\n"globalThis.FLAG" = "\'wrong file\'"\n',
    files: {
      "custom.toml": '[define]\n"globalThis.FLAG" = "\'set\'"\n[test]\npreload = "./setup.ts"\n',
    },
    env: { BUN_OPTIONS: "--config=./custom.toml" },
  },
  {
    name: "a config file with a space that a quoted BUN_OPTIONS --config names",
    bunfig: null,
    files: {
      "my config.toml": '[define]\n"globalThis.FLAG" = "\'set\'"\n[test]\npreload = "./setup.ts"\n',
    },
    env: { BUN_OPTIONS: '"--config=./my config.toml"' },
  },
];

describe("bun-test adapter with a project preload that imports a source file", { skip }, () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  afterEach(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  for (const { name, bunfig, files, env } of CASES) {
    test(`the test file gets the instrumented file with ${name}`, async () => {
      project = createProject(bunfig, files);
      companion = startCompanion({ runtime: "bun" });
      const ready = await request({
        type: "init",
        root: project.root,
        runner: "bun-test",
        config_path: null,
        run_dir: project.runDir,
        path_map: { "src/a.ts": "files/src/a.ts" },
        options: { env },
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));

      const dryRun = await request({ type: "dry_run", test_files: [TEST_FILE] });
      assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
      assert.deepEqual(dryRun.unhandled_errors, []);
      assert.deepEqual(dryRun.unloaded_paths, [], JSON.stringify(dryRun));
      assert.deepEqual(
        dryRun.tests.map(({ test_id, status }) => ({ test_id, status })),
        [{ test_id: TEST_ID, status: "pass" }],
      );

      const result = await request({
        type: "run",
        mutant_id: "e1",
        test_ids: [TEST_ID],
        timeout_ms: 10_000,
        bail: true,
      });
      assert.equal(result.status, "killed", JSON.stringify(result));
    });
  }
});
