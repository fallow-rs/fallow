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

/**
 * A test that starts a Bun child process in `cwd`, relative to the project
 * root, and expects `expected` on its output.
 */
const childTestFile = (cwd, args, expected, spawn = "argv") =>
  [
    'import { expect, test } from "bun:test";',
    'import "./a";',
    'test("inRange checks bounds", () => {',
    `  const cwd = \`\${import.meta.dir}/../${cwd}\`;`,
    `  const cmd = [process.execPath, ...${JSON.stringify(args)}];`,
    SPAWN[spawn],
    // A nested `bun test` writes its report to stderr and its version to stdout.
    args[0] === "test"
      ? "  expect(child.exitCode).toBe(0);"
      : '  expect(child.stderr.toString()).toBe("");',
    `  expect(child.stdout.toString().trim().split("\\n").at(-1)).toBe(${JSON.stringify(expected)});`,
    "});",
    "",
  ].join("\n");

/** The forms of a `Bun.spawnSync` call. */
const SPAWN = {
  argv: "  const child = Bun.spawnSync(cmd, { cwd });",
  "null env": "  const child = Bun.spawnSync({ cmd, cwd, env: null });",
  "node:child_process":
    '  const child = require("node:child_process").spawnSync(cmd[0], cmd.slice(1), { cwd });',
  shell: `  const child = Bun.spawnSync(["sh", "-c", 'cd pkg && exec "$0" "$@"', ...cmd], { cwd });`,
};

/** Prints the marker of the preload that ran, and checks `src/a.ts`. */
const childSource = (from) =>
  `import { inRange } from "${from}";\nconsole.log([String(globalThis.MARK), inRange(0), inRange(5)].join(","));\n`;

const DEFINE = '[define]\n"globalThis.FLAG" = "\'set\'"\n';

/**
 * A top-level preload of a project imports `src/a.ts` and sets a marker
 * (issue #6037). Bun reads the config of the working folder of each child,
 * so the marker shows which config the child used.
 */
