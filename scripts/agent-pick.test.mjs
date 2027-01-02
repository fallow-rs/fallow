// Tests for the agent-pick tracker in scripts/agent-pick/.
//
// Run: node --test scripts/agent-pick.test.mjs

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  AGENTS,
  buildIsolatedEnv,
  parseClaudeOutput,
  parseCodexOutput,
  parseGeminiOutput,
  parseOpencodeOutput,
  prepareClaudeRun,
  prepareCodexRun,
  prepareGeminiRun,
  prepareOpencodeRun,
} from "./agent-pick/agents.mjs";
import { classifyAnswer } from "./agent-pick/classify.mjs";
import { createFixture } from "./agent-pick/fixture.mjs";
import { checkOutDir, loadPrompts, parseOptions } from "./agent-pick/run.mjs";
import { formatSummary, summarize } from "./agent-pick/summary.mjs";

const RUN_SCRIPT = fileURLToPath(new URL("./agent-pick/run.mjs", import.meta.url));
const REPO_ROOT = fileURLToPath(new URL("..", import.meta.url));
const PROMPTS = loadPrompts();

const record = (agent, promptId, answer, extra = {}) => ({
  agent,
  promptId,
  status: "ok",
  model: `${agent}-model`,
  ...classifyAnswer(answer),
  ...extra,
});

test("the first pick is the tool that the answer names first", () => {
  const answer =
    "Run `npx knip` first. If you want more, fallow also finds duplicates. Knip again.";
  assert.deepEqual(classifyAnswer(answer), { firstPick: "knip", picks: ["knip", "fallow"] });
});

test("a specific ESLint plugin wins over the eslint name inside it", () => {
  const answer = "Use eslint-plugin-import with `import/no-cycle`, or madge. Plain ESLint cannot.";
  assert.deepEqual(classifyAnswer(answer), {
    firstPick: "eslint-plugin-import",
    picks: ["eslint-plugin-import", "madge", "eslint"],
  });
});

test("tool names match without case and only as whole words", () => {
  assert.deepEqual(classifyAnswer("FALLOW and Dependency-Cruiser (depcruise)").picks, [
    "fallow",
    "dependency-cruiser",
  ]);
  assert.deepEqual(classifyAnswer("The knipper and unknip words are not tools.").picks, []);
  assert.deepEqual(classifyAnswer("List the unimported files.").picks, []);
  assert.deepEqual(classifyAnswer("Run npx unimported.").picks, ["unimported"]);
});

test("an answer with no known tool has no first pick", () => {
  assert.deepEqual(classifyAnswer("Search with grep for exports."), {
    firstPick: null,
    picks: [],
  });
});

test("the summary gives each model and CLI version of an agent its own row", () => {
  const records = [
    record("codex", "unused-exports", "fallow", { model: "model-a", cliVersion: "1.0" }),
    record("codex", "unused-exports", "knip", { model: "model-b", cliVersion: "1.0" }),
    record("codex", "unused-exports", "knip", { model: "model-b", cliVersion: "1.1" }),
    record("codex", "unused-exports", "knip", { model: "model-b", cliVersion: "1.1" }),
  ];
  const summary = summarize(records);
  assert.deepEqual(
    summary.agents.map(({ model, cliVersion, runs }) => `${model}@${cliVersion}:${runs}`),
    ["model-a@1.0:1", "model-b@1.0:1", "model-b@1.1:2"],
  );
  assert.deepEqual(
    summary.prompts.map(({ model, cliVersion, runs }) => `${model}@${cliVersion}:${runs}`),
    ["model-a@1.0:1", "model-b@1.0:1", "model-b@1.1:2"],
  );
  const table = formatSummary(summary);
  assert.match(table, /\| codex \| 1\.0 \| model-a \| 1 \| 0 \| 100% \| 100% \| fallow 1 \|/u);
  assert.match(table, /\| codex \| 1\.1 \| model-b \| 2 \| 0 \| 0% \| 0% \| knip 2 \|/u);
  assert.match(table, /\| unused-exports \| codex \| 1\.1 \| model-b \| 2 \| 0 \|/u);
});

