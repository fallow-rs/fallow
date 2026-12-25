import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";
import { parseEvalArgs } from "./skill-eval.mjs";
import { d3Cases } from "./skill-eval/d3-cases.mjs";
import {
  compareD3,
  d3Observation,
  formatD3Report,
  identifyD3Binaries,
  runD3,
} from "./skill-eval/d3.mjs";
import { createFixture } from "./skill-eval/fixtures.mjs";
import { gradeCase } from "./skill-eval/grader.mjs";
import { createMcpProxyConfig, mcpBlockedReason } from "./skill-eval/mcp-proxy.mjs";
import { buildCodexArgs, extractClaudeResult, extractCodexUsage } from "./skill-eval/runners.mjs";

const hashScript = "scripts/skill-eval/mcp-contract-hash.mjs";

test(
  "MCP contract hashes cover the complete list result and verbatim instructions",
  {
    skip: process.platform === "win32",
  },
  () => {
    const server = join(makeTempDir("eval-mcp-contract-"), "stub.mjs");
    const instructions = "  Read café\n";
    writeFileSync(
      server,
      `#!/usr/bin/env node
import { createInterface } from "node:readline";
let initialized = false;
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method } = JSON.parse(line);
  if (method === "notifications/initialized") {
    initialized = true;
    continue;
  }
  let result;
  if (method === "initialize") {
    result = { instructions: process.env.OMIT_INSTRUCTIONS ? undefined : ${JSON.stringify(instructions)} };
  } else if (method === "tools/list" && initialized) {
    result = { tools: [{ name: "z", inputSchema: { b: null, a: true } }, { name: "a" }], nextCursor: "more" };
  } else {
    process.exit(1);
  }
  console.log(JSON.stringify({ jsonrpc: "2.0", id, result }));
}
`,
      { mode: 0o755 },
    );
    const sha256 = (value) => createHash("sha256").update(value).digest("hex");
    const expected = {
      tools_list_sha256: sha256(
        '{"nextCursor":"more","tools":[{"inputSchema":{"a":true,"b":null},"name":"z"},{"name":"a"}]}',
      ),
      instructions_sha256: sha256(instructions),
    };
    const run = (...args) =>
      spawnSync(process.execPath, [hashScript, server, ...args], { encoding: "utf8" });
    const json = run("--json");
    assert.equal(json.status, 0, json.stderr);
    assert.deepEqual(JSON.parse(json.stdout), expected);
    const plain = run();
    assert.equal(plain.status, 0, plain.stderr);
    assert.equal(
      plain.stdout,
      `tools_list_sha256 ${expected.tools_list_sha256}\ninstructions_sha256 ${expected.instructions_sha256}\n`,
    );
    const missing = spawnSync(process.execPath, [hashScript, server, "--json"], {
      encoding: "utf8",
      env: { ...process.env, OMIT_INSTRUCTIONS: "1" },
    });
    assert.equal(missing.status, 1);
    assert.match(missing.stderr, /instructions string/u);
    assert.equal(missing.stdout, "");
  },
);

test("MCP contract hashing requires one binary path", () => {
  const result = spawnSync(process.execPath, [hashScript, "--json"], { encoding: "utf8" });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Usage:/u);
  assert.equal(result.stdout, "");
});

const live = ["--suite", "d3", "--runner", "both", "--v3-bin-dir", "old", "--v4-bin-dir", "new"];

