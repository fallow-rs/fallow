// Generated from tools/mutation-runner/src/runtime/bun-subprocess-preload.mjs. Do not edit.
import { withChildSpawnConfig } from "./bun-config.mjs";
import { serveBunOverlay } from "./bun-overlay.mjs";
import { CHILD_TOKEN_ENV, readOverlay } from "./child.mjs";
import { reportChildHitsAtExit } from "./child-coverage.mjs";
import { installFallowMutation } from "./global.mjs";

// The bun-test adapter starts each `bun test` process with BUN_OPTIONS that
// preload a start file, which sets the values of this file and loads it.
// Bun reads BUN_OPTIONS in each `bun` process, so each Bun process that a
// test starts loads this file and serves the instrumented files with the
// active mutant (issue #6027).
//
// The values are `overlay`, `active` and `parent`, the process id of the
// companion. The test process itself also reads BUN_OPTIONS, before its own
// preload. Its parent is the companion, so this file does nothing there.
//
// In a dry run, the child token of the test that started this process is in
// CHILD_TOKEN_ENV (see `bun-test-preload.mjs`). The variable stays, so a
// grandchild gets the same token.
const PARAMS = Symbol.for("fallow.mutation.subprocessParams");
const params = globalThis[PARAMS] ?? {};
delete globalThis[PARAMS];

/**
 * Gives each Bun child of this process the child config of its own working
 * folder (see `withChildConfig`). The BUN_OPTIONS of this process can name
 * the child config of another folder.
 */
const wrapBunSpawn = () => {
  const startEnv = { ...process.env };
  const wrap = (original) =>
    function (command, options) {
      return Array.isArray(command)
        ? original.call(this, command, withChildSpawnConfig(options, command, startEnv))
        : original.call(this, withChildSpawnConfig(command, command?.cmd, startEnv), options);
    };
  Bun.spawn = wrap(Bun.spawn);
  Bun.spawnSync = wrap(Bun.spawnSync);
};

const start = (overlayPath) => {
  wrapBunSpawn();
  const mutation = installFallowMutation();
  mutation.setActive(params.active ?? null);
  const loaded = serveBunOverlay(readOverlay(overlayPath));
  reportChildHitsAtExit(overlayPath, process.env[CHILD_TOKEN_ENV] ?? null, () => {
    const { hits, staticHits } = mutation.finishTest();
    return { hits: [...new Set([...hits, ...staticHits])], loaded: [...loaded] };
  });
};

if (typeof params.overlay === "string" && params.parent !== String(process.ppid)) {
  start(params.overlay);
}
