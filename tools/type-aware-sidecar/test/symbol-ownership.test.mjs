import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { createApi as createBackendApi } from "../src/backend.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const runSidecar = (body, env = {}) =>
  JSON.parse(
    execFileSync(executable, {
      cwd: sidecarRoot,
      input: JSON.stringify(body),
      encoding: "utf8",
      env: { ...process.env, ...env },
    }),
  );

const withRoot = (files, run) => {
  const root = realpathSync(mkdtempSync(path.join(tmpdir(), "fallow-symbol-ownership-")));
  try {
    for (const [relativePath, contents] of Object.entries(files)) {
      write(root, relativePath, contents);
    }
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const symbolRequest = (root, projects, queries) => ({
  protocol_version: WIRE_PROTOCOL_VERSION,
  operation: ANALYSIS_OPERATION,
  root,
  projects,
  evidence_limit: 40,
  queries,
});

const exportQuery = (id, filePath, name, line, col) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: filePath,
    namespace: "value",
    declaration_kind: "export",
    exported_name: name,
    local_name: name,
    line,
    col,
  },
});

const TS_COMPILER_OPTIONS = {
  target: "ES2022",
  module: "ESNext",
  moduleResolution: "bundler",
  strict: true,
  allowImportingTsExtensions: true,
  noEmit: true,
};

test("root-file owner takes precedence over transitive node_modules symlink import", () => {
  const indexSource = [
    "export function liveFn(): number { return 1; }",
    "export function deadFn(): number { return 2; }",
    "",
  ].join("\n");

  withRoot(
    {
      "package.json": JSON.stringify({
        name: "root",
        private: true,
        type: "module",
        workspaces: ["packages/*"],
      }),
      "packages/pkg-a/package.json": JSON.stringify({
        name: "@demo/pkg-a",
        version: "0.0.0",
        type: "module",
        exports: { ".": "./src/index.ts" },
      }),
      "packages/pkg-a/src/index.ts": indexSource,
      "packages/pkg-b/package.json": JSON.stringify({
        name: "@demo/pkg-b",
        version: "0.0.0",
        type: "module",
        dependencies: { "@demo/pkg-a": "workspace:*" },
      }),
      "packages/pkg-b/src/main.ts":
        'import { liveFn } from "@demo/pkg-a";\nconsole.log(liveFn());\n',
      "tools/check.ts": 'import { liveFn } from "@demo/pkg-a";\nconsole.log("tool", liveFn());\n',
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["packages/*/src/**/*.ts"],
      }),
      "tsconfig.tools.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["tools/**/*.ts"],
      }),
    },
    (root) => {
      mkdirSync(path.join(root, "node_modules/@demo"), { recursive: true });
      symlinkSync("../../packages/pkg-a", path.join(root, "node_modules/@demo/pkg-a"));

      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json", "tsconfig.tools.json"],
          [
            exportQuery(1, "packages/pkg-a/src/index.ts", "deadFn", 2, 16),
            exportQuery(2, "packages/pkg-a/src/index.ts", "liveFn", 1, 16),
          ],
        ),
      );

      const primary = response.projects.find((project) => project.config === "tsconfig.json");
      const tools = response.projects.find((project) => project.config === "tsconfig.tools.json");

      assert.equal(primary.status, "complete");
      assert.equal(primary.reason_code, null);
      assert.equal("abstained_count" in primary, false);
      assert.equal("candidate_count" in primary, false);

      assert.equal(tools.status, "complete");
      assert.equal(tools.reason_code, null);
      assert.equal("abstained_count" in tools, false);
      assert.equal("candidate_count" in tools, false);

      const deadResult = response.results.find((result) => result.query_id === 1);
      assert.equal(deadResult.status, "complete");
      assert.equal(deadResult.reason_code, null);
      assert.equal(deadResult.assertion, "confirmed-no-static-references");
      assert.equal(deadResult.data.closed_world_eligible, true);
      assert.deepEqual(deadResult.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(deadResult.projects, ["tsconfig.json"]);
      assert.deepEqual(deadResult.omissions, []);

      const liveResult = response.results.find((result) => result.query_id === 2);
      assert.equal(liveResult.status, "complete");
      assert.equal(liveResult.reason_code, null);
      assert.equal(liveResult.assertion, "confirmed-used");
      assert.deepEqual(liveResult.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(liveResult.projects, ["tsconfig.json"]);
      assert.deepEqual(liveResult.evidence.map((item) => item.path).toSorted(), [
        "packages/pkg-b/src/main.ts",
        "tools/check.ts",
      ]);
    },
  );
});

