// Generated from tools/mutation-runner/src/adapters/node-test.mjs. Do not edit.
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { run as runNodeTests } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

import { CompanionError } from "../protocol.mjs";
import { CHILD_ENV, HITS_DIAGNOSTIC, overlayErrorsPath } from "../runtime/child.mjs";
import { LOOP_TIMEOUT_NAME, WALL_LOOP_TIMEOUT_NAME } from "../runtime/global.mjs";
import { SIDES } from "../runtime/replay.mjs";
import { subprocessPreloadFlag } from "../runtime/subprocess-options.mjs";
import {
  childProcessAdapter,
  collectFileResult,
  createWorkDir,
  initTestFiles,
  namePatternSource,
  spawnWithStderrTail,
  withTestIds,
} from "./child-process.mjs";
import {
  addRecords,
  buildOverlay,
  errorMessage,
  hasRun,
  isSupportedVersion,
  replayEntry,
  unsupportedVersion,
  validateInit,
  validateReplay,
} from "./common.mjs";
import { createUnitFiles, createUnitPool, unitRefusal } from "./node-test-pool.mjs";

const RUNNER_NAME = "node-test";
const PRELOAD = fileURLToPath(new URL("../runtime/node-test-preload.mjs", import.meta.url));
const SUBPROCESS_PRELOAD = new URL("../runtime/node-subprocess-preload.mjs", import.meta.url);
const REPLAY_FILE = fileURLToPath(new URL("../runtime/node-replay.mjs", import.meta.url));
// The time of the process start and the module loads of one replay call, on
// top of its call timeout. A call that blocks its process past it is killed.
const REPLAY_PROCESS_MARGIN_MS = 5000;
const STDERR_TAIL_BYTES = 4096;

/**
 * The NODE_OPTIONS of a replay process: the subprocess preload with the
 * overlay and the active mutant of the side. A Node process that the call
 * starts inherits the value, so it loads the same side.
 */
const replayNodeOptions = (overlayPath, active) => {
  const current = process.env.NODE_OPTIONS ?? "";
  const params = { overlay: overlayPath, active };
  return [current, subprocessPreloadFlag(SUBPROCESS_PRELOAD.href, params, current)]
    .filter(Boolean)
    .join(" ");
};

/** The record of a replay process that ended with no result. */
const exitRecord = (code, signal, stderr) => ({
  outcome: "threw",
  value: { $replay: "exit", code, signal },
  text: `the process ended (${code ?? signal}) with no result${stderr ? `: ${stderr.trim().split("\n").at(-1)}` : ""}`,
});

/** The call record in the result file, or null when it is missing or partial. */
const readRecord = (resultPath) => {
  try {
    return JSON.parse(readFileSync(resultPath, "utf8"));
  } catch {
    return null;
  }
};

/**
 * Runs one replay call of `side` in a new Node process with the Node flags
 * of the project, and gives its call record. The call ends when the replay
 * process exits, not when each holder of its stderr pipe closes it.
 *
 * The replay process stays in the process tree of the companion, so the API
 * ends it with the companion. A process that a call starts and that
 * outlives the call runs until the replay request ends, because the API
 * stops the companion after each replay request.
 */
const replayCall = ({ root, execArgv, overlayPath, request, requestPath, resultPath, side }) =>
  new Promise((resolveCall) => {
    const active = side === "mutant" ? request.mutant_id : null;
    const { child, stderr } = spawnWithStderrTail(
      process.execPath,
      [...execArgv, REPLAY_FILE, requestPath, side, resultPath],
      {
        cwd: root,
        env: { ...process.env, NODE_OPTIONS: replayNodeOptions(overlayPath, active) },
        tailBytes: STDERR_TAIL_BYTES,
      },
    );
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGKILL");
    }, request.call_timeout_ms + REPLAY_PROCESS_MARGIN_MS);
    child.on("exit", (code, signal) => {
      clearTimeout(timer);
      const record = readRecord(resultPath);
      if (record !== null) resolveCall(record);
      else if (timedOut) resolveCall({ outcome: "timed_out", value: null, text: "timed out" });
      else resolveCall(exitRecord(code, signal, stderr()));
    });
  });

