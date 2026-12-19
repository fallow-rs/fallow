import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { missingCrates, releaseCrates } from "./check-release-crates.mjs";

const workflow = readFileSync(new URL("../.github/workflows/release.yml", import.meta.url), "utf8");

test("the release checks its crate names before the CI gate and any publication", () => {
  const crates = releaseCrates(workflow);
  assert.ok(crates.includes("fallow-cli"));
  assert.equal(crates.at(-1), "fallow");

  const check = workflow.indexOf("run: node scripts/check-release-crates.mjs\n");
  assert.ok(check > workflow.indexOf("\n  release-context:"));
  assert.ok(check < workflow.indexOf("run: node scripts/verify-release-ci.mjs"));
});

test("a crate is missing only on a 404, and an unclear answer is an error", async () => {
  const index = (status) => async (url) => ({
    status: url.endsWith("/fa/ll/fallow-new") ? status : 200,
  });
  const crates = ["fallow-cli", "fallow-new"];

  assert.deepEqual(await missingCrates(crates, index(404)), ["fallow-new"]);
  assert.deepEqual(await missingCrates(crates, index(200)), []);
  await assert.rejects(missingCrates(crates, index(503)), /fallow-new: HTTP 503/u);
});

test("the script starts as a process", () => {
  const script = fileURLToPath(new URL("./check-release-crates.mjs", import.meta.url));
  const result = spawnSync(process.execPath, [script, "--help"], { encoding: "utf8" });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /^Usage: node scripts\/check-release-crates\.mjs/u);
});
