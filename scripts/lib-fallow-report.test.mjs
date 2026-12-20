import assert from "node:assert/strict";
import { test } from "node:test";

import { fallowFindings, fallowStylingFindings } from "./lib/fallow-report.mjs";

const styling = { rule: "css-token-drift", details: { code: "css-token-drift", path: "a.css" } };
const complexity = { rule: "high-complexity", details: { path: "a.ts" } };
const countRules = (findings) => {
  const counts = {};
  for (const { rule } of findings) counts[rule] = (counts[rule] ?? 0) + 1;
  return counts;
};
const section = (findings) => ({
  summary: { total_findings: findings.length, by_rule: countRules(findings) },
  findings,
});
const report = (kind, findings) => ({ kind, protocol_version: 1, ...section(findings) });

test("fallowFindings returns the rows of a v4 report", () => {
  assert.deepEqual(fallowFindings(report("health", [styling]), "health"), [styling]);
});

test("fallowFindings rejects each report that could read as zero findings", () => {
  const valid = report("dead-code", []);
  for (const [value, message] of [
    [{ kind: "dead-code", total_issues: 1, unused_files: [{ path: "a.ts" }] }, /protocol_version/],
    [{ ...valid, kind: "combined" }, /kind combined, expected dead-code/],
    [{ ...valid, findings: undefined }, /no findings array/],
    [{ ...valid, findings: [{ path: "a.ts" }] }, /without a rule or details/],
    [{ ...valid, summary: { total_findings: 2 } }, /0 findings, but summary.total_findings is 2/],
    [{ ...valid, summary: undefined }, /summary.total_findings is undefined/],
    [{ ...valid, total_findings: 1 }, /0 findings, but total_findings is 1/],
    [{ ...valid, summary: { total_findings: 0 } }, /differ from summary.by_rule/],
    [
      { ...valid, summary: { total_findings: 0, by_rule: { "unused-file": 1 } } },
      /differ from summary.by_rule/,
    ],
  ]) {
    assert.throws(() => fallowFindings(value, "dead-code"), message);
  }
});

test("fallowStylingFindings reads health reports and the health section of audit reports", () => {
  const audit = { kind: "audit", protocol_version: 1, changed_files_count: 1 };
  const rows = [complexity, styling];

  assert.deepEqual(fallowStylingFindings(report("health", rows)), [styling.details]);
  assert.deepEqual(fallowStylingFindings({ ...audit, health: section(rows) }), [styling.details]);
  assert.deepEqual(fallowStylingFindings({ ...audit, changed_files_count: 0 }), []);
  const withoutCode = { rule: styling.rule, details: { path: "a.css" } };
  assert.throws(
    () => fallowStylingFindings(report("health", [withoutCode])),
    /css-token-drift finding has code undefined/,
  );
  assert.throws(() => fallowStylingFindings(audit), /health section .* has no findings array/);
});
