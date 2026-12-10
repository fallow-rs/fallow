import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";

import {
  LOOP_TIMEOUT_NAME,
  WALL_LOOP_TIMEOUT_NAME,
  installFallowMutation,
} from "../src/runtime/global.mjs";

// Node before 22.19 and 23.9 has no thread CPU clock, so the runtime falls
// back to wall time and its own error name.
const HAS_THREAD_CLOCK = typeof process.threadCpuUsage === "function";
const EXPECTED_LOOP_TIMEOUT_NAME = HAS_THREAD_CLOCK ? LOOP_TIMEOUT_NAME : WALL_LOOP_TIMEOUT_NAME;

test("a() is true only for the active mutant", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  assert.equal(runtime.a("m1"), false);
  control.setActive("m1");
  assert.equal(runtime.a("m1"), true);
  assert.equal(runtime.a("m2"), false);
  control.setActive(null);
  assert.equal(runtime.a("m1"), false);
});

test("c() records a hit for the current test, and a static hit outside a test", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  runtime.c("m3");
  control.startTest();
  runtime.c("m1");
  runtime.c("m1");
  runtime.c("m2");
  assert.deepEqual(control.finishTest(), { hits: ["m1", "m2"], staticHits: ["m3"], seen: true });

  control.startTest();
  runtime.c("m4");
  assert.deepEqual(control.finishTest(), { hits: ["m4"], staticHits: [], seen: true });

  runtime.c("m5");
  control.startTest();
  assert.deepEqual(control.finishTest(), { hits: [], staticHits: ["m5"], seen: true });
});

test("concurrent tests lose no hit, and a hit while any test runs is not static", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startTest();
  runtime.c("m1");
  control.startTest();
  runtime.c("m2");
  assert.deepEqual(control.finishTest(), { hits: ["m1", "m2"], staticHits: [], seen: true });
  runtime.c("m3");
  assert.deepEqual(control.finishTest(), { hits: ["m3"], staticHits: [], seen: true });
  runtime.c("m4");
  control.startTest();
  assert.deepEqual(control.finishTest(), { hits: [], staticHits: ["m4"], seen: true });
});

test("a new test file starts with no running test", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startTest();
  control.startFile();
  runtime.c("m1");
  assert.deepEqual(control.finishTest(), { hits: [], staticHits: ["m1"], seen: true });
});

test("a file keeps its seen flag after the hits of a test are taken", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.startTest();
  assert.equal(control.finishTest().seen, false, "a test with no hit");
  control.startTest();
  runtime.c("m1");
  assert.equal(control.finishTest().seen, true);
  control.startTest();
  assert.deepEqual(control.finishTest(), { hits: [], staticHits: [], seen: true });
  control.startFile();
  control.startTest();
  assert.equal(control.finishTest().seen, false, "a new file starts unseen");
});

test("a reach probe alone does not make a test seen", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  runtime.c("r1");
  control.startTest();
  runtime.c("r2");
  assert.deepEqual(control.finishTest(), { hits: ["r2"], staticHits: ["r1"], seen: false });
  control.startTest();
  runtime.c("m1");
  assert.equal(control.finishTest().seen, true);
});

const spin = (runtime, id, until) => {
  while (performance.now() < until) runtime.a(id);
};

test("a() throws a loop timeout when the active mutant runs past the loop budget in a test", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.setActive("m1");
  control.setLoopBudget(20);
  control.startTest();
  assert.throws(
    () => spin(runtime, "m1", performance.now() + 5_000),
    (error) => {
      assert.equal(error.name, EXPECTED_LOOP_TIMEOUT_NAME);
      assert.match(error.message, /^Test timed out in 20ms/u);
      return true;
    },
  );
  control.finishTest();
  control.setActive(null);
  control.setLoopBudget(null);
});

test("a mutant run throws a loop timeout from any site that it evaluates past the budget", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.setActive("m1");
  control.setLoopBudget(5);
  control.startTest();
  assert.throws(() => spin(runtime, "m2", performance.now() + 5_000), {
    name: EXPECTED_LOOP_TIMEOUT_NAME,
  });
  control.finishTest();
  control.setActive(null);
  control.setLoopBudget(null);
});

