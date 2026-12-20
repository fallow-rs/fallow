#!/usr/bin/env node

import { spawn, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { isJsonRpcResponse, jsonRpcIdKey } from "./mcp-proxy.mjs";

const CLIENT_PATH = fileURLToPath(import.meta.url);
const DEFAULT_TIMEOUT_MS = 120_000;

const parseJsonOrNull = (text) => {
  if (typeof text !== "string" || text.trim() === "") return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

/**
 * Create synchronous MCP session helpers backed by `mcp-proxy.mjs` so offline
 * `--verify-cases --surface mcp` reference runs and negative controls match
 * the synchronous CLI runner shape.
 */
export const createMcpSessionRunner = ({
  proxyConfig,
  workspaceDir,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}) => {
  const runMcpBatch = (calls) => {
    // Inner deadline fires before spawnSync's outer timeout so the client can
    // terminate the proxy and MCP server cleanly instead of orphaning them.
    const innerTimeoutMs = Math.max(250, timeoutMs - 2000);
    const payload = JSON.stringify({
      command: proxyConfig.command,
      args: proxyConfig.args,
      env: proxyConfig.env,
      cwd: workspaceDir,
      timeoutMs: innerTimeoutMs,
      calls,
    });
    const proc = spawnSync(process.execPath, [CLIENT_PATH], {
      cwd: workspaceDir,
      input: payload,
      encoding: "utf8",
      timeout: timeoutMs,
      maxBuffer: 32 * 1024 * 1024,
    });
    if (proc.error) {
      throw new Error(`mcp-client failed: ${proc.error.message}`);
    }
    if (proc.status !== 0) {
      throw new Error(
        `mcp-client exited ${proc.status}: ${(proc.stderr || proc.stdout || "").trim()}`,
      );
    }
    return JSON.parse(proc.stdout);
  };

  const runMcp = (tool, args = {}, fixAnswer = null) => {
    const batch = runMcpBatch([{ tool, arguments: args, fixAnswer }]);
    return batch.results[0];
  };

  return { runMcp, runMcpBatch };
};

const stopChildProcess = async (child) => {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  try {
    child.stdin.end();
  } catch {
    // Ignore closed stdin.
  }
  try {
    child.kill("SIGTERM");
  } catch {
    return;
  }
  await new Promise((resolveStop) => {
    if (child.exitCode !== null || child.signalCode !== null) {
      resolveStop();
      return;
    }
    const force = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        try {
          child.kill("SIGKILL");
        } catch {
          // Ignore already-exited child.
        }
      }
      resolveStop();
    }, 500);
    force.unref();
    child.once("close", () => {
      clearTimeout(force);
      resolveStop();
    });
  });
};

export const readMcpContract = (command) =>
  runOneShotSession({ command, args: [], env: { DO_NOT_TRACK: "1" }, discoveryOnly: true });

