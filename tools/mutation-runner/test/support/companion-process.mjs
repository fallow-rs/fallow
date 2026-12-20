import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createInterface } from "node:readline";

import { SESSION_TOKEN_ENV, WIRE_PROTOCOL_VERSION } from "../../src/generated-protocol.mjs";

const COMPANION = fileURLToPath(new URL("../../src/companion.mjs", import.meta.url));

// The API gives each companion a private temp directory and deletes it after
// the companion ends (`crates/mutation-runner/src/mutation/companion_temp.rs`). A test
// often kills the companion before `shutdown`, so the adapter never removes
// its work directory. The same private directory keeps those leftovers out of
// the system temp directory. A worker of a killed companion can still write
// after the exit, so the process exit removes each directory again. The
// prefix stays short for the same reason as in the API: a Unix socket path
// below the directory must fit in about 100 bytes.
const TEMP_ENV_NAMES = ["TMPDIR", "TMP", "TEMP"];
const companionTempDirs = new Set();
const removeTempDir = (dir) => rmSync(dir, { recursive: true, force: true });
process.on("exit", () => {
  for (const dir of companionTempDirs) removeTempDir(dir);
});

const MUTATION_ENV_PREFIX = "FALLOW_MUTATION_";

/**
 * Starts the companion as a child process with a new session token, and
 * reads its stdout as the API does: a line that starts with the token is a
 * protocol line, and each other line is stray output. Both lists are kept, so
 * a test can prove that runner output never reaches the protocol channel.
 * `token: null` starts the companion with no token. `runtime` is the
 * executable that runs the companion, Node by default. `detached: true` starts
 * the companion in its own process group, as the API does on Unix.
 * `unsetEnv` names the variables of this process that the companion does not
 * get. `setEnv` gives the companion more variables, as a shell environment
 * does. `setEnv` applies after `unsetEnv`. The companion gets a private temp
 * directory in `TMPDIR`, `TMP` and `TEMP`, and `setEnv` can replace it.
 * The companion never gets a `FALLOW_MUTATION_` variable of this process, for
 * example `FALLOW_MUTATION_E2E_REQUIRED` of a developer shell: the tests
 * check that no such variable reaches a test process. Only `setEnv` can give
 * one.
 */
export const startCompanion = ({
  token = randomBytes(16).toString("hex"),
  runtime = process.execPath,
  detached = false,
  unsetEnv = [],
  setEnv = {},
} = {}) => {
  const env = { ...process.env };
  for (const name of Object.keys(env)) {
    if (name.startsWith(MUTATION_ENV_PREFIX)) delete env[name];
  }
  for (const name of unsetEnv) delete env[name];
  const tempDir = mkdtempSync(join(tmpdir(), "fallow-mtt-"));
  companionTempDirs.add(tempDir);
  for (const name of TEMP_ENV_NAMES) env[name] = tempDir;
  Object.assign(env, setEnv);
  delete env[SESSION_TOKEN_ENV];
  if (token !== null) env[SESSION_TOKEN_ENV] = token;
  const child = spawn(runtime, [COMPANION], { stdio: ["pipe", "pipe", "pipe"], env, detached });
  const prefix = `${token} `;
  const lines = [];
  const strayLines = [];
  const waiting = [];
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  createInterface({ input: child.stdout }).on("line", (rawLine) => {
    if (!rawLine.startsWith(prefix)) {
      strayLines.push(rawLine);
      return;
    }
    const line = rawLine.slice(prefix.length);
    lines.push(line);
    const next = waiting.shift();
    if (next) next.resolve(line);
  });
  let exitInfo = null;
  const exited = new Promise((resolve) => {
    child.on("exit", (code, signal) => {
      exitInfo = { code, signal };
      removeTempDir(tempDir);
      for (const reject of waiting.splice(0).map((entry) => entry.reject)) {
        reject(new Error(`companion exited (${code ?? signal}) before a response:\n${stderr}`));
      }
      resolve(exitInfo);
    });
  });
  let consumed = 0;
  const nextLine = () => {
    if (consumed < lines.length) {
      consumed += 1;
      return Promise.resolve(lines[consumed - 1]);
    }
    if (exitInfo) {
      return Promise.reject(new Error(`companion exited before a response:\n${stderr}`));
    }
    return new Promise((resolve, reject) => {
      waiting.push({
        resolve: (line) => {
          consumed += 1;
          resolve(line);
        },
        reject,
      });
    });
  };
  const sendRaw = (text) => child.stdin.write(`${text}\n`);
  const send = (message) => sendRaw(JSON.stringify({ v: WIRE_PROTOCOL_VERSION, ...message }));
  const requestWithProgress = async (message) => {
    send(message);
    const progress = [];
    for (;;) {
      const parsed = JSON.parse(await nextLine());
      if (parsed.type === "dry_run_progress") {
        progress.push(parsed);
        continue;
      }
      return { response: parsed, progress };
    }
  };
  const request = async (message) => (await requestWithProgress(message)).response;
  return {
    child,
    exited,
    lines,
    strayLines,
    nextLine,
    request,
    requestWithProgress,
    send,
    sendRaw,
    stderr: () => stderr,
    stop: () => {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    },
  };
};
