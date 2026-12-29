import { spawnSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const DEFAULT_TIMEOUT_MS = 180_000;
const CODEX_DISABLED_FEATURES = ["plugins", "remote_plugin", "apps", "memories", "hooks"];

/** Resolve a CLI command name, supporting `.cmd` shims on Windows without `shell: true`. */
export const resolveCliBinary = (name) => {
  if (process.platform !== "win32") return name;
  const probe = spawnSync("where", [`${name}.cmd`], { encoding: "utf8" });
  if (probe.status === 0) {
    const first = (probe.stdout ?? "").trim().split(/\r?\n/u)[0];
    if (first) return first;
  }
  return name;
};

const uniqueModels = (ids) => [
  ...new Set(ids.filter((id) => typeof id === "string" && id.trim().length > 0)),
];

export const extractClaudeResult = (stdout) => {
  try {
    const parsed = JSON.parse(stdout);
    const modelIds = uniqueModels([parsed?.model, ...Object.keys(parsed?.modelUsage ?? {})]);
    if (parsed?.is_error) {
      return {
        modelIds,
        responseText: typeof parsed.result === "string" ? parsed.result : "",
        usage: parsed.usage ?? null,
        costUsd: parsed.total_cost_usd ?? null,
        turns: typeof parsed.num_turns === "number" ? parsed.num_turns : null,
        error: typeof parsed.result === "string" ? parsed.result : "claude returned is_error",
      };
    }
    if (typeof parsed.result === "string") {
      return {
        modelIds,
        responseText: parsed.result,
        usage: parsed.usage ?? null,
        costUsd: parsed.total_cost_usd ?? null,
        turns: typeof parsed.num_turns === "number" ? parsed.num_turns : null,
        error: null,
      };
    }
  } catch {
    // Fall back to raw stdout when Claude emits plain text.
  }
  return {
    modelIds: [],
    responseText: stdout.trim(),
    usage: null,
    costUsd: null,
    turns: null,
    error: null,
  };
};

// Codex can omit the model from exec --json. Each case has a fresh CODEX_HOME
// that holds its turn context until the sandbox is removed.
export const extractCodexUsage = (stdout, codexHomeDir) => {
  const models = [];
  let usage = null;
  let turns = 0;
  for (const line of stdout.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("{")) continue;
    try {
      const event = JSON.parse(trimmed);
      models.push(event.model, event.model_id);
      if (event.type === "turn.completed") {
        turns += 1;
        if (event.usage) {
          usage = event.usage;
        }
      }
    } catch {
      // Ignore non-JSON lines.
    }
  }
  const sessions = join(codexHomeDir, "sessions");
  if (existsSync(sessions)) {
    for (const file of readdirSync(sessions, { recursive: true })) {
      if (!file.endsWith(".jsonl")) continue;
      for (const line of readFileSync(join(sessions, file), "utf8").split("\n")) {
        if (!line.includes("turn_context")) continue;
        try {
          const event = JSON.parse(line);
          if (event.type === "turn_context") models.push(event.payload?.model);
        } catch {
          // A timeout can leave the last record incomplete.
        }
      }
    }
  }
  return { modelIds: uniqueModels(models), usage, turns: turns > 0 ? turns : null };
};

const tomlString = (value) => JSON.stringify(value);
const tomlArray = (items) => `[${items.map((item) => tomlString(item)).join(",")}]`;
const tomlInlineTable = (entries) =>
  `{${Object.entries(entries)
    .map(([key, value]) => `${tomlString(key)}=${tomlString(String(value))}`)
    .join(",")}}`;

/**
 * Prepare an isolated `CODEX_HOME` directory that keeps only `auth.json` from
 * the host and installs the released skill only in `treatment` mode.
 */
const prepareCodexHome = ({ codexHomeDir, skillDir, skillName, mode }) => {
  mkdirSync(join(codexHomeDir, "skills"), { recursive: true });
  const hostCodexHome = process.env.CODEX_HOME || join(homedir(), ".codex");
  const hostAuth = join(hostCodexHome, "auth.json");
  const targetAuth = join(codexHomeDir, "auth.json");
  if (existsSync(hostAuth) && !existsSync(targetAuth)) {
    symlinkSync(hostAuth, targetAuth);
  }
  if (mode === "treatment" && skillDir && skillName) {
    cpSync(skillDir, join(codexHomeDir, "skills", skillName), { recursive: true });
  }
};