test("a() never throws without an active mutant, outside a test, or without a loop budget", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.setLoopBudget(5);
  control.startTest();
  assert.doesNotThrow(() => spin(runtime, "m2", performance.now() + 30));
  control.finishTest();
  control.setActive("m1");
  assert.doesNotThrow(() => spin(runtime, "m1", performance.now() + 30));
  control.setLoopBudget(null);
  control.startTest();
  assert.doesNotThrow(() => spin(runtime, "m1", performance.now() + 30));
  control.finishTest();
  control.setActive(null);
});

test("the loop budget counts the time of the earlier tests of the file", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.setActive("m1");
  control.setLoopBudget(40);
  control.startTest();
  spin(runtime, "m1", performance.now() + 30);
  control.finishTest();
  control.startTest();
  assert.throws(() => spin(runtime, "m1", performance.now() + 5_000), {
    name: EXPECTED_LOOP_TIMEOUT_NAME,
  });
  control.finishTest();
  control.startFile();
  control.startTest();
  assert.doesNotThrow(() => spin(runtime, "m1", performance.now() + 20));
  control.finishTest();
  control.setActive(null);
  control.setLoopBudget(null);
});

test("a replaced clock in a test neither throws from a() nor moves the loop budget", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  const thread = Object.getOwnPropertyDescriptor(process, "threadCpuUsage");
  const perf = Object.getOwnPropertyDescriptor(globalThis, "performance");
  const evaluate = () => {
    for (let i = 0; i < 1_000; i += 1) runtime.a("m1");
  };
  control.startFile();
  control.setActive("m1");
  control.setLoopBudget(1_000);
  control.startTest();
  try {
    process.threadCpuUsage = () => ({ user: 1e15, system: 0 });
    Object.defineProperty(globalThis, "performance", {
      configurable: true,
      value: { now: () => 1e12 },
    });
    assert.doesNotThrow(evaluate, "a replaced clock moved the loop budget");
    process.threadCpuUsage = () => {
      throw new Error("stubbed clock");
    };
    Object.defineProperty(globalThis, "performance", {
      configurable: true,
      value: {
        now() {
          throw new Error("stubbed clock");
        },
      },
    });
    assert.doesNotThrow(evaluate, "a stubbed clock error reached the caller of a()");
  } finally {
    if (thread === undefined) delete process.threadCpuUsage;
    else Object.defineProperty(process, "threadCpuUsage", thread);
    Object.defineProperty(globalThis, "performance", perf);
    control.finishTest();
    control.setActive(null);
    control.setLoopBudget(null);
  }
});

test("without a thread CPU clock, the loop budget uses wall time and its own error name", () => {
  const script = `
    delete process.threadCpuUsage;
    const { installFallowMutation, WALL_LOOP_TIMEOUT_NAME } = await import(${JSON.stringify(
      new URL("../src/runtime/global.mjs", import.meta.url).href,
    )});
    const control = installFallowMutation();
    control.startFile();
    control.setActive("m1");
    control.setLoopBudget(20);
    control.startTest();
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 60);
    try {
      for (let i = 0; i < 1_000; i += 1) globalThis.__fallowMutation.a("m1");
      console.log("no-throw");
    } catch (error) {
      console.log(error.name === WALL_LOOP_TIMEOUT_NAME ? "wall" : error.name);
    }
  `;
  const output = execFileSync(process.execPath, ["--input-type=module", "-e", script], {
    encoding: "utf8",
  });
  assert.equal(output.trim(), "wall");
});

test("each test starts its own count of site evaluations", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  const evaluate = () => {
    for (let i = 0; i < 100; i += 1) runtime.a("m1");
  };
  control.startFile();
  control.setActive("m1");
  control.setLoopBudget(1);
  control.startTest();
  evaluate();
  control.finishTest();
  control.startTest();
  const until = performance.now() + 5;
  while (performance.now() < until) {
    // Spend test time with no evaluation of the active mutant.
  }
  try {
    assert.doesNotThrow(evaluate, "the evaluations of the earlier test started a check");
  } finally {
    control.finishTest();
    control.setActive(null);
    control.setLoopBudget(null);
  }
});

