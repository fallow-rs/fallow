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

const userQuery = (id, file) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: file,
    namespace: "type",
    declaration_kind: "export",
    exported_name: "User",
    local_name: "User",
    line: 1,
    col: 17,
  },
  framework_contracts: [],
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
      const { results } = analyzeSemanticQueries(
        parseRequest({
          protocol_version: WIRE_PROTOCOL_VERSION,
          operation: ANALYSIS_OPERATION,
          root,
          projects: ["tsconfig.json"],
          queries: [userQuery(0, "src/user.ts"), userQuery(1, "src/user.service.ts")],
        }),
      );
      assert.deepEqual(
        results.map(({ assertion }) => assertion),
        ["confirmed-no-static-references", "confirmed-used"],
        main,
      );
    });
  }
});
