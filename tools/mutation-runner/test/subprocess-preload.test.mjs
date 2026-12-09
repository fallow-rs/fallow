import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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
    "package.json": "{}\n",
    "src.js": '// planned js\nconsole.log("ORIGINAL");\n',
    "target.js": 'console.log("MUTANT");\n',
    "src.cjs": '// planned cjs\nconsole.log("ORIGINAL");\n',
    "target.cjs": 'console.log("MUTANT");\n',
    "unplanned.js": '// unplanned js\nconsole.log("ORIGINAL");\n',
    // A CommonJS file that loads a planned file with `require`.
    "requires-src.js": 'require("./src.js");\n',
    "unplanned.cjs": '// unplanned cjs\nconsole.log("ORIGINAL");\n',
    "src.mjs": '// planned mjs\nconsole.log("ORIGINAL");\n',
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
      [join(dir, "src.cjs")]: {
        source: "src.cjs",
        path: "src.cjs",
        target: join(dir, "target.cjs"),
      },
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
  assert.equal(child.status, 0, `${file}: ${child.stderr}`);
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

  test("a child of a Node version without registerHooks skips the preload and runs", () => {
    // The shim runs first and removes the API, as in Node 20 or Node 22.14.
    const shim = join(workspace.dir, "no-register-hooks.cjs");
    writeFileSync(shim, 'require("node:module").registerHooks = undefined;\n');
    const flag = subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay }, "");
    const child = runChild(workspace.dir, `--require="${shim}" ${flag}`, []);
    assert.equal(child.stdout, "ORIGINAL", child.stderr);
  });

  test("a quoted loader flag of the project makes the preload an --import flag", () => {
    for (const current of ['"--import" ./async-loader.mjs', "'--loader=./async-loader.mjs'"]) {
      assert.match(
        subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay }, current),
        /^--import=/u,
      );
    }
  });

  test("a mutant run ignores a test token that the environment keeps from a dry run", () => {
    const hitsDir = `${workspace.overlay}.hits`;
    rmSync(hitsDir, { recursive: true, force: true });
    const flag = subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay, active: "m1" }, "");
    const child = spawnSync(process.execPath, ["src.js"], {
      cwd: workspace.dir,
      encoding: "utf8",
      env: {
        ...process.env,
        NODE_OPTIONS: flag,
        FALLOW_MUTATION_CHILD_TOKEN: "00000000-0000-4000-8000-000000000000",
      },
    });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(child.stdout.trim(), "MUTANT");
    assert.equal(existsSync(hitsDir), false);
  });

  test("a child whose command starts async loader hooks gets the served copy or original file", () => {
    const flag = subprocessPreloadFlag(PRELOAD, { overlay: workspace.overlay }, "");
    for (const file of ["src.mjs", "src.js", "src.cjs", "requires-src.js"]) {
      const child = runChild(workspace.dir, flag, ["--import", "./async-loader.mjs"], file);
      assert.equal(child.stdout, "MUTANT", `${file}: ${child.stderr}`);
    }
    for (const file of ["unplanned.js", "unplanned.cjs"]) {
      const child = runChild(workspace.dir, flag, ["--import", "./async-loader.mjs"], file);
      assert.equal(child.stdout, "ORIGINAL", `${file}: ${child.stderr}`);
    }
    assert.equal(existsSync(`${workspace.overlay}.errors`), false);
  });

  test("a child with async loader hooks in NODE_OPTIONS loads CommonJS files through --import", () => {
    process.env.NODE_OPTIONS = "--import=./async-loader.mjs";
    setSubprocessPreload(PRELOAD, { overlay: workspace.overlay });
    assert.match(process.env.NODE_OPTIONS, /^--import=\.\/async-loader\.mjs --import=file:/u);
    for (const file of ["src.js", "src.cjs", "requires-src.js"]) {
      const child = runChild(workspace.dir, process.env.NODE_OPTIONS, [], file);
      assert.equal(child.stdout, "MUTANT", `${file}: ${child.stderr}`);
    }
    for (const file of ["unplanned.js", "unplanned.cjs"]) {
      const child = runChild(workspace.dir, process.env.NODE_OPTIONS, [], file);
      assert.equal(child.stdout, "ORIGINAL", `${file}: ${child.stderr}`);
    }
    assert.equal(existsSync(`${workspace.overlay}.errors`), false);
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
