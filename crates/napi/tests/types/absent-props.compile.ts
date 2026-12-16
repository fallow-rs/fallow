import { analyze, audit, guard, inspect } from "../../types/index.js";

async function consume() {
  const report = await analyze({
    kind: "dead-code",
    onlyRules: ["absent-component-prop", "constant-parameter"],
  });
  for (const finding of report.findings) {
    if (finding.rule === "absent-component-prop") {
      const defaults: boolean = finding.details.has_default;
      const callers: string[] = finding.details.inspected_call_sites.map((caller) => caller.path);
      void [defaults, callers];
    }
    if (finding.rule === "constant-parameter") {
      const reason: string = finding.details.reason;
      void reason;
    }
  }
  const counts = await analyze({ kind: "dead-code", summary: true });
  const total: number = counts.summary.total_findings;
  // @ts-expect-error A summary omits the findings array.
  void counts.findings.length;
  const flags = await analyze({ kind: "flags", summary: true });
  const flagCount: number = flags.total_flags;
  const auditCounts = await audit({ summary: true });
  void [total, flagCount, auditCounts.verdict];
  const combinedReport = await analyze();
  const combined: "combined" = combinedReport.kind;
  void combinedReport.health?.findings;
  const combinedCounts = await analyze({ summary: true });
  void combinedCounts.health?.health_score?.score;
  // @ts-expect-error A section in a combined summary omits its findings.
  void combinedCounts.health?.findings;
  const review: "audit" = (await audit({ onlyAnalyses: ["dead-code"] })).kind;
  const brief = await audit({ view: "brief" });
  const { files, exit_code, type_aware } = await guard({ files: ["src/main.ts"] });
  const evidence = await inspect({
    target: { type: "symbol", file: "src/main.ts", exportName: "main" },
  });
  void [
    combined,
    review,
    brief.verdict,
    exit_code,
    type_aware.enabled,
    files[0]?.boundary.allowed_zones,
    evidence.evidence,
  ];
  // @ts-expect-error Only the duplication analysis accepts minTokens.
  await analyze({ kind: "flags", minTokens: 10 });
}
void consume;