test("loaded project-source owner takes precedence over transitive node_modules symlink import", () => {
  // Neither tsconfig names packages/pkg-a/src/index.ts in files/include.
  // tsconfig.json loads it as a project source via relative import;
  // tsconfig.tools.json loads it only as an external library via node_modules symlink.
  withRoot(
    {
      "packages/pkg-a/package.json": JSON.stringify({
        name: "@demo/pkg-a",
        version: "0.0.0",
        type: "module",
        exports: { ".": "./src/index.ts" },
      }),
      "packages/pkg-a/src/index.ts": [
        "export function liveFn(): number { return 1; }",
        "export function deadFn(): number { return 2; }",
        "",
      ].join("\n"),
      "packages/pkg-b/src/main.ts":
        'import { liveFn } from "../../pkg-a/src/index.ts";\nconsole.log(liveFn());\n',
      "tools/check.ts": 'import { liveFn } from "@demo/pkg-a";\nconsole.log("tool", liveFn());\n',
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["packages/pkg-b/src/main.ts"],
      }),
      "tsconfig.tools.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["tools/check.ts"],
      }),
    },
    (root) => {
      mkdirSync(path.join(root, "node_modules/@demo"), { recursive: true });
      symlinkSync("../../packages/pkg-a", path.join(root, "node_modules/@demo/pkg-a"));

      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json", "tsconfig.tools.json"],
          [exportQuery(1, "packages/pkg-a/src/index.ts", "deadFn", 2, 16)],
        ),
      );

      const primary = response.projects.find((project) => project.config === "tsconfig.json");
      const tools = response.projects.find((project) => project.config === "tsconfig.tools.json");

      assert.equal(primary.status, "complete");
      assert.equal(primary.reason_code, null);
      assert.equal(tools.status, "complete");
      assert.equal(tools.reason_code, null);

      const deadResult = response.results[0];
      assert.equal(deadResult.status, "complete");
      assert.equal(deadResult.assertion, "confirmed-no-static-references");
      assert.deepEqual(deadResult.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(deadResult.projects, ["tsconfig.json"]);
    },
  );
});

