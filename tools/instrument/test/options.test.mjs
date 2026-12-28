import assert from "node:assert/strict";
import { test } from "node:test";
import { instrument } from "@fallow-cli/instrument";
import * as reference from "oxc-coverage-instrument";

const SOURCE = "function f() { return 1; }";

const errorOf = (call) => {
  try {
    call();
  } catch (error) {
    return { name: error.name, code: error.code, message: error.message };
  }
  return null;
};

const samples = (wallTime) =>
  instrument(SOURCE, "a.js", { wallTime }).code.includes("__fallow_wall_time__");

test("wallTime accepts a boolean and an object with an optional rate", () => {
  for (const wallTime of [true, {}, { sampleRate: undefined }, { sampleRate: 0.5 }]) {
    assert.equal(samples(wallTime), true, JSON.stringify(wallTime));
  }
  for (const wallTime of [false, null, undefined]) {
    assert.equal(samples(wallTime), false, String(wallTime));
  }
});

test("sampleRate sets the stride of the store entry", () => {
  const strideOf = (wallTime) =>
    /sampleEvery: (\d+)/u.exec(instrument(SOURCE, "a.js", { wallTime }).code)?.[1];
  assert.equal(strideOf(true), "100");
  assert.equal(strideOf({}), "100");
  assert.equal(strideOf({ sampleRate: 1 }), "1");
  assert.equal(strideOf({ sampleRate: 0.25 }), "4");
});

test("invalid wallTime options return InvalidArg", () => {
  for (const sampleRate of [0, -1, 1.5]) {
    assert.throws(
      () => instrument(SOURCE, "a.js", { wallTime: { sampleRate } }),
      {
        code: "InvalidArg",
        message: /wallTime\.sampleRate must be a finite number in \(0, 1\]/u,
      },
      String(sampleRate),
    );
  }
  for (const sampleRate of [Number.NaN, Number.POSITIVE_INFINITY]) {
    assert.throws(
      () => instrument(SOURCE, "a.js", { wallTime: { sampleRate } }),
      {
        code: "InvalidArg",
        message: /Failed to convert js number to serde_json::Number/u,
      },
      String(sampleRate),
    );
  }
  assert.throws(() => instrument(SOURCE, "a.js", { wallTime: { sampleRate: 1e-12 } }), {
    code: "InvalidArg",
    message: /wallTime\.sampleRate stride exceeds/u,
  });
  for (const wallTime of [
    { sampleRate: "1" },
    "true",
    1,
    [],
    { rate: 1 },
    { sampleRate: 1, rate: 1 },
  ]) {
    assert.throws(
      () => instrument(SOURCE, "a.js", { wallTime }),
      {
        code: "InvalidArg",
        message: /^invalid instrument options:/u,
      },
      JSON.stringify(wallTime),
    );
  }
});

test("an invalid call gives the error of oxc-coverage-instrument", () => {
  const calls = [
    { coverageVariable: "1a" },
    { coverageVariable: "toString" },
    { emitDecoratorMetadata: true },
    { sourceType: "json" },
    { sourceMap: "yes" },
    { counters: "statements" },
    { coverageMapStorage: "memory" },
    { counters: "functions", trackOptionalChainBranches: true },
    { counters: "functions", reportLogic: true },
    "options",
    3,
  ].map((options) => [SOURCE, "a.js", options]);
  calls.push(["function (", "a.js"], [SOURCE], [1, "a.js"]);

  for (const args of calls) {
    const label = JSON.stringify(args);
    const expected = errorOf(() => reference.instrument(...args));
    assert.notEqual(expected, null, label);
    assert.deepEqual(
      errorOf(() => instrument(...args)),
      expected,
      label,
    );
  }
});

test("wallTime rejects coverageMapStorage: 'external'", () => {
  for (const wallTime of [true, {}, { sampleRate: 1 }]) {
    assert.throws(
      () => instrument(SOURCE, "a.js", { coverageMapStorage: "external", wallTime }),
      {
        code: "InvalidArg",
        message: /wallTime cannot be combined with coverageMapStorage: 'external'/u,
      },
      JSON.stringify(wallTime),
    );
  }
  for (const wallTime of [false, null, undefined]) {
    const result = instrument(SOURCE, "a.js", { coverageMapStorage: "external", wallTime });
    assert.equal(result.code.includes("__fallow_wall_time__"), false, String(wallTime));
  }
});

test("an unknown option is an error", () => {
  for (const name of ["unknownOption", "functionIdentityOverlay"]) {
    assert.throws(() => instrument(SOURCE, "a.js", { [name]: true }), {
      code: "InvalidArg",
      message: new RegExp(`^invalid instrument options: unknown field \`${name}\``, "u"),
    });
  }
});
