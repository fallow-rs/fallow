import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { checkCrates, releaseCrates } from "./check-release-crates.mjs";

const workflow = readFileSync(new URL("../.github/workflows/release.yml", import.meta.url), "utf8");

const publishStep = (crates) => `
  publish-crates:
    steps:
      - name: Publish crates to crates.io
        run: |
          for crate in ${crates}; do
            publish "$crate"
          done

  next-job:
    steps: []
`;

test("the release checks its crate names before the CI gate and any publication", () => {
  const crates = releaseCrates(workflow);
  assert.ok(crates.length > 2 && crates.includes("fallow-cli"));
  assert.equal(new Set(crates).size, crates.length);

  const check = workflow.indexOf("run: node scripts/check-release-crates.mjs\n");
  assert.ok(check > workflow.indexOf("\n  release-context:"));
  assert.ok(check < workflow.indexOf("run: node scripts/verify-release-ci.mjs"));
});

test("the crate names come only from the publish step", () => {
  const other = "  other:\n    steps:\n      - run: |\n          for crate in fallow-cli; do\n";
  assert.deepEqual(releaseCrates(`${other}${publishStep("fallow-io fallow-new")}${other}`), [
    "fallow-io",
    "fallow-new",
    "fallow",
  ]);
  assert.throws(() => releaseCrates(other), /no `for crate/u);
});

test("a missing crate gives exit code 1, and an unclear answer is an error", async () => {
  const steps = publishStep("fallow-io fallow-new");
  const waits = [];
  const run = (answers) => {
    const queue = [...answers];
    const fetchIndex = async (url) =>
      new Response(null, url.endsWith("/fa/ll/fallow-new") ? queue.shift() : { status: 200 });
    return checkCrates(steps, { fetchIndex, wait: async (ms) => waits.push(ms) });
  };

  assert.equal(await run([{ status: 200 }]), 0);
  assert.equal(await run([{ status: 404 }]), 1);
  assert.deepEqual(waits, []);

  const limited = { status: 429, headers: { "retry-after": "30" } };
  assert.equal(await run([limited, { status: 503 }, { status: 200 }]), 0);
  assert.deepEqual(waits, [30_000, 5000]);

  await assert.rejects(
    run(Array.from({ length: 4 }, () => ({ status: 503 }))),
    /fallow-new: HTTP 503/u,
  );
});

test("the script starts as a process", () => {
  const script = fileURLToPath(new URL("./check-release-crates.mjs", import.meta.url));
  const result = spawnSync(process.execPath, [script, "--help"], { encoding: "utf8" });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /^Usage: node scripts\/check-release-crates\.mjs/u);
});