/**
 * The default test file patterns of `node --test`, with the TypeScript
 * extensions that Node strips.
 */
const TEST_FILE_PATTERNS = [
  "**/*.test.{cjs,mjs,js,cts,mts,ts}",
  "**/*-test.{cjs,mjs,js,cts,mts,ts}",
  "**/*_test.{cjs,mjs,js,cts,mts,ts}",
  "**/test-*.{cjs,mjs,js,cts,mts,ts}",
  "**/test.{cjs,mjs,js,cts,mts,ts}",
  "**/test/**/*.{cjs,mjs,js,cts,mts,ts}",
];

/** The failure type of a suite with a failed test. It is not a failure outside a test. */
const SUBTEST_FAILURE = "subtestsFailed";
const TIMEOUT_FAILURE = "testTimeoutFailure";
const STDERR_TAIL_LINES = 8;
const MAX_STDERR_CHUNKS = STDERR_TAIL_LINES * 4;

/** Reads the Node version, or throws when the companion does not run on Node. */
const nodeVersion = () => {
  if (process.versions.bun !== undefined) {
    throw new CompanionError(
      "runner-not-found",
      "the node-test runner needs the Node.js runtime; the companion runs on Bun",
    );
  }
  const version = process.versions.node;
  if (!isSupportedVersion(RUNNER_NAME, version)) {
    throw unsupportedVersion(RUNNER_NAME, `node:test of Node.js ${version}`);
  }
  return version;
};

const orNull = (value) => value ?? null;

const detailsOf = (data) => data.details ?? {};

const errorOf = (data) => detailsOf(data).error ?? {};

const isAssertion = (cause) => cause?.code === "ERR_ASSERTION" || cause?.name === "AssertionError";

const isNodeTimeout = (error) => error.failureType === TIMEOUT_FAILURE;

const errorName = (error) => (error.cause ?? error)?.name;

const isLoopTimeout = (error) => {
  const name = errorName(error);
  return name === LOOP_TIMEOUT_NAME || name === WALL_LOOP_TIMEOUT_NAME;
};

// Only the thread CPU clock makes a loop timeout final. Host load can use wall
// time, so a wall-clock loop timeout gets the normal retry.
const isCpuLoopTimeout = (error) => errorName(error) === LOOP_TIMEOUT_NAME;

const isSignal = (error) => typeof error.signal === "string" && error.signal.length > 0;

const failureKind = (error) => {
  if (isNodeTimeout(error) || isLoopTimeout(error)) return "timeout";
  return isAssertion(error.cause) ? "assertion" : "error";
};

const isFlagSet = (value) => value !== undefined && value !== false;

const resultStatus = (type, data) => {
  if (isFlagSet(data.skip)) return "skip";
  if (isFlagSet(data.todo)) return "todo";
  return type === "test:pass" ? "pass" : "fail";
};

/**
 * True for the result of a test file process: Node reports a file that
 * fails outside a test (for example a module that throws when it loads) as a
 * test with the file path as its name.
 */
const isFileResult = (data) => data.nesting === 0 && data.name === data.file;

const isSuite = (data) => detailsOf(data).type === "suite";

/** True for a suite that fails outside its tests, for example in a `before` hook. */
const isSuiteError = (type, data) =>
  type === "test:fail" && isSuite(data) && errorOf(data).failureType !== SUBTEST_FAILURE;

/**
 * The first line of an uncaught error that Node writes to stderr, for
 * example `SyntaxError [ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX]: TypeScript enum
 * is not supported in strip-only mode`.
 */
const ERROR_LINE = /^\w*(?:Error|Exception)(?: \[\w+\])?: /u;

const stderrLines = (stderr) => stderr.join("").trim().split("\n");

/**
 * Gives the error line and the last lines of the stderr of a file process.
 * The error line is the last match, because a test file or a preload can
 * print an unrelated error line before the error that stops the process.
 */
const stderrDetail = (stderr) => {
  const lines = stderrLines(stderr);
  const errorLine = lines.findLast((line) => ERROR_LINE.test(line));
  const tail = lines
    .slice(-STDERR_TAIL_LINES)
    .filter((line) => line !== errorLine)
    .join("\n");
  return { errorLine, tail };
};

