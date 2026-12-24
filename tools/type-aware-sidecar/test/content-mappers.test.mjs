import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

// Issue https://github.com/fallow-rs/fallow/issues/7543: a tsconfig with
// `contentMappers` needs a permission to run the mapper, and the positions of
// a mapped file must be positions of the file on disk.

const executable = path.join(
  path.dirname(path.dirname(fileURLToPath(import.meta.url))),
  "fallow-type-aware.mjs",
);

const TSRS = process.env.FALLOW_TYPE_AWARE_BACKEND === "tsrs";
const NEEDS_MAPPERS = { skip: !TSRS && "TypeScript 7.0 does not support content mappers" };

/** Text that only the mapper writes before the script. It moves each line of the script down. */
const GENERATED = [
  'import { both as generatedBoth, onlyAtEnd, onlyGenerated } from "./lib";',
  "void generatedBoth;",
  "void onlyGenerated;",
  "let declaredTwice = 1;",
  "",
].join("\n");

/**
 * A mapper that writes a marker file, and that turns the `<script>` of a
 * `.vue` file into `GENERATED`, the script with a verbatim span map, and
 * `GENERATED_END`.
 */
const mapper = () => `
import { writeFileSync } from "node:fs";
writeFileSync(new URL("../../mapper-ran", import.meta.url), "");
const generated = ${JSON.stringify(GENERATED)};
const generatedEnd = ${JSON.stringify(GENERATED_END)};
const transform = ({ content }) => {
  const start = content.indexOf("<script>") + "<script>".length;
  const script = content.slice(start, content.indexOf("</script>"));
  const mapping = [generated.length, script.length, start, script.length, 0, 1048575];
  return { text: generated + script + generatedEnd, extension: ".ts", mappings: [mapping] };
};
const RESULTS = {
  initialize: () => ({ positionEncoding: "utf-16", diagnosticSource: "test" }),
  openProject: () => ({}),
  closeProject: () => null,
  transform,
};
let input = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {
  input = Buffer.concat([input, chunk]);
  for (;;) {
    const end = input.indexOf("\\r\\n\\r\\n");
    if (end < 0) return;
    const length = Number(/Content-Length: *(\\d+)/iu.exec(input.subarray(0, end).toString())[1]);
    if (input.length < end + 4 + length) return;
    const { id, method, params } = JSON.parse(input.subarray(end + 4, end + 4 + length).toString());
    input = input.subarray(end + 4 + length);
    const body = JSON.stringify({ jsonrpc: "2.0", id, result: RESULTS[method](params) });
    process.stdout.write("Content-Length: " + Buffer.byteLength(body) + "\\r\\n\\r\\n" + body);
  }
});
`;

/**
 * Text that only the mapper writes after the script. Its first name starts
 * where the span map ends.
 */
const GENERATED_END = "onlyAtEnd;\n";

const LIB = [
  "export const both = 1;",
  "export const onlyGenerated = 2;",
  "export const onlyAtEnd = 3;",
  "",
].join("\n");

const COMPONENT = [
  "<p>text</p>",
  "<script>",
  'import { both } from "./lib";',
  "/* é */ void both;",
  "</script>",
  "",
].join("\n");

