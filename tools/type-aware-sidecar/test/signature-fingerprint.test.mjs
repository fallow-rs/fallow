import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

// The fingerprint of each export of `src/index.ts`, keyed by its name.
const fingerprints = (source) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-"));
  try {
    mkdirSync(path.join(root, "src"));
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    writeFileSync(path.join(root, "src/index.ts"), source);
    const response = JSON.parse(
      execFileSync(executable, {
        cwd: sidecarRoot,
        encoding: "utf8",
        input: JSON.stringify({
          protocol_version: WIRE_PROTOCOL_VERSION,
          operation: ANALYSIS_OPERATION,
          root,
          projects: ["tsconfig.json"],
          evidence_limit: 40,
          queries: [
            {
              id: 1,
              operation: "api-surface",
              entry_points: ["src/index.ts"],
              include_cycles: false,
              private_leak_candidates: [],
            },
          ],
        }),
      }),
    );
    const [result] = response.results;
    assert.equal(result.status, "complete");
    return Object.fromEntries(
      result.data.entries.map((entry) => [
        entry.exposed.exported_name,
        entry.signature_fingerprint,
      ]),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const BASE = [
  'export type Status = "a" | "b";',
  "export type Handler<T = unknown> = (event: T) => void;",
  "export interface Box { value: string }",
  "export enum Mode { Fast = 1 }",
  "export class Store { read(): number { return 1; } count: number = 0; }",
  "interface Config { a: 1 }",
  "export type Key = keyof Config;",
  "",
].join("\n");

test("a comment, whitespace or body edit keeps the type fingerprints", () => {
  const edited = [
    "export type Status =",
    "  // the first state",
    '  | "a"',
    '  | "b"; /* end */',
    "export type Handler<T = unknown> = (event: T) => void;",
    "export interface Box {",
    "  /** The stored value. */",
    "  value: string;",
    "}",
    "export enum Mode { Fast = 1, }",
    "export class Store { read(): number { return 2; } count: number = 5; }",
    "interface Config { a: 1 }",
    "export type Key = keyof Config;",
    "",
  ].join("\n");

  assert.deepEqual(fingerprints(edited), fingerprints(BASE));
});

test("a change of a type declaration moves its fingerprint", () => {
  const before = fingerprints(BASE);
  const after = fingerprints(
    [
      'export type Status = "a" | "b" | "c";',
      "export type Handler<T = unknown> = (event: T) => void | Promise<void>;",
      "export interface Box { value: string; size: number }",
      "export enum Mode { Fast = 2 }",
      "export class Store { read(): string { return ''; } count: number = 0; }",
      "interface Config { a: 1; b: 2 }",
      "export type Key = keyof Config;",
      "",
    ].join("\n"),
  );

  for (const name of ["Status", "Handler", "Box", "Mode", "Store", "Key"]) {
    assert.notEqual(after[name], before[name], `${name} changed its declaration`);
  }
});

test("a change past the default print length moves a value fingerprint", () => {
  const wideValue = (last) => {
    const properties = Array.from({ length: 80 }, (_, index) => `p${index}: ${index}`);
    return `export const wide = { ${properties.join(", ")}, last: ${last} };\n`;
  };

  assert.notEqual(
    fingerprints(wideValue('"x" as string')).wide,
    fingerprints(wideValue("1 as number")).wide,
  );
});

test("a whitespace change inside a string literal type moves the fingerprint", () => {
  const before = fingerprints(
    'export type Spaced = "a  b";\nexport const label = "x  y" as const;\n',
  );
  const after = fingerprints('export type Spaced = "a b";\nexport const label = "x y" as const;\n');

  assert.notEqual(after.Spaced, before.Spaced);
  assert.notEqual(after.label, before.label);
});

test("an unannotated class member takes its fingerprint from the inferred type", () => {
  const store = (method, count) =>
    fingerprints(`export class Store { read() { return ${method}; } count = ${count}; }\n`).Store;

  assert.notEqual(store("1", "1"), store('"x"', "1"), "the inferred return type changed");
  assert.equal(store("1", "1"), store("2", "2"), "the inferred types stay number");
  assert.notEqual(store("1", "1"), store("1", '"x"'), "the inferred property type changed");
});

test("a whitespace change inside a nested template literal type moves the fingerprint", () => {
  const source = (literal) =>
    [
      `export type Tag<T> = \`x\${T extends \`${literal}\${string}\` ? "yes" : "no"}\`;`,
      `export declare function tag<T>(value: T): \`x\${T extends \`${literal}\${string}\` ? "yes" : "no"}\`;`,
      "",
    ].join("\n");
  const before = fingerprints(source("a  b"));
  const after = fingerprints(source("a b"));

  assert.notEqual(after.Tag, before.Tag);
  assert.notEqual(after.tag, before.tag);
});

test("a property type inferred from a constructor assignment moves the fingerprint", () => {
  const store = (value) =>
    fingerprints(`export class Store { count; constructor() { this.count = ${value}; } }\n`).Store;

  assert.notEqual(store("1"), store('"x"'));
});

test("an assignment that moves into a property initializer keeps the fingerprint", () => {
  const store = (source) => fingerprints(source).Store;

  assert.equal(
    store("export class Store { count: number = 1; constructor() {} }\n"),
    store("export class Store { count: number; constructor() { this.count = 1; } }\n"),
    "an annotated property",
  );
  assert.equal(
    store("export class Store { count = 1; constructor() {} }\n"),
    store("export class Store { count; constructor() { this.count = 1; } }\n"),
    "an unannotated property",
  );
});

const writeFiles = (dir, files) => {
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    writeFileSync(path.join(dir, name), text);
  }
};

// The fingerprints of `src/index.ts` at `root`, for a request with `env`.
const fingerprintsAt = (root, env) => {
  const response = JSON.parse(
    execFileSync(executable, {
      cwd: sidecarRoot,
      encoding: "utf8",
      env: { ...process.env, ...env },
      input: JSON.stringify({
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: ANALYSIS_OPERATION,
        root,
        projects: ["tsconfig.json"],
        evidence_limit: 40,
        queries: [
          {
            id: 1,
            operation: "api-surface",
            entry_points: ["src/index.ts"],
            include_cycles: false,
            private_leak_candidates: [],
          },
        ],
      }),
    }),
  );
  const [result] = response.results;
  assert.equal(result.status, "complete");
  return Object.fromEntries(
    result.data.entries.map((entry) => [entry.exposed.exported_name, entry.signature_fingerprint]),
  );
};

/**
 * The fingerprints of one source in a checkout and in a base snapshot that
 * links the `node_modules` directory of the checkout. The snapshot has a
 * different depth than the checkout. `entryDir` gives the store directory of a
 * package from its name, and `env` gives more variables for both requests.
 */
const checkoutAndSnapshotFingerprints = (entryDir, env = () => ({})) => {
  // fallow gives the companion resolved roots.
  const temp = realpathSync(mkdtempSync(path.join(tmpdir(), "fallow-type-aware-")));
  try {
    const checkout = path.join(temp, "checkout");
    const snapshot = path.join(temp, "cache", "base", "snapshot");
    const sources = {
      "tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src/**/*.ts"],
      }),
      "src/index.ts": [
        'import { parse as _parse } from "lib";',
        "export const parse: typeof _parse = _parse;",
        "export const parsed = _parse();",
        "",
      ].join("\n"),
    };
    writeFiles(checkout, sources);
    writeFiles(snapshot, sources);
    // `lib` returns a type of `types`, which the source does not import, so
    // the checker prints it with its module path.
    const types = path.join(temp, entryDir("types"), "node_modules");
    const lib = path.join(temp, entryDir("lib"), "node_modules");
    writeFiles(path.join(types, "types"), {
      "package.json": '{"name":"types","version":"1.0.0","types":"types.d.ts"}',
      "types.d.ts": "export interface Program { body: string[] }\n",
    });
    writeFiles(path.join(lib, "lib"), {
      "package.json": '{"name":"lib","version":"1.0.0","types":"index.d.ts"}',
      "index.d.ts":
        'import type { Program } from "types";\nexport declare function parse(): Program;\n',
    });
    symlinkSync(path.join(types, "types"), path.join(lib, "types"));
    mkdirSync(path.join(checkout, "node_modules"), { recursive: true });
    symlinkSync(path.join(lib, "lib"), path.join(checkout, "node_modules", "lib"));
    symlinkSync(path.join(checkout, "node_modules"), path.join(snapshot, "node_modules"));

    const head = fingerprintsAt(checkout, {
      ...env(temp),
      FALLOW_TYPE_AWARE_SCOPE_ROOT: checkout,
    });
    const base = fingerprintsAt(snapshot, {
      ...env(temp),
      FALLOW_TYPE_AWARE_SCOPE_ROOT: snapshot,
      FALLOW_TYPE_AWARE_BASE_SNAPSHOT: JSON.stringify({
        links: [[path.join(snapshot, "node_modules"), path.join(checkout, "node_modules")]],
        tree: [snapshot, checkout],
      }),
    });
    assert.ok(head.parse);
    assert.ok(head.parsed);
    return { head, base };
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
};

test("a base snapshot that links the node_modules of the checkout keeps the fingerprints", () => {
  const { head, base } = checkoutAndSnapshotFingerprints(
    (name) => `checkout/node_modules/.pnpm/${name}@1.0.0`,
  );
  assert.deepEqual(base, head);
});

test("a base snapshot keeps the fingerprints of types in a global package store", () => {
  const { head, base } = checkoutAndSnapshotFingerprints(
    (name) => `store/v11/links/@/${name}/1.0.0/${"0a".repeat(32)}`,
    (temp) => ({ FALLOW_TYPE_AWARE_PACKAGE_STORE: path.join(temp, "store/v11/links") }),
  );
  assert.deepEqual(base, head);
});
