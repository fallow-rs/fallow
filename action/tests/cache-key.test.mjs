import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../scripts/cache-key.sh");
const TEST_TIMEOUT_MS = 15000;

const parseKeyValues = (text) => {
  const result = {};
  for (const line of text.split(/\r?\n/)) {
    if (!line) continue;
    const eq = line.indexOf("=");
    if (eq === -1) continue;
    result[line.slice(0, eq)] = line.slice(eq + 1);
  }
  return result;
};

const runCacheKey = (cwd, mode, extraEnv = {}) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-cache-key-io-"));
  const outputPath = join(dir, "github_output");
  const envPath = join(dir, "github_env");
  writeFileSync(outputPath, "");
  writeFileSync(envPath, "");
  try {
    const result = spawnSync("bash", [SCRIPT, mode], {
      cwd,
      encoding: "utf8",
      timeout: TEST_TIMEOUT_MS,
      env: {
        ...process.env,
        GITHUB_OUTPUT: outputPath,
        GITHUB_ENV: envPath,
        ...extraEnv,
      },
    });
    return {
      status: result.status,
      stdout: result.stdout,
      stderr: result.stderr,
      outputs: parseKeyValues(readFileSync(outputPath, "utf8")),
      env: parseKeyValues(readFileSync(envPath, "utf8")),
    };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("repeated invocations for the same root skip the second cache restore", (t) => {
  const work = mkdtempSync(join(tmpdir(), "fallow-cache-key-work-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));

  const step1 = runCacheKey(work, "prepare", {
    INPUT_ROOT: ".",
    INPUT_ARTIFACTS_DIR: ".fallow/reports/audit",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(step1.status, 0, step1.stderr);
  assert.equal(step1.outputs.restore_cache, "true");
  assert.match(step1.outputs.root_digest, /^[0-9a-f]{16}$/);
  assert.match(step1.outputs.cache_restore_id, /^[0-9a-f]{16}$/);
  assert.match(
    step1.stdout,
    /^::warning::artifacts-dir \(\.fallow\/reports\/audit\) is inside the Fallow cache directory \(\.fallow\)\./m,
  );

  const rec1 = runCacheKey(work, "record", {
    FALLOW_CACHE_RESTORE_ID: step1.outputs.cache_restore_id,
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(rec1.status, 0, rec1.stderr);
  assert.equal(rec1.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS, step1.outputs.cache_restore_id);

  // Equivalent root spelling ("./") resolves to the same restore ID and skips.
  const step2 = runCacheKey(work, "prepare", {
    INPUT_ROOT: "./",
    INPUT_ARTIFACTS_DIR: ".fallow/reports/security",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: rec1.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
  });
  assert.equal(step2.status, 0, step2.stderr);
  assert.equal(step2.outputs.restore_cache, "false");
  assert.equal(step2.outputs.cache_restore_id, step1.outputs.cache_restore_id);
  assert.match(
    step2.stdout,
    /^::warning::artifacts-dir \(\.fallow\/reports\/security\) is inside the Fallow cache directory \(\.fallow\)\./m,
  );
});

test("separate roots in one job each restore their own cache once", (t) => {
  const work = mkdtempSync(join(tmpdir(), "fallow-cache-key-roots-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  mkdirSync(join(work, "packages/app"), { recursive: true });
  mkdirSync(join(work, "packages/web"), { recursive: true });

  const app1 = runCacheKey(work, "prepare", {
    INPUT_ROOT: "packages/app",
    INPUT_ARTIFACTS_DIR: "reports/app",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(app1.status, 0, app1.stderr);
  assert.equal(app1.outputs.restore_cache, "true");
  assert.doesNotMatch(app1.stdout, /::warning::/);

  const recApp = runCacheKey(work, "record", {
    FALLOW_CACHE_RESTORE_ID: app1.outputs.cache_restore_id,
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(recApp.status, 0, recApp.stderr);

  const web1 = runCacheKey(work, "prepare", {
    INPUT_ROOT: "packages/web",
    INPUT_ARTIFACTS_DIR: "packages/web/.fallow/reports",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: recApp.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
  });
  assert.equal(web1.status, 0, web1.stderr);
  assert.equal(web1.outputs.restore_cache, "true");
  assert.notEqual(web1.outputs.cache_restore_id, app1.outputs.cache_restore_id);
  assert.match(
    web1.stdout,
    /::warning::artifacts-dir \(packages\/web\/\.fallow\/reports\) is inside the Fallow cache directory \(packages\/web\/\.fallow\)\./,
  );

  const recWeb = runCacheKey(work, "record", {
    FALLOW_CACHE_RESTORE_ID: web1.outputs.cache_restore_id,
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: recApp.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
  });
  assert.equal(recWeb.status, 0, recWeb.stderr);
  assert.equal(
    recWeb.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
    `${app1.outputs.cache_restore_id},${web1.outputs.cache_restore_id}`,
  );

  for (const root of ["packages/app", "packages/web"]) {
    const again = runCacheKey(work, "prepare", {
      INPUT_ROOT: root,
      INPUT_ARTIFACTS_DIR: "reports",
      FALLOW_ACTION_RESTORED_CACHE_ROOTS: recWeb.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
    });
    assert.equal(again.status, 0, again.stderr);
    assert.equal(again.outputs.restore_cache, "false", root);
  }
});

test("artifacts-dir normalization handles slashes and dot segments without false positives", (t) => {
  const work = mkdtempSync(join(tmpdir(), "fallow-cache-key-edges-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  mkdirSync(join(work, "packages/app"), { recursive: true });

  for (const [root, artifactsDir] of [
    [".", ".fallow"],
    [".", ".fallow//reports"],
    [".", ".fallow/./reports"],
    [".", ".//.fallow/r"],
    ["packages//app", "packages/app/.fallow/reports"],
  ]) {
    const inside = runCacheKey(work, "prepare", {
      INPUT_ROOT: root,
      INPUT_ARTIFACTS_DIR: artifactsDir,
      FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
    });
    assert.equal(inside.status, 0, inside.stderr);
    assert.match(inside.stdout, /::warning::/, `${root} -> ${artifactsDir}`);
  }

  // Sibling prefix .fallow-reports is outside .fallow.
  const sibling = runCacheKey(work, "prepare", {
    INPUT_ROOT: ".",
    INPUT_ARTIFACTS_DIR: ".fallow-reports/audit",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(sibling.status, 0, sibling.stderr);
  assert.doesNotMatch(sibling.stdout, /::warning::/);

  // Control characters in artifacts-dir never inject workflow commands.
  const hostile = runCacheKey(work, "prepare", {
    INPUT_ROOT: ".",
    INPUT_ARTIFACTS_DIR: ".fallow/reports\n::error::injected",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(hostile.status, 0, hostile.stderr);
  assert.doesNotMatch(hostile.stdout, /injected/);
});

test("record sanitizes existing FALLOW_ACTION_RESTORED_CACHE_ROOTS and rejects invalid IDs", (t) => {
  const work = mkdtempSync(join(tmpdir(), "fallow-cache-key-record-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));

  const sanitized = runCacheKey(work, "record", {
    FALLOW_CACHE_RESTORE_ID: "0123456789abcdef",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "fedcba9876543210,bad\nINJECTED=1,fedcba9876543210",
  });
  assert.equal(sanitized.status, 0, sanitized.stderr);
  assert.equal(
    sanitized.env.FALLOW_ACTION_RESTORED_CACHE_ROOTS,
    "fedcba9876543210,0123456789abcdef",
  );
  assert.equal(sanitized.env.INJECTED, undefined);

  const rejected = runCacheKey(work, "record", {
    FALLOW_CACHE_RESTORE_ID: "not-hex",
    FALLOW_ACTION_RESTORED_CACHE_ROOTS: "",
  });
  assert.equal(rejected.status, 2);
});
