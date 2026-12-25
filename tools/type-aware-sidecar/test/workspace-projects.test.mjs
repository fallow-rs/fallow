import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { createSemanticResponse, parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";
import {
  discoverConventionalProjects,
  expandExplicitProjects,
  MAX_EXPLICIT_LEAF_PROJECTS,
} from "../src/workspace-projects.mjs";

const runRequest = (body) =>
  createSemanticResponse({
    ...analyzeSemanticQueries(parseRequest(body)),
    elapsedMs: 0,
  });

const withFixture = (files, run) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "fallow-ws-projects-"));
  try {
    for (const [relativePath, content] of Object.entries(files)) {
      const fullPath = path.join(root, relativePath);
      mkdirSync(path.dirname(fullPath), { recursive: true });
      writeFileSync(fullPath, content);
    }
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const relativeConfigs = (root, paths) =>
  paths.map((item) => path.relative(root, item).split(path.sep).join("/"));

const typeQuery = (id, file, name, line, col) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: file,
    namespace: "type",
    declaration_kind: "type_alias",
    exported_name: name,
    local_name: name,
    line,
    col,
  },
});

const autoRequest = (root, queries, projects = []) => ({
  protocol_version: WIRE_PROTOCOL_VERSION,
  operation: ANALYSIS_OPERATION,
  root,
  projects,
  evidence_limit: 5,
  queries,
});

test("auto mode keeps selected projects stable when a workspace loses its last candidate (#6373)", () => {
  withFixture(
    {
      "package.json": JSON.stringify({
        name: "demo",
        private: true,
        workspaces: ["packages/*"],
      }),
      "packages/a/package.json": JSON.stringify({ name: "a", private: true }),
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/a/src/index.ts": "import { value } from './lib'; console.log(value);\n",
      "packages/a/src/lib.ts": "export const value = 1;\nexport type Spare = string;\n",
      "packages/b/package.json": JSON.stringify({ name: "b", private: true }),
      "packages/b/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/b/src/index.ts": "import { value } from './lib'; console.log(value);\n",
      "packages/b/src/lib.ts": "export const value = 1;\nexport type Spare = string;\n",
    },
    (root) => {
      const before = runRequest(
        autoRequest(root, [
          typeQuery(0, "packages/a/src/lib.ts", "Spare", 2, 12),
          typeQuery(1, "packages/b/src/lib.ts", "Spare", 2, 12),
        ]),
      );

      writeFileSync(path.join(root, "packages/b/src/lib.ts"), "export const value = 1;\n");

      const after = runRequest(
        autoRequest(root, [typeQuery(0, "packages/a/src/lib.ts", "Spare", 2, 12)]),
      );

      assert.equal(before.results[0].status, "complete");
      assert.equal(before.results[0].assertion, "confirmed-no-static-references");
      assert.equal(before.results[1].status, "complete");
      assert.equal(before.results[1].assertion, "confirmed-no-static-references");
      assert.equal(after.results[0].status, "complete");
      assert.equal(after.results[0].assertion, "confirmed-no-static-references");

      assert.deepEqual(before.selected_tsconfigs, [
        "packages/a/tsconfig.json",
        "packages/b/tsconfig.json",
      ]);
      assert.deepEqual(after.selected_tsconfigs, before.selected_tsconfigs);
      assert.deepEqual(
        after.projects.map(({ config, effective_config_hash }) => ({
          config,
          effective_config_hash,
        })),
        before.projects.map(({ config, effective_config_hash }) => ({
          config,
          effective_config_hash,
        })),
      );
    },
  );
});

test("auto mode graph queries still see fallback projects alongside discovered workspaces", () => {
  withFixture(
    {
      "package.json": JSON.stringify({
        name: "demo",
        private: true,
        workspaces: ["packages/b"],
      }),
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/a/src/index.ts": "export const greet = (name: string): string => name;\n",
      "packages/b/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/b/src/index.ts": "export const other = 1;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [
          typeQuery(0, "packages/a/src/index.ts", "greet", 1, 13),
          {
            id: 1,
            operation: "api-surface",
            entry_points: ["packages/a/src/index.ts"],
            include_cycles: false,
            private_leak_candidates: [],
          },
        ]),
      );

      const apiResult = response.results.find((result) => result.query_id === 1);
      assert.equal(apiResult.status, "complete");
      assert.equal(apiResult.reason_code, null);
    },
  );
});

