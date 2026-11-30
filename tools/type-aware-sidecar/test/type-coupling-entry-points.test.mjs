import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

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

const runTypeCoupling = (root) =>
  JSON.parse(
    execFileSync(executable, {
      cwd: sidecarRoot,
      input: JSON.stringify({
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: ANALYSIS_OPERATION,
        root,
        projects: ["tsconfig.json"],
        evidence_limit: 40,
        queries: [{ id: 0, operation: "type-coupling", entry_points: [], include_cycles: true }],
      }),
      encoding: "utf8",
    }),
  ).results[0];

// An application package: two source files with a cross-file signature type,
// and a package.json with no field that selects a public API entry point.
const withApplication = (packageJson, run) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-"));
  try {
    write(root, "package.json", JSON.stringify(packageJson));
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/model.ts", "export interface Model { id: string }\n");
    write(
      root,
      "src/main.ts",
      'import type { Model } from "./model";\nexport function label(model: Model): string { return model.id; }\n',
    );
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test("type-coupling with no resolved API entry point is partial, not complete", () => {
  withApplication({ name: "app", private: true, type: "module" }, (root) => {
    const result = runTypeCoupling(root);
    assert.equal(result.assertion, "no-coupling-found");
    assert.equal(result.status, "partial");
    assert.equal(result.reason_code, "no-api-entry-point");
    assert.deepEqual(result.omissions, [{ reason_code: "no-api-entry-point", count: 1 }]);
    assert.equal(result.data.api_entry_point_count, 0);
    assert.equal(result.data.files_analyzed, 2);
    assert.match(result.actions[0], /TypeScript source file/);
  });
});

test("type-coupling reports the count of resolved API entry points", () => {
  withApplication({ name: "lib", type: "module", exports: "./src/main.ts" }, (root) => {
    const result = runTypeCoupling(root);
    assert.equal(result.assertion, "coupling-found");
    assert.equal(result.status, "complete");
    assert.deepEqual(result.omissions, []);
    assert.equal(result.data.api_entry_point_count, 1);
    assert.equal(result.data.edge_count, 1);
  });
});
