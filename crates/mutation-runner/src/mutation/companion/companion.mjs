// Generated from tools/mutation-runner/src/companion.mjs. Do not edit.
import { createInterface } from "node:readline";

import { RUNNERS, SESSION_TOKEN_ENV } from "./generated-protocol.mjs";
import {
  CompanionError,
  errorResponse,
  expectRequest,
  isPlainObject,
  parseRequestLine,
  response,
} from "./protocol.mjs";

const SHUTDOWN_GRACE_MS = 4000;
const SESSION_TOKEN = /^[0-9A-Za-z]{16,128}$/u;
const EXIT_NO_SESSION_TOKEN = 2;

/**
 * Reads the session token and removes it from the environment, so that the
 * runner and the user code never inherit it. Null when it is missing or
 * malformed.
 */
const takeSessionToken = () => {
  const token = process.env[SESSION_TOKEN_ENV];
  delete process.env[SESSION_TOKEN_ENV];
  return SESSION_TOKEN.test(token ?? "") ? token : null;
};

// Each protocol line starts with the session token. A raw write to fd 1 (a
// worker thread, a `globalSetup`, a logger that calls `fs.writeSync(1)`) has
// no token, so the API reads it as stray output. Output that reaches
// `process.stdout` goes to stderr, where the API keeps a bounded tail.
const writeProtocol = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);

// JSON.stringify writes a lone UTF-16 surrogate as an escape such as
// `\ud800`. The API parses each line with a strict JSON parser that rejects
// this escape, so each string and each object key becomes well-formed text
// first. Test names, error messages and paths come from user code and can
// hold such a surrogate.
const wellFormedKeys = (value) =>
  Object.keys(value).every((key) => key.isWellFormed())
    ? value
    : Object.fromEntries(Object.entries(value).map(([key, item]) => [key.toWellFormed(), item]));

const wellFormed = (_key, value) => {
  if (typeof value === "string") return value.toWellFormed();
  if (isPlainObject(value)) return wellFormedKeys(value);
  return value;
};

const createSender = (token) => (message) =>
  new Promise((resolve) => {
    writeProtocol(`${token} ${JSON.stringify(message, wellFormed)}\n`, () => resolve());
  });

const loadAdapter = async (runner) => {
  switch (runner) {
    case "vitest":
      return import("./adapters/vitest.mjs");
    case "node-test":
      return import("./adapters/node-test.mjs");
    case "bun-test":
      return import("./adapters/bun-test.mjs");
    default:
      throw new CompanionError("bad-request", `no adapter for runner ${JSON.stringify(runner)}`);
  }
};

const withDeadline = (promise, milliseconds) =>
  Promise.race([promise, new Promise((resolve) => setTimeout(resolve, milliseconds).unref())]);

