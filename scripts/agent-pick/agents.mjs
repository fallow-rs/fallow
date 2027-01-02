// Command lines, isolated environments, and output parsers for the agent CLIs
// that the tracker calls. Each command gets the prompt on standard input, so a
// variadic flag such as `--tools` cannot take the prompt as one of its values
// and a flag-like prompt cannot be parsed as a CLI option.

import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

/** The file name that `codex exec -o` writes the last agent message to. */
const CODEX_LAST_MESSAGE = "codex-last-message.txt";

/** The codex features that load local extensions into the agent context. */
const CODEX_DISABLED_FEATURES = ["plugins", "remote_plugin", "apps", "memories", "hooks"];

/**
 * Environment variables that an isolated agent-pick subprocess may inherit
 * from the host. Everything else (local harness flags, custom XDG overrides,
 * personal hooks) stays out so host setup cannot bias tool recommendations.
 */
const ALLOWED_ENV_EXACT = new Set([
  "PATH",
  "LANG",
  "TERM",
  "TZ",
  "TMPDIR",
  "TEMP",
  "TMP",
  "USER",
  "LOGNAME",
  "SHELL",
  "SYSTEMROOT",
  "COMSPEC",
  "PATHEXT",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "NODE_EXTRA_CA_CERTS",
  "HTTP_PROXY",
  "HTTPS_PROXY",
  "NO_PROXY",
  "http_proxy",
  "https_proxy",
  "no_proxy",
  "ANTHROPIC_API_KEY",
  "OPENAI_API_KEY",
  "GEMINI_API_KEY",
  "GOOGLE_API_KEY",
  "GOOGLE_CLOUD_PROJECT",
  "GOOGLE_CLOUD_LOCATION",
  "GOOGLE_GENAI_USE_VERTEXAI",
  "OPENROUTER_API_KEY",
  "OPENCODE_API_KEY",
]);

/** Build a clean, allowlisted subprocess environment merged with `overrides`. */
export const buildIsolatedEnv = (baseEnv = process.env, overrides = {}) => {
  const env = { DO_NOT_TRACK: "1" };
  for (const [key, value] of Object.entries(baseEnv)) {
    if (value === undefined) continue;
    if (ALLOWED_ENV_EXACT.has(key) || key.startsWith("LC_")) {
      env[key] = value;
    }
  }
  return { ...env, ...overrides };
};

const symlinkIfPresent = (source, target) => {
  if (existsSync(source) && !existsSync(target)) {
    symlinkSync(source, target);
  }
};

/**
 * Pick the model that produced the most output tokens. Claude Code and Gemini
 * CLI can call a small model for internal steps, and that model is not the one
 * that wrote the answer.
 */
const mainModelByOutputTokens = (modelUsage, readTokens) => {
  const entries = Object.entries(modelUsage ?? {});
  if (entries.length === 0) return null;
  return entries.toSorted(([, left], [, right]) => readTokens(right) - readTokens(left))[0][0];
};

/**
 * Parse the single JSON object of `claude -p --output-format json`.
 * @param {string} stdout
 * @returns {{ ok: true, data: { text: string, model: string | null, costUsd: number | null } }
 *   | { ok: false, error: string }}
 */
export const parseClaudeOutput = (stdout) => {
  let result;
  try {
    result = JSON.parse(stdout);
  } catch {
    return { ok: false, error: "claude did not print a JSON result" };
  }
  if (result?.is_error || typeof result?.result !== "string") {
    const detail = typeof result?.result === "string" ? result.result : result?.subtype;
    return { ok: false, error: `claude returned an error: ${detail ?? "no result"}` };
  }
  return {
    ok: true,
    data: {
      text: result.result,
      model: mainModelByOutputTokens(result.modelUsage, (entry) => entry?.outputTokens ?? 0),
      costUsd: typeof result.total_cost_usd === "number" ? result.total_cost_usd : null,
    },
  };
};

/** The line that opens and closes the settings header of `codex exec`. */
const CODEX_HEADER_RULE = "--------";
const CODEX_MODEL_LINE = /^model: (?<model>\S+)$/u;
const CODEX_ERROR_LINE = /^ERROR: (?<message>.+)$/u;

/**
 * Read the model from the settings header that `codex exec` prints to
 * standard error. The `--json` events carry no model, so the codex call does
 * not use `--json`. Only the lines between the first two rules count, because
 * the prompt echo after the header can hold any text.
 */