const causeText = (error) => errorMessage(error.cause ?? error.message ?? "failed");

const joinDetail = (head, tail) => (tail.length === 0 ? head : `${head}: ${tail}`);

/** Gives the message of a test file process that ended from a signal. */
const signalMessage = (data, stderr) => {
  const { errorLine, tail } = stderrDetail(stderr);
  const detail =
    errorLine === undefined ? tail : tail.length === 0 ? errorLine : `${errorLine}\n${tail}`;
  return joinDetail(`node:test ended on signal ${errorOf(data).signal}`, detail);
};

/**
 * Gives the message of a failure outside a test. A file process that fails
 * has only a generic error, so the message adds its stderr. When the stderr
 * has an error line, the message starts with that line, and the last lines
 * of the stderr follow.
 */
const failureMessage = (data, stderr) => {
  const message = causeText(errorOf(data));
  if (!isFileResult(data)) return message;
  const { errorLine, tail } = stderrDetail(stderr);
  if (errorLine === undefined) return joinDetail(message, tail);
  return tail.length === 0 ? errorLine : `${errorLine}\n${tail}`;
};

/** The Node flags whose value is a module specifier or a module path. */
const URL_FLAGS = new Set(["--import", "--experimental-loader", "--loader"]);
const PATH_FLAGS = new Set(["--require", "-r"]);

const isRelativePath = (value) => /^\.\.?(?:[\\/]|$)/u.test(value);

/**
 * Resolves a relative module value of `--import`, `--require` or a loader
 * flag against the project root. `--import` and a loader take a URL, and
 * `--require` takes a path. Another value does not change.
 */
const resolveNodeArg = (root, flag, value) => {
  if (!isRelativePath(value)) return value;
  const path = resolve(root, value);
  if (URL_FLAGS.has(flag)) return pathToFileURL(path).href;
  return PATH_FLAGS.has(flag) ? path : value;
};

/**
 * Gives the Node flags of the test script for each test process. Each flag
 * with a value is a separate entry, followed by its value.
 */
const nodeArgs = (root, args = []) =>
  args.map((arg, index) => (index === 0 ? arg : resolveNodeArg(root, args[index - 1], arg)));

const testFailureKind = (status, data) => (status === "fail" ? failureKind(errorOf(data)) : null);

const testLoopTimeout = (status, data) => status === "fail" && isCpuLoopTimeout(errorOf(data));

/** The error that failed a test: the cause of the test failure. */
const testError = (status, data) => {
  if (status !== "fail") return null;
  const error = errorOf(data);
  return error.cause ?? error;
};

/** Builds the entry of one test result. `names` holds the names of its suites. */
const testEntry = (names, type, data) => {
  const status = resultStatus(type, data);
  return {
    parts: [...names.slice(0, data.nesting), data.name],
    line: orNull(data.line),
    column: orNull(data.column),
    durationMs: orNull(detailsOf(data).duration_ms),
    status,
    failureKind: testFailureKind(status, data),
    loopTimeout: testLoopTimeout(status, data),
    error: testError(status, data),
    hits: [],
    parents: [],
  };
};

const fileResultKind = (data) => {
  const error = errorOf(data);
  if (isNodeTimeout(error)) return "fileTimeout";
  if (isSignal(error)) return "fileSignal";
  return "outside";
};

const otherResultKind = (type, data) => {
  if (isSuiteError(type, data)) return "outside";
  return isSuite(data) ? "suite" : "test";
};

/** Sorts a result event: a file timeout, a signal exit, a failure outside a test, a suite, or a test. */
const resultKind = (type, data) =>
  isFileResult(data) ? fileResultKind(data) : otherResultKind(type, data);

const classifyHostError = (error) => (isSignal(error) ? "host" : "unhandled");

const recordFileSignal = (state, data) => {
  if (state.signalled) return;
  const error = errorOf(data);
  if (!isFileResult(data) || isNodeTimeout(error) || !isSignal(error)) return;
  state.signalled = true;
  state.errors.unshift({
    origin: classifyHostError(error),
    message: signalMessage(data, state.stderr),
    file: state.file,
  });
};

