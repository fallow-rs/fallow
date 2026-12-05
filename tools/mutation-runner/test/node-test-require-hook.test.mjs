import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { startCompanion } from "./support/companion-process.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

const PRELUDE = readMutationConstant("PRELUDE");
const ADD_TEST = "src/add.test.js";
const CHILD_TEST = "src/child.test.js";

/**
 * A require hook in the style of `@babel/register`. It wraps the `.js`
 * compile step of the CommonJS loader and rewrites the ESM syntax of the
 * fixture to CommonJS. The ESM loader does not call this hook.
 */
const REQUIRE_HOOK = String.raw`const Module = require("node:module");
const compileJs = Module._extensions[".js"];
const toCommonJs = (code) =>
  code
    .replace(/^import \{ (\w+) \} from "([^"]+)";$/gmu, 'const { $1 } = require("$2");')
    .replace(/^import (\w+) from "([^"]+)";$/gmu, 'const $1 = require("$2");')
    .replace(/^export const (\w+) =/gmu, "const $1 = exports.$1 =");
Module._extensions[".js"] = (module, filename) => {
  const compile = module._compile;
  module._compile = (code, name) => compile.call(module, toCommonJs(code), name);
  return compileJs(module, filename);
};
`;

/**
 * A project with no `"type"` field. Each test file, the child script and the
 * source file have only ESM syntax and import with no extension, so they load
 * only through the hook. The test of `child.test.js` starts the child script
 * with the hook, as a project does that runs its scripts with `-r`.
 */
const createRequireHookProject = () => {
  const workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-node-require-hook-"));
  const root = join(workspace, "project");
  const runDir = join(workspace, "run");
  const files = {
    "project/package.json": '{"name":"p"}\n',
    "project/support/hook.cjs": REQUIRE_HOOK,
    "project/src/zero.js": "export const zero = 0;\n",
    "project/src/add.js":
      'import { zero } from "./zero";\nexport const add = (a, b) => a + b + zero;\n',
    "project/src/child.js":
      'import { add } from "./add";\nprocess.stdout.write(String(add(2, 2)));\n',
    [`project/${CHILD_TEST}`]: [
      'import assert from "node:assert/strict";',
      'import { execFileSync } from "node:child_process";',
      'import { join } from "node:path";',
      'import { test } from "node:test";',
      "// The hook compiles this file to CommonJS, so `__dirname` is defined.",
      'const hook = join(__dirname, "../support/hook.cjs");',
      'const run = () => execFileSync(process.execPath, ["-r", hook, join(__dirname, "child.js")]);',
      'test("child", () => assert.equal(String(run()), "4"));',
      "",
    ].join("\n"),
    [`project/${ADD_TEST}`]: [
      'import assert from "node:assert/strict";',
      'import { test } from "node:test";',
      'import { add } from "./add";',
      'test("add", () => assert.equal(add(2, 2), 4));',
      "",
    ].join("\n"),
    "project/src/tool.cjs":
      "module.exports = function tool() {};\nmodule.exports.helper = (a) => a + 1;\n",
    "run/files/src/tool.cjs": `${PRELUDE}
module.exports = function tool() {};
module.exports.helper = (a) => (__fallow_m_a("h2") ? (a - 1) : (__fallow_m_c("h2"), (a + 1)));
`,
    "run/files/src/add.js": `${PRELUDE}
import { zero } from "./zero";
export const add = (a, b) => (__fallow_m_a("h1") ? (a - b) : (__fallow_m_c("h1"), (a + b))) + zero;
`,
  };
  for (const [path, text] of Object.entries(files)) {
    const target = join(workspace, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, text);
  }
  return {
    root,
    runDir,
    pathMap: { "src/add.js": "files/src/add.js", "src/tool.cjs": "files/src/tool.cjs" },
    cleanup: () => rmSync(workspace, { recursive: true, force: true }),
  };
};

describe("node-test adapter with a require hook and an ESM-syntax test file", () => {
  let project;
  let companion;
  let nextId = 1;
  const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

  before(async () => {
    project = createRequireHookProject();
    companion = startCompanion();
    const ready = await request({
      type: "init",
      root: project.root,
      runner: "node-test",
      config_path: null,
      run_dir: project.runDir,
      path_map: project.pathMap,
      options: { env: {}, node_args: ["-r", "./support/hook.cjs"] },
    });
    assert.equal(ready.type, "ready", JSON.stringify(ready));
  });

  after(async () => {
    await request({ type: "shutdown" }).catch(() => {});
    companion?.stop();
    project?.cleanup();
  });

  test("the hook compiles the test file, and the dry run passes with hits", async () => {
    const dryRun = await request({ type: "dry_run", test_files: [ADD_TEST] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    assert.deepEqual(dryRun.unhandled_errors, []);
    assert.deepEqual(
      dryRun.tests.map(({ name, status }) => ({ name, status })),
      [{ name: "add", status: "pass" }],
    );
    assert.deepEqual(dryRun.hits, { [`${ADD_TEST}::add`]: ["h1"] });
  });

  test("the run of the mutant kills it", async () => {
    const result = await request({
      type: "run",
      mutant_id: "h1",
      test_ids: [`${ADD_TEST}::add`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
  });

  test("a child that the test starts with the hook loads the instrumented files", async () => {
    const dryRun = await request({ type: "dry_run", test_files: [CHILD_TEST] });
    assert.equal(dryRun.type, "dry_run_result", JSON.stringify(dryRun));
    assert.deepEqual(dryRun.unhandled_errors, []);
    assert.deepEqual(
      dryRun.tests.map(({ name, status }) => ({ name, status })),
      [{ name: "child", status: "pass" }],
      JSON.stringify(dryRun.tests),
    );
    assert.deepEqual(dryRun.hits, { [`${CHILD_TEST}::child`]: ["h1"] });
    const result = await request({
      type: "run",
      mutant_id: "h1",
      test_ids: [`${CHILD_TEST}::child`],
      timeout_ms: 10_000,
      bail: true,
    });
    assert.equal(result.status, "killed", JSON.stringify(result));
  });

  const replay = (fields) =>
    request({
      type: "replay",
      calls: 1,
      call_timeout_ms: 5000,
      clock_ms: 0,
      seed: 1,
      ...fields,
    });

  test("a replay loads the source module through the hook", async () => {
    const result = await replay({
      file: "src/add.js",
      export: "add",
      mutant_id: "h1",
      args: [2, 2],
    });
    assert.equal(result.type, "replay_result", JSON.stringify(result));
    assert.deepEqual(
      result.calls.map(({ side, outcome, value }) => ({ side, outcome, value })),
      [
        { side: "original", outcome: "returned", value: 4 },
        { side: "mutant", outcome: "returned", value: 0 },
      ],
    );
  });

  test("a replay finds a named export on a CommonJS function export", async () => {
    const result = await replay({
      file: "src/tool.cjs",
      export: "helper",
      mutant_id: "h2",
      args: [1],
    });
    assert.equal(result.type, "replay_result", JSON.stringify(result));
    assert.deepEqual(
      result.calls.map(({ side, outcome, value }) => ({ side, outcome, value })),
      [
        { side: "original", outcome: "returned", value: 2 },
        { side: "mutant", outcome: "returned", value: 0 },
      ],
    );
  });
});