/** Build deterministic `codex exec` arguments with isolated shell env and stdin prompt. */
export const buildCodexArgs = ({
  recordSession = false,
  workspaceDir,
  traceDir,
  fallowTmpDir = null,
  lastMessageFile,
  shimmedPath = null,
  zdotdir = null,
  surface = "cli",
  mcpServer = null,
  model = null,
}) => {
  const args = [
    "exec",
    ...(recordSession ? [] : ["--ephemeral"]),
    "--ignore-user-config",
    "--ignore-rules",
    "--skip-git-repo-check",
    ...CODEX_DISABLED_FEATURES.flatMap((feature) => ["--disable", feature]),
    "-c",
    "shell_environment_policy.inherit=core",
    "-c",
    'shell_environment_policy.set.DO_NOT_TRACK="1"',
  ];
  if (shimmedPath) {
    args.push("-c", `shell_environment_policy.set.PATH=${tomlString(shimmedPath)}`);
  }
  if (zdotdir) {
    args.push("-c", `shell_environment_policy.set.ZDOTDIR=${tomlString(zdotdir)}`);
  }
  if (surface === "mcp" && mcpServer) {
    args.push(
      "-c",
      `mcp_servers.fallow.command=${tomlString(mcpServer.command)}`,
      "-c",
      `mcp_servers.fallow.args=${tomlArray(mcpServer.args)}`,
      "-c",
      `mcp_servers.fallow.env=${tomlInlineTable(mcpServer.env)}`,
    );
    if (mcpServer.d3) {
      args.push("-c", 'mcp_servers.fallow.default_tools_approval_mode="approve"');
    }
  }
  args.push(
    "--sandbox",
    "workspace-write",
    "-C",
    workspaceDir,
    "--add-dir",
    traceDir,
    ...(fallowTmpDir ? ["--add-dir", fallowTmpDir] : []),
    "--json",
    "-o",
    lastMessageFile,
  );
  if (model) {
    args.push("-m", model);
  }
  // Prompt is passed on stdin so variadic flags never capture prompt text.
  args.push("-");
  return args;
};

