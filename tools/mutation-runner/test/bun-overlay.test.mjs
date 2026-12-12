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
import { test } from "node:test";

const bun = spawnSync("bun", ["--version"], { encoding: "utf8" });
const SKIP = bun.status === 0 ? false : "bun is not on PATH";

const STRICT_FLAG = "--disallow-code-generation-from-strings=strict";
const OVERLAY = new URL("../src/runtime/bun-overlay.mjs", import.meta.url).pathname;

const MAIN = `import { a } from "./src/a";
console.log(JSON.stringify({ a: a(), loaded: [...globalThis.loaded] }));
`;

/**
 * Writes a project and the instrumented copies of two of its files, and gives
 * the result of a Bun process with `flags` that serves the overlay and runs
 * `main`. `prefix` goes before the instrumented code of `src/a.ts`.
 */
const runOverlay = (t, flags, main, prefix = "") => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "fallow-bun-strict-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const project = join(dir, "project");
  const work = join(dir, "work");
  mkdirSync(join(project, "src"), { recursive: true });
  mkdirSync(join(work, "files/src"), { recursive: true });
  writeFileSync(join(project, "src/low.ts"), "export const LOW = 10;\n");
  writeFileSync(
    join(project, "src/a.ts"),
    'import { LOW } from "./low";\nexport const a = () => LOW;\n',
  );
  writeFileSync(join(project, "src/f.cjs"), "module.exports = { f: () => 1 };\n");
  writeFileSync(join(project, "src/g.js"), "// exports\nmodule.exports = () => 1;\n");
  // A project file with the name of the copy stays as it is.
  writeFileSync(join(project, "src/.fallow-mutation.a.ts"), "project file\n");
  writeFileSync(
    join(work, "files/src/a.ts"),
    `${prefix}import { LOW } from "./low";\nexport const a = () => LOW + 1;\n`,
  );
  writeFileSync(join(work, "files/src/f.cjs"), "module.exports = { f: () => 2 };\n");
  writeFileSync(join(work, "files/src/g.js"), "// exports\nmodule.exports = () => 2;\n");
  const overlayPath = join(work, "overlay.json");
  const overlay = Object.fromEntries(
    ["src/a.ts", "src/f.cjs", "src/g.js"].map((source) => [
      join(project, source),
      { source, path: join(project, source), target: join(work, "files", source) },
    ]),
  );
  writeFileSync(overlayPath, JSON.stringify(overlay));
  writeFileSync(
    join(project, "preload.mjs"),
    `import { serveBunOverlay } from ${JSON.stringify(OVERLAY)};
const overlay = new Map(Object.entries(${JSON.stringify(overlay)}));
globalThis.loaded = serveBunOverlay(overlay, ${JSON.stringify(overlayPath)});
`,
  );
  writeFileSync(join(project, "main.ts"), main);
  const result = spawnSync("bun", [...flags, "--preload", "./preload.mjs", "main.ts"], {
    cwd: project,
    encoding: "utf8",
  });
  return { result, project, overlayPath };
};

for (const [name, flags] of [
  ["without a flag", []],
  [`with ${STRICT_FLAG}`, [STRICT_FLAG]],
]) {
  test(`a Bun process ${name} loads the instrumented files`, { skip: SKIP }, (t) => {
    const { result, project } = runOverlay(t, flags, MAIN);
    assert.equal(result.stderr, "");
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), { a: 11, loaded: ["src/a.ts"] });
    assert.equal(
      readFileSync(join(project, "src/.fallow-mutation.a.ts"), "utf8"),
      "project file\n",
    );
  });
}

const COMMONJS_MAIN = `import cjs, { f } from "./src/f.cjs";
import g from "./src/g.js";
const required = require("./src/g.js");
console.log(cjs.f(), f(), g(), typeof required, required());
`;

for (const [name, flags] of [
  ["without a flag", []],
  [`with ${STRICT_FLAG}`, [STRICT_FLAG]],
]) {
  test(`a Bun process ${name} loads an instrumented CommonJS file`, { skip: SKIP }, (t) => {
    const { result } = runOverlay(t, flags, COMMONJS_MAIN);
    assert.equal(result.stderr, "");
    assert.equal(result.stdout.trim(), "2 2 2 function 2");
  });
}

test(
  `a Bun process with ${STRICT_FLAG} gets the error that the active code throws`,
  { skip: SKIP },
  (t) => {
    const main = 'import { a } from "./src/a";\nconsole.log(a());\n';
    const { result, overlayPath } = runOverlay(
      t,
      [STRICT_FLAG],
      main,
      'throw new Error("mutant");\n',
    );
    assert.match(result.stderr, /mutant/u);
    assert.notEqual(result.status, 0);
    // The test sees the error of the mutant. The run is not incomplete.
    assert.equal(existsSync(`${overlayPath}.errors`), false);
  },
);