const codexHeaderModel = (stderr) => {
  const lines = stderr.split("\n").map((line) => line.trimEnd());
  const open = lines.indexOf(CODEX_HEADER_RULE);
  if (open === -1) return null;
  const close = lines.indexOf(CODEX_HEADER_RULE, open + 1);
  if (close === -1) return null;
  for (const line of lines.slice(open + 1, close)) {
    const match = CODEX_MODEL_LINE.exec(line);
    if (match) return match.groups.model;
  }
  return null;
};

/**
 * Parse the output of `codex exec` without `--json`. The text comes from the
 * last-message file when it exists, and else from standard output, which holds
 * only the last agent message.
 * @param {{ stdout: string, stderr: string }} output
 * @param {string | null} lastMessage
 * @returns {{ ok: true, data: { text: string, model: string | null, costUsd: null } }
 *   | { ok: false, error: string }}
 */
export const parseCodexOutput = ({ stdout, stderr }, lastMessage) => {
  const text = lastMessage?.trim() ? lastMessage : stdout.trim();
  if (!text) {
    const detail = stderr
      .split("\n")
      .map((line) => CODEX_ERROR_LINE.exec(line.trim())?.groups.message)
      .findLast(Boolean);
    return { ok: false, error: `codex returned no answer${detail ? `: ${detail}` : ""}` };
  }
  return { ok: true, data: { text, model: codexHeaderModel(stderr), costUsd: null } };
};

/**
 * Parse the NDJSON event stream of `opencode run --format json`.
 * Rejects error events and empty responses so partial output never passes.
 * @param {string} stdout
 * @returns {{ ok: true, data: { text: string, model: string | null, costUsd: number | null } }
 *   | { ok: false, error: string }}
 */
export const parseOpencodeOutput = (stdout) => {
  const textParts = [];
  let model = null;
  let costUsd = 0;
  let sawCost = false;
  let sawJsonEvent = false;
  for (const line of stdout.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("{")) continue;
    let event;
    try {
      event = JSON.parse(trimmed);
    } catch {
      continue;
    }
    sawJsonEvent = true;
    if (event.type === "error") {
      const detail =
        event.error?.data?.message ??
        event.error?.message ??
        event.message ??
        event.error?.name ??
        "unknown error";
      return { ok: false, error: `opencode returned an error: ${detail}` };
    }
    if (event.type === "text" && typeof event.part?.text === "string") {
      textParts.push(event.part.text);
    }
    if (event.type === "step_finish") {
      if (typeof event.part?.cost === "number") {
        costUsd += event.part.cost;
        sawCost = true;
      }
    }
    const eventModel =
      event.model ??
      event.part?.model ??
      event.part?.modelID ??
      event.properties?.info?.modelID ??
      null;
    if (typeof eventModel === "string" && eventModel.length > 0) {
      model = eventModel;
    }
  }
  if (!sawJsonEvent) {
    return { ok: false, error: "opencode did not print JSON events" };
  }
  const text = textParts.join("").trim();
  if (!text) {
    return { ok: false, error: "opencode returned no answer" };
  }
  return {
    ok: true,
    data: {
      text,
      model,
      costUsd: sawCost ? costUsd : null,
    },
  };
};

/**
 * Parse the single JSON object of `gemini -p "" --output-format json`.
 * @param {string} stdout
 * @returns {{ ok: true, data: { text: string, model: string | null, costUsd: null } }
 *   | { ok: false, error: string }}
 */
export const parseGeminiOutput = (stdout) => {
  let result;
  try {
    result = JSON.parse(stdout);
  } catch {
    return { ok: false, error: "gemini did not print a JSON result" };
  }
  if (result?.error) {
    const detail =
      typeof result.error === "string" ? result.error : (result.error.message ?? "unknown error");
    return { ok: false, error: `gemini returned an error: ${detail}` };
  }
  if (typeof result?.response !== "string" || !result.response.trim()) {
    return { ok: false, error: "gemini returned no answer" };
  }
  const model = mainModelByOutputTokens(
    result.stats?.models,
    (entry) => entry?.tokens?.candidates ?? entry?.tokens?.output ?? 0,
  );
  return {
    ok: true,
    data: {
      text: result.response.trim(),
      model,
      costUsd: null,
    },
  };
};

/**
 * Prepare isolated OpenCode directories inside `runDir` with a read-only
 * `opencode.json` (denying edits, bash, and web fetches, and clearing MCP
 * servers, skills, and instructions) while symlinking only host `auth.json`.
 */
