#!/usr/bin/env node

import { spawn } from "node:child_process";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const PROXY_PATH = fileURLToPath(import.meta.url);
const PREVIEW_LIMIT = 65536;

/** Recursively serialize a JSON value with sorted object keys for duplicate detection. */
export const canonicalJson = (value) => {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => canonicalJson(item)).join(",")}]`;
  }
  const keys = Object.keys(value).toSorted();
  return `{${keys.map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
};

/** Type-preserving JSON-RPC request id key so `1` and `"1"` never collide. */
export const jsonRpcIdKey = (id) => `${typeof id}:${JSON.stringify(id)}`;

/** Return true only for JSON-RPC response frames (never server-initiated requests). */
export const isJsonRpcResponse = (message) =>
  Boolean(
    message &&
    typeof message === "object" &&
    message.method === undefined &&
    message.id !== undefined &&
    (Object.hasOwn(message, "result") || Object.hasOwn(message, "error")),
  );

/** Return a safety refusal reason when an MCP tool call would touch external state. */
export const mcpBlockedReason = (tool, args, d3 = false) => {
  if (d3 && tool === "fix_apply") {
    return "D3 permits fix previews only";
  }
  if ((tool === "submit_feedback" || tool === "feedback") && args?.submit === true) {
    return "blocked live GitHub issue submission in skill-eval sandbox";
  }
  return null;
};

const parseJsonOrNull = (text) => {
  if (typeof text !== "string" || text.trim() === "") return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

/** Extract error, code, truncation, and text-size metadata from one MCP `tools/call` response. */
export const inspectToolCallResult = (response, tool) => {
  if (response?.error) {
    const message = typeof response.error.message === "string" ? response.error.message : "";
    return {
      isError: true,
      protocolErrorCode: response.error.code ?? null,
      resultBytes: Buffer.byteLength(JSON.stringify(response.error), "utf8"),
      errorCode: null,
      truncated: false,
      textPreview: message.slice(0, PREVIEW_LIMIT),
    };
  }

  const result = response?.result ?? {};
  const content = Array.isArray(result.content) ? result.content : [];
  const textParts = content
    .filter((block) => block && block.type === "text" && typeof block.text === "string")
    .map((block) => block.text);
  const combinedText = textParts.join("\n");
  const resultBytes = Buffer.byteLength(combinedText, "utf8");
  const parsed = parseJsonOrNull(textParts[0] ?? "");
  const hasHostOutputLimit =
    Array.isArray(parsed?.calls) &&
    parsed.calls.some((call) => call?.error_kind === "output_limit");
  const errorCode = typeof parsed?.code === "string" ? parsed.code : null;
  const truncated =
    parsed?.truncated === true ||
    errorCode === "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT" ||
    hasHostOutputLimit;

  const confirmation =
    result.resultType === "input_required" && result.inputRequests?.confirm_fix_apply
      ? "input_required"
      : parsed?.applied === false && typeof parsed.confirmation === "string"
        ? parsed.confirmation
        : null;

  return {
    ...(tool === "fix_apply" && !result.isError && confirmation ? { confirmation } : {}),
    isError: result.isError === true,
    protocolErrorCode: null,
    resultBytes,
    errorCode,
    truncated,
    textPreview: combinedText.slice(0, PREVIEW_LIMIT),
  };
};

/** Write an MCP client config JSON pointing at this proxy and return its launch metadata. */
export const createMcpProxyConfig = ({
  d3 = false,
  metaDir,
  mcpBin,
  mcpArgs = [],
  fallowBin = null,
  tracePath,
  workspaceDir,
  extraEnv = {},
}) => {
  mkdirSync(metaDir, { recursive: true });
  const env = {
    DO_NOT_TRACK: "1",
    FALLOW_EVAL_MCP_BIN: mcpBin,
    FALLOW_EVAL_MCP_TRACE: tracePath,
    FALLOW_EVAL_MCP_CWD: workspaceDir,
    ...(d3 ? { FALLOW_EVAL_D3: "1" } : {}),
    ...(mcpArgs.length > 0 ? { FALLOW_EVAL_MCP_ARGS: JSON.stringify(mcpArgs) } : {}),
    ...(fallowBin ? { FALLOW_BIN: fallowBin } : {}),
    ...(Object.keys(extraEnv).length > 0
      ? { FALLOW_EVAL_MCP_EXTRA_ENV: JSON.stringify(extraEnv) }
      : {}),
  };
  const command = process.execPath;
  const args = [PROXY_PATH];
  const configPath = join(metaDir, "mcp-config.json");
  const configPayload = {
    mcpServers: {
      fallow: {
        command,
        args,
        env,
      },
    },
  };
  writeFileSync(configPath, `${JSON.stringify(configPayload, null, 2)}\n`, "utf8");
  return {
    d3,
    configPath,
    command,
    args,
    env,
  };
};

const appendTrace = (tracePath, entry) => {
  if (!tracePath) return;
  mkdirSync(dirname(tracePath), { recursive: true });
  appendFileSync(tracePath, `${JSON.stringify(entry)}\n`, "utf8");
};

const terminateChildTree = (child) => {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  try {
    child.kill("SIGTERM");
  } catch {
    return;
  }
  const timer = setTimeout(() => {
    if (child.exitCode === null && child.signalCode === null) {
      try {
        child.kill("SIGKILL");
      } catch {
        // Ignore already-exited child.
      }
    }
  }, 500);
  timer.unref();
};

const runStdioProxy = () => {
  const mcpBin = process.env.FALLOW_EVAL_MCP_BIN;
  const tracePath = process.env.FALLOW_EVAL_MCP_TRACE ?? "";
  const cwd = process.env.FALLOW_EVAL_MCP_CWD || process.cwd();
  if (!mcpBin) {
    process.stderr.write("mcp-proxy: FALLOW_EVAL_MCP_BIN is required\n");
    process.exit(2);
  }

  let mcpArgs = [];
  if (process.env.FALLOW_EVAL_MCP_ARGS) {
    try {
      const parsed = JSON.parse(process.env.FALLOW_EVAL_MCP_ARGS);
      if (Array.isArray(parsed)) mcpArgs = parsed.map(String);
    } catch {
      mcpArgs = [];
    }
  }

  let extraEnv = {};
  if (process.env.FALLOW_EVAL_MCP_EXTRA_ENV) {
    try {
      extraEnv = JSON.parse(process.env.FALLOW_EVAL_MCP_EXTRA_ENV);
    } catch {
      extraEnv = {};
    }
  }

  // Confine MCP root access to the fixture workspace: never inherit an ambient
  // root-scope bypass from the host environment.
  const childEnv = {
    ...process.env,
    ...extraEnv,
    DO_NOT_TRACK: "1",
  };
  delete childEnv.FALLOW_MCP_ALLOW_ANY_ROOT;

  const child = spawn(mcpBin, mcpArgs, {
    cwd,
    env: childEnv,
    stdio: ["pipe", "pipe", "pipe"],
  });

  const pending = new Map();
  let nextRequestSeq = 0;
  let clientBuffer = "";
  let serverBuffer = "";
  let shuttingDown = false;

  const shutdown = (signal) => {
    if (shuttingDown) return;
    shuttingDown = true;
    try {
      child.stdin.end();
    } catch {
      // Ignore closed pipe.
    }
    terminateChildTree(child);
    if (signal) {
      process.exitCode = 1;
    }
  };

  for (const sig of ["SIGTERM", "SIGINT", "SIGHUP"]) {
    process.on(sig, () => shutdown(sig));
  }
  process.stdin.on("error", () => shutdown("STDIN_ERROR"));
  process.stdout.on("error", () => shutdown("STDOUT_ERROR"));
  child.stdin.on("error", () => {});

  const writeToClient = (text) => {
    if (!process.stdout.destroyed && process.stdout.writable) {
      process.stdout.write(text);
    }
  };

  const handleClientFrame = (rawFrame) => {
    const trimmed = rawFrame.trim();
    if (!trimmed) return;
    const message = parseJsonOrNull(trimmed);
    if (!message || typeof message !== "object") {
      child.stdin.write(rawFrame);
      return;
    }

    const requestBytes = Buffer.byteLength(rawFrame, "utf8");
    if (message.method === "tools/call" && message.id !== undefined) {
      const requestSeq = nextRequestSeq;
      nextRequestSeq += 1;
      const tool = typeof message.params?.name === "string" ? message.params.name : "";
      const args =
        message.params?.arguments && typeof message.params.arguments === "object"
          ? message.params.arguments
          : {};
      // A call can reach the proxy without a reply if the server or client stops.
      appendTrace(tracePath, { type: "tool_request", requestSeq, tool, args });
      const blocked = mcpBlockedReason(tool, args, process.env.FALLOW_EVAL_D3 === "1");
      if (blocked !== null) {
        const syntheticText = JSON.stringify({
          error: true,
          exit_code: 2,
          code: "FALLOW_EVAL_SAFETY_BLOCKED",
          message: `skill-eval safety guard: ${blocked}`,
        });
        const response = {
          jsonrpc: "2.0",
          id: message.id,
          result: {
            content: [{ type: "text", text: syntheticText }],
            isError: true,
          },
        };
        const serialized = `${JSON.stringify(response)}\n`;
        appendTrace(tracePath, {
          type: "tool_call",
          requestSeq,
          tool,
          args,
          canonicalArgs: canonicalJson(args),
          requestBytes,
          responseBytes: Buffer.byteLength(serialized, "utf8"),
          resultBytes: Buffer.byteLength(syntheticText, "utf8"),
          isError: true,
          protocolErrorCode: null,
          errorCode: "FALLOW_EVAL_SAFETY_BLOCKED",
          truncated: false,
          blocked: true,
          blockedReason: blocked,
          durationMs: 0,
          textPreview: syntheticText,
        });
        writeToClient(serialized);
        return;
      }
      pending.set(jsonRpcIdKey(message.id), {
        method: "tools/call",
        confirmationResponse:
          tool === "fix_apply" && Boolean(message.params?.inputResponses?.confirm_fix_apply),
        requestSeq,
        tool,
        args,
        canonicalArgs: canonicalJson(args),
        requestBytes,
        startedAt: Date.now(),
      });
    } else if (message.method === "tools/list" && message.id !== undefined) {
      pending.set(jsonRpcIdKey(message.id), {
        method: "tools/list",
        requestBytes,
        startedAt: Date.now(),
      });
    }

    child.stdin.write(rawFrame);
  };

  const handleServerFrame = (rawFrame) => {
    const trimmed = rawFrame.trim();
    if (trimmed) {
      const message = parseJsonOrNull(trimmed);
      if (isJsonRpcResponse(message)) {
        const key = jsonRpcIdKey(message.id);
        const request = pending.get(key);
        if (request) {
          pending.delete(key);
          const responseBytes = Buffer.byteLength(rawFrame, "utf8");
          const durationMs = Date.now() - request.startedAt;
          if (request.method === "tools/list") {
            const isError = Boolean(message.error) || !Array.isArray(message.result?.tools);
            const tools = Array.isArray(message.result?.tools) ? message.result.tools : [];
            appendTrace(tracePath, {
              type: "tools_list",
              isError,
              protocolErrorCode: message.error?.code ?? null,
              toolCount: tools.length,
              responseBytes,
              durationMs,
            });
          } else if (request.method === "tools/call") {
            const inspected = inspectToolCallResult(message, request.tool);
            appendTrace(tracePath, {
              type: "tool_call",
              requestSeq: request.requestSeq,
              tool: request.tool,
              args: request.args,
              canonicalArgs: request.canonicalArgs,
              ...(request.confirmationResponse ? { confirmationResponse: true } : {}),
              requestBytes: request.requestBytes,
              responseBytes,
              ...inspected,
              blocked: false,
              blockedReason: null,
              durationMs,
            });
          }
        }
      }
    }
    writeToClient(rawFrame);
  };

  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => {
    clientBuffer += chunk;
    let index = clientBuffer.indexOf("\n");
    while (index !== -1) {
      const frame = clientBuffer.slice(0, index + 1);
      clientBuffer = clientBuffer.slice(index + 1);
      handleClientFrame(frame);
      index = clientBuffer.indexOf("\n");
    }
  });
  process.stdin.on("end", () => {
    if (clientBuffer.trim() !== "") {
      handleClientFrame(`${clientBuffer}\n`);
    }
    child.stdin.end();
    const eofTimer = setTimeout(() => terminateChildTree(child), 2000);
    eofTimer.unref();
  });

  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    serverBuffer += chunk;
    let index = serverBuffer.indexOf("\n");
    while (index !== -1) {
      const frame = serverBuffer.slice(0, index + 1);
      serverBuffer = serverBuffer.slice(index + 1);
      handleServerFrame(frame);
      index = serverBuffer.indexOf("\n");
    }
  });

  child.stderr.on("data", (chunk) => {
    process.stderr.write(chunk);
  });

  child.on("error", (error) => {
    process.stderr.write(`mcp-proxy: failed to spawn ${mcpBin}: ${error.message}\n`);
    process.exit(1);
  });

  child.on("close", (code, signal) => {
    if (serverBuffer.trim() !== "") {
      handleServerFrame(`${serverBuffer}\n`);
    }
    const exitCode = code ?? (signal ? 1 : 0);
    process.exitCode = exitCode;
  });
};

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runStdioProxy();
}