/** Run a single eval case with Codex CLI (`codex exec`). */
export const runWithCodex = ({
  recordSession = false,
  prompt,
  workspaceDir,
  traceDir,
  metaDir,
  codexHomeDir,
  fallowTmpDir = null,
  skillDir = null,
  skillName = null,
  mode,
  surface = "cli",
  shim = null,
  mcpServer = null,
  model = null,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  prepareCodexHome({ codexHomeDir, skillDir, skillName, mode });
  const lastMessageFile = join(metaDir, "codex-last-message.txt");
  const args = buildCodexArgs({
    recordSession,
    workspaceDir,
    traceDir,
    fallowTmpDir,
    lastMessageFile,
    shimmedPath: shim?.shimmedPath ?? null,
    zdotdir: shim?.binDir ?? null,
    surface,
    mcpServer,
    model,
  });

  const started = Date.now();
  const baseEnv = shim ? shim.env : { ...process.env, DO_NOT_TRACK: "1" };
  const result = spawnSync(resolveCliBinary("codex"), args, {
    cwd: workspaceDir,
    env: {
      ...baseEnv,
      CODEX_HOME: codexHomeDir,
    },
    input: prompt,
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
  });

  // Keep the Codex JSON event stream out of D3 results if the last message is missing.
  const responseText = existsSync(lastMessageFile)
    ? readFileSync(lastMessageFile, "utf8").trim()
    : mcpServer?.d3
      ? ""
      : (result.stdout ?? "").trim();
  const codexStats = extractCodexUsage(result.stdout ?? "", codexHomeDir);

  return {
    exitCode: result.status ?? (result.error ? 2 : 1),
    responseText,
    durationMs: Date.now() - started,
    modelIds: codexStats.modelIds,
    usage: codexStats.usage,
    turns: codexStats.turns,
    stderr: (result.stderr ?? "").slice(0, 600),
    error: result.error ? result.error.message : null,
  };
};

/**
 * Build deterministic `claude -p` arguments.
 * Both baseline and treatment use `--setting-sources project` and
 * `--strict-mcp-config`, so host skills, hooks, and unrelated MCP servers
 * cannot leak into either arm. On the CLI surface, each Bash command runs in
 * the sandbox, which limits writes to the workspace and `writableDirs`. An allow
 * rule for `fallow` alone refuses a compound command such as
 * `fallow doctor; echo $?`. On the MCP surface, Bash stays off so the arm uses
 * only MCP tools.
 */
export const buildClaudeArgs = ({
  mode,
  surface = "cli",
  mcpConfigPath = null,
  skillPath = null,
  skillDir = null,
  model = null,
  writableDirs = [],
}) => {
  const isMcp = surface === "mcp";
  const args = [
    "-p",
    "--no-session-persistence",
    "--output-format",
    "json",
    "--setting-sources",
    "project",
    "--strict-mcp-config",
    "--mcp-config",
    isMcp && mcpConfigPath ? mcpConfigPath : '{"mcpServers":{}}',
    "--permission-mode",
    "dontAsk",
    "--allowedTools",
    isMcp ? "mcp__fallow__*,Read,Glob,Grep" : "Bash,Read,Glob,Grep",
    "--disallowedTools",
    "WebSearch,WebFetch",
    "--max-budget-usd",
    "1",
  ];
  if (!isMcp) {
    args.push(
      "--settings",
      JSON.stringify({
        sandbox: {
          enabled: true,
          failIfUnavailable: true,
          autoAllowBashIfSandboxed: true,
          allowUnsandboxedCommands: false,
          filesystem: { allowWrite: writableDirs },
        },
      }),
    );
  }
  if (mode === "treatment" && skillPath) {
    args.push("--append-system-prompt-file", skillPath);
    if (skillDir) {
      args.push("--add-dir", skillDir);
    }
  }
  if (model) {
    args.push("--model", model);
  }
  return args;
};

/** Run a single eval case with Claude Code CLI (`claude -p`). */
export const runWithClaude = ({
  prompt,
  workspaceDir,
  env,
  mode,
  surface = "cli",
  mcpServer = null,
  skillPath = null,
  skillDir = null,
  model = null,
  writableDirs = [],
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  const args = buildClaudeArgs({
    mode,
    surface,
    mcpConfigPath: mcpServer?.configPath ?? null,
    skillPath,
    skillDir,
    model,
    writableDirs,
  });

  const started = Date.now();
  const result = spawnSync(resolveCliBinary("claude"), args, {
    cwd: workspaceDir,
    env,
    input: prompt,
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
  });

  const extracted = extractClaudeResult(result.stdout ?? "");
  return {
    exitCode: result.status ?? (result.error ? 2 : 1),
    responseText: extracted.responseText,
    durationMs: Date.now() - started,
    modelIds: extracted.modelIds,
    usage: extracted.usage,
    costUsd: extracted.costUsd,
    turns: extracted.turns,
    stderr: (result.stderr ?? "").slice(0, 600),
    error:
      result.error?.message ??
      extracted.error ??
      (result.status === 0 ? null : (result.stderr ?? "").trim().slice(0, 600) || null),
  };
};

/**
 * Extract response text, usage, cost, turn count, and error from OpenCode's
 * NDJSON event stream (`opencode run --format json`).
 */
export const extractOpencodeResult = (stdout) => {
  const parts = [];
  let usage = null;
  let costUsd = 0;
  let sawCost = false;
  let turns = 0;
  let error = null;
  for (const line of stdout.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("{")) continue;
    let event;
    try {
      event = JSON.parse(trimmed);
    } catch {
      continue;
    }
    if (event.type === "error") {
      error =
        event.error?.data?.message ??
        event.error?.message ??
        event.message ??
        event.error?.name ??
        "opencode returned error event";
    } else if (event.type === "text" && typeof event.part?.text === "string") {
      parts.push(event.part.text);
    } else if (event.type === "step_finish") {
      turns += 1;
      if (event.part?.tokens) {
        usage = event.part.tokens;
      }
      if (typeof event.part?.cost === "number") {
        costUsd += event.part.cost;
        sawCost = true;
      }
    }
  }
  return {
    responseText: parts.join("").trim(),
    usage,
    costUsd: sawCost ? costUsd : null,
    turns: turns > 0 ? turns : null,
    error,
  };
};

/**
 * Extract response text, usage, and error from Gemini CLI's JSON output
 * (`gemini -p "" --output-format json`).
 */
export const extractGeminiResult = (stdout) => {
  try {
    const parsed = JSON.parse(stdout);
    if (parsed?.error) {
      const message =
        typeof parsed.error === "string"
          ? parsed.error
          : (parsed.error.message ?? "gemini returned error");
      return {
        responseText: typeof parsed.response === "string" ? parsed.response.trim() : "",
        usage: parsed.stats ?? null,
        costUsd: null,
        turns: null,
        error: message,
      };
    }
    if (typeof parsed?.response === "string") {
      return {
        responseText: parsed.response.trim(),
        usage: parsed.stats ?? null,
        costUsd: null,
        turns: null,
        error: null,
      };
    }
  } catch {
    // Fall back to raw stdout when Gemini emits plain text.
  }
  return { responseText: stdout.trim(), usage: null, costUsd: null, turns: null, error: null };
};

/** Build deterministic `opencode run` arguments; prompt arrives on stdin. */
export const buildOpencodeArgs = ({ model = null } = {}) => {
  const args = ["run", "--format", "json", "--archived", "--standalone", "--auto"];
  if (model) {
    args.push("-m", model);
  }
  return args;
};

/**
 * Stage an isolated OpenCode config directory outside `workspaceDir` so
 * read-only workspace snapshots stay clean and host settings/skills never leak.
 */
export const prepareOpencodeEvalHome = ({
  metaDir,
  mode,
  surface = "cli",
  skillDir = null,
  skillName = null,
  mcpServer = null,
  baseEnv = process.env,
}) => {
  const homeDir = join(metaDir, "opencode-home");
  const xdgConfig = join(metaDir, "opencode-xdg", "config");
  const xdgData = join(metaDir, "opencode-xdg", "data");
  const xdgState = join(metaDir, "opencode-xdg", "state");
  const xdgCache = join(metaDir, "opencode-xdg", "cache");
  const configDir = join(xdgConfig, "opencode");
  const dataDir = join(xdgData, "opencode");
  const skillsDir = join(configDir, "skills");
  for (const dir of [homeDir, configDir, dataDir, skillsDir, xdgState, xdgCache]) {
    mkdirSync(dir, { recursive: true });
  }
  const hostDataHome = baseEnv.XDG_DATA_HOME || join(homedir(), ".local", "share");
  const hostAuth = join(hostDataHome, "opencode", "auth.json");
  const targetAuth = join(dataDir, "auth.json");
  if (existsSync(hostAuth) && !existsSync(targetAuth)) {
    symlinkSync(hostAuth, targetAuth);
  }
  if (mode === "treatment" && skillDir && skillName) {
    cpSync(skillDir, join(skillsDir, skillName), { recursive: true });
  }
  const isMcp = surface === "mcp" && mcpServer;
  const config = {
    permission: isMcp
      ? { bash: "deny", webfetch: "deny", websearch: "deny" }
      : { webfetch: "deny", websearch: "deny" },
    mcp: {
      servers: isMcp
        ? {
            fallow: {
              type: "local",
              command: [mcpServer.command, ...mcpServer.args],
              environment: mcpServer.env,
            },
          }
        : {},
    },
    skills: [],
    instructions: [],
  };
  writeFileSync(join(configDir, "opencode.json"), `${JSON.stringify(config, null, 2)}\n`);
  return {
    homeDir,
    configDir,
    envOverrides: {
      HOME: homeDir,
      XDG_CONFIG_HOME: xdgConfig,
      XDG_DATA_HOME: xdgData,
      XDG_STATE_HOME: xdgState,
      XDG_CACHE_HOME: xdgCache,
      OPENCODE_CONFIG_DIR: configDir,
    },
  };
};

/** Run a single eval case with OpenCode CLI (`opencode run`). */
export const runWithOpencode = ({
  prompt,
  workspaceDir,
  metaDir,
  env,
  mode,
  surface = "cli",
  mcpServer = null,
  skillDir = null,
  skillName = null,
  model = null,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  const staged = prepareOpencodeEvalHome({
    metaDir,
    mode,
    surface,
    skillDir,
    skillName,
    mcpServer,
    baseEnv: env,
  });
  const args = buildOpencodeArgs({ model });
  const started = Date.now();
  const result = spawnSync(resolveCliBinary("opencode"), args, {
    cwd: workspaceDir,
    env: { ...env, ...staged.envOverrides, DO_NOT_TRACK: "1" },
    input: prompt,
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
  });

  const extracted = extractOpencodeResult(result.stdout ?? "");
  return {
    exitCode: result.status ?? (result.error ? 2 : 1),
    responseText: extracted.responseText,
    durationMs: Date.now() - started,
    usage: extracted.usage,
    costUsd: extracted.costUsd,
    turns: extracted.turns,
    stderr: (result.stderr ?? "").slice(0, 600),
    error: result.error ? result.error.message : extracted.error,
  };
};

/**
 * Build deterministic Gemini CLI headless arguments; prompt arrives on stdin.
 * On the CLI surface, `--approval-mode yolo` permits `run_shell_command` so
 * Gemini can run the shimmed `fallow` binary while `tools.exclude` still
 * blocks web access.
 */
export const buildGeminiArgs = ({ surface = "cli", model = null } = {}) => {
  const args = ["-p", "", "--output-format", "json"];
  if (surface === "cli") {
    args.push("--approval-mode", "yolo");
  }
  if (model) {
    args.push("-m", model);
  }
  return args;
};

/**
 * Stage an isolated Gemini CLI home outside `workspaceDir` so read-only
 * workspace snapshots stay clean and host settings/skills never leak.
 */
export const prepareGeminiEvalHome = ({
  metaDir,
  mode,
  surface = "cli",
  skillDir = null,
  skillName = null,
  mcpServer = null,
  baseEnv = process.env,
}) => {
  const homeDir = join(metaDir, "gemini-home");
  const geminiDir = join(homeDir, ".gemini");
  const skillsDir = join(geminiDir, "skills");
  mkdirSync(skillsDir, { recursive: true });
  const hostGeminiDir = join(baseEnv.GEMINI_CLI_HOME || homedir(), ".gemini");
  for (const cred of ["oauth_creds.json", "google_accounts.json"]) {
    const src = join(hostGeminiDir, cred);
    const dst = join(geminiDir, cred);
    if (existsSync(src) && !existsSync(dst)) {
      symlinkSync(src, dst);
    }
  }
  if (mode === "treatment" && skillDir && skillName) {
    cpSync(skillDir, join(skillsDir, skillName), { recursive: true });
  }
  const isMcp = surface === "mcp" && mcpServer;
  const settings = {
    mcpServers: isMcp
      ? {
          fallow: {
            command: mcpServer.command,
            args: mcpServer.args,
            env: mcpServer.env,
            trust: true,
          },
        }
      : {},
    tools: isMcp
      ? { exclude: ["run_shell_command", "web_fetch", "google_web_search"] }
      : { exclude: ["web_fetch", "google_web_search"] },
  };
  writeFileSync(join(geminiDir, "settings.json"), `${JSON.stringify(settings, null, 2)}\n`);
  return {
    homeDir,
    geminiDir,
    envOverrides: {
      HOME: homeDir,
      GEMINI_CLI_HOME: homeDir,
    },
  };
};

/** Run a single eval case with Gemini CLI (`gemini -p "" --output-format json`). */
export const runWithGemini = ({
  prompt,
  workspaceDir,
  metaDir,
  env,
  mode,
  surface = "cli",
  mcpServer = null,
  skillDir = null,
  skillName = null,
  model = null,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  const staged = prepareGeminiEvalHome({
    metaDir,
    mode,
    surface,
    skillDir,
    skillName,
    mcpServer,
    baseEnv: env,
  });
  const args = buildGeminiArgs({ surface, model });
  const started = Date.now();
  const result = spawnSync(resolveCliBinary("gemini"), args, {
    cwd: workspaceDir,
    env: { ...env, ...staged.envOverrides, DO_NOT_TRACK: "1" },
    input: prompt,
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
  });

  const extracted = extractGeminiResult(result.stdout ?? "");
  return {
    exitCode: result.status ?? (result.error ? 2 : 1),
    responseText: extracted.responseText,
    durationMs: Date.now() - started,
    usage: extracted.usage,
    costUsd: extracted.costUsd,
    turns: extracted.turns,
    stderr: (result.stderr ?? "").slice(0, 600),
    error: result.error ? result.error.message : extracted.error,
  };
};

/**
 * Run a single eval case through a user-supplied shell command.
 * The command receives the workspace, surface, mode, prompt, optional MCP
 * config path, and staged skill copy path via `FALLOW_EVAL_*` environment
 * variables and prints its final response to stdout.
 */
export const runWithCustomCommand = ({
  runnerCmd,
  prompt,
  workspaceDir,
  skillPath,
  mode,
  surface = "cli",
  mcpServer = null,
  tracePath = null,
  env,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  const started = Date.now();
  const result = spawnSync(runnerCmd, {
    cwd: workspaceDir,
    shell: true,
    env: {
      ...env,
      FALLOW_EVAL_SURFACE: surface,
      FALLOW_EVAL_MODE: mode,
      FALLOW_EVAL_PROMPT: prompt,
      FALLOW_EVAL_WORKSPACE: workspaceDir,
      FALLOW_EVAL_SKILL_PATH: skillPath ?? "",
      FALLOW_EVAL_MCP_CONFIG: mcpServer?.configPath ?? "",
      FALLOW_EVAL_MCP_TRACE: tracePath ?? "",
    },
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
  });

  return {
    exitCode: result.status ?? (result.error ? 2 : 1),
    responseText: (result.stdout ?? "").trim(),
    durationMs: Date.now() - started,
    usage: null,
    turns: null,
    stderr: (result.stderr ?? "").slice(0, 600),
    error: result.error ? result.error.message : null,
  };
};
