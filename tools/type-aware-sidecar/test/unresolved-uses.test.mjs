import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { analyzeSemanticQueries } from "../src/semantic.mjs";

const STORE = [
  "export class Store {",
  "  flush(): number {",
  "    return 2;",
  "  }",
  "}",
  "export const spare = 1;",
  "",
].join("\n");

const config = (options = {}) =>
  JSON.stringify({
    compilerOptions: {
      strict: true,
      module: "nodenext",
      target: "es2022",
      skipLibCheck: true,
      types: [],
      ...options,
    },
    include: ["src"],
  });

// The package `@x/lib` holds the queried declarations. Its manifest names
// build output that does not exist.
const LAYOUT = {
  "package.json": JSON.stringify({ name: "root", private: true, workspaces: ["packages/*"] }),
  "packages/lib/package.json": JSON.stringify({
    name: "@x/lib",
    types: "dist/index.d.ts",
    dependencies: { external: "1.0.0" },
  }),
  "packages/lib/tsconfig.json": config(),
  "packages/lib/src/store.ts": STORE,
  "packages/app/package.json": JSON.stringify({
    name: "@x/app",
    dependencies: { "@x/lib": "workspace:*", external: "1.0.0" },
  }),
  "packages/app/tsconfig.json": config(),
};

const symbol = (root, kind, name, line, owner) => ({
  kind,
  declarationKind: kind,
  namespace: "value",
  file: "packages/lib/src/store.ts",
  absolutePath: path.join(root, "packages/lib/src/store.ts"),
  localName: name,
  exportedName: name,
  owner,
  line,
  col: kind === "export" ? 13 : 2,
});

const CONFIGS = ["packages/app/tsconfig.json", "packages/lib/tsconfig.json"];

/**
 * The edit blockers of the method `Store.flush` and of the export `spare`.
 * With `onlyMethod`, the request has no query for the export.
 */