test(
  "time that a test spends waiting does not use the loop budget",
  { skip: !HAS_THREAD_CLOCK && "the runtime has no thread CPU clock" },
  () => {
    const control = installFallowMutation();
    const runtime = globalThis.__fallowMutation;
    control.startFile();
    control.setActive("m1");
    control.setLoopBudget(20);
    control.startTest();
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 60);
    try {
      assert.doesNotThrow(() => {
        for (let i = 0; i < 1_000; i += 1) runtime.a("m1");
      }, "a wait of 60 ms used a loop budget of 20 ms");
    } finally {
      control.finishTest();
      control.setActive(null);
      control.setLoopBudget(null);
    }
  },
);

test("a() and c() and r() never throw", () => {
  installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  const hostile = {
    toString() {
      throw new Error("boom");
    },
  };
  assert.equal(runtime.a(hostile), false);
  assert.doesNotThrow(() => runtime.c(hostile));
  assert.doesNotThrow(() => runtime.a.call(undefined, "m1"));
  assert.doesNotThrow(() => runtime.c.call(undefined, "m1"));
  assert.doesNotThrow(() => runtime.r(hostile));
  assert.doesNotThrow(() => runtime.r.call(undefined, "r1.0"));
});

test("a second install keeps one runtime object", () => {
  const first = installFallowMutation();
  first.setActive("m7");
  const second = installFallowMutation();
  assert.equal(globalThis.__fallowMutation.a("m7"), true);
  second.setActive(null);
  assert.equal(globalThis.__fallowMutation.a("m7"), false);
});

test("filesSeen() counts each test file that one runtime state starts", () => {
  const control = installFallowMutation();
  const before = control.filesSeen();
  control.startFile();
  assert.equal(control.filesSeen(), before + 1);
  control.startFile();
  assert.equal(control.filesSeen(), before + 2, "a second file in one state is visible");
  assert.equal(installFallowMutation().filesSeen(), before + 2, "a new install keeps the state");
});

test("takeStaticProbes() takes the probe ids outside each test and keeps the mutant ids", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.finishTest();
  runtime.c("r1.m");
  runtime.c("m9");
  assert.deepEqual(control.takeStaticProbes(), ["r1.m"]);
  control.startTest();
  const { hits, staticHits } = control.finishTest();
  assert.deepEqual({ hits, staticHits }, { hits: [], staticHits: ["m9"] });
});

test("r() records a probe like c() with no active mutant", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startFile();
  runtime.r("r1.m");
  control.startTest();
  runtime.r("r1.0");
  assert.deepEqual(control.finishTest(), { hits: ["r1.0"], staticHits: ["r1.m"], seen: false });
});

test("r() records no probe in a mutant run", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.startFile();
  control.setActive("m1");
  try {
    control.startTest();
    runtime.r("r1.0");
    runtime.c("m1");
    assert.deepEqual(control.finishTest(), { hits: ["m1"], staticHits: [], seen: true });
  } finally {
    control.setActive(null);
  }
});

// The prelude calls r() with a probe id at most once in each epoch. A step
// that keeps the epoch would lose the probes of the next test or file.
test("each step that moves or takes the hits starts a new probe epoch", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  const steps = {
    startFile: () => control.startFile(),
    startTest: () => control.startTest(),
    finishTest: () => control.finishTest(),
    takeStaticProbes: () => control.takeStaticProbes(),
    setActive: () => control.setActive(null),
    startCall: () => control.startCall(1_000),
  };
  for (const [name, step] of Object.entries(steps)) {
    const before = runtime.g;
    step();
    assert.notEqual(runtime.g, before, name);
  }
  control.finishCall();
  control.finishTest();
});