test("D3 defaults to offline v4 and requires complete binary pairs for a comparison", () => {
  const offline = parseEvalArgs(["--suite=d3"]);
  assert.equal(offline.runner, "verify");
  assert.equal(offline.d3Version, "v4");
  assert.equal(offline.surface, "mcp");
  assert.equal(offline.mode, "baseline");
  assert.equal(parseEvalArgs(live).trials, 3);
  assert.equal(parseEvalArgs([...live, "--trials=1"]).trials, 1);
  assert.equal(parseEvalArgs([]).trials, 1);
  assert.throws(() => parseEvalArgs(live.slice(0, -2)), /binary pairs/u);
  for (const arg of [
    "--case=diff",
    "--surface=cli",
    "--mode=treatment",
    "--compare",
    "--model=alias",
    "--trials=0",
  ]) {
    assert.throws(() => parseEvalArgs([...live, arg]));
  }
  assert.throws(() => parseEvalArgs(["--runner=both"]), /unknown runner/u);
  assert.throws(() => parseEvalArgs(["--suite=d3", "--d3-version=v5"]), /verification/u);
  const list = spawnSync(process.execPath, ["scripts/skill-eval.mjs", "--suite=d3", "--list"], {
    encoding: "utf8",
  });
  assert.equal(list.status, 0, list.stderr);
  assert.deepEqual(
    list.stdout
      .trim()
      .split("\n")
      .map((line) => line.split("\t")[0]),
    d3Cases("v4").map((c) => c.id),
  );
});

test("D3 pairs all 25 prompts with version-specific reference calls and public fixtures", () => {
  const v3 = d3Cases("v3");
  const v4 = d3Cases("v4");
  assert.equal(new Set(v3.map((c) => c.id)).size, 25);
  assert.deepEqual(
    v3.map((c) => c.prompt),
    v4.map((c) => c.prompt),
  );
  assert.deepEqual(
    v3.map((c) => c.id),
    v4.map((c) => c.id),
  );
  const calls = (cases) =>
    cases.map((c) => {
      let call;
      c.mcp.referenceRun({
        workspaceDir: "root",
        runMcp: (tool, args) => {
          call = { tool, args };
        },
      });
      assert.equal(call.tool, c.mcp.expectedTool);
      assert.equal(call.args.root, c.id === "rule-guide" ? undefined : "root");
      return call;
    });
  const old = calls(v3);
  const current = calls(v4);
  assert.deepEqual(old[2].args.issue_types, ["unused-deps"]);
  assert.deepEqual(current[2].args.only_rules, ["unused-deps"]);
  assert.equal(old[14].tool, "impact_closure");
  assert.deepEqual(current[14], {
    tool: "inspect",
    args: { root: "root", kind: "impact-closure", file: "src/utils.ts" },
  });
  assert.equal(current[6].args.threshold, 0);
  assert.equal(v4.filter((c) => c.fixture === "basic-project").length, 22);
  assert.deepEqual(
    v4.filter((c) => c.fixture === "duplicate-code").map((c) => c.id),
    ["duplicate-code", "duplication-gate"],
  );
  const cwd = makeTempDir("eval-diff-");
  createFixture(v4.find((c) => c.id === "diff").fixture, cwd);
  const diff = spawnSync("git", ["diff", "HEAD"], { cwd, encoding: "utf8" });
  assert.equal(diff.status, 0, diff.stderr);
  assert.match(diff.stdout, /\+export const newUnusedExport = 123;/u);
});

test("D3 keeps the first request and counts recovered reports independently of errors", () => {
  const workspaceDir = makeTempDir("eval-d3-");
  const evaluate = (id, trace) => {
    const item = d3Cases("v4").find((c) => c.id === id);
    const graded = gradeCase(item, {
      surface: "mcp",
      trace,
      workspaceDir,
      initialSnapshot: new Map(),
    });
    return { ...graded, ...d3Observation(trace, graded, item.mcp) };
  };
  const report = { kind: "architecture", findings: [] };
  const call = (data) => ({
    type: "tool_call",
    tool: "analyze",
    textPreview: JSON.stringify(data),
  });
  const recovered = evaluate("cycles", [
    { type: "tools_list" },
    { type: "tool_request", tool: "analyze", args: { kind: "architecture" }, requestSeq: 0 },
    { type: "tool_request", tool: "code_execute", requestSeq: 1 },
    { ...call({ ok: true, result: report }), tool: "code_execute", requestSeq: 1 },
    { ...call(report), protocolErrorCode: -32602, requestSeq: 0 },
  ]);
  assert.equal(recovered.passed, false);
  assert.equal(recovered.mcpMetrics.errorCalls, 1);
  assert.equal(recovered.rightToolFirst, true);
  assert.equal(recovered.reportObtained, true);
  assert.equal(recovered.requestCount, 2);
  assert.equal(
    evaluate("cycles", [call({ kind: "dead-code", circular_dependencies: [] })]).reportObtained,
    true,
  );
  assert.equal(
    evaluate("duplication-gate", [call({ kind: "dupes", stats: {} })]).reportObtained,
    true,
  );
  assert.equal(evaluate("fix-preview", [call({ dry_run: true, fixes: [] })]).reportObtained, true);
  assert.equal(
    evaluate("file-consumers", [call({ file: "src/utils.ts", export_name: "usedFunction" })])
      .reportObtained,
    false,
  );
  for (const entry of [
    { ...call(report), isError: true },
    { ...call(report), blocked: true },
    call({ kind: "audit" }),
    call({ error: true, ...report }),
    { ...call({ ok: false, result: report }), tool: "code_execute" },
    { ...call(report), textPreview: "{" },
  ]) {
    assert.equal(evaluate("cycles", [entry]).reportObtained, false);
  }
});

