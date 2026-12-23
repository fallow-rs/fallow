import { expect, it } from "vitest";
import { parseReport, visibleRuleCounts, type CheckResult } from "../src/report.js";

it("counts only visible rules in the combined check view", () => {
  const section = (rule: string) => ({
    summary: { by_rule: { [rule]: 1 } },
    findings: [{ rule, details: { path: "index.ts" }, finding_id: rule, actions: [] }],
  });
  const result = parseReport(
    JSON.stringify({
      kind: "combined",
      protocol_version: 1,
      schema_version: 1,
      dead_code: section("unused-export"),
      architecture: section("boundary-violation"),
    }),
  ) as { check: CheckResult };
  expect(visibleRuleCounts(result.check)).toEqual({
    by_rule: { "unused-export": 1, "boundary-violation": 1 },
  });
  result.check.unused_exports.length = 0;
  expect(visibleRuleCounts(result.check)).toEqual({ by_rule: { "boundary-violation": 1 } });
});

it("rejects reports without the v4 envelope or with retired sections", () => {
  expect(() => parseReport('{"dupes":{}}')).toThrow("report version");
  expect(() =>
    parseReport(JSON.stringify({ protocol_version: 1, schema_version: 1, dupes: null })),
  ).toThrow("duplication");
  expect(() =>
    parseReport(
      JSON.stringify({
        protocol_version: 1,
        schema_version: 1,
        dead_code: { summary: { total_issues: 0 } },
      }),
    ),
  ).toThrow("total_findings");
});

it("reads the findings of a run without the dead-code section", () => {
  const typeAware = { executed: false };
  const result = parseReport(
    JSON.stringify({
      kind: "combined",
      protocol_version: 1,
      schema_version: 1,
      skipped: [{ analysis: "dead-code", reason: "not-requested" }],
      _meta: { architecture: { type_aware: typeAware } },
      architecture: {
        summary: { by_rule: { "boundary-violation": 1 } },
        findings: [
          {
            rule: "boundary-violation",
            details: { path: "index.ts" },
            finding_id: "one",
            actions: [],
          },
        ],
      },
    }),
  ) as { check: CheckResult; _meta: { check: unknown } };
  expect(result.check.boundary_violations).toHaveLength(1);
  expect(result.check.unused_exports).toHaveLength(0);
  expect(result._meta.check).toEqual({ type_aware: typeAware });
});