test("o() returns the original value and records whether each mutant agrees", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startTest();
  const [left, right] = [2, 1];
  const operands = () => [left, right];
  assert.equal(
    runtime.o(true, operands, [
      "m1",
      () => left >= right,
      "m2",
      () => left < right,
      "m3",
      () => {
        throw new Error("x");
      },
    ]),
    true,
  );
  assert.equal(runtime.o(Number.NaN, null, ["m4", () => Number.NaN]), Number.NaN);
  assert.deepEqual(control.finishTest().hits.toSorted(), [
    "om1:e",
    "om1:p:2|1",
    "om1:t",
    "om2:d",
    "om2:t",
    "om3:d",
    "om3:t",
    "om4:e",
  ]);
});

test("o() keeps at most 3 operand pairs of a mutant in one test, and no string", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startTest();
  for (const value of [1, 2, 3, 4, 2]) runtime.o(false, () => [value, -0], ["m5", () => false]);
  runtime.o(false, () => ["secret", 1], ["m6", () => false]);
  runtime.o(false, () => [null, 10n], ["m7", () => false]);
  const hits = control
    .finishTest()
    .hits.filter((id) => id.includes(":p:"))
    .toSorted();
  assert.deepEqual(hits, ["om5:p:1|-0", "om5:p:2|-0", "om5:p:3|-0", "om7:p:null|10n"]);
  control.startTest();
  runtime.o(false, () => [9, 9], ["m5", () => false]);
  assert.deepEqual(
    control.finishTest().hits.filter((id) => id.includes(":p:")),
    ["om5:p:9|9"],
  );
});

test("o() observes nothing while a mutant is active", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive("m1");
  control.startTest();
  let called = false;
  assert.equal(
    runtime.o(1, null, [
      "m8",
      () => {
        called = true;
        return 2;
      },
    ]),
    1,
  );
  assert.equal(called, false);
  assert.deepEqual(control.finishTest().hits, []);
  control.setActive(null);
});

test("o() compares a condition mutant by truthiness and records the branch", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startTest();
  const count = 1;
  runtime.o(count, null, ["?m10", () => true, "m11", () => true]);
  assert.deepEqual(control.finishTest().hits.toSorted(), ["om10:e", "om10:t", "om11:d"]);
});

test("o() tells 0 from -0, because a division shows the sign", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startTest();
  const zero = 0;
  runtime.o(-zero, null, ["m12", () => +zero]);
  assert.deepEqual(control.finishTest().hits, ["om12:d"]);
});

test("o() keeps the smallest operand pairs in any order, and no long operand", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  const pairsOf = (values) => {
    control.startTest();
    for (const value of values) runtime.o(false, () => [value, 9], ["m13", () => false]);
    runtime.o(false, () => [10n ** 40n, 1n], ["m14", () => false]);
    return control
      .finishTest()
      .hits.filter((id) => id.includes(":p:"))
      .toSorted();
  };
  const expected = ["om13:p:1|9", "om13:p:2|9", "om13:p:3|9"];
  assert.deepEqual(pairsOf([1, 2, 3, 4]), expected);
  assert.deepEqual(pairsOf([4, 3, 2, 1]), expected);
});

test("o() orders pairs by operand, as the report sorts them: 1 before 10", () => {
  const control = installFallowMutation();
  const runtime = globalThis.__fallowMutation;
  control.setActive(null);
  control.startTest();
  for (const value of [12, 11, 10, 1]) runtime.o(false, () => [value, 99], ["m15", () => false]);
  const kept = control.finishTest().hits.filter((id) => id.includes(":p:"));
  assert.deepEqual(kept.toSorted(), ["om15:p:10|99", "om15:p:11|99", "om15:p:1|99"].toSorted());
});

test("a moved function body records its reach probe through global __fallow_m_r", () => {
  Object.defineProperty(globalThis, "__fallow_m_r", {
    get() {
      throw new Error("unrelated getter");
    },
    configurable: true,
  });
  const control = installFallowMutation();
  control.setActive(null);
  control.startTest();
  const cloned = new Function(
    'return function route() { typeof __fallow_m_r=="function"&&__fallow_m_r(0,"0123456789abcdef"); return 4; }',
  )();
  assert.equal(cloned(), 4);
  assert.deepEqual(control.finishTest().hits, ["r0123456789abcdef.0"]);
});
