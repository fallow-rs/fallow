import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs, { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { createApi } from "../src/backend.mjs";

import { projectState } from "../src/project-state.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES } from "../src/regular-file.mjs";

const createRoot = () => mkdtempSync(path.join(tmpdir(), "fallow-project-state-"));

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const projectConfig = ({ skipLibCheck = true } = {}) =>
  JSON.stringify({
    compilerOptions: {
      allowArbitraryExtensions: true,
      module: "ESNext",
      moduleResolution: "Bundler",
      skipLibCheck,
      strict: true,
    },
    include: ["src/**/*.ts"],
  });

const AMBIENT_SVELTE_MODULE = `declare module "*.svelte" {
  const component: unknown;
  export default component;
}
`;

const inspectProject = (files, configOptions) => {
  const root = createRoot();
  const api = createApi();
  let snapshot;
  try {
    write(root, "tsconfig.json", projectConfig(configOptions));
    write(root, "src/svelte.d.ts", AMBIENT_SVELTE_MODULE);
    write(
      root,
      "src/button.svelte",
      '<script lang="ts" module>export const buttonVariants = "";</script>\n',
    );
    Object.entries(files).forEach(([fileName, contents]) => write(root, fileName, contents));
    const configFileName = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [configFileName] });
    const project = snapshot.getProject(configFileName);
    assert.ok(project, "expected TypeScript-Go to open the fixture project");
    const state = projectState(root, project, "explicit");
    return {
      status: state.status,
      reasonCode: state.reason_code,
      blockingDiagnosticCount: state.blocking_diagnostic_count,
      blockingDiagnostics: state.blocking_diagnostics,
    };
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
};

const EXTERNAL_BIND_DIAGNOSTIC = {
  "node_modules/external/index.d.ts": "export const arguments: never;\n",
  "node_modules/external/package.json": JSON.stringify({
    name: "external",
    type: "module",
    types: "index.d.ts",
  }),
};