const wrapApiMarkingBrokenExternal = (cwd, brokenConfigName) => {
  const realApi = createBackendApi({ cwd });
  const wrappedProjects = new WeakMap();
  const wrapProject = (project) => {
    if (!project || path.basename(project.configFileName ?? "") !== brokenConfigName) {
      return project;
    }
    const existing = wrappedProjects.get(project);
    if (existing) return existing;
    const wrappedProgram = new Proxy(project.program, {
      get(target, property) {
        if (property === "isSourceFileFromExternalLibrary") return () => true;
        const value = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
    const wrapped = new Proxy(project, {
      get(target, property) {
        if (property === "program") return wrappedProgram;
        const value = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
    wrappedProjects.set(project, wrapped);
    return wrapped;
  };
  const wrapSnapshot = (snapshot) =>
    new Proxy(snapshot, {
      get(target, property) {
        if (property === "getProject") {
          return (name) => wrapProject(target.getProject(name));
        }
        if (property === "getProjects") {
          return () => target.getProjects().map(wrapProject);
        }
        const value = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  return new Proxy(realApi, {
    get(target, property) {
      if (property === "updateSnapshot") {
        return (...args) => wrapSnapshot(target.updateSnapshot(...args));
      }
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
};

test("partial unknown-symbol resolution failure blames the failing owner project, not the healthy one", () => {
  withRoot(
    {
      "src/index.ts": [
        "export function liveFn(): number { return 1; }",
        "export function deadFn(): number { return 2; }",
        "",
      ].join("\n"),
      "src/main.ts": 'import { liveFn } from "./index.ts";\nconsole.log(liveFn());\n',
      "tsconfig.healthy.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["src/index.ts", "src/main.ts"],
      }),
      "tsconfig.broken.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["src/index.ts"],
      }),
    },
    (root) => {
      const request = parseRequest(
        symbolRequest(
          root,
          ["tsconfig.healthy.json", "tsconfig.broken.json"],
          [
            exportQuery(1, "src/index.ts", "deadFn", 2, 16),
            exportQuery(2, "src/index.ts", "liveFn", 1, 16),
          ],
        ),
      );
      const analysis = analyzeSemanticQueries(request, {
        createApi: (cwd) => wrapApiMarkingBrokenExternal(cwd, "tsconfig.broken.json"),
      });

      const healthy = analysis.projectResults.find(
        (project) => project.config === "tsconfig.healthy.json",
      );
      const broken = analysis.projectResults.find(
        (project) => project.config === "tsconfig.broken.json",
      );

      assert.equal(healthy.status, "complete");
      assert.equal(healthy.reason_code, null);

      assert.equal(broken.status, "unavailable");
      assert.equal(broken.reason_code, "unknown-symbol");

      const deadResult = analysis.results.find((result) => result.queryId === 1);
      assert.equal(deadResult.status, "partial");
      assert.equal(deadResult.reasonCode, "unknown-symbol");
      assert.deepEqual(deadResult.omissions, [{ reason_code: "unknown-symbol", count: 1 }]);
      assert.deepEqual(deadResult.data.owning_projects, [
        "tsconfig.broken.json",
        "tsconfig.healthy.json",
      ]);
      assert.deepEqual(deadResult.projects, ["tsconfig.broken.json", "tsconfig.healthy.json"]);
      assert.deepEqual(deadResult.failedProjects, ["tsconfig.broken.json"]);

      const liveResult = analysis.results.find((result) => result.queryId === 2);
      assert.equal(liveResult.assertion, "confirmed-used");
      assert.equal(liveResult.status, "partial");
      assert.equal(liveResult.reasonCode, "unknown-symbol");
      assert.deepEqual(liveResult.projects, ["tsconfig.broken.json", "tsconfig.healthy.json"]);
      assert.deepEqual(liveResult.failedProjects, ["tsconfig.broken.json"]);
    },
  );
});

test("incomplete-project-coverage from a sibling owner with diagnostics does not mark the healthy owner unavailable", () => {
  withRoot(
    {
      "src/value.js": "export function deadFn() { return 2; }\n",
      "tsconfig.healthy.json": JSON.stringify({
        compilerOptions: { allowJs: true, noEmit: true, module: "ESNext" },
        files: ["src/value.js"],
      }),
      "tsconfig.broken.json": JSON.stringify({
        compilerOptions: { allowJs: false, noEmit: true, module: "ESNext" },
        files: ["src/value.js"],
      }),
    },
    (root) => {
      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.healthy.json", "tsconfig.broken.json"],
          [exportQuery(1, "src/value.js", "deadFn", 1, 16)],
        ),
      );

      const healthy = response.projects.find(
        (project) => project.config === "tsconfig.healthy.json",
      );
      const broken = response.projects.find((project) => project.config === "tsconfig.broken.json");

      assert.equal(healthy.status, "complete");
      assert.equal(healthy.reason_code, null);

      assert.equal(broken.status, "unavailable");
      assert.equal(broken.reason_code, "blocking-diagnostics");

      const result = response.results[0];
      assert.equal(result.status, "partial");
      assert.equal(result.reason_code, "incomplete-project-coverage");
      assert.deepEqual(result.projects, ["tsconfig.broken.json", "tsconfig.healthy.json"]);
      assert.deepEqual(result.omissions, [
        { reason_code: "incomplete-project-coverage", count: 1 },
      ]);
    },
  );
});

const classMethodQuery = (id, filePath, owner, name, line, col) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: filePath,
    namespace: "value",
    declaration_kind: "class_method",
    exported_name: name,
    local_name: name,
    line,
    col,
    owner,
  },
});

test("computed member call in a healthy non-owner consumer keeps dynamic-member-access uncertainty", () => {
  const thingSource = ["export class Thing {", "  run(): number { return 1; }", "}", ""].join("\n");
  withRoot(
    {
      "packages/pkg-a/package.json": JSON.stringify({
        name: "@demo/pkg-a",
        version: "0.0.0",
        type: "module",
        exports: { ".": "./src/thing.ts" },
      }),
      "packages/pkg-a/src/thing.ts": thingSource,
      "tools/check.ts": [
        'import { Thing } from "@demo/pkg-a";',
        'const key: string = "run";',
        "console.log((new Thing() as Record<string, () => number>)[key]());",
        "",
      ].join("\n"),
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["packages/*/src/**/*.ts"],
      }),
      "tsconfig.tools.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["tools/**/*.ts"],
      }),
    },
    (root) => {
      mkdirSync(path.join(root, "node_modules/@demo"), { recursive: true });
      symlinkSync("../../packages/pkg-a", path.join(root, "node_modules/@demo/pkg-a"));

      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json", "tsconfig.tools.json"],
          [classMethodQuery(1, "packages/pkg-a/src/thing.ts", "Thing", "run", 2, 2)],
        ),
      );

      const result = response.results[0];
      assert.equal(result.status, "partial");
      assert.equal(result.assertion, "no-confirmed-use");
      assert.equal(result.reason_code, "dynamic-member-access");
      assert.equal(result.data.closed_world_eligible, false);
      assert.deepEqual(result.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(result.projects, ["tsconfig.json"]);

      const primary = response.projects.find((project) => project.config === "tsconfig.json");
      assert.equal(primary.status, "complete");
      assert.equal(primary.reason_code, null);
    },
  );
});

