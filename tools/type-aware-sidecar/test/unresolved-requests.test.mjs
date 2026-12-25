import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi } from "../src/backend.mjs";
import { projectState } from "../src/project-state.mjs";
import { createReadScope, MAX_CHECKER_READ_BYTES } from "../src/read-scope.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const makeProject = (files) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fallow-unresolved-"));
  for (const [rel, content] of Object.entries(files)) {
    const full = path.join(dir, rel);
    mkdirSync(path.dirname(full), { recursive: true });
    writeFileSync(full, content);
  }
  return dir;
};

test("reports unresolved not-installed package import in project metadata and warnings", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "absent", main: "src/index.ts" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "src/index.ts": 'import type { Foo } from "absent-package";\nexport const x: Foo = null as any;\n',
  });
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "src/index.ts",
            absolutePath: path.join(root, "src/index.ts"),
            name: "x",
            line: 2,
          },
        },
      ],
    });
    assert.equal(response.projectResults.length, 1);
    const [project] = response.projectResults;
    assert.ok(project.unresolved_requests, "expected unresolved_requests on project");
    assert.equal(project.unresolved_requests.count, 1);
    assert.deepEqual(project.unresolved_requests.causes, { "not-installed": 1 });
    assert.deepEqual(project.unresolved_requests.samples, [
      { file: "src/index.ts", specifier: "absent-package", cause: "not-installed" },
    ]);
    assert.ok(
      response.warnings.some((w) => w.includes("absent-package")),
      `expected warning naming absent-package, got: ${JSON.stringify(response.warnings)}`,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("classifies relative not-found, no-declarations, not-built, and ignores side-effect imports", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "causes" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "node_modules/untyped-pkg/package.json": JSON.stringify({ name: "untyped-pkg", main: "index.js" }),
    "node_modules/untyped-pkg/index.js": "module.exports = {};\n",
    "node_modules/unbuilt-pkg/package.json": JSON.stringify({
      name: "unbuilt-pkg",
      types: "dist/index.d.ts",
    }),
    "src/index.ts": [
      'import "side-effect-only";',
      'import { a } from "./missing-local";',
      'import { b } from "untyped-pkg";',
      'import { c } from "unbuilt-pkg";',
      "export const all = [a, b, c];",
    ].join("\n"),
  });
  const api = createApi({ cwd: root });
  try {
    const snapshot = api.updateSnapshot({ openProject: path.join(root, "tsconfig.json") });
    const project = snapshot.getProjects()[0];
    const state = projectState(root, project, "auto", {
      refusedFiles: api.refusedFiles?.() ?? [],
      oversizedFiles: api.oversizedFiles?.() ?? [],
    });
    assert.ok(state.unresolved_requests, "expected unresolved_requests");
    assert.equal(state.unresolved_requests.count, 3);
    assert.deepEqual(state.unresolved_requests.causes, {
      "no-declarations": 1,
      "not-built": 1,
      "not-found": 1,
    });
  } finally {
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("records oversized files above 64 MiB as blocking diagnostics", () => {
  assert.equal(MAX_CHECKER_READ_BYTES, 64 * 1024 * 1024);
  const root = makeProject({
    "package.json": JSON.stringify({ name: "oversized" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "src/index.ts": "export const ok = 1;\n",
  });
  const api = createApi({ cwd: root });
  try {
    const snapshot = api.updateSnapshot({ openProject: path.join(root, "tsconfig.json") });
    const project = snapshot.getProjects()[0];
    const bigDecl = path.join(root, "node_modules/huge-pkg/index.d.ts");
    const state = projectState(root, project, "auto", {
      refusedFiles: [],
      oversizedFiles: [{ file: bigDecl, size: MAX_CHECKER_READ_BYTES + 1 }],
    });
    assert.equal(state.status, "unavailable");
    assert.equal(state.reason_code, "blocking-diagnostics");
    assert.ok(
      state.blocking_diagnostics?.some(
        (d) => d.message.includes("64 MiB") && d.file?.includes("huge-pkg/index.d.ts"),
      ),
      `expected 64 MiB diagnostic, got: ${JSON.stringify(state.blocking_diagnostics)}`,
    );
  } finally {
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});