const blockers = (files, { configs = CONFIGS, onlyMethod = false } = {}) => {
  // The native call also expands the short directory names of Windows.
  const root = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "fallow-unresolved-uses-")));
  try {
    for (const [file, content] of Object.entries({ ...LAYOUT, ...files })) {
      mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
      writeFileSync(path.join(root, file), content);
    }
    mkdirSync(path.join(root, "node_modules/@x"), { recursive: true });
    symlinkSync(
      path.join(root, "packages/lib"),
      path.join(root, "node_modules/@x/lib"),
      "junction",
    );
    const { results } = analyzeSemanticQueries({
      root,
      projects: configs.map((file) => ({ absolutePath: path.join(root, file) })),
      evidenceLimit: 10,
      queries: [
        {
          id: 0,
          operation: "symbol-use",
          symbol: symbol(root, "class_method", "flush", 2, "Store"),
        },
        { id: 1, operation: "symbol-use", symbol: symbol(root, "export", "spare", 6) },
      ].slice(0, onlyMethod ? 1 : 2),
    });
    assert.deepEqual(
      results.map(({ status }) => status),
      onlyMethod ? ["complete"] : ["complete", "complete"],
      JSON.stringify(results),
    );
    return {
      assertion: results[0].assertion,
      flush: results[0].data.edit_blockers,
      ...(onlyMethod ? {} : { spare: results[1].data.edit_blockers }),
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const NONE = "confirmed-no-static-references";
const BOTH = { assertion: NONE, flush: ["unresolved-types"], spare: ["unresolved-types"] };
const MEMBER = { assertion: NONE, flush: ["unresolved-types"], spare: [] };
const CLEAR = { assertion: NONE, flush: [], spare: [] };
const app = (source, file = "index.ts") => ({ [`packages/app/src/${file}`]: `${source}\n` });

const CASES = [
  ["a static import", BOTH, app('import { s } from "@x/lib"; export const n = s.flush();')],
  ["a type import", BOTH, app('import type { S } from "@x/lib"; export type N = S;')],
  ["a re-export", BOTH, app('export * from "@x/lib";')],
  ["a dynamic import", BOTH, app('export const n = import("@x/lib");')],
  ["an import type", BOTH, app('export type N = import("@x/lib").Store;')],
  [
    "a require call in JavaScript",
    BOTH,
    {
      ...app('module.exports = require("@x/lib");', "index.cjs"),
      "packages/app/tsconfig.json": config({ allowJs: true, checkJs: true }),
    },
  ],
  ["a path to missing build output", BOTH, app('export { s } from "../../lib/dist/index.js";')],
  [
    "a path to build output without declaration files",
    BOTH,
    {
      ...app('import { s } from "../../lib/dist/index.js"; export const n = s;'),
      "packages/lib/dist/index.js": "export const s = 1;\n",
    },
  ],
  [
    "a path to a style sheet of the package",
    CLEAR,
    {
      ...app('import s from "../../lib/src/a.css"; export const n = s;'),
      "packages/lib/src/a.css": "",
    },
  ],
  [
    "an alias that the package does not declare",
    BOTH,
    { ...app("export {};"), "packages/lib/src/alias.ts": 'export { s } from "@/gone";\n' },
  ],
  [
    "a # TypeScript paths alias pointing to another package",
    BOTH,
    {
      ...app('import { spare } from "#lib"; export const n = spare;'),
      "packages/app/tsconfig.json": config({ paths: { "#lib": ["../lib/dist/node.js"] } }),
    },
  ],
  [
    "a package.json imports mapping pointing to a workspace package",
    BOTH,
    {
      ...app('import { spare } from "#lib"; export const n = spare;'),
      "packages/app/package.json": JSON.stringify({
        name: "@x/app",
        imports: { "#lib": "@x/lib" },
        dependencies: { "@x/lib": "workspace:*", external: "1.0.0" },
      }),
    },
  ],
  [
    "a wildcard conditional package.json imports mapping pointing to a workspace package",
    BOTH,
    {
      ...app('import { spare } from "#lib/store"; export const n = spare;'),
      "packages/app/package.json": JSON.stringify({
        name: "@x/app",
        imports: {
          "#lib/*": {
            node: "@x/lib/*",
            default: "./src/fallback.js",
          },
        },
        dependencies: { "@x/lib": "workspace:*", external: "1.0.0" },
      }),
    },
  ],
  [
    "an unnamed manifest with package.json imports pointing to a workspace package",
    BOTH,
    {
      ...app('import { spare } from "#lib"; export const n = spare;'),
      "packages/app/package.json": JSON.stringify({
        private: true,
        imports: { "#lib": "@x/lib" },
        dependencies: { "@x/lib": "workspace:*", external: "1.0.0" },
      }),
    },
  ],
  [
    "an unnamed manifest with package.json imports pointing only to a local file",
    CLEAR,
    {
      ...app('import { local } from "#local"; export const n = local;'),
      "packages/app/package.json": JSON.stringify({
        private: true,
        imports: { "#local": "./dist/local.js" },
        dependencies: { "@x/lib": "workspace:*", external: "1.0.0" },
      }),
    },
  ],
  [
    "a local dependency with another name",
    BOTH,
    {
      ...app('export { s } from "renamed";'),
      "packages/app/package.json": JSON.stringify({
        name: "@x/app",
        dependencies: { renamed: "workspace:@x/lib@*" },
      }),
    },
  ],
  [
    "a project with blocking diagnostics",
    BOTH,
    app('import { s } from "@x/lib"; export const n = s.flush(;'),
  ],
  [
    "a member read on a value of a missing dependency",
    MEMBER,
    app('import { wrap } from "external"; export const n = wrap().flush();'),
  ],
  [
    "a callback parameter from a missing dependency",
    MEMBER,
    app('import { wrap } from "external"; wrap((s) => s["flush"]());'),
  ],
  [
    "a destructured value of a missing dependency",
    MEMBER,
    app('import { wrap } from "external"; export const { flush } = wrap();'),
  ],
  [
    "a base class from a missing dependency",
    MEMBER,
    {
      ...app("export {};"),
      "packages/lib/src/store.ts": STORE.replace("Store {", "Store extends Base {").concat(
        'import { Base } from "external";\n',
      ),
    },
  ],
  [
    "a missing dependency without a read of the member",
    CLEAR,
    app('import { wrap } from "external"; export const n = wrap().other();'),
  ],
  ["a Node.js module without types", CLEAR, app('import fs from "fs"; export const n = fs.x;')],
  ["an undeclared name in another package", CLEAR, app('export { s } from "@/gone";')],
  ["a side-effect import", CLEAR, app('import "@x/lib"; export {};')],
  [
    "a member read on `any` when each import resolves",
    CLEAR,
    app("export const n = (s: any) => s.flush();"),
  ],
];

for (const [name, expected, files] of CASES) {
  test(`${name} ${expected === CLEAR ? "keeps an unused declaration removable" : "blocks an automatic fix"}`, () => {
    assert.deepEqual(blockers(files), expected);
  });
}

test("a use that the checker sees needs no blocker", () => {
  const result = blockers({
    ...app('import { gone } from "@x/lib"; export { gone };'),
    "packages/lib/src/use.ts": 'import { Store } from "./store.js";\nnew Store().flush();\n',
  });
  assert.equal(result.assertion, "confirmed-used");
  assert.deepEqual(result.flush, []);
});

test("a shared file blocks a fix when only its second project has the unresolved import", () => {
  const files = {
    ...app('import { wrap } from "external"; export const n = wrap().flush();'),
    // The first project resolves `external`, so its read of `flush` is no gap.
    "packages/app/tsconfig.json": config({ paths: { external: ["./stubs/external.d.ts"] } }),
    "packages/app/stubs/external.d.ts": "export declare const wrap: () => any;\n",
    "packages/app/tsconfig.test.json": config(),
  };
  const [first, lib] = CONFIGS;
  const configs = [first, "packages/app/tsconfig.test.json", lib];
  assert.deepEqual(blockers(files), CLEAR);
  assert.deepEqual(blockers(files, { configs }), MEMBER);
  assert.deepEqual(blockers(files, { configs, onlyMethod: true }), {
    assertion: NONE,
    flush: ["unresolved-types"],
  });
});