test("unavailable non-owner consumer reports incomplete-project-coverage and blocks closed-world deletion", () => {
  const thingSource = ["export class Thing {", "  run(): number { return 1; }", "}", ""].join("\n");
  withRoot(
    {
      "packages/pkg-a/package.json": JSON.stringify({
        name: "@demo/pkg-a",
        version: "0.0.0",
        type: "module",
        exports: { ".": "./src/thing.ts" },
      }),
      "packages/pkg-a/src/thing.ts": thingSource,
      "tools/check.ts": 'import { Thing } from "@demo/pkg-a";\nconsole.log(new Thing().run());\n',
      "tools/broken.ts": "export const broken = ;\n",
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["packages/*/src/**/*.ts"],
      }),
      "tsconfig.tools.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["tools/**/*.ts"],
      }),
    },
    (root) => {
      mkdirSync(path.join(root, "node_modules/@demo"), { recursive: true });
      symlinkSync("../../packages/pkg-a", path.join(root, "node_modules/@demo/pkg-a"));

      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json", "tsconfig.tools.json"],
          [classMethodQuery(1, "packages/pkg-a/src/thing.ts", "Thing", "run", 2, 2)],
        ),
      );

      const result = response.results[0];
      assert.equal(result.status, "partial");
      assert.equal(result.assertion, "no-confirmed-use");
      assert.equal(result.reason_code, "incomplete-project-coverage");
      assert.equal(result.data.closed_world_eligible, false);
      assert.deepEqual(result.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(result.omissions, [
        { reason_code: "incomplete-project-coverage", count: 1 },
      ]);

      const primary = response.projects.find((project) => project.config === "tsconfig.json");
      const tools = response.projects.find((project) => project.config === "tsconfig.tools.json");
      assert.equal(primary.status, "complete");
      assert.equal(primary.reason_code, null);
      assert.equal(tools.status, "unavailable");
      assert.equal(tools.reason_code, "blocking-diagnostics");
      assert.deepEqual(result.projects, ["tsconfig.json"]);
    },
  );
});

test("class-method query addressed through a symlink preserves requested symbol path", () => {
  const thingSource = ["export class Thing {", "  run(): number { return 1; }", "}", ""].join("\n");
  withRoot(
    {
      "pkg/src.ts": thingSource,
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["pkg/src.ts"],
      }),
    },
    (root) => {
      symlinkSync("pkg", path.join(root, "alias"));

      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json"],
          [classMethodQuery(1, "alias/src.ts", "Thing", "run", 2, 2)],
        ),
      );

      const result = response.results[0];
      assert.equal(result.status, "complete");
      assert.equal(result.assertion, "confirmed-no-static-references");
      assert.equal(result.data.symbol.path, "alias/src.ts");
      assert.deepEqual(result.data.owning_projects, ["tsconfig.json"]);
      assert.deepEqual(result.projects, ["tsconfig.json"]);
    },
  );
});