const CHILD_CASES = [
  {
    name: "a Bun child process in the folder of the test run",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'import "./src/a";\nglobalThis.MARK = "root";\n',
      "src/child.ts": childSource("./a"),
    },
    test: childTestFile(".", ["src/child.ts"], "root,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process in a folder with its own top-level preload",
    bunfig: DEFINE,
    files: {
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["child.ts"], "pkg,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process in a folder with another top-level preload",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'globalThis.MARK = "root";\n',
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["child.ts"], "pkg,false,true"),
    killed: true,
  },
  {
    name: "a Bun grandchild process in a folder with another top-level preload",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'globalThis.MARK = "root";\n',
      "spawner.ts":
        'const r = Bun.spawnSync([process.execPath, "child.ts"], { cwd: "pkg" });\nprocess.stdout.write(r.stdout);\nprocess.stderr.write(r.stderr);\n',
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile(".", ["spawner.ts"], "pkg,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process with a --cwd option",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'globalThis.MARK = "root";\n',
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile(".", ["--cwd=pkg", "child.ts"], "pkg,false,true"),
    killed: true,
  },
  {
    // A shell can start Bun in another folder, so it gets no child config,
    // and Bun has no other config file for it (issue #6058). The child then
    // loads the original file.
    name: "a Bun child process of a shell in another folder",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'globalThis.MARK = "root";\n',
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile(".", ["child.ts"], "pkg,false,true", "shell"),
    killed: false,
  },
  {
    name: "a Bun child process of node:child_process",
    bunfig: DEFINE,
    files: {
      "pkg/bunfig.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "pkg";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["child.ts"], "pkg,false,true", "node:child_process"),
    killed: true,
  },
  {
    name: "a Bun child process with a --config option",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'globalThis.MARK = "root";\n',
      "pkg/custom.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "custom";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["--config=./custom.toml", "child.ts"], "custom,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process with a --preload value before a --config option",
    bunfig: DEFINE,
    files: {
      "pkg/custom.toml": `preload = ["./setup.ts"]\n${DEFINE}`,
      "pkg/noop.ts": "",
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "custom";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile(
      "pkg",
      ["--preload", "./noop.ts", "--config=./custom.toml", "child.ts"],
      "custom,false,true",
    ),
    killed: true,
  },
  {
    name: "a Bun child process with a --config option of a JSON file with a null value",
    bunfig: DEFINE,
    files: {
      "pkg/custom.json":
        '{"preload": ["./setup.ts"], "ignored": null, "define": {"globalThis.FLAG": "\'set\'"}}',
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "custom";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["--config=./custom.json", "child.ts"], "custom,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process with a --config option of a .jsonc file",
    bunfig: DEFINE,
    files: {
      "pkg/custom.jsonc":
        '{\n  // a comment\n  "preload": ["./setup.ts"],\n  "define": {"globalThis.FLAG": "\'set\'"},\n}\n',
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "custom";\n',
      "pkg/child.ts": childSource("../src/a"),
    },
    test: childTestFile("pkg", ["--config=./custom.jsonc", "child.ts"], "custom,false,true"),
    killed: true,
  },
  {
    name: "a nested bun test process with a [test] preload",
    bunfig: DEFINE,
    files: {
      "pkg/bunfig.toml": `${DEFINE}[test]\npreload = ["./setup.ts"]\n`,
      "pkg/setup.ts": 'import "../src/a";\nglobalThis.MARK = "nested";\n',
      "pkg/nested.test.ts": [
        'import { test } from "bun:test";',
        'import { inRange } from "../src/a";',
        'test("nested", () => {',
        '  console.log([String(globalThis.MARK), inRange(0), inRange(5)].join(","));',
        "});",
        "",
      ].join("\n"),
    },
    test: childTestFile("pkg", ["test", "./nested.test.ts"], "nested,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process with a null env",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'import "./src/a";\nglobalThis.MARK = "root";\n',
      "src/child.ts": childSource("./a"),
    },
    test: childTestFile(".", ["src/child.ts"], "root,false,true", "null env"),
    killed: true,
  },
  {
    name: "a Bun child process with a BUN_OPTIONS value that holds both quote characters",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: {
      "setup.ts": 'import "./src/a";\nglobalThis.MARK = String(globalThis.QUOTES).length;\n',
      "src/child.ts": childSource("./a"),
    },
    env: { BUN_OPTIONS: `--define=globalThis.QUOTES:'a"b' --define=globalThis.FLAG:'set'` },
    test: childTestFile(".", ["src/child.ts"], "3,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process with a JSON config that BUN_OPTIONS names",
    bunfig: null,
    files: {
      "bun.json":
        '{\n  // a comment\n  "preload": ["./setup.ts"],\n  "define": { "globalThis.FLAG": "\'set\'" },\n}\n',
      "setup.ts": 'import "./src/a";\nglobalThis.MARK = "json";\n',
      "src/child.ts": childSource("./a"),
    },
    env: { BUN_OPTIONS: "--config=./bun.json" },
    test: childTestFile(".", ["src/child.ts"], "json,false,true"),
    killed: true,
  },
  {
    name: "a Bun child process in a folder with no config",
    bunfig: `preload = ["./setup.ts"]\n${DEFINE}`,
    files: { "setup.ts": 'globalThis.MARK = "root";\n' },
    test: childTestFile("src", ["-e", "console.log(String(globalThis.MARK))"], "undefined"),
    killed: false,
  },
];

describe("bun-test adapter with a top-level preload that imports a source file", { skip }, () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  afterEach(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  for (const { name, bunfig, files, env = {}, test: testFile, killed } of CHILD_CASES) {
    test(`${name} uses the config of its own folder`, async () => {
      project = createProject(bunfig, { ...files, [TEST_FILE]: testFile });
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
      assert.deepEqual(
        dryRun.tests.map(({ test_id, status }) => ({ test_id, status })),
        [{ test_id: TEST_ID, status: "pass" }],
        JSON.stringify(dryRun),
      );
      if (!killed) return;
      assert.ok(dryRun.hits[TEST_ID]?.includes("e1"), JSON.stringify(dryRun.hits));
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