test("D3 preserves the full final message only for trials without a tool request", () => {
  const message = "A".repeat(610) + "\nFinal line beyond the response preview.";
  for (const version of ["v3", "v4"]) {
    const { mcp } = d3Cases(version)[0];
    const observe = (trace) => d3Observation(trace, { checks: [] }, mcp, message);
    assert.equal(observe([{ type: "tools_list" }]).finalMessage, message);
    assert.equal(observe([]).finalMessage, message);
    assert.ok(!Object.hasOwn(observe([{ type: "tool_request", tool: "analyze" }]), "finalMessage"));
  }
});

test("File evidence accepts JSON and compact inspection results with both fixture findings", () => {
  const workspaceDir = makeTempDir("eval-d3-file-");
  const header = "fallow src/utils.ts";
  const first = "finding unused-export src/utils.ts:3 `unusedFunction` is never imported";
  const second = "finding unused-export src/utils.ts:5 `anotherUnused` is never imported";
  const compact = [header, first, second, ""].join("\n");
  for (const version of ["v3", "v4"]) {
    const item = d3Cases(version).find((c) => c.id === "file-evidence");
    const matches = (textPreview, extra = {}) => {
      const trace = [{ type: "tool_call", tool: item.mcp.expectedTool, textPreview, ...extra }];
      const graded = gradeCase(item, {
        surface: "mcp",
        trace,
        workspaceDir,
        initialSnapshot: new Map(),
      });
      return d3Observation(trace, graded, item.mcp).reportObtained;
    };
    assert.ok(matches('{"kind":"inspect-target","target":{"type":"file","file":"src/utils.ts"}}'));
    assert.ok(matches('{"kind":"inspect_target","target":{"type":"file","file":"src/utils.ts"}}'));
    assert.ok(matches(compact));
    assert.ok(!matches(compact, { isError: true }));
    assert.ok(!matches(compact, { blocked: true }));
    assert.ok(!matches(compact, { tool: "analyze" }));
    assert.ok(!matches([header, first].join("\n")));
    assert.ok(!matches(compact.replace("src/utils.ts", "src/index.ts")));
    assert.ok(!matches(compact.replace("src/utils.ts:5", "src/index.ts:5")));
  }
});