test("abstained semantic query does not mark a healthy project unavailable and unavailable results carry projects", () => {
  withRoot(
    {
      "src/decorated.ts": [
        "function dec(_target: unknown, _key: string) {}",
        "export class Service {",
        "  @dec",
        "  run(): void {}",
        "}",
        "",
      ].join("\n"),
      "src/broken.ts": "export const broken = ;\nexport function unusedBroken() { return 1; }\n",
      "src/orphan.ts": "export function orphanFn() { return 1; }\n",
      "tsconfig.healthy.json": JSON.stringify({
        compilerOptions: { ...TS_COMPILER_OPTIONS, experimentalDecorators: true },
        files: ["src/decorated.ts"],
      }),
      "tsconfig.broken.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["src/broken.ts"],
      }),
    },
    (root) => {
      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.healthy.json", "tsconfig.broken.json"],
          [
            classMethodQuery(1, "src/decorated.ts", "Service", "run", 4, 2),
            exportQuery(2, "src/broken.ts", "unusedBroken", 2, 16),
            exportQuery(3, "src/orphan.ts", "orphanFn", 1, 16),
          ],
        ),
      );

      const healthy = response.projects.find((p) => p.config === "tsconfig.healthy.json");
      const broken = response.projects.find((p) => p.config === "tsconfig.broken.json");
      assert.equal(healthy.status, "complete");
      assert.equal(healthy.reason_code, null);
      assert.equal(broken.status, "unavailable");
      assert.equal(broken.reason_code, "blocking-diagnostics");
      for (const project of response.projects) {
        for (const removed of [
          "candidate_count",
          "confirmed_used_count",
          "contract_preserved_count",
          "no_static_references_count",
          "fix_eligible_count",
          "unresolved_count",
          "abstained_count",
        ]) {
          assert.equal(removed in project, false, `${project.config} must not emit ${removed}`);
        }
      }

      const decorated = response.results.find((r) => r.query_id === 1);
      assert.equal(decorated.status, "partial");
      assert.equal(decorated.reason_code, "decorated-declaration");
      assert.deepEqual(decorated.projects, ["tsconfig.healthy.json"]);

      const brokenResult = response.results.find((r) => r.query_id === 2);
      assert.equal(brokenResult.status, "unavailable");
      assert.equal(brokenResult.reason_code, "blocking-diagnostics");
      assert.deepEqual(brokenResult.projects, ["tsconfig.broken.json"]);

      const orphanResult = response.results.find((r) => r.query_id === 3);
      assert.equal(orphanResult.status, "unavailable");
      assert.equal(orphanResult.reason_code, "no-project");
      assert.deepEqual(orphanResult.projects, []);
    },
  );
});

test("unsupported-syntax symbol-use result still carries its owning project", () => {
  withRoot(
    {
      "src/lib.ts": "export const value = 1;\n",
      "tsconfig.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        files: ["src/lib.ts"],
      }),
    },
    (root) => {
      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.json"],
          [
            {
              id: 1,
              operation: "symbol-use",
              symbol: {
                path: "src/lib.ts",
                namespace: "value",
                declaration_kind: "enum_member",
                exported_name: "value",
                local_name: "value",
                line: 1,
                col: 13,
              },
            },
          ],
        ),
      );

      assert.equal(response.results[0].status, "unavailable");
      assert.equal(response.results[0].reason_code, "unsupported-syntax");
      assert.deepEqual(response.results[0].projects, ["tsconfig.json"]);
      assert.equal(response.projects[0].status, "complete");
    },
  );
});

const WORKER_TSCONFIG = JSON.stringify({
  compilerOptions: {
    target: "esnext",
    module: "preserve",
    lib: ["esnext"],
    types: [],
    strict: true,
    noEmit: true,
    allowImportingTsExtensions: true,
    skipLibCheck: true,
  },
  include: ["src", "cloudflare.config.ts", ".cloudflare/types"],
});

