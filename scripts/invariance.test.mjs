import assert from "node:assert/strict";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  assertCleanTempAncestry,
  compareNormalizedJson,
  findException,
  loadExceptions,
  main,
  normalizeReport,
  parseArgs,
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
    assert.equal(report.summary.total, 3);
    assert.equal(report.summary.pass, 2);
    assert.equal(report.summary.fail, 1);

    const threadsEntry = report.entries.find((entry) => entry.transformation === "threads");
    assert.equal(threadsEntry.status, "fail");
    assert.equal(threadsEntry.only_reference.length, 1);
    assert.equal(threadsEntry.only_variant.length, 1);
    assert.match(threadsEntry.only_reference[0], /dc1:unused-export:aaaaaaaaaaaaaaaa/);
    assert.match(threadsEntry.only_variant[0], /dc1:unused-export:bbbbbbbbbbbbbbbb/);

    for (const name of ["cache", "root"]) {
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
    assert.equal(report.summary.pass, 2);
    assert.equal(report.summary.fail, 0);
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
