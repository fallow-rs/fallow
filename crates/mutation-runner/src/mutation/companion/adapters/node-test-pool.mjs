// Generated from tools/mutation-runner/src/adapters/node-test-pool.mjs. Do not edit.
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

import { parseVersion } from "./common.mjs";

const UNIT_ENTRY = fileURLToPath(new URL("./node-test-unit.mjs", import.meta.url));
/** Stdin, stdout and stderr as in a test file process, then the unit pipe and the event pipe. */
const UNIT_STDIO = ["pipe", "pipe", "pipe", "pipe", "pipe"];
const UNIT_FD = 3;
const EVENT_FD = 4;
const STOP_SIGNALS = ["SIGTERM", "SIGINT", "SIGHUP"];

/**
 * The first Node release of each major version whose in-process `run()` works
 * for a unit. An earlier release ignores the name patterns of an in-process
 * run, or it hides an error at the load of a file that already has a test.
 */
const MIN_UNIT_NODE = new Map([
  [24, 23],
  [26, 12],
]);

const REQUIRE_HOOK = /(?:^|\s)["']?(?:--require|-r)(?:[=\s"']|$)/u;
const LOADER_FLAG = /(?:^|\s)["']?(?:--import|--loader|--experimental-loader)(?:[=\s"']|$)/u;

/**
 * The reason why no test file of the project can run in a unit, or null.
 * `flags` are the Node flags of the test processes, and `nodeOptions` is
 * their NODE_OPTIONS.
 *
 * A module of a require hook or of a loader flag loads when the process
 * starts. In a spare child that is before the mutant is known, so a source
 * file that this module loads would run without the mutant.
 */
export const unitRefusal = (version, flags, nodeOptions) => {
  const parsed = parseVersion(version);
  const minor = parsed === null ? undefined : MIN_UNIT_NODE.get(parsed[0]);
  if (minor === undefined || parsed[1] < minor) return "unsupported-node";
  const texts = [...flags, nodeOptions];
  if (texts.some((text) => REQUIRE_HOOK.test(text))) return "require-hook";
  if (texts.some((text) => LOADER_FLAG.test(text))) return "loader-flag";
  return null;
};

/**
 * The longest dry run of a file that can join a unit. A unit saves the start
 * of one process, which is a small part of the time of a slower file.
 */
const MAX_UNIT_FILE_MS = 1000;
/** About the time of one process start, which a unit saves for each file. */
const PROCESS_START_MS = 50;
/** The time of a mode check on top of twice the dry-run time of its file. */
const MODE_CHECK_MARGIN_MS = 2000;
/**
 * The fewest files of a joint mode check. The check and the unit after it
 * start two processes, so with fewer files the cold runs are not slower.
 */
const MIN_JOINT_FILES = 3;
/** The longest dry-run time of the files of one joint mode check. */
const MAX_JOINT_MS = 5000;
/** The time of a joint mode check on top of the dry-run time of its files. */
const JOINT_CHECK_MARGIN_MS = 1000;

/** Each test of a file run with its status and hits. */
const testFacts = (result) =>
  JSON.stringify([
    result.tests.map((test) => [test.testId, test.status, [...test.hits].toSorted()]),
    result.shared,
  ]);

/** The hits and the loaded source files of a file run outside each test. */
const loadFacts = (result) =>
  JSON.stringify([[...result.staticHits].toSorted(), [...result.loaded].toSorted()]);

const hasFailure = (result) =>
  result.errors.length > 0 ||
  result.timedOut ||
  result.signalled ||
  result.tests.some((test) => test.status === "fail");

/**
 * Keeps the state of each test file for the units. The states are:
 *
 * - `cold`: the file runs in a process of its own;
 * - `unit`: a mode check passed, so the file can join a unit;
 * - `refused`: the file never joins a unit. The reason is a value of
 *   `unitRefusal`, `mode-check-mismatch`, or `child-fault` when the child did
 *   not finish the check.
 *
 * A mode check runs files in a unit child with no mutant, and it compares the
 * result with the dry run. There are two checks:
 *
 * - A joint check runs the remaining files of a mutant in one child. It
 *   compares the tests only, because a source module that an earlier file
 *   loaded does not load again. A file that does not pass stays `cold`.
 * - A check alone runs one file, and only this check can refuse a file. It
 *   costs about one run of the file, so it waits until the cold runs of the
 *   file spent that time on process starts.
 *
 * `runCheck(names, timeoutMs)` runs the files and gives `completed` and the
 * results of the files that started, in order.
 */
export const createUnitFiles = ({ refusal, runCheck }) => {
  const files = new Map();

  const canCheck = (entry) => entry.passed && entry.durationMs <= MAX_UNIT_FILE_MS;

  const isDue = (entry) =>
    entry.state !== "refused" &&
    !entry.checkedAlone &&
    canCheck(entry) &&
    entry.coldRuns * PROCESS_START_MS >= entry.durationMs;

  const refuse = (entry, reason) => {
    entry.state = "refused";
    entry.reason = reason;
  };

  const checkAlone = async (file, entry) => {
    const limit = entry.durationMs * 2 + MODE_CHECK_MARGIN_MS;
    const { completed, results } = await runCheck([file], limit);
    const [result] = results;
    if (!completed) refuse(entry, "child-fault");
    else if (
      hasFailure(result) ||
      testFacts(result) !== entry.testFacts ||
      loadFacts(result) !== entry.loadFacts
    ) {
      refuse(entry, "mode-check-mismatch");
    } else {
      entry.state = "unit";
      entry.checkedAlone = true;
    }
  };

  /** The files of `names` that a joint check can run. */
  const jointFiles = (names) => {
    let total = 0;
    return names.filter((file) => {
      const entry = files.get(file);
      if (entry.state !== "cold" || entry.checkedJointly || !canCheck(entry)) return false;
      if (total + entry.durationMs > MAX_JOINT_MS) return false;
      total += entry.durationMs;
      return true;
    });
  };

  return {
    /** Records the dry run of a file. A new dry run needs a new mode check. */
    record: (file, result) => {
      files.set(file, {
        state: "cold",
        reason: null,
        passed: !hasFailure(result),
        testFacts: testFacts(result),
        loadFacts: loadFacts(result),
        durationMs: result.durationMs ?? Number.POSITIVE_INFINITY,
        coldRuns: 0,
        checkedJointly: false,
        checkedAlone: false,
      });
      if (refusal !== null) refuse(files.get(file), refusal);
    },
    /** Runs the check alone of `file` when it is due. */
    checkDue: async (file) => {
      const entry = files.get(file);
      if (isDue(entry)) await checkAlone(file, entry);
    },
    /** Runs a joint check of the files of `names` that had none. */
    checkTogether: async (names) => {
      const joint = jointFiles(names);
      if (joint.length < MIN_JOINT_FILES) return;
      const entries = joint.map((file) => files.get(file));
      const total = entries.reduce((sum, entry) => sum + entry.durationMs, 0);
      const { completed, results } = await runCheck(joint, total + JOINT_CHECK_MARGIN_MS);
      // The last file that started is the one that a fault can come from. A
      // later file had no check.
      const passed = completed ? results : results.slice(0, -1);
      for (const index of results.keys()) entries[index].checkedJointly = true;
      for (const [index, result] of passed.entries()) {
        const entry = entries[index];
        if (!hasFailure(result) && testFacts(result) === entry.testFacts) entry.state = "unit";
      }
    },
    /** The state of a file: `cold`, `unit` or `refused(<reason>)`. */
    stateOf: (file) => {
      const { state, reason } = files.get(file);
      return state === "refused" ? `refused(${reason})` : state;
    },
    /**
     * True when a failed test of `file` at the start of a unit has the same
     * context as in a run of the file alone.
     */
    checkedAlone: (file) => files.get(file).checkedAlone,
    noteColdRun: (file) => {
      files.get(file).coldRuns += 1;
    },
  };
};

/** Calls `onLine` for each complete line of `stream`. */
const readLines = (stream, onLine) => {
  let rest = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    const lines = (rest + chunk).split("\n");
    rest = lines.pop();
    for (const line of lines) onLine(line);
  });
};

