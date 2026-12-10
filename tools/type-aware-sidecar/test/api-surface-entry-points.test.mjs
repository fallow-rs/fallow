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
