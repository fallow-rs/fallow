import assert from "node:assert/strict";
import {
  mkdtempSync,
  mkdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi } from "../src/backend.mjs";
import { projectState } from "../src/project-state.mjs";
import { createReadScope, MAX_CHECKER_READ_BYTES } from "../src/read-scope.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES } from "../src/regular-file.mjs";
import {
  findInstalledPackageDir,
  readJsonQuiet,
  unresolvedRequestWarnings,
} from "../src/unresolved-requests.mjs";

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
    "src/index.ts":
      'import type { Foo } from "absent-package";\nexport const x: Foo = null as any;\n',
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

test("classifies paths aliases, #imports, URL schemes, assets, non-modules, and packages", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "causes" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        paths: { "@/*": ["./src/*"] },
      },
      include: ["src"],
    }),
    "node_modules/untyped-pkg/package.json": JSON.stringify({
      name: "untyped-pkg",
      main: "index.js",
    }),
    "node_modules/untyped-pkg/index.js": "module.exports = {};\n",
    "node_modules/unbuilt-pkg/package.json": JSON.stringify({
      name: "unbuilt-pkg",
      types: "dist/index.d.ts",
    }),
    "src/a.module.css": ".btn { color: red; }\n",
    "src/App.vue": "<template><div /></template>\n",
    "src/script.ts": "const nonModuleGlobal = 1;\n",
    "src/index.ts": [
      'import "side-effect-only";',
      'import { a } from "./missing-local";',
      'import { b } from "untyped-pkg";',
      'import { c } from "unbuilt-pkg";',
      'import { d } from "@/gone";',
      'import { e } from "#int";',
      'import { f } from "virtual:pwa";',
      'import { g } from "astro:content";',
      'import styles from "./a.module.css";',
      'import App from "./App.vue";',
      'import { s } from "./script";',
      "export const all = [a, b, c, d, e, f, g, styles, App, s];",
    ].join("\n"),
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const config = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [config] });
    const project = snapshot.getProject(config);
    const state = projectState(root, project, "auto", {
      refusedFiles: api.refusedFiles?.() ?? [],
      oversizedFiles: api.oversizedFiles?.() ?? [],
    });
    assert.ok(state.unresolved_requests, "expected unresolved_requests");
    assert.equal(state.unresolved_requests.count, 10);
    assert.deepEqual(state.unresolved_requests.causes, {
      "no-declarations": 3,
      "not-a-module": 1,
      "not-built": 1,
      "not-found": 3,
      "virtual-module": 2,
    });
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("classifies a package subpath by the targets of that subpath", () => {
  const json = (name, fields) => JSON.stringify({ name, ...fields });
  const typed = (target) => ({ types: target, default: target.replace(".d.ts", ".js") });
  const config = (file) =>
    JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
      },
      files: [file],
    });
  const root = makeProject({
    "package.json": json("subpaths", {}),
    "tsconfig.built.json": config("src/built.ts"),
    "tsconfig.other.json": config("src/other.ts"),
    // Installed and built. The untyped subpath has JavaScript only.
    "node_modules/built/package.json": json("built", {
      exports: {
        ".": typed("./dist/index.d.ts"),
        "./untyped": "./dist/untyped.js",
        "./half": typed("./lib/half.d.ts"),
        "./dev": { development: "./src/dev.ts", default: "./dist/dev.js" },
        "./internal/*": null,
        "./*": typed("./dist/*.d.ts"),
        // The same prefix as `./*`, but a longer suffix.
        "./*.raw": "./dist/*.js",
      },
    }),
    "node_modules/built/dist/index.d.ts": "export declare const a: number;\n",
    "node_modules/built/dist/index.js": "export const a = 1;\n",
    "node_modules/built/dist/untyped.js": "export const a = 1;\n",
    "node_modules/built/dist/dev.js": "export const a = 1;\n",
    // Not built: no target exists.
    "node_modules/unbuilt/package.json": json("unbuilt", {
      exports: { ".": "./dist/index.js", "./*": typed("./dist/*.d.ts") },
    }),
    "node_modules/legacy/package.json": json("legacy", { main: "index.js", types: "index.d.ts" }),
    "node_modules/legacy/index.js": "module.exports = {};\n",
    "node_modules/legacy/index.d.ts": "export declare const a: number;\n",
    "node_modules/legacy/lib/deep.js": "module.exports = {};\n",
    "src/built.ts": [
      'export { a as a0 } from "built";',
      'export { a as a1 } from "built/untyped";',
      'export { a as a2 } from "built/half";',
      'export { a as a3 } from "built/dev";',
      'export { a as a4 } from "built/internal/x";',
      'export { a as a5 } from "built/gone";',
    ].join("\n"),
    "src/other.ts": [
      'export { a as a0 } from "unbuilt";',
      'export { a as a1 } from "unbuilt/feature";',
      'export { a as a2 } from "legacy/lib/deep";',
      'export { a as a3 } from "built/dev.raw";',
    ].join("\n"),
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const configs = ["built", "other"].map((name) => path.join(root, `tsconfig.${name}.json`));
    snapshot = api.updateSnapshot({ openProjects: configs });
    const [built, other] = configs.map((file) =>
      Object.fromEntries(
        projectState(root, snapshot.getProject(file), "auto", {
          refusedFiles: [],
          oversizedFiles: [],
        }).unresolved_requests.samples.map(({ specifier, cause }) => [specifier, cause]),
      ),
    );
    assert.deepEqual(built, {
      "built/dev": "no-declarations",
      "built/gone": "not-found",
      "built/half": "not-built",
      "built/internal/x": "not-found",
      "built/untyped": "no-declarations",
    });
    assert.deepEqual(other, {
      "built/dev.raw": "no-declarations",
      "legacy/lib/deep": "no-declarations",
      unbuilt: "not-built",
      "unbuilt/feature": "not-built",
    });
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized declaration file only blocks the project that requests it", () => {
  assert.equal(MAX_CHECKER_READ_BYTES, 64 * 1024 * 1024);
  const root = makeProject({
    "package.json": JSON.stringify({ name: "two-projects" }),
    "packages/a/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "packages/a/src/index.ts":
      'import type { Huge } from "huge-pkg";\nexport const a: Huge = null as any;\n',
    "packages/b/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "packages/b/src/index.ts": "export const b = 1;\n",
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const bigDecl = path.join(root, "node_modules/huge-pkg/index.d.ts");
    const configA = path.join(root, "packages/a/tsconfig.json");
    const configB = path.join(root, "packages/b/tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [configA, configB] });
    const projA = snapshot.getProject(configA);
    const projB = snapshot.getProject(configB);
    const opts = {
      refusedFiles: [],
      oversizedFiles: [{ file: bigDecl, size: MAX_CHECKER_READ_BYTES + 1 }],
    };
    const stateA = projectState(root, projA, "auto", opts);
    const stateB = projectState(root, projB, "auto", opts);
    assert.equal(stateA.status, "unavailable");
    assert.equal(stateA.reason_code, "blocking-diagnostics");
    assert.ok(
      stateA.blocking_diagnostics?.some(
        (d) => d.message.includes("64 MiB") && d.file?.includes("huge-pkg/index.d.ts"),
      ),
      `expected 64 MiB diagnostic on project a, got: ${JSON.stringify(stateA.blocking_diagnostics)}`,
    );
    assert.equal(stateB.status, "complete");
    assert.equal(stateB.reason_code, null);
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("a JavaScript extension names an oversized or refused TypeScript file", () => {
  const outside = makeProject({ "ext.ts": "export type Ext = number;\n" });
  const root = makeProject({
    "package.json": JSON.stringify({ name: "js-extension", type: "module" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "nodenext",
        // Keeps `script.ts`, which has no import or export, a script.
        moduleDetection: "legacy",
        skipLibCheck: true,
        paths: { "@gen/*": ["./generated/*"] },
      },
      files: ["src/index.ts"],
    }),
    "src/huge.d.ts": "export type Huge = number;\n",
    "src/legacy.d.cts": "export type Legacy = number;\n",
    "src/script.ts": "const notAModule = 1;\n",
    // A sibling with a longer name is not the target of `./script.js`.
    "src/script.big.d.ts": "export type Big = number;\n",
    "generated/api.d.mts": "export type Api = number;\n",
    "src/index.ts": [
      'import type { Huge } from "./huge.js";',
      'import type { Legacy } from "./legacy.cjs";',
      'import type { Api } from "@gen/api.mjs";',
      'import type { Ext } from "./ext.js";',
      'import type { S } from "./script.js";',
      'import type { Big } from "./script.big.js";',
      "export const all: [Huge, Legacy, Api, Ext, S, Big] = null as any;",
    ].join("\n"),
  });
  symlinkSync(path.join(outside, "ext.ts"), path.join(root, "src/ext.ts"));
  for (const file of [
    "src/huge.d.ts",
    "src/legacy.d.cts",
    "src/script.big.d.ts",
    "generated/api.d.mts",
  ]) {
    truncateSync(path.join(root, file), MAX_CHECKER_READ_BYTES + 1);
  }
  try {
    const [project] = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "src/index.ts",
            absolutePath: path.join(root, "src/index.ts"),
            name: "all",
            line: 7,
          },
        },
      ],
    }).projectResults;
    assert.deepEqual(project.unresolved_requests.causes, {
      "not-a-module": 1,
      "out-of-scope": 1,
      "too-large": 4,
    });
    assert.equal(project.status, "unavailable");
    assert.equal(project.blocking_diagnostic_count, 4);
  } finally {
    rmSync(root, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

test("wildcard paths aliases expand literally to the oversized target", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "alias-oversized" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        paths: { "@gen/*/types": ["./generated/*/index"] },
      },
      include: ["src"],
    }),
    "src/index.ts": [
      'import type { A } from "@gen/api/types";',
      'import type { B } from "@gen/$$route/types";',
      'import type { C } from "@gen/other/types";',
      "export const all: [A, B, C] = null as any;",
    ].join("\n"),
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const config = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [config] });
    const oversizedFiles = ["api", "$$route"].map((name) => ({
      file: path.join(root, "generated", name, "index.d.ts"),
      size: MAX_CHECKER_READ_BYTES + 1,
    }));
    const state = projectState(root, snapshot.getProject(config), "auto", {
      refusedFiles: [],
      oversizedFiles,
    });
    assert.deepEqual(state.unresolved_requests.causes, { "not-found": 1, "too-large": 2 });
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("read scope clears oversized state when file shrinks or disappears", () => {
  const root = makeProject({
    "big.d.ts": "",
  });
  const bigFile = path.join(root, "big.d.ts");
  try {
    truncateSync(bigFile, MAX_CHECKER_READ_BYTES + 1024);
    const scope = createReadScope(root);
    assert.equal(scope.readable(bigFile), false);
    assert.equal(scope.oversizedFiles().length, 1);

    // Shrink below limit and reset cache for next revision.
    truncateSync(bigFile, 128);
    scope.startRevision();
    scope.reset();
    assert.equal(scope.oversizedFiles().length, 0);
    assert.equal(scope.readable(bigFile), true);

    // Grow again, then delete the file.
    truncateSync(bigFile, MAX_CHECKER_READ_BYTES + 1024);
    scope.reset();
    assert.equal(scope.readable(bigFile), false);
    assert.equal(scope.oversizedFiles().length, 1);

    rmSync(bigFile);
    scope.reset();
    assert.equal(scope.oversizedFiles().length, 0);
    assert.equal(scope.readable(bigFile), true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("warnings select reportable specifiers before 5-sample cap and do not suppress on refused files", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "warn-order" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "src/index.ts": [
      'import { a } from "a-refused";',
      'import { b } from "b-refused";',
      'import { c } from "c-refused";',
      'import { d } from "d-refused";',
      'import { e } from "e-refused";',
      'import { z } from "z-missing";',
      "export const all = [a, b, c, d, e, z];",
    ].join("\n"),
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const config = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [config] });
    const project = snapshot.getProject(config);
    const refusedFiles = ["a-refused", "b-refused", "c-refused", "d-refused", "e-refused"].map(
      (name) => ({ file: `/outside/node_modules/${name}/index.d.ts`, name }),
    );
    const state = projectState(root, project, "auto", { refusedFiles, oversizedFiles: [] });
    // First 5 samples are all out-of-scope; warning must still name z-missing (never "()").
    assert.equal(state.unresolved_requests.samples.length, 5);
    assert.ok(state.unresolved_requests.samples.every((sample) => sample.cause === "out-of-scope"));
    const warnings = unresolvedRequestWarnings([state]);
    assert.equal(warnings.length, 1);
    assert.ok(warnings[0].includes("z-missing"), `got: ${warnings[0]}`);
    assert.ok(!warnings[0].includes("()"), `got: ${warnings[0]}`);
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }

  // When a project has both an out-of-scope refused file and a not-installed package,
  // semantic analysis emits the unresolved warning instead of suppressing it.
  const outside = makeProject({
    "node_modules/ext-pkg/package.json": JSON.stringify({
      name: "ext-pkg",
      types: "index.d.ts",
    }),
    "node_modules/ext-pkg/index.d.ts": "export type Ext = number;\n",
  });
  const combined = makeProject({
    "package.json": JSON.stringify({ name: "refused-and-missing" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true },
      include: ["src"],
    }),
    "src/index.ts": [
      'import type { Ext } from "ext-pkg";',
      'import type { Missing } from "missing-pkg";',
      "export const val: [Ext, Missing] = null as any;",
    ].join("\n"),
  });
  try {
    mkdirSync(path.join(combined, "node_modules"), { recursive: true });
    symlinkSync(
      path.join(outside, "node_modules/ext-pkg"),
      path.join(combined, "node_modules/ext-pkg"),
    );
    const response = analyzeSemanticQueries({
      root: combined,
      projects: [],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "src/index.ts",
            absolutePath: path.join(combined, "src/index.ts"),
            name: "val",
            line: 3,
          },
        },
      ],
    });
    assert.ok(
      response.warnings.some((w) => w.includes("missing-pkg")),
      `expected unresolved warning for missing-pkg alongside refused warning, got: ${JSON.stringify(response.warnings)}`,
    );
  } finally {
    rmSync(outside, { recursive: true, force: true });
    rmSync(combined, { recursive: true, force: true });
  }
});

