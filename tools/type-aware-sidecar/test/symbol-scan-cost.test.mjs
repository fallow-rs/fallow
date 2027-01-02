import assert from "node:assert/strict";
import fs, { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { sync } from "../src/backend.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const COUNTED_CHECKER_METHODS = ["getAliasedSymbol", "getSymbolAtLocation"];

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const createFixture = (referenceCount) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-scan-cost-"));
  write(root, "tsconfig.json", JSON.stringify({ compilerOptions: { strict: true } }));
  write(
    root,
    "src/client.ts",
    ["export class Client {", "  used(): void {}", "  dead(): void {}", "}", ""].join("\n"),
  );
  write(root, "src/helpers.ts", "export const helper = (value: number): number => value;\n");
  write(
    root,
    "src/consumer.ts",
    [
      'import { Client } from "./client";',
      'import { helper as renamed } from "./helpers";',
      "new Client().used();",
      ...Array.from({ length: referenceCount }, (_, index) => `renamed(${index});`),
      "",
    ].join("\n"),
  );
  return root;
};

const memberQuery = (id, member, line) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: "src/client.ts",
    namespace: "value",
    declaration_kind: "class_method",
    exported_name: member,
    local_name: member,
    owner: "Client",
    line,
    col: 2,
  },
  framework_contracts: [],
});

// TypeScript 7.0 defines checker methods as plain methods. TypeScript 7.1 and
// tsrs define them as getters that return the bound method.
const countedDescriptor = (descriptor, count) =>
  descriptor.get
    ? {
        ...descriptor,
        get() {
          const method = descriptor.get.call(this);
          return (...args) => {
            count();
            return method(...args);
          };
        },
      }
    : {
        ...descriptor,
        value(...args) {
          count();
          return descriptor.value.apply(this, args);
        },
      };

const countCalls = (run) => {
  const counts = { realpath: 0 };
  const prototype = sync.Checker.prototype;
  const originals = COUNTED_CHECKER_METHODS.map((method) => [
    method,
    Object.getOwnPropertyDescriptor(prototype, method),
  ]);
  const originalRealpath = fs.realpathSync.native;
  for (const [method, descriptor] of originals) {
    counts[method] = 0;
    Object.defineProperty(
      prototype,
      method,
      countedDescriptor(descriptor, () => {
        counts[method] += 1;
      }),
    );
  }
  fs.realpathSync.native = (...args) => {
    counts.realpath += 1;
    return originalRealpath(...args);
  };
  try {
    return { result: run(), counts };
  } finally {
    for (const [method, descriptor] of originals)
      Object.defineProperty(prototype, method, descriptor);
    fs.realpathSync.native = originalRealpath;
  }
};

const scanFixture = (referenceCount) => {
  const root = createFixture(referenceCount);
  try {
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      evidence_limit: 40,
      queries: [memberQuery(0, "used", 2), memberQuery(1, "dead", 3)],
    });
    return countCalls(() => analyzeSemanticQueries(request));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test("symbol-use scan cost does not grow with unrelated identifier references", () => {
  const few = scanFixture(4);
  const many = scanFixture(64);

  for (const { result } of [few, many]) {
    assert.deepEqual(
      result.results.map(({ queryId, assertion }) => [queryId, assertion]),
      [
        [0, "confirmed-used"],
        [1, "confirmed-no-static-references"],
      ],
    );
  }
  assert.deepEqual(many.counts, few.counts);
});

const createNamespaceFixture = (referenceCount, line) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-scan-cost-"));
  write(root, "tsconfig.json", JSON.stringify({ compilerOptions: { strict: true } }));
  write(
    root,
    "src/values.ts",
    "export const target = 1;\nexport const helper = (value: number): number => value;\n",
  );
  write(root, "src/barrel.ts", 'export * as inner from "./values";\n');
  write(
    root,
    "src/consumer.ts",
    [
      'import * as ns from "./values";',
      'import * as outer from "./barrel";',
      ...Array.from({ length: referenceCount }, (_, index) => line(index)),
      "",
    ].join("\n"),
  );
  return root;
};

const exportQuery = (id, name, line) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: "src/values.ts",
    namespace: "value",
    declaration_kind: "export",
    exported_name: name,
    local_name: name,
    line,
    col: 13,
  },
  framework_contracts: [],
});

const scanNamespaceFixture = (referenceCount, line) => {
  const root = createNamespaceFixture(referenceCount, line);
  try {
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      evidence_limit: 40,
      queries: [exportQuery(0, "target", 1), exportQuery(1, "helper", 2)],
    });
    return countCalls(() => analyzeSemanticQueries(request));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const growth = (line) => {
  const few = scanNamespaceFixture(4, line);
  const many = scanNamespaceFixture(64, line);
  return Object.fromEntries(
    Object.keys(many.counts).map((name) => [name, many.counts[name] - few.counts[name]]),
  );
};

test("namespace escape cost does not grow with namespace references", () => {
  assert.deepEqual(
    growth(() => "console.log(ns, outer.inner, outer);"),
    { realpath: 0, getAliasedSymbol: 0, getSymbolAtLocation: 0 },
  );
});

test("a wrapped or nested namespace read costs as much as a plain member read", () => {
  const plain = growth((index) => `console.log(ns.helper(${index}), ns.helper(${index}));`);
  const wrapped = growth(
    (index) => `console.log((ns as typeof ns).helper(${index}), outer.inner.helper(${index}));`,
  );
  for (const [name, count] of Object.entries(wrapped)) {
    assert.ok(count <= plain[name], `${name}: ${count} > ${plain[name]}`);
  }
});

test("multi-project export scan caches surface declaration lookups per project", () => {
  const scanShared = (referenceCount) => {
    const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-multi-scan-cost-"));
    try {
      const config = JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src/**/*.ts"],
      });
      write(root, "tsconfig.a.json", config);
      write(root, "tsconfig.b.json", config);
      write(root, "src/values.ts", "export const target = 1;\nexport const dead = 2;\n");
      write(
        root,
        "src/consumer.ts",
        [
          'import { target } from "./values";',
          ...Array.from(
            { length: referenceCount },
            (_, index) => `export const v${index} = target;`,
          ),
          "",
        ].join("\n"),
      );
      const request = parseRequest({
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: ANALYSIS_OPERATION,
        root,
        projects: ["tsconfig.a.json", "tsconfig.b.json"],
        evidence_limit: 40,
        queries: [exportQuery(0, "target", 1), exportQuery(1, "dead", 2)],
      });
      return countCalls(() => analyzeSemanticQueries(request));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  };
  const few = scanShared(4);
  const many = scanShared(64);
  assert.deepEqual(
    many.result.results.map(({ queryId, assertion }) => [queryId, assertion]),
    [
      [0, "confirmed-used"],
      [1, "confirmed-no-static-references"],
    ],
  );
  // Batched file scans issue one getSymbolAtLocation per file per project, so
  // adding references to an already-queried export must not trigger per-site
  // getSymbolAtLocation round trips.
  assert.equal(many.counts.getSymbolAtLocation, few.counts.getSymbolAtLocation);
  assert.equal(many.counts.getAliasedSymbol, few.counts.getAliasedSymbol);
});
