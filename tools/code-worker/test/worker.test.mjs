import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const WORKER = fileURLToPath(new URL("../src/fallow-code-worker.mjs", import.meta.url));

function runWorker(configPath, root, options = {}) {
  const nonce = "test-nonce-123";
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [WORKER], {
      cwd: root,
      stdio: ["pipe", "pipe", "pipe"],
      env: { ...process.env, ...options.env },
    });
    const frames = [];
    const noise = [];
    let stdoutBuf = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdoutBuf += chunk;
      let idx;
      while ((idx = stdoutBuf.indexOf("\n")) !== -1) {
        const line = stdoutBuf.slice(0, idx);
        stdoutBuf = stdoutBuf.slice(idx + 1);
        if (!line) continue;
        try {
          const parsed = JSON.parse(line);
          if (parsed && parsed.n === nonce) {
            frames.push(parsed);
            if (parsed.kind === "ready") {
              child.stdin.write(
                `${JSON.stringify({
                  n: nonce,
                  kind: "eval_config",
                  id: 1,
                  config_path: configPath,
                  root,
                  fallow_version: "4.0.1",
                  workspaces: options.workspaces ?? [],
                  fallback_roots: options.fallbackRoots ?? [],
                })}\n`,
              );
            } else if (parsed.kind === "eval_result" || parsed.kind === "error") {
              child.stdin.write(`${JSON.stringify({ n: nonce, kind: "shutdown" })}\n`);
            }
            continue;
          }
        } catch {
          // Non-frame stdout noise.
        }
        noise.push(line);
      }
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    let timer = options.timeoutMs
      ? setTimeout(() => {
          child.kill("SIGKILL");
          reject(new Error(`worker timed out after ${options.timeoutMs}ms`));
        }, options.timeoutMs)
      : null;
    child.on("error", (err) => {
      if (timer) clearTimeout(timer);
      reject(err);
    });
    child.on("close", (code) => {
      if (timer) clearTimeout(timer);
      resolve({ code, frames, noise, stderr });
    });
    child.stdin.write(
      `${JSON.stringify({
        n: nonce,
        kind: "hello",
        protocol: 1,
        fallow_version: "4.0.1",
      })}\n`,
    );
  });
}

function makeTempProject() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "fallow-code-worker-test-"));
}