test("commented dynamic import, import type, and require expressions are detected as unresolved requests", () => {
  const root = realpathSync.native(
    makeProject({
      "package.json": JSON.stringify({ name: "commented-dynamic" }),
      "tsconfig.json": JSON.stringify({
        compilerOptions: {
          strict: true,
          module: "nodenext",
          noEmit: true,
          allowJs: true,
          checkJs: true,
          skipLibCheck: true,
          types: [],
        },
        include: ["src"],
      }),
      "src/store.ts": "export class Store {\n  flush(): number {\n    return 1;\n  }\n}\n",
      "src/index.ts": [
        'export const a = import /* lazy */ ("../dist/node.js").then((m) => new m.Store().flush());',
        'export const b = import // lazy\n ("../dist/line.js");',
        'export type C = import /* lazy */ ("../dist/type.js").Store;',
      ].join("\n"),
      "src/legacy.cjs": 'module.exports = require /* lazy */ ("../dist/cjs.js");\n',
    }),
  );
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "class_method",
            declarationKind: "class_method",
            namespace: "value",
            file: "src/store.ts",
            absolutePath: path.join(root, "src/store.ts"),
            localName: "flush",
            exportedName: "flush",
            owner: "Store",
            line: 2,
            col: 2,
          },
        },
      ],
    });
    const [project] = response.projectResults;
    assert.ok(project.unresolved_requests, "expected unresolved_requests");
    assert.equal(project.unresolved_requests.count, 4);
    assert.deepEqual(
      project.unresolved_requests.samples.map((sample) => sample.specifier),
      ["../dist/line.js", "../dist/node.js", "../dist/type.js", "../dist/cjs.js"],
    );
    assert.deepEqual(response.results[0].data.edit_blockers, ["unresolved-types"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized package subpath does not contaminate another project importing a different subpath", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "shared-pkg-subpaths" }),
    "node_modules/lib/package.json": JSON.stringify({
      name: "lib",
      exports: {
        "./huge": "./huge.d.ts",
        "./other": "./other.d.ts",
      },
    }),
    "node_modules/lib/huge.d.ts": "export type Huge = number;\n",
    "node_modules/lib/other.d.ts": "export type Other = number;\n",
    "packages/a/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true, types: [] },
      include: ["src"],
    }),
    "packages/a/src/index.ts":
      'import type { Huge } from "lib/huge";\nexport const a: Huge = null as any;\n',
    "packages/b/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true, types: [] },
      include: ["src"],
    }),
    "packages/b/src/index.ts":
      'import type { Missing } from "lib/missing";\nexport const b: Missing = null as any;\n',
  });
  truncateSync(path.join(root, "node_modules/lib/huge.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const configA = path.join(root, "packages/a/tsconfig.json");
    const configB = path.join(root, "packages/b/tsconfig.json");
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: configA }, { absolutePath: configB }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "packages/b/src/index.ts",
            absolutePath: path.join(root, "packages/b/src/index.ts"),
            name: "b",
            line: 2,
          },
        },
      ],
    });
    const stateA = response.projectResults.find((p) => p.config === "packages/a/tsconfig.json");
    const stateB = response.projectResults.find((p) => p.config === "packages/b/tsconfig.json");
    assert.equal(stateA.status, "unavailable");
    assert.deepEqual(stateA.unresolved_requests.causes, { "too-large": 1 });
    assert.ok(stateA.blocking_diagnostics.some((d) => d.file?.includes("lib/huge.d.ts")));

    assert.equal(stateB.status, "complete");
    assert.deepEqual(stateB.unresolved_requests.causes, { "not-found": 1 });
    assert.equal(stateB.blocking_diagnostic_count, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized package in one project node_modules does not contaminate another project", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "isolated-node-modules" }),
    "packages/a/node_modules/lib/package.json": JSON.stringify({
      name: "lib",
      types: "index.d.ts",
    }),
    "packages/a/node_modules/lib/index.d.ts": "export type Huge = number;\n",
    "packages/a/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true, types: [] },
      include: ["src"],
    }),
    "packages/a/src/index.ts":
      'import type { Huge } from "lib";\nexport const a: Huge = null as any;\n',
    "packages/b/tsconfig.json": JSON.stringify({
      compilerOptions: { strict: true, module: "nodenext", skipLibCheck: true, types: [] },
      include: ["src"],
    }),
    "packages/b/src/index.ts":
      'import type { Missing } from "lib";\nexport const b: Missing = null as any;\n',
  });
  truncateSync(
    path.join(root, "packages/a/node_modules/lib/index.d.ts"),
    MAX_CHECKER_READ_BYTES + 1,
  );
  try {
    const configA = path.join(root, "packages/a/tsconfig.json");
    const configB = path.join(root, "packages/b/tsconfig.json");
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: configA }, { absolutePath: configB }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "packages/b/src/index.ts",
            absolutePath: path.join(root, "packages/b/src/index.ts"),
            name: "b",
            line: 2,
          },
        },
      ],
    });
    const stateA = response.projectResults.find((p) => p.config === "packages/a/tsconfig.json");
    const stateB = response.projectResults.find((p) => p.config === "packages/b/tsconfig.json");
    assert.equal(stateA.status, "unavailable");
    assert.deepEqual(stateA.unresolved_requests.causes, { "too-large": 1 });

    assert.equal(stateB.status, "complete");
    assert.deepEqual(stateB.unresolved_requests.causes, { "not-installed": 1 });
    assert.equal(stateB.blocking_diagnostic_count, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized declaration behind typesVersions blocks the requesting project", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "types-versions-oversized" }),
    "node_modules/ver-pkg/package.json": JSON.stringify({
      name: "ver-pkg",
      types: "index.d.ts",
      typesVersions: {
        "*": {
          "*": ["v7/*"],
        },
      },
    }),
    "node_modules/ver-pkg/v7/index.d.ts": "export type V7 = number;\n",
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "src/index.ts": 'import type { V7 } from "ver-pkg";\nexport const x: V7 = null as any;\n',
  });
  truncateSync(path.join(root, "node_modules/ver-pkg/v7/index.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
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
    const [project] = response.projectResults;
    assert.equal(project.status, "unavailable");
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 1 });
    assert.ok(project.blocking_diagnostics.some((d) => d.file?.includes("ver-pkg/v7/index.d.ts")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized subpath does not prefix-match a shorter subpath or sibling extension", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "overlapping-subpaths" }),
    "node_modules/lib/package.json": JSON.stringify({ name: "lib" }),
    "node_modules/lib/foo/huge.d.ts": "export type Huge = number;\n",
    "node_modules/lib/foo.extra.d.ts": "export type Extra = number;\n",
    "packages/a/tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "packages/a/src/index.ts": [
      'import type { Huge } from "lib/foo/huge";',
      'import type { Extra } from "lib/foo.extra";',
      "export const a: [Huge, Extra] = null as any;",
    ].join("\n"),
    "packages/b/tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "packages/b/src/index.ts":
      'import type { Foo } from "lib/foo";\nexport const b: Foo = null as any;\n',
  });
  truncateSync(path.join(root, "node_modules/lib/foo/huge.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  truncateSync(path.join(root, "node_modules/lib/foo.extra.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const configA = path.join(root, "packages/a/tsconfig.json");
    const configB = path.join(root, "packages/b/tsconfig.json");
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: configA }, { absolutePath: configB }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "packages/b/src/index.ts",
            absolutePath: path.join(root, "packages/b/src/index.ts"),
            name: "b",
            line: 2,
          },
        },
      ],
    });
    const stateA = response.projectResults.find((p) => p.config === "packages/a/tsconfig.json");
    const stateB = response.projectResults.find((p) => p.config === "packages/b/tsconfig.json");
    assert.equal(stateA.status, "unavailable");
    assert.deepEqual(stateA.unresolved_requests.causes, { "too-large": 2 });

    assert.equal(stateB.status, "complete");
    assert.equal(stateB.blocking_diagnostic_count, 0);
    assert.notEqual(stateB.unresolved_requests.causes["too-large"], 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("inactive typesVersions ranges and overridden wildcards do not contaminate oversized attribution", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "types-versions-precedence" }),
    "node_modules/lib/package.json": JSON.stringify({
      name: "lib",
      typesVersions: {
        "<5": {
          foo: ["legacy/huge.d.ts"],
        },
        "*": {
          foo: ["v7/exact.d.ts"],
          "*": ["v7/*"],
        },
      },
    }),
    "node_modules/lib/legacy/huge.d.ts": "export type Legacy = number;\n",
    "node_modules/lib/v7/foo.d.ts": "export type Wildcard = number;\n",
    "packages/a/tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "packages/a/src/index.ts": [
      'import type { Legacy } from "lib/legacy/huge";',
      'import type { Wildcard } from "lib/v7/foo";',
      "export const a: [Legacy, Wildcard] = null as any;",
    ].join("\n"),
    "packages/b/tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "packages/b/src/index.ts":
      'import type { Foo } from "lib/foo";\nexport const b: Foo = null as any;\n',
  });
  truncateSync(path.join(root, "node_modules/lib/legacy/huge.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  truncateSync(path.join(root, "node_modules/lib/v7/foo.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const configA = path.join(root, "packages/a/tsconfig.json");
    const configB = path.join(root, "packages/b/tsconfig.json");
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: configA }, { absolutePath: configB }],
      evidenceLimit: 10,
      queries: [
        {
          id: 1,
          operation: "symbol-use",
          symbol: {
            kind: "export",
            file: "packages/b/src/index.ts",
            absolutePath: path.join(root, "packages/b/src/index.ts"),
            name: "b",
            line: 2,
          },
        },
      ],
    });
    const stateA = response.projectResults.find((p) => p.config === "packages/a/tsconfig.json");
    const stateB = response.projectResults.find((p) => p.config === "packages/b/tsconfig.json");
    assert.equal(stateA.status, "unavailable");
    assert.deepEqual(stateA.unresolved_requests.causes, { "too-large": 2 });

    assert.equal(stateB.status, "complete");
    assert.equal(stateB.blocking_diagnostic_count, 0);
    assert.notEqual(stateB.unresolved_requests.causes["too-large"], 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("relative directory specifier with oversized package.json types entry blocks the project", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "relative-dir-pkg" }),
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "src/folder/package.json": JSON.stringify({ types: "defs.d.ts" }),
    "src/folder/defs.d.ts": "export type Def = number;\n",
    "src/index.ts": 'import type { Def } from "./folder";\nexport const x: Def = null as any;\n',
  });
  truncateSync(path.join(root, "src/folder/defs.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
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
    const [project] = response.projectResults;
    assert.equal(project.status, "unavailable");
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 1 });
    assert.ok(project.blocking_diagnostics.some((d) => d.file?.includes("src/folder/defs.d.ts")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("oversized typesVersions declaration still blocks when resolvePackageJsonExports is false", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "disable-exports" }),
    "node_modules/ver-pkg/package.json": JSON.stringify({
      name: "ver-pkg",
      exports: { ".": "./dist/missing.d.ts" },
      types: "index.d.ts",
      typesVersions: {
        "*": {
          "*": ["v7/*"],
        },
      },
    }),
    "node_modules/ver-pkg/v7/index.d.ts": "export type V7 = number;\n",
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        resolvePackageJsonExports: false,
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "src/index.ts": 'import type { V7 } from "ver-pkg";\nexport const x: V7 = null as any;\n',
  });
  truncateSync(path.join(root, "node_modules/ver-pkg/v7/index.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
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
    const [project] = response.projectResults;
    assert.equal(project.status, "unavailable");
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 1 });
    assert.ok(project.blocking_diagnostics.some((d) => d.file?.includes("ver-pkg/v7/index.d.ts")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("typesVersions supports hyphen ranges and preserves declaration order on equal prefix length", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "types-versions-hyphen-and-order" }),
    "node_modules/hyphen-pkg/package.json": JSON.stringify({
      name: "hyphen-pkg",
      types: "index.d.ts",
      typesVersions: {
        "5 - 8": {
          "*": ["v5to8/*"],
        },
        "*": {
          "*": ["fallback/*"],
        },
      },
    }),
    "node_modules/hyphen-pkg/v5to8/index.d.ts": "export type Hyphen = number;\n",
    "node_modules/order-pkg/package.json": JSON.stringify({
      name: "order-pkg",
      typesVersions: {
        "*": {
          "*": ["first/*"],
          "*oo": ["second/foo.d.ts"],
        },
      },
    }),
    "node_modules/order-pkg/first/foo.d.ts": "export type First = number;\n",
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "src/index.ts": [
      'import type { Hyphen } from "hyphen-pkg";',
      'import type { First } from "order-pkg/foo";',
      "export const x: [Hyphen, First] = null as any;",
    ].join("\n"),
  });
  truncateSync(
    path.join(root, "node_modules/hyphen-pkg/v5to8/index.d.ts"),
    MAX_CHECKER_READ_BYTES + 1,
  );
  truncateSync(
    path.join(root, "node_modules/order-pkg/first/foo.d.ts"),
    MAX_CHECKER_READ_BYTES + 1,
  );
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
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
            line: 3,
          },
        },
      ],
    });
    const [project] = response.projectResults;
    assert.equal(project.status, "unavailable");
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 2 });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("nested and relative directory package.json ignores exports and uses types", () => {
  const root = makeProject({
    "package.json": JSON.stringify({ name: "dir-pkg-ignores-exports" }),
    "node_modules/lib/package.json": JSON.stringify({ name: "lib" }),
    "node_modules/lib/folder/package.json": JSON.stringify({
      types: "defs.d.ts",
      exports: "./other.d.ts",
    }),
    "node_modules/lib/folder/defs.d.ts": "export type NestedDef = number;\n",
    "src/folder/package.json": JSON.stringify({
      types: "defs.d.ts",
      exports: "./other.d.ts",
    }),
    "src/folder/defs.d.ts": "export type RelDef = number;\n",
    "tsconfig.json": JSON.stringify({
      compilerOptions: {
        strict: true,
        module: "esnext",
        moduleResolution: "bundler",
        skipLibCheck: true,
        types: [],
      },
      include: ["src"],
    }),
    "src/index.ts": [
      'import type { NestedDef } from "lib/folder";',
      'import type { RelDef } from "./folder";',
      "export const x: [NestedDef, RelDef] = null as any;",
    ].join("\n"),
  });
  truncateSync(path.join(root, "node_modules/lib/folder/defs.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  truncateSync(path.join(root, "src/folder/defs.d.ts"), MAX_CHECKER_READ_BYTES + 1);
  try {
    const response = analyzeSemanticQueries({
      root,
      projects: [{ absolutePath: path.join(root, "tsconfig.json") }],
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
            line: 3,
          },
        },
      ],
    });
    const [project] = response.projectResults;
    assert.equal(project.status, "unavailable");
    assert.deepEqual(project.unresolved_requests.causes, { "too-large": 2 });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the package lookup stays between the importing directory and the root", () => {
  const base = makeProject({
    "node_modules/dep/package.json": "{}",
    "root/node_modules/own/package.json": "{}",
    "root/src/a.ts": "",
    "sibling/src/a.ts": "",
  });
  try {
    const root = path.join(base, "root");
    const find = (from, name) => findInstalledPackageDir(path.join(base, from), root, name);
    assert.equal(find("root/src", "own"), path.join(root, "node_modules", "own"));
    assert.equal(find("root/src", "dep"), null);
    assert.equal(find("sibling/src", "dep"), null, "no climb from outside the root");
    // The checker names a file by its real path when the root is a link.
    const link = path.join(base, "link");
    symlinkSync(root, link, "junction");
    const realRoot = realpathSync(root);
    assert.equal(
      findInstalledPackageDir(path.join(realRoot, "src"), link, "own"),
      path.join(realRoot, "node_modules", "own"),
    );
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});

test("a manifest read refuses a large file, a directory and a link out of the root", () => {
  const base = makeProject({
    "outside/package.json": '{"name":"outside"}',
    "root/package.json": '{"name":"own"}',
    "root/large.json": '{"name":"large"}'.padEnd(MAX_CONFIG_DOCUMENT_BYTES + 1, " "),
  });
  try {
    const root = path.join(base, "root");
    symlinkSync(path.join(base, "outside"), path.join(root, "linked"), "junction");
    assert.deepEqual(readJsonQuiet(path.join(root, "package.json"), root), { name: "own" });
    assert.equal(readJsonQuiet(path.join(root, "large.json"), root), null);
    assert.equal(readJsonQuiet(root, root), null);
    assert.equal(readJsonQuiet(path.join(root, "linked", "package.json"), root), null);
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});

test("an ESM or CommonJS declaration file without exports is not a module", () => {
  const root = makeProject({
    "tsconfig.json": JSON.stringify({
      compilerOptions: { module: "esnext", moduleResolution: "bundler", strict: true },
      include: ["src"],
    }),
    "src/index.ts": [
      'import { a } from "./esm.mjs";',
      'import { b } from "./common.cjs";',
      "export const c = [a, b];",
      "",
    ].join("\n"),
    "src/esm.d.mts": "declare const a: number;\n",
    "src/common.d.cts": "declare const b: number;\n",
  });
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    const config = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [config] });
    const state = projectState(root, snapshot.getProject(config), "auto");
    assert.deepEqual(state.unresolved_requests?.causes, { "not-a-module": 2 });
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("the cause of a request does not tell whether a file outside the root exists", () => {
  const base = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "fallow-probe-scope-")));
  let api;
  let snapshot;
  try {
    const root = path.join(base, "root");
    for (const [file, text] of Object.entries({
      "outside/present.txt": "",
      "root/tsconfig.json": JSON.stringify({ include: ["src"] }),
      "root/node_modules/present/package.json": '{"main":"../../../outside/present.txt"}',
      "root/node_modules/absent/package.json": '{"main":"../../../outside/absent.txt"}',
      "root/src/main.ts": [
        'export { a } from "../../outside/present.txt";',
        'export { b } from "../../outside/absent.txt";',
        'export { c } from "present";',
        'export { d } from "absent";',
      ].join("\n"),
    })) {
      mkdirSync(path.dirname(path.join(base, file)), { recursive: true });
      writeFileSync(path.join(base, file), text);
    }
    const config = path.join(root, "tsconfig.json");
    api = createApi({ cwd: root });
    snapshot = api.updateSnapshot({ openProjects: [config] });
    const state = projectState(root, snapshot.getProject(config), "auto", {
      refusedFiles: [],
      oversizedFiles: [],
    });
    assert.deepEqual(state.unresolved_requests.causes, { "not-built": 2, "not-found": 2 });
  } finally {
    snapshot?.dispose();
    api?.close();
    rmSync(base, { recursive: true, force: true });
  }
});
