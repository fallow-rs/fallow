import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { fallowMutation } from "./vitest.mjs";

const PLAN_ENV = "FALLOW_MUTATION_TEST_RUN";

function writePlanFixture(t, pluginSource) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vitest-entry-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const pluginPath = path.join(dir, "plugin.mjs");
  const planPath = path.join(dir, "plan.json");
  fs.writeFileSync(pluginPath, pluginSource);
  fs.writeFileSync(planPath, JSON.stringify({ format: 2, plugin: pluginPath }));
  return { dir, planPath, pluginPath };
}

test("fallowMutation caches distinct (planPath, coverage) combinations independently", async (t) => {
  const previous = process.env[PLAN_ENV];
  t.after(() => {
    if (previous === undefined) delete process.env[PLAN_ENV];
    else process.env[PLAN_ENV] = previous;
  });

  const first = writePlanFixture(
    t,
    `let calls = 0;
export function testRunPlugins(plan, options) {
  calls += 1;
  return [{ plan: plan.plugin, coverage: Boolean(options?.coverage), calls }];
}
`,
  );
  const second = writePlanFixture(
    t,
    `export function testRunPlugins(plan, options) {
  return [{ plan: plan.plugin, coverage: Boolean(options?.coverage), second: true }];
}
`,
  );

  process.env[PLAN_ENV] = first.planPath;
  const noCovA = await fallowMutation({ coverage: false });
  const noCovB = await fallowMutation({ coverage: false });
  assert.deepEqual(noCovA, noCovB, "same key reuses cached promise");
  assert.equal(noCovA[0].calls, 1);

  const withCov = await fallowMutation({ coverage: true });
  assert.equal(withCov[0].coverage, true, "distinct coverage option must not reuse stale cache");
  assert.equal(withCov[0].calls, 2);

  process.env[PLAN_ENV] = second.planPath;
  const otherPlan = await fallowMutation({ coverage: false });
  assert.equal(otherPlan[0].second, true, "distinct planPath must not reuse stale cache");
});

test("fallowMutation evicts rejected promises so subsequent calls can succeed", async (t) => {
  const previous = process.env[PLAN_ENV];
  t.after(() => {
    if (previous === undefined) delete process.env[PLAN_ENV];
    else process.env[PLAN_ENV] = previous;
  });

  const fixture = writePlanFixture(
    t,
    `let attempts = 0;
export function testRunPlugins() {
  attempts += 1;
  if (attempts === 1) {
    return Promise.reject(new Error("transient failure"));
  }
  return Promise.resolve([{ recovered: true, attempts }]);
}
`,
  );

  process.env[PLAN_ENV] = fixture.planPath;
  await assert.rejects(() => fallowMutation(), /transient failure/);

  const recovered = await fallowMutation();
  assert.deepEqual(recovered, [{ recovered: true, attempts: 2 }]);
});