test("discoverConventionalProjects reads pnpm-workspace.yaml block and flow lists with negations", () => {
  withFixture(
    {
      "pnpm-workspace.yaml": [
        "# workspace list",
        "packages:",
        "- 'packages/*'",
        '- "apps/*"',
        "- '!packages/ignored'",
        "catalog:",
        "  typescript: 7.0.2",
        "",
      ].join("\n"),
      "packages/a/tsconfig.json": "{}",
      "packages/ignored/tsconfig.json": "{}",
      "apps/web/tsconfig.json": "{}",
    },
    (root) => {
      assert.deepEqual(relativeConfigs(root, discoverConventionalProjects(root)), [
        "apps/web/tsconfig.json",
        "packages/a/tsconfig.json",
      ]);
    },
  );

  withFixture(
    {
      "pnpm-workspace.yaml": "packages: ['packages/{a,b}', 'libs/[xy]'] # inline flow\n",
      "packages/a/tsconfig.json": "{}",
      "packages/b/tsconfig.json": "{}",
      "packages/c/tsconfig.json": "{}",
      "libs/x/tsconfig.json": "{}",
      "libs/y/tsconfig.json": "{}",
      "libs/z/tsconfig.json": "{}",
    },
    (root) => {
      assert.deepEqual(relativeConfigs(root, discoverConventionalProjects(root)), [
        "libs/x/tsconfig.json",
        "libs/y/tsconfig.json",
        "packages/a/tsconfig.json",
        "packages/b/tsconfig.json",
      ]);
    },
  );
});

test("discoverConventionalProjects follows solution-style and dotted-dir tsconfig references", () => {
  withFixture(
    {
      "tsconfig.json": JSON.stringify({
        files: [],
        references: [
          { path: "./packages/a" },
          { path: "./packages/v1.0" },
          { path: "./packages/b/tsconfig.lib.json" },
        ],
      }),
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { composite: true },
        include: ["src"],
      }),
      "packages/v1.0/tsconfig.json": JSON.stringify({
        compilerOptions: { composite: true },
        include: ["src"],
      }),
      "packages/b/tsconfig.lib.json": JSON.stringify({
        compilerOptions: { composite: true },
        include: ["src"],
      }),
    },
    (root) => {
      assert.deepEqual(relativeConfigs(root, discoverConventionalProjects(root)), [
        "packages/a/tsconfig.json",
        "packages/b/tsconfig.lib.json",
        "packages/v1.0/tsconfig.json",
        "tsconfig.json",
      ]);
    },
  );
});

test("discoverConventionalProjects supports yarn object workspaces and deno workspace.members", () => {
  withFixture(
    {
      "package.json": JSON.stringify({
        workspaces: { packages: ["libs/*"] },
      }),
      "deno.jsonc": '// deno config\n{ "workspace": { "members": ["./tools/cli",], }, }\n',
      "libs/core/tsconfig.json": "{}",
      "tools/cli/tsconfig.json": "{}",
    },
    (root) => {
      assert.deepEqual(relativeConfigs(root, discoverConventionalProjects(root)), [
        "libs/core/tsconfig.json",
        "tools/cli/tsconfig.json",
      ]);
    },
  );
});

test("discoverConventionalProjects stays confined to root across globs, references, and symlinks", () => {
  const outer = mkdtempSync(path.join(os.tmpdir(), "fallow-ws-outer-"));
  try {
    mkdirSync(path.join(outer, "escaped"), { recursive: true });
    writeFileSync(path.join(outer, "escaped/tsconfig.json"), "{}");
    writeFileSync(
      path.join(outer, "escaped-manifest.json"),
      JSON.stringify({ workspaces: ["packages/*"] }),
    );
    const root = path.join(outer, "repo");
    mkdirSync(path.join(root, "packages/inside"), { recursive: true });
    writeFileSync(
      path.join(root, "package.json"),
      JSON.stringify({ workspaces: ["packages/*", "../escaped"] }),
    );
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({ references: [{ path: "../escaped" }] }),
    );
    writeFileSync(path.join(root, "packages/inside/tsconfig.json"), "{}");
    symlinkSync(path.join(outer, "escaped"), path.join(root, "packages/linked"));

    assert.deepEqual(relativeConfigs(root, discoverConventionalProjects(root)), [
      "packages/inside/tsconfig.json",
      "tsconfig.json",
    ]);

    const linkedManifestRoot = path.join(outer, "linked-manifest-repo");
    mkdirSync(path.join(linkedManifestRoot, "packages/a"), { recursive: true });
    writeFileSync(path.join(linkedManifestRoot, "packages/a/tsconfig.json"), "{}");
    symlinkSync(
      path.join(outer, "escaped-manifest.json"),
      path.join(linkedManifestRoot, "package.json"),
    );

    assert.deepEqual(discoverConventionalProjects(linkedManifestRoot), []);
  } finally {
    rmSync(outer, { recursive: true, force: true });
  }
});

