import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const memberQuery = (id, filePath, owner, member, line, declarationKind = "class_method") => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: filePath,
    namespace: "value",
    declaration_kind: declarationKind,
    exported_name: member,
    local_name: member,
    owner,
    line,
    col: 2,
  },
  framework_contracts: [],
});

const analyzeProject = (files, queries) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-computed-access-"));
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          noEmit: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    for (const [relativePath, contents] of Object.entries(files)) {
      write(root, relativePath, contents);
    }
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      evidence_limit: 40,
      queries,
    });
    return analyzeSemanticQueries(request).results;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const FOO_SOURCE = [
  "export class Foo {",
  "  live(): number { return 1; }",
  "  deadMethod(): number { return 2; }",
  "}",
  "",
].join("\n");

const SAFE_RECEIVER_CASES = [
  {
    name: "Record<string, number> index lookup",
    source:
      "export function read(map: Record<string, number>, key: string): number { return map[key] ?? 0; }\n",
  },
  {
    name: "Record<string, unknown> index lookup",
    source:
      "export function read(map: Record<string, unknown>, key: string): unknown { return map[key]; }\n",
  },
  {
    name: "inline index signature object",
    source:
      "export function read(map: { [k: string]: number }, key: string): number { return map[key] ?? 0; }\n",
  },
  {
    name: "nullable Record<string, number> union",
    source:
      "export function read(map: Record<string, number> | undefined, key: string): number { return map?.[key] ?? 0; }\n",
  },
  {
    name: "generic value Record<string, T> | undefined",
    source:
      "export function read<T>(map: Record<string, T> | undefined, key: string): T | undefined { return map?.[key]; }\n",
  },
  {
    name: "nullable readonly array union",
    source:
      "export function read<T>(items: readonly T[] | undefined, index: number): T | undefined { return items?.[index]; }\n",
  },
  {
    name: "nullable tuple union",
    source:
      "export function read(pair: [number, string] | null | undefined, index: number): number | string | undefined { return pair?.[index]; }\n",
  },
  {
    name: "nullable string union",
    source:
      "export function read(text: string | undefined, index: number): string | undefined { return text?.[index]; }\n",
  },
  {
    name: "computed destructuring key on Record<string, number>",
    source:
      "export function read(map: Record<string, number>, key: string): number { const { [key]: value } = map; return value ?? 0; }\n",
  },
];

const assertCompleteDead = (result) => {
  assert.equal(result.assertion, "confirmed-no-static-references");
  assert.equal(result.status, "complete");
  assert.deepEqual(result.omissions, []);
  assert.equal(result.data.closed_world_eligible, true);
};

const assertDynamicMemberPartial = (result) => {
  assert.equal(result.assertion, "no-confirmed-use");
  assert.equal(result.status, "partial");
  assert.deepEqual(result.omissions, [{ reason_code: "dynamic-member-access", count: 1 }]);
  assert.equal(result.data.closed_world_eligible, false);
};

for (const { name, source } of SAFE_RECEIVER_CASES) {
  test(`does not poison unrelated class members for ${name}`, () => {
    const [result] = analyzeProject(
      {
        "src/foo.ts": FOO_SOURCE,
        "src/access.ts": source,
        "src/entry.ts": 'import { Foo } from "./foo";\nconsole.log(new Foo().live());\n',
      },
      [memberQuery(0, "src/foo.ts", "Foo", "deadMethod", 3)],
    );
    assertCompleteDead(result);
  });
}

