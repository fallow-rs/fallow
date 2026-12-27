import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

import {
  REMOVE_DEPENDENCY_LIMITATION,
  findDefaultTscBin,
  parseArgs,
  runCorpusFixTypecheck,
  runFixTypecheck,
} from "./fix-typecheck.mjs";
import { correlateNearbyEdits, extractImportSpecifiers } from "./fix-typecheck/correlation.mjs";
import {
  diffDiagnostics,
  normalizeDiagnosticPath,
  parseTypecheckDiagnostics,
  stripAnsi,
} from "./fix-typecheck/diagnostics.mjs";
import { makeTempDir } from "./lib/temp-dir.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const SCRIPT_PATH = join(SCRIPT_DIR, "fix-typecheck.mjs");
const REPO_ROOT = resolve(SCRIPT_DIR, "..");

const writeFixtureFiles = (root, files) => {
  for (const [relPath, content] of Object.entries(files)) {
    const absPath = join(root, relPath);
    mkdirSync(dirname(absPath), { recursive: true });
    writeFileSync(absPath, content, "utf8");
  }
};

const BASE_TSCONFIG = JSON.stringify(
  {
    compilerOptions: {
      target: "ES2022",
      module: "ESNext",
      moduleResolution: "Bundler",
      strict: true,
      noEmit: true,
      skipLibCheck: true,
    },
    include: ["src/**/*.ts"],
  },
  null,
  2,
);

const repoTscCommand = () => [findDefaultTscBin(REPO_ROOT), "--noEmit", "--pretty", "false"];

describe("diagnostics parser and diff", () => {
  it("strips ANSI escape sequences", () => {
    const esc = String.fromCodePoint(0x1b);
    const input = `${esc}[96msrc/app.ts${esc}[0m:${esc}[93m4${esc}[0m:${esc}[93m7${esc}[0m - ${esc}[91merror${esc}[0m TS2322: Bad type`;
    assert.equal(stripAnsi(input), "src/app.ts:4:7 - error TS2322: Bad type");
  });

  it("parses standard, pretty, multiline, and global tsc diagnostics", () => {
    const projectRoot = "/workspace/demo";
    const output = [
      "src/a.ts(10,5): error TS2322: Type '{ a: string; }' is not assignable to type 'Foo'.",
      "  Property 'b' is missing in type '{ a: string; }' but required in type 'Foo'.",
      "src/b.ts:4:12 - error TS2305: Module '\"./lib\"' has no exported member 'helper'.",
      "",
      "4 import { helper } from './lib';",
      "           ~~~~~~",
      "Found 2 errors in 2 files.",
      "error TS5023: Unknown compiler option '--bogus'.",
    ].join("\n");

    const parsed = parseTypecheckDiagnostics(output, { projectRoot });
    assert.deepEqual(parsed, [
      {
        file: "src/a.ts",
        code: "TS2322",
        message:
          "Type '{ a: string; }' is not assignable to type 'Foo'.\n  Property 'b' is missing in type '{ a: string; }' but required in type 'Foo'.",
      },
      {
        file: "src/b.ts",
        code: "TS2305",
        message: "Module '\"./lib\"' has no exported member 'helper'.",
      },
      {
        file: "",
        code: "TS5023",
        message: "Unknown compiler option '--bogus'.",
      },
    ]);
  });

  it("normalizes subdirectory, symlinked root, and Windows diagnostic paths", () => {
    const projectRoot = "/workspace/monorepo";
    const typecheckCwd = "/workspace/monorepo/packages/web";
    assert.equal(
      normalizeDiagnosticPath("src/index.ts", projectRoot, typecheckCwd),
      "packages/web/src/index.ts",
    );

    assert.equal(
      normalizeDiagnosticPath(
        String.raw`C:\repo\packages\web\src\index.ts`,
        String.raw`C:\repo`,
        String.raw`C:\repo\packages\web`,
      ),
      "packages/web/src/index.ts",
    );

    const tempRoot = makeTempDir("fallow-symlink-root-");
    writeFixtureFiles(tempRoot, { "src/a.ts": "export const a = 1;\n" });
    const canonicalFile = realpathSync(join(tempRoot, "src/a.ts"));
    assert.equal(normalizeDiagnosticPath(canonicalFile, tempRoot, tempRoot), "src/a.ts");
  });

  it("computes set difference keyed by (file, code, message) with deduplication", () => {
    const before = [
      {
        file: "src/a.ts",
        code: "TS2322",
        message: "Type 'string' is not assignable to type 'number'.",
      },
    ];
    const after = [
      {
        file: "src/a.ts",
        code: "TS2322",
        message: "Type 'string' is not assignable to type 'number'.",
      },
      {
        file: "src/a.ts",
        code: "TS2322",
        message: "Type 'string' is not assignable to type 'number'.",
      },
      {
        file: "src/b.ts",
        code: "TS2305",
        message: "Module '\"./lib\"' has no exported member 'x'.",
      },
      {
        file: "src/b.ts",
        code: "TS2305",
        message: "Module '\"./lib\"' has no exported member 'x'.",
      },
    ];
    assert.deepEqual(diffDiagnostics(before, after), [
      {
        file: "src/b.ts",
        code: "TS2305",
        message: "Module '\"./lib\"' has no exported member 'x'.",
      },
    ]);
  });
});