test("evaluates async TypeScript config with relative TS import, JSONC readJson, glob, workspaces, and env", async () => {
  const dir = makeTempProject();
  try {
    fs.mkdirSync(path.join(dir, "packages/a/src"), { recursive: true });
    fs.mkdirSync(path.join(dir, "node_modules/ignored-pkg"), { recursive: true });
    fs.writeFileSync(path.join(dir, "packages/a/src/index.ts"), "export const x = 1;\n");
    fs.writeFileSync(path.join(dir, "node_modules/ignored-pkg/index.ts"), "export const y = 2;\n");
    fs.writeFileSync(
      path.join(dir, "tsconfig.json"),
      `{\n  // comment\n  "compilerOptions": { "strict": true, },\n}\n`,
    );
    fs.writeFileSync(
      path.join(dir, "helper.ts"),
      `export const makeEntry = (dir: string): string => \`\${dir}/src/index.ts\`;\n`,
    );
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `import { makeEntry } from "./helper.ts";
console.log("noisy stdout line");
export default async (ctx) => {
  const tsconfig = await ctx.fs.readJson("tsconfig.json");
  const missing = await ctx.fs.readJson("missing.json");
  const files = await ctx.fs.glob("**/*.ts");
  const flag = ctx.env.get("TEST_STRICT_FLAG");
  return {
    entry: ctx.workspaces.map((w) => makeEntry(w.root)),
    ignorePatterns: missing === undefined && tsconfig.compilerOptions.strict && flag === "1"
      ? ["dist/**"]
      : [],
    framework: [
      {
        name: "inline-computed",
        async resolve() {
          return { entryPoints: files.filter((f) => f.startsWith("packages/")) };
        },
      },
    ],
  };
};
`,
    );

    const { code, frames, stderr } = await runWorker(configPath, dir, {
      workspaces: [{ name: "@acme/a", root: "packages/a" }],
      env: { TEST_STRICT_FLAG: "1" },
    });
    assert.equal(code, 0);
    const ready = frames.find((f) => f.kind === "ready");
    assert.ok(ready);
    assert.equal(ready.protocol, 1);

    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result, got ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, ["packages/a/src/index.ts"]);
    assert.deepEqual(result.config.ignorePatterns, ["dist/**"]);
    assert.equal(result.config.framework.length, 1);
    assert.deepEqual(result.config.framework[0].entryPoints, ["packages/a/src/index.ts"]);
    // Inline plugin with resolve() gets default fileExists detection on the config file.
    assert.deepEqual(result.config.framework[0].detection, {
      type: "fileExists",
      pattern: "fallow.config.ts",
    });
    assert.match(stderr, /noisy stdout line/);
    // Helper module tracked via registerHooks on Node >= 22.15.
    if (ready.load_hook) {
      const modPaths = result.inputs.modules.map((m) => path.basename(m.path));
      assert.ok(
        modPaths.includes("helper.ts"),
        `expected helper.ts in ${JSON.stringify(modPaths)}`,
      );
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("readJson keeps JSONC tokens apart, keeps __proto__ data, and rejects an open comment", async () => {
  const dir = makeTempProject();
  try {
    fs.writeFileSync(path.join(dir, "merged.json"), "[1/* gap */2]");
    fs.writeFileSync(path.join(dir, "open.json"), '{"a": 1} /* open');
    fs.writeFileSync(path.join(dir, "valid.json"), '/* head */ [1, /* "x" */ 2, "/* kept */"]');
    const configPath = path.join(dir, "fallow.config.mjs");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  const reads = (file) => ctx.fs.readJson(file).then(() => "accepted", () => "rejected");
  const proto = JSON.parse('{"__proto__": {"kept": true}}');
  return {
    entry: [await reads("merged.json"), await reads("open.json")],
    ignorePatterns: (await ctx.fs.readJson("valid.json")).map(String),
    rules: proto,
  };
};
`,
    );
    const { frames } = await runWorker(configPath, dir);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result, got ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, ["rejected", "rejected"]);
    assert.deepEqual(result.config.ignorePatterns, ["1", "2", "/* kept */"]);
    assert.equal(JSON.stringify(result.config.rules), '{"__proto__":{"kept":true}}');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("rejects ctx.fs path traversal outside the project root", async () => {
  const dir = makeTempProject();
  try {
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  await ctx.fs.readText("../etc/passwd");
  return {};
};
`,
    );
    const { frames } = await runWorker(configPath, dir);
    const err = frames.find((f) => f.kind === "error");
    assert.ok(err);
    assert.equal(err.code, "eval_failed");
    assert.match(err.message, /outside the project root/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("rejects non-JSON export values with invalid_export and path", async () => {
  const dir = makeTempProject();
  try {
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(configPath, `export default { entry: ["src/index.ts"], bad: 1n };\n`);
    const { frames } = await runWorker(configPath, dir);
    const err = frames.find((f) => f.kind === "error");
    assert.ok(err);
    assert.equal(err.code, "invalid_export");
    assert.match(err.message, /config\.bad/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("emits actionable hint for extensionless relative TypeScript import", async () => {
  const dir = makeTempProject();
  try {
    fs.writeFileSync(path.join(dir, "helper.ts"), "export const a = 1;\n");
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `import { a } from "./helper";\nexport default { entry: [String(a)] };\n`,
    );
    const { frames } = await runWorker(configPath, dir);
    const err = frames.find((f) => f.kind === "error");
    assert.ok(err);
    assert.equal(err.code, "eval_failed");
    assert.match(err.hint ?? "", /\.ts/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("survives direct fd-1 partial writes without breaking nonce framing", async () => {
  const dir = makeTempProject();
  try {
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `import fs from "node:fs";
fs.writeSync(1, "partial-fd1-without-newline");
export default { entry: ["src/index.ts"] };
`,
    );
    const { code, frames } = await runWorker(configPath, dir);
    assert.equal(code, 0);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result despite fd-1 noise, got ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, ["src/index.ts"]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("ctx.fs.glob compiles brace wildcards, character classes, and excludes", async () => {
  const dir = makeTempProject();
  try {
    fs.mkdirSync(path.join(dir, "src"), { recursive: true });
    fs.mkdirSync(path.join(dir, "lib"), { recursive: true });
    fs.writeFileSync(path.join(dir, "src/index.ts"), "export const a = 1;\n");
    fs.writeFileSync(path.join(dir, "src/unused.ts"), "export const b = 2;\n");
    fs.writeFileSync(path.join(dir, "src/keep.ts"), "export const c = 3;\n");
    fs.writeFileSync(path.join(dir, "lib/util.ts"), "export const d = 4;\n");
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  const braceStar = await ctx.fs.glob("{src/*,lib/*}");
  const charClass = await ctx.fs.glob("src/[iu]*.ts");
  const braceMixed = await ctx.fs.glob("src/{index,unu*}.ts");
  const withExclude = await ctx.fs.glob("src/*.ts", { exclude: ["src/keep.ts"] });
  return {
    entry: [...braceStar, "|", ...charClass, "|", ...braceMixed, "|", ...withExclude],
  };
};
`,
    );
    const { code, frames } = await runWorker(configPath, dir);
    assert.equal(code, 0);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result frame: ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, [
      "lib/util.ts",
      "src/index.ts",
      "src/keep.ts",
      "src/unused.ts",
      "|",
      "src/index.ts",
      "src/unused.ts",
      "|",
      "src/index.ts",
      "src/unused.ts",
      "|",
      "src/index.ts",
      "src/unused.ts",
    ]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("ctx.fs.glob literal prefix pruning rejects symlinks, case mismatch, and dot segments", async () => {
  const dir = makeTempProject();
  const outside = makeTempProject();
  try {
    fs.mkdirSync(path.join(dir, "src/real"), { recursive: true });
    fs.writeFileSync(path.join(dir, "src/real/a.ts"), "export const a = 1;\n");
    fs.writeFileSync(path.join(outside, "secret.ts"), "export const s = 1;\n");
    fs.symlinkSync(outside, path.join(dir, "src/link"), "dir");
    fs.symlinkSync(path.join(dir, "src/real"), path.join(dir, "src/alias"), "dir");

    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  const realMatch = await ctx.fs.glob("src/real/*.ts");
  const outsideLink = await ctx.fs.glob("src/link/*.ts");
  const insideLink = await ctx.fs.glob("src/alias/*.ts");
  const wrongCase = await ctx.fs.glob("SRC/real/*.ts");
  const dotSegment = await ctx.fs.glob("src/./real/*.ts");
  return {
    entry: [
      ...realMatch,
      "|",
      ...outsideLink,
      "|",
      ...insideLink,
      "|",
      ...wrongCase,
      "|",
      ...dotSegment,
    ],
  };
};
`,
    );
    const { code, frames } = await runWorker(configPath, dir);
    assert.equal(code, 0);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result frame: ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, ["src/real/a.ts", "|", "|", "|", "|"]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  }
});

test("run_rules batches concurrent graph and facts queries into one host_query frame and reports findings", async () => {
  const dir = makeTempProject();
  try {
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default {
  customRules: [
    {
      namespace: "team",
      id: "batched-check",
      severity: "error",
      async check(ctx) {
        const [mods, imps] = await Promise.all([
          ctx.graph.modules({ reachable: true }),
          ctx.facts.imports({ source: ["@acme/*"] }),
        ]);
        for (const imp of imps) {
          if (mods.some((m) => m.path === imp.path)) {
            ctx.report({
              path: imp.path,
              line: imp.line,
              col: imp.col,
              matched: imp.source,
              message: "Blocked internal import",
            });
          }
        }
      },
    },
  ],
};
`,
    );

    const nonce = "rules-nonce-456";
    const hostQueries = [];
    const res = await new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [WORKER], {
        cwd: dir,
        stdio: ["pipe", "pipe", "pipe"],
      });
      const frames = [];
      let stdoutBuf = "";
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (chunk) => {
        stdoutBuf += chunk;
        let idx;
        while ((idx = stdoutBuf.indexOf("\n")) !== -1) {
          const line = stdoutBuf.slice(0, idx);
          stdoutBuf = stdoutBuf.slice(idx + 1);
          if (!line) continue;
          let parsed;
          try {
            parsed = JSON.parse(line);
          } catch {
            continue;
          }
          if (!parsed || parsed.n !== nonce) continue;
          frames.push(parsed);
          if (parsed.kind === "ready") {
            child.stdin.write(
              `${JSON.stringify({
                n: nonce,
                kind: "eval_config",
                id: 1,
                config_path: configPath,
                root: dir,
                fallow_version: "4.0.1",
                workspaces: [],
                fallback_roots: [],
              })}\n`,
            );
          } else if (parsed.kind === "eval_result") {
            child.stdin.write(
              `${JSON.stringify({
                n: nonce,
                kind: "run_rules",
                id: 2,
                rules: [{ namespace: "team", id: "batched-check" }],
              })}\n`,
            );
          } else if (parsed.kind === "host_query") {
            hostQueries.push(parsed.queries);
            const results = parsed.queries.map((q) => {
              if (q.op === "graph.modules") {
                return [
                  {
                    path: "src/app.ts",
                    workspace: null,
                    isEntry: true,
                    isReachable: true,
                    importCount: 1,
                    exportCount: 0,
                  },
                ];
              }
              if (q.op === "facts.imports") {
                return [
                  {
                    path: "src/app.ts",
                    line: 3,
                    col: 0,
                    source: "@acme/secret",
                    packageName: "@acme/secret",
                    resolvedPath: null,
                    kind: "static",
                    names: ["x"],
                    isTypeOnly: false,
                  },
                ];
              }
              return [];
            });
            child.stdin.write(
              `${JSON.stringify({ n: nonce, kind: "host_result", id: parsed.id, results })}\n`,
            );
          } else if (parsed.kind === "rules_result" || parsed.kind === "error") {
            child.stdin.write(`${JSON.stringify({ n: nonce, kind: "shutdown" })}\n`);
          }
        }
      });
      child.on("error", reject);
      child.on("close", (code) => resolve({ code, frames }));
      child.stdin.write(
        `${JSON.stringify({ n: nonce, kind: "hello", protocol: 1, fallow_version: "4.0.1" })}\n`,
      );
    });

    assert.equal(res.code, 0);
    // Both concurrent queries in Promise.all must flush in a single microtask batch.
    assert.equal(hostQueries.length, 1);
    assert.equal(hostQueries[0].length, 2);
    const rulesResult = res.frames.find((f) => f.kind === "rules_result");
    assert.ok(rulesResult);
    assert.equal(rulesResult.findings.length, 1);
    assert.deepEqual(rulesResult.findings[0], {
      namespace: "team",
      id: "batched-check",
      path: "src/app.ts",
      line: 3,
      col: 0,
      matched: "@acme/secret",
      message: "Blocked internal import",
    });
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("eval_failed error frame includes tracked inputs including missing ctx.fs paths", async () => {
  const dir = makeTempProject();
  try {
    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  if (!(await ctx.fs.exists("demo-settings.json"))) {
    throw new Error("missing demo-settings.json");
  }
  return {};
};
`,
    );
    const { code, frames } = await runWorker(configPath, dir);
    assert.equal(code, 0);
    const errorFrame = frames.find((f) => f.kind === "error");
    assert.ok(errorFrame, `expected error frame: ${JSON.stringify(frames)}`);
    assert.equal(errorFrame.code, "eval_failed");
    assert.ok(errorFrame.inputs, "error frame must carry tracked inputs");
    const missingEntry = errorFrame.inputs.files.find((f) => f.path.endsWith("demo-settings.json"));
    assert.ok(
      missingEntry && missingEntry.sha256 === null,
      `expected missing demo-settings.json with null sha256: ${JSON.stringify(errorFrame.inputs)}`,
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("ctx.fs.glob rejects inverted character ranges cleanly and avoids catastrophic backtracking", async () => {
  const dir = makeTempProject();
  try {
    fs.mkdirSync(path.join(dir, "src"), { recursive: true });
    fs.writeFileSync(path.join(dir, "src", `${"a".repeat(40)}.ts`), "export const a = 1;\n");
    const deepSegments = Array.from({ length: 12 }, () => "a").join("/");
    fs.mkdirSync(path.join(dir, deepSegments), { recursive: true });
    fs.writeFileSync(path.join(dir, deepSegments, "leaf.ts"), "export const b = 2;\n");

    const configPath = path.join(dir, "fallow.config.ts");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  const inverted = await ctx.fs.glob("src/[z-a]*.ts");
  const negatedInverted = await ctx.fs.glob("src/[!z-a]*.ts");
  const starBacktrack = await ctx.fs.glob("src/*a*a*a*a*a*a*a*a*a*a*a*a*b.ts");
  const dirBacktrack = await ctx.fs.glob("**/**/**/**/**/**/**/**/missing.ts");
  return {
    entry: [...inverted, "|", ...negatedInverted, "|", ...starBacktrack, "|", ...dirBacktrack],
  };
};
`,
    );
    const { code, frames } = await runWorker(configPath, dir, { timeoutMs: 5000 });
    assert.equal(code, 0);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result frame without SyntaxError: ${JSON.stringify(frames)}`);
    assert.deepEqual(result.config.entry, ["|", `src/${"a".repeat(40)}.ts`, "|", "|"]);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("ctx.fs rejects ancestor symlink escapes, dangling leaf symlinks, and oversized readText", async () => {
  const dir = makeTempProject();
  const outside = makeTempProject();
  try {
    fs.symlinkSync(outside, path.join(dir, "escape-dir"), "dir");
    fs.symlinkSync(path.join(outside, "nonexistent.txt"), path.join(dir, "dangling-link"));
    fs.writeFileSync(path.join(dir, "ok.txt"), "hello\n");
    // 16 MiB + 1 byte sparse/zero file to exceed MAX_CTX_READ_BYTES.
    const bigPath = path.join(dir, "oversized.txt");
    const fd = fs.openSync(bigPath, "w");
    fs.ftruncateSync(fd, 16 * 1024 * 1024 + 1);
    fs.closeSync(fd);

    const configPath = path.join(dir, "fallow.config.mjs");
    fs.writeFileSync(
      configPath,
      `export default async (ctx) => {
  const probe = (fn) => fn().then(() => "ok", (err) => err.message);
  return {
    entry: [
      await probe(() => ctx.fs.exists("escape-dir/nonexistent.txt")),
      await probe(() => ctx.fs.readText("escape-dir/nonexistent.txt")),
      await probe(() => ctx.fs.exists("dangling-link")),
      await probe(() => ctx.fs.readText("oversized.txt")),
      String(await ctx.fs.exists("oversized.txt")),
      (await ctx.fs.readText("ok.txt")).trim(),
    ],
  };
};
`,
    );

    const { code, frames } = await runWorker(configPath, dir);
    assert.equal(code, 0);
    const result = frames.find((f) => f.kind === "eval_result");
    assert.ok(result, `expected eval_result frame: ${JSON.stringify(frames)}`);
    const [escapeExists, escapeRead, danglingExists, bigRead, bigExists, okRead] =
      result.config.entry;
    assert.match(escapeExists, /links outside the project root/);
    assert.match(escapeRead, /links outside the project root/);
    assert.match(danglingExists, /links outside the project root/);
    assert.match(bigRead, /exceeds|too large|maximum|16/i);
    assert.equal(bigExists, "true");
    assert.equal(okRead, "hello");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    fs.rmSync(outside, { recursive: true, force: true });
  }
});