const createSession = (send) => {
  let adapter = null;

  const requireAdapter = () => {
    if (adapter === null) {
      throw new CompanionError("bad-request", "the companion has no runner; send init first");
    }
    return adapter;
  };

  const init = async (request) => {
    expectRequest(adapter === null, "init was already sent");
    expectRequest(
      RUNNERS.some((runner) => runner.name === request.runner),
      `unsupported runner: ${JSON.stringify(request.runner)}`,
    );
    expectRequest(
      request.options === undefined || isPlainObject(request.options),
      "options must be an object",
    );
    const module = await loadAdapter(request.runner);
    const created = await module.createAdapter(request);
    adapter = created;
    return response(request.id, "ready", {
      runner_version: created.runnerVersion,
      runtime_version: process.version,
      test_files: created.testFiles,
      capabilities: created.capabilities,
      notes: created.notes,
    });
  };

  const handlers = {
    init,
    dry_run: async (request) => {
      let pendingProgress = Promise.resolve();
      const reportProgress = (progress) => {
        const message = response(request.id, "dry_run_progress", progress);
        pendingProgress = pendingProgress.then(() => send(message));
        return pendingProgress;
      };
      let result;
      try {
        result = await requireAdapter().dryRun(request, { reportProgress });
      } finally {
        await pendingProgress;
      }
      return response(request.id, "dry_run_result", result);
    },
    adopt: async (request) => {
      const current = requireAdapter();
      expectRequest(
        typeof current.adopt === "function",
        "the runner has no adopt capability; ready.capabilities.adopt is false",
      );
      return response(request.id, "adopted", await current.adopt(request));
    },
    check_workers: async (request) => {
      const current = requireAdapter();
      expectRequest(
        typeof current.checkWorkers === "function",
        "the runner has no worker_check capability; ready.capabilities.worker_check is false",
      );
      return response(request.id, "workers_checked", await current.checkWorkers(request));
    },
    run: async (request) => response(request.id, "run_result", await requireAdapter().run(request)),
    reload: async (request) =>
      response(request.id, "reloaded", await requireAdapter().reload(request)),
    record: async (request) => {
      const current = requireAdapter();
      expectRequest(
        typeof current.record === "function",
        "the runner has no record capability; ready.capabilities.record is false",
      );
      return response(request.id, "record_result", await current.record(request));
    },
    list_unselected: async (request) => {
      const current = requireAdapter();
      expectRequest(
        typeof current.listUnselected === "function",
        "this runner cannot list the test files of unselected projects",
      );
      return response(request.id, "unselected_listed", await current.listUnselected(request));
    },
    replay: async (request) => {
      const current = requireAdapter();
      expectRequest(
        typeof current.replay === "function",
        "the runner has no replay capability; ready.capabilities.replay is false",
      );
      return response(request.id, "replay_result", await current.replay(request));
    },
  };

  const close = async () => {
    if (adapter !== null) {
      await withDeadline(
        adapter.close().catch(() => {}),
        SHUTDOWN_GRACE_MS,
      );
    }
  };

  return { handlers, close };
};

const main = () => {
  const token = takeSessionToken();
  if (token === null) {
    process.stderr.write(`the companion needs a session token in ${SESSION_TOKEN_ENV}\n`);
    process.exit(EXIT_NO_SESSION_TOKEN);
  }
  const send = createSender(token);
  const session = createSession(send);
  let queue = Promise.resolve();
  let stopping = false;

  const stop = async () => {
    if (stopping) return;
    stopping = true;
    await session.close();
    process.exit(0);
  };

  const respond = async (request) => {
    try {
      return await session.handlers[request.type](request);
    } catch (error) {
      return errorResponse(request.id, error);
    }
  };

  const handleParsed = async (parsed) => {
    if (stopping) return;
    if (!parsed.ok) {
      await send(errorResponse(parsed.id, parsed.error));
    } else if (parsed.request.type === "shutdown") {
      await stop();
    } else {
      await send(await respond(parsed.request));
    }
  };

  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  let shutdownReceived = false;
  input.on("line", (line) => {
    const parsed = parseRequestLine(line);
    if (parsed.ok && parsed.request.type === "shutdown") shutdownReceived = true;
    queue = queue.then(() => handleParsed(parsed));
  });
  // The API closes stdin after `shutdown`. Without `shutdown`, the API
  // stopped or died, and an in-flight request can run for a long time, so
  // the companion ends its runner workers and itself at once. After
  // `shutdown`, a request that does not end gets the same treatment after
  // the grace period.
  input.on("close", () => {
    if (!shutdownReceived) abandon();
    setTimeout(abandon, 2 * SHUTDOWN_GRACE_MS).unref();
    queue = queue.then(stop);
  });
};

/**
 * Kills the process group of the companion and exits. The API starts the
 * companion as the leader of its own group on Unix, so the group holds each
 * runner worker. Without such a group (Windows, or a companion that is not a
 * group leader) the kill fails, and the Job Object of the API ends the
 * workers on Windows.
 */
const abandon = () => {
  try {
    process.kill(-process.pid, "SIGKILL");
  } catch {
    // The companion is not a group leader.
  }
  process.exit(0);
};

main();