test("First choice matches the reference operation even when the tool serves several tasks", () => {
  const first = (id, tool, args, version = "v4") => {
    const item = d3Cases(version).find((c) => c.id === id);
    return d3Observation([{ type: "tool_request", tool, args }], { checks: [] }, item.mcp)
      .rightToolFirst;
  };
  assert.equal(first("duplicate-code", "analyze", { kind: "dead-code" }), false);
  assert.equal(first("duplicate-code", "analyze", {}), false);
  assert.equal(first("duplicate-code", "analyze", { kind: "duplication" }), true);
  assert.equal(
    first("file-evidence", "inspect", { kind: "target", target: { type: "export" } }),
    false,
  );
  assert.equal(
    first("file-evidence", "inspect", { kind: "target", target: { type: "file" } }),
    true,
  );
  assert.equal(first("file-evidence", "inspect_target", { target: { type: "file" } }, "v3"), true);
  assert.equal(
    first("file-evidence", "inspect_target", { target: { type: "export" } }, "v3"),
    false,
  );
  assert.equal(first("entry-points", "project", { kind: "boundaries" }), false);
  assert.equal(first("entry-points", "project", { kind: "info" }), true);
  assert.equal(first("entry-points", "project", { sections: ["entry_points"] }), true);
  assert.equal(first("entry-points", "project", { kind: null }), false);
  assert.equal(first("entry-points", "project", { view: "info" }), false);
  assert.equal(first("suppressions", "project", { kind: "suppressions" }), true);
  assert.equal(first("diff", "audit", { action: "report" }), false);
  assert.equal(first("file-evidence", "inspect", { target: { type: "file" } }), true);
  assert.equal(first("file-evidence", "inspect", { target: {} }), false);
  assert.equal(first("file-consumers", "inspect", {}), false);
  assert.equal(first("diff", "audit", { base: "HEAD" }), true);
  assert.equal(first("diff", "audit", { kind: "other" }), false);
  assert.equal(first("import-path", "trace", {}), false);
  assert.equal(first("import-path", "trace", { kind: "dependency" }), false);
  assert.equal(first("diff", "code_execute", {}), false);
});

test("The build record includes each executable's reported version and digest", () => {
  const builds = identifyD3Binaries({ fallowBin: process.execPath, mcpBin: process.execPath });
  for (const build of [builds.fallow, builds.mcp]) {
    assert.equal(build.path, process.execPath);
    assert.equal(build.version, process.version);
    assert.match(build.sha256, /^[a-f0-9]{64}$/u);
  }
  assert.equal(builds.fallow.sha256, builds.mcp.sha256);
});

test("Runner metadata preserves exact Claude modelUsage keys and Codex session model IDs", () => {
  const claude = extractClaudeResult(
    JSON.stringify({
      result: "ok",
      modelUsage: { "claude-opus-5-5": {}, "claude-haiku-20260101": {} },
    }),
  );
  assert.deepEqual(claude.modelIds, ["claude-opus-5-5", "claude-haiku-20260101"]);
  assert.deepEqual(extractClaudeResult("plain text").modelIds, []);
  assert.deepEqual(extractClaudeResult('{"is_error":true,"model":"claude-A"}').modelIds, [
    "claude-A",
  ]);
  const home = makeTempDir("eval-models-");
  const args = { workspaceDir: home, traceDir: home, lastMessageFile: join(home, "out") };
  assert.ok(buildCodexArgs(args).includes("--ephemeral"));
  assert.ok(!buildCodexArgs({ ...args, recordSession: true }).includes("--ephemeral"));
  assert.deepEqual(extractCodexUsage('{"type":"turn.started"}', home).modelIds, []);
  const dir = join(home, "sessions", "2026", "12", "01");
  mkdirSync(dir, { recursive: true });
  writeFileSync(
    join(dir, "rollout.jsonl"),
    [
      '{"type":"turn_context","payload":{"model":"gpt-5.5-2026-01-01"}}',
      '{"type":"response_item","payload":{"model":"ignored"}}',
      '{"type":"turn_context",',
    ].join("\n"),
  );
  const codex = extractCodexUsage(
    '{"type":"thread.started","model":"gpt-test"}\n{"type":"turn.completed","usage":{"input_tokens":10}}',
    home,
  );
  assert.deepEqual(codex.modelIds, ["gpt-test", "gpt-5.5-2026-01-01"]);
  assert.equal(codex.usage.input_tokens, 10);
});

