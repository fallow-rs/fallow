// Generated from tools/mutation-runner/src/runtime/bun-test-preload.mjs. Do not edit.
import { appendFileSync } from "node:fs";
import { basename } from "node:path";

import { plugin } from "bun";
import { afterAll, afterEach, beforeEach } from "bun:test";

import { withChildSpawnArgs } from "./bun-config.mjs";
import { serveBunOverlay } from "./bun-overlay.mjs";
import { CHILD_ENV, CHILD_TOKEN_ENV, readOverlay, takeChildEnv } from "./child.mjs";
import { createChildHooks } from "./child-coverage.mjs";
import { installChildHooks } from "./child-hooks.mjs";

// Dry runs start one `bun test` process for each test file; mutant runs batch
// covering files per `bunfig.toml` folder. A generated config file lists this
// file as the first `[test] preload`, so it runs before the project preloads
// and the test files (issue #6030).
const overlayPath = takeChildEnv(CHILD_ENV.overlay);
const active = takeChildEnv(CHILD_ENV.active);
const loopBudget = takeChildEnv(CHILD_ENV.loopBudget);
const hitsFile = takeChildEnv(CHILD_ENV.hits);
const loaded = serveBunOverlay(readOverlay(overlayPath), overlayPath);
if (overlayPath !== null) {
  const agent = process.env[CHILD_ENV.agent];
  delete process.env[CHILD_ENV.agent];
  if (agent === undefined) delete process.env.AGENT;
  else process.env.AGENT = agent;
}
const startEnv = { ...process.env };

const FALLOW_PRELOAD = /fallow-subprocess-[0-9a-f]{16}\.cjs|node-subprocess-preload\.mjs/u;

/** True when `env` forwards a subprocess preload of Fallow to the child. */
const forwardsPreload = (env) =>
  FALLOW_PRELOAD.test(env.NODE_OPTIONS ?? "") || FALLOW_PRELOAD.test(env.BUN_OPTIONS ?? "");

/** True for a Bun or Node command, whose process loads a subprocess preload. */
const isRuntime = (command) =>
  typeof command === "string" &&
  (command === process.execPath || /^(?:bun|node)(?:\.exe)?$/iu.test(basename(command)));

/**
 * Gives each Bun or Node child of a dry run the token of the test that starts it.
 *
 * A `node:child_process` child gets the environment of `process.env`, so the
 * token goes there. A `Bun.spawn` or `Bun.spawnSync` call without an `env`
 * option, or with a null `env`, gives the child the environment of the process start instead, and
 * a later change of `process.env` does not reach it. The wrapper then passes
 * that start environment with the token, so the child gets the token at its
 * start, also when the test does not wait for it. A call with its own `env`
 * that forwards a subprocess preload (for example `NODE_OPTIONS`) gets the
 * token as well, because the child serves the instrumented files. The wrapper also tracks
 * each Bun or Node child, so a child that a signal ends before it writes its run
 * marker still makes the record of the file incomplete.
 */
const childHooks = () => {
  let token = null;
  // `bun test` emits no `exit` event. An `afterAll` hook of a preload runs
  // after the `afterAll` hooks of the test file.
  const hooks = createChildHooks(
    overlayPath,
    loaded,
    (next) => {
      token = next;
      process.env[CHILD_TOKEN_ENV] = next;
    },
    afterAll,
  );
  const withToken = (options) => {
    const env = options?.env;
    if (env === undefined || env === null) {
      return { ...options, env: { ...startEnv, [CHILD_TOKEN_ENV]: token } };
    }
    if (CHILD_TOKEN_ENV in env || !forwardsPreload(env)) return options;
    return { ...options, env: { ...env, [CHILD_TOKEN_ENV]: token } };
  };
  wrapBunSpawn(
    withToken,
    (child) => hooks.watchChild(child.exited, () => child.signalCode),
    (result) => hooks.watchChild(Promise.resolve(), () => result.signalCode ?? null),
  );
  return hooks;
};

/**
 * Wraps `Bun.spawn` and `Bun.spawnSync`. Each call gets the options of
 * `prepare` and then the child config of its working folder (see
 * `withChildSpawnArgs`, issues #6037 and #6058). `trackSpawn` and `trackSpawnSync` get
 * the result of each Bun or Node child.
 */
const wrapBunSpawn = (prepare, trackSpawn, trackSpawnSync) => {
  const wrap = (original, track) =>
    function (command, options) {
      const argv = Array.isArray(command) ? command : command?.cmd;
      const args = Array.isArray(command)
        ? withChildSpawnArgs(command, prepare(options), startEnv)
        : command !== null && typeof command === "object"
          ? withChildSpawnArgs(prepare(command), options, startEnv)
          : [command, options];
      const result = original.apply(this, args);
      if (Array.isArray(argv) && isRuntime(argv[0])) track(result);
      return result;
    };
  const { spawn, spawnSync } = Bun;
  Bun.spawn = wrap(spawn, trackSpawn);
  Bun.spawnSync = wrap(spawnSync, trackSpawnSync);
};

// `Bun.spawn` and `Bun.spawnSync` pass the startup C environment when `env` is
// omitted or null, which still holds private `FALLOW_MUTATION_*` keys that
// `takeChildEnv` deleted from `process.env`. Supplying `{ ...process.env }`
// removes those keys while preserving explicit `env` objects and later updates
// to `process.env`.
const withCleanEnv = (options) => {
  const env = options?.env;
  return env === undefined || env === null ? { ...options, env: { ...process.env } } : options;
};

// A mutant run or control run reads no hits, so it needs no child token.
const children = active === null && hitsFile !== null && overlayPath !== null ? childHooks() : null;
if (children === null && overlayPath !== null) {
  const ignore = () => {};
  wrapBunSpawn(withCleanEnv, ignore, ignore);
}

const loopBudgetMs = loopBudget === null ? null : Number(loopBudget);

// A Bun hook gets no test context. The adapter joins the lines to the test
// results by their order.
const hooks = installChildHooks({
  overlayPath,
  active,
  loopBudgetMs,
  beforeEach,
  afterEach,
  children,
  report: (row) => {
    if (hitsFile === null) return;
    appendFileSync(hitsFile, `${JSON.stringify({ ...row, loaded: [...loaded] })}\n`);
  },
});

// A batched `bun test` process loads this preload once across all files in the
// batch. Bun resolves each top-level test file with an empty `importer` before
// running its tests, so reset the per-file loop budget accounting there.
if (loopBudgetMs !== null) {
  plugin({
    name: "fallow-mutation-file-boundary",
    setup(build) {
      build.onResolve({ filter: /.*/u }, (args) => {
        if (args.importer === "") hooks.startFile();
        return undefined;
      });
    },
  });
}