describe("nearby edit correlation", () => {
  it("extracts side-effect, compact, and re-export imports while ignoring comments", () => {
    const source = [
      '// import { commented } from "./ignored";',
      '/* import "./block-ignored"; */',
      'import "./polyfill";',
      'import{alpha}from"./compact";',
      'export*from"./barrel";',
      'const lazy = () => import("./lazy");',
    ].join("\n");

    assert.deepEqual(extractImportSpecifiers(source).toSorted(), [
      "./barrel",
      "./compact",
      "./lazy",
      "./polyfill",
    ]);
  });

  it("correlates edits in the same file, transitive barrel re-exports, and mentioned symbols", () => {
    const root = makeTempDir("fallow-correlate-");
    writeFixtureFiles(root, {
      "src/leaf.ts": "export const keep = 1;\n",
      "src/barrel.ts": 'export { keep as aliasedKeep } from "./leaf";\n',
      "src/index.ts":
        'import { aliasedKeep } from "./barrel";\nexport const result = aliasedKeep;\n',
    });

    const edits = [
      { type: "remove_export", file: "src/index.ts", line: 1, name: "unusedLocal" },
      { type: "remove_export", file: "src/leaf.ts", line: 1, name: "keep" },
      {
        type: "remove_dependency",
        file: "package.json",
        package: "left-pad",
        location: "dependencies",
      },
      { type: "remove_export", file: "src/unrelated.ts", line: 5, name: "other" },
    ];

    const nearby = correlateNearbyEdits(
      {
        file: "src/index.ts",
        code: "TS2305",
        message: "Module '\"./barrel\"' has no exported member 'aliasedKeep' (also 'left-pad').",
      },
      edits,
      root,
    );

    assert.deepEqual(
      nearby.map((item) => [item.file, item.relation]),
      [
        ["src/index.ts", "same_file"],
        ["src/leaf.ts", "imported_file"],
        ["package.json", "mentioned_symbol"],
      ],
    );
  });
});

