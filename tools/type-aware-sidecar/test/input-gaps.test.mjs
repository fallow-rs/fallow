import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { normalizeSemanticResult } from "../src/response-normalization.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const STORE = "export class Store {\n  flush(): number {\n    return 2;\n  }\n}\n";

/** The wire result of one `query` on `files`, with a project for each of `configs`. */
const analyze = (files, query, configs = ["tsconfig.json"]) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "fallow-input-gaps-"));
  try {
    const layout = {
      "package.json": JSON.stringify({ name: "own", types: "src/index.ts" }),
      "tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true, types: [] },
        include: ["src"],
      }),
      ...files,
    };
    for (const [file, content] of Object.entries(layout)) {
      mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
      writeFileSync(path.join(root, file), content);
    }
    const { results } = analyzeSemanticQueries({
      root,
      projects: configs.map((config) => ({ absolutePath: path.join(root, config) })),
      evidenceLimit: 40,
      queries: [{ id: 0, ...query(root) }],
    });
    return normalizeSemanticResult(results[0]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const flushQuery = (root) => ({
  operation: "symbol-use",
  symbol: {
    kind: "class_method",
    declarationKind: "class_method",
    namespace: "value",
    file: "src/store.ts",
    absolutePath: path.join(root, "src/store.ts"),
    localName: "flush",
    exportedName: "flush",
    owner: "Store",
    line: 2,
    col: 2,
  },
});

const graphQuery = (operation) => () => ({
  operation,
  entryPoints: [],
  includeCycles: false,
  privateLeakCandidates: [],
});

test("a negative symbol-use result counts each kind of input gap", () => {
  const result = analyze(
    {
      "src/store.ts": `import { Base } from "absent";\n${STORE}`.replace(
        "Store {",
        "Store extends Base {",
      ),
      "src/use.ts":
        'import { wrap } from "absent";\nimport "own/gone";\nexport * from "own/other";\n' +
        "wrap().flush();\nwrap((store) => store.flush());\n",
    },
    (root) => {
      const query = flushQuery(root);
      return { ...query, symbol: { ...query.symbol, line: 3 } };
    },
  );
  assert.deepEqual(result.input_gaps, [
    { kind: "unresolved-module-request", count: 3 },
    { kind: "untyped-member-read", count: 2 },
    { kind: "untyped-heritage", count: 1 },
  ]);
  assert.equal(result.status, "complete");
  assert.equal(result.assertion, "confirmed-no-static-references");
  assert.deepEqual(result.data.edit_blockers, ["unresolved-types"]);
});

test("projects that share files count each input gap one time", () => {
  const files = {
    "src/store.ts": `import { Base } from "absent";\n${STORE}`.replace(
      "Store {",
      "Store extends Base {",
    ),
    "src/use.ts": 'import { wrap } from "absent";\nexport * from "own/other";\nwrap().flush();\n',
    "tsconfig.test.json": JSON.stringify({ extends: "./tsconfig.json" }),
  };
  const result = analyze(
    files,
    (root) => {
      const query = flushQuery(root);
      return { ...query, symbol: { ...query.symbol, line: 3 } };
    },
    ["tsconfig.json", "tsconfig.test.json"],
  );
  assert.deepEqual(result.projects, ["tsconfig.json", "tsconfig.test.json"]);
  assert.deepEqual(result.input_gaps, [
    { kind: "unresolved-module-request", count: 3 },
    { kind: "untyped-member-read", count: 1 },
    { kind: "untyped-heritage", count: 1 },
  ]);
});

test("a symbol-use result with a use has no input gap", () => {
  const result = analyze(
    {
      "src/store.ts": STORE,
      "src/use.ts":
        'import { Store } from "./store.js";\nexport * from "own/other";\nnew Store().flush();\n',
    },
    flushQuery,
  );
  assert.equal(result.assertion, "confirmed-used");
  assert.equal("input_gaps" in result, false);
});

const ABSENT = 'import type { Foo } from "absent";\nimport { wrap } from "absent";\n';
const SIGNATURES = [
  ["a type annotation", 1, "export const a: Foo = null as any;"],
  ["an inferred type", 1, "export const a = wrap();"],
  [
    "a parameter and a type argument",
    2,
    "export const a = (b: Foo) => 1;\nexport const c: Foo[] = [];",
  ],
  ["a type alias", 1, "export type A = { b: Foo };"],
  ["an import type", 1, 'export type A = import("absent").Foo;'],
  ["a typeof query", 1, "export type A = ReturnType<typeof wrap>;"],
  ["a typeof query in an interface", 1, "export interface A {\n  b: typeof wrap;\n}"],
  ["a typeof query of a local value", 1, "const b = wrap();\nexport type A = typeof b;"],
  ["a typeof import", 1, 'export type A = typeof import("absent");'],
  ["a typeof query of a typed value", 0, "const b: number = wrap();\nexport type A = typeof b;"],
  ["a typeof query of an explicit any", 0, "const b: any = 1;\nexport type A = typeof b;"],
  ["a base class", 1, "export class A extends wrap {}"],
  ["an inferred class member", 1, "export class A {\n  b = wrap();\n}"],
  ["a private class member", 0, "export class A {\n  private b = wrap();\n  c = 1;\n}"],
  ["a named re-export", 1, 'export { a } from "absent";'],
  ["a star re-export behind a local module", 1, 'export * from "./star.js";'],
  ["an explicit any", 0, "export const a: any = 1;\nexport type A = { b: string };"],
  ["a namespace of types", 0, "export namespace A {\n  export type B = { c: string };\n}"],
  ["an unresolved type in a namespace", 1, "export namespace A {\n  export type B = Foo;\n}"],
  ["an unresolved value in a namespace", 1, "export namespace A {\n  export const b = wrap();\n}"],
  ["a function body", 0, "export function a(): number {\n  const b: Foo = wrap();\n  return b;\n}"],
  ["an initializer with a known type", 0, "export const a: number = (wrap() as Foo).b;"],
];

for (const operation of ["api-surface", "type-coupling"]) {
  for (const [name, count, source] of SIGNATURES) {
    test(`${operation}: ${name} gives ${count} untyped exports`, () => {
      const result = analyze(
        {
          "src/index.ts": `${ABSENT}${source}\n`,
          "src/star.ts": 'export * from "absent";\nexport const own = 1;\n',
        },
        graphQuery(operation),
      );
      assert.equal(result.status, "complete");
      assert.deepEqual(
        result.input_gaps,
        count === 0 ? undefined : [{ kind: "untyped-public-signature", count }],
      );
    });
  }

  test(`${operation}: direct inherited named interface with unresolved type gives 1 untyped export`, () => {
    const result = analyze(
      {
        "src/b.ts": 'import type { Foo } from "absent";\nexport interface B {\n  x: Foo;\n}\n',
        "src/index.ts": 'import type { B } from "./b.js";\nexport interface A extends B {}\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.deepEqual(result.input_gaps, [{ kind: "untyped-public-signature", count: 1 }]);
  });

  test(`${operation}: transitive named type references with unresolved type give 1 untyped export`, () => {
    const result = analyze(
      {
        "src/c.ts": 'import type { Foo } from "absent";\nexport type C = { x: Foo };\n',
        "src/b.ts": 'import type { C } from "./c.js";\nexport interface B {\n  c: C;\n}\n',
        "src/index.ts": 'import type { B } from "./b.js";\nexport interface A extends B {}\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.deepEqual(result.input_gaps, [{ kind: "untyped-public-signature", count: 1 }]);
  });

  test(`${operation}: cyclic named type references with an unresolved type give 1 untyped export`, () => {
    const result = analyze(
      {
        "src/b.ts":
          'import type { Foo } from "absent";\nimport type { A } from "./index.js";\nexport interface B {\n  a: A;\n  x: Foo;\n}\n',
        "src/index.ts": 'import type { B } from "./b.js";\nexport interface A {\n  b: B;\n}\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.deepEqual(result.input_gaps, [{ kind: "untyped-public-signature", count: 1 }]);
  });

  test(`${operation}: clean cyclic named type references give no untyped exports`, () => {
    const result = analyze(
      {
        "src/b.ts": 'import type { A } from "./index.js";\nexport interface B {\n  a: A;\n}\n',
        "src/index.ts": 'import type { B } from "./b.js";\nexport interface A {\n  b: B;\n}\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.equal(result.input_gaps, undefined);
  });

  test(`${operation}: initializer-only named type reference on explicitly typed export gives no untyped exports`, () => {
    const result = analyze(
      {
        "src/b.ts": 'import type { Foo } from "absent";\nexport interface B {\n  x: Foo;\n}\n',
        "src/index.ts":
          'import type { B } from "./b.js";\nexport const ok: boolean = Boolean(null as B | null);\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.equal(result.input_gaps, undefined);
  });

  test(`${operation}: inferred return type referencing an unresolved named interface gives 1 untyped export`, () => {
    const result = analyze(
      {
        "src/b.ts":
          'import type { Foo } from "absent";\nexport interface B {\n  x: Foo;\n}\nexport function makeB(): B {\n  return null as any;\n}\n',
        "src/index.ts": 'import { makeB } from "./b.js";\nexport const inferred = makeB();\n',
      },
      graphQuery(operation),
    );
    assert.equal(result.status, "complete");
    assert.deepEqual(result.input_gaps, [{ kind: "untyped-public-signature", count: 1 }]);
  });
}