const withProject = (component, run, files = {}) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-content-mapper-"));
  const write = (relativePath, contents) => {
    const fileName = path.join(root, relativePath);
    mkdirSync(path.dirname(fileName), { recursive: true });
    writeFileSync(fileName, contents);
  };
  write(
    "tsconfig.json",
    JSON.stringify({
      compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
      contentMappers: [{ package: "test-mapper", extensions: [".vue"] }],
      include: ["src"],
    }),
  );
  write(
    "node_modules/test-mapper/package.json",
    JSON.stringify({
      name: "test-mapper",
      version: "1.0.0",
      type: "module",
      typescript: { contentMapper: { exec: ["node", "mapper.js"], extensions: [".vue"] } },
    }),
  );
  write("node_modules/test-mapper/mapper.js", mapper());
  write("src/lib.ts", LIB);
  write("src/App.vue", component);
  for (const [relativePath, contents] of Object.entries(files)) write(relativePath, contents);
  try {
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const traceQuery = (id, name) => ({
  id,
  operation: "symbol-trace",
  symbol: {
    path: "src/lib.ts",
    namespace: "value",
    declaration_kind: "export",
    exported_name: name,
    local_name: name,
    line: id + 1,
    col: 13,
  },
});

const TRACE_QUERIES = ["both", "onlyGenerated", "onlyAtEnd"].map((name, id) =>
  traceQuery(id, name),
);

const trace = (root, { permitted, queries = TRACE_QUERIES }) => {
  const { FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE: _, ...env } = process.env;
  if (permitted) env.FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE = "1";
  const result = spawnSync(process.execPath, [executable], {
    env,
    encoding: "utf8",
    input: JSON.stringify({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      evidence_limit: 40,
      queries,
    }),
  });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(result.stdout);
};

const componentPositions = (result) =>
  result.evidence
    .filter(({ path: file }) => file === "src/App.vue")
    .map(({ line, col }) => `${line}:${col}`);

test("a mapped file gives positions of the file on disk", NEEDS_MAPPERS, () => {
  withProject(COMPONENT, (root) => {
    const { projects, results } = trace(root, { permitted: true });
    assert.equal(projects[0].status, "complete");
    // The generated text also uses `both`, but the script has the real use.
    assert.deepEqual(componentPositions(results[0]), ["4:14"]);
    // Only generated text uses this export, so the use has no line in the file.
    assert.deepEqual(componentPositions(results[1]), ["1:0"]);
    assert.deepEqual(componentPositions(results[2]), ["1:0"]);
  });
});

// Fallow needs each caller, because only a reachable caller proves the use.
test("a structural call in a mapped file keeps each caller", NEEDS_MAPPERS, () => {
  const component = [
    "<script>",
    'import type { Runner } from "./impl";',
    "export const run = (runner: Runner) => runner.ping();",
    "</script>",
    "",
  ].join("\n");
  const caller =
    'import { run } from "./App.vue";\nimport { Impl } from "./impl";\nrun(new Impl());\n';
  const files = {
    "src/impl.ts":
      "export interface Runner { ping(): void }\nexport class Impl {\n  ping(): void {}\n}\n",
    "src/first.ts": caller,
    "src/second.ts": caller,
  };
  const query = {
    id: 0,
    operation: "symbol-use",
    framework_contracts: [],
    symbol: {
      path: "src/impl.ts",
      namespace: "value",
      declaration_kind: "class_method",
      exported_name: "ping",
      local_name: "ping",
      owner: "Impl",
      line: 3,
      col: 2,
    },
  };
  withProject(
    component,
    (root) => {
      const [{ evidence }] = trace(root, { permitted: true, queries: [query] }).results;
      assert.deepEqual(
        evidence.map(({ path: file, line, via }) => `${file}:${line} ${via[0].path}`).toSorted(),
        ["src/App.vue:3 src/first.ts", "src/App.vue:3 src/second.ts"],
      );
    },
    files,
  );
});

test("a diagnostic in a mapped file has the line of the file on disk", NEEDS_MAPPERS, () => {
  withProject("<p/>\n<script>\nlet twice = 1;\nlet twice = 2;\n</script>\n", (root) => {
    const [project] = trace(root, { permitted: true }).projects;
    assert.deepEqual(
      project.blocking_diagnostics.map(({ file, line }) => `${file}:${line}`),
      ["src/App.vue:3", "src/App.vue:4"],
    );
  });
});

test("a diagnostic in generated text has no line", NEEDS_MAPPERS, () => {
  withProject("<p/>\n<script>\nlet declaredTwice = 1;\n</script>\n", (root) => {
    const [project] = trace(root, { permitted: true }).projects;
    assert.deepEqual(
      project.blocking_diagnostics.map(({ file, line }) => `${file}:${line}`).toSorted(),
      ["src/App.vue:3", "src/App.vue:undefined"],
    );
  });
});

test("the mapper of a project runs only with the permission", NEEDS_MAPPERS, () => {
  withProject(COMPONENT, (root) => {
    const marker = path.join(root, "mapper-ran");
    const [project] = trace(root, { permitted: false }).projects;
    assert.equal(existsSync(marker), false);
    assert.equal(project.status, "unavailable");
    assert.match(project.blocking_diagnostics[0].message, /^Pass --type-aware-run-external-code /u);
    trace(root, { permitted: true });
    assert.equal(existsSync(marker), true);
  });
});

test(
  "a permission that the backend cannot use gives a warning",
  { skip: TSRS && "tsrs supports content mappers" },
  () => {
    withProject(COMPONENT, (root) => {
      assert.deepEqual(trace(root, { permitted: false }).warnings, []);
      const [warning] = trace(root, { permitted: true }).warnings;
      assert.match(warning, /^--type-aware-run-external-code has no effect/u);
    });
  },
);