const RESULT_ACTIONS = {
  fileTimeout: (state) => {
    state.timedOut = true;
  },
  fileSignal: (state, type, data) => {
    if (type === "test:fail") recordFileSignal(state, data);
  },
  outside: (state, type, data) => {
    if (type === "test:fail") {
      state.errors.push({
        origin: classifyHostError(errorOf(data)),
        message: failureMessage(data, state.stderr),
        file: state.file,
      });
    }
  },
  suite: () => {},
  test: (state, type, data) => {
    state.last = testEntry(state.names, type, data);
    state.tests.push(state.last);
  },
};

/**
 * Notes the result that just came. Node gives the results inside a test or a
 * suite before its own result, so the results at the end of the list with a
 * deeper nesting are inside this one. Only a test is a parent test: the body of
 * a suite always runs, and a name pattern that selects a suite selects each
 * test in it.
 */
const noteNesting = (state, kind, data) => {
  const { nesting } = data;
  for (let index = state.nested.length - 1; index >= 0; index -= 1) {
    if (state.nested[index].nesting <= nesting) break;
    if (kind === "test") state.nested[index].test?.parents.unshift(state.last.parts);
  }
  if (nesting === 0) state.nested.length = 0;
  else state.nested.push({ nesting, test: state.last });
};

const recordResult = (state, type, data) => {
  state.last = null;
  const kind = resultKind(type, data);
  RESULT_ACTIONS[kind](state, type, data);
  noteNesting(state, kind, data);
};

const isHitsDiagnostic = (message) =>
  typeof message === "string" && message.startsWith(HITS_DIAGNOSTIC);

const isSameLocation = (test, data) =>
  test !== null && test.line === data.line && test.column === data.column;

const addAll = (target, values) => {
  for (const value of values) target.add(value);
};

const attachHits = (state, hits, joined) => {
  if (joined) state.last.hits = hits;
  else state.tests.at(-1)?.hits.push(...hits);
};

// The diagnostic of the preload follows the result of its test, with the
// same line and column. Hits that cannot name their test are shared.
const recordDiagnostic = (state, data) => {
  if (!isHitsDiagnostic(data.message)) return;
  const payload = JSON.parse(data.message.slice(HITS_DIAGNOSTIC.length));
  addAll(state.loaded, payload.loaded);
  addAll(state.staticHits, payload.static_hits);
  addRecords(state.records, payload.args);
  const joined = isSameLocation(state.last, data);
  attachHits(state, payload.hits, joined);
  state.shared ||= !joined || payload.overlap;
};

const EVENT_HANDLERS = {
  "test:start": (state, data) => {
    state.names.length = data.nesting;
    state.names.push(data.name);
  },
  "test:pass": (state, data) => recordResult(state, "test:pass", data),
  "test:fail": (state, data) => recordResult(state, "test:fail", data),
  "test:complete": recordFileSignal,
  "test:diagnostic": recordDiagnostic,
  "test:stderr": (state, data) => {
    if (state.stderr.length < MAX_STDERR_CHUNKS) state.stderr.push(String(data.message));
  },
  "test:summary": (state, data) => {
    if (data.file !== undefined) state.durationMs = orNull(data.duration_ms);
  },
};

const handleEvent = (state, { type, data }) => EVENT_HANDLERS[type]?.(state, data);

const isResultEvent = (type) => type === "test:pass" || type === "test:fail";

/**
 * True when the last result is a failure of a test in `wanted`. The pattern of
 * a subtest also runs its parent test and the other subtests of that parent.
 * A failure of a test that the run did not request decides nothing, so the
 * requested tests after it must still run.
 */
const wantedTestFailed = (state, wanted) =>
  state.last?.status === "fail" && wanted.has(withTestIds(state.file, state.tests).at(-1).testId);

const hasFailed = (state, wanted) =>
  wantedTestFailed(state, wanted) || state.timedOut || state.signalled || state.errors.length > 0;

/** True when a failure ends the read: `stopAtFailure(state)` stopped the process. */
const shouldStop = (state, type, stopAtFailure) => isResultEvent(type) && stopAtFailure(state);