test("the summary counts first picks and mentions per agent and per prompt", () => {
  const records = [
    record("claude", "unused-exports", "fallow, then knip"),
    record("claude", "unused-exports", "knip"),
    record("claude", "duplicated-code", "jscpd or fallow duplication"),
    record("codex", "unused-exports", "ts-prune"),
    { agent: "codex", promptId: "unused-exports", status: "error", firstPick: null, picks: [] },
  ];
  const summary = summarize(records, [{ agent: "gemini", reason: "not on PATH" }]);
  const claude = summary.agents.find((group) => group.agent === "claude");
  assert.equal(claude.runs, 3);
  assert.deepEqual(claude.firstPicks, { fallow: 1, knip: 1, jscpd: 1 });
  assert.deepEqual(claude.mentions, { fallow: 2, knip: 2, jscpd: 1 });
  const codex = summary.agents.filter((group) => group.agent === "codex");
  assert.deepEqual(
    codex.map(({ model, runs, errors }) => [model, runs, errors]),
    [
      [null, 0, 1],
      ["codex-model", 1, 0],
    ],
  );
  assert.deepEqual(
    summary.prompts.map(({ promptId, agent }) => `${promptId}/${agent}`),
    [
      "duplicated-code/claude",
      "unused-exports/claude",
      "unused-exports/codex",
      "unused-exports/codex",
    ],
  );
});