const CONFLICTING_AMBIENT_FILES = {
  "package.json": JSON.stringify({
    name: "worker-order-repro",
    private: true,
    type: "module",
    workspaces: ["rooms", "api"],
  }),
  "rooms/package.json": JSON.stringify({ name: "rooms", private: true, type: "module" }),
  "api/package.json": JSON.stringify({ name: "api", private: true, type: "module" }),
  "rooms/tsconfig.json": WORKER_TSCONFIG,
  "api/tsconfig.json": WORKER_TSCONFIG,
  "rooms/.cloudflare/types/env.d.ts": [
    'declare module "cloudflare:workers" {',
    "  export class DurableObject {}",
    "  export interface DurableObjectNamespace<T extends DurableObject> {",
    "    getByName(name: string): DurableObjectStub<T>;",
    "  }",
    "  export type DurableObjectStub<T extends DurableObject> = {",
    "    readonly __brand: unique symbol;",
    "  } & {",
    "    [K in keyof T]: T[K];",
    "  };",
    "  export interface Exports {",
    '    Room: DurableObjectNamespace<import("../../src/room.ts").Room>;',
    "  }",
    "  export const exports: Exports;",
    "}",
    "",
  ].join("\n"),
  "api/.cloudflare/types/env.d.ts": [
    'declare module "cloudflare:workers" {',
    "  export class DurableObject {}",
    "  export interface Exports {}",
    "  export const exports: Exports;",
    "}",
    "",
  ].join("\n"),
  "rooms/cloudflare.config.ts":
    'import * as entrypoint from "./src/index.ts";\nexport default { worker: { entrypoint } };\n',
  "rooms/src/room.ts": [
    'import { DurableObject } from "cloudflare:workers";',
    "export class Room extends DurableObject {",
    "  async join(): Promise<number> {",
    "    return 1;",
    "  }",
    "  async dead(): Promise<number> {",
    "    return 0;",
    "  }",
    "}",
    "",
  ].join("\n"),
  "rooms/src/index.ts": [
    'import { exports } from "cloudflare:workers";',
    'export { Room } from "./room.ts";',
    "export default {",
    "  async fetch(): Promise<string> {",
    '    return String(await exports.Room.getByName("a").join());',
    "  },",
    "};",
    "",
  ].join("\n"),
  "api/cloudflare.config.ts": [
    'import rooms from "../rooms/cloudflare.config.ts";',
    'import * as entrypoint from "./src/index.ts";',
    "export default { worker: { entrypoint, rooms } };",
    "",
  ].join("\n"),
  "api/src/index.ts": 'export default { fetch: () => "ok" };\n',
};

test("shared file with conflicting ambient types gives the same verdict in every project order", () => {
  withRoot(CONFLICTING_AMBIENT_FILES, (root) => {
    const joinSymbol = {
      path: "rooms/src/room.ts",
      namespace: "value",
      declaration_kind: "class_method",
      exported_name: "join",
      local_name: "join",
      line: 3,
      col: 2,
      owner: "Room",
    };
    const queries = [
      classMethodQuery(1, "rooms/src/room.ts", "Room", "join", 3, 2),
      classMethodQuery(2, "rooms/src/room.ts", "Room", "dead", 6, 2),
      { id: 3, operation: "symbol-trace", symbol: joinSymbol },
      { id: 4, operation: "symbol-impact", symbol: joinSymbol },
    ];

    const orders = [
      ["rooms/tsconfig.json", "api/tsconfig.json"],
      ["api/tsconfig.json", "rooms/tsconfig.json"],
      [],
    ];
    for (const projects of orders) {
      const response = runSidecar(symbolRequest(root, projects, queries));
      const join = response.results.find((result) => result.query_id === 1);
      const dead = response.results.find((result) => result.query_id === 2);
      const trace = response.results.find((result) => result.query_id === 3);
      const impact = response.results.find((result) => result.query_id === 4);

      assert.equal(join.status, "complete", JSON.stringify(projects));
      assert.equal(join.assertion, "confirmed-used", JSON.stringify(projects));
      assert.equal(join.total_evidence_count, 1, JSON.stringify(projects));
      assert.equal(join.evidence[0].path, "rooms/src/index.ts");

      assert.equal(dead.status, "complete", JSON.stringify(projects));
      assert.equal(dead.assertion, "confirmed-no-static-references", JSON.stringify(projects));
      assert.equal(dead.data.closed_world_eligible, true, JSON.stringify(projects));

      assert.equal(trace.assertion, "references-found", JSON.stringify(projects));
      assert.equal(trace.data.checker_evidence_count, 1, JSON.stringify(projects));

      assert.equal(impact.assertion, "consumers-found", JSON.stringify(projects));
      assert.deepEqual(impact.data.direct_consumers, [
        { path: "rooms/src/index.ts", namespace: "value" },
      ]);
    }
  });
});