test("scopes nullable and multi-class union computed access to the union member classes", () => {
  const results = analyzeProject(
    {
      "src/classes.ts": [
        "export class TargetA {",
        "  deadA(): number { return 1; }",
        "}",
        "export class TargetB {",
        "  deadB(): number { return 2; }",
        "}",
        "export class Unrelated {",
        "  deadOther(): number { return 3; }",
        "}",
        "type TargetUnion = TargetA | TargetB | undefined;",
        "export function invokeA(target: TargetA | undefined, key: keyof TargetA) {",
        "  return target?.[key];",
        "}",
        "export function invokeUnion(target: TargetUnion, key: keyof TargetA & keyof TargetB) {",
        "  return target?.[key];",
        "}",
        "",
      ].join("\n"),
    },
    [
      memberQuery(0, "src/classes.ts", "TargetA", "deadA", 2),
      memberQuery(1, "src/classes.ts", "TargetB", "deadB", 5),
      memberQuery(2, "src/classes.ts", "Unrelated", "deadOther", 8),
    ],
  );
  assertDynamicMemberPartial(results[0]);
  assertDynamicMemberPartial(results[1]);
  assertCompleteDead(results[2]);
});

test("marks structural class matches on nullable object and mapped views", () => {
  const results = analyzeProject(
    {
      "src/views.ts": [
        "export class StructuralBox {",
        "  live(): number { return 7; }",
        "}",
        "export class MappedBox {",
        "  run(): number { return 8; }",
        "}",
        "export class Unrelated {",
        "  deadOther(): number { return 9; }",
        "}",
        "type View = { live(): number };",
        "export function invokeView(target: View | undefined, key: keyof View) {",
        "  return target?.[key]();",
        "}",
        "export function invokeMapped(target: Partial<MappedBox> | undefined, key: keyof MappedBox) {",
        "  return target?.[key]?.();",
        "}",
        "",
      ].join("\n"),
    },
    [
      memberQuery(0, "src/views.ts", "StructuralBox", "live", 2),
      memberQuery(1, "src/views.ts", "MappedBox", "run", 5),
      memberQuery(2, "src/views.ts", "Unrelated", "deadOther", 8),
    ],
  );
  assertDynamicMemberPartial(results[0]);
  assertDynamicMemberPartial(results[1]);
  assertCompleteDead(results[2]);
});

test("does not mark class properties that share a name with Array members on nullable array access", () => {
  const [result] = analyzeProject(
    {
      "src/box.ts": [
        "export class WithLength {",
        "  length = 1;",
        "}",
        "export function read<T>(items: readonly T[] | undefined, index: number): T | undefined {",
        "  return items?.[index];",
        "}",
        "",
      ].join("\n"),
    },
    [memberQuery(0, "src/box.ts", "WithLength", "length", 2, "class_property")],
  );
  assertCompleteDead(result);
});

test("marks classes with compatible index signatures while keeping unrelated classes complete", () => {
  const results = analyzeProject(
    {
      "src/classes.ts": [
        "export class IndexedNumbers {",
        "  [key: string]: number;",
        "  secret = 1;",
        "}",
        "export class IndexedFunctions {",
        "  [key: string]: () => number;",
        "  secret() { return 1; }",
        "}",
        "export class Plain {",
        "  deadMethod(): number { return 2; }",
        "}",
        "export function read(map: Record<string, number>, key: string): number {",
        "  return map[key] ?? 0;",
        "}",
        "",
      ].join("\n"),
    },
    [
      memberQuery(0, "src/classes.ts", "IndexedNumbers", "secret", 3, "class_property"),
      memberQuery(1, "src/classes.ts", "IndexedFunctions", "secret", 7, "class_method"),
      memberQuery(2, "src/classes.ts", "Plain", "deadMethod", 10, "class_method"),
    ],
  );
  assertDynamicMemberPartial(results[0]);
  assertCompleteDead(results[1]);
  assertCompleteDead(results[2]);
});

