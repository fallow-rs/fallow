import assert from "node:assert/strict";
import { test } from "node:test";
import vm from "node:vm";
import { instrument } from "@fallow-cli/instrument";

import { sources } from "./sources.mjs";

const SOURCE = `
function sync(value) { return value * 2; }
function outer() { return sync(1) + sync(2); }
function fail() { throw new Error("expected"); }
function promised() { return Promise.resolve(3); }
function guarded() { try { return promised(); } finally { sync(0); } }
async function awaited() { await null; return sync(4); }
async function iterated(items) { for await (const item of items) sync(item); }
function* skipped() { yield 1; }
function idle() {}
globalThis.run = async () => {
  outer();
  try { fail(); } catch {}
  await guarded();
  await awaited();
  await iterated([1, 2]);
  return [...skipped()];
};
`;

const run = async (filename, options) => {
  const context = vm.createContext({ performance });
  vm.runInContext(instrument(SOURCE, filename, options).code, context);
  await context.run();
  // The objects of another realm have other prototypes, and `deepEqual` of the
  // strict assert module compares prototypes.
  return JSON.parse(
    JSON.stringify({ coverage: context.__coverage__, store: context.__fallow_wall_time__ }),
  );
};

test("the store has the documented shape and the keys of the coverage object", async () => {
  const filename = "/repo/src/a.js";
  const { coverage, store } = await run(filename, { wallTime: { sampleRate: 1 } });

  assert.deepEqual(Object.keys(store), Object.keys(coverage));
  const entry = store[filename];
  assert.deepEqual(Object.keys(entry).toSorted(), [
    "f",
    "hash",
    "path",
    "sampleEvery",
    "sampleRate",
  ]);
  assert.equal(entry.path, coverage[filename].path);
  assert.equal(entry.hash, coverage[filename].hash);
  assert.equal(entry.sampleRate, 1);
  assert.equal(entry.sampleEvery, 1);

  const samplesByName = {};
  for (const [id, timing] of Object.entries(entry.f)) {
    const { name } = coverage[filename].fnMap[id];
    samplesByName[name] = timing.samples;
    assert.deepEqual(
      Object.keys(timing).toSorted(),
      ["histogram", "maxTotalMs", "samples", "selfMs", "totalMs"],
      name,
    );
    assert.equal(timing.histogram.length, 16, name);
    assert.ok(
      timing.histogram.every((count) => Number.isInteger(count) && count >= 0),
      name,
    );
    assert.equal(
      timing.histogram.reduce((sum, count) => sum + count, 0),
      timing.samples,
      name,
    );
    assert.ok(timing.selfMs >= 0 && timing.selfMs <= timing.totalMs + 1e-6, name);
    assert.ok(timing.maxTotalMs >= 0 && timing.maxTotalMs <= timing.totalMs + 1e-6, name);
  }

  assert.deepEqual(samplesByName, {
    sync: 6,
    outer: 1,
    fail: 1,
    promised: 1,
    guarded: 1,
    awaited: 1,
    iterated: 1,
    run: 1,
  });
});

test("a call without wallTime does not create the store", async () => {
  const { coverage, store } = await run("a.js");
  assert.deepEqual(Object.keys(coverage), ["a.js"]);
  assert.equal(store, undefined);
});

test("each helper has the name of the coverage function and a fixed suffix", () => {
  // Readers of a CPU profile remove the frames of these names. A new suffix is
  // a change of that contract.
  const suffixes = "O ac ae ap ar as aw cd clz isp now P pop push r rec st t te tr ts wt x".split(
    " ",
  );
  const identifiers = (options) => {
    const { code } = instrument(SOURCE, "a.js", options);
    const base = /^function (cov_[0-9a-f]+)\(\)/mu.exec(code)?.[1];
    assert.ok(base, "the coverage function has a hexadecimal name");
    const names = new Set(code.match(/\bcov_\w+/gu));
    for (const name of names) assert.ok(name === base || name.startsWith(`${base}_`), name);
    return new Set([...names].map((name) => name.slice(base.length + 1)));
  };
  const added = [...identifiers({ wallTime: true }).difference(identifiers())];
  assert.deepEqual(added.toSorted(), suffixes.toSorted());
});

test("wallTime preserves the coverage map across all shared sources", () => {
  for (const counters of ["all", "functions"]) {
    for (const source of sources) {
      const baseOptions = {
        counters,
        sourceMap: true,
        stripTypescript: source.typescript === true,
      };
      const withoutWallTime = instrument(source.text, source.name, baseOptions);
      const withWallTime = instrument(source.text, source.name, {
        ...baseOptions,
        wallTime: { sampleRate: 0.5 },
      });
      assert.equal(withWallTime.coverageMap, withoutWallTime.coverageMap, source.name);
      assert.equal(withWallTime.coverageHash, withoutWallTime.coverageHash, source.name);
    }
  }
});

test("wallTime works with function counters and inline storage", async () => {
  const filename = "/repo/src/fn-only.js";
  const { coverage, store } = await run(filename, {
    counters: "functions",
    coverageMapStorage: "inline",
    wallTime: { sampleRate: 1 },
  });

  const cov = coverage[filename];
  assert.deepEqual(cov.statementMap, {});
  assert.deepEqual(cov.branchMap, {});
  assert.deepEqual(cov.s, {});
  assert.deepEqual(cov.b, {});

  const entry = store[filename];
  assert.equal(entry.path, cov.path);
  assert.equal(entry.hash, cov.hash);
  const samplesByName = Object.fromEntries(
    Object.entries(entry.f).map(([id, timing]) => [cov.fnMap[id].name, timing.samples]),
  );
  assert.deepEqual(samplesByName, {
    sync: 6,
    outer: 1,
    fail: 1,
    promised: 1,
    guarded: 1,
    awaited: 1,
    iterated: 1,
    run: 1,
  });
});
