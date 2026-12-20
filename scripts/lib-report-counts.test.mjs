import assert from "node:assert/strict";
import { test } from "node:test";

import { fallowFindingCounts, fallowFindingTotal, knipFindingTotal } from "./lib/report-counts.mjs";

test("Fallow reads counts from the summary", () => {
  const report = {
    total_findings: 1,
    summary: { total_findings: 1, unused_files: 1, unused_exports: 0 },
    unused_files: [{}],
    next_steps: [{}, {}],
    workspace_diagnostics: [{}],
  };
  assert.equal(fallowFindingTotal(report), 1);
  assert.deepEqual(fallowFindingCounts(report), { unused_files: 1 });
});

test("fallowFindingTotal gives null without a summary count", () => {
  assert.equal(fallowFindingTotal({ unused_files: [{}] }), null);
  assert.equal(fallowFindingTotal({ summary: { total_findings: 4 } }), 4);
});

test("knipFindingTotal counts each issue of each file row", () => {
  const report = {
    files: ["a.ts"],
    issues: [
      {
        file: "b.ts",
        owners: ["@x"],
        exports: [{}, {}],
        types: [{}],
        enumMembers: { E: [{}, {}] },
      },
    ],
  };
  assert.equal(knipFindingTotal(report), 6);
});