test("explicit projects option does not auto-open other workspaces", () => {
  withFixture(
    {
      "package.json": JSON.stringify({
        name: "demo",
        private: true,
        workspaces: ["packages/*"],
      }),
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/a/src/lib.ts": "export type Spare = string;\n",
      "packages/b/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/b/src/lib.ts": "export const value = 1;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(
          root,
          [typeQuery(0, "packages/a/src/lib.ts", "Spare", 1, 12)],
          ["packages/a/tsconfig.json"],
        ),
      );
      assert.equal(response.results[0].status, "complete");
      assert.deepEqual(response.selected_tsconfigs, ["packages/a/tsconfig.json"]);
    },
  );
});

test("explicit solution-style tsconfig follows nested and cyclic references without opening other workspaces", () => {
  withFixture(
    {
      "package.json": JSON.stringify({
        name: "demo",
        private: true,
        workspaces: ["packages/*"],
      }),
      "tsconfig.json": JSON.stringify({
        files: [],
        references: [{ path: "./tsconfig.mid.json" }],
      }),
      "tsconfig.mid.json": JSON.stringify({
        files: [],
        references: [{ path: "./tsconfig.json" }, { path: "./packages/a" }],
      }),
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/a/src/lib.ts": "export type Spare = string;\n",
      "packages/b/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "packages/b/src/lib.ts": "export const unused = 1;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(
          root,
          [typeQuery(0, "packages/a/src/lib.ts", "Spare", 1, 12)],
          ["tsconfig.json"],
        ),
      );
      assert.equal(response.results[0].status, "complete");
      assert.equal(response.results[0].assertion, "confirmed-no-static-references");
      assert.deepEqual(response.selected_tsconfigs, ["packages/a/tsconfig.json"]);
      assert.deepEqual(response.warnings, []);
    },
  );
});

test("explicit solution-style tsconfig with no valid in-root leaf references emits an actionable warning", () => {
  const outer = mkdtempSync(path.join(os.tmpdir(), "fallow-ws-outer-explicit-"));
  try {
    mkdirSync(path.join(outer, "escaped/src"), { recursive: true });
    writeFileSync(
      path.join(outer, "escaped/tsconfig.json"),
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
    );
    writeFileSync(path.join(outer, "escaped/src/lib.ts"), "export type Out = string;\n");

    const root = path.join(outer, "repo");
    mkdirSync(path.join(root, "src"), { recursive: true });
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({
        files: [],
        references: [{ path: "../escaped/tsconfig.json" }, { path: "./tsconfig.cycle.json" }],
      }),
    );
    writeFileSync(
      path.join(root, "tsconfig.cycle.json"),
      JSON.stringify({
        files: [],
        references: [{ path: "./tsconfig.json" }],
      }),
    );
    writeFileSync(path.join(root, "src/lib.ts"), "export type Spare = string;\n");

    const response = runRequest(
      autoRequest(root, [typeQuery(0, "src/lib.ts", "Spare", 1, 12)], ["tsconfig.json"]),
    );
    assert.deepEqual(response.selected_tsconfigs, []);
    assert.equal(response.results[0].status, "unavailable");
    assert.equal(response.results[0].reason_code, "no-project");
    assert.ok(
      response.warnings.length > 0 &&
        response.warnings.some((warning) => warning.includes("tsconfig.json")),
      `expected actionable warning naming tsconfig.json, got: ${JSON.stringify(response.warnings)}`,
    );
    assert.ok(
      response.results[0].actions.every(
        (action) => !action.includes("Pass an explicit tsconfig with --type-aware-project"),
      ),
      `expected non-repeating action, got: ${JSON.stringify(response.results[0].actions)}`,
    );
  } finally {
    rmSync(outer, { recursive: true, force: true });
  }
});

