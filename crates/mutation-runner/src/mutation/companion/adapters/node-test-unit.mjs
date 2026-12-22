// Generated from tools/mutation-runner/src/adapters/node-test-unit.mjs. Do not edit.
import { readSync, writeSync } from "node:fs";
import { Socket } from "node:net";
import { run } from "node:test";

import { stripTypes } from "../runtime/overlay-hook.mjs";
import { prepareTestProcess, startTestFile } from "../runtime/node-test-preload.mjs";

/**
 * The entry of a unit child of the node:test adapter. A unit is one mutant
 * and its test files in run order. The pool starts the child before the unit
 * is known: the child loads the runtime, then waits for the unit. A child
 * runs one unit and exits, so no mutant sees the modules of another one.
 *
 * Arguments: the path of the overlay file, then `ts` when the unit can load a
 * TypeScript file.
 */

/** The child reads its unit, one JSON line, from this descriptor. */
const UNIT_FD = 3;
/** The child writes its events, one JSON line each, to this descriptor. */
const EVENT_FD = 4;
const READ_BYTES = 65_536;
const LINE_FEED = 0x0a;

/**
 * How long a file can take to end after the event loop is empty. `node:test`
 * ends the event stream of an in-process run in a `beforeExit` listener. The
 * stream of a file that awaits a test at its top level never ends, because an
 * in-process run starts no test before the file is loaded.
 */
const IDLE_END_MS = 250;
const EXIT_STUCK = 1;

const FORWARDED_EVENTS = new Set(["test:start", "test:pass", "test:fail", "test:diagnostic"]);

// The test code runs in this process and can replace these globals.
const { parse, stringify } = JSON;
const { clearTimeout, setImmediate, setTimeout } = globalThis;
const exit = process.exit.bind(process);
const kill = process.kill.bind(process);

/**
 * Reads the unit and blocks until it is there. A blocked read holds no handle
 * and runs no timer, so a spare child stays idle. Null at the end of the
 * pipe: the companion is gone.
 */
const readUnit = () => {
  const chunks = [];
  const buffer = Buffer.alloc(READ_BYTES);
  for (;;) {
    let size;
    try {
      size = readSync(UNIT_FD, buffer);
    } catch {
      return null;
    }
    if (size === 0) return null;
    chunks.push(Buffer.from(buffer.subarray(0, size)));
    if (buffer[size - 1] === LINE_FEED) return parse(Buffer.concat(chunks).toString("utf8"));
  }
};

/**
 * Ends this process when the companion is gone: the companion keeps the unit
 * pipe open until the child exits. The kill runs no exit handler of the test
 * code. The socket does not keep the event loop alive.
 */
const endWithCompanion = () => {
  const pipe = new Socket({ fd: UNIT_FD, readable: true, writable: false });
  const end = () => kill(process.pid, "SIGKILL");
  pipe.on("end", end);
  pipe.on("error", end);
  pipe.resume();
  pipe.unref();
};

/** Writes one event. The write blocks, so an exit of the test code loses no event. */
const send = (event) => {
  const bytes = Buffer.from(`${stringify(event)}\n`);
  let offset = 0;
  while (offset < bytes.length) offset += writeSync(EVENT_FD, bytes, offset);
};

const isObject = (value) =>
  value !== null && (typeof value === "object" || typeof value === "function");

/** The part of a thrown value that the adapter reads, as JSON data. */
const thrownData = (value) => {
  if (!isObject(value)) return typeof value === "string" ? value : String(value);
  const { name, code, message, stack } = value;
  return { name, code, message, stack };
};

/** The part of a `node:test` error that the adapter reads, as JSON data. */
const errorData = (error) => {
  if (!isObject(error)) return undefined;
  const { failureType, signal, message, cause } = error;
  return {
    failureType,
    signal,
    message,
    ...(cause === undefined || cause === null ? {} : { cause: thrownData(cause) }),
  };
};

const eventData = ({ name, nesting, file, line, column, skip, todo, message, details }) => ({
  name,
  nesting,
  file,
  line,
  column,
  skip,
  todo,
  message,
  ...(details === undefined
    ? {}
    : {
        details: {
          type: details.type,
          duration_ms: details.duration_ms,
          error: errorData(details.error),
        },
      }),
});

const isFailure = () => process.exitCode !== undefined && process.exitCode !== 0;

/**
 * Runs one test file in this process and sends its events. True when a test
 * or the file failed.
 *
 * Each file gets its own `run()`. One `run()` with more files loads all of
 * them before the first test, so a later file could make a test of the first
 * file fail.
 */
const runFile = async (unit, file, index, child) => {
  send({ type: "unit:file", index });
  // A test file process has the test file as its entry.
  process.argv.splice(1, process.argv.length, file.path);
  let failed = false;
  const events = run({
    files: [file.path],
    isolation: "none",
    ...(unit.timeoutMs === null ? {} : { timeout: unit.timeoutMs }),
    ...(file.pattern === null ? {} : { testNamePatterns: [new RegExp(file.pattern, "u")] }),
    // The hooks register on the root of this run, before the file loads.
    setup: () => startTestFile(child, unit),
  });
  for await (const { type, data } of events) {
    if (!FORWARDED_EVENTS.has(type)) continue;
    if (type === "test:diagnostic" && !unit.collectHits) continue;
    failed ||= type === "test:fail";
    send({ type, data: eventData(data) });
  }
  // `node:test` sets the exit code for an error after the end of a test. In
  // a process of its own, the file then fails.
  if (isFailure()) send({ type: "unit:fault", message: `exit code ${process.exitCode}` });
  return failed || isFailure();
};

const main = async () => {
  const [, , overlayPath, typescript] = process.argv;
  const child = prepareTestProcess(overlayPath);
  // The first TypeScript file loads the type stripper of Node, which is slow.
  if (typescript === "ts") stripTypes("");
  const unit = readUnit();
  if (unit === null) return;
  endWithCompanion();
  let idle = null;
  let done = false;
  process.on("beforeExit", () => {
    if (!done) idle ??= setTimeout(() => exit(EXIT_STUCK), IDLE_END_MS);
  });
  for (const [index, file] of unit.files.entries()) {
    // oxlint-disable-next-line no-await-in-loop -- the files of a unit run in order
    const failed = await runFile(unit, file, index, child);
    clearTimeout(idle);
    idle = null;
    // Node emits `beforeExit` again only after another turn of the event
    // loop. Without that turn, the process can exit before the next file ends.
    setImmediate(() => {});
    if (failed && unit.bail) break;
  }
  done = true;
  send({ type: "unit:done" });
};

main();
