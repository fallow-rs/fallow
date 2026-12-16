import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createMcpSessionRunner } from "../../../scripts/skill-eval/mcp-client.mjs";
import { audit } from "../loader.mjs";

// A change to classify increases both complexities by one point per branch.
// Compare the public wire rows, including the actual base and head values.
export async function checkAuditBudget(cli, mcp, runCli) {
  const root = mkdtempSync(join(tmpdir(), "audit-budget-"));
  try {
    cpSync(new URL("../../../tests/fixtures/complexity-project/", import.meta.url), root, {
      recursive: true,
    });
    const path = join(root, "src/complex.ts");
    const original = readFileSync(path, "utf8");
    const config = {
      rules: { "high-cyclomatic-complexity": "error", "high-cognitive-complexity": "error" },
      health: { maxCyclomatic: 5, maxCognitive: 5, maxCrap: 99999999 },
      audit: { deadCode: false, duplication: false, css: false },
    };
    writeFileSync(join(root, ".fallowrc.json"), JSON.stringify(config));
    const baseline = join(root, "saved.json");
    runCli(cli, root, ["health", "--save-baseline", baseline]);
    const git = (...args) => execFileSync("git", args, { cwd: root });
    git("init", "-q");
    git("add", ".");
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.com",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-qm",
      "base",
    );
    const { runMcpBatch } = createMcpSessionRunner({
      workspaceDir: root,
      proxyConfig: { command: mcp, args: [] },
    });
    const modes = ["off", "warn", "error"];
    for (const anchored of [false, true]) {
      for (const growth of [2, 4]) {
        const branches = Array.from(
          { length: growth },
          (_, i) => `  else if (n === ${11 + i}) return "other";\n`,
        ).join("");
        writeFileSync(path, original.replace("  else return", `${branches}  else return`));
        const { results } = runMcpBatch(
          modes.map((worsened) => ({
            tool: "audit",
            arguments: {
              root,
              base: "HEAD",
              worsened,
              health_baseline: anchored ? baseline : undefined,
            },
          })),
        );
        for (const [index, worsened] of modes.entries()) {
          const label = JSON.stringify({ anchored, growth, worsened });
          const report = runCli(cli, root, [
            "audit",
            "--base",
            "HEAD",
            "--worsened",
            worsened,
            ...(anchored ? ["--health-baseline", baseline] : []),
          ]);
          const node = await audit({
            root,
            base: "HEAD",
            worsened,
            healthBaseline: anchored ? baseline : undefined,
          });
          const exceeded = !anchored || growth > 2;
          const verdict = !exceeded ? "pass" : worsened === "error" ? "fail" : "warn";
          assert.equal(results[index].isError, false, results[index].text);
          for (const output of [report, node, results[index].data]) {
            assert.equal(output.verdict, verdict, label);
            assert.deepEqual(output.health.findings, report.health.findings, label);
            assert.deepEqual(output.attribution, report.attribution, label);
          }
          assert.equal(report.health.findings.length, 2, label);
          assert.equal(
            (JSON.stringify(report).match(/fallow health --save-baseline/g) ?? []).length,
            Number(!anchored && worsened === "error"),
            label,
          );
          for (const { details } of report.health.findings) {
            assert.equal(details.attribution, exceeded ? "worsened" : "inherited", label);
            if (exceeded) {
              assert.equal(details.anchor_source, anchored ? "baseline" : "base");
              assert.equal(details.anchor.cognitive, 13);
              assert.deepEqual(
                details.tolerance,
                anchored
                  ? { cyclomatic: 2, cognitive: 3, lines: 5 }
                  : { cyclomatic: 0, cognitive: 0, lines: 0 },
              );
            }
          }
        }
      }
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