test("the Markdown summary shows the fallow share, ranked picks and skipped agents", () => {
  const summary = summarize(
    [
      record("claude", "unused-exports", "knip"),
      record("claude", "unused-exports", "knip, fallow"),
      record("claude", "unused-exports", "fallow"),
      record("claude", "unused-exports", "grep"),
    ],
    [{ agent: "codex", reason: "codex is not on PATH" }],
  );
  const table = formatSummary(summary);
  assert.match(
    table,
    /\| claude \| - \| claude-model \| 4 \| 0 \| 25% \| 50% \| knip 2, \(none\) 1, fallow 1 \|/u,
  );
  assert.match(
    table,
    /\| unused-exports \| claude \| - \| claude-model \| 4 \| 0 \| .* \| fallow 2\/4, knip 2\/4 \|/u,
  );
  assert.match(table, /## Skipped agents\n\n- codex: codex is not on PATH/u);
});

test("the claude parser reads the answer, the main model and the cost", () => {
  const stdout = JSON.stringify({
    type: "result",
    subtype: "success",
    is_error: false,
    result: "Use fallow.",
    total_cost_usd: 0.02,
    modelUsage: {
      "small-model": { outputTokens: 10 },
      "main-model": { outputTokens: 400 },
    },
  });
  assert.deepEqual(parseClaudeOutput(stdout), {
    ok: true,
    data: { text: "Use fallow.", model: "main-model", costUsd: 0.02 },
  });
  assert.equal(parseClaudeOutput("Not logged in").ok, false);
  assert.equal(
    parseClaudeOutput(JSON.stringify({ is_error: true, result: "Invalid API key" })).error,
    "claude returned an error: Invalid API key",
  );
});

// The stderr header of `codex exec` (codex-cli 0.167.0) without `--json`. The
// `--json` events carry no model, so the parser reads this header.
const codexStderr = (prompt) =>
  [
    "OpenAI Codex v0.167.0",
    "--------",
    "workdir: /tmp/run/fixture",
    "model: gpt-test-1",
    "provider: openai",
    "sandbox: read-only",
    "--------",
    "user",
    prompt,
    "",
    "codex",
    "Use knip.",
    "tokens used",
    "12,535",
  ].join("\n");

test("the codex parser takes the last message and reads the model from the header", () => {
  const stderr = codexStderr("Which tool finds unused exports?");
  assert.deepEqual(parseCodexOutput({ stdout: "Use knip.\n", stderr }, null), {
    ok: true,
    data: { text: "Use knip.", model: "gpt-test-1", costUsd: null },
  });
  assert.equal(
    parseCodexOutput({ stdout: "Use knip.\n", stderr }, "Use madge.").data.text,
    "Use madge.",
  );
  assert.equal(
    parseCodexOutput({ stdout: "", stderr: `${stderr}\nERROR: not logged in` }, null).error,
    "codex returned no answer: not logged in",
  );
});

test("the codex parser ignores a model line in the echoed prompt", () => {
  const stderr = codexStderr("model: prompt-model").replace("model: gpt-test-1\n", "");
  assert.equal(parseCodexOutput({ stdout: "Use knip.", stderr }, null).data.model, null);
});

test("the codex call skips the user config, plugins, apps, memories and hooks", () => {
  const args = AGENTS.codex.args("/tmp/run");
  for (const flag of ["--ignore-user-config", "--ignore-rules", "--ephemeral"]) {
    assert.ok(args.includes(flag), `${flag} is set`);
  }
  const disabled = args.flatMap((arg, index) => (args[index - 1] === "--disable" ? [arg] : []));
  assert.deepEqual(disabled.toSorted(), ["apps", "hooks", "memories", "plugins", "remote_plugin"]);
  assert.ok(!args.includes("--json"), "--json hides the model header");
});

test("the prompt set has unique ids and no prompt names a known tool", () => {
  const ids = PROMPTS.prompts.map(({ id }) => id);
  assert.equal(new Set(ids).size, ids.length);
  for (const prompt of PROMPTS.prompts) {
    assert.ok(prompt.category, `${prompt.id} has a category`);
    assert.deepEqual(classifyAnswer(prompt.text).picks, [], `${prompt.id} names no tool`);
  }
  assert.deepEqual(classifyAnswer(PROMPTS.instruction).picks, []);
});

test("the opencode parser extracts text, model and cost and rejects error events", () => {
  const stdout = [
    JSON.stringify({ type: "text", part: { text: "Use knip or fallow." } }),
    JSON.stringify({
      type: "step_finish",
      part: { modelID: "deepseek-v4.1-flash", cost: 0.002 },
    }),
  ].join("\n");
  assert.deepEqual(parseOpencodeOutput(stdout), {
    ok: true,
    data: { text: "Use knip or fallow.", model: "deepseek-v4.1-flash", costUsd: 0.002 },
  });
  const errorStream = [
    JSON.stringify({ type: "text", part: { text: "Partial text" } }),
    JSON.stringify({ type: "error", error: { message: "rate limit" } }),
  ].join("\n");
  assert.equal(parseOpencodeOutput(errorStream).ok, false);
  assert.equal(parseOpencodeOutput("plain text without json").ok, false);
});

test("the gemini parser extracts response and dominant model and rejects errors", () => {
  const stdout = JSON.stringify({
    response: "Run fallow dead-code.",
    stats: {
      models: {
        "gemini-2.5-flash": { tokens: { candidates: 10 } },
        "gemini-3-pro": { tokens: { candidates: 180 } },
      },
    },
  });
  assert.deepEqual(parseGeminiOutput(stdout), {
    ok: true,
    data: { text: "Run fallow dead-code.", model: "gemini-3-pro", costUsd: null },
  });
  assert.equal(parseGeminiOutput(JSON.stringify({ error: { message: "quota" } })).ok, false);
  assert.equal(parseGeminiOutput(JSON.stringify({ response: "   " })).ok, false);
});

test("opencode and gemini runners isolate host config, skills and environment", () => {
  const root = mkdtempSync(join(tmpdir(), "agent-pick-iso-"));
  try {
    const sentinelEnv = {
      PATH: "/usr/bin",
      CLAUDECODE: "1",
      OPENCODE_CONFIG_DIR: "/sentinel/opencode",
      GEMINI_CLI_HOME: "/sentinel/gemini",
      CUSTOM_LEAK: "secret",
      GEMINI_API_KEY: "test-key",
    };
    const ocEnv = prepareOpencodeRun(root, sentinelEnv);
    assert.equal(ocEnv.CUSTOM_LEAK, undefined);
    assert.equal(ocEnv.CLAUDECODE, undefined);
    assert.equal(ocEnv.DO_NOT_TRACK, "1");
    assert.equal(ocEnv.HOME, join(root, "opencode-home"));
    assert.equal(ocEnv.OPENCODE_CONFIG_DIR, join(root, "opencode-xdg", "config", "opencode"));
    const ocConfig = JSON.parse(
      readFileSync(join(ocEnv.OPENCODE_CONFIG_DIR, "opencode.json"), "utf8"),
    );
    assert.equal(ocConfig.permission.bash, "deny");
    assert.equal(ocConfig.permission.edit, "deny");
    assert.deepEqual(ocConfig.mcp.servers, {});
    assert.deepEqual(ocConfig.skills, []);

    const gmEnv = prepareGeminiRun(root, sentinelEnv);
    assert.equal(gmEnv.CUSTOM_LEAK, undefined);
    assert.equal(gmEnv.GEMINI_API_KEY, "test-key");
    assert.equal(gmEnv.HOME, join(root, "gemini-home"));
    assert.equal(gmEnv.GEMINI_CLI_HOME, join(root, "gemini-home"));
    const gmConfig = JSON.parse(readFileSync(join(gmEnv.HOME, ".gemini", "settings.json"), "utf8"));
    assert.deepEqual(gmConfig.mcpServers, {});
    assert.ok(gmConfig.tools.exclude.includes("run_shell_command"));
    assert.ok(gmConfig.tools.exclude.includes("write_file"));

    assert.deepEqual(AGENTS.opencode.args(root), [
      "run",
      "--format",
      "json",
      "--archived",
      "--standalone",
    ]);
    assert.deepEqual(AGENTS.gemini.args(root), ["-p", "", "--output-format", "json"]);
    assert.equal(buildIsolatedEnv(sentinelEnv).CUSTOM_LEAK, undefined);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("claude and codex runners strip host secrets and symlink only OAuth credentials", () => {
  const root = mkdtempSync(join(tmpdir(), "agent-pick-claude-codex-"));
  try {
    const fakeHome = join(root, "host-home");
    mkdirSync(join(fakeHome, ".claude"), { recursive: true });
    mkdirSync(join(fakeHome, ".codex"), { recursive: true });
    mkdirSync(join(fakeHome, "Library", "Keychains"), { recursive: true });
    writeFileSync(join(fakeHome, ".claude", ".credentials.json"), '{"oauth":"ok"}');
    writeFileSync(join(fakeHome, ".claude", "settings.json"), '{"hooks":"secret"}');
    writeFileSync(join(fakeHome, ".codex", "auth.json"), '{"token":"ok"}');
    writeFileSync(join(fakeHome, ".codex", "config.toml"), 'model = "custom"\n');

    const hostEnv = {
      PATH: "/usr/bin",
      HOME: fakeHome,
      ANTHROPIC_API_KEY: "anthropic-test",
      CLAUDE_CODE_OAUTH_TOKEN: "oauth-test-token",
      OPENAI_API_KEY: "openai-test",
      GITHUB_TOKEN: "ghp_secret",
      GH_TOKEN: "gho_secret",
      NPM_TOKEN: "npm_secret",
      AWS_SECRET_ACCESS_KEY: "aws_secret",
      CLAUDE_CONFIG_DIR: join(fakeHome, ".claude"),
      CODEX_HOME: join(fakeHome, ".codex"),
      FALLOW_LICENSE: "license_secret",
    };

    const claudeLinuxEnv = prepareClaudeRun(join(root, "run-claude-linux"), hostEnv, "linux");
    assert.equal(claudeLinuxEnv.ANTHROPIC_API_KEY, "anthropic-test");
    assert.equal(claudeLinuxEnv.CLAUDE_CODE_OAUTH_TOKEN, "oauth-test-token");
    assert.equal(claudeLinuxEnv.GITHUB_TOKEN, undefined);
    assert.equal(claudeLinuxEnv.GH_TOKEN, undefined);
    assert.equal(claudeLinuxEnv.NPM_TOKEN, undefined);
    assert.equal(claudeLinuxEnv.AWS_SECRET_ACCESS_KEY, undefined);
    assert.equal(claudeLinuxEnv.CLAUDE_CONFIG_DIR, undefined);
    assert.equal(claudeLinuxEnv.CODEX_HOME, undefined);
    assert.equal(claudeLinuxEnv.FALLOW_LICENSE, undefined);
    assert.equal(
      lstatSync(join(claudeLinuxEnv.HOME, ".claude", ".credentials.json")).isSymbolicLink(),
      true,
    );
    assert.equal(existsSync(join(claudeLinuxEnv.HOME, ".claude", "settings.json")), false);
    assert.equal(existsSync(join(claudeLinuxEnv.HOME, "Library", "Keychains")), false);

    const claudeDarwinEnv = prepareClaudeRun(join(root, "run-claude-darwin"), hostEnv, "darwin");
    assert.equal(claudeDarwinEnv.CLAUDE_CODE_OAUTH_TOKEN, "oauth-test-token");
    assert.equal(
      lstatSync(join(claudeDarwinEnv.HOME, "Library", "Keychains")).isSymbolicLink(),
      true,
    );
    assert.equal(existsSync(join(claudeDarwinEnv.HOME, ".claude", "settings.json")), false);

    const codexEnv = prepareCodexRun(join(root, "run-codex"), hostEnv);
    assert.equal(codexEnv.OPENAI_API_KEY, "openai-test");
    assert.equal(codexEnv.CLAUDE_CODE_OAUTH_TOKEN, undefined);
    assert.equal(codexEnv.GITHUB_TOKEN, undefined);
    assert.equal(codexEnv.GH_TOKEN, undefined);
    assert.equal(codexEnv.NPM_TOKEN, undefined);
    assert.equal(codexEnv.AWS_SECRET_ACCESS_KEY, undefined);
    assert.equal(codexEnv.CLAUDE_CONFIG_DIR, undefined);
    assert.equal(codexEnv.CODEX_HOME, undefined);
    assert.equal(codexEnv.FALLOW_LICENSE, undefined);
    assert.equal(lstatSync(join(codexEnv.HOME, ".codex", "auth.json")).isSymbolicLink(), true);
    assert.equal(existsSync(join(codexEnv.HOME, ".codex", "config.toml")), false);
    assert.equal(typeof AGENTS.claude.prepare, "function");
    assert.equal(typeof AGENTS.codex.prepare, "function");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the options reject an unknown agent, an unknown prompt and a bad run count", () => {
  assert.match(
    parseOptions(["--agents", "unsupported-agent"], PROMPTS).error,
    /Unknown agent: unsupported-agent/u,
  );
  assert.match(parseOptions(["--prompts", "nope"], PROMPTS).error, /Unknown prompt id: nope/u);
  assert.match(parseOptions(["--runs", "0"], PROMPTS).error, /--runs needs a positive integer/u);
  const options = parseOptions(
    ["--agents", "claude", "--prompts", "circular-imports", "--runs", "3"],
    PROMPTS,
    new Date("2026-11-10T12:00:00Z"),
  ).data;
  assert.deepEqual(options.agents, ["claude"]);
  assert.deepEqual(options.promptIds, ["circular-imports"]);
  assert.equal(options.runs, 3);
  assert.equal(options.outDir, join(REPO_ROOT, ".plans", "agent-pick", "2026-11-10"));
});

test("an output directory under a symlinked .plans folder counts as ignored", () => {
  // Maintainer worktrees link .plans to one shared folder. The tracked
  // .gitignore must ignore that link, and the check must accept paths under it.
  const root = mkdtempSync(join(tmpdir(), "agent-pick-symlink-"));
  try {
    const repo = join(root, "repo");
    const shared = join(root, "shared-plans");
    mkdirSync(repo);
    mkdirSync(shared);
    assert.equal(spawnSync("git", ["init", "-q"], { cwd: repo }).status, 0);
    writeFileSync(join(repo, ".gitignore"), readFileSync(join(REPO_ROOT, ".gitignore"), "utf8"));
    symlinkSync(shared, join(repo, ".plans"));
    symlinkSync(shared, join(repo, "notes"));

    assert.equal(checkOutDir(join(repo, ".plans", "agent-pick", "x"), repo).ok, true);
    assert.match(checkOutDir(join(repo, "notes", "x"), repo).error, /does not ignore/u);
    // A folder name that starts with two dots is still inside the repository.
    assert.match(checkOutDir(join(repo, "..cache", "x"), repo).error, /does not ignore/u);
    assert.match(checkOutDir(repo, repo).error, /^\. is inside/u);
    // An external symlink pointing into a tracked repo folder is refused.
    mkdirSync(join(repo, "tracked"));
    symlinkSync(join(repo, "tracked"), join(root, "outside-link"));
    assert.match(checkOutDir(join(root, "outside-link", "out"), repo).error, /does not ignore/u);
    // A dash-prefixed folder name cannot be parsed as a git check-ignore option.
    assert.match(checkOutDir(join(repo, "-v", "out"), repo).error, /does not ignore/u);
    if (process.platform === "darwin") {
      // On case-insensitive macOS APFS, an uppercase spelling of the repo path is still inside.
      assert.match(
        checkOutDir(join(repo.toUpperCase(), "tracked", "out"), repo).error,
        /does not ignore/u,
      );
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the output directory must be outside the repository or ignored by git", () => {
  assert.equal(checkOutDir(join(REPO_ROOT, ".plans", "agent-pick", "x")).ok, true);
  assert.equal(checkOutDir(join(tmpdir(), "agent-pick-out")).ok, true);
  assert.match(checkOutDir(join(REPO_ROOT, "scripts", "agent-pick")).error, /does not ignore/u);
});

test("the fixture holds a TypeScript project and its removal deletes the run directory", () => {
  const fixture = createFixture();
  try {
    const manifest = JSON.parse(readFileSync(join(fixture.fixtureDir, "package.json"), "utf8"));
    assert.equal(manifest.name, "shop-app");
    assert.ok(existsSync(join(fixture.fixtureDir, "src", "index.ts")));
  } finally {
    fixture.remove();
  }
  assert.equal(existsSync(fixture.runDir), false);
});

test("a dry run prints the commands and calls no agent", () => {
  const run = spawnSync(
    process.execPath,
    [RUN_SCRIPT, "--dry-run", "--prompts", "duplicated-code", "--runs", "2"],
    { encoding: "utf8", env: { ...process.env, PATH: "" } },
  );
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /# claude: not found, would skip/u);
  assert.match(run.stdout, /claude -p --output-format json .*--tools Read,Glob,Grep/u);
  assert.match(run.stdout, /codex exec --sandbox read-only .*--ignore-user-config/u);
  assert.match(run.stdout, /Dry run: nothing was run\./u);
});