describe("runFixTypecheck with real tsc --noEmit", () => {
  it("detects a planted wrong edit and correlates nearby_edits", () => {
    const projectDir = makeTempDir("fallow-planted-wrong-");
    writeFixtureFiles(projectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/lib.ts": [
        "export function needed(value: number): number {",
        "  return value + 1;",
        "}",
        "",
        "export const unusedHelper = 42;",
        "",
      ].join("\n"),
      "src/index.ts": [
        'import { needed } from "./lib";',
        "export const answer: number = needed(41);",
        "",
      ].join("\n"),
    });

    const originalLib = readFileSync(join(projectDir, "src/lib.ts"), "utf8");

    const report = runFixTypecheck({
      projectDir,
      projectName: "planted-wrong",
      typecheck: { cwd: ".", argv: repoTscCommand() },
      commit: "abc1234",
      runFallowFix: ({ workDir }) => {
        const libPath = join(workDir, "src/lib.ts");
        const updated = readFileSync(libPath, "utf8").replace(
          "export function needed",
          "function needed",
        );
        writeFileSync(libPath, updated, "utf8");
        return {
          apply: {
            fixes: [
              {
                type: "remove_export",
                path: "src/lib.ts",
                line: 1,
                name: "needed",
                applied: true,
              },
            ],
          },
        };
      },
    });

    assert.equal(report.project, "planted-wrong");
    assert.equal(report.commit, "abc1234");
    assert.equal(report.baseline_errors, 0);
    assert.equal(report.after_errors, 1);
    assert.deepEqual(report.edits, { remove_export: 1 });
    assert.equal(report.new_errors.length, 1);
    assert.equal(report.new_errors[0].file, "src/index.ts");
    assert.match(report.new_errors[0].code, /^TS\d+$/);
    assert.match(report.new_errors[0].message, /needed/);
    assert.equal(report.new_errors[0].nearby_edits.length, 1);
    assert.deepEqual(report.new_errors[0].nearby_edits[0], {
      type: "remove_export",
      file: "src/lib.ts",
      line: 1,
      name: "needed",
      relation: "imported_file",
    });
    assert.ok(report.limitations.includes(REMOVE_DEPENDENCY_LIMITATION));

    // Caller project remains untouched when operating on the temporary working copy.
    assert.equal(readFileSync(join(projectDir, "src/lib.ts"), "utf8"), originalLib);
  });

  it("allows a red baseline when a clean valid fix introduces zero new errors", () => {
    const projectDir = makeTempDir("fallow-red-baseline-");
    writeFixtureFiles(projectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/lib.ts": ["export const unusedFlag = true;", "export const keepValue = 10;", ""].join(
        "\n",
      ),
      "src/index.ts": [
        'import { keepValue } from "./lib";',
        'const brokenBaseline: number = "not-a-number";',
        "export const out = keepValue + brokenBaseline;",
        "",
      ].join("\n"),
    });

    const report = runFixTypecheck({
      projectDir,
      projectName: "red-baseline",
      typecheck: { cwd: ".", argv: repoTscCommand() },
      commit: null,
      runFallowFix: ({ workDir }) => {
        const libPath = join(workDir, "src/lib.ts");
        const updated = readFileSync(libPath, "utf8").replace(
          "export const unusedFlag = true;",
          "const unusedFlag = true;",
        );
        writeFileSync(libPath, updated, "utf8");
        return {
          apply: {
            fixes: [
              {
                type: "remove_export",
                path: "src/lib.ts",
                line: 1,
                name: "unusedFlag",
                applied: true,
              },
            ],
          },
        };
      },
    });

    assert.equal(report.baseline_errors, 1);
    assert.equal(report.after_errors, 1);
    assert.deepEqual(report.edits, { remove_export: 1 });
    assert.deepEqual(report.new_errors, []);
  });

  it("ignores line shifts when an earlier removal moves an existing baseline error", () => {
    const projectDir = makeTempDir("fallow-line-shift-");
    writeFixtureFiles(projectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/index.ts": [
        "export const deadOne = 1;",
        "export const deadTwo = 2;",
        "export const deadThree = 3;",
        'const existingError: number = "still-wrong";',
        "export const active = existingError;",
        "",
      ].join("\n"),
    });

    const report = runFixTypecheck({
      projectDir,
      projectName: "line-shift",
      typecheck: { cwd: ".", argv: repoTscCommand() },
      commit: null,
      runFallowFix: ({ workDir }) => {
        const indexPath = join(workDir, "src/index.ts");
        const updated = [
          'const existingError: number = "still-wrong";',
          "export const active = existingError;",
          "",
        ].join("\n");
        writeFileSync(indexPath, updated, "utf8");
        return {
          apply: {
            fixes: [
              {
                type: "remove_export",
                path: "src/index.ts",
                line: 1,
                name: "deadOne",
                applied: true,
              },
              {
                type: "remove_export",
                path: "src/index.ts",
                line: 2,
                name: "deadTwo",
                applied: true,
              },
              {
                type: "remove_export",
                path: "src/index.ts",
                line: 3,
                name: "deadThree",
                applied: true,
              },
            ],
          },
        };
      },
    });

    assert.equal(report.baseline_errors, 1);
    assert.equal(report.after_errors, 1);
    assert.deepEqual(report.edits, { remove_export: 3 });
    assert.deepEqual(report.new_errors, []);
  });

  it("isolates workspace symlinks inside node_modules and rejects escaping typecheck.cwd", () => {
    const projectDir = makeTempDir("fallow-workspace-iso-");
    writeFixtureFiles(projectDir, {
      "tsconfig.json": JSON.stringify(
        {
          compilerOptions: {
            target: "ES2022",
            module: "ESNext",
            moduleResolution: "Bundler",
            strict: true,
            noEmit: true,
            skipLibCheck: true,
          },
          include: ["src/**/*.ts"],
        },
        null,
        2,
      ),
      "packages/shared/package.json": JSON.stringify({
        name: "@demo/shared",
        types: "./index.ts",
      }),
      "packages/shared/index.ts": "export const sharedValue = 1;\n",
      "node_modules/.cache/stale": "caller-cache\n",
      "src/index.ts":
        'import { sharedValue } from "@demo/shared";\nexport const n = sharedValue;\n',
    });
    mkdirSync(join(projectDir, "node_modules/@demo"), { recursive: true });
    symlinkSync(
      join(projectDir, "packages/shared"),
      join(projectDir, "node_modules/@demo/shared"),
      process.platform === "win32" ? "junction" : "dir",
    );

    const report = runFixTypecheck({
      projectDir,
      typecheck: { cwd: ".", argv: repoTscCommand() },
      runFallowFix: ({ workDir }) => {
        assert.equal(existsSync(join(workDir, "node_modules/.cache")), false);
        const sharedCopy = join(workDir, "packages/shared/index.ts");
        writeFileSync(sharedCopy, "const sharedValue = 1;\n", "utf8");
        return {
          apply: {
            fixes: [
              {
                type: "remove_export",
                path: "packages/shared/index.ts",
                line: 1,
                name: "sharedValue",
                applied: true,
              },
            ],
          },
        };
      },
    });

    // If node_modules/@demo/shared still pointed at the caller's checkout, tsc would see 0 errors.
    assert.equal(report.new_errors.length, 1);
    assert.equal(report.new_errors[0].file, "src/index.ts");

    assert.throws(
      () =>
        runFixTypecheck({
          projectDir,
          typecheck: { cwd: "/tmp", argv: repoTscCommand() },
          runFallowFix: () => ({ apply: { fixes: [] } }),
        }),
      /typecheck\.cwd escapes project directory/,
    );
  });

  it("throws on spawn errors, unexpected exit statuses, or non-zero exits without diagnostics", () => {
    const projectDir = makeTempDir("fallow-bad-tsc-");
    writeFixtureFiles(projectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/index.ts": "export const ok = 1;\n",
    });

    assert.throws(
      () =>
        runFixTypecheck({
          projectDir,
          typecheck: { cwd: ".", argv: ["definitely-missing-tsc-binary"] },
          runFallowFix: () => ({ apply: { fixes: [] } }),
        }),
      /typecheck failed to run/,
    );

    assert.throws(
      () =>
        runFixTypecheck({
          projectDir,
          typecheck: { cwd: ".", argv: ["stub-tsc"] },
          runTypecheck: () => ({ status: 2, stdout: "", stderr: "fatal crash", error: null }),
          runFallowFix: () => ({ apply: { fixes: [] } }),
        }),
      /exited with status 2 without diagnostics/,
    );

    assert.throws(
      () =>
        runFixTypecheck({
          projectDir,
          typecheck: { cwd: ".", argv: ["stub-tsc"] },
          runTypecheck: () => ({
            status: 127,
            stdout: "src/index.ts(1,1): error TS2304: Cannot find name 'x'.",
            stderr: "command not found",
            error: null,
          }),
          runFallowFix: () => ({ apply: { fixes: [] } }),
        }),
      /unexpected status 127/,
    );
  });
});

