import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { createLexicalModules } from "../src/lexical-modules.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const withFiles = (files, run) => {
  const root = realpathSync.native(mkdtempSync(path.join(tmpdir(), "fallow-lexical-modules-")));
  try {
    for (const [name, text] of Object.entries(files)) {
      const file = path.join(root, name);
      mkdirSync(path.dirname(file), { recursive: true });
      writeFileSync(file, text);
    }
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const EMPTY_PROGRAM = { program: { getSourceFileNames: () => [] } };

const resolver = (root, { readScope, project = EMPTY_PROGRAM } = {}) => {
  const lexicalModule = createLexicalModules(readScope);
  const sourceFile = { fileName: path.join(root, "src", "main.ts") };
  return (specifier) => {
    const found = lexicalModule(project, sourceFile, specifier);
    return found && path.relative(root, found).replaceAll(path.sep, "/");
  };
};

test("a dot in a file name is not an extension of a relative specifier", () => {
  const files = [
    "src/user.ts",
    "src/user.service.ts",
    "src/esm.d.mts",
    "src/common.d.cts",
    "src/dir/index.ts",
    "src/app.module/index.ts",
  ];
  withFiles(Object.fromEntries(files.map((file) => [file, "export {};\n"])), (root) => {
    const resolve = resolver(root);
    for (const [specifier, expected] of [
      ["./user.service", "src/user.service.ts"],
      ["./user.service.js", "src/user.service.ts"],
      ["./user.service.ts", "src/user.service.ts"],
      ["./user.js", "src/user.ts"],
      ["./user", "src/user.ts"],
      ["./user.missing", undefined],
      ["./esm.mjs", "src/esm.d.mts"],
      ["./common.cjs", "src/common.d.cts"],
      ["./dir", "src/dir/index.ts"],
      ["./app.module", "src/app.module/index.ts"],
      ["user", undefined],
    ]) {
      assert.equal(resolve(specifier), expected, specifier);
    }
  });
});

test("a relative specifier names the file that TypeScript resolves", () => {
  const files = [
    "src/foo.ts",
    "src/foo.mts",
    "src/foo.cts",
    "src/foo.js",
    "src/foo/index.ts",
    "src/index.ts",
    "src.ts",
    "src/view.ts",
    "src/view.tsx",
    "src/data.json",
  ];
  withFiles(Object.fromEntries(files.map((file) => [file, "export {};\n"])), (root) => {
    const resolve = resolver(root);
    for (const [specifier, expected] of [
      ["./foo", "src/foo.ts"],
      ["./foo.js", "src/foo.ts"],
      ["./foo.mjs", "src/foo.mts"],
      ["./foo.mts", "src/foo.mts"],
      ["./foo.cjs", "src/foo.cts"],
      ["./foo/", "src/foo/index.ts"],
      [".", "src/index.ts"],
      ["./", "src/index.ts"],
      ["./foo/..", "src/index.ts"],
      ["../src", "src.ts"],
      ["./view.jsx", "src/view.tsx"],
      ["./data.json", "src/data.json"],
    ]) {
      assert.equal(resolve(specifier), expected, specifier);
    }
    const fileName = path.join(root, "src", "foo.js").replaceAll(path.sep, "/");
    const project = { program: { getSourceFileNames: () => [fileName] } };
    assert.equal(resolver(root, { project })("./foo"), "src/foo.js", "a program file is first");
  });
});

test("a relative specifier outside the read scope resolves only to a program file", () => {
  withFiles({ "outside.ts": "export {};\n", "src/main.ts": "" }, (root) => {
    const readScope = { inScope: (file) => file.startsWith(path.join(root, "src")) };
    assert.equal(resolver(root)("../outside"), "outside.ts");
    assert.equal(resolver(root, { readScope })("../outside"), undefined);
    const fileName = path.join(root, "outside.ts").replaceAll(path.sep, "/");
    const project = { program: { getSourceFileNames: () => [fileName] } };
    assert.equal(resolver(root, { readScope, project })("../outside"), "outside.ts");
  });
});

// `User` is an export of `user.ts` and of `user.service.ts`. Only the second
// one has a use, in each form of a relative specifier.
const USES = [
  'import { User } from "./user.service";\nexport const user: User = { service: 1 };\n',
  'import { User } from "./user.service.js";\nexport const user: User = { service: 1 };\n',
  'export const user: import("./user.service").User = { service: 1 };\n',
];

const userQuery = (id, file, col = 17) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: file,
    namespace: "type",
    declaration_kind: "export",
    exported_name: "User",
    local_name: "User",
    line: 1,
    col,
  },
  framework_contracts: [],
});

const assertionsOf = (root, queries) =>
  analyzeSemanticQueries(
    parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      queries,
    }),
  ).results.map(({ assertion }) => assertion);

const BARREL_IMPL = "export interface User { id: number }\n";

test("a use through a barrel counts when a sibling file has a similar name", () => {
  const user = "export const user: User = { id: 1 };\n";
  for (const { query, files } of [
    {
      query: "src/foo.mts",
      files: {
        "src/impl.mts": BARREL_IMPL,
        "src/foo.mts": 'export { type User } from "./impl.mjs";\n',
        "src/foo.ts": "export const other = 1;\n",
        "src/main.mts": `import type { User } from "./foo.mjs";\n${user}`,
      },
    },
    {
      query: "src/foo.ts",
      files: {
        "src/impl.ts": BARREL_IMPL,
        "src/foo.ts": 'export { type User } from "./impl.js";\n',
        "src/foo.js": "export {};\n",
        "src/main.ts": `import type { User } from "./foo.js";\n${user}`,
      },
    },
    {
      query: "src/foo/index.ts",
      files: {
        "src/impl.ts": BARREL_IMPL,
        "src/foo.ts": "export const other = 1;\n",
        "src/foo/index.ts": 'export { type User } from "../impl";\n',
        "src/foo/bar.ts": `import type { User } from ".";\n${user}`,
      },
    },
  ]) {
    const config = {
      compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
      include: ["src/**/*.ts", "src/**/*.mts"],
    };
    withFiles({ "tsconfig.json": JSON.stringify(config), ...files }, (root) => {
      const barrelQuery = userQuery(0, query, "export { type ".length);
      assert.deepEqual(assertionsOf(root, [barrelQuery]), ["confirmed-used"], query);
    });
  }
});

test("a use through a dotted specifier counts for the module with the full name", () => {
  for (const main of USES) {
    const files = {
      "tsconfig.json": JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src"],
      }),
      "src/user.ts": "export interface User { plain: number }\n",
      "src/user.service.ts": "export interface User { service: number }\n",
      "src/main.ts": main,
    };
    withFiles(files, (root) => {
      assert.deepEqual(
        assertionsOf(root, [userQuery(0, "src/user.ts"), userQuery(1, "src/user.service.ts")]),
        ["confirmed-no-static-references", "confirmed-used"],
        main,
      );
    });
  }
});