const parseEvent = (line) => {
  try {
    return JSON.parse(line);
  } catch {
    return null;
  }
};

/**
 * Creates the pool of the unit children of one companion. A child starts
 * before its unit is known, so its Node start and the load of the runtime
 * overlap with the unit before it. The pool keeps one spare child for each
 * running unit, and at least one after the first unit.
 *
 * `run(unit, onEvent, timeoutMs)` gives a unit to a child and calls
 * `onEvent(event)` for each event. `onEvent` returns true to stop the child.
 * The result is `{ completed, stopped }`: `completed` is true when the child
 * ran each file and then exited with code 0.
 *
 * The pool kills each child when it closes, when the companion exits, and when
 * a signal stops the companion. The unit pipe stays open until the child exits.
 * After a SIGKILL of the companion alone, the pipe closes and each child ends
 * itself. A child whose test code blocks the event loop cannot see that. The
 * scheduler ends it, because it kills the process group of the companion.
 */
export const createUnitPool = ({ execArgv, overlayPath, typescript, cwd, env }) => {
  const children = new Set();
  const spares = [];
  let running = 0;
  let closed = false;

  const killAll = () => {
    for (const { process: child } of children) child.kill("SIGKILL");
  };

  const start = () => {
    const child = spawn(
      process.execPath,
      [...execArgv, UNIT_ENTRY, overlayPath, typescript ? "ts" : "js"],
      { cwd, env, stdio: UNIT_STDIO },
    );
    // A child that ends early closes its pipes. The exit gives the result.
    for (const stream of child.stdio) stream.on("error", () => {});
    child.stdout.resume();
    child.stderr.resume();
    const entry = { process: child, exited: null, eventsEnded: null };
    entry.eventsEnded = new Promise((resolve) => {
      child.stdio[EVENT_FD].on("close", resolve);
    });
    entry.exited = new Promise((resolve) => {
      const end = (code) => {
        children.delete(entry);
        const index = spares.indexOf(entry);
        if (index !== -1) spares.splice(index, 1);
        resolve(code);
      };
      child.on("exit", (code) => end(code));
      child.on("error", () => {
        if (child.pid === undefined) end(null);
      });
    });
    children.add(entry);
    return entry;
  };

  const fillSpares = () => {
    if (closed) return;
    while (spares.length < Math.max(1, running)) spares.push(start());
  };

  const run = async (unit, onEvent, timeoutMs = null) => {
    const entry = spares.shift() ?? start();
    const child = entry.process;
    running += 1;
    let done = false;
    let stopped = false;
    let broken = false;
    const stop = () => {
      stopped = true;
      child.kill("SIGKILL");
    };
    readLines(child.stdio[EVENT_FD], (line) => {
      if (stopped) return;
      const event = parseEvent(line);
      if (event === null) broken = true;
      else if (event.type === "unit:done") done = true;
      else if (onEvent(event) === true) stop();
    });
    const timer = timeoutMs === null ? null : setTimeout(stop, timeoutMs);
    child.stdio[UNIT_FD].write(`${JSON.stringify(unit)}\n`);
    fillSpares();
    try {
      const code = await entry.exited;
      if (!stopped) await entry.eventsEnded;
      return { completed: done && !broken && !stopped && code === 0, stopped };
    } finally {
      clearTimeout(timer);
      running -= 1;
    }
  };

  const onSignal = (signal) => {
    killAll();
    removeListeners();
    process.kill(process.pid, signal);
  };

  const removeListeners = () => {
    process.off("exit", killAll);
    for (const signal of STOP_SIGNALS) process.off(signal, onSignal);
  };

  process.on("exit", killAll);
  for (const signal of STOP_SIGNALS) process.on(signal, onSignal);

  return {
    run,
    close: async () => {
      closed = true;
      const exits = [...children].map((entry) => entry.exited);
      killAll();
      await Promise.all(exits);
      removeListeners();
    },
  };
};
