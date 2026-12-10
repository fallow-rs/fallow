import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { parseRequest } from "../src/protocol.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const tsconfig = (compilerOptions = {}) =>
  JSON.stringify({
    compilerOptions: { strict: true, ...compilerOptions },
    include: ["src/**/*.ts"],
  });

const runSidecar = (body) =>
  JSON.parse(
    execFileSync(executable, {
      cwd: sidecarRoot,
      input: JSON.stringify(body),
      encoding: "utf8",
    }),
  );

const apiSurface = (root, projects, entryPoints, extra = {}) =>
  runSidecar({
    protocol_version: WIRE_PROTOCOL_VERSION,
    operation: ANALYSIS_OPERATION,
    root,
    projects,
    evidence_limit: 40,
    queries: [
      {
        id: 0,
        operation: "api-surface",
        entry_points: entryPoints,
        include_cycles: false,
        private_leak_candidates: [],
        evidence_limit: 10_000,
        ...extra,
      },
    ],
  }).results[0];

const withRoot = (files, run) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-"));
  try {
    for (const [relativePath, contents] of Object.entries(files))
      write(root, relativePath, contents);
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

// The inferred type of `createClient` depends on `strictNullChecks`, so a
// project with other options gives another fingerprint.
const CORE = {
  "packages/core/tsconfig.json": tsconfig(),
  "packages/core/src/index.ts": "export const createClient = (name?: string) => name;\n",
};

const exportedNames = (result, index) =>
  result.data.entries
    .filter((entry) => entry.entry_point_indexes.includes(index))
    .map((entry) => entry.exposed.exported_name)
    .toSorted();

test("an entry point of a ready project is complete with that project as owner", () => {
  withRoot(CORE, (root) => {
    const result = apiSurface(
      root,
      ["packages/core/tsconfig.json"],
      ["packages/core/src/index.ts"],
    );
    assert.deepEqual(result.data.entry_points, [
      {
        path: "packages/core/src/index.ts",
        status: "complete",
        reason_code: null,
        projects: ["packages/core/tsconfig.json"],
        entry_count: 1,
      },
    ]);
    assert.deepEqual(exportedNames(result, 0), ["createClient"]);
  });
});

test("an entry point in no project is unavailable with unknown-entry-point", () => {
  withRoot(
    { ...CORE, "packages/tool/src/main.ts": "export const run = (): void => {};\n" },
    (root) => {
      const result = apiSurface(
        root,
        ["packages/core/tsconfig.json"],
        ["packages/core/src/index.ts", "packages/tool/src/main.ts"],
      );
      assert.equal(result.status, "partial");
      assert.deepEqual(result.data.entry_points[1], {
        path: "packages/tool/src/main.ts",
        status: "unavailable",
        reason_code: "unknown-entry-point",
        projects: [],
        entry_count: 0,
      });
      assert.equal(result.data.entry_points[0].status, "complete");
    },
  );
});

test("an entry point of a project with diagnostics is unavailable, a ready one stays complete", () => {
  withRoot(
    {
      ...CORE,
      "packages/forms/tsconfig.json": tsconfig(),
      "packages/forms/src/index.ts": "export const form = ;\n",
    },
    (root) => {
      const result = apiSurface(
        root,
        ["packages/core/tsconfig.json", "packages/forms/tsconfig.json"],
        ["packages/forms/src/index.ts", "packages/core/src/index.ts"],
      );
      assert.deepEqual(
        result.data.entry_points.map(({ path: entryPath, status, reason_code, projects }) => ({
          entryPath,
          status,
          reason_code,
          projects,
        })),
        [
          {
            entryPath: "packages/forms/src/index.ts",
            status: "unavailable",
            reason_code: "blocking-diagnostics",
            projects: ["packages/forms/tsconfig.json"],
          },
          {
            entryPath: "packages/core/src/index.ts",
            status: "complete",
            reason_code: null,
            projects: ["packages/core/tsconfig.json"],
          },
        ],
      );
      assert.deepEqual(exportedNames(result, 1), ["createClient"]);
    },
  );
});

test("a consumer project that imports the entry point is no owner", () => {
  withRoot(
    {
      ...CORE,
      // A consumer with diagnostics.
      "apps/broken/tsconfig.json": tsconfig(),
      "apps/broken/src/main.ts":
        'import { createClient } from "../../../packages/core/src/index";\nexport const app = createClient(;\n',
      // A ready consumer whose options give another fingerprint.
      "apps/loose/tsconfig.json": tsconfig({ strict: false }),
      "apps/loose/src/main.ts":
        'import { createClient } from "../../../packages/core/src/index";\nexport const app = createClient("x");\n',
    },
    (root) => {
      const result = apiSurface(
        root,
        ["packages/core/tsconfig.json", "apps/broken/tsconfig.json", "apps/loose/tsconfig.json"],
        ["packages/core/src/index.ts"],
      );
      assert.deepEqual(result.data.entry_points[0], {
        path: "packages/core/src/index.ts",
        status: "complete",
        reason_code: null,
        projects: ["packages/core/tsconfig.json"],
        entry_count: 1,
      });
      assert.equal(result.data.entries.length, 1);
      assert.equal(result.data.total_entry_count, 1);
    },
  );
});

test("a file that no tsconfig names is owned by the ready project that loads it", () => {
  withRoot(
    {
      "packages/lib/src/index.ts": "export const helper = (value: number): number => value;\n",
      "apps/web/tsconfig.json": tsconfig(),
      "apps/web/src/main.ts":
        'import { helper } from "../../../packages/lib/src/index";\nexport const value = helper(1);\n',
    },
    (root) => {
      const result = apiSurface(root, ["apps/web/tsconfig.json"], ["packages/lib/src/index.ts"]);
      assert.deepEqual(result.data.entry_points, [
        {
          path: "packages/lib/src/index.ts",
          status: "complete",
          reason_code: null,
          projects: ["apps/web/tsconfig.json"],
          entry_count: 1,
        },
      ]);
      assert.deepEqual(exportedNames(result, 0), ["helper"]);
    },
  );
});

test("one declaration that two entry points export carries both indexes", () => {
  withRoot(
    {
      "packages/core/tsconfig.json": tsconfig(),
      "packages/core/src/client.ts": "export const createClient = (): number => 1;\n",
      "packages/core/src/index.ts": 'export { createClient } from "./client";\n',
      "packages/core/src/extra.ts":
        'export { createClient } from "./client";\nexport const extra = 1;\n',
    },
    (root) => {
      const result = apiSurface(
        root,
        ["packages/core/tsconfig.json"],
        ["packages/core/src/index.ts", "packages/core/src/extra.ts"],
      );
      const shared = result.data.entries.filter(
        (entry) => entry.exposed.exported_name === "createClient",
      );
      assert.equal(shared.length, 1);
      assert.deepEqual(shared[0].entry_point_indexes, [0, 1]);
      assert.deepEqual(
        result.data.entry_points.map((entryPoint) => entryPoint.entry_count),
        [1, 2],
      );
    },
  );
});

test("entry_count holds the count before the evidence limit", () => {
  const lines = Array.from(
    { length: 5 },
    (_, index) => `export const value${index} = (input: string): string => input;`,
  );
  withRoot(
    {
      "packages/core/tsconfig.json": tsconfig(),
      "packages/core/src/index.ts": `${lines.join("\n")}\n`,
    },
    (root) => {
      const result = apiSurface(
        root,
        ["packages/core/tsconfig.json"],
        ["packages/core/src/index.ts"],
        {
          evidence_limit: 2,
        },
      );
      assert.equal(result.truncated, true);
      assert.equal(result.data.entries.length, 2);
      assert.equal(result.data.entry_points[0].entry_count, 5);
    },
  );
});

test("a request of protocol version 15 is refused", () => {
  assert.throws(
    () =>
      parseRequest({
        protocol_version: 15,
        operation: ANALYSIS_OPERATION,
        root: "/",
        projects: [],
        evidence_limit: 40,
        queries: [],
      }),
    /unsupported protocol_version 15/u,
  );
});

test("discovery makes the entries of an entry point in the project that owns it", () => {
  withRoot(
    {
      "package.json": JSON.stringify({ name: "app", exports: "./src/main.ts" }),
      "tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src/**/*.ts", "lib/src/**/*.ts"],
      }),
      "src/main.ts": "export const main = 1;\n",
      "lib/package.json": JSON.stringify({ name: "lib", exports: "./src/index.ts" }),
      "lib/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        files: ["probe.ts"],
      }),
      "lib/probe.ts": 'import { helper } from "./src/index";\nexport const probe = helper;\n',
      "lib/src/index.ts": "export const helper = (value: number): number => value;\n",
    },
    (root) => {
      const result = apiSurface(root, ["tsconfig.json", "lib/tsconfig.json"], []);
      const index = result.data.entry_points.findIndex(
        (entryPoint) => entryPoint.path === "lib/src/index.ts",
      );
      assert.notEqual(index, -1);
      assert.deepEqual(result.data.entry_points[index], {
        path: "lib/src/index.ts",
        status: "complete",
        reason_code: null,
        projects: ["tsconfig.json"],
        entry_count: 1,
      });
      assert.deepEqual(exportedNames(result, index), ["helper"]);
    },
  );
});

