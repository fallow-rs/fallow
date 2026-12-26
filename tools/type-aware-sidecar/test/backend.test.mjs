import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { buildApiOptions, createApi } from "../src/backend.mjs";
import { parseRunExternalCode, RUN_EXTERNAL_CODE_ENV } from "../src/backend-selection.mjs";

const withProject = (callback) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-backend-"));
  writeFileSync(path.join(root, "tsconfig.json"), JSON.stringify({ files: ["a.ts"] }));
  writeFileSync(path.join(root, "a.ts"), "export const a = 1;\n");
  const api = createApi({ cwd: root });
  try {
    callback(api, path.join(root, "tsconfig.json"));
  } finally {
    api.close();
    rmSync(root, { recursive: true, force: true });
  }
};

test("a disposed snapshot handle acts as disposed", () => {
  withProject((api, config) => {
    const snapshot = api.updateSnapshot({ openProjects: [config] });
    snapshot.dispose();
    assert.equal(snapshot.isDisposed(), true);
    assert.throws(() => snapshot.getProject(config), /disposed/u);
  });
});

/**
 * A backend stub that writes each shutdown event to `backend.log` in its
 * `--cwd`. After the end of its input, it waits and then exits, so a signal
 * that follows the end of input also gets into the log. With `exitAtEof`
 * false, it stays alive after the end of its input.
 */
const backendStub = ({ exitAtEof }) => `#!/usr/bin/env node
import { appendFileSync } from "node:fs";
import path from "node:path";
const cwd = process.argv[process.argv.indexOf("--cwd") + 1];
const log = (event) => appendFileSync(path.join(cwd, "backend.log"), event + "\\n");
process.on("SIGTERM", () => log("SIGTERM"));
process.stdin.on("end", () => {
  log("eof");
  if (${exitAtEof}) {
    setTimeout(() => {
      log("exit");
      process.exit(0);
    }, 200);
  } else {
    setInterval(() => {}, 1_000);
  }
});
process.stdin.resume();
log("ready " + process.pid);
`;

const POLL_MS = 25;

const waitFor = async (condition, timeoutMs, message) => {
  for (let waited = 0; waited < timeoutMs; waited += POLL_MS) {
    if (condition()) return;
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
  }
  assert.fail(message());
};

const readLog = (root) => {
  const file = path.join(root, "backend.log");
  return existsSync(file) ? readFileSync(file, "utf8") : "";
};

const waitForLine = (root, pattern) =>
  waitFor(
    () =>
      readLog(root)
        .split("\n")
        .some((line) => pattern.test(line)),
    5_000,
    () => `backend.log has no ${pattern} line: ${JSON.stringify(readLog(root))}`,
  );

/**
 * Read the process status string, or `null` when the process has already been
 * reaped.
 */
const readProcessStat = (pid) => {
  if (process.platform === "linux") {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      return stat.slice(stat.lastIndexOf(")") + 2);
    } catch (error) {
      if (error?.code === "ENOENT") return null;
      return "";
    }
  }
  const ps = spawnSync("ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" });
  if (ps.status !== 0) return null;
  const stat = ps.stdout.trim();
  return stat === "" ? null : stat;
};

/**
 * An exited process that its parent has not reaped yet is a zombie, and
 * `kill(pid, 0)` still succeeds for it. A killed backend whose parent exited
 * stays a zombie until init reaps it, so a zombie counts as not alive.
 */
const isZombie = (pid) => {
  const stat = readProcessStat(pid);
  return stat !== null && stat.startsWith("Z");
};

const isAlive = (pid) => {
  try {
    process.kill(pid, 0);
  } catch {
    return false;
  }
  const stat = readProcessStat(pid);
  return stat !== null && !stat.startsWith("Z");
};

const killIfAlive = (pid) => {
  if (!Number.isInteger(pid) || !isAlive(pid)) return;
  try {
    process.kill(pid, "SIGKILL");
  } catch (error) {
    if (error?.code !== "ESRCH") throw error;
  }
};

/** Start an API on a backend stub and close it when the stub is ready. */
const closeStubBackend = async (root, stubOptions) => {
  const stub = path.join(root, "backend-stub.mjs");
  writeFileSync(stub, backendStub(stubOptions));
  chmodSync(stub, 0o755);
  const api = createApi({ cwd: root, tsserverPath: stub });
  await waitForLine(root, /^ready \d+$/u);
  api.close();
  return Number(/^ready (\d+)$/mu.exec(readLog(root))[1]);
};

const POSIX_ONLY = {
  skip: process.platform === "win32" && "a Windows backend reads a named pipe, not stdin",
};

/**
 * Spawn a short-lived child, write its PID synchronously, and block the main
 * thread so the event loop never runs to reap the exited child.
 */
const ZOMBIE_PARENT_SCRIPT = `
import { spawn } from "node:child_process";
import { writeSync } from "node:fs";
const child = spawn(process.execPath, ["-e", ""], { stdio: "ignore" });
writeSync(1, \`\${child.pid}\\n\`);
Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 30_000);
`;