test("explicit non-solution tsconfig with references stays bounded to the named project", () => {
  withFixture(
    {
      "packages/a/tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
        references: [{ path: "../b" }],
      }),
      "packages/a/src/lib.ts": "export type Spare = string;\n",
      "packages/b/tsconfig.json": JSON.stringify({
        compilerOptions: { composite: true, strict: true },
        include: ["src"],
      }),
      "packages/b/src/lib.ts": "export const other = 1;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(
          root,
          [typeQuery(0, "packages/a/src/lib.ts", "Spare", 1, 12)],
          ["packages/a/tsconfig.json"],
        ),
      );
      assert.equal(response.results[0].status, "complete");
      assert.deepEqual(response.selected_tsconfigs, ["packages/a/tsconfig.json"]);
      assert.deepEqual(response.warnings, []);
    },
  );
});

test("explicit tsconfig with empty files and empty references emits a warning without repeating advice", () => {
  withFixture(
    {
      "tsconfig.json": JSON.stringify({
        files: [],
        references: [],
      }),
      "src/lib.ts": "export type Spare = string;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [typeQuery(0, "src/lib.ts", "Spare", 1, 12)], ["tsconfig.json"]),
      );
      assert.deepEqual(response.selected_tsconfigs, []);
      assert.equal(response.results[0].status, "unavailable");
      assert.equal(response.results[0].reason_code, "no-project");
      assert.ok(
        response.warnings.some((warning) => warning.includes("tsconfig.json")),
        `expected warning naming tsconfig.json, got: ${JSON.stringify(response.warnings)}`,
      );
      assert.ok(
        response.results[0].actions.every(
          (action) => !action.includes("Pass an explicit tsconfig with --type-aware-project"),
        ),
        `expected non-repeating action, got: ${JSON.stringify(response.results[0].actions)}`,
      );
    },
  );
});

test("explicit solution detection follows TypeScript effective config semantics", () => {
  // 1. include: [] with references expands to the referenced leaf.
  withFixture(
    {
      "tsconfig.json": JSON.stringify({
        include: [],
        references: [{ path: "./tsconfig.app.json" }],
      }),
      "tsconfig.app.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "src/lib.ts": "export type Spare = string;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [typeQuery(0, "src/lib.ts", "Spare", 1, 12)], ["tsconfig.json"]),
      );
      assert.equal(response.results[0].status, "complete");
      assert.deepEqual(response.selected_tsconfigs, ["tsconfig.app.json"]);
      assert.deepEqual(response.warnings, []);
    },
  );

  // 2. Inherited files: [] via extends with references expands to the referenced leaf.
  withFixture(
    {
      "tsconfig.base.json": JSON.stringify({ files: [] }),
      "tsconfig.json": JSON.stringify({
        extends: "./tsconfig.base.json",
        references: [{ path: "./tsconfig.app.json" }],
      }),
      "tsconfig.app.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "src/lib.ts": "export type Spare = string;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [typeQuery(0, "src/lib.ts", "Spare", 1, 12)], ["tsconfig.json"]),
      );
      assert.equal(response.results[0].status, "complete");
      assert.deepEqual(response.selected_tsconfigs, ["tsconfig.app.json"]);
      assert.deepEqual(response.warnings, []);
    },
  );

  // 3. Inherited include with local files: [] still includes root files in TS and stays selected.
  withFixture(
    {
      "tsconfig.base.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src/a.ts"],
      }),
      "tsconfig.json": JSON.stringify({
        extends: "./tsconfig.base.json",
        files: [],
        references: [{ path: "./tsconfig.other.json" }],
      }),
      "tsconfig.other.json": JSON.stringify({
        compilerOptions: { composite: true, strict: true },
        include: ["src/other.ts"],
      }),
      "src/a.ts": "export type Spare = string;\n",
      "src/other.ts": "export const other = 1;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [typeQuery(0, "src/a.ts", "Spare", 1, 12)], ["tsconfig.json"]),
      );
      assert.equal(response.results[0].status, "complete");
      assert.deepEqual(response.selected_tsconfigs, ["tsconfig.json"]);
      assert.deepEqual(response.warnings, []);
    },
  );
});