const newFileState = (file) => ({
  file,
  names: [],
  nested: [],
  tests: [],
  errors: [],
  loaded: new Set(),
  staticHits: new Set(),
  stderr: [],
  last: null,
  durationMs: null,
  shared: false,
  timedOut: false,
  signalled: false,
  records: new Map(),
});

const fileResultOf = ({
  last: _last,
  names: _names,
  nested: _nested,
  stderr: _stderr,
  ...state
}) => ({
  ...state,
  tests: withTestIds(state.file, state.tests),
});

/**
 * Reads the event stream of one test file process: each test in report
 * order with its name parts, status and hits, the errors outside a test,
 * the source files that the process loaded, and the file duration. After a
 * result, `stopAtFailure(state)` can end the read; it is true when it stopped
 * the process.
 */
const readFileEvents = async (stream, file, stopAtFailure) => {
  const state = newFileState(file);
  for await (const event of stream) {
    handleEvent(state, event);
    if (shouldStop(state, event.type, stopAtFailure)) break;
  }
  return fileResultOf(state);
};

const setActiveMutant = (mutantId) => {
  if (mutantId === null) delete process.env[CHILD_ENV.active];
  else process.env[CHILD_ENV.active] = mutantId;
};

const setLoopBudget = (loopBudgetMs) => {
  if (loopBudgetMs === null || loopBudgetMs === undefined) delete process.env[CHILD_ENV.loopBudget];
  else process.env[CHILD_ENV.loopBudget] = String(loopBudgetMs);
};

/** The `run()` options that only a mutant run sets. */
const runOptions = ({ timeoutMs, pattern }) => ({
  // Node 24 and later apply the timeout to each test. Node 22 applies it to
  // the whole test file process.
  ...(timeoutMs === undefined ? {} : { timeout: timeoutMs }),
  ...(pattern === undefined ? {} : { testNamePatterns: [new RegExp(pattern, "u")] }),
});

const TYPESCRIPT_FILE = /\.[cm]?ts$/u;

/** Joins each run of neighbor groups that satisfy `canJoin`, in the same order. */
const joinNeighbors = (groups, canJoin) => {
  const batches = [];
  let open = null;
  for (const group of groups) {
    if (!canJoin(group)) {
      open = null;
      batches.push([group]);
    } else if (open === null) {
      open = [group];
      batches.push(open);
    } else {
      open.push(group);
    }
  }
  return batches;
};

/**
 * True when only runs of each file alone can decide the unit: the child did
 * not finish, a file failed outside a test, a requested test failed after
 * another file ran, or a requested test has no result. An earlier file can leave state that
 * makes a later file fail. The first file runs before any other file loads,
 * so a failed test of that file has the same context as in a run alone. That
 * holds only when `trustsFirst` is true: a mode check ran the file alone.
 */
const unitNeedsIsolation = ({ completed, fault, states, entries, bail, trustsFirst }) => {
  if (fault || states.some((state) => state.errors.length > 0)) return true;
  const requested = new Set(entries.map((entry) => entry.testId));
  const failed = states.map((state) =>
    state.tests.some((test) => test.status === "fail" && requested.has(test.testId)),
  );
  if (failed.includes(true, trustsFirst ? 1 : 0)) return true;
  if (bail && failed[0] === true) return false;
  const ran = new Set(
    states.flatMap((state) =>
      state.tests.filter((test) => hasRun(test.status)).map((test) => test.testId),
    ),
  );
  return !completed || entries.some((entry) => !ran.has(entry.testId));
};

/**
 * Creates the node:test adapter for an `init` request. The companion runs on
 * Node. Each dry run starts one Node process for each test file through
 * `run()` of `node:test`, with a preload that serves the instrumented files
 * and records the hits of each test. A mutant run puts the covering files that
 * passed a mode check in one unit child (see `createUnitFiles`), and it starts
 * one process for each other file.
 *
 * The companion reads this export from the `import()` namespace that
 * `loadAdapter` returns. The `ignoreExports` entry of the Fallow config
 * keeps it out of the unused-export and duplicate-export findings.
 */
