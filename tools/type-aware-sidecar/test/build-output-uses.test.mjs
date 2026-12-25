import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { analyzeSemanticQueries } from "../src/semantic.mjs";

const json = (value) => JSON.stringify(value);
const config = (options = {}, fields = {}) =>
  json({
    compilerOptions: {
      strict: true,
      module: "nodenext",
      target: "es2022",
      skipLibCheck: true,
      types: [],
      ...options,
    },
    include: ["src"],
    ...fields,
  });

// `Store.flush` has its only caller in `@x/app`, which reads the build output
// of `@x/lib`.
const LAYOUT = {
  "package.json": json({ name: "root", private: true, workspaces: ["packages/*"] }),
  "packages/lib/package.json": json({ name: "@x/lib", types: "dist/index.d.ts" }),
  "packages/lib/tsconfig.json": config(),
  "packages/lib/src/store.ts":
    "export class Store {\n  flush(): number {\n    return 2;\n  }\n}\nexport const spare = 1;\n",
  "packages/lib/src/index.ts":
    'import { Store } from "./store.js";\nexport const createStore = () => new Store();\n',
  "packages/lib/dist/store.d.ts":
    "export declare class Store {\n    flush(): number;\n}\nexport declare const spare = 1;\n",
  "packages/lib/dist/index.d.ts":
    'import { Store } from "./store.js";\nexport declare const createStore: () => Store;\n',
  "packages/app/package.json": json({ name: "@x/app", dependencies: { "@x/lib": "workspace:*" } }),
  "packages/app/tsconfig.json": config(),
  "packages/app/src/index.ts":
    'import { createStore } from "@x/lib";\nexport const n = createStore().flush();\n',
};
const COMPOSITE = { composite: true, rootDir: "src", outDir: "dist" };

/** The assertion for `Store.flush`, and the edit blockers of it and of the export `spare`. */
const analyze = ({ files = {}, link = true, projects = ["packages/app", "packages/lib"] }) => {
  const root = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "fallow-build-output-")));
  try {
    for (const [file, content] of Object.entries({ ...LAYOUT, ...files })) {
      if (content === null) continue;
      mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
      writeFileSync(path.join(root, file), content);
    }
    if (link) {
      mkdirSync(path.join(root, "node_modules/@x"), { recursive: true });
      const target = path.join(root, "packages/lib");
      symlinkSync(target, path.join(root, "node_modules/@x/lib"), "junction");
    }
    const query = (id, declarationKind, name, line, col, owner) => ({
      id,
      operation: "symbol-use",
      symbol: {
        kind: declarationKind,
        declarationKind,
        namespace: "value",
        file: "packages/lib/src/store.ts",
        absolutePath: path.join(root, "packages/lib/src/store.ts"),
        localName: name,
        exportedName: name,
        owner,
        line,
        col,
      },
    });
    const { results } = analyzeSemanticQueries({
      root,
      projects: projects.map((dir) => ({ absolutePath: path.join(root, dir, "tsconfig.json") })),
      evidenceLimit: 10,
      queries: [
        query(0, "class_method", "flush", 2, 2, "Store"),
        query(1, "export", "spare", 6, 13),
      ],
    });
    return [results[0].assertion, results[0].data.edit_blockers, results[1].data.edit_blockers];
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const NONE = "confirmed-no-static-references";
const BLOCKED = [NONE, ["build-output-types"], ["build-output-types"]];
const CLEAR = [NONE, [], []];

const CASES = [
  ["a linked package with a types field", BLOCKED, {}],
  [
    "a linked package with a pattern in its exports",
    BLOCKED,
    {
      files: {
        "packages/lib/package.json": json({
          name: "@x/lib",
          exports: { "./*": { types: "./dist/*.d.ts", default: "./dist/*.js" } },
        }),
        "packages/app/src/index.ts":
          'import { createStore } from "@x/lib/index";\nexport const n = createStore().flush();\n',
      },
    },
  ],
  [
    "a path to the output directory of the project",
    BLOCKED,
    {
      files: {
        "packages/lib/package.json": json({ name: "@x/lib" }),
        "packages/lib/tsconfig.json": config({ rootDir: "src", outDir: "dist" }),
        "packages/app/src/index.ts":
          'import { createStore } from "../../lib/dist/index.js";\nexport const n = createStore().flush();\n',
      },
    },
  ],
  [
    "one project that holds the source and reads the output",
    ["no-confirmed-use", ...BLOCKED.slice(1)],
    {
      projects: ["."],
      files: { "tsconfig.json": config({}, { include: ["packages/*/src"] }) },
    },
  ],
  [
    "a copy of the package in node_modules",
    BLOCKED,
    {
      link: false,
      files: {
        "node_modules/@x/lib/package.json": LAYOUT["packages/lib/package.json"],
        "node_modules/@x/lib/dist/index.d.ts": LAYOUT["packages/lib/dist/index.d.ts"],
        "node_modules/@x/lib/dist/store.d.ts": LAYOUT["packages/lib/dist/store.d.ts"],
      },
    },
  ],
  [
    "a project reference that reads the output",
    BLOCKED,
    {
      files: {
        "packages/lib/tsconfig.json": config(COMPOSITE),
        "packages/app/tsconfig.json": config(
          { ...COMPOSITE, disableSourceOfProjectReferenceRedirect: true },
          { references: [{ path: "../lib" }] },
        ),
      },
    },
  ],
  [
    "a project reference that reads the source",
    ["confirmed-used", [], []],
    {
      files: {
        "packages/lib/tsconfig.json": config(COMPOSITE),
        "packages/app/tsconfig.json": config(COMPOSITE, { references: [{ path: "../lib" }] }),
      },
    },
  ],
  [
    "output without the name of the declaration",
    CLEAR,
    {
      files: {
        "packages/lib/dist/store.d.ts": "export declare class Store {\n    other(): number;\n}\n",
        "packages/app/src/index.ts": 'export { createStore } from "@x/lib";\n',
      },
    },
  ],
  [
    "a package that no project imports",
    CLEAR,
    { files: { "packages/app/src/index.ts": "export {};\n" } },
  ],
  [
    "a hand-written declaration file in a project of the package",
    CLEAR,
    {
      projects: ["packages/lib", "packages/lib/test"],
      files: {
        "packages/lib/test/tsconfig.json": config({}, { include: ["."] }),
        "packages/lib/test/globals.d.ts": "declare const flush: number, spare: number;\n",
        "packages/lib/test/a.ts": "export const a = flush + spare;\n",
      },
    },
  ],
];

for (const [name, expected, layout] of CASES) {
  test(`${name}: ${expected[1].length > 0 ? "blocks an automatic fix" : "gives no blocker"}`, () => {
    assert.deepEqual(analyze(layout), expected);
  });
}