test("explicit solution reference expansion stays confined to root even when FALLOW_TYPE_AWARE_SCOPE_ROOT is wider", () => {
  const outer = mkdtempSync(path.join(os.tmpdir(), "fallow-ws-scope-root-"));
  const previousScopeRoot = process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
  process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = outer;
  try {
    mkdirSync(path.join(outer, "lib/src"), { recursive: true });
    writeFileSync(
      path.join(outer, "lib/tsconfig.json"),
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
    );
    writeFileSync(path.join(outer, "lib/src/lib.ts"), "export type Out = string;\n");

    const root = path.join(outer, "app");
    mkdirSync(path.join(root, "src"), { recursive: true });
    symlinkSync(path.join(outer, "lib"), path.join(root, "linked-lib"));
    writeFileSync(
      path.join(root, "tsconfig.json"),
      JSON.stringify({
        files: [],
        references: [{ path: "../lib/tsconfig.json" }, { path: "./linked-lib/tsconfig.json" }],
      }),
    );
    writeFileSync(path.join(root, "src/app.ts"), "export type Spare = string;\n");

    const response = runRequest(
      autoRequest(root, [typeQuery(0, "src/app.ts", "Spare", 1, 12)], ["tsconfig.json"]),
    );
    assert.deepEqual(response.selected_tsconfigs, []);
    assert.equal(response.results[0].status, "unavailable");
    assert.ok(
      response.warnings.some((warning) => warning.includes("tsconfig.json")),
      `expected warning for out-of-root references, got: ${JSON.stringify(response.warnings)}`,
    );
  } finally {
    if (previousScopeRoot === undefined) delete process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
    else process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = previousScopeRoot;
    rmSync(outer, { recursive: true, force: true });
  }
});

test("explicit solution reference does not guess a missing .json extension", () => {
  withFixture(
    {
      "tsconfig.json": JSON.stringify({
        files: [],
        references: [{ path: "./tsconfig.app" }],
      }),
      "tsconfig.app.json": JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
      }),
      "src/lib.ts": "export type Spare = string;\n",
    },
    (root) => {
      const response = runRequest(
        autoRequest(root, [typeQuery(0, "src/lib.ts", "Spare", 1, 12)], ["tsconfig.json"]),
      );
      assert.deepEqual(response.selected_tsconfigs, []);
      assert.equal(response.results[0].status, "unavailable");
      assert.ok(
        response.warnings.some((warning) => warning.includes("tsconfig.json")),
        `expected warning when .json extension is omitted, got: ${JSON.stringify(response.warnings)}`,
      );
    },
  );
});

test("expandExplicitProjects separates traversal and leaf caps and warns when a cap is hit", () => {
  const files = {};
  const refs = [];
  for (let index = 0; index < MAX_EXPLICIT_LEAF_PROJECTS; index += 1) {
    const name = `leaf-${String(index).padStart(3, "0")}.json`;
    refs.push({ path: `./${name}` });
    files[name] = JSON.stringify({ include: ["src"] });
  }
  files["tsconfig.json"] = JSON.stringify({ files: [], references: refs });

  withFixture(files, (root) => {
    const rootConfig = path.join(root, "tsconfig.json");
    const inspectBatch = (configs) =>
      new Map(configs.map((configPath) => [configPath, configPath !== rootConfig]));

    // Exactly MAX_EXPLICIT_LEAF_PROJECTS (256) distinct leaves: all kept, no warning.
    const exact = expandExplicitProjects(
      root,
      [{ path: "tsconfig.json", absolutePath: rootConfig }],
      inspectBatch,
    );
    assert.equal(exact.projects.length, MAX_EXPLICIT_LEAF_PROJECTS);
    assert.deepEqual(exact.warnings, []);

    // Adding a 257th leaf hits the leaf cap and emits a warning.
    const extraPath = path.join(root, "leaf-extra.json");
    writeFileSync(extraPath, JSON.stringify({ include: ["src"] }));
    writeFileSync(
      rootConfig,
      JSON.stringify({ files: [], references: [...refs, { path: "./leaf-extra.json" }] }),
    );
    const overLeafCap = expandExplicitProjects(
      root,
      [{ path: "tsconfig.json", absolutePath: rootConfig }],
      inspectBatch,
    );
    assert.equal(overLeafCap.projects.length, MAX_EXPLICIT_LEAF_PROJECTS);
    assert.ok(
      overLeafCap.warnings.some((warning) =>
        warning.includes(`${MAX_EXPLICIT_LEAF_PROJECTS}-project`),
      ),
      `expected leaf cap warning, got: ${JSON.stringify(overLeafCap.warnings)}`,
    );

    // Hitting the traversal cap emits a traversal warning.
    const overTraversalCap = expandExplicitProjects(
      root,
      [{ path: "tsconfig.json", absolutePath: rootConfig }],
      inspectBatch,
      { maxLeaves: 10, maxVisited: 5 },
    );
    assert.equal(overTraversalCap.projects.length, 5);
    assert.ok(
      overTraversalCap.warnings.some((warning) => warning.includes("5-config limit")),
      `expected traversal cap warning, got: ${JSON.stringify(overTraversalCap.warnings)}`,
    );
  });
});
