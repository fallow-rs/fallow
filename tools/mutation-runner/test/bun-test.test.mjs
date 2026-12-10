import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";

import { childRunnerSuite } from "./support/child-runner-suite.mjs";
import { startCompanion } from "./support/companion-process.mjs";
import { mappedTestFilesSuite } from "./support/mapped-test-files-suite.mjs";
import { readMutationConstant } from "./support/vitest-fixture.mjs";

// The suite needs `bun` on PATH. Without it the suite is skipped, unless
// `FALLOW_REQUIRE_BUN=1` is set. A CI job that installs Bun sets it, so that
// a failed install fails the job and does not skip the suite.
const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const bunVersion = bun.status === 0 ? bun.stdout.trim() : null;
if (bunVersion === null) {
  if (process.env.FALLOW_REQUIRE_BUN === "1") {
    throw new Error("FALLOW_REQUIRE_BUN=1 is set, but bun is not on PATH");
  }
  process.stderr.write("bun is not on PATH; the bun-test adapter suite is skipped\n");
}

const bunHasThreadClock =
  bunVersion !== null &&
  spawnSync("bun", ["-e", "process.stdout.write(typeof process.threadCpuUsage)"], {
    encoding: "utf8",
  }).stdout.trim() === "function";

childRunnerSuite({
  runner: "bun-test",
  fixture: "bun-basic",
  runtime: "bun",
  runnerVersion: bunVersion,
  testFiles: ["test/concurrent.test.ts", "test/faults.test.ts", "test/math.test.ts"],
  hasThreadClock: bunHasThreadClock,
  skip: bunVersion === null,
});

mappedTestFilesSuite({
  runner: "bun-test",
  runtime: "bun",
  testImport: 'import { expect, test } from "bun:test";',
  assertion: "expect(add(2, 2)).toBe(4)",
  skip: bunVersion === null,
});

describe(
  "bun-test hides private FALLOW_MUTATION_* variables from Bun.spawn children",
  { skip: bunVersion === null },
  () => {
    const PRELUDE = readMutationConstant("PRELUDE");
    const ENV_TEST = "test/env.test.ts";
    let workspace;
    let companion;
    let nextId = 1;
    const request = (message) => companion.request({ v: 1, id: nextId++, ...message });

    before(async () => {
      workspace = mkdtempSync(join(tmpdir(), "fallow-mutation-bun-env-"));
      const root = join(workspace, "project");
      const runDir = join(workspace, "run");
      const dumpScript = join(root, "dump-env.mjs");
      const files = {
        "project/package.json": '{"name":"p","type":"module"}\n',
        "project/src/val.ts": "export const value = (): number => 1;\n",
        "project/dump-env.mjs":
          "process.stdout.write(JSON.stringify(Object.keys(process.env).sort()));\n",
        [`project/${ENV_TEST}`]: [
          'import { expect, test } from "bun:test";',
          'import { value } from "../src/val";',
          `const cmd = [${JSON.stringify(process.execPath)}, ${JSON.stringify(dumpScript)}];`,
          "const leaked = (keys: string[]) => keys.filter((k) => k.startsWith('FALLOW_MUTATION'));",
          'test("default and null env omit FALLOW_MUTATION_* while explicit env stays intact", async () => {',
          "  expect(value()).toBe(1);",
          "  const syncDefault = JSON.parse(Bun.spawnSync(cmd).stdout.toString());",
          "  const syncNull = JSON.parse(Bun.spawnSync(cmd, { env: null as unknown as Record<string, string> }).stdout.toString());",
          "  const syncObject = JSON.parse(Bun.spawnSync({ cmd }).stdout.toString());",
          "  const syncExplicit = JSON.parse(Bun.spawnSync(cmd, { env: { ONLY_THIS: '1' } }).stdout.toString());",
          "  const asyncProc = Bun.spawn(cmd, { stdout: 'pipe' });",
          "  const asyncDefault = JSON.parse(await new Response(asyncProc.stdout).text());",
          "  await asyncProc.exited;",
          "  expect(leaked(syncDefault)).toEqual([]);",
          "  expect(leaked(syncNull)).toEqual([]);",
          "  expect(leaked(syncObject)).toEqual([]);",
          "  expect(leaked(asyncDefault)).toEqual([]);",
          "  expect(syncExplicit).toContain('ONLY_THIS');",
          "  expect(leaked(syncExplicit)).toEqual([]);",
          "});",
          "",
        ].join("\n"),
        "run/files/src/val.ts": `// @ts-nocheck\n${PRELUDE}\nexport const value = (): number => (__fallow_m_a("v1") ? 1 : (__fallow_m_c("v1"), 1));\n`,
      };
      for (const [path, text] of Object.entries(files)) {
        const target = join(workspace, path);
        mkdirSync(dirname(target), { recursive: true });
        writeFileSync(target, text);
      }
      companion = startCompanion({ runtime: "bun" });
      const ready = await request({
        type: "init",
        root,
        runner: "bun-test",
        config_path: null,
        run_dir: runDir,
        path_map: { "src/val.ts": "files/src/val.ts" },
        options: { env: {} },
      });
      assert.equal(ready.type, "ready", JSON.stringify(ready));
      const dry = await request({ type: "dry_run", test_files: [ENV_TEST] });
      assert.equal(dry.type, "dry_run_result", JSON.stringify(dry));
    });

    after(async () => {
      await request({ type: "shutdown" }).catch(() => {});
      companion?.stop();
      if (workspace) rmSync(workspace, { recursive: true, force: true });
    });

    test("mutant run with loop_budget_ms hides FALLOW_MUTATION_* in Bun.spawn and Bun.spawnSync", async () => {
      const testId = `${ENV_TEST}::default and null env omit FALLOW_MUTATION_* while explicit env stays intact`;
      const result = await request({
        type: "run",
        mutant_id: "v1",
        test_ids: [testId],
        timeout_ms: 10_000,
        loop_budget_ms: 200,
        bail: true,
      });
      assert.equal(result.status, "survived", JSON.stringify(result));
    });
  },
);