test("marks inherited members of indexed subclasses and generic indexed classes", () => {
  const results = analyzeProject(
    {
      "src/indexed.ts": [
        "export class Base {",
        "  live(): number { return 7; }",
        "}",
        "export class IndexedSub extends Base {",
        "  [key: string]: unknown;",
        "}",
        "export class GenericIndexed<T> {",
        "  [key: string]: T;",
        "  entry!: T;",
        "}",
        "export class NumericIndexed {",
        "  [key: string]: number;",
        "  value = 1;",
        "}",
        "export class Plain {",
        "  deadMethod(): number { return 2; }",
        "}",
        "export function readUnknown(map: Record<string, unknown>, key: string): unknown {",
        "  return map[key];",
        "}",
        "export function readGeneric<T>(map: Record<string, T>, key: string): T | undefined {",
        "  return map[key];",
        "}",
        "export function readNumber(map: Record<string, number>, key: string): number {",
        "  return map[key] ?? 0;",
        "}",
        "",
      ].join("\n"),
    },
    [
      memberQuery(0, "src/indexed.ts", "Base", "live", 2, "class_method"),
      memberQuery(1, "src/indexed.ts", "GenericIndexed", "entry", 9, "class_property"),
      memberQuery(2, "src/indexed.ts", "NumericIndexed", "value", 13, "class_property"),
      memberQuery(3, "src/indexed.ts", "Plain", "deadMethod", 16, "class_method"),
    ],
  );
  assertDynamicMemberPartial(results[0]);
  assertDynamicMemberPartial(results[1]);
  assertDynamicMemberPartial(results[2]);
  assertCompleteDead(results[3]);
});

test("does not mark non-numeric methods on an indexed class for Record<number, string> lookup", () => {
  const [result] = analyzeProject(
    {
      "src/numeric.ts": [
        "export class NumericBox {",
        "  [key: number]: string;",
        "  live(): number { return 7; }",
        "}",
        "export function read(map: Record<number, string>, key: number): string | undefined {",
        "  return map[key];",
        "}",
        "",
      ].join("\n"),
    },
    [memberQuery(0, "src/numeric.ts", "NumericBox", "live", 3, "class_method")],
  );
  assertCompleteDead(result);
});

const UNTYPED_RECEIVER_CASES = [
  {
    name: "any receiver",
    source: "export function read(value: any, key: string): unknown { return value[key]; }\n",
  },
  {
    name: "Record<string, any> receiver",
    source:
      "export function read(value: Record<string, any>, key: string): unknown { return value[key]; }\n",
  },
  {
    name: "nullable object with named property and string-to-any index signature",
    source:
      "export function read(value: { tag: number; [k: string]: any } | null, key: string): unknown { return value?.[key]; }\n",
  },
  {
    name: "object receiver",
    source:
      "export function read(value: object, key: string): unknown { return (value as object)[key as keyof object]; }\n",
  },
  {
    name: "empty object type receiver",
    source: "export function read(value: {}, key: keyof {}): unknown { return value[key]; }\n",
  },
  {
    name: "unconstrained generic receiver",
    source: "export function read<T>(value: T, key: keyof T): T[keyof T] { return value[key]; }\n",
  },
  {
    name: "generic Record<K, V> receiver",
    source:
      "export function read<K extends string, V>(value: Record<K, V>, key: K): V { return value[key]; }\n",
  },
  {
    name: "union containing object branch",
    source:
      "export function read(value: Record<string, number> | object, key: keyof (Record<string, number> | object)) { return value[key]; }\n",
  },
  {
    name: "unresolved computed assignment destructuring pattern",
    source:
      "export function read(items: readonly Record<string, number>[], key: string) { let value: number; for ({ [key]: value } of items) console.log(value); }\n",
  },
];

for (const { name, source } of UNTYPED_RECEIVER_CASES) {
  test(`keeps project-wide dynamic-member-access uncertainty for ${name}`, () => {
    const [result] = analyzeProject(
      {
        "src/foo.ts": FOO_SOURCE,
        "src/access.ts": source,
        "src/entry.ts": 'import { Foo } from "./foo";\nconsole.log(new Foo().live());\n',
      },
      [memberQuery(0, "src/foo.ts", "Foo", "deadMethod", 3)],
    );
    assertDynamicMemberPartial(result);
  });
}