test("classifies unresolved named Svelte imports despite external declaration diagnostics", () => {
  const state = inspectProject({
    ...EXTERNAL_BIND_DIAGNOSTIC,
    "src/index.ts": [
      'import "external";',
      'import Button, { buttonVariants, type ButtonProps } from "./button.svelte";',
      "export { Button, buttonVariants, type ButtonProps };",
      "",
    ].join("\n"),
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "svelte-virtual-module-exports");
  assert.equal(state.blockingDiagnosticCount, 0);
});

test("classifies unresolved named Svelte re-exports", () => {
  const state = inspectProject({
    "src/index.ts":
      'export { default as Button, buttonVariants, type ButtonProps } from "./button.svelte";\n',
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "svelte-virtual-module-exports");
});

test("classifies unproven Svelte export stars", () => {
  const state = inspectProject({
    "src/index.ts": 'export * from "./button.svelte";\n',
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "svelte-virtual-module-exports");
});

test("keeps external declaration diagnostics blocking without a Svelte named-export gap", () => {
  const state = inspectProject({
    ...EXTERNAL_BIND_DIAGNOSTIC,
    "src/index.ts": [
      'import "external";',
      'import Button from "./button.svelte";',
      "export { Button };",
      "",
    ].join("\n"),
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
});

const externalPackage = (declaration) => ({
  "node_modules/external/index.d.ts": declaration,
  "node_modules/external/package.json": JSON.stringify({
    name: "external",
    type: "module",
    types: "index.d.ts",
  }),
});

const IDENTICAL_DUPLICATE = [
  "type Pick2<A, B> = A;",
  "export type Options = Pick2<{ a: string }, { b: string }>;",
  "export type Options = Pick2<{ a: string }, { b: string }>;",
  "export declare const value: number;",
  "",
].join("\n");

// Two aliases with different targets: a project call through `choose` binds
// to the members of one class or the other, depending on the alias order.
const CONFLICTING_DUPLICATE = [
  "type Target<A, B> = A;",
  "type Target<A, B> = B;",
  "export declare function choose<A, B>(a: A, b: B): Target<A, B>;",
  "export declare const value: number;",
  "",
].join("\n");

const IMPORTS_EXTERNAL = { "src/index.ts": 'export { value } from "external";\n' };

const CALLS_CHOOSE = {
  "src/index.ts": [
    'import { choose } from "external";',
    "export class A { run() {} }",
    "export class B { run() {} }",
    "choose(new A(), new B()).run();",
    "",
  ].join("\n"),
};

// `cloudflare@5.2.0` declares `FileFromPathOptions` two times with the same
// text. `tsc` does not report it under `skipLibCheck`
// (https://github.com/fallow-rs/fallow/issues/6367).
test("ignores identical duplicate declarations in a dependency under skipLibCheck", () => {
  const state = inspectProject({
    ...externalPackage(IDENTICAL_DUPLICATE),
    ...IMPORTS_EXTERNAL,
  });

  assert.equal(state.status, "complete");
  assert.equal(state.reasonCode, null);
  assert.equal(state.blockingDiagnosticCount, 0);
});

test("keeps identical dependency duplicates blocking without skipLibCheck", () => {
  const state = inspectProject(
    { ...externalPackage(IDENTICAL_DUPLICATE), ...IMPORTS_EXTERNAL },
    { skipLibCheck: false },
  );

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
});

test("keeps conflicting duplicate declarations in a dependency blocking", () => {
  const state = inspectProject({
    ...externalPackage(CONFLICTING_DUPLICATE),
    ...CALLS_CHOOSE,
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
});

test("keeps identical duplicates in a dependency global scope blocking", () => {
  const state = inspectProject({
    ...externalPackage(
      [
        "declare global {",
        "  type Shared = { a: string };",
        "  type Shared = { a: string };",
        "}",
        "export declare const value: number;",
        "",
      ].join("\n"),
    ),
    ...IMPORTS_EXTERNAL,
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
});

test("keeps external declaration syntax diagnostics blocking under skipLibCheck", () => {
  const state = inspectProject({
    ...externalPackage("export declare const value: number = ;\nexport type = ;\n"),
    ...IMPORTS_EXTERNAL,
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
});

test("keeps project declaration bind diagnostics blocking under skipLibCheck", () => {
  const state = inspectProject({
    "src/options.d.ts": IDENTICAL_DUPLICATE,
    "src/index.ts": 'import type { Options } from "./options";\nexport type Local = Options;\n',
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
  assert.deepEqual(state.blockingDiagnostics, [
    {
      kind: "bind",
      file: "src/options.d.ts",
      line: 2,
      code: 2300,
      message: "Duplicate identifier 'Options'.",
    },
    {
      kind: "bind",
      file: "src/options.d.ts",
      line: 3,
      code: 2300,
      message: "Duplicate identifier 'Options'.",
    },
  ]);
});

test("does not treat a partial ambient Svelte export set as proven", () => {
  const state = inspectProject({
    "src/svelte.d.ts": [
      'declare module "*.svelte" {',
      "  export const known: string;",
      "  const component: unknown;",
      "  export default component;",
      "}",
      "",
    ].join("\n"),
    "src/index.ts": 'export * from "./button.svelte";\n',
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "svelte-virtual-module-exports");
});

test("classifies unproven Svelte namespace re-exports", () => {
  const state = inspectProject({
    "src/index.ts": 'export * as button from "./button.svelte";\n',
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "svelte-virtual-module-exports");
});

test("keeps declaration-backed named Svelte targets complete", () => {
  const state = inspectProject({
    "src/button.d.svelte.ts": [
      "export declare const buttonVariants: string;",
      "export interface ButtonProps { disabled?: boolean }",
      "declare const Button: unknown;",
      "export default Button;",
      "",
    ].join("\n"),
    "src/index.ts":
      'export { default as Button, buttonVariants, type ButtonProps } from "./button.svelte";\n',
  });

  assert.equal(state.status, "complete");
  assert.equal(state.reasonCode, null);
});

test("keeps declaration-backed Svelte export stars complete", () => {
  const state = inspectProject({
    "src/button.d.svelte.ts": [
      "export declare const buttonVariants: string;",
      "declare const Button: unknown;",
      "export default Button;",
      "",
    ].join("\n"),
    "src/index.ts": 'export * from "./button.svelte";\n',
  });

  assert.equal(state.status, "complete");
  assert.equal(state.reasonCode, null);
});

test("keeps declaration-backed default-only Svelte namespace exports complete", () => {
  const state = inspectProject({
    "src/button.d.svelte.ts": ["declare const Button: unknown;", "export default Button;", ""].join(
      "\n",
    ),
    "src/index.ts": 'export * as button from "./button.svelte";\n',
  });

  assert.equal(state.status, "complete");
  assert.equal(state.reasonCode, null);
});

test("prioritizes project-local structural diagnostics over Svelte gaps", () => {
  const state = inspectProject({
    "src/index.ts": [
      "export const arguments = 1;",
      'export { buttonVariants } from "./button.svelte";',
      "",
    ].join("\n"),
  });

  assert.equal(state.status, "unavailable");
  assert.equal(state.reasonCode, "blocking-diagnostics");
  assert.ok(state.blockingDiagnosticCount > 0);
});

test("names a file outside every tsconfig as the inferred project", () => {
  const root = createRoot();
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    write(root, "loose.ts", "export const loose = 1;\n");
    const fileName = path.join(root, "loose.ts");
    snapshot = api.updateSnapshot({ openFiles: [fileName] });
    const state = projectState(root, snapshot.getDefaultProjectForFile(fileName), "auto");
    assert.equal(state.config, "<inferred>");
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

const sharedExtendsChain = (root, length, lastConfig) => {
  const name = (index) => `c${String(index).padStart(2, "0")}.json`;
  write(
    root,
    "tsconfig.json",
    JSON.stringify({ extends: [`./${name(1)}`, `./${name(1)}`], include: ["src/**/*.ts"] }),
  );
  for (let index = 1; index < length; index += 1) {
    const next = `./${name(index + 1)}`;
    write(root, name(index), JSON.stringify({ extends: [next, next] }));
  }
  write(root, name(length), JSON.stringify(lastConfig));
  write(root, "src/index.ts", "export const value = 1;\n");
  return path.join(root, name(length));
};

// The config hash of a chain of `length` configs in which every config
// extends the next one twice, so 2^length paths reach the last config. Also
// counts the reads of the last config and the hashed text.
const sharedChainConfigHash = (length, lastConfig) => {
  const root = createRoot();
  const api = createApi({ cwd: root });
  const { readFileSync } = fs;
  const { createHash } = crypto;
  let snapshot;
  try {
    const lastFileName = sharedExtendsChain(root, length, lastConfig);
    const configFileName = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [configFileName] });
    const project = snapshot.getProject(configFileName);
    assert.ok(project, "expected TypeScript-Go to open the fixture project");
    let lastReads = 0;
    let hashedLength = 0;
    fs.readFileSync = (fileName, ...rest) => {
      if (path.resolve(String(fileName)) === lastFileName) lastReads += 1;
      return readFileSync(fileName, ...rest);
    };
    crypto.createHash = (...options) => {
      const hash = createHash(...options);
      const update = hash.update.bind(hash);
      hash.update = (data, ...rest) => {
        hashedLength += data.length;
        return update(data, ...rest);
      };
      return hash;
    };
    syncBuiltinESMExports();
    const state = projectState(root, project, "explicit");
    return { hash: state.effective_config_hash, lastReads, hashedLength };
  } finally {
    fs.readFileSync = readFileSync;
    crypto.createHash = createHash;
    syncBuiltinESMExports();
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
};

test("reads a config that many extends paths share a bounded number of times", () => {
  const plain = sharedChainConfigHash(16, { compilerOptions: { strict: true } });
  assert.ok(plain.lastReads <= 4, `the last config was read ${plain.lastReads} times`);

  const changed = sharedChainConfigHash(16, { compilerOptions: { strict: false } });
  assert.notEqual(plain.hash, changed.hash, "the hash must cover the shared base config");
});

test("hashes a large config that many extends paths share a bounded amount of text", () => {
  // 1,024 paths reach a 60 KB config, so a copy per path is 60 MB of text.
  const large = {
    fallowFixture: Array.from({ length: 2_000 }, (_, index) => `${index}`.repeat(8)),
  };
  const { hashedLength } = sharedChainConfigHash(10, large);
  assert.ok(hashedLength < 16 * 1024 * 1024, `the config hash hashed ${hashedLength} characters`);
});

test("keeps the config hash of a small config graph", () => {
  // A saved type-aware baseline stores this hash. A change of the hash form
  // makes every saved baseline incompatible, so it must be a deliberate one.
  const root = createRoot();
  const api = createApi({ cwd: root });
  let snapshot;
  try {
    write(root, "base.json", JSON.stringify({ compilerOptions: { strict: true } }));
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        extends: "./base.json",
        compilerOptions: { module: "ESNext", moduleResolution: "Bundler", skipLibCheck: true },
        include: ["src/**/*.ts"],
        references: [{ path: "./pkg" }],
      }),
    );
    write(
      root,
      "pkg/tsconfig.json",
      JSON.stringify({ extends: "../base.json", compilerOptions: { composite: true } }),
    );
    write(root, "src/index.ts", "export const value = 1;\n");
    const configFileName = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [configFileName] });
    const project = snapshot.getProject(configFileName);
    assert.ok(project, "expected TypeScript-Go to open the fixture project");
    assert.equal(
      projectState(root, project, "explicit").effective_config_hash,
      "sha256:5a0955b89850beedf81ed8df2d9aad4e24f9d6d65fbaa41cca6d28af24ed272a",
    );
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
});

test("omits blocking_diagnostics on complete and Svelte-gap projects", () => {
  const clean = inspectProject({
    "src/index.ts": "export const value = 1;\n",
  });
  assert.equal(clean.status, "complete");
  assert.equal(clean.blockingDiagnostics, undefined);

  const svelteGap = inspectProject({
    ...EXTERNAL_BIND_DIAGNOSTIC,
    "src/index.ts": [
      'import "external";',
      'import Button, { buttonVariants } from "./button.svelte";',
      "export { Button, buttonVariants };",
      "",
    ].join("\n"),
  });
  assert.equal(svelteGap.reasonCode, "svelte-virtual-module-exports");
  assert.equal(svelteGap.blockingDiagnostics, undefined);
});

test("caps blocking_diagnostics at 5 in deterministic local-first and kind-first order", () => {
  const root = createRoot();
  const fakeProject = (entries) => {
    const files = new Map();
    const registerFile = (fileName, text, external = false) => {
      files.set(fileName, {
        fileName,
        text,
        external,
        getLineAndCharacterOfPosition: (pos) => {
          const before = text.slice(0, pos);
          const lines = before.split("\n");
          return { line: lines.length - 1, character: lines[lines.length - 1].length };
        },
      });
    };
    registerFile(path.join(root, "src/alpha.ts"), "line1\nline2\n");
    registerFile(path.join(root, "src/café.ts"), "const x = ;\n");
    registerFile(
      "/opt/shared/node_modules/.pnpm/pkg@1.0.0/node_modules/@scope/pkg/index.d.ts",
      "bad\n",
      true,
    );
    return {
      id: path.join(root, "tsconfig.json"),
      configFileName: path.join(root, "tsconfig.json"),
      checker: { resolveName: () => ({}) },
      program: {
        getCompilerOptions: () => ({}),
        getConfigFileParsingDiagnostics: () => entries.config,
        getProgramDiagnostics: () => entries.program,
        getSyntacticDiagnostics: () => entries.syntactic,
        getBindDiagnostics: () => entries.bind,
        getSourceFile: (fileName) => files.get(fileName),
        getSourceFileNames: () => [...files.keys()],
        isSourceFileDefaultLibrary: () => false,
        isSourceFileFromExternalLibrary: (sourceFile) => sourceFile.external === true,
      },
    };
  };

  try {
    write(root, "tsconfig.json", JSON.stringify({ compilerOptions: {} }));
    const localAlpha = path.join(root, "src/alpha.ts");
    const localCafe = path.join(root, "src/café.ts");
    const externalPkg =
      "/opt/shared/node_modules/.pnpm/pkg@1.0.0/node_modules/@scope/pkg/index.d.ts";

    const forward = projectState(
      root,
      fakeProject({
        config: [
          {
            fileName: path.join(root, "tsconfig.json"),
            pos: -1,
            code: 5058,
            text: `The specified path '${path.join(root, "src/missing.ts")}' does not exist.\nCheck tsconfig.`,
          },
        ],
        program: [
          {
            pos: 0,
            code: 6053,
            text: `File '${externalPkg}' not found.`,
          },
        ],
        syntactic: [
          { fileName: localCafe, pos: 0, code: 1005, text: "';' expected." },
          { fileName: localAlpha, pos: 6, code: 1005, text: "Expression expected." },
          { fileName: localAlpha, pos: 999, code: 1006, text: "Out of range pos." },
        ],
        bind: [
          { fileName: externalPkg, pos: 0, code: 2300, text: "Duplicate identifier 'Ext'." },
          { fileName: localAlpha, pos: 0, code: 2300, text: "Duplicate identifier 'Local'." },
        ],
      }),
      "explicit",
    );

    const reversed = projectState(
      root,
      fakeProject({
        config: [
          {
            fileName: path.join(root, "tsconfig.json"),
            pos: -1,
            code: 5058,
            text: `The specified path '${path.join(root, "src/missing.ts")}' does not exist.\nCheck tsconfig.`,
          },
        ],
        program: [
          {
            pos: 0,
            code: 6053,
            text: `File '${externalPkg}' not found.`,
          },
        ],
        syntactic: [
          { fileName: localAlpha, pos: 999, code: 1006, text: "Out of range pos." },
          { fileName: localAlpha, pos: 6, code: 1005, text: "Expression expected." },
          { fileName: localCafe, pos: 0, code: 1005, text: "';' expected." },
        ],
        bind: [
          { fileName: localAlpha, pos: 0, code: 2300, text: "Duplicate identifier 'Local'." },
          { fileName: externalPkg, pos: 0, code: 2300, text: "Duplicate identifier 'Ext'." },
        ],
      }),
      "explicit",
    );

    assert.equal(forward.blocking_diagnostic_count, 7);
    assert.equal(forward.blocking_diagnostics.length, 5);
    assert.deepEqual(forward.blocking_diagnostics, reversed.blocking_diagnostics);
    assert.deepEqual(forward.blocking_diagnostics, [
      {
        kind: "config",
        file: "tsconfig.json",
        code: 5058,
        message: "The specified path 'src/missing.ts' does not exist. Check tsconfig.",
      },
      {
        kind: "program",
        code: 6053,
        message: "File 'node_modules/@scope/pkg/index.d.ts' not found.",
      },
      {
        kind: "syntactic",
        file: "src/alpha.ts",
        line: 2,
        code: 1005,
        message: "Expression expected.",
      },
      {
        kind: "syntactic",
        file: "src/alpha.ts",
        code: 1006,
        message: "Out of range pos.",
      },
      {
        kind: "syntactic",
        file: "src/café.ts",
        line: 1,
        code: 1005,
        message: "';' expected.",
      },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("prioritizes local bind diagnostics over external earlier-stage diagnostics and breaks line ties", () => {
  const root = createRoot();
  const extA = "/opt/store-a/node_modules/pkg/x.ts";
  const extB = "/opt/store-b/node_modules/pkg/x.ts";
  const localFile = path.join(root, "src/local.ts");
  const makeProject = (bindDiagnostics, syntacticDiagnostics) => {
    const files = new Map([
      [
        localFile,
        {
          fileName: localFile,
          text: "export const x = 1;\n",
          external: false,
          getLineAndCharacterOfPosition: () => ({ line: 0, character: 0 }),
        },
      ],
      [
        extA,
        {
          fileName: extA,
          text: "line1\nline2\nline3\n",
          external: true,
          getLineAndCharacterOfPosition: () => ({ line: 1, character: 0 }),
        },
      ],
      [
        extB,
        {
          fileName: extB,
          text: "line1\nline2\nline3\nline4\n",
          external: true,
          getLineAndCharacterOfPosition: () => ({ line: 3, character: 0 }),
        },
      ],
    ]);
    return {
      id: path.join(root, "tsconfig.json"),
      configFileName: path.join(root, "tsconfig.json"),
      checker: { resolveName: () => ({}) },
      program: {
        getCompilerOptions: () => ({}),
        getConfigFileParsingDiagnostics: () => [],
        getProgramDiagnostics: () => [],
        getSyntacticDiagnostics: () => syntacticDiagnostics,
        getBindDiagnostics: () => bindDiagnostics,
        getSourceFile: (fileName) => files.get(fileName),
        getSourceFileNames: () => [...files.keys()],
        isSourceFileDefaultLibrary: () => false,
        isSourceFileFromExternalLibrary: (sourceFile) => sourceFile.external === true,
      },
    };
  };

  try {
    write(root, "tsconfig.json", JSON.stringify({ compilerOptions: {} }));
    const localBind = { fileName: localFile, pos: 0, code: 2300, text: "Local bind error." };
    const extSynA = { fileName: extA, pos: 10, code: 1005, text: "Same error." };
    const extSynB = { fileName: extB, pos: 10, code: 1005, text: "Same error." };

    const first = projectState(root, makeProject([localBind], [extSynB, extSynA]), "explicit");
    const second = projectState(root, makeProject([localBind], [extSynA, extSynB]), "explicit");

    assert.deepEqual(first.blocking_diagnostics, second.blocking_diagnostics);
    assert.deepEqual(first.blocking_diagnostics, [
      { kind: "bind", file: "src/local.ts", line: 1, code: 2300, message: "Local bind error." },
      {
        kind: "syntactic",
        file: "node_modules/pkg/x.ts",
        line: 2,
        code: 1005,
        message: "Same error.",
      },
      {
        kind: "syntactic",
        file: "node_modules/pkg/x.ts",
        line: 4,
        code: 1005,
        message: "Same error.",
      },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("normalizes sibling, spaced, relative, Windows, UNC, deep paths and truncates at Unicode scalar boundary", () => {
  const root = createRoot();
  const sibling = path.join(path.dirname(root), "sibling/missing.ts");
  const deepPath = `/${Array.from({ length: 40 }, (_, index) => `seg${index}`).join("/")}/leaf.ts`;
  const astralMessage = `Duplicate identifier '${"a".repeat(214)}\u{10400}suffix'.`;
  const project = {
    id: path.join(root, "tsconfig.json"),
    configFileName: path.join(root, "tsconfig.json"),
    program: {
      getCompilerOptions: () => ({}),
      getConfigFileParsingDiagnostics: () => [
        { pos: 0, code: 6053, text: `File '${sibling}' not found.` },
        {
          pos: 0,
          code: 6053,
          text: "File '/Users/My Name/ext/node_modules/pkg/index.d.ts' not found.",
        },
        { pos: 0, code: 6053, text: "File 'packages/a/node_modules/pkg/missing.ts' not found." },
        {
          pos: 0,
          code: 6053,
          text: "File 'C:\\Users\\alice\\ext\\win.ts' and '\\\\server\\share\\unc.ts' missing.",
        },
        { pos: 0, code: 2300, text: `${astralMessage} (${deepPath})` },
      ],
      getProgramDiagnostics: () => [],
      getSyntacticDiagnostics: () => [],
      getBindDiagnostics: () => [],
      getSourceFile: () => undefined,
      getSourceFileNames: () => [],
      isSourceFileDefaultLibrary: () => false,
      isSourceFileFromExternalLibrary: () => false,
    },
  };

  try {
    write(root, "tsconfig.json", JSON.stringify({ compilerOptions: {} }));
    const state = projectState(root, project, "explicit");
    const messages = new Set(state.blocking_diagnostics.map((entry) => entry.message));
    assert.ok(messages.has("File '../sibling/missing.ts' not found."));
    assert.ok(messages.has("File 'node_modules/pkg/index.d.ts' not found."));
    assert.ok(messages.has("File 'packages/a/node_modules/pkg/missing.ts' not found."));
    assert.ok(messages.has("File '<external>/win.ts' and '<external>/unc.ts' missing."));
    const truncated = state.blocking_diagnostics.find((entry) => entry.code === 2300)?.message;
    assert.ok(truncated && truncated.endsWith("...") && truncated.length <= 240);
    assert.equal(truncated.isWellFormed(), true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const libraryState = (compilerOptions) => {
  const root = createRoot();
  const api = createApi();
  let snapshot;
  try {
    write(root, "tsconfig.json", JSON.stringify({ compilerOptions, files: ["index.ts"] }));
    write(root, "index.ts", "export function* count() {\n  yield 1;\n}\n");
    const configFileName = path.join(root, "tsconfig.json");
    snapshot = api.updateSnapshot({ openProjects: [configFileName] });
    return projectState(root, snapshot.getProject(configFileName), "explicit");
  } finally {
    snapshot?.dispose();
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
};

test("a program without the library files is not complete", () => {
  for (const options of [{ noLib: true }, { noLib: true, noCheck: true }]) {
    const state = libraryState(options);
    assert.equal(state.status, "unavailable");
    assert.equal(state.reason_code, "blocking-diagnostics");
    assert.deepEqual(state.blocking_diagnostics[0], {
      kind: "program",
      code: 2318,
      message: "Cannot find global type 'Array'.",
    });
  }
});

test("a library without a type that only one syntax form needs stays complete", () => {
  for (const noCheck of [false, true]) {
    assert.equal(libraryState({ lib: ["es5"], target: "es2015", noCheck }).status, "complete");
  }
});

const SCOPE_ROOT_ENV = "FALLOW_TYPE_AWARE_SCOPE_ROOT";

// The config hashes of `repo/packages/app`, whose config names the config at
// `shared` with `field`, for each text of that config in `contents`.
const sharedConfigHashes = ({ field, shared, isRepoInScope = false, contents }) => {
  const base = createRoot();
  const repo = path.join(base, "repo");
  const root = path.join(repo, "packages", "app");
  const previous = process.env[SCOPE_ROOT_ENV];
  if (isRepoInScope) process.env[SCOPE_ROOT_ENV] = repo;
  else delete process.env[SCOPE_ROOT_ENV];
  let api;
  let snapshot;
  try {
    const value = field === "references" ? [{ path: shared }] : shared;
    write(root, "tsconfig.json", JSON.stringify({ [field]: value, include: ["src/**/*.ts"] }));
    write(root, "src/index.ts", "export const value = 1;\n");
    write(root, shared, contents[0]);
    const configFileName = path.join(root, "tsconfig.json");
    api = createApi({ cwd: root });
    snapshot = api.updateSnapshot({ openProjects: [configFileName] });
    const project = snapshot.getProject(configFileName);
    return contents.map((text) => {
      write(root, shared, text);
      return projectState(root, project, "explicit").effective_config_hash;
    });
  } finally {
    if (previous === undefined) delete process.env[SCOPE_ROOT_ENV];
    else process.env[SCOPE_ROOT_ENV] = previous;
    snapshot?.dispose();
    api?.close();
    rmSync(base, { recursive: true, force: true });
  }
};

test("the config hash covers a shared config only inside the read scope", () => {
  const contents = ['{"compilerOptions":{}}', '{"compilerOptions":{"strict":true}}'];
  for (const field of ["extends", "references"]) {
    const isCovered = (shared, isRepoInScope) => {
      const [first, second] = sharedConfigHashes({ field, shared, isRepoInScope, contents });
      return first !== second;
    };
    assert.equal(isCovered("../../tsconfig.base.json", true), true, `${field} in the repository`);
    assert.equal(isCovered("../../tsconfig.base.json", false), false, `${field} above the root`);
    assert.equal(isCovered("../../../outside.json", true), false, `${field} above the repository`);
  }
});

test("the config hash skips a config above the size limit", () => {
  const isCovered = (length) => {
    const sized = (strict) => `{"compilerOptions":{"strict":${strict}}}`.padEnd(length, " ");
    const contents = [sized(true), sized(false)];
    const [first, second] = sharedConfigHashes({
      field: "extends",
      shared: "./base.json",
      contents,
    });
    return first !== second;
  };
  assert.equal(isCovered(MAX_CONFIG_DOCUMENT_BYTES), true);
  assert.equal(isCovered(MAX_CONFIG_DOCUMENT_BYTES + 1), false);
});
