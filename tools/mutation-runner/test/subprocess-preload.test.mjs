import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { Worker } from "node:worker_threads";

import { setSubprocessPreload, subprocessPreloadFlag } from "../src/runtime/subprocess-options.mjs";

const PRELOAD = new URL("../src/runtime/node-subprocess-preload.mjs", import.meta.url).href;
const OPTIONS_MODULE = new URL("../src/runtime/subprocess-options.mjs", import.meta.url).href;

/**
 * A directory with a source file, its served copy and the overlay file. The
 * source file prints ORIGINAL and the copy prints MUTANT, so the output of a
 * child shows whether the subprocess preload served the copy.
 */
const createWorkspace = () => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "fallow-subprocess-preload-")));
  const files = {
    "src.js": 'console.log("ORIGINAL");\n',
    "target.js": 'console.log("MUTANT");\n',
    "src.mjs": 'console.log("ORIGINAL");\n',
    "target.mjs": 'console.log("MUTANT");\n',
    // A loader in the style of a TypeScript loader: `module.register` starts
    // the internal thread of the async hooks.
    "async-loader.mjs": [
      'import { register } from "node:module";',
      'register("data:text/javascript,export const resolve = (s, c, n) => n(s, c);");',
      "",
    ].join("\n"),
    // A compile hook that returns the file from disk and ends the chain.
    "compile-hook.mjs": [
      'import { readFileSync } from "node:fs";',
      'import { registerHooks } from "node:module";',
      'import { fileURLToPath } from "node:url";',
      "registerHooks({",
      "  load: (url, context, next) =>",
      '    url.endsWith("/src.js")',
      '      ? { format: "module", source: readFileSync(fileURLToPath(url), "utf8"), shortCircuit: true }',
      "      : next(url, context),",
      "});",
      "",
    ].join("\n"),
  };
  for (const [name, text] of Object.entries(files)) writeFileSync(join(dir, name), text);
  const overlay = join(dir, "overlay.json");
  writeFileSync(
    overlay,
    JSON.stringify({
      [join(dir, "src.js")]: { source: "src.js", path: "src.js", target: join(dir, "target.js") },
      [join(dir, "src.mjs")]: {
        source: "src.mjs",
        path: "src.mjs",
        target: join(dir, "target.mjs"),
      },
    }),
  );
  return { dir, overlay };
};

const runChild = (dir, nodeOptions, args, file = "src.js") => {
  const child = spawnSync(process.execPath, [...args, file], {
    cwd: dir,
    encoding: "utf8",
    env: { ...process.env, NODE_OPTIONS: nodeOptions },
  });
  return { stdout: child.stdout.trim(), stderr: child.stderr };
};

describe("subprocess preload flag", () => {
  let workspace;
  const savedOptions = process.env.NODE_OPTIONS;

  before(() => {
    workspace = createWorkspace();
  });

  after(() => {
    if (savedOptions === undefined) delete process.env.NODE_OPTIONS;
    else process.env.NODE_OPTIONS = savedOptions;
    rmSync(workspace.dir, { recursive: true, force: true });
  });

  test("a plain child loads the preload with --require and gets the served copy", () => {
    const flag = subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay }, "");
    assert.match(flag, /^--require="/u);
    const child = runChild(workspace.dir, flag, []);
    assert.equal(child.stdout, "MUTANT", child.stderr);
  });

  // On Node 22, a CommonJS file under async loader hooks gets no source in a
  // synchronous load hook, so this test uses an ES module.
  test("a child whose command starts async loader hooks gets the served copy", () => {
    const flag = subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay }, "");
    const child = runChild(workspace.dir, flag, ["--import", "./async-loader.mjs"], "src.mjs");
    assert.equal(child.stdout, "MUTANT", child.stderr);
  });

  test("a load hook of a project loader in NODE_OPTIONS runs inside the overlay hook", () => {
    process.env.NODE_OPTIONS = "--import=./compile-hook.mjs";
    setSubprocessPreload(PRELOAD, { overlay: workspace.overlay });
    assert.match(process.env.NODE_OPTIONS, /^--import=\.\/compile-hook\.mjs --import=file:/u);
    const child = runChild(workspace.dir, process.env.NODE_OPTIONS, []);
    assert.equal(child.stdout, "MUTANT", child.stderr);
  });

  test("a second call replaces the flag of the first call", () => {
    process.env.NODE_OPTIONS = "--max-old-space-size=512";
    setSubprocessPreload(PRELOAD, { overlay: workspace.overlay, active: "a" });
    setSubprocessPreload(PRELOAD, { overlay: workspace.overlay, active: "b" });
    const flags = process.env.NODE_OPTIONS.split(" ");
    assert.equal(flags.length, 2, process.env.NODE_OPTIONS);
    assert.equal(flags[0], "--max-old-space-size=512");
    assert.match(readFileSync(flags[1].slice('--require="'.length, -1), "utf8"), /"active":"b"/u);
  });

  test("worker threads that write the same start files never leave a partial file", async () => {
    const dir = join(workspace.dir, "threads");
    mkdirSync(dir);
    const overlay = join(dir, "overlay.json");
    // Each thread writes the same start files in the same order and reads
    // each file back at once.
    const source = `
      import { readFileSync } from "node:fs";
      import { parentPort, workerData } from "node:worker_threads";
      const { subprocessPreloadFlag } = await import(workerData.module);
      const partial = [];
      for (let index = 0; index < workerData.count; index += 1) {
        const flag = subprocessPreloadFlag(workerData.preload, { overlay: workerData.overlay, active: String(index) }, "");
        const text = readFileSync(flag.slice('--require="'.length, -1), "utf8");
        if (!text.endsWith("}\\n")) partial.push(index);
      }
      parentPort.postMessage(partial);
    `;
    const workerData = { module: OPTIONS_MODULE, preload: PRELOAD, overlay, count: 400 };
    const results = await Promise.all(
      Array.from(
        { length: 4 },
        () =>
          new Promise((resolve, reject) => {
            const worker = new Worker(
              new URL(`data:text/javascript,${encodeURIComponent(source)}`),
              {
                workerData,
              },
            );
            worker.once("message", resolve);
            worker.once("error", reject);
          }),
      ),
    );
    assert.deepEqual(results, [[], [], [], []]);
  });
});
