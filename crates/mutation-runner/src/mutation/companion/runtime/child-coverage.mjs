// Generated from tools/mutation-runner/src/runtime/child-coverage.mjs. Do not edit.
import { ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import workerThreads from "node:worker_threads";

import { childHitsPath, fileChildHitsPath } from "./child.mjs";

/**
 * The coverage of the Node processes that a test file starts.
 *
 * A Node child of a test file loads the subprocess preload. In a dry run, the
 * preload URL carries a token: the token of the running test, or the file
 * token of the test process outside each test (for example in a `before`
 * hook). At exit, the child writes its hits and its loaded paths to one file
 * in the child-hits directory, with the token as the name prefix. After a
 * test, the test process takes the files of the test token and adds them to
 * the hits of the test. The files of the file token, and the files that a
 * child writes after the end of its test, belong to the test file as hits
 * outside each test. Without this step, a test that asserts only on the
 * output of a child has no hits, and the API never selects it for a mutant.
 *
 * A child that a signal ends writes no hits file. At start, each child with a
 * token writes a run marker, and it removes the marker only after its hits
 * file is complete. A marker that stays after the test file shows lost hits,
 * so the record of the test file is not complete.
 */

const TOKEN = /^[0-9a-f-]{36}$/u;
const FILE_SUFFIX = ".json";
const RUN_SUFFIX = ".run";

/**
 * Writes the hits of this child process when it exits. `collect()` gives
 * `{ hits, loaded }`. A child with no hit and no loaded path writes no file.
 * The file is written under a temporary name and then renamed, so the test
 * process never reads a part of a file. The run marker goes after the file.
 * `onEnd(report)` registers the write at the end of the process; the default
 * is the `exit` event.
 */
export const reportChildHitsAtExit = (
  overlayPath,
  token,
  collect,
  onEnd = (report) => process.on("exit", report),
) => {
  if (overlayPath === null || token === null || !TOKEN.test(token)) return;
  const workers = trackWorkerThreads();
  const dir = childHitsPath(overlayPath);
  const path = join(dir, `${token}.${randomUUID()}`);
  try {
    mkdirSync(dir, { recursive: true });
    writeFileSync(`${path}${RUN_SUFFIX}`, "");
  } catch {
    // Without a marker, a lost hits file does not show.
  }
  onEnd(() => {
    const workerLost = workers.finish();
    try {
      const { hits, loaded } = collect();
      if (hits.length > 0 || loaded.length > 0) {
        writeFileSync(`${path}.tmp`, JSON.stringify({ hits, loaded }));
        renameSync(`${path}.tmp`, `${path}${FILE_SUFFIX}`);
      }
      // Leave the run marker when this child started a worker thread, so the
      // parent marks the test file record incomplete.
      if (!workerLost) rmSync(`${path}${RUN_SUFFIX}`, { force: true });
    } catch {
      // A hit that cannot be written is lost, and the marker stays.
    }
  });
};

const readChildFile = (path) => {
  try {
    const { hits, loaded } = JSON.parse(readFileSync(path, "utf8"));
    return {
      hits: Array.isArray(hits) ? hits.filter((id) => typeof id === "string") : [],
      loaded: Array.isArray(loaded) ? loaded.filter((source) => typeof source === "string") : [],
    };
  } catch {
    return { hits: [], loaded: [] };
  } finally {
    rmSync(path, { force: true });
  }
};

const listFiles = (dir, token, suffix) => {
  try {
    return readdirSync(dir).filter((name) => name.startsWith(`${token}.`) && name.endsWith(suffix));
  } catch {
    return [];
  }
};

const readReports = (dir, token) =>
  listFiles(dir, token, FILE_SUFFIX).map((name) => readChildFile(join(dir, name)));

const joinReports = (reports) => ({
  hits: [...new Set(reports.flatMap((report) => report.hits))],
  loaded: [...new Set(reports.flatMap((report) => report.loaded))],
});

/**
 * Takes the reports of the tokens in `tokens` and their run markers. Gives `{ hits, loaded, lost }`.
 * `lost` is true when a child of a token left its run marker: a signal ended
 * it, or it still runs.
 */
const takeReports = (dir, tokens) => {
  // The markers come first. A child writes its report before it removes its
  // marker, so a child that exits between the two reads still shows as lost.
  let lost = false;
  for (const token of tokens) {
    for (const name of listFiles(dir, token, RUN_SUFFIX)) {
      lost = true;
      rmSync(join(dir, name), { force: true });
    }
  }
  const reports = [...tokens].flatMap((token) => readReports(dir, token));
  return { ...joinReports(reports), lost };
};

const isNode = (file) =>
  typeof file === "string" &&
  (file === process.execPath || /^node(?:\.exe)?$/iu.test(basename(file)));

const SPAWN_HOOK = Symbol.for("fallow.mutation.childSpawnHook");
const WORKER_HOOK = Symbol.for("fallow.mutation.workerThreadHook");

/**
 * Calls each listener of the set when this process starts a Node child. The
 * wrapper of `ChildProcess.prototype.spawn` is installed once per process: a
 * worker that runs more than one test file creates a coverage for each file.
 */
const spawnListeners = () => {
  const installed = globalThis[SPAWN_HOOK];
  if (installed instanceof Set) return installed;
  const listeners = new Set();
  Object.defineProperty(globalThis, SPAWN_HOOK, { value: listeners, configurable: true });
  const original = ChildProcess.prototype.spawn;
  ChildProcess.prototype.spawn = function (options) {
    const result = original.call(this, options);
    if (this.pid !== undefined && isNode(this.spawnfile)) {
      for (const listener of listeners) listener(this);
    }
    return result;
  };
  return listeners;
};

const WORKER_THREAD_ID_GETTER = Object.getOwnPropertyDescriptor(
  workerThreads.Worker?.prototype ?? {},
  "threadId",
)?.get;

/**
 * True when a `worker_threads` `Worker` instance actually started a thread
 * (instead of throwing synchronously during constructor validation). Calls the
 * built-in `Worker.prototype.threadId` getter directly so a subclass override
 * of `threadId` cannot hide a running worker.
 */
const workerThreadStarted = (worker) => {
  try {
    const id =
      typeof WORKER_THREAD_ID_GETTER === "function"
        ? WORKER_THREAD_ID_GETTER.call(worker)
        : worker.threadId;
    return typeof id === "number";
  } catch {
    return false;
  }
};

/**
 * Calls each listener of the set when this process constructs a
 * `worker_threads` `Worker`. Proxying the super-constructor of `Worker`
 * intercepts pre-captured CJS references, live ESM bindings, Bun named
 * imports, and subclasses. Node does not pass `NODE_OPTIONS` preloads to
 * worker threads, so a worker thread executes unprobed modules and its test
 * file must not keep an incomplete reach record.
 */
const workerListeners = () => {
  const installed = globalThis[WORKER_HOOK];
  if (installed instanceof Set) return installed;
  const listeners = new Set();
  Object.defineProperty(globalThis, WORKER_HOOK, { value: listeners, configurable: true });
  const WorkerClass = workerThreads.Worker;
  const superCtor = typeof WorkerClass === "function" ? Object.getPrototypeOf(WorkerClass) : null;
  if (typeof superCtor === "function") {
    Object.setPrototypeOf(
      WorkerClass,
      new Proxy(superCtor, {
        construct(target, args, newTarget) {
          const instance = Reflect.construct(target, args, newTarget);
          for (const listener of listeners) listener(instance);
          return instance;
        },
      }),
    );
  }
  return listeners;
};

/**
 * Tracks `worker_threads` `Worker` instances started until `finish()`.
 * `lost()` is true only when at least one constructed worker started a thread.
 */
export const trackWorkerThreads = () => {
  const candidates = [];
  const workers = workerListeners();
  const listener = (instance) => {
    candidates.push(instance);
  };
  workers.add(listener);
  const lost = () => candidates.some(workerThreadStarted);
  return {
    lost,
    finish: () => {
      workers.delete(listener);
      const started = lost();
      candidates.length = 0;
      return started;
    },
  };
};

/**
 * Tracks the Node children that this process starts until `stop()`. A child
 * that a test starts with `unref()` just before the end of its file can still
 * be in start when the test process takes the reports, so it has no run
 * marker yet. `lost()` is true when such a child still runs, when a signal
 * ended a child, or when the file started a `worker_threads` `Worker`. Sync
 * starts (`execFileSync`, `spawnSync`) end before they return, so the run
 * marker covers them.
 */
const trackNodeChildren = () => {
  let running = 0;
  let signalled = false;
  const listeners = spawnListeners();
  const listener = (child) => {
    running += 1;
    child.once("exit", (_code, signal) => {
      running -= 1;
      signalled ||= signal !== null;
    });
  };
  listeners.add(listener);
  const workers = trackWorkerThreads();
  let workerLost = false;
  return {
    lost: () => running > 0 || signalled || workerLost || workers.lost(),
    stop: () => {
      listeners.delete(listener);
      workerLost ||= workers.finish();
    },
    /** Tracks a child that the runtime starts outside `node:child_process`. */
    watch: (exited, signal) => {
      running += 1;
      exited
        .catch(() => null)
        .finally(() => {
          running -= 1;
          signalled ||= signal() !== null;
        });
    },
  };
};

/**
 * Creates the test-process side of the child coverage. `startTest()` gives
 * the token for the Node children of the test. Tests that run at the same
 * time share one token, as they share the hits of the test process.
 * `finishTest()` gives the hits and the loaded paths that the children of
 * the token wrote so far. The reports of a token stay in memory until the
 * last test of the token finishes, so each concurrent test gets the reports
 * that an earlier test of the same token already read. `childToken()` gives
 * the token for a child that starts now: the token of the running tests, or
 * the file token outside each test. `finishFile()` takes the reports of the
 * file token and the late reports of each test token (see `takeReports`).
 * `watchChild(exited, signal)` tracks a child that the runtime starts outside
 * `node:child_process`, such as `Bun.spawn`: `exited` settles at its exit,
 * and `signal()` then gives the signal that ended it, or null.
 */
export const createChildCoverage = (overlayPath) => {
  const dir = childHitsPath(overlayPath);
  const children = trackNodeChildren();
  const fileToken = randomUUID();
  const tokens = new Set([fileToken]);
  let running = 0;
  let token = null;
  let reports = [];
  return {
    startTest: () => {
      if (running === 0) {
        token = randomUUID();
        tokens.add(token);
        reports = [];
      }
      running += 1;
      return token;
    },
    finishTest: () => {
      running = Math.max(0, running - 1);
      if (token !== null) reports.push(...readReports(dir, token));
      return {
        hits: reports.flatMap((report) => report.hits),
        loaded: reports.flatMap((report) => report.loaded),
      };
    },
    childToken: () => (running > 0 ? token : fileToken),
    watchChild: children.watch,
    finishFile: () => {
      children.stop();
      const taken = takeReports(dir, tokens);
      return { ...taken, lost: taken.lost || children.lost() };
    },
  };
};

/**
 * Gives the child coverage of a dry run to the test hooks of one test file
 * process. `share(token)` gives the token to the children that start next:
 * the token of the running test, or the file token outside each test. At
 * the end of the file, after the `after` hooks, the process writes the
 * reports of the file token and the late reports of its test tokens to one
 * file, and the adapter reads it. `onFileEnd(finish)` registers that step;
 * the default is the `exit` event, which `bun test` does not emit. The paths
 * that a child loads join `loaded`.
 */
export const createChildHooks = (
  overlayPath,
  loaded,
  share,
  onFileEnd = (finish) => process.on("exit", finish),
) => {
  const coverage = createChildCoverage(overlayPath);
  const shareToken = () => share(coverage.childToken());
  shareToken();
  onFileEnd(() => {
    const children = coverage.finishFile();
    if (children.hits.length === 0 && children.loaded.length === 0 && !children.lost) return;
    try {
      writeFileSync(fileChildHitsPath(overlayPath), JSON.stringify(children));
    } catch {
      // The exit code of the test file stays as it is.
    }
  });
  return {
    watchChild: coverage.watchChild,
    startTest: () => {
      coverage.startTest();
      shareToken();
    },
    finishTest: () => {
      const children = coverage.finishTest();
      shareToken();
      for (const source of children.loaded) loaded.add(source);
      return children.hits;
    },
  };
};