test("an unavailable result still reports each entry point", () => {
  withRoot({ "tsconfig.json": tsconfig(), "src/index.ts": "export const broken = ;\n" }, (root) => {
    const result = apiSurface(root, ["tsconfig.json"], ["src/index.ts", "src/missing.ts"]);
    assert.equal(result.status, "unavailable");
    assert.deepEqual(result.data.entry_points, [
      {
        path: "src/index.ts",
        status: "unavailable",
        reason_code: "blocking-diagnostics",
        projects: ["tsconfig.json"],
        entry_count: 0,
      },
      {
        path: "src/missing.ts",
        status: "unavailable",
        reason_code: "unknown-entry-point",
        projects: [],
        entry_count: 0,
      },
    ]);
  });
});

test("a request without a project still reports each entry point", () => {
  withRoot({ "src/index.ts": "export const value = 1;\n" }, (root) => {
    const result = apiSurface(root, [], ["src/index.ts"]);
    assert.equal(result.status, "unavailable");
    assert.deepEqual(result.data.entry_points, [
      {
        path: "src/index.ts",
        status: "unavailable",
        reason_code: "unknown-entry-point",
        projects: [],
        entry_count: 0,
      },
    ]);
  });
});

test("a config that names a declaration file or a missing file is its owner", () => {
  withRoot(
    {
      ...CORE,
      "packages/types/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        files: ["api.d.ts"],
      }),
      "packages/types/api.d.ts": "export declare const api: number;\n",
      "packages/gone/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        files: ["src/gone.ts"],
      }),
    },
    (root) => {
      const result = apiSurface(
        root,
        [
          "packages/core/tsconfig.json",
          "packages/types/tsconfig.json",
          "packages/gone/tsconfig.json",
        ],
        ["packages/types/api.d.ts", "packages/gone/src/gone.ts", "packages/core/src/index.ts"],
      );
      assert.deepEqual(
        result.data.entry_points.map(({ status, reason_code, projects }) => ({
          status,
          reason_code,
          projects,
        })),
        [
          {
            status: "unavailable",
            reason_code: "unknown-entry-point",
            projects: ["packages/types/tsconfig.json"],
          },
          {
            status: "unavailable",
            reason_code: "blocking-diagnostics",
            projects: ["packages/gone/tsconfig.json"],
          },
          { status: "complete", reason_code: null, projects: ["packages/core/tsconfig.json"] },
        ],
      );
    },
  );
});

test("a project that loads a declaration file through an import is its owner", () => {
  withRoot(
    {
      "tsconfig.json": JSON.stringify({ compilerOptions: { strict: true }, files: ["main.ts"] }),
      "main.ts": 'import { api } from "./api";\nexport const value = api;\n',
      "api.d.ts": "export declare const api: number;\n",
    },
    (root) => {
      const result = apiSurface(root, ["tsconfig.json"], ["./api.d.ts", "./main.ts"]);
      assert.deepEqual(result.data.entry_points, [
        {
          path: "api.d.ts",
          status: "unavailable",
          reason_code: "unknown-entry-point",
          projects: ["tsconfig.json"],
          entry_count: 0,
        },
        {
          path: "main.ts",
          status: "complete",
          reason_code: null,
          projects: ["tsconfig.json"],
          entry_count: 1,
        },
      ]);
    },
  );
});
