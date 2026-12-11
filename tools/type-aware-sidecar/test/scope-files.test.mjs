import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { createSemanticSession } from "../src/semantic.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

const makeProject = () => mkdtempSync(path.join(tmpdir(), "fallow-scope-files-"));

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const symbolAt = ({ source, marker, file, declarationKind, exportedName, owner }) => {
  const offset = source.indexOf(marker);
  assert.notEqual(offset, -1, `missing marker ${marker} in ${file}`);
  const before = source.slice(0, offset);
  const lines = before.split("\n");
  return {
    path: file,
    namespace: "value",
    declaration_kind: declarationKind,
    exported_name: exportedName,
    local_name: exportedName,
    ...(owner ? { owner } : {}),
    line: lines.length,
    col: Buffer.byteLength(lines.at(-1), "utf8"),
  };
};

const requestFor = (root, queries, scopeFiles = null) => ({
  protocol_version: WIRE_PROTOCOL_VERSION,
  operation: ANALYSIS_OPERATION,
  root,
  projects: ["tsconfig.json"],
  evidence_limit: 40,
  scope_files: scopeFiles,
  queries,
});

const runSidecar = (request) => {
  const result = spawnSync(executable, [], {
    input: `${JSON.stringify(request)}\n`,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
};

test("protocol validates scope_files shape and path confinement", () => {
  const root = makeProject();
  try {
    const base = requestFor(root, []);
    assert.equal(parseRequest(base).scopeFiles, null);

    const omitted = { ...base };
    delete omitted.scope_files;
    assert.equal(parseRequest(omitted).scopeFiles, null);

    const scoped = parseRequest(requestFor(root, [], ["src/lib.ts"]));
    assert.deepEqual(scoped.scopeFiles, [path.resolve(root, "src/lib.ts")]);

    for (const badScope of [
      "src/lib.ts",
      [""],
      [path.resolve(root, "src/lib.ts")],
      ["../outside.ts"],
    ]) {
      assert.throws(() => parseRequest(requestFor(root, [], badScope)));
    }

    // An in-root symlink resolving outside root must be rejected physically.
    const outsideDir = makeProject();
    try {
      write(outsideDir, "escape.ts", "export const x = 1;\n");
      mkdirSync(path.join(root, "src"), { recursive: true });
      symlinkSync(path.join(outsideDir, "escape.ts"), path.join(root, "src/link.ts"));
      assert.throws(
        () => parseRequest(requestFor(root, [], ["src/link.ts"])),
        /must resolve within root/,
      );
    } finally {
      rmSync(outsideDir, { recursive: true, force: true });
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("out-of-scope dynamic import, namespace escape, and JS require demote to edit_blockers", () => {
  const cases = [
    {
      name: "non-literal dynamic import",
      testFile: "src/lib.test.ts",
      testSource:
        "export async function loadFixture(mod: string): Promise<unknown> {\n  return import(mod);\n}\n",
    },
    {
      name: "literal dynamic import",
      testFile: "src/lib.test.ts",
      testSource:
        "export async function loadLib(): Promise<unknown> {\n  return import('./lib.ts');\n}\n",
    },
    {
      name: "namespace escape",
      testFile: "src/lib.test.ts",
      testSource:
        "import * as ns from './lib.ts';\nexport function dump(): unknown {\n  return Object.keys(ns);\n}\n",
    },
    {
      name: "JavaScript require escape",
      testFile: "src/lib.test.js",
      testSource: "module.exports = require('./lib.ts');\n",
      allowJs: true,
    },
  ];

  for (const item of cases) {
    const root = makeProject();
    try {
      const libSource = "export const prodLive = 1;\nexport const prodDead = 2;\n";
      const entrySource = "import { prodLive } from './lib.ts';\nconsole.log(prodLive);\n";
      write(
        root,
        "tsconfig.json",
        JSON.stringify({
          compilerOptions: {
            target: "ES2022",
            module: "ESNext",
            moduleResolution: "bundler",
            strict: true,
            allowImportingTsExtensions: true,
            allowJs: Boolean(item.allowJs),
            noEmit: true,
          },
          include: ["src/**/*"],
        }),
      );
      write(root, "src/lib.ts", libSource);
      write(root, "src/entry.ts", entrySource);
      write(root, item.testFile, item.testSource);

      const query = {
        id: 0,
        operation: "symbol-use",
        symbol: symbolAt({
          source: libSource,
          marker: "prodDead",
          file: "src/lib.ts",
          declarationKind: "export",
          exportedName: "prodDead",
        }),
        framework_contracts: [],
      };

      const unscoped = runSidecar(requestFor(root, [query], null));
      assert.equal(unscoped.results[0].status, "partial", item.name);
      assert.equal(unscoped.results[0].reason_code, "dynamic-behavior", item.name);
      assert.deepEqual(unscoped.results[0].data.edit_blockers, [], item.name);

      const scoped = runSidecar(requestFor(root, [query], ["src/entry.ts", "src/lib.ts"]));
      assert.equal(scoped.results[0].status, "complete", item.name);
      assert.equal(scoped.results[0].assertion, "confirmed-no-static-references", item.name);
      assert.equal(scoped.results[0].reason_code, null, item.name);
      assert.deepEqual(scoped.results[0].omissions, [], item.name);
      assert.equal(scoped.results[0].data.closed_world_eligible, true, item.name);
      assert.deepEqual(
        scoped.results[0].data.edit_blockers,
        ["out-of-scope-dynamic-behavior"],
        item.name,
      );
      assert.equal(scoped.projects[0].status, "complete", item.name);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("out-of-scope string dispatch, computed access, unresolved shorthand, and virtual dispatch demote to edit_blockers", () => {
  const cases = [
    {
      name: "string-dispatched member access",
      testSource: "export const name = 'deadMethod';\n",
      expectedReason: "dynamic-member-access",
      expectedBlocker: "out-of-scope-dynamic-member-access",
    },
    {
      name: "computed member access on typed receiver",
      testSource:
        "import { Worker } from './worker.ts';\nexport function read(w: Worker, k: keyof Worker): unknown {\n  return w[k];\n}\n",
      expectedReason: "dynamic-member-access",
      expectedBlocker: "out-of-scope-dynamic-member-access",
    },
    {
      name: "computed member access on unknown receiver",
      testSource:
        "export function readUnknown(obj: Record<string, any>, k: string): unknown {\n  return obj[k];\n}\n",
      expectedReason: "dynamic-member-access",
      expectedBlocker: "out-of-scope-dynamic-member-access",
    },
    {
      name: "unresolved shorthand destructuring",
      testSource:
        "export function pick(items: any[]): unknown {\n  let deadMethod: unknown;\n  [{ deadMethod }] = items;\n  return deadMethod;\n}\n",
      expectedReason: "dynamic-member-access",
      expectedBlocker: "out-of-scope-dynamic-member-access",
    },
    {
      name: "virtual dispatch without witness",
      testSource:
        "interface Runner { deadMethod(): void }\nexport function invoke(r: Runner): void {\n  r.deadMethod();\n}\n",
      expectedReason: "virtual-dispatch",
      expectedBlocker: "out-of-scope-virtual-dispatch",
    },
  ];

  for (const item of cases) {
    const root = makeProject();
    try {
      const workerSource = "export class Worker {\n  deadMethod(): void {}\n}\n";
      const entrySource = "import { Worker } from './worker.ts';\nconsole.log(new Worker());\n";
      write(
        root,
        "tsconfig.json",
        JSON.stringify({
          compilerOptions: {
            target: "ES2022",
            module: "ESNext",
            moduleResolution: "bundler",
            strict: true,
            allowImportingTsExtensions: true,
            noEmit: true,
          },
          include: ["src/**/*.ts"],
        }),
      );
      write(root, "src/worker.ts", workerSource);
      write(root, "src/entry.ts", entrySource);
      write(root, "src/worker.test.ts", item.testSource);

      const query = {
        id: 0,
        operation: "symbol-use",
        symbol: symbolAt({
          source: workerSource,
          marker: "deadMethod",
          file: "src/worker.ts",
          declarationKind: "class_method",
          exportedName: "deadMethod",
          owner: "Worker",
        }),
        framework_contracts: [],
      };

      const unscoped = runSidecar(requestFor(root, [query], null));
      assert.equal(unscoped.results[0].status, "partial", item.name);
      assert.equal(unscoped.results[0].reason_code, item.expectedReason, item.name);
      assert.deepEqual(unscoped.results[0].data.edit_blockers, [], item.name);

      const scoped = runSidecar(requestFor(root, [query], ["src/entry.ts", "src/worker.ts"]));
      assert.equal(scoped.results[0].status, "complete", item.name);
      assert.equal(scoped.results[0].assertion, "confirmed-no-static-references", item.name);
      assert.equal(scoped.results[0].reason_code, null, item.name);
      assert.deepEqual(scoped.results[0].omissions, [], item.name);
      assert.deepEqual(scoped.results[0].data.edit_blockers, [item.expectedBlocker], item.name);
      assert.deepEqual(scoped.results[0].projects, ["tsconfig.json"], item.name);
      assert.equal(scoped.projects[0].status, "complete", item.name);
      assert.equal("fix_eligible_count" in scoped.projects[0], false, item.name);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("out-of-scope uncertainty caches never mask a subsequent in-scope file", () => {
  const cases = [
    {
      name: "namespace escape cache isolation",
      file: "src/lib.ts",
      source: "export const prodDead = 2;\n",
      marker: "prodDead",
      declarationKind: "export",
      exportedName: "prodDead",
      testSource:
        "import * as ns from './lib.ts';\nexport function testEscape(): unknown { return Object.keys(ns); }\n",
      prodSource:
        "import * as ns from './lib.ts';\nexport function prodEscape(): unknown { return Object.keys(ns); }\n",
      expectedReason: "dynamic-behavior",
    },
    {
      name: "typed computed member access seenTypes cache isolation",
      file: "src/worker.ts",
      source: "export class Worker {\n  deadMethod(): void {}\n}\n",
      marker: "deadMethod",
      declarationKind: "class_method",
      exportedName: "deadMethod",
      owner: "Worker",
      testSource:
        "import { Worker } from './worker.ts';\nexport function testRead(w: Worker, k: keyof Worker): unknown { return w[k]; }\n",
      prodSource:
        "import { Worker } from './worker.ts';\nexport function prodRead(w: Worker, k: keyof Worker): unknown { return w[k]; }\n",
      expectedReason: "dynamic-member-access",
    },
    {
      name: "unknown computed member access project cache isolation",
      file: "src/worker.ts",
      source: "export class Worker {\n  deadMethod(): void {}\n}\n",
      marker: "deadMethod",
      declarationKind: "class_method",
      exportedName: "deadMethod",
      owner: "Worker",
      testSource:
        "export function testUnknown(obj: Record<string, any>, k: string): unknown { return obj[k]; }\n",
      prodSource:
        "export function prodUnknown(obj: Record<string, any>, k: string): unknown { return obj[k]; }\n",
      expectedReason: "dynamic-member-access",
    },
  ];

  for (const item of cases) {
    const root = makeProject();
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
            allowImportingTsExtensions: true,
            noEmit: true,
          },
          include: ["src/**/*.ts"],
        }),
      );
      // Alphabetically first out-of-scope file runs before `src/z-entry.ts`.
      write(root, "src/a.test.ts", item.testSource);
      write(root, item.file, item.source);
      write(root, "src/z-entry.ts", item.prodSource);

      const response = runSidecar(
        requestFor(
          root,
          [
            {
              id: 0,
              operation: "symbol-use",
              symbol: symbolAt({
                source: item.source,
                marker: item.marker,
                file: item.file,
                declarationKind: item.declarationKind,
                exportedName: item.exportedName,
                owner: item.owner,
              }),
              framework_contracts: [],
            },
          ],
          [item.file, "src/z-entry.ts"],
        ),
      );
      assert.equal(response.results[0].status, "partial", item.name);
      assert.equal(response.results[0].reason_code, item.expectedReason, item.name);
      assert.deepEqual(response.results[0].data.edit_blockers, [], item.name);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("multi-project shared file replays in-scope uncertainties regardless of tsconfig order", () => {
  const root = makeProject();
  try {
    const libSource = "export const prodDead = 2;\n";
    write(
      root,
      "tsconfig.a.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        files: ["src/shared.ts"],
      }),
    );
    write(
      root,
      "tsconfig.b.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        files: ["src/shared.ts", "src/lib.ts", "src/only.test.ts"],
      }),
    );
    write(
      root,
      "src/shared.ts",
      "export async function loadProd(name: string): Promise<unknown> {\n  return import(name);\n}\n",
    );
    write(root, "src/lib.ts", libSource);
    write(
      root,
      "src/only.test.ts",
      "export async function loadTest(name: string): Promise<unknown> {\n  return import(name);\n}\n",
    );

    const query = {
      id: 0,
      operation: "symbol-use",
      symbol: symbolAt({
        source: libSource,
        marker: "prodDead",
        file: "src/lib.ts",
        declarationKind: "export",
        exportedName: "prodDead",
      }),
      framework_contracts: [],
    };
    const scopeFiles = ["src/shared.ts", "src/lib.ts"];

    for (const projects of [
      ["tsconfig.a.json", "tsconfig.b.json"],
      ["tsconfig.b.json", "tsconfig.a.json"],
    ]) {
      const response = runSidecar({
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: ANALYSIS_OPERATION,
        root,
        projects,
        evidence_limit: 40,
        scope_files: scopeFiles,
        queries: [query],
      });
      assert.equal(response.results[0].status, "partial", projects.join(", "));
      assert.equal(response.results[0].reason_code, "dynamic-behavior", projects.join(", "));
      assert.deepEqual(response.results[0].data.edit_blockers, [], projects.join(", "));
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("scoped scan still returns test-only static references for Rust reachability retention", () => {
  const root = makeProject();
  try {
    const libSource = "export const prodLive = 1;\nexport const testUsed = 2;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    write(root, "src/lib.ts", libSource);
    write(root, "src/entry.ts", "import { prodLive } from './lib.ts';\nconsole.log(prodLive);\n");
    write(
      root,
      "src/lib.test.ts",
      "import { testUsed } from './lib.ts';\nconsole.log(testUsed);\n",
    );

    const response = runSidecar(
      requestFor(
        root,
        [
          {
            id: 0,
            operation: "symbol-use",
            symbol: symbolAt({
              source: libSource,
              marker: "testUsed",
              file: "src/lib.ts",
              declarationKind: "export",
              exportedName: "testUsed",
            }),
            framework_contracts: [],
          },
        ],
        ["src/entry.ts", "src/lib.ts"],
      ),
    );
    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[0].evidence[0].path, "src/lib.test.ts");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("persistent session alternates full and production scope_files without cross-run leakage", () => {
  const root = makeProject();
  const session = createSemanticSession(root);
  try {
    const libSource = "export const prodLive = 1;\nexport const prodDead = 2;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    write(root, "src/lib.ts", libSource);
    write(root, "src/entry.ts", "import { prodLive } from './lib.ts';\nconsole.log(prodLive);\n");
    write(
      root,
      "src/lib.test.ts",
      "export async function loadFixture(mod: string): Promise<unknown> {\n  return import(mod);\n}\n",
    );

    const query = {
      id: 0,
      operation: "symbol-use",
      symbol: symbolAt({
        source: libSource,
        marker: "prodDead",
        file: "src/lib.ts",
        declarationKind: "export",
        exportedName: "prodDead",
      }),
      framework_contracts: [],
    };
    const fullRequest = parseRequest(requestFor(root, [query], null));
    const prodRequest = parseRequest(requestFor(root, [query], ["src/entry.ts", "src/lib.ts"]));

    const run1Full = session.analyze(fullRequest, { revision: 1 });
    assert.equal(run1Full.results[0].status, "partial");
    assert.equal(run1Full.results[0].reasonCode, "dynamic-behavior");
    assert.deepEqual(run1Full.results[0].data.edit_blockers, []);

    const run2Prod = session.analyze(prodRequest, { revision: 2 });
    assert.equal(run2Prod.results[0].status, "complete");
    assert.equal(run2Prod.results[0].assertion, "confirmed-no-static-references");
    assert.equal(run2Prod.results[0].reasonCode, null);
    assert.deepEqual(run2Prod.results[0].data.edit_blockers, ["out-of-scope-dynamic-behavior"]);
    assert.equal(run2Prod.projectResults[0].program_reused_from_previous_snapshot, true);

    const run3Full = session.analyze(fullRequest, { revision: 3 });
    assert.equal(run3Full.results[0].status, "partial");
    assert.equal(run3Full.results[0].reasonCode, "dynamic-behavior");
    assert.deepEqual(run3Full.results[0].data.edit_blockers, []);
    assert.equal(run3Full.projectResults[0].program_reused_from_previous_snapshot, true);

    const run4Prod = session.analyze(prodRequest, { revision: 4 });
    assert.equal(run4Prod.results[0].status, "complete");
    assert.equal(run4Prod.results[0].assertion, "confirmed-no-static-references");
    assert.deepEqual(run4Prod.results[0].data.edit_blockers, ["out-of-scope-dynamic-behavior"]);
    assert.equal(run4Prod.projectResults[0].program_reused_from_previous_snapshot, true);
  } finally {
    session.close();
    rmSync(root, { recursive: true, force: true });
  }
});
