import assert from "node:assert/strict";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  assertCleanTempAncestry,
  compareFindingIdsAndLines,
  compareNormalizedJson,
  convertTreeToCrlf,
  findException,
  isBinaryFile,
  loadExceptions,
  main,
  normalizeReport,
  parseArgs,
  prependBomToTree,
  stripFindingIdSuffix,
  validateDeadCodeReport,
} from "./invariance.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const BASIC_FIXTURE = resolve(REPO_ROOT, "tests/fixtures/finding-ids-basic");

const makeTempDir = (prefix) => mkdtempSync(join(tmpdir(), prefix));

const writeStubBinary = (dir, scriptBody) => {
  const binPath = join(dir, "fallow-stub.mjs");
  writeFileSync(binPath, `#!/usr/bin/env node\n${scriptBody}\n`, "utf8");
  chmodSync(binPath, 0o755);
  return binPath;
};

test("parseArgs parses project dirs, options, and rejects invalid arguments", () => {
  const parsed = parseArgs([
    "--project-dir",
    "tests/fixtures/finding-ids-basic",
    "--project",
    "custom=tests/fixtures/vue-project",
    "--report",
    "/tmp/out.json",
    "--transformations",
    "threads,cache",
    "--threads",
    "4",
    "--clock-epoch",
    "1700000123",
  ]);
  assert.equal(parsed.targets.length, 2);
  assert.equal(parsed.targets[0].id, "finding-ids-basic");
  assert.equal(parsed.targets[1].id, "custom");
  assert.equal(parsed.report, "/tmp/out.json");
  assert.deepEqual(parsed.transformations, ["threads", "cache"]);
  assert.equal(parsed.threads, 4);
  assert.equal(parsed.clockEpoch, "1700000123");

  assert.throws(() => parseArgs(["--transformations", "unknown"]), /Unknown transformation/);
  assert.throws(() => parseArgs(["--project-dir", ""]), /--project-dir must be a non-empty path/);
  assert.throws(() => parseArgs(["--project", "id=   "]), /non-empty id and path/);
  assert.throws(
    () => parseArgs(["--clock-epoch", "not-a-number"]),
    /--clock-epoch must be a non-negative integer/,
  );
});

test("normalizeReport removes only elapsed_ms and _meta.telemetry.analysis_run_id", () => {
  const input = {
    kind: "dead-code",
    elapsed_ms: 42,
    total_findings: 1,
    _meta: {
      telemetry: {
        analysis_run_id: "run_abc123",
        retained: true,
      },
    },
    findings: [
      {
        rule: "unused-export",
        finding_id: "dc1:unused-export:0123456789abcdef",
        location: { path: "src/a.ts", line: 1, col: 0 },
      },
    ],
  };

  const normalized = normalizeReport(input);
  assert.equal("elapsed_ms" in normalized, false);
  assert.equal("analysis_run_id" in normalized._meta.telemetry, false);
  assert.equal(normalized._meta.telemetry.retained, true);
  assert.equal(normalized.total_findings, 1);
  assert.equal(input.elapsed_ms, 42);
  assert.equal(input._meta.telemetry.analysis_run_id, "run_abc123");
});

test("validateDeadCodeReport rejects malformed reports and missing finding_id values", () => {
  assert.match(validateDeadCodeReport({}), /unexpected report kind/);
  assert.match(validateDeadCodeReport([]), /report must be a JSON object/);
  assert.match(validateDeadCodeReport({ kind: "dead-code" }), /missing findings array/);
  assert.match(
    validateDeadCodeReport({ kind: "dead-code", findings: [{ rule: "unused-export" }] }),
    /missing a non-empty finding_id/,
  );
  assert.equal(validateDeadCodeReport({ kind: "dead-code", findings: [] }), null);
});

test("compareNormalizedJson treats reports differing only in timing and run id as equal", () => {
  const ref = {
    kind: "dead-code",
    elapsed_ms: 10,
    _meta: { telemetry: { analysis_run_id: "run_1" } },
    findings: [
      {
        rule: "unused-export",
        finding_id: "dc1:unused-export:1111111111111111",
        location: { path: "src/a.ts", line: 3, col: 7 },
      },
    ],
  };
  const variant = {
    kind: "dead-code",
    elapsed_ms: 99,
    _meta: { telemetry: { analysis_run_id: "run_2" } },
    findings: [
      {
        rule: "unused-export",
        finding_id: "dc1:unused-export:1111111111111111",
        location: { path: "src/a.ts", line: 3, col: 7 },
      },
    ],
  };

  const diff = compareNormalizedJson(ref, variant);
  assert.equal(diff.equal, true);
  assert.deepEqual(diff.only_reference, []);
  assert.deepEqual(diff.only_variant, []);
});

