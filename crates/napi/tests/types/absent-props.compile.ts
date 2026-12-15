import { analyze, audit } from "../../types/index.js";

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
  const combined: "combined" = (await analyze()).kind;
  const review: "audit" = (await audit({ onlyAnalyses: ["dead-code"] })).kind;
  void [combined, review];
  // @ts-expect-error Only the duplication analysis accepts minTokens.
  await analyze({ kind: "flags", minTokens: 10 });
}
void consume;