test("Only the guarded D3 Fallow proxy gets noninteractive Codex approvals", () => {
  const dir = makeTempDir("eval-d3-proxy-");
  for (const d3 of [true, false]) {
    const mcpServer = createMcpProxyConfig({
      d3,
      metaDir: dir,
      workspaceDir: dir,
      tracePath: join(dir, "calls"),
      mcpBin: "test-mcp",
    });
    const args = buildCodexArgs({
      surface: "mcp",
      mcpServer,
      workspaceDir: dir,
      traceDir: dir,
      lastMessageFile: join(dir, "out"),
    });
    assert.equal(args.includes('mcp_servers.fallow.default_tools_approval_mode="approve"'), d3);
    assert.equal(mcpServer.env.FALLOW_EVAL_D3 === "1", d3);
    assert.equal(Boolean(mcpBlockedReason("fix_apply", {}, d3)), d3);
    assert.ok(mcpBlockedReason("feedback", { submit: true }, d3));
    assert.equal(mcpBlockedReason("fix_preview", {}, d3), null);
  }
});

const row = (id, calls = 1, errors = 0) => ({
  id,
  trial: 1,
  runnerExitCode: 0,
  runnerError: null,
  modelIds: ["model-A"],
  reportObtained: calls > errors,
  rightToolFirst: calls > 0,
  requestCount: calls,
  mcpMetrics: { toolCalls: calls, errorCalls: errors, toolsListBytes: 100 },
});
const binaries = {
  v3: { fallowBin: "old-cli", mcpBin: "old-mcp" },
  v4: { fallowBin: "new-cli", mcpBin: "new-mcp" },
};
const options = { runner: "both", trials: 3, binaries };
const identify = ({ fallowBin, mcpBin }) => ({
  fallow: { version: "3.58.0", sha256: fallowBin },
  mcp: { version: "3.58.0", sha256: mcpBin },
});

test("D3 rejects duplicate builds or missing version evidence before any runner starts", () => {
  let executions = 0;
  const execute = () => {
    executions += 1;
  };
  for (const key of ["fallow", "mcp"]) {
    const duplicate = (pair) => ({ ...identify(pair), [key]: { sha256: "same" } });
    assert.throws(() => runD3(options, execute, duplicate), /identical/u);
  }
  assert.throws(
    () =>
      runD3(options, execute, (pair) => {
        if (pair === binaries.v4) throw new Error("Missing version");
        return identify(pair);
      }),
    /Missing version/u,
  );
  assert.equal(executions, 0);
});

test("All v3 runners and trials finish before v4, and one failed runner fails the gate", () => {
  const order = [];
  const report = runD3(
    options,
    ({ runner, cases, mcpBin, fallowBin, surface, mode }) => {
      order.push([runner, mcpBin, fallowBin]);
      assert.equal(surface, "mcp");
      assert.equal(mode, "baseline");
      return cases.map(({ id }) => ({
        ...row(id),
        reportObtained: !(runner === "codex" && mcpBin === "new-mcp" && id === "diff"),
      }));
    },
    identify,
  );
  assert.deepEqual(report.builds, { v3: identify(binaries.v3), v4: identify(binaries.v4) });
  assert.deepEqual(
    order,
    ["old", "new"].flatMap((v) =>
      ["claude", "codex"].flatMap((r) =>
        Array.from({ length: 3 }, () => [r, v + "-mcp", v + "-cli"]),
      ),
    ),
  );
  assert.equal(report.comparisons.claude.passed, true);
  assert.equal(report.comparisons.codex.checks.reportsObtained, false);
  assert.equal(report.comparisons.codex.v4.reportsObtained, 72);
  assert.equal(report.gatePassed, false);
  assert.match(formatD3Report(report), /codex FAIL/u);
  const run = ({ cases }) => cases.map((c) => row(c.id));
  assert.equal(runD3(options, run, identify).gatePassed, true);
  assert.equal(runD3({ ...options, trials: 1 }, run, identify).gatePassed, null);
  assert.equal(runD3({ ...options, runner: "claude" }, run, identify).gatePassed, null);
});