test("error-typed member read abstains with unresolved-types without affecting sibling members", () => {
  withRoot(CONFLICTING_AMBIENT_FILES, (root) => {
    const queries = [
      classMethodQuery(1, "rooms/src/room.ts", "Room", "join", 3, 2),
      classMethodQuery(2, "rooms/src/room.ts", "Room", "dead", 6, 2),
    ];

    const single = runSidecar(symbolRequest(root, ["api/tsconfig.json"], queries));
    const join = single.results.find((result) => result.query_id === 1);
    const dead = single.results.find((result) => result.query_id === 2);

    assert.equal(join.status, "partial");
    assert.equal(join.assertion, "no-confirmed-use");
    assert.equal(join.reason_code, "unresolved-types");
    assert.equal(join.data.closed_world_eligible, false);
    assert.deepEqual(join.omissions, [{ reason_code: "unresolved-types", count: 1 }]);

    assert.equal(dead.status, "complete");
    assert.equal(dead.assertion, "confirmed-no-static-references");
    assert.equal(dead.data.closed_world_eligible, true);

    const scoped = runSidecar({
      ...symbolRequest(root, ["api/tsconfig.json"], queries),
      scope_files: ["rooms/src/room.ts", "api/src/index.ts"],
    });
    const scopedJoin = scoped.results.find((result) => result.query_id === 1);
    assert.equal(scopedJoin.status, "complete");
    assert.equal(scopedJoin.assertion, "confirmed-no-static-references");
    assert.deepEqual(scopedJoin.data.edit_blockers, ["unresolved-types"]);
  });
});

test("error-typed member read forms (callback, destructuring, element access) abstain while explicit any stays removable", () => {
  const cases = [
    ["callback parameter", "exports.Room.withRoom((r) => r.join());"],
    ["destructured callback parameter", "exports.Room.withRoom(({ join }) => join());"],
    ["element access", 'exports.Room.getByName("a")["join"]();'],
    ["destructuring", 'const { join } = exports.Room.getByName("a"); void join;'],
  ];
  for (const [label, callLine] of cases) {
    withRoot(
      {
        ...CONFLICTING_AMBIENT_FILES,
        "rooms/src/index.ts": [
          'import { exports } from "cloudflare:workers";',
          'export { Room } from "./room.ts";',
          "declare const runAny: (cb: (s: any) => void) => void;",
          "runAny((s) => s.dead());",
          "export function run() {",
          `  ${callLine}`,
          "}",
          "",
        ].join("\n"),
      },
      (root) => {
        const response = runSidecar(
          symbolRequest(
            root,
            ["api/tsconfig.json"],
            [
              classMethodQuery(1, "rooms/src/room.ts", "Room", "join", 3, 2),
              classMethodQuery(2, "rooms/src/room.ts", "Room", "dead", 6, 2),
            ],
          ),
        );
        const join = response.results.find((result) => result.query_id === 1);
        const dead = response.results.find((result) => result.query_id === 2);

        assert.equal(join.status, "partial", label);
        assert.equal(join.assertion, "no-confirmed-use", label);
        assert.equal(join.reason_code, "unresolved-types", label);
        assert.equal(join.data.closed_world_eligible, false, label);

        assert.equal(dead.status, "complete", label);
        assert.equal(dead.assertion, "confirmed-no-static-references", label);
        assert.equal(dead.data.closed_world_eligible, true, label);
      },
    );
  }
});

test("shared files scanned by two projects do not double-count references", () => {
  withRoot(
    {
      "src/service.ts": "export class Service {\n  run(): number { return 1; }\n}\n",
      "src/use.ts":
        'import { Service } from "./service.ts";\nexport const n = new Service().run();\n',
      "tsconfig.a.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["src/**/*.ts"],
      }),
      "tsconfig.b.json": JSON.stringify({
        compilerOptions: TS_COMPILER_OPTIONS,
        include: ["src/**/*.ts"],
      }),
    },
    (root) => {
      const symbol = {
        path: "src/service.ts",
        namespace: "value",
        declaration_kind: "class_method",
        exported_name: "run",
        local_name: "run",
        line: 2,
        col: 2,
        owner: "Service",
      };
      const response = runSidecar(
        symbolRequest(
          root,
          ["tsconfig.a.json", "tsconfig.b.json"],
          [
            classMethodQuery(1, "src/service.ts", "Service", "run", 2, 2),
            { id: 2, operation: "symbol-trace", symbol },
          ],
        ),
      );
      const useResult = response.results.find((result) => result.query_id === 1);
      const traceResult = response.results.find((result) => result.query_id === 2);

      assert.equal(useResult.assertion, "confirmed-used");
      assert.equal(useResult.total_evidence_count, 1);
      assert.equal(useResult.data.total_reference_count, 1);
      assert.equal(traceResult.data.checker_evidence_count, 1);
      assert.equal(traceResult.evidence.length, 2);
    },
  );
});