test("compareNormalizedJson reports non-finding field differences", () => {
  const ref = { kind: "dead-code", elapsed_ms: 1, total_findings: 0, findings: [] };
  const variant = { kind: "dead-code", elapsed_ms: 2, total_findings: 1, findings: [] };
  const diff = compareNormalizedJson(ref, variant);
  assert.equal(diff.equal, false);
  assert.deepEqual(diff.only_reference, ["$.total_findings=0"]);
  assert.deepEqual(diff.only_variant, ["$.total_findings=1"]);
});

test("main rejects malformed stub output with non-zero exit code", () => {
  const tempDir = makeTempDir("fallow-invariance-malformed-");
  try {
    const projectDir = join(tempDir, "app");
    mkdirSync(projectDir, { recursive: true });
    writeFileSync(join(projectDir, "package.json"), '{"name":"app"}\n', "utf8");

    for (const payload of ["{}", "[]", '{"kind":"dead-code","findings":[{}]}']) {
      const reportPath = join(tempDir, "report.json");
      const stubBin = writeStubBinary(tempDir, `process.stdout.write(${JSON.stringify(payload)});`);
      const exitCode = main([
        "--fallow-bin",
        stubBin,
        "--project-dir",
        projectDir,
        "--transformations",
        "threads",
        "--report",
        reportPath,
      ]);
      assert.equal(exitCode, 1, `expected malformed payload ${payload} to fail`);
      const report = JSON.parse(readFileSync(reportPath, "utf8"));
      assert.equal(report.summary.fail, 1);
    }
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("main catches a planted difference via stub binary and exits non-zero", () => {
  const tempDir = makeTempDir("fallow-invariance-planted-");
  try {
    const projectDir = join(tempDir, "sample-app");
    mkdirSync(projectDir, { recursive: true });
    writeFileSync(join(projectDir, "package.json"), '{"name":"sample-app"}\n', "utf8");

    const reportPath = join(tempDir, "invariance-report.json");
    const stubBin = writeStubBinary(
      tempDir,
      `
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
const threadsIdx = args.indexOf("--threads");
const threads = threadsIdx === -1 ? "1" : args[threadsIdx + 1];
const cacheDir = process.env.FALLOW_CACHE_DIR;

if (cacheDir) {
  const marker = join(cacheDir, "warm.marker");
  if (!existsSync(marker)) {
    writeFileSync(marker, "cached", "utf8");
  }
}

const baseFinding = {
  rule: "unused-export",
  finding_id: "dc1:unused-export:aaaaaaaaaaaaaaaa",
  location: { path: "src/index.ts", line: 2, col: 0 },
};
const plantedFinding = {
  rule: "unused-export",
  finding_id: "dc1:unused-export:bbbbbbbbbbbbbbbb",
  location: { path: "src/extra.ts", line: 5, col: 0 },
};

const findings = threads === "8" ? [plantedFinding] : [baseFinding];
const report = {
  kind: "dead-code",
  elapsed_ms: Number(threads) * 7,
  _meta: { telemetry: { analysis_run_id: "run_" + threads } },
  findings,
};
process.stdout.write(JSON.stringify(report));
`,
    );

    const exitCode = main([
      "--fallow-bin",
      stubBin,
      "--project-dir",
      projectDir,
      "--report",
      reportPath,
    ]);

    assert.equal(exitCode, 1);
    assert.equal(existsSync(reportPath), true);
    const report = JSON.parse(readFileSync(reportPath, "utf8"));
    assert.equal(report.summary.total, 5);
    assert.equal(report.summary.pass, 4);
    assert.equal(report.summary.fail, 1);

    const threadsEntry = report.entries.find((entry) => entry.transformation === "threads");
    assert.equal(threadsEntry.status, "fail");
    assert.equal(threadsEntry.only_reference.length, 1);
    assert.equal(threadsEntry.only_variant.length, 1);
    assert.match(threadsEntry.only_reference[0], /dc1:unused-export:aaaaaaaaaaaaaaaa/);
    assert.match(threadsEntry.only_variant[0], /dc1:unused-export:bbbbbbbbbbbbbbbb/);

    for (const name of ["cache", "root", "crlf", "bom"]) {
      const entry = report.entries.find((item) => item.transformation === name);
      assert.equal(entry.status, "pass", `expected ${name} to pass`);
    }
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("exceptions file skips matching project and transformation entries", () => {
  const tempDir = makeTempDir("fallow-invariance-exceptions-");
  try {
    const exceptionsPath = join(tempDir, "invariance-exceptions.json");
    writeFileSync(
      exceptionsPath,
      JSON.stringify({
        schema_version: 1,
        exceptions: [
          {
            project: "finding-ids-basic",
            transformation: "threads",
            reason: "known nondeterminism tracked for follow-up",
          },
        ],
      }),
      "utf8",
    );

    const loaded = loadExceptions(exceptionsPath);
    assert.equal(loaded.length, 1);
    assert.equal(
      findException(loaded, "finding-ids-basic", "threads")?.reason,
      "known nondeterminism tracked for follow-up",
    );
    assert.equal(findException(loaded, "finding-ids-basic", "cache"), null);

    const reportPath = join(tempDir, "report.json");
    const stubBin = writeStubBinary(
      tempDir,
      `
const args = process.argv.slice(2);
const threads = args[args.indexOf("--threads") + 1];
if (threads === "8") {
  process.exit(2);
}
process.stdout.write(JSON.stringify({
  kind: "dead-code",
  elapsed_ms: 1,
  _meta: { telemetry: { analysis_run_id: "run_1" } },
  findings: [],
}));
`,
    );

    const exitCode = main([
      "--fallow-bin",
      stubBin,
      "--project-dir",
      BASIC_FIXTURE,
      "--exceptions",
      exceptionsPath,
      "--report",
      reportPath,
    ]);
    assert.equal(exitCode, 0);
    const report = JSON.parse(readFileSync(reportPath, "utf8"));
    const skipped = report.entries.find((entry) => entry.transformation === "threads");
    assert.equal(skipped.status, "skipped");
    assert.equal(skipped.reason, "known nondeterminism tracked for follow-up");
    assert.equal(report.summary.skipped, 1);
    assert.equal(report.summary.pass, 4);
    assert.equal(report.summary.fail, 0);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("compareFindingIdsAndLines strips ~k suffixes and checks all location paths and lines", () => {
  assert.equal(
    stripFindingIdSuffix("dc1:unused-class-member:a3ee22677020117f~2"),
    "dc1:unused-class-member:a3ee22677020117f",
  );

  const ref = {
    kind: "dead-code",
    findings: [
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f",
        location: { path: "src/a.ts", line: 10 },
      },
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f~1",
        location: { path: "src/a.ts", line: 20 },
      },
    ],
  };
  const sameWithSwappedSuffix = {
    kind: "dead-code",
    findings: [
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f~1",
        location: { path: "src/a.ts", line: 10 },
      },
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f",
        location: { path: "src/a.ts", line: 20 },
      },
    ],
  };
  const shiftedLine = {
    kind: "dead-code",
    findings: [
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f",
        location: { path: "src/a.ts", line: 11 },
      },
      {
        finding_id: "dc1:unused-class-member:a3ee22677020117f~1",
        location: { path: "src/a.ts", line: 20 },
      },
    ],
  };

  assert.equal(compareFindingIdsAndLines(ref, sameWithSwappedSuffix).equal, true);

  const shiftedDiff = compareFindingIdsAndLines(ref, shiftedLine);
  assert.equal(shiftedDiff.equal, false);
  assert.deepEqual(shiftedDiff.only_reference, [
    "dc1:unused-class-member:a3ee22677020117f@src/a.ts:10",
  ]);
  assert.deepEqual(shiftedDiff.only_variant, [
    "dc1:unused-class-member:a3ee22677020117f@src/a.ts:11",
  ]);

  const dupRef = {
    kind: "dead-code",
    findings: [
      {
        rule: "duplicate-export",
        finding_id: "dc1:duplicate-export:66ad46e3374c8797",
        location: { path: "src/module-a.ts", line: 2 },
        details: {
          locations: [
            { path: "src/module-a.ts", line: 2 },
            { path: "src/module-b.ts", line: 2 },
          ],
        },
      },
    ],
  };
  const dupSecondaryShifted = {
    kind: "dead-code",
    findings: [
      {
        rule: "duplicate-export",
        finding_id: "dc1:duplicate-export:66ad46e3374c8797",
        location: { path: "src/module-a.ts", line: 2 },
        details: {
          locations: [
            { path: "src/module-a.ts", line: 2 },
            { path: "src/module-b.ts", line: 3 },
          ],
        },
      },
    ],
  };
  const dupDiff = compareFindingIdsAndLines(dupRef, dupSecondaryShifted);
  assert.equal(dupDiff.equal, false);
  assert.equal(dupDiff.only_reference.length, 1);
  assert.equal(dupDiff.only_variant.length, 1);
});

test("convertTreeToCrlf and prependBomToTree skip binary and invalid UTF-8 files without doubling BOM", () => {
  const tempDir = makeTempDir("fallow-invariance-text-");
  try {
    const crlfTree = join(tempDir, "crlf");
    const bomTree = join(tempDir, "bom");
    mkdirSync(crlfTree, { recursive: true });
    mkdirSync(bomTree, { recursive: true });

    const binaryBytes = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x00, 0x0a, 0x00]);
    const invalidUtf8NoNul = Buffer.from([0xff, 0xfe, 0x80, 0x0a, 0xfe]);
    const bomBytes = Buffer.from([0xef, 0xbb, 0xbf]);

    writeFileSync(join(crlfTree, "a.ts"), "export const a = 1;\nexport const b = 2;\n", "utf8");
    writeFileSync(join(crlfTree, "already.ts"), "const x = 1;\r\nconst y = 2;\r\n", "utf8");
    writeFileSync(join(crlfTree, "blob.dat"), binaryBytes);
    writeFileSync(join(crlfTree, "latin1.dat"), invalidUtf8NoNul);

    convertTreeToCrlf(crlfTree);
    assert.equal(
      readFileSync(join(crlfTree, "a.ts"), "utf8"),
      "export const a = 1;\r\nexport const b = 2;\r\n",
    );
    assert.equal(
      readFileSync(join(crlfTree, "already.ts"), "utf8"),
      "const x = 1;\r\nconst y = 2;\r\n",
    );
    assert.deepEqual(readFileSync(join(crlfTree, "blob.dat")), binaryBytes);
    assert.deepEqual(readFileSync(join(crlfTree, "latin1.dat")), invalidUtf8NoNul);
    assert.equal(isBinaryFile("blob.dat", binaryBytes), true);
    assert.equal(isBinaryFile("latin1.dat", invalidUtf8NoNul), true);
    assert.equal(isBinaryFile("logo.png", Buffer.from("plain")), true);

    writeFileSync(join(bomTree, "plain.ts"), "export const a = 1;\n", "utf8");
    writeFileSync(
      join(bomTree, "with-bom.ts"),
      Buffer.concat([bomBytes, Buffer.from("export const b = 2;\n", "utf8")]),
    );
    writeFileSync(join(bomTree, "blob.dat"), binaryBytes);
    writeFileSync(join(bomTree, "latin1.dat"), invalidUtf8NoNul);

    prependBomToTree(bomTree);
    assert.deepEqual(
      readFileSync(join(bomTree, "plain.ts")),
      Buffer.concat([bomBytes, Buffer.from("export const a = 1;\n", "utf8")]),
    );
    assert.deepEqual(
      readFileSync(join(bomTree, "with-bom.ts")),
      Buffer.concat([bomBytes, Buffer.from("export const b = 2;\n", "utf8")]),
    );
    assert.deepEqual(readFileSync(join(bomTree, "blob.dat")), binaryBytes);
    assert.deepEqual(readFileSync(join(bomTree, "latin1.dat")), invalidUtf8NoNul);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("symlinked project root is never mutated by crlf or bom transformations", () => {
  const tempDir = makeTempDir("fallow-invariance-symlink-");
  try {
    const realProject = join(tempDir, "real-project");
    const linkProject = join(tempDir, "link-project");
    mkdirSync(realProject, { recursive: true });
    const original = "export const value = 1;\n";
    writeFileSync(join(realProject, "index.ts"), original, "utf8");
    symlinkSync(realProject, linkProject);

    const reportPath = join(tempDir, "report.json");
    const stubBin = writeStubBinary(
      tempDir,
      `
process.stdout.write(JSON.stringify({
  kind: "dead-code",
  elapsed_ms: 1,
  _meta: { telemetry: { analysis_run_id: "run_1" } },
  findings: [],
}));
`,
    );

    const exitCode = main([
      "--fallow-bin",
      stubBin,
      "--project",
      `../escape=${linkProject}`,
      "--transformations",
      "root,crlf,bom",
      "--report",
      reportPath,
    ]);
    assert.equal(exitCode, 0);
    assert.equal(readFileSync(join(realProject, "index.ts"), "utf8"), original);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("assertCleanTempAncestry rejects temp directory under workspace manifest", () => {
  const tempDir = makeTempDir("fallow-invariance-ancestry-");
  try {
    writeFileSync(join(tempDir, "package.json"), '{"name":"outer"}\n', "utf8");
    const nested = join(tempDir, "child");
    mkdirSync(nested, { recursive: true });
    assert.throws(() => assertCleanTempAncestry(nested), /workspace or config marker/);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("per-transformation filesystem error records failure without discarding report", () => {
  const tempDir = makeTempDir("fallow-invariance-perm-");
  const blockedFile = join(tempDir, "app", "unreadable.ts");
  try {
    const projectDir = join(tempDir, "app");
    mkdirSync(projectDir, { recursive: true });
    writeFileSync(join(projectDir, "index.ts"), "export const a = 1;\n", "utf8");
    writeFileSync(blockedFile, "export const secret = 1;\n", "utf8");
    chmodSync(blockedFile, 0o000);

    const reportPath = join(tempDir, "report.json");
    const stubBin = writeStubBinary(
      tempDir,
      `
process.stdout.write(JSON.stringify({
  kind: "dead-code",
  elapsed_ms: 1,
  _meta: { telemetry: { analysis_run_id: "run_1" } },
  findings: [],
}));
`,
    );

    const exitCode = main([
      "--fallow-bin",
      stubBin,
      "--project-dir",
      projectDir,
      "--transformations",
      "threads,root",
      "--report",
      reportPath,
    ]);
    assert.equal(exitCode, 1);
    assert.equal(existsSync(reportPath), true);
    const report = JSON.parse(readFileSync(reportPath, "utf8"));
    const threadsEntry = report.entries.find((entry) => entry.transformation === "threads");
    const rootEntry = report.entries.find((entry) => entry.transformation === "root");
    assert.equal(threadsEntry.status, "pass");
    assert.equal(rootEntry.status, "fail");
    assert.match(rootEntry.reason, /root variant threw/);
  } finally {
    chmodSync(blockedFile, 0o644);
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("main catches a planted CRLF line shift via stub binary", () => {
  const tempDir = makeTempDir("fallow-invariance-crlf-planted-");
  try {
    const projectDir = join(tempDir, "app");
    mkdirSync(projectDir, { recursive: true });
    writeFileSync(join(projectDir, "index.ts"), "export const a = 1;\nexport const b = 2;\n");

    const reportPath = join(tempDir, "report.json");
    const stubBin = writeStubBinary(
      tempDir,
      `
import { readFileSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
const root = args[args.indexOf("--root") + 1];
const text = readFileSync(join(root, "index.ts"), "utf8");
const hasCrlf = text.includes("\\r\\n");
process.stdout.write(JSON.stringify({
  kind: "dead-code",
  elapsed_ms: 1,
  _meta: { telemetry: { analysis_run_id: "run_1" } },
  findings: [
    {
      rule: "unused-export",
      finding_id: "dc1:unused-export:cccccccccccccccc",
      location: { path: "index.ts", line: hasCrlf ? 3 : 2, col: 0 },
    },
  ],
}));
`,
    );

    const exitCode = main([
      "--fallow-bin",
      stubBin,
      "--project-dir",
      projectDir,
      "--transformations",
      "crlf,bom",
      "--report",
      reportPath,
    ]);
    assert.equal(exitCode, 1);
    const report = JSON.parse(readFileSync(reportPath, "utf8"));
    const crlfEntry = report.entries.find((entry) => entry.transformation === "crlf");
    const bomEntry = report.entries.find((entry) => entry.transformation === "bom");
    assert.equal(crlfEntry.status, "fail");
    assert.deepEqual(crlfEntry.only_reference, ["dc1:unused-export:cccccccccccccccc@index.ts:2"]);
    assert.deepEqual(crlfEntry.only_variant, ["dc1:unused-export:cccccccccccccccc@index.ts:3"]);
    assert.equal(bomEntry.status, "pass");
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});