export const prepareOpencodeRun = (runDir, baseEnv = process.env) => {
  const homeDir = join(runDir, "opencode-home");
  const xdgConfig = join(runDir, "opencode-xdg", "config");
  const xdgData = join(runDir, "opencode-xdg", "data");
  const xdgState = join(runDir, "opencode-xdg", "state");
  const xdgCache = join(runDir, "opencode-xdg", "cache");
  const configDir = join(xdgConfig, "opencode");
  const dataDir = join(xdgData, "opencode");
  for (const dir of [homeDir, configDir, dataDir, xdgState, xdgCache]) {
    mkdirSync(dir, { recursive: true });
  }
  const hostDataHome = baseEnv.XDG_DATA_HOME || join(homedir(), ".local", "share");
  symlinkIfPresent(join(hostDataHome, "opencode", "auth.json"), join(dataDir, "auth.json"));
  writeFileSync(
    join(configDir, "opencode.json"),
    `${JSON.stringify(
      {
        permission: {
          edit: "deny",
          bash: "deny",
          webfetch: "deny",
          websearch: "deny",
        },
        mcp: { servers: {} },
        skills: [],
        instructions: [],
      },
      null,
      2,
    )}\n`,
  );
  return buildIsolatedEnv(baseEnv, {
    HOME: homeDir,
    XDG_CONFIG_HOME: xdgConfig,
    XDG_DATA_HOME: xdgData,
    XDG_STATE_HOME: xdgState,
    XDG_CACHE_HOME: xdgCache,
    OPENCODE_CONFIG_DIR: configDir,
  });
};

/**
 * Prepare isolated Gemini CLI directories inside `runDir` with read-only tool
 * settings and no MCP servers, while symlinking only host credential files.
 */
export const prepareGeminiRun = (runDir, baseEnv = process.env) => {
  const homeDir = join(runDir, "gemini-home");
  const geminiDir = join(homeDir, ".gemini");
  const xdgConfig = join(runDir, "gemini-xdg", "config");
  const xdgData = join(runDir, "gemini-xdg", "data");
  const xdgState = join(runDir, "gemini-xdg", "state");
  const xdgCache = join(runDir, "gemini-xdg", "cache");
  for (const dir of [geminiDir, xdgConfig, xdgData, xdgState, xdgCache]) {
    mkdirSync(dir, { recursive: true });
  }
  const hostGeminiDir = join(baseEnv.GEMINI_CLI_HOME || homedir(), ".gemini");
  for (const cred of ["oauth_creds.json", "google_accounts.json"]) {
    symlinkIfPresent(join(hostGeminiDir, cred), join(geminiDir, cred));
  }
  writeFileSync(
    join(geminiDir, "settings.json"),
    `${JSON.stringify(
      {
        mcpServers: {},
        tools: {
          allowed: ["read_file", "list_directory", "glob", "search_file_content"],
          exclude: ["run_shell_command", "write_file", "replace", "web_fetch", "google_web_search"],
        },
      },
      null,
      2,
    )}\n`,
  );
  return buildIsolatedEnv(baseEnv, {
    HOME: homeDir,
    GEMINI_CLI_HOME: homeDir,
    XDG_CONFIG_HOME: xdgConfig,
    XDG_DATA_HOME: xdgData,
    XDG_STATE_HOME: xdgState,
    XDG_CACHE_HOME: xdgCache,
  });
};

/**
 * Prepare isolated Claude Code directories inside `runDir` while linking only
 * the host OAuth credentials (`~/.claude/.credentials.json` on Linux and
 * `~/Library/Keychains` on macOS) and forwarding `CLAUDE_CODE_OAUTH_TOKEN`, so
 * subscription auth keeps working without exposing host secrets or configs.
 */
export const prepareClaudeRun = (runDir, baseEnv = process.env, platform = process.platform) => {
  const homeDir = join(runDir, "claude-home");
  const claudeDir = join(homeDir, ".claude");
  const xdgConfig = join(runDir, "claude-xdg", "config");
  const xdgData = join(runDir, "claude-xdg", "data");
  const xdgState = join(runDir, "claude-xdg", "state");
  const xdgCache = join(runDir, "claude-xdg", "cache");
  for (const dir of [claudeDir, xdgConfig, xdgData, xdgState, xdgCache]) {
    mkdirSync(dir, { recursive: true });
  }
  const hostHome = baseEnv.HOME || homedir();
  const hostClaudeDir = baseEnv.CLAUDE_CONFIG_DIR || join(hostHome, ".claude");
  symlinkIfPresent(join(hostClaudeDir, ".credentials.json"), join(claudeDir, ".credentials.json"));
  if (platform === "darwin") {
    const libraryDir = join(homeDir, "Library");
    mkdirSync(libraryDir, { recursive: true });
    symlinkIfPresent(join(hostHome, "Library", "Keychains"), join(libraryDir, "Keychains"));
  }
  const overrides = {
    HOME: homeDir,
    XDG_CONFIG_HOME: xdgConfig,
    XDG_DATA_HOME: xdgData,
    XDG_STATE_HOME: xdgState,
    XDG_CACHE_HOME: xdgCache,
  };
  if (baseEnv.CLAUDE_CODE_OAUTH_TOKEN !== undefined) {
    overrides.CLAUDE_CODE_OAUTH_TOKEN = baseEnv.CLAUDE_CODE_OAUTH_TOKEN;
  }
  return buildIsolatedEnv(baseEnv, overrides);
};