export const createAdapter = async (init) => {
  validateInit(init);
  const version = nodeVersion();
  const root = resolve(init.root);
  const overlay = buildOverlay(root, init.run_dir, init.path_map);
  const testFiles = initTestFiles(root, init, TEST_FILE_PATTERNS);
  const workDir = createWorkDir("fallow-mutation-node-", overlay);
  // The preload comes first, so a loader of the project wraps its hook.
  // `--require` loads the preload. An `--import` flag makes Node load each
  // test file through the ESM loader, and that loader skips a require hook
  // such as `@babel/register` for a test file with only ESM syntax.
  const execArgv = ["--require", PRELOAD, ...nodeArgs(root, init.options?.node_args)];
  // A companion that a node:test process starts inherits its test context.
  // The test processes of the adapter must report to this companion instead.
  delete process.env.NODE_TEST_CONTEXT;
  Object.assign(process.env, init.options?.env ?? {});

  // `run()` gives its test processes the environment of this process, so
  // the preload values are set for the time of one file. With `bail`, the
  // first failure stops the test process. That also ends a test that keeps
  // a timer after its timeout.
  const runFile = async (file, options) => {
    const errorsPath = overlayErrorsPath(workDir.overlayPath);
    writeFileSync(errorsPath, "");
    const controller = new AbortController();
    const stopAtFailure = (state) => {
      const stops = options.bail === true && hasFailed(state, options.wanted);
      if (stops) controller.abort();
      return stops;
    };
    process.env[CHILD_ENV.overlay] = workDir.overlayPath;
    if (options.recordArgs === true) process.env[CHILD_ENV.record] = "1";
    setActiveMutant(options.mutantId);
    setLoopBudget(options.loopBudgetMs);
    try {
      const stream = runNodeTests({
        files: [resolve(root, file)],
        cwd: root,
        isolation: "process",
        concurrency: 1,
        signal: controller.signal,
        execArgv,
        ...runOptions(options),
      });
      const result = await readFileEvents(stream, file, stopAtFailure);
      const incomplete = readFileSync(errorsPath, "utf8").trim();
      if (incomplete.length > 0) throw new CompanionError("overlay-incomplete", incomplete);
      return result;
    } finally {
      delete process.env[CHILD_ENV.overlay];
      delete process.env[CHILD_ENV.record];
      setActiveMutant(null);
      setLoopBudget(null);
    }
  };

  const projectArgs = nodeArgs(root, init.options?.node_args);
  let replays = 0;
  const replay = async (request) => {
    validateReplay(request);
    const entry = replayEntry(overlay, request.file);
    replays += 1;
    const requestPath = join(workDir.dir, `replay-${replays}.json`);
    writeFileSync(requestPath, JSON.stringify({ ...request, module_path: entry.path }));
    const started = performance.now();
    const calls = [];
    for (let index = 1; index <= request.calls; index += 1) {
      for (const side of SIDES) {
        const resultPath = join(workDir.dir, `replay-${replays}-${side}-${index}.json`);
        const record = await replayCall({
          root,
          execArgv: projectArgs,
          overlayPath: workDir.overlayPath,
          request,
          requestPath,
          resultPath,
          side,
        });
        calls.push({ side, index, ...record });
      }
    }
    return { calls, duration_ms: Math.round(performance.now() - started) };
  };

  const pool = createUnitPool({
    execArgv: projectArgs,
    overlayPath: workDir.overlayPath,
    typescript: [...testFiles, ...Object.keys(init.path_map)].some((path) =>
      TYPESCRIPT_FILE.test(path),
    ),
    cwd: root,
    // A test file process of `run()` has this value too.
    env: { ...process.env, NODE_TEST_CONTEXT: "child-v8" },
  });

  /** Runs `files` in one unit child, and gives the state of each file that started. */
  const runUnit = async (
    files,
    { mutantId, timeoutMs, loopBudgetMs, wanted, bail, collectHits },
    limit,
  ) => {
    const errorsPath = overlayErrorsPath(workDir.overlayPath);
    writeFileSync(errorsPath, "");
    const states = [];
    let fault = false;
    const onEvent = (event) => {
      if (event.type === "unit:file") {
        states.push(newFileState(files[event.index].file));
        return false;
      }
      const state = states.at(-1);
      if (event.type === "unit:fault" || state === undefined) fault = true;
      else handleEvent(state, event);
      return bail && (fault || (isResultEvent(event.type) && hasFailed(state, wanted)));
    };
    const unit = {
      active: mutantId,
      loopBudgetMs: loopBudgetMs ?? null,
      timeoutMs: timeoutMs ?? null,
      collectHits,
      files: files.map(({ file, pattern }) => ({ path: resolve(root, file), pattern })),
    };
    const { completed } = await pool.run(unit, onEvent, limit);
    fault ||= readFileSync(errorsPath, "utf8").trim().length > 0;
    return { completed, fault, states: states.map(fileResultOf) };
  };

  const unitFiles = createUnitFiles({
    refusal: unitRefusal(version, projectArgs, process.env.NODE_OPTIONS ?? ""),
    runCheck: async (names, limit) => {
      const check = async () => {
        const inputs = names.map((file) => ({ file, pattern: null }));
        const options = { mutantId: null, bail: false, collectHits: true };
        const { completed, fault, states } = await runUnit(inputs, options, limit);
        return { completed: completed && !fault && states.length === names.length, states };
      };
      if (names.length > 1) {
        const { completed, states } = await check();
        return { completed, results: states };
      }
      let completed = false;
      const { result } = await collectFileResult(workDir.overlayPath, async () => {
        const unit = await check();
        completed = unit.completed;
        return completed ? unit.states[0] : fileResultOf(newFileState(names[0]));
      });
      return { completed, results: [result] };
    },
  });

  const units = new WeakSet();
  const isUnit = (group) => unitFiles.stateOf(group.file) === "unit";
  const markUnit = (batch) => {
    if (isUnit(batch[0])) units.add(batch);
    return batch;
  };

  /**
   * Gives the batches of a run one by one. Most kills come from the first
   * file. So the files after the first batch get their mode check only when
   * the run goes on, and the first file starts a unit only when a failure in
   * the unit is a kill with no further run.
   */
  const planBatches = async function* (groups, { shareProcess }) {
    if (!shareProcess) {
      for (const group of groups) yield [group];
      return;
    }
    await unitFiles.checkDue(groups[0].file);
    const [first] = unitFiles.checkedAlone(groups[0].file)
      ? joinNeighbors(groups, isUnit).map(markUnit)
      : [[groups[0]]];
    yield first;
    const rest = groups.slice(first.length);
    if (rest.length === 0) return;
    await unitFiles.checkTogether(rest.map((group) => group.file));
    for (const group of rest) {
      // oxlint-disable-next-line no-await-in-loop -- one check runs at a time
      if (!isUnit(group)) await unitFiles.checkDue(group.file);
    }
    for (const batch of joinNeighbors(rest, isUnit)) yield markUnit(batch);
  };

  // A batch that is not a unit has one file. That is a file with no passed
  // mode check, or a file of a unit that runs again alone.
  const runBatch = async (batch, options) => {
    if (!units.has(batch)) {
      unitFiles.noteColdRun(batch[0].file);
      return runFile(batch[0].file, options);
    }
    const files = batch.map(({ file, entries }) => ({ file, pattern: namePatternSource(entries) }));
    const unit = await runUnit(files, { ...options, collectHits: false }, null);
    const entries = batch.flatMap((group) => group.entries);
    return {
      inProcess: true,
      // The runs of each file alone decide a unit with an error, so the
      // error of the unit itself never counts.
      needsIsolation: unitNeedsIsolation({
        ...unit,
        entries,
        bail: options.bail,
        trustsFirst: unitFiles.checkedAlone(batch[0].file),
      }),
      // The unit stops at its first failure, so its last file has that failure.
      suspect: unit.states.at(-1)?.file,
      tests: unit.states.flatMap((state) => state.tests),
      errors: [],
      timedOut: false,
      signalled: false,
    };
  };

  const adapter = childProcessAdapter({
    runnerName: RUNNER_NAME,
    init,
    version,
    testFiles,
    workDir,
    runFile,
    planBatches,
    runBatch,
    onDryRunFile: unitFiles.record,
    close: pool.close,
    records: true,
  });
  return {
    ...adapter,
    capabilities: { ...adapter.capabilities, replay: true, record: true },
    replay,
  };
};