describe("corpus mode and CLI", () => {
  it("skips and lists corpus entries lacking a typecheck member and supports fixture paths", () => {
    const workspace = makeTempDir("fallow-corpus-");
    const checkedDir = join(workspace, "checked-app");
    writeFixtureFiles(checkedDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/index.ts": "export const ok = 1;\n",
    });

    const manifestPath = join(workspace, "corpus.json");
    writeFileSync(
      manifestPath,
      JSON.stringify(
        {
          projects: [
            { dir: "js-only-dir" },
            {
              id: "checked-app",
              fixture: "checked-app",
              typecheck: { cwd: ".", argv: repoTscCommand() },
            },
          ],
        },
        null,
        2,
      ),
      "utf8",
    );

    const result = runCorpusFixTypecheck({
      manifestPath,
      runFallowFix: () => ({ apply: { fixes: [] } }),
    });

    assert.equal(result.summary.total, 2);
    assert.equal(result.summary.checked, 1);
    assert.equal(result.summary.passed, 1);
    assert.equal(result.summary.failed, 0);
    assert.equal(result.summary.skipped, 1);
    assert.deepEqual(result.skipped, [
      { project: "js-only-dir", reason: "missing typecheck configuration" },
    ]);
    assert.equal(result.projects.length, 1);
    assert.equal(result.projects[0].project, "checked-app");
    assert.deepEqual(result.projects[0].new_errors, []);

    assert.throws(
      () => runCorpusFixTypecheck({ manifest: { unexpected: true } }),
      /invalid corpus manifest/,
    );
  });

  it("parses CLI options and validates entrypoint execution", () => {
    const parsed = parseArgs([
      "--project",
      "./demo",
      "--bin",
      "/tmp/fallow",
      "--out",
      "fix-typecheck-report.json",
    ]);
    assert.equal(parsed.project, "./demo");
    assert.equal(parsed.fallowBin, "/tmp/fallow");
    assert.equal(parsed.out, "fix-typecheck-report.json");

    const missingArgs = spawnSync(process.execPath, [SCRIPT_PATH], { encoding: "utf8" });
    assert.equal(missingArgs.status, 1);
    assert.match(missingArgs.stderr, /missing required --project/);
  });

  it("runs CLI end-to-end validating --plan and --yes for both failing and clean red-baseline runs", () => {
    const workspace = makeTempDir("fallow-cli-e2e-");
    const brokenProjectDir = join(workspace, "broken-app");
    const redBaselineProjectDir = join(workspace, "red-app");
    const brokenReportPath = join(workspace, "broken-report.json");
    const redReportPath = join(workspace, "red-report.json");
    const stubBin = join(workspace, "stub-fallow.mjs");

    writeFixtureFiles(brokenProjectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/lib.ts": "export const value = 1;\n",
      "src/index.ts": 'import { value } from "./lib";\nexport const doubled = value * 2;\n',
    });

    writeFixtureFiles(redBaselineProjectDir, {
      "tsconfig.json": BASE_TSCONFIG,
      "src/lib.ts": "export const unused = 1;\nexport const value = 2;\n",
      "src/index.ts":
        'import { value } from "./lib";\nconst bad: number = "red";\nexport const out = value + bad;\n',
    });

    writeFileSync(
      stubBin,
      [
        `#!${process.execPath}`,
        'import { readFileSync, writeFileSync } from "node:fs";',
        'import { join } from "node:path";',
        "const args = process.argv.slice(2);",
        'if (args[0] !== "fix" || !args.includes("--format") || !args.includes("json") || !args.includes("--quiet")) {',
        '  process.stderr.write("unexpected fix flags");',
        "  process.exit(2);",
        "}",
        'const root = args[args.indexOf("--root") + 1];',
        'const libPath = join(root, "src/lib.ts");',
        'const source = readFileSync(libPath, "utf8");',
        'const targetName = source.includes("unused") ? "unused" : "value";',
        'const preview = { dry_run: true, fixes: [{ type: "remove_export", path: "src/lib.ts", line: 1, name: targetName }], plan: { version: 1, files: [] } };',
        'if (args.includes("--dry-run")) {',
        "  process.stdout.write(JSON.stringify(preview));",
        "  process.exit(0);",
        "}",
        'const planIndex = args.indexOf("--plan");',
        'if (planIndex === -1 || !args.includes("--yes")) {',
        '  process.stderr.write("missing --plan or --yes");',
        "  process.exit(2);",
        "}",
        "const planBody = JSON.parse(readFileSync(args[planIndex + 1], 'utf8'));",
        "if (planBody.dry_run !== true || planBody.fixes?.[0]?.name !== targetName) {",
        '  process.stderr.write("plan mismatch");',
        "  process.exit(2);",
        "}",
        "writeFileSync(",
        "  libPath,",
        "  source.replace(`export const ${targetName}`, `const ${targetName}`),",
        '  "utf8",',
        ");",
        'process.stdout.write(JSON.stringify({ dry_run: false, fixes: [{ type: "remove_export", path: "src/lib.ts", line: 1, name: targetName, applied: true }] }));',
        "",
      ].join("\n"),
      { encoding: "utf8", mode: 0o755 },
    );

    const failProc = spawnSync(
      process.execPath,
      [SCRIPT_PATH, "--project", brokenProjectDir, "--bin", stubBin, "--out", brokenReportPath],
      { encoding: "utf8" },
    );
    assert.equal(failProc.status, 1, `stderr: ${failProc.stderr}`);
    const brokenReport = JSON.parse(readFileSync(brokenReportPath, "utf8"));
    assert.equal(brokenReport.project, "broken-app");
    assert.equal(brokenReport.baseline_errors, 0);
    assert.equal(brokenReport.new_errors.length, 1);
    assert.equal(brokenReport.new_errors[0].file, "src/index.ts");
    assert.equal(brokenReport.new_errors[0].nearby_edits[0].file, "src/lib.ts");

    const passProc = spawnSync(
      process.execPath,
      [SCRIPT_PATH, "--project", redBaselineProjectDir, "--bin", stubBin, "--out", redReportPath],
      { encoding: "utf8" },
    );
    assert.equal(passProc.status, 0, `stderr: ${passProc.stderr}`);
    const redReport = JSON.parse(readFileSync(redReportPath, "utf8"));
    assert.equal(redReport.project, "red-app");
    assert.equal(redReport.baseline_errors, 1);
    assert.equal(redReport.after_errors, 1);
    assert.deepEqual(redReport.new_errors, []);
  });
});