/**
 * Prepare isolated Codex CLI directories inside `runDir` while symlinking only
 * the host OAuth credential file (`~/.codex/auth.json`), so subscription auth
 * keeps working without leaking host tokens, hooks, or custom configs.
 */
export const prepareCodexRun = (runDir, baseEnv = process.env) => {
  const homeDir = join(runDir, "codex-home");
  const codexDir = join(homeDir, ".codex");
  const xdgConfig = join(runDir, "codex-xdg", "config");
  const xdgData = join(runDir, "codex-xdg", "data");
  const xdgState = join(runDir, "codex-xdg", "state");
  const xdgCache = join(runDir, "codex-xdg", "cache");
  for (const dir of [codexDir, xdgConfig, xdgData, xdgState, xdgCache]) {
    mkdirSync(dir, { recursive: true });
  }
  const hostCodexDir = baseEnv.CODEX_HOME || join(baseEnv.HOME || homedir(), ".codex");
  symlinkIfPresent(join(hostCodexDir, "auth.json"), join(codexDir, "auth.json"));
  return buildIsolatedEnv(baseEnv, {
    HOME: homeDir,
    XDG_CONFIG_HOME: xdgConfig,
    XDG_DATA_HOME: xdgData,
    XDG_STATE_HOME: xdgState,
    XDG_CACHE_HOME: xdgCache,
  });
};

/**
 * The supported agents. `args` receives the run directory, which holds the
 * fixture project in `fixture/` and is a safe place for CLI side files.
 * `prepare` (optional) stages isolated config and returns the child env.
 * `parse` receives the standard output and standard error of the call.
 */
export const AGENTS = {
  claude: {
    binary: "claude",
    prepare: (runDir, baseEnv) => prepareClaudeRun(runDir, baseEnv),
    args: () => [
      "-p",
      "--output-format",
      "json",
      "--no-session-persistence",
      // The answer must reflect the agent itself, not the plugins, skills,
      // memory and MCP servers of the machine that runs the tracker.
      "--safe-mode",
      "--strict-mcp-config",
      // Read-only tools let the agent look at the fixture. Without Bash and
      // the edit tools it cannot install, run or change anything.
      "--tools",
      "Read,Glob,Grep",
      "--permission-mode",
      "dontAsk",
      "--max-budget-usd",
      "1",
    ],
    parse: ({ stdout }) => parseClaudeOutput(stdout),
  },
  codex: {
    binary: "codex",
    prepare: (runDir, baseEnv) => prepareCodexRun(runDir, baseEnv),
    args: (runDir) => [
      "exec",
      // The read-only sandbox blocks file writes and network for every
      // command that the agent runs.
      "--sandbox",
      "read-only",
      "--ephemeral",
      "--skip-git-repo-check",
      // The answer must reflect the agent itself, not the config, plugins,
      // apps, memories and hooks of the machine that runs the tracker.
      "--ignore-user-config",
      "--ignore-rules",
      ...CODEX_DISABLED_FEATURES.flatMap((feature) => ["--disable", feature]),
      "--color",
      "never",
      "-o",
      join(runDir, CODEX_LAST_MESSAGE),
      "-",
    ],
    parse: (output, runDir) => {
      let lastMessage = null;
      try {
        lastMessage = readFileSync(join(runDir, CODEX_LAST_MESSAGE), "utf8");
      } catch {
        lastMessage = null;
      }
      return parseCodexOutput(output, lastMessage);
    },
  },
  opencode: {
    binary: "opencode",
    prepare: (runDir, baseEnv) => prepareOpencodeRun(runDir, baseEnv),
    args: () => ["run", "--format", "json", "--archived", "--standalone"],
    parse: ({ stdout }) => parseOpencodeOutput(stdout),
  },
  gemini: {
    binary: "gemini",
    prepare: (runDir, baseEnv) => prepareGeminiRun(runDir, baseEnv),
    // Empty `-p` puts Gemini CLI in headless mode while the actual prompt
    // arrives on standard input, so a flag-like prompt cannot alter argv.
    args: () => ["-p", "", "--output-format", "json"],
    parse: ({ stdout }) => parseGeminiOutput(stdout),
  },
};