test("An interrupted D3 batch fails the gate and preserves the completed batches", () => {
  for (const interrupt of [
    () => [],
    () => {
      throw new Error("fixture unavailable");
    },
  ]) {
    const report = runD3(
      options,
      ({ cases, mcpBin }) => (mcpBin === "new-mcp" ? interrupt() : cases.map(({ id }) => row(id))),
      identify,
    );
    assert.equal(report.gatePassed, false);
    assert.equal(report.passed, false);
    assert.equal(report.results.codex.v3.length, 75);
    assert.equal(report.results.claude.v4.length, 0);
    assert.deepEqual(report.comparisons, {});
    assert.match(
      formatD3Report(report),
      /Invalid claude v4 trial 1: (Incomplete|fixture unavailable)/u,
    );
  }
});

test("Paired comparisons omit one-sided calls and retries but v4 retains its absolute totals", () => {
  const result = compareD3({
    v3: [row("a", 0), row("b", 5, 4), row("c", 0), { ...row("a"), trial: 2 }],
    v4: [row("a", 4, 3), row("b", 0), row("c", 0), { ...row("a"), trial: 2 }],
  });
  assert.deepEqual(result.refusals.v3, [
    { id: "a", trial: 1 },
    { id: "c", trial: 1 },
  ]);
  assert.deepEqual(result.refusals.v4, [
    { id: "b", trial: 1 },
    { id: "c", trial: 1 },
  ]);
  assert.deepEqual(result.v3OnlyRefusals, [{ id: "a", trial: 1 }]);
  assert.equal(result.excludedPairs, 2);
  assert.deepEqual(result.paired.v3, result.paired.v4);
  assert.equal(result.paired.v4.trials, 1);
  assert.equal(result.paired.v4.calls, 1);
  assert.equal(result.paired.v4.errors, 0);
  assert.equal(result.v4.trials, 2);
  assert.equal(result.v4.calls, 5);
  assert.equal(result.v4.errors, 3);
  assert.equal(result.v4.reportsObtained, 2);
  assert.equal(result.v4.rightToolFirstRate, 1);
  assert.equal(result.passed, false);
  assert.equal(compareD3({ v3: [row("a", 0)], v4: [row("a")] }).passed, false);
  assert.throws(() => compareD3({ v3: [row("a")], v4: [row("b")] }), /one result/u);
  assert.throws(() => compareD3({ v3: [row("a")], v4: [row("a"), row("a")] }), /one result/u);
});

test("A 3.x-only refusal cannot hide a v4 first-choice miss or mask a paired report loss", () => {
  const result = compareD3({
    v3: [row("a", 0), row("b")],
    v4: [
      { ...row("a", 2, 1), rightToolFirst: false },
      { ...row("b"), reportObtained: false },
    ],
  });
  assert.equal(result.excludedPairs, 0);
  assert.equal(result.checks.excludedPairs, true);
  assert.equal(result.v4.rightToolFirstRate, 0.5);
  assert.equal(result.checks.rightToolFirst, false);
  assert.equal(result.v4.errors, 1);
  assert.equal(result.checks.errorRate, true);
  assert.equal(result.checks.reportsObtained, false);
});

