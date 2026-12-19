import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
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
 * The overlay files that are CommonJS or have a CommonJS name. The project
 * file returns `1`, and the instrumented file returns `2`.
 */
const COMMONJS_FILES = {
  "src/f.cjs": (n) => `module.exports = { f: () => ${n} };\n`,
  "src/g.js": (n) => `// exports\nmodule.exports = () => ${n};\n`,
  // TypeScript `export =` is CommonJS.
  "src/h.ts": (n) => `export = () => ${n};\n`,
  "src/i.cjs": (n) =>
    `Object.defineProperty(exports, "__esModule", { value: true });\nexports.default = () => ${n};\n`,
  // An ES module with a CommonJS extension keeps its live bindings.
  "src/j.cjs": (n) => `export let j = 0;\nexport const inc = () => { j += ${n}; };\n`,
};

const SUBFOLDER_ESM_FILES = {
  "src/parent.ts": () => 'import { b } from "./sub/b";\nexport const parent = () => b() + 1;\n',
  "src/sub/b.ts": () =>
    'import { c } from "./deep/c";\nimport { HELPER } from "./helper";\nexport const b = () => c() + HELPER;\n',
  "src/sub/deep/c.ts": (n) => `export const c = () => ${n};\n`,
};

const SUBFOLDER_CJS_FILES = {
  "src/cjs-parent.cjs": () =>
    'const { b } = require("./sub/b.cjs");\nmodule.exports = { parent: () => b() + 1 };\n',
  "src/sub/b.cjs": () =>
    'const { c } = require("./deep/c.cjs");\nmodule.exports = { b: () => c() * 2 };\n',
  "src/sub/deep/c.cjs": (n) => `module.exports = { c: () => ${n} };\n`,
};

/**
 * Writes a project and the instrumented copies of its files, and gives
 * the result of a Bun process with `flags` that serves the overlay and runs
 * `main`. `prefix` goes before the instrumented code of `src/a.ts`.
 */
