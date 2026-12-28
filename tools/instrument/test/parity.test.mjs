import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { test } from "node:test";
import vm from "node:vm";
import { applyCounters, coreVersion, instrument } from "@fallow-cli/instrument";
import * as reference from "oxc-coverage-instrument";

import { optionSets, sources } from "./sources.mjs";

test("the binary and the reference package have the same instrumenter version", () => {
  // The reference package does not export its package.json.
  const entry = createRequire(import.meta.url).resolve("oxc-coverage-instrument");
  const { version } = JSON.parse(readFileSync(join(dirname(entry), "package.json"), "utf8"));
  assert.equal(coreVersion(), version);
});

for (const [setName, optionsFor] of Object.entries(optionSets)) {
  test(`the result equals that of oxc-coverage-instrument: ${setName}`, () => {
    for (const source of sources) {
      const args = [source.text, source.name, optionsFor(source)];
      const expected = reference.instrument(...args);
      const actual = instrument(...args);
      assert.equal(actual.code, expected.code, source.name);
      assert.equal(actual.coverageMap, expected.coverageMap, source.name);
      assert.equal(actual.coverageHash, expected.coverageHash, source.name);
      assert.equal(actual.sourceMap, expected.sourceMap, source.name);
      assert.deepEqual(actual, expected, source.name);
    }
  });
}

test("TypeScript cast, satisfies, and non-null assertions preserve function names", () => {
  const source = `
type F = () => number;
export const cast = (() => 1) as F;
export const satisfied = (() => 2) satisfies F;
export const nonNull = (() => 3)!;
`;
  for (const stripTypescript of [false, true]) {
    const options = { stripTypescript };
    const expected = reference.instrument(source, "ts-fn-names.ts", options);
    const actual = instrument(source, "ts-fn-names.ts", options);
    assert.deepEqual(actual, expected, `stripTypescript=${stripTypescript}`);
    const fileCoverage = JSON.parse(actual.coverageMap);
    const names = Object.values(fileCoverage.fnMap).map((fn) => fn.name);
    assert.deepEqual(names, ["cast", "satisfied", "nonNull"], `stripTypescript=${stripTypescript}`);
  }
});

const errorOf = (call) => {
  try {
    call();
  } catch (error) {
    return { name: error.name, code: error.code, message: error.message };
  }
  return null;
};

test("applyCounters matches oxc-coverage-instrument across single and multi-page runs", () => {
  const source = `
function first(x) { return x > 0 ? x : 0; }
function second() { return 42; }
globalThis.first = first;
globalThis.second = second;
`;
  const filename = "/repo/src/compact.js";
  const options = { counters: "functions", coverageMapStorage: "external" };
  const expected = reference.instrument(source, filename, options);
  const actual = instrument(source, filename, options);
  assert.deepEqual(actual, expected);

  const runPage = (invoke) => {
    const context = vm.createContext({});
    vm.runInContext(actual.code, context);
    invoke(context);
    return JSON.stringify(context.__coverage__[filename]);
  };

  const pageOneCounters = runPage((ctx) => {
    ctx.first(1);
    ctx.first(-1);
  });
  const pageTwoCounters = runPage((ctx) => {
    ctx.second();
  });

  const pageOneActual = applyCounters(actual.coverageMap, actual.coverageHash, pageOneCounters);
  const pageOneExpected = reference.applyCounters(
    expected.coverageMap,
    expected.coverageHash,
    pageOneCounters,
  );
  assert.equal(pageOneActual, pageOneExpected);

  const pageTwoActual = applyCounters(actual.coverageMap, actual.coverageHash, pageTwoCounters);
  const pageTwoExpected = reference.applyCounters(
    expected.coverageMap,
    expected.coverageHash,
    pageTwoCounters,
  );
  assert.equal(pageTwoActual, pageTwoExpected);

  const merged = JSON.parse(
    reference.mergeCoverageMaps([
      JSON.stringify({ [filename]: JSON.parse(pageOneActual) }),
      JSON.stringify({ [filename]: JSON.parse(pageTwoActual) }),
    ]),
  );
  assert.deepEqual(merged[filename].f, { 0: 2, 1: 1 });
  assert.deepEqual(merged[filename].s, {});
  assert.deepEqual(merged[filename].b, {});
});

test("applyCounters error cases match oxc-coverage-instrument", () => {
  const source = "function f(x) { return x ? 1 : 2; }";
  const filename = "a.js";
  const res = instrument(source, filename, {
    counters: "functions",
    coverageMapStorage: "external",
  });

  const calls = [
    ["not-json", res.coverageHash, "{}"],
    [res.coverageMap, res.coverageHash, "not-json"],
    [res.coverageMap, res.coverageHash, JSON.stringify({ hash: res.coverageHash })],
    [res.coverageMap, res.coverageHash, JSON.stringify({ hash: "deadbeef", f: [1] })],
    [
      res.coverageMap,
      res.coverageHash,
      JSON.stringify({ path: "other.js", hash: res.coverageHash, f: [1] }),
    ],
    [
      res.coverageMap,
      res.coverageHash,
      JSON.stringify({ path: filename, hash: res.coverageHash, f: [1, 2] }),
    ],
  ];

  for (const args of calls) {
    const label = JSON.stringify(args);
    const expected = errorOf(() => reference.applyCounters(...args));
    assert.notEqual(expected, null, label);
    assert.deepEqual(
      errorOf(() => applyCounters(...args)),
      expected,
      label,
    );
  }
});

test("applyCounters matches oxc-coverage-instrument for all counters, bT, saturation, and branch arm mismatch", () => {
  const source = "function f(a, b) { return a || b; }";
  const filename = "logic.js";
  const res = instrument(source, filename, {
    counters: "all",
    coverageMapStorage: "external",
    reportLogic: true,
  });

  const saturatedCounters = JSON.stringify({
    path: filename,
    hash: res.coverageHash,
    s: [5000000000],
    f: [3],
    b: [[2, 1]],
    bT: { 0: [1, 1] },
  });
  assert.equal(
    applyCounters(res.coverageMap, res.coverageHash, saturatedCounters),
    reference.applyCounters(res.coverageMap, res.coverageHash, saturatedCounters),
  );
  const parsed = JSON.parse(applyCounters(res.coverageMap, res.coverageHash, saturatedCounters));
  assert.equal(parsed.s["0"], 4294967295);
  assert.deepEqual(parsed.bT, { 0: [1, 1] });

  const badArms = JSON.stringify({
    path: filename,
    hash: res.coverageHash,
    s: [1],
    f: [1],
    b: [[1]],
    bT: { 0: [1, 0] },
  });
  assert.deepEqual(
    errorOf(() => applyCounters(res.coverageMap, res.coverageHash, badArms)),
    errorOf(() => reference.applyCounters(res.coverageMap, res.coverageHash, badArms)),
  );
});