const runOneShotSession = async (spec) => {
  const child = spawn(spec.command, spec.args, {
    cwd: spec.cwd,
    env: { ...process.env, ...spec.env },
    stdio: ["pipe", "pipe", "pipe"],
  });

  const stderrChunks = [];
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => stderrChunks.push(chunk));

  const waiters = new Map();
  let buffer = "";
  const fixAnswer =
    spec.calls?.length === 1 && spec.calls[0].tool === "fix_apply" ? spec.calls[0].fixAnswer : null;
  let awaitingForm = false;
  const failAll = (error) => {
    for (const { reject } of waiters.values()) {
      reject(error);
    }
    waiters.clear();
  };

  const deadlineMs = typeof spec.timeoutMs === "number" ? spec.timeoutMs : DEFAULT_TIMEOUT_MS;
  const deadlineTimer = setTimeout(() => {
    failAll(new Error(`MCP session timed out after ${deadlineMs}ms`));
    stopChildProcess(child).catch(() => {});
  }, deadlineMs);
  deadlineTimer.unref();

  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    buffer += chunk;
    let index = buffer.indexOf("\n");
    while (index !== -1) {
      const line = buffer.slice(0, index).trim();
      buffer = buffer.slice(index + 1);
      if (line) {
        const message = parseJsonOrNull(line);
        // Only the offline fixture client can answer the fix form.
        if (
          awaitingForm &&
          message?.method === "elicitation/create" &&
          message.params?.requestedSchema?.properties?.apply?.type === "boolean"
        ) {
          awaitingForm = false;
          const result =
            fixAnswer === "accept"
              ? { action: "accept", content: { apply: true } }
              : { action: fixAnswer };
          child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: message.id, result })}\n`);
        }
        if (isJsonRpcResponse(message)) {
          const waiter = waiters.get(jsonRpcIdKey(message.id));
          if (waiter) {
            waiters.delete(jsonRpcIdKey(message.id));
            waiter.resolve(message);
          }
        }
      }
      index = buffer.indexOf("\n");
    }
  });
  child.stdin.on("error", failAll);
  child.on("error", failAll);
  child.on("close", (code) => {
    if (waiters.size > 0) {
      failAll(
        new Error(
          `MCP server closed early (code=${code}) with pending requests; stderr=${stderrChunks.join("").slice(0, 400)}`,
        ),
      );
    }
  });

  let nextId = 1;
  const request = (method, params) => {
    const id = nextId;
    nextId += 1;
    return new Promise((resolvePromise, rejectPromise) => {
      waiters.set(jsonRpcIdKey(id), { resolve: resolvePromise, reject: rejectPromise });
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  };

  const notify = (method, params) => {
    const frame =
      params === undefined ? { jsonrpc: "2.0", method } : { jsonrpc: "2.0", method, params };
    child.stdin.write(`${JSON.stringify(frame)}\n`);
  };

  try {
    const init = await request("initialize", {
      protocolVersion: fixAnswer ? "2025-11-25" : "2024-11-05",
      capabilities: fixAnswer ? { elicitation: { form: {} } } : {},
      clientInfo: { name: "fallow-skill-eval", version: "0" },
    });
    if (init.error) {
      throw new Error(`initialize failed: ${JSON.stringify(init.error)}`);
    }
    notify("notifications/initialized");

    const listed = await request("tools/list", {});
    if (listed.error) {
      throw new Error(`tools/list failed: ${JSON.stringify(listed.error)}`);
    }
    if (!Array.isArray(listed.result?.tools)) {
      throw new Error("tools/list did not return a tools array");
    }

    const results = [];
    for (const call of spec.calls ?? []) {
      awaitingForm = Boolean(fixAnswer);
      const response = await request("tools/call", {
        name: call.tool,
        arguments: call.arguments ?? {},
      });
      const content = Array.isArray(response.result?.content) ? response.result.content : [];
      const text = content
        .filter((block) => block?.type === "text" && typeof block.text === "string")
        .map((block) => block.text)
        .join("\n");
      results.push({
        tool: call.tool,
        isError: response.error !== undefined || response.result?.isError === true,
        protocolError: response.error ?? null,
        text,
        data: parseJsonOrNull(text),
      });
    }

    if (awaitingForm) throw new Error("fix_apply did not request confirmation");
    child.stdin.end();
    const closeStatus = await new Promise((resolveClose) => {
      if (child.exitCode !== null || child.signalCode !== null) {
        resolveClose({ code: child.exitCode, signal: child.signalCode });
        return;
      }
      const closeTimer = setTimeout(() => {
        stopChildProcess(child)
          .then(() => resolveClose({ code: child.exitCode, signal: child.signalCode }))
          .catch(() => resolveClose({ code: 1, signal: null }));
      }, 2000);
      closeTimer.unref();
      child.once("close", (code, signal) => {
        clearTimeout(closeTimer);
        resolveClose({ code, signal });
      });
    });
    if ((closeStatus.code !== null && closeStatus.code !== 0) || closeStatus.signal !== null) {
      throw new Error(
        `MCP server exited abnormally (code=${closeStatus.code}, signal=${closeStatus.signal})`,
      );
    }

    if (spec.discoveryOnly) {
      return { toolsListResult: listed.result, instructions: init.result?.instructions };
    }
    return {
      toolsList: listed.result.tools,
      results,
    };
  } catch (error) {
    await stopChildProcess(child);
    throw error;
  } finally {
    clearTimeout(deadlineTimer);
  }
};

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const raw = readFileSync(0, "utf8");
  const spec = JSON.parse(raw);
  try {
    const output = await runOneShotSession(spec);
    process.stdout.write(`${JSON.stringify(output)}\n`);
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