const runOverlay = (t, flags, main, prefix = "") => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "fallow-bun-strict-")));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const project = join(dir, "project");
  const work = join(dir, "work");
  mkdirSync(join(project, "src/sub/deep"), { recursive: true });
  mkdirSync(join(work, "files/src/sub/deep"), { recursive: true });
  writeFileSync(join(project, "src/low.ts"), "export const LOW = 10;\n");
  writeFileSync(join(project, "src/sub/helper.ts"), "export const HELPER = 10;\n");
  writeFileSync(
    join(project, "src/a.ts"),
    'import { LOW } from "./low";\nexport const a = () => LOW;\n',
  );
  // A project file with the name of the copy stays as it is.
  writeFileSync(join(project, "src/.fallow-mutation.a.ts"), "project file\n");
  writeFileSync(join(project, "src/sub/.fallow-mutation.b.ts"), "subfolder project file\n");
  writeFileSync(
    join(work, "files/src/a.ts"),
    `${prefix}import { LOW } from "./low";\nexport const a = () => LOW + 1;\n`,
  );
  const allFiles = { ...COMMONJS_FILES, ...SUBFOLDER_ESM_FILES, ...SUBFOLDER_CJS_FILES };
  for (const [source, code] of Object.entries(allFiles)) {
    writeFileSync(join(project, source), code("1"));
    writeFileSync(join(work, "files", source), code("2"));
  }
  const overlayPath = join(work, "overlay.json");
  const overlay = Object.fromEntries(
    ["src/a.ts", ...Object.keys(allFiles)].map((source) => [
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
import h from "./src/h.ts";
import i from "./src/i.cjs";
const required = require("./src/g.js");
const first = require("./src/f.cjs");
delete require.cache[require.resolve("./src/f.cjs")];
const fresh = require("./src/f.cjs") !== first;
console.log(cjs.f(), f(), g(), h(), i(), typeof required, required(), fresh);
`;

for (const [name, flags] of [
  ["without a flag", []],
  [`with ${STRICT_FLAG}`, [STRICT_FLAG]],
]) {
  test(`a Bun process ${name} loads an instrumented CommonJS file`, { skip: SKIP }, (t) => {
    const { result } = runOverlay(t, flags, COMMONJS_MAIN);
    assert.equal(result.stderr, "");
    assert.equal(result.stdout.trim(), "2 2 2 2 2 function 2 true");
  });
}

test(
  "a Bun process keeps the live bindings of an ES module with a .cjs name",
  { skip: SKIP },
  (t) => {
    const main = 'import { inc, j } from "./src/j.cjs";\ninc();\nconsole.log(j);\n';
    const { result } = runOverlay(t, [], main);
    assert.equal(result.stderr, "");
    assert.equal(result.stdout.trim(), "2");
  },
);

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

const SUBFOLDER_ESM_MAIN = `import { parent } from "./src/parent";
console.log(JSON.stringify({ parent: parent(), loaded: [...globalThis.loaded] }));
`;

for (const [name, flags] of [
  ["without a flag", []],
  [`with ${STRICT_FLAG}`, [STRICT_FLAG]],
]) {
  test(
    `a Bun process ${name} loads an instrumented ESM file from nested subfolders`,
    { skip: SKIP },
    (t) => {
      const { result, project } = runOverlay(t, flags, SUBFOLDER_ESM_MAIN);
      assert.equal(result.stderr, "");
      assert.equal(result.status, 0);
      assert.deepEqual(JSON.parse(result.stdout), {
        parent: 13,
        loaded: ["src/parent.ts", "src/sub/b.ts", "src/sub/deep/c.ts"],
      });
      assert.equal(
        readFileSync(join(project, "src/sub/.fallow-mutation.b.ts"), "utf8"),
        "subfolder project file\n",
      );
    },
  );
}

const SUBFOLDER_CJS_MAIN = `import cjsParent from "./src/cjs-parent.cjs";
console.log(JSON.stringify({ parent: cjsParent.parent(), loaded: [...globalThis.loaded] }));
`;

for (const [name, flags] of [
  ["without a flag", []],
  [`with ${STRICT_FLAG}`, [STRICT_FLAG]],
]) {
  test(
    `a Bun process ${name} loads an instrumented CommonJS file from nested subfolders`,
    { skip: SKIP },
    (t) => {
      const { result } = runOverlay(t, flags, SUBFOLDER_CJS_MAIN);
      assert.equal(result.stderr, "");
      assert.equal(result.status, 0);
      assert.deepEqual(JSON.parse(result.stdout), {
        parent: 5,
        loaded: ["src/cjs-parent.cjs", "src/sub/b.cjs", "src/sub/deep/c.cjs"],
      });
    },
  );
}

test(
  `a Bun process with ${STRICT_FLAG} resolves parent siblings when a symlinked overlay entry comes first`,
  { skip: SKIP },
  (t) => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "fallow-bun-symlink-")));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const project = join(dir, "project");
    const work = join(dir, "work");
    mkdirSync(join(project, "z"), { recursive: true });
    mkdirSync(join(work, "files/z"), { recursive: true });
    writeFileSync(join(project, "helper.ts"), "export const HELPER = 40;\n");
    writeFileSync(join(project, "z/link.ts"), "export const linked = () => 1;\n");
    symlinkSync(join(project, "z/link.ts"), join(project, "link.ts"));
    writeFileSync(
      join(project, "z/a.ts"),
      'import { HELPER } from "../helper";\nexport const a = () => HELPER + 1;\n',
    );
    writeFileSync(join(work, "files/z/link.ts"), "export const linked = () => 2;\n");
    writeFileSync(
      join(work, "files/z/a.ts"),
      'import { HELPER } from "../helper";\nexport const a = () => HELPER + 2;\n',
    );
    const overlayPath = join(work, "overlay.json");
    const overlay = {
      [join(project, "z/link.ts")]: {
        source: "link.ts",
        path: join(project, "link.ts"),
        target: join(work, "files/z/link.ts"),
      },
      [join(project, "z/a.ts")]: {
        source: "z/a.ts",
        path: join(project, "z/a.ts"),
        target: join(work, "files/z/a.ts"),
      },
    };
    writeFileSync(overlayPath, JSON.stringify(overlay));
    writeFileSync(
      join(project, "preload.mjs"),
      `import { serveBunOverlay } from ${JSON.stringify(OVERLAY)};
const overlay = new Map(Object.entries(${JSON.stringify(overlay)}));
globalThis.loaded = serveBunOverlay(overlay, ${JSON.stringify(overlayPath)});
`,
    );
    writeFileSync(
      join(project, "main.ts"),
      'import { a } from "./z/a";\nconsole.log(JSON.stringify({ a: a(), loaded: [...globalThis.loaded] }));\n',
    );
    const result = spawnSync("bun", [STRICT_FLAG, "--preload", "./preload.mjs", "main.ts"], {
      cwd: project,
      encoding: "utf8",
    });
    assert.equal(result.stderr, "");
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), { a: 42, loaded: ["z/a.ts"] });
  },
);
