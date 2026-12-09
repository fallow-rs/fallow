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

const EXPORT_COUNT = 45;

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const semanticRequest = (root, queries) => ({
  protocol_version: WIRE_PROTOCOL_VERSION,
  operation: ANALYSIS_OPERATION,
  root,
  projects: ["tsconfig.json"],
  evidence_limit: 40,
  queries,
});

const runSidecar = (body) =>
  JSON.parse(
    execFileSync(executable, {
      cwd: sidecarRoot,
      input: JSON.stringify(body),
      encoding: "utf8",
    }),
  );

// One entry point with more exports than the request evidence limit.
const writeWideApiProject = (root) => {
  write(
    root,
    "tsconfig.json",
    JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
  );
  const lines = [];
  for (let index = 0; index < EXPORT_COUNT; index += 1) {
    lines.push(`export const value${index} = (input: string): string => input;`);
  }
  write(root, "src/index.ts", `${lines.join("\n")}\n`);
};

const apiSurfaceQuery = (extra = {}) => ({
  id: 7,
  operation: "api-surface",
  entry_points: ["src/index.ts"],
  include_cycles: false,
  private_leak_candidates: [],
  ...extra,
});

const withProject = (run) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-"));
  try {
    writeWideApiProject(root);
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test("api-surface without a query limit keeps the request limit", () => {
  withProject((root) => {
    const result = runSidecar(semanticRequest(root, [apiSurfaceQuery()])).results[0];
    assert.equal(result.data.total_entry_count, EXPORT_COUNT);
    assert.equal(result.data.entries.length, 40);
    assert.equal(result.status, "partial");
    assert.equal(result.reason_code, "evidence-limit");
  });
});

test("api-surface query evidence_limit returns every entry with its fingerprint", () => {
  withProject((root) => {
    const result = runSidecar(semanticRequest(root, [apiSurfaceQuery({ evidence_limit: 10_000 })]))
      .results[0];
    assert.equal(result.status, "complete");
    assert.equal(result.truncated, false);
    assert.deepEqual(result.omissions, []);
    assert.equal(result.data.entries.length, EXPORT_COUNT);
    assert.equal(result.data.total_entry_count, EXPORT_COUNT);
    assert.ok(
      result.data.entries.every((entry) => entry.signature_fingerprint.startsWith("sha256:")),
    );
  });
});

test("api-surface query evidence_limit rejects values outside its bound", () => {
  for (const evidenceLimit of [0, 10_001, 1.5, "100"]) {
    assert.throws(
      () =>
        parseRequest(semanticRequest("/", [apiSurfaceQuery({ evidence_limit: evidenceLimit })])),
      /evidence_limit/u,
    );
  }
});
