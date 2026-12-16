import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { analyze } from "../loader.mjs";

export async function checkConfigPaths() {
  const repo = fileURLToPath(
    new URL("../../../tests/fixtures/config-ancestor-plugins/", import.meta.url),
  );
  const pkg = join(repo, "packages/app");
  for (const root of [repo, pkg]) {
    const report = await analyze({ kind: "dead-code", root, noCache: true });
    const unused = report.findings.filter((f) => f.rule === "unused-file");
    assert.deepEqual(
      unused.map((f) => f.location.path),
      [root === repo ? "packages/app/local-only.ts" : "local-only.ts"],
    );
    const warnings = (report.workspace_diagnostics ?? []).filter(
      (w) => w.kind === "plugin-files-ignored",
    );
    assert.deepEqual(
      warnings.map((w) => w.files),
      root === repo
        ? []
        : [["packages/app/.fallow/plugins/old.json", "packages/app/fallow-plugin-local.json"]],
    );
  }
  const top = mkdtempSync(join(tmpdir(), "fallow-config-"));
  try {
    const app = join(top, "packages/app");
    mkdirSync(join(top, ".git"));
    mkdirSync(join(app, "src/generated"), { recursive: true });
    writeFileSync(join(app, "package.json"), '{"name":"app","main":"index.ts"}');
    writeFileSync(join(app, "index.ts"), "export {};");
    writeFileSync(join(app, "src/generated/a.ts"), "export const a = 1;");
    for (const [glob, count] of [
      ["packages/app/src/generated/**", 0],
      ["src/generated/**", 1],
    ]) {
      writeFileSync(join(top, ".fallowrc.json"), JSON.stringify({ ignorePatterns: [glob] }));
      for (const root of [top, app]) {
        const report = await analyze({ kind: "dead-code", root, noCache: true });
        assert.equal(report.summary.unused_files, count, glob);
      }
    }
  } finally {
    rmSync(top, { recursive: true, force: true });
  }
}

export async function checkStatePaths(binary) {
  const top = mkdtempSync(join(tmpdir(), "fallow-state-"));
  try {
    mkdirSync(join(top, ".git"));
    const config = {
      health: { maxCyclomatic: 1 },
      baselines: { health: "state/health.json" },
      cache: { dir: "state/cache" },
    };
    writeFileSync(join(top, ".fallowrc.json"), JSON.stringify(config));
    const roots = [join(top, "packages/app"), join(top, "packages/lib")];
    const health = (cwd, ...extra) =>
      JSON.parse(
        execFileSync(binary, ["health", "--format", "json", "--quiet", "--report-only", ...extra], {
          cwd,
          encoding: "utf8",
        }),
      );
    for (const [index, root] of roots.entries()) {
      mkdirSync(root, { recursive: true });
      writeFileSync(
        join(root, "package.json"),
        JSON.stringify({ name: "pkg" + index, main: "index.ts" }),
      );
      const functions = Array.from(
        { length: index + 1 },
        (_, i) => `export function f${i}(x: number) { if (x === 0) return 1; return 2; }`,
      );
      writeFileSync(join(root, "index.ts"), functions.join("\n"));
      health(root, "--save-baseline", config.baselines.health);
      assert.ok(existsSync(join(root, config.cache.dir, "cache.bin")));
    }
    for (const [index, root] of roots.entries()) {
      const cli = health(root);
      rmSync(join(root, config.cache.dir), { recursive: true });
      const node = await analyze({ kind: "health", root });
      for (const report of [cli, node]) {
        assert.equal(report.baseline_staleness.source, "config");
        assert.equal(report.baseline_staleness.matched_entries, index + 1);
      }
      assert.ok(existsSync(join(root, config.cache.dir, "cache.bin")));
    }
    assert.equal(existsSync(join(top, "state")), false);
  } finally {
    rmSync(top, { recursive: true, force: true });
  }
}
