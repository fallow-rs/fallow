import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { defineConfig, definePlugin, defineRule } from "../../../npm/fallow/config.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");

test("fallow/config helpers are zero-mutation identity functions", () => {
  const cfg = Object.freeze({ entry: ["src/index.ts"] });
  assert.strictEqual(defineConfig(cfg), cfg);

  const factory = async () => cfg;
  assert.strictEqual(defineConfig(factory), factory);

  const plugin = Object.freeze({ name: "custom", entryPoints: ["src/worker.ts"] });
  assert.strictEqual(definePlugin(plugin), plugin);

  const rule = Object.freeze({ namespace: "team", id: "no-raw-sql", check: () => {} });
  assert.strictEqual(defineRule(rule), rule);
});

test("generated npm/fallow/types/config.d.ts typechecks under strict tsc with as const and inline rulePacks", () => {
  const binName = process.platform === "win32" ? "tsc.cmd" : "tsc";
  const candidates = [
    path.join(REPO_ROOT, "node_modules/.bin", binName),
    path.join(REPO_ROOT, "editors/vscode/node_modules/.bin", binName),
  ];
  const tscBin = candidates.find((candidate) => fs.existsSync(candidate));
  assert.ok(tscBin, `expected tsc binary at one of: ${candidates.join(", ")}`);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-config-sdk-tsc-"));
  try {
    fs.writeFileSync(
      path.join(tmpDir, "tsconfig.json"),
      JSON.stringify({
        compilerOptions: {
          strict: true,
          noEmit: true,
          target: "ES2022",
          module: "NodeNext",
          moduleResolution: "NodeNext",
          skipLibCheck: false,
        },
        include: ["sample.ts"],
      }),
    );
    const configDtsImport = path.join(REPO_ROOT, "npm/fallow/types/config.js").replace(/\\/g, "/");
    fs.writeFileSync(
      path.join(tmpDir, "sample.ts"),
      `import {
  defineConfig,
  definePlugin,
  defineRule,
  type CodeConfigContext,
  type CodeConfigInput,
  type CustomRule,
} from "${configDtsImport}";

const entries = ["src/index.ts", "src/worker.ts"] as const;
const tags = ["public"] as const;
const sharedState = [["window", "analyticsQueue"]] as const;
const allowedCycles = [
  ["src/a.ts", "src/b.ts"],
  ["src/c.ts", "src/d.ts", "src/e.ts"],
] as const;

interface MyCustomRule extends CustomRule {
  readonly namespace: "custom";
  readonly id: "typed-interface";
}

const typedRule: MyCustomRule = {
  namespace: "custom",
  id: "typed-interface",
  severity: "warn",
  files: ["src/**"] as const,
  async check(ctx) {
    const [mods, imps, shortest, impact, affectedWs, exps, callees, deps, complexity] =
      await Promise.all([
        ctx.graph.modules({ reachable: true, minFanIn: 1 }),
        ctx.facts.imports({ source: ["@acme/internal/*"], kind: ["static", "dynamic"] }),
        ctx.graph.shortestPath("src/a.ts", "src/b.ts", { eagerOnly: true }),
        ctx.graph.impactClosure(["src/a.ts"]),
        ctx.graph.affectedWorkspaces(["src/a.ts"]),
        ctx.facts.exports({ includeReExports: true }),
        ctx.facts.callees({ name: ["runSync"] }),
        ctx.facts.dependencies({ package: ["effect"] }),
        ctx.facts.complexity({ minCyclomatic: 10 }),
      ]);
    void shortest.hops;
    void shortest.unresolved;
    void impact.affectedWorkspaces;
    void impact.unresolved;
    void affectedWs.workspaces.length;
    void affectedWs.unresolved;
    void exps.some((e) => e.isReExport);
    void callees.some((c) => c.rootLocal);
    void deps.some((d) => d.importCount > 0);
    void complexity.some((f) => f.cyclomatic >= 10);
    for (const imp of imps) {
      if (mods.some((m) => m.path === imp.path && m.fanIn >= 1)) {
        ctx.report({
          path: imp.path,
          line: imp.line,
          col: imp.col,
          matched: imp.source,
          message: "Do not import internal packages directly.",
        });
      }
    }
  },
};

export const staticConfig: CodeConfigInput = defineConfig({
  entry: entries,
  ignorePatterns: ["dist/**"] as const,
  keepExportTags: tags,
  sharedStateAllowlist: sharedState,
  circularDependencies: { allow: allowedCycles },
  framework: [
    definePlugin({
      name: "workspace-routes",
      resolve: async (ctx: CodeConfigContext) => {
        const files = await ctx.fs.glob("packages/*/src/entry.ts");
        return {
          entryPoints: files,
          configDefaultExportOptOut: ["vite.config.*"] as const,
        };
      },
    }),
  ],
  rulePacks: [
    "packs/team.jsonc",
    {
      version: 1,
      name: "inline-policy",
      rules: [
        {
          id: "no-effect-root-sync",
          kind: "banned-import",
          specifiers: ["effect"] as const,
          denyNames: ["runSync"] as const,
          matchSubpaths: false,
        },
      ],
    },
  ],
  customRules: [
    defineRule(typedRule),
    defineRule({
      namespace: "team",
      id: "no-cycles",
      async check(ctx) {
        const cycles = await ctx.graph.cycles();
        return cycles.map((cycle) => ({
          path: cycle[0] ?? "src/index.ts",
          matched: cycle.join(" -> "),
        }));
      },
    }),
  ],
});

export const factoryConfig = defineConfig(async (ctx) => {
  const pkg = await ctx.fs.readJson<{ name?: string }>("package.json");
  const mode = ctx.env.get("CI");
  return {
    entry: pkg?.name && mode ? entries : ["src/index.ts"],
  };
});

export const parameterlessAsyncFactory = defineConfig(async () => ({
  rules: { "unused-export": "warn" },
  rulePacks: [
    {
      version: 1,
      name: "async-inline",
      rules: [{ id: "no-foo", kind: "banned-import", specifiers: ["foo"] }],
    },
  ],
}));

export const parameterlessSyncFactory = defineConfig(() => ({
  rules: { "unused-export": "error" },
}));
`,
    );
    execFileSync(tscBin, ["-p", path.join(tmpDir, "tsconfig.json")], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