test("a zombie process does not count as alive", POSIX_ONLY, async () => {
  const parent = spawn(process.execPath, ["--input-type=module", "-e", ZOMBIE_PARENT_SCRIPT], {
    stdio: ["ignore", "pipe", "ignore"],
  });
  try {
    let output = "";
    parent.stdout.on("data", (chunk) => (output += chunk));
    await waitFor(
      () => /^\d+\n/u.test(output),
      5_000,
      () => `no child pid: ${output}`,
    );
    const zombie = Number(output.trim());
    await waitFor(
      () => isZombie(zombie),
      5_000,
      () => `process ${zombie} did not become a zombie`,
    );
    process.kill(zombie, 0);
    assert.equal(isAlive(zombie), false);
  } finally {
    parent.stdout.destroy();
    parent.kill("SIGKILL");
    if (parent.pid !== undefined && parent.exitCode === null && parent.signalCode === null) {
      await new Promise((resolve) => parent.once("exit", resolve));
    }
  }
});

test(
  "close ends the backend through the end of its input without a signal",
  POSIX_ONLY,
  async () => {
    const root = mkdtempSync(path.join(tmpdir(), "fallow-backend-"));
    try {
      const pid = await closeStubBackend(root, { exitAtEof: true });
      await waitForLine(root, /^exit$/u);
      assert.equal(readLog(root), `ready ${pid}\neof\nexit\n`);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);

/**
 * A one-shot process that closes an API on a backend stub when the stub is
 * ready, and then has no more work.
 */
const ONE_SHOT_CLOSE = `
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
const { createApi } = await import(process.env.BACKEND_MODULE);
const root = process.env.STUB_ROOT;
const log = path.join(root, "backend.log");
const api = createApi({ cwd: root, tsserverPath: path.join(root, "backend-stub.mjs") });
const sleep = new Int32Array(new SharedArrayBuffer(4));
while (!(existsSync(log) && readFileSync(log, "utf8").startsWith("ready"))) {
  Atomics.wait(sleep, 0, 0, 25);
}
api.close();
`;

test(
  "a one-shot process kills a backend that stays alive after the end of its input",
  POSIX_ONLY,
  async () => {
    const root = mkdtempSync(path.join(tmpdir(), "fallow-backend-"));
    let pid;
    try {
      const stub = path.join(root, "backend-stub.mjs");
      writeFileSync(stub, backendStub({ exitAtEof: false }));
      chmodSync(stub, 0o755);
      const startedAt = performance.now();
      const result = spawnSync(process.execPath, ["--input-type=module", "-e", ONE_SHOT_CLOSE], {
        env: {
          ...process.env,
          BACKEND_MODULE: new URL("../src/backend.mjs", import.meta.url).href,
          STUB_ROOT: root,
        },
        stdio: "ignore",
        timeout: 20_000,
      });
      const elapsedMs = performance.now() - startedAt;
      assert.equal(result.status, 0);
      pid = Number(/^ready (\d+)$/mu.exec(readLog(root))?.[1]);
      await waitFor(
        () => !isAlive(pid),
        2_000,
        () => `backend ${pid} outlived the process that closed it`,
      );
      assert.equal(readLog(root), `ready ${pid}\neof\n`);
      assert.ok(elapsedMs >= 4_000, `the kill came after ${Math.round(elapsedMs)} ms`);
    } finally {
      // A live stub holds the stderr of the test process open.
      killIfAlive(pid);
      rmSync(root, { recursive: true, force: true });
    }
  },
);

test("a snapshot disposed through Symbol.dispose does not stop later updates", () => {
  withProject((api, config) => {
    const first = api.updateSnapshot({ openProjects: [config] });
    first[Symbol.dispose]();
    const next = api.updateSnapshot({});
    try {
      assert.ok(next.getProject(config));
    } finally {
      next.dispose();
    }
  });
});

test("parseRunExternalCode defaults to false and validates boolean values", () => {
  assert.equal(parseRunExternalCode({}), false);
  assert.equal(parseRunExternalCode({ [RUN_EXTERNAL_CODE_ENV]: "" }), false);
  for (const value of ["0", "false", "FALSE", "no", "off", " off "]) {
    assert.equal(parseRunExternalCode({ [RUN_EXTERNAL_CODE_ENV]: value }), false, value);
  }
  for (const value of ["1", "true", "TRUE", "yes", "on", " True "]) {
    assert.equal(parseRunExternalCode({ [RUN_EXTERNAL_CODE_ENV]: value }), true, value);
  }
  assert.throws(
    () => parseRunExternalCode({ [RUN_EXTERNAL_CODE_ENV]: "maybe" }),
    /unknown FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE value `maybe`/u,
  );
});

test("buildApiOptions forwards runExternalCode only to tsrs when opted in", () => {
  const tsrs = { family: "tsrs" };
  const tsgo = { family: "typescript-go" };

  assert.equal(
    "runExternalCode" in buildApiOptions({ cwd: "/tmp" }, { backend: tsrs, env: {} }),
    false,
  );
  assert.equal(
    buildApiOptions({ cwd: "/tmp" }, { backend: tsrs, env: { [RUN_EXTERNAL_CODE_ENV]: "1" } })
      .runExternalCode,
    true,
  );
  assert.equal(
    "runExternalCode" in
      buildApiOptions({ cwd: "/tmp" }, { backend: tsgo, env: { [RUN_EXTERNAL_CODE_ENV]: "1" } }),
    false,
  );
  assert.equal(
    "runExternalCode" in
      buildApiOptions(
        { cwd: "/tmp", runExternalCode: false },
        { backend: tsrs, env: { [RUN_EXTERNAL_CODE_ENV]: "1" } },
      ),
    false,
  );
  assert.equal(
    buildApiOptions({ cwd: "/tmp", runExternalCode: true }, { backend: tsrs, env: {} })
      .runExternalCode,
    true,
  );
});