test("D28 counts v4-only and shared refusals once each per runner", () => {
  const run = (oldRefusals, newRefusals, trials = 3) => {
    const counts = new Map();
    return runD3(
      { ...options, trials },
      ({ runner, cases, mcpBin }) => {
        const refused = new Set(mcpBin === "old-mcp" ? oldRefusals : newRefusals);
        const key = runner + mcpBin;
        const trial = counts.get(key) ?? 0;
        counts.set(key, trial + 1);
        return cases.map(({ id }, index) =>
          row(id, runner === "codex" && trial === 0 && refused.has(index) ? 0 : 1),
        );
      },
      identify,
    );
  };
  const excess = run([0, 1], [0, 1], 1);
  assert.equal(excess.gatePassed, null);
  assert.equal(excess.comparisons.codex.maxExcludedPairs, 1);
  assert.equal(excess.comparisons.codex.checks.excludedPairs, false);
  const one = run([0], [0], 1);
  assert.equal(one.passed, true);
  assert.equal(one.gatePassed, null);
  const unbalanced = run([0], [0, 1]);
  assert.equal(unbalanced.comparisons.claude.passed, true);
  assert.equal(unbalanced.comparisons.codex.checks.excludedPairs, true);
  assert.equal(unbalanced.comparisons.codex.checks.refusalBalance, false);
  assert.equal(unbalanced.gatePassed, false);
  assert.match(formatD3Report(unbalanced), /Failed: refusalBalance/u);
  const baseline = run([0, 1, 2, 3], []);
  assert.equal(baseline.comparisons.codex.excludedPairs, 0);
  assert.equal(baseline.comparisons.codex.v4.trials, 75);
  assert.equal(baseline.comparisons.codex.paired.v4.trials, 71);
  assert.equal(baseline.gatePassed, true);
  assert.match(formatD3Report(baseline), /3.x-only refusals .*unused-files:1/u);
  assert.match(
    formatD3Report(baseline),
    /read_only_hint = false on analyze, check_changed, find_dupes and check_health/u,
  );
  const four = run([0, 1, 2, 3], [2, 3, 4, 5]);
  assert.equal(four.comparisons.codex.checks.refusalBalance, true);
  assert.equal(four.comparisons.codex.checks.excludedPairs, false);
  assert.equal(four.gatePassed, false);
  assert.match(formatD3Report(four), /Failed: excludedPairs/u);
  const three = run([0, 1, 2], [1, 2, 3]);
  assert.equal(three.comparisons.codex.excludedPairs, 3);
  assert.equal(three.comparisons.codex.maxExcludedPairs, 3);
  assert.equal(three.comparisons.codex.v4.trials, 72);
  assert.equal(three.comparisons.codex.paired.v4.trials, 71);
  assert.equal(three.gatePassed, true);
});

test("Model ID sets must agree within each runner, regardless of order or duplicates", () => {
  const models = (...modelIds) => [{ ...row("a"), modelIds }];
  const same = compareD3({ v3: models("X", "Y"), v4: models("Y", "X", "X") });
  assert.equal(same.valid, true);
  assert.equal(same.passed, true);
  for (const ids of [["X"], ["X", "Z"], ["X", "Y", "Z"]]) {
    const changed = compareD3({ v3: models("X", "Y"), v4: models(...ids) });
    assert.equal(changed.checks.sameModels, false);
    assert.equal(changed.valid, false);
    assert.equal(changed.passed, false);
  }
});

test("The pass bar compares total errors per call and includes exactly 95 percent", () => {
  const first = (n) =>
    Array.from({ length: n }, (_, i) => ({ ...row(String(i)), rightToolFirst: i > 0 }));
  assert.equal(compareD3({ v3: first(20), v4: first(20) }).passed, true);
  assert.equal(compareD3({ v3: first(19), v4: first(19) }).passed, false);
  const compare = (calls, errors) =>
    compareD3({ v3: [row("a", 4, 1), row("b")], v4: [row("a", calls, errors), row("b")] });
  assert.equal(compare(9, 2).passed, true);
  assert.equal(compare(10, 2).passed, true);
  assert.equal(compare(3, 1).checks.errorRate, false);
  assert.equal(compare(3, 1).passed, false);
});

test("Failed runners, incomplete proxy responses and unknown models cannot pass as refusals", () => {
  for (const invalid of [
    { ...row("a", 0), runnerExitCode: 2 },
    { ...row("a", 0), mcpMetrics: { ...row("a", 0).mcpMetrics, blockedSafetyCalls: 1 } },
    { ...row("a", 0), requestCount: 1 },
    { ...row("a"), modelIds: [] },
    { ...row("a", 0), mcpMetrics: { toolCalls: 0, errorCalls: 0, toolsListBytes: null } },
  ]) {
    const result = compareD3({ v3: [row("a"), row("b")], v4: [invalid, row("b")] });
    assert.equal(result.passed, false);
    assert.equal(result.invalidTrials.length, 1);
    assert.equal(result.refusals.v4.length, 0);
  }
});
