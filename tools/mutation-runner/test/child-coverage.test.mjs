import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Worker } from "node:worker_threads";

import { childHitsPath } from "../src/runtime/child.mjs";
import { createChildCoverage, reportChildHitsAtExit } from "../src/runtime/child-coverage.mjs";

const PreCapturedCjsWorker = createRequire(import.meta.url)("node:worker_threads").Worker;

const writeChildReport = (overlayPath, token, name, hits) => {
  const dir = childHitsPath(overlayPath);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, `${token}.${name}.json`), JSON.stringify({ hits, loaded: [] }));
};

test("each concurrent test gets the child hits of the shared token", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const overlayPath = join(root, "overlay");
  const coverage = createChildCoverage(overlayPath);

  const token = coverage.startTest();
  assert.equal(coverage.startTest(), token);
  writeChildReport(overlayPath, token, "a", ["m1"]);

  assert.deepEqual(coverage.finishTest().hits, ["m1"]);
  writeChildReport(overlayPath, token, "b", ["m2"]);
  assert.deepEqual(coverage.finishTest().hits.toSorted(), ["m1", "m2"]);
});

test("a later test does not get the child hits of an earlier test", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const overlayPath = join(root, "overlay");
  const coverage = createChildCoverage(overlayPath);

  const first = coverage.startTest();
  writeChildReport(overlayPath, first, "a", ["m1"]);
  assert.deepEqual(coverage.finishTest().hits, ["m1"]);

  const second = coverage.startTest();
  assert.notEqual(second, first);
  assert.deepEqual(coverage.finishTest().hits, []);
});

const writeRunMarker = (overlayPath, token, name) => {
  const dir = childHitsPath(overlayPath);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, `${token}.${name}.run`), "");
};

test("a child outside each test gets the file token", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const coverage = createChildCoverage(join(root, "overlay"));

  const fileToken = coverage.childToken();
  const token = coverage.startTest();
  assert.notEqual(token, fileToken);
  assert.equal(coverage.childToken(), token);
  coverage.finishTest();
  assert.equal(coverage.childToken(), fileToken);
  coverage.finishFile();
});

test("the file takes the reports of its file token and the late reports of its tests", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const overlayPath = join(root, "overlay");
  const coverage = createChildCoverage(overlayPath);

  writeChildReport(overlayPath, coverage.childToken(), "before", ["rbefore"]);
  const token = coverage.startTest();
  assert.deepEqual(coverage.finishTest().hits, [], "a file token report is no test hit");
  writeChildReport(overlayPath, token, "late", ["rlate"]);
  writeChildReport(overlayPath, "00000000-0000-0000-0000-000000000000", "other", ["rother"]);

  const file = coverage.finishFile();
  assert.deepEqual(file.hits.toSorted(), ["rbefore", "rlate"]);
  assert.equal(file.lost, false);
});

test("a run marker that stays makes the file lose hits, also with a report", (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const overlayPath = join(root, "overlay");
  const coverage = createChildCoverage(overlayPath);

  const token = coverage.startTest();
  writeRunMarker(overlayPath, token, "killed");
  coverage.finishTest();
  writeChildReport(overlayPath, token, "killed", ["rkilled"]);

  const file = coverage.finishFile();
  assert.equal(file.lost, true);
  assert.deepEqual(file.hits, ["rkilled"]);
});

test("a node worker thread started during the file marks child coverage lost", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const coverage = createChildCoverage(join(root, "overlay"));

  const worker = new Worker("process.exit(0)", { eval: true });
  await new Promise((resolve) => worker.once("exit", resolve));

  const file = coverage.finishFile();
  assert.equal(file.lost, true);
});

test("a pre-captured CJS Worker constructor marks child coverage lost, while a rejected constructor does not", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  const rejected = createChildCoverage(join(root, "overlay-rejected"));
  assert.throws(() => new PreCapturedCjsWorker(123));
  assert.equal(rejected.finishFile().lost, false);

  const started = createChildCoverage(join(root, "overlay-started"));
  const worker = new PreCapturedCjsWorker("process.exit(0)", { eval: true });
  await new Promise((resolve) => worker.once("exit", resolve));
  assert.equal(started.finishFile().lost, true);

  class NamedWorker extends PreCapturedCjsWorker {
    get threadId() {
      return "pool-worker";
    }
  }
  const subclassed = createChildCoverage(join(root, "overlay-subclassed"));
  const sub = new NamedWorker("process.exit(0)", { eval: true });
  await new Promise((resolve) => sub.once("exit", resolve));
  assert.equal(subclassed.finishFile().lost, true);
});

test("reportChildHitsAtExit leaves its run marker when the child starts a worker thread", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-child-coverage-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const overlayPath = join(root, "overlay");
  let onEnd = null;
  reportChildHitsAtExit(
    overlayPath,
    "11111111-1111-1111-1111-111111111111",
    () => ({ hits: ["m1"], loaded: [] }),
    (fn) => {
      onEnd = fn;
    },
  );
  const worker = new Worker("process.exit(0)", { eval: true });
  await new Promise((resolve) => worker.once("exit", resolve));
  onEnd();

  const dir = childHitsPath(overlayPath);
  assert.equal(existsSync(dir), true);
  assert.equal(
    readdirSync(dir).some((name) => name.endsWith(".run")),
    true,
  );
});
