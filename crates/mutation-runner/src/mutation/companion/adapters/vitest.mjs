// Generated from tools/mutation-runner/src/adapters/vitest.mjs. Do not edit.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import nodeModule, { createRequire } from "node:module";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { CompanionError, expectRequest, isPlainObject } from "../protocol.mjs";
import { overlayErrorsPath } from "../runtime/child.mjs";
import { LOOP_TIMEOUT_NAME, WALL_LOOP_TIMEOUT_NAME } from "../runtime/global.mjs";
import { encodeOverlay } from "../runtime/overlay-payload.mjs";
import { recordEntries } from "../runtime/records.mjs";
import { SIDES } from "../runtime/replay.mjs";
import { createWorkDir } from "./child-process.mjs";
import { REUSED_POOLS, createReusedPool } from "./vitest-reuse.mjs";
import {
  TEST_ID_SEPARATOR,
  addRecords,
  attributeHits,
  buildOverlay,
  byCodeUnit,
  dryRunResult,
  dryRunTimeout,
  errorDirectories,
  errorMessage,
  hasRun,
  hasTimeoutLimit,
  isSupportedVersion,
  parseVersion,
  realPath,
  replayEntry,
  runResult,
  testErrorText,
  toPosix,
  repeatedNameFlags,
  uniqueNames,
  unsupportedVersion,
  validateAdopt,
  validateCheckWorkers,
  validateDryRun,
  validateInit,
  validateListUnselected,
  validateRecord,
  validateReplay,
  validateRun,
} from "./common.mjs";

const RUNNER_NAME = "vitest";
const ACTIVE_MUTANT_KEY = "fallowActiveMutant";
const FRESH_MODULES_KEY = "fallowFreshModules";
const LOOP_BUDGET_KEY = "fallowLoopBudget";
const OVERLAY_KEY = "fallowOverlay";
const SUBPROCESS_PRELOAD_KEY = "fallowSubprocessPreload";
const SUBPROCESS_PRELOAD = new URL("../runtime/node-subprocess-preload.mjs", import.meta.url);
const SETUP_FILE = fileURLToPath(new URL("../runtime/vitest-setup.mjs", import.meta.url));
const REPLAY_FILE = fileURLToPath(new URL("../runtime/vitest-replay.mjs", import.meta.url));
const REPLAY_KEY = "fallowReplay";
const RECORD_ARGS_KEY = "fallowRecordArgs";
// The time of the module loads and of Vitest itself in a replay test, on top
// of the call timeouts.
const REPLAY_TEST_MARGIN_MS = 10_000;
/** The companion directory, with the runtime files that a test worker loads. */
const COMPANION_DIR = fileURLToPath(new URL("..", import.meta.url));
const TIMEOUT_MESSAGE = /\b(?:Test|Hook) timed out in \d+ms/u;
const OVERLAY_PLUGIN = "fallow-mutation-overlay";
/** The name of the empty plugin of the Vitest instance that only lists test files. */
const LIST_PLUGIN = "fallow-mutation-list";

/** Keys a test module by its project, because two projects can include one file. */
const moduleKey = (project, moduleId) => `${project.name}\0${moduleId}`;

/** The `package.json` fields of the root whose packages can bring the project its Vitest. */
const ROOT_DEPENDENCY_FIELDS = ["dependencies", "devDependencies", "optionalDependencies"];
/**
 * The `package.json` fields of a listed package that make the package bring
 * its own Vitest. A `devDependencies` entry does not count, because a
 * workspace package can link its own Vitest that the project does not run. A
 * `peerDependencies` entry does not count, because an unmet peer lets the
 * lookup reach a Vitest that pnpm hoists into `node_modules/.pnpm/node_modules`.
 */
const BRINGS_VITEST_FIELDS = ["dependencies", "optionalDependencies"];

const tryResolve = (resolver, specifier) => {
  try {
    return resolver.resolve(specifier);
  } catch {
    return undefined;
  }
};

const readManifest = (path) => {
  try {
    const manifest = JSON.parse(readFileSync(path, "utf8"));
    return isPlainObject(manifest) ? manifest : undefined;
  } catch {
    return undefined;
  }
};

/** The names that `manifest` lists in `fields`, in field order and without duplicates. */
const dependencyNames = (manifest, fields) => [
  ...new Set(
    fields
      .map((field) => manifest?.[field])
      .filter(isPlainObject)
      .flatMap(Object.keys),
  ),
];

/**
 * The `package.json` of the installed package `name`, by the Node lookup of
 * `node_modules` directories. The lookup does not read the `exports` field,
 * because a package can keep its `package.json` out of `exports`.
 */
const installedManifest = (projectRequire, name) =>
  (projectRequire.resolve.paths(name) ?? [])
    .map((dir) => join(dir, name, "package.json"))
    .find(existsSync);

/**
 * The `require` that resolves the Vitest of the project. The project root
 * comes first. Then each package that the root `package.json` lists and that
 * declares `vitest` in `BRINGS_VITEST_FIELDS` can bring its own Vitest, as a
 * toolchain such as Vite+ does. A strict package manager such as pnpm keeps
 * that Vitest out of the root `node_modules`, next to the real directory of
 * the package, so the lookup starts from the real path. A package that does
 * not declare `vitest` is skipped: a lookup from it can reach an unrelated
 * Vitest that pnpm hoists into `node_modules/.pnpm/node_modules`.
 */
const vitestRequire = (root) => {
  const projectRequire = createRequire(join(root, "package.json"));
  if (tryResolve(projectRequire, "vitest/package.json") !== undefined) return projectRequire;
  const rootManifest = readManifest(join(root, "package.json"));
  for (const name of dependencyNames(rootManifest, ROOT_DEPENDENCY_FIELDS)) {
    const manifest = installedManifest(projectRequire, name);
    if (manifest === undefined) continue;
    const realManifest = realPath(manifest);
    if (!dependencyNames(readManifest(realManifest), BRINGS_VITEST_FIELDS).includes(RUNNER_NAME)) {
      continue;
    }
    const dependencyRequire = createRequire(realManifest);
    if (tryResolve(dependencyRequire, "vitest/package.json") !== undefined) {
      return dependencyRequire;
    }
  }
  throw new CompanionError("runner-not-found", `vitest is not installed in ${root}`);
};

/** Loads `vitest/node` from the project, never from the companion. */
const loadProjectVitest = async (root) => {
  const projectRequire = vitestRequire(root);
  const { version } = JSON.parse(
    readFileSync(projectRequire.resolve("vitest/package.json"), "utf8"),
  );
  if (!isSupportedVersion(RUNNER_NAME, version)) {
    throw unsupportedVersion(RUNNER_NAME, `vitest ${version}`);
  }
  try {
    const node = await import(pathToFileURL(projectRequire.resolve("vitest/node")).href);
    return {
      createVitest: node.createVitest,
      version,
      workers: { forks: node.ForksPoolWorker, threads: node.ThreadsPoolWorker },
    };
  } catch (error) {
    throw new CompanionError("runner-load-failed", `cannot import vitest/node: ${error.message}`);
  }
};

const readSourceMap = (path) => (existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : null);

/** Vue, Svelte and Astro component files. */
const COMPONENT_FILE = /\.(?:vue|svelte|astro)$/u;

const isComponent = (source) => COMPONENT_FILE.test(source);

/** A request for a file on disk: no virtual module and no query. */
const isPlainRequest = (id) => !id.startsWith("\0") && !id.includes("?");

/** A request for the text (`?raw`) or the address (`?url`) of a file, as Vite matches it. */
const SOURCE_QUERY = /[?&](?:raw|url)(?:&|$)/u;

/**
 * True for each request of a file that the overlay maps, also with a query:
 * a component sub-request holds the code of the served component.
 */
const isMappedRequest = (overlay, id) =>
  !id.startsWith("\0") && overlay.has(realPath(id.split("?", 1)[0]));

/**
 * The overlay entry that the plugin serves for a request, or undefined. A
 * script file gets its copy also for a request with a query, except for its
 * text or its address: Vite gives these from the file on disk. A component
 * file gets its copy only for a plain request.
 */
const servedEntry = (overlay, id) => {
  if (id.startsWith("\0") || SOURCE_QUERY.test(id)) return undefined;
  const entry = overlay.get(realPath(id.split("?", 1)[0]));
  if (entry === undefined) return undefined;
  return !isComponent(entry.source) || isPlainRequest(id) ? entry : undefined;
};

/**
 * Serves the instrumented copy of each mapped file in the `load` hook, as
 * if the copy were the file on disk. Each `transform` hook of Vite, Vitest
 * and the project then runs on the copy, as `vitest run` runs it on the
 * original. For example, Vitest rewrites each `import.meta.env` read to the
 * environment object that `vi.stubEnv` changes, and a framework plugin
 * compiles the instrumented component. A component request with a query (a
 * style or a template block) is not served: the framework plugin makes it
 * from the component that it compiled.
 *
 * A project plugin with `enforce: "pre"` can load a script file before this
 * plugin, and Vite keeps the first `load` result. The `transform` hook then
 * replaces the code of that file with the copy. The transforms that ran
 * before this plugin do not apply to the copy in that case.
 *
 * The `config` hook adds this plugin to each inline project definition. Vitest 4 gives the
 * plugins of `createVitest` to the root project only. Vitest 5 does not give
 * them to an inline project with a `browser` block, also when browser mode
 * is off. Vite keeps one copy of a plugin that a project gets twice.
 *
 * The `config` hook also adds the companion directory to `server.fs.allow`
 * of each server that has this plugin. A client test environment, such as
 * `happy-dom` or `jsdom`, loads the setup file of the runtime through Vite.
 * Vite refuses a file outside `server.fs.allow`, and the companion directory
 * is outside the project when `FALLOW_CACHE_DIR` is outside it. Vitest adds
 * its own default entries to the list, so the workspace root stays allowed.
 *
 * The `config` hook also gives each inline project the transform cache
 * options of the run (`cacheOptions`). Vitest 4 keeps the cache folder of an
 * inline project that sets its own.
 *
 * The `configureVitest` hook keeps each request of a mapped file out of the
 * persistent transform cache. A cached module skips the `load` hook, so the
 * run would miss the loaded path of the file, and a cache entry of an
 * earlier run directory would replace the copy. A Vitest version without the
 * cache key hook stops the init, so that no run serves a cached copy.
 *
 * A file of `probeOnly` is the exception: its copy has only the entry probes
 * of a reach selection, and the API reads no loaded path of it. Its cache
 * key holds a hash of the copy, so an entry never stands for another copy.
 * A run with reach selection serves a copy of each file that a test file
 * reaches. Without the cache, each worker gets each of those copies
 * transformed again and sent over IPC.
 */
/**
 * The capabilities of the adapter in `ready`. A test run of the project
 * writes them with its dry-run facts, because they are a part of the
 * dry-run key.
 */
const vitestCapabilities = (freshModulesPerRun) => ({
  per_test_attribution: true,
  test_filter: true,
  hot_switch: true,
  bail: true,
  fresh_modules_per_run: freshModulesPerRun,
  batch_mutants: false,
  replay: true,
  record: true,
  adopt: true,
  worker_check: freshModulesPerRun,
});

const overlayPlugin = (overlay, loaded, cacheOptions, probeOnly = new Set()) => {
  const servedIds = new Set();
  // The cache key part of the copy of each entry: a hash of its text. Vitest
  // 4 calls the key hook of each project that has this plugin, and a copy
  // does not change in its run directory, so each copy is hashed once.
  const copyKeys = new Map();
  const copyKey = (entry) => {
    let key = copyKeys.get(entry.target);
    if (key === undefined) {
      key = createHash("sha256").update(readFileSync(entry.target)).digest("hex");
      copyKeys.set(entry.target, key);
    }
    return key;
  };
  const serve = (entry) => {
    loaded.add(entry.source);
    return {
      code: readFileSync(entry.target, "utf8"),
      map: readSourceMap(`${entry.target}.map`),
    };
  };
  const plugin = {
    name: OVERLAY_PLUGIN,
    enforce: "pre",
    config(config) {
      const projects = config.test?.projects;
      if (Array.isArray(projects)) {
        config.test.projects = projects.map((project) =>
          isPlainObject(project)
            ? {
                ...project,
                plugins: [...(project.plugins ?? []), plugin],
                test: withCacheOptions(project.test, cacheOptions),
              }
            : project,
        );
      }
      return { server: { fs: { allow: [COMPANION_DIR] } } };
    },
    configureVitest(api) {
      const define = api.defineCacheKeyGenerator ?? api.experimental_defineCacheKeyGenerator;
      if (typeof define !== "function") {
        throw new CompanionError(
          "config-load-failed",
          "this Vitest version cannot keep the mutated files out of its transform cache",
        );
      }
      define(({ id }) => {
        if (!isMappedRequest(overlay, id)) return undefined;
        const entry = servedEntry(overlay, id);
        return entry !== undefined && probeOnly.has(entry.source) ? copyKey(entry) : false;
      });
    },
    load(id) {
      const entry = servedEntry(overlay, id);
      if (entry === undefined) return null;
      servedIds.add(id);
      return serve(entry);
    },
    transform(_code, id) {
      if (servedIds.delete(id)) return null;
      const entry = servedEntry(overlay, id);
      if (entry === undefined || isComponent(entry.source)) return null;
      return serve(entry);
    },
  };
  return plugin;
};

/**
 * True for a test that needed a retry. The project `retry` is 0, but a
 * `retry` option of a test or a suite in the test code still applies.
 */
const wasRetried = (testCase) => (testCase.diagnostic()?.retryCount ?? 0) > 0;

/**
 * Reads the status of a test for each Vitest state. A pass after a retry is a
 * failure: the failed first attempt is the result that counts, so a retry
 * never hides a kill.
 */
const STATUS_BY_STATE = {
  passed: (testCase) => (wasRetried(testCase) ? "fail" : "pass"),
  failed: () => "fail",
  skipped: (testCase) => (testCase.options.mode === "todo" ? "todo" : "skip"),
};

/** Gives the status of a test, or null for a test that did not finish. */
const testStatus = (testCase) => STATUS_BY_STATE[testCase.result().state]?.(testCase) ?? null;

const isConcurrent = (testCase) =>
  testCase.options.concurrent === true || testCase.project.config.sequence?.concurrent === true;

const hasErrorNamed = (testCase, names) =>
  (testCase.result().errors ?? []).some((error) => names.includes(error?.name));

/** True for a test that the loop budget ended, on either clock. */
const isLoopTimeout = (testCase) =>
  hasErrorNamed(testCase, [LOOP_TIMEOUT_NAME, WALL_LOOP_TIMEOUT_NAME]);

const failureKind = (testCase) => {
  const errors = testCase.result().errors ?? [];
  if (isLoopTimeout(testCase)) return "timeout";
  if (errors.some((error) => TIMEOUT_MESSAGE.test(errorMessage(error)))) return "timeout";
  return errors.some((error) => error?.name === "AssertionError") ? "assertion" : "error";
};

/** The name prefix of each shared transform cache folder in the run directory. */
const TRANSFORM_CACHE_PREFIX = "vitest-transforms-";

/**
 * The files that Vitest reads for the lockfile hash of its transform cache,
 * each with the patch folder whose time it adds. The list is the one of
 * Vitest 4.1 and 5.
 */
const LOCKFILES = [
  ["node_modules/.package-lock.json", "patches"],
  ["node_modules/.yarn-state.yml", null],
  [".pnp.cjs", ".yarn/patches"],
  [".pnp.js", ".yarn/patches"],
  ["node_modules/.yarn-integrity", "patches"],
  ["node_modules/.pnpm/lock.yaml", null],
  [".rush/temp/shrinkwrap-deps.json", null],
  ["bun.lock", "patches"],
  ["bun.lockb", "patches"],
];

const fileStat = (path) => {
  try {
    return statSync(path);
  } catch {
    return null;
  }
};

/**
 * A digest of each lockfile that Vitest can read from `root` and each folder
 * above it, and of the Vitest version.
 */
const lockfileDigest = (root, version) => {
  const digest = createHash("sha256").update(version);
  for (let dir = root; ; dir = dirname(dir)) {
    for (const [name, patches] of LOCKFILES) {
      const path = join(dir, name);
      if (!fileStat(path)?.isFile()) continue;
      digest.update(`\0${path}\0`).update(readFileSync(path));
      const patchDir = patches === null ? null : fileStat(join(dir, patches));
      if (patchDir?.isDirectory()) digest.update(`\0${patchDir.mtimeMs}`);
    }
    if (dirname(dir) === dir) break;
  }
  return digest.digest("hex").slice(0, 16);
};

/**
 * The options of the persistent transform cache of Vitest: on, in a folder
 * of the run directory. The companions of a run, and later runs on the same
 * run directory, then transform each module that the overlay does not serve
 * one time, not one time in each companion.
 *
 * The key of a cache entry covers the original file text, not the run-dir
 * copy that the overlay serves, and a cached module skips the `load` hook.
 * So the overlay plugin keeps each served file out of the cache (see
 * `overlayPlugin`). The run directory is named after the hash of its files,
 * and fallow prunes it with the cache folders in it.
 *
 * Vitest clears its whole cache folder at start when the lockfile hash in the
 * folder differs from the current one. A companion that clears a folder that
 * another companion reads gives that companion a missing cache file. So the
 * folder name holds a digest of each lockfile that Vitest can read: a changed
 * lockfile gives a new, empty folder. Vitest 5 has the options at the top
 * level, Vitest 4 under `experimental`.
 */
const moduleCacheOptions = (version, root, runDir) => {
  const options = {
    fsModuleCache: true,
    fsModuleCachePath: join(
      resolve(runDir),
      `${TRANSFORM_CACHE_PREFIX}${lockfileDigest(resolve(root), version)}`,
    ),
  };
  return parseVersion(version)[0] >= 5 ? options : { experimental: options };
};

/** The test config of an inline project with the cache `options` of the run. */
const withCacheOptions = (test, options) => ({
  ...test,
  ...options,
  experimental: { ...test?.experimental, ...options.experimental },
});

/** Gives the test-file path of `path` relative to the root, or null. */
const relativeTestFile = (root, path) =>
  typeof path === "string" ? toPosix(relative(realPath(root), realPath(path))) : null;

const HOST_ERRORS = new Set([
  "WorkerError",
  "WorkerExitedError",
  "WorkerOutOfMemoryError",
  "ERR_WORKER_OUT_OF_MEMORY",
  "ERR_IPC_CHANNEL_CLOSED",
  "ERR_WORKER_NOT_RUNNING",
]);

const classifyHostError = (error) => {
  if (HOST_ERRORS.has(error?.name) || HOST_ERRORS.has(error?.code)) return true;
  return /^(?:\[birpc\] (?:timeout on calling|rpc is closed)|\[vitest-pool(?:-runner)?\]|worker exited|channel (?:is )?closed|closed channel|worker out of memory|worker terminated due to reaching memory limit|(?:\[vitest\] )?rpc timeout.*worker)/iu.test(
    errorMessage(error),
  );
};

const runError = (error, file, origin) => ({
  message: errorMessage(error),
  file,
  origin: classifyHostError(error) ? "host" : origin,
});

/** Lists the errors of a test module and of each suite in it. */
const moduleErrors = (testModule, root) => {
  const file = relativeTestFile(root, testModule.moduleId);
  return [testModule, ...testModule.children.allSuites()].flatMap((owner) =>
    owner.errors().map((error) => runError(error, file, "module")),
  );
};

/**
 * Collects the errors that fail a Vitest run outside a test: unhandled
 * errors and rejections, and errors of a test module or a suite (for example
 * a module that throws when it loads). Vitest fails the run for each of them,
 * also when every test passes.
 */
const runErrors = (result, root) => [
  ...result.testModules.flatMap((testModule) => moduleErrors(testModule, root)),
  ...result.unhandledErrors.map((error) =>
    runError(error, relativeTestFile(root, error?.VITEST_TEST_PATH), "unhandled"),
  ),
];

const resolveConfigPath = (init) => {
  if (typeof init.config_path !== "string") return undefined;
  const configPath = resolve(init.root, init.config_path);
  if (!existsSync(configPath)) {
    throw new CompanionError("config-load-failed", `config file not found: ${init.config_path}`);
  }
  return configPath;
};

/**
 * Gives the `project` option of Vitest for the selected project names, as the
 * Vitest `--project` flag does. Vitest then keeps only the matching projects,
 * so an unselected project never needs the overlay.
 */
const projectFilter = (projects) =>
  Array.isArray(projects) && projects.length > 0 ? { project: projects } : {};

/**
 * Starts Vitest as the Vitest CLI does from the project root. The process
 * goes to the project root first, and the options do not set `root`. A
 * `root` option is a CLI override: it replaces the `root` and `test.root` of
 * the config, so a config with its own root lists no test files. Without the
 * option, Vitest finds the config from the working directory, resolves a
 * relative config root against it, and uses it as the root when the config
 * sets none. The protocol paths stay relative to `init.root`, because the
 * adapter maps each path from its absolute module id.
 */
const createVitestInstance = async ({
  createVitest,
  init,
  plugin,
  cacheOptions,
  reporter = {},
}) => {
  const configPath = resolveConfigPath(init);
  process.chdir(init.root);
  try {
    // Vitest 4 crashes on an empty reporter list, so one reporter object keeps
    // the console quiet on both majors and forwards dry-run progress.
    return await createVitest(
      "test",
      {
        config: configPath,
        watch: false,
        reporters: [reporter],
        fileParallelism: false,
        maxWorkers: 1,
        bail: 0,
        coverage: { enabled: false },
        ...cacheOptions,
        ...projectFilter(init.options?.projects),
      },
      { plugins: [plugin] },
      { stdout: process.stderr, stderr: process.stderr },
    );
  } catch (error) {
    throw new CompanionError(
      "config-load-failed",
      `cannot load the Vitest config: ${error.message}`,
    );
  }
};

/**
 * Gives each project the active mutant and its loop budget. A run without a
 * budget (a dry run or a control run) provides null, so a worker never keeps
 * the budget of an earlier run.
 */
const provideActiveMutant = (vitest, mutantId, loopBudgetMs) => {
  for (const project of vitest.projects) {
    project.provide(ACTIVE_MUTANT_KEY, mutantId);
    project.provide(LOOP_BUDGET_KEY, loopBudgetMs);
  }
};

/**
 * Gives each project the overlay, keyed by the real path of each source
 * file, as the payload of `overlay-payload.mjs`. The setup file serves it to
 * a native `require`, which the Vite overlay plugin never sees.
 */
const provideOverlay = (vitest, overlay) => {
  const payload = encodeOverlay(overlay);
  for (const project of vitest.projects) {
    project.provide(OVERLAY_KEY, payload);
  }
};

// A V8 coverage run needs source positions that cached bytecode can omit.
// Keep explicit settings from the shell, init request and Vitest projects.
const hasCacheSettings = (env) =>
  Object.keys(env ?? {}).some((key) =>
    /^(?:NODE_COMPILE_CACHE|NODE_DISABLE_COMPILE_CACHE|NODE_V8_COVERAGE)$/iu.test(key),
  );

// Vitest 5 flushes Node's compile cache before it stops a fork. Keep the
// bytecode in the private work directory for the next fresh worker.
const cacheWorkerCode = (vitest, majorVersion, dir) => {
  if (
    majorVersion < 5 ||
    !nodeModule.flushCompileCache ||
    nodeModule.getCompileCacheDir() ||
    hasCacheSettings(process.env) ||
    hasCacheSettings(vitest.config.env)
  )
    return;
  const cache = join(dir, "compile");
  for (const project of vitest.projects) {
    const { config } = project;
    if (
      config.pool !== "forks" ||
      config.poolRunner ||
      config.browser?.enabled ||
      hasCacheSettings(config.env)
    )
      continue;
    config.env = { ...config.env, NODE_COMPILE_CACHE: cache };
    project.provide("fallowWorkerCompileCache", cache);
  }
};

/**
 * Gives each project the URL of the subprocess preload, with the path of the
 * overlay file. The setup file adds it to NODE_OPTIONS with the active mutant,
 * so a Node process that a test starts also loads the instrumented files.
 */
const provideSubprocessPreload = (vitest, overlayPath) => {
  const url = new URL(SUBPROCESS_PRELOAD);
  url.searchParams.set("overlay", overlayPath);
  for (const project of vitest.projects) {
    project.provide(SUBPROCESS_PRELOAD_KEY, url.href);
  }
};

/**
 * Runs `task` with an empty integrity log of the overlay file. A Node child
 * of a test writes to the log when it cannot serve an instrumented file for
 * certain, for example a copied source that matches two files. Such a run
 * cannot give a trusted verdict, so an entry in the log is an error.
 */
const withOverlayCheck = async (overlayPath, task) => {
  const errorsPath = overlayErrorsPath(overlayPath);
  writeFileSync(errorsPath, "");
  const result = await task();
  const incomplete = readFileSync(errorsPath, "utf8").trim();
  if (incomplete.length > 0) throw new CompanionError("overlay-incomplete", incomplete);
  return result;
};

const hasOverlay = (project) =>
  project.vite.config.plugins.some((plugin) => plugin.name === OVERLAY_PLUGIN);

/**
 * True for a project from a config file other than the root config. Vitest 5
 * gives an inline project the root config file, and Vitest 4 gives it none.
 */
const isFileBased = (project, rootConfigFile) => {
  const configFile = project.vite.config.configFile;
  return typeof configFile === "string" && configFile !== rootConfigFile;
};

const projectNames = (projects) =>
  projects.map((project) => JSON.stringify(project.name)).join(", ");

/** Gives the reason of each group of projects without the overlay. */
const uncoveredReasons = (uncovered, rootConfigFile) => {
  const fileBased = uncovered.filter((project) => isFileBased(project, rootConfigFile));
  const inline = uncovered.filter((project) => !isFileBased(project, rootConfigFile));
  const reasons = [];
  if (fileBased.length > 0) {
    reasons.push(
      `Vitest file-based project ${projectNames(fileBased)} comes from a separate config file and cannot load the instrumented files; define the project inline in the root config`,
    );
  }
  if (inline.length > 0) {
    reasons.push(
      `Vitest inline project ${projectNames(inline)} did not get the companion overlay plugin and cannot load the instrumented files`,
    );
  }
  return reasons;
};

/**
 * Throws when a project does not serve the instrumented files. A project
 * without the overlay runs the original code for each mutant, so its tests
 * can never detect one. For example, Vitest does not give the companion
 * plugins to a project from a separate config file.
 */
const assertOverlayInEachProject = async (vitest) => {
  const uncovered = vitest.projects.filter((project) => !hasOverlay(project));
  if (uncovered.length === 0) return;
  const reasons = uncoveredReasons(uncovered, vitest.vite.config.configFile);
  await vitest.close();
  throw new CompanionError("config-load-failed", reasons.join("; "));
};

/**
 * Lists the facts of the runner setup that limit the result, as kebab-case
 * notes. `typecheck-not-run`: a project enables the Vitest type-check pass,
 * but the companion does not run it, so a type error never detects a mutant.
 */
const runnerNotes = (projects) =>
  projects.some((project) => project.config.typecheck?.enabled === true)
    ? ["typecheck-not-run"]
    : [];

/**
 * Sets the project options that each run of the companion needs: the setup
 * file of the runtime first, no retry, and sequential setup files when a
 * project declares user setup files. A retry can turn a failed first attempt
 * into a pass. Sequential setup files guarantee that the companion installs
 * the probe and coverage runtime before any user setup file executes.
 */
const forceRunnerOptions = (vitest, majorVersion) => {
  let hasUserSetup = false;
  for (const project of vitest.projects) {
    const userSetup = project.config.setupFiles.filter((file) => file !== SETUP_FILE);
    project.config.setupFiles = [SETUP_FILE, ...userSetup];
    project.config.retry = 0;
    if (userSetup.length > 0) {
      hasUserSetup = true;
      if (project.config.sequence?.setupFiles === "parallel") {
        project.config.sequence.setupFiles = "list";
      }
    }
  }
  // Vitest 4.1 gives workers the root `sequence.setupFiles` option.
  if (hasUserSetup && majorVersion < 5 && vitest.config.sequence?.setupFiles === "parallel") {
    vitest.config.sequence.setupFiles = "list";
  }
};

/** Compares two strings in code-unit order. */
const compareText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/**
 * Deterministic specification order matching the static priority rules of
 * Vitest's `BaseSequencer`: `sequence.groupOrder`, project name, isolation,
 * then module id.
 */
const compareSpecifications = (a, b) =>
  a.project.config.sequence.groupOrder - b.project.config.sequence.groupOrder ||
  compareText(a.project.name, b.project.name) ||
  Number(b.project.config.isolate === true) - Number(a.project.config.isolate === true) ||
  compareText(a.moduleId, b.moduleId);

/**
 * Effective module isolation of a Vitest project. Vitest 4 keeps a separate
 * `browser.isolate` flag when browser mode is enabled, so `isolate` can stay
 * `true` while `browser.isolate` is `false`.
 */
const isProjectIsolated = (project) =>
  project.config.browser?.enabled === true
    ? project.config.isolate !== false && project.config.browser.isolate !== false
    : project.config.isolate !== false;

/**
 * Built-in Vitest pools whose scheduler stops every worker at the end of
 * `runTestSpecifications`, even when `isolate: false`. Browser mode, custom
 * pools, and custom sequencers can keep worker state or failure-driven file
 * ordering across runs, so `reload` still asks for a companion restart when
 * any non-isolated project uses one of them.
 */
const FRESH_WORKER_ON_RUN_END_POOLS = new Set(["forks", "threads", "vmForks", "vmThreads"]);
const RELOAD_SAFE_SEQUENCERS = new Set(["BaseSequencer", "RandomSequencer"]);

const canInvalidateOnReload = (vitest) => {
  const sequencerName = vitest.config.sequence?.sequencer?.name;
  return (
    RELOAD_SAFE_SEQUENCERS.has(sequencerName) &&
    vitest.projects.every(
      (project) =>
        isProjectIsolated(project) ||
        (project.config.browser?.enabled !== true &&
          FRESH_WORKER_ON_RUN_END_POOLS.has(project.config.pool) &&
          project.config.poolRunner == null),
    )
  );
};

/**
 * Gives the test files of a shared run a fixed order, preserves the baseline
 * order for non-isolated projects across reloads, and returns the switch of
 * the shared order. The default sequencer of Vitest runs the files that failed
 * in the last run first, then the slowest. In a shared worker, an earlier
 * file can change the global state that a later file reads. A check round or
 * a killed mutant that failed would then make the next run execute in another
 * order, breaking later mutants or control runs in the same companion. A run
 * with a new worker for each file keeps the default order: there the order
 * changes no result, and a kill in the file that failed last ends the run
 * early. When file shuffling is enabled (`shuffle: true` or
 * `shuffle: { files: true }`), Vitest selects `RandomSequencer`, so checking
 * `BaseSequencer` keeps random file order untouched while still preserving
 * baseline file order for `shuffle: { files: false, tests: true }`.
 */
const fileOrderSwitch = async (vitest, allSpecifications, preserveBaseline) => {
  const order = { fixed: false, requested: null };
  const sequence = vitest.config.sequence;
  const Sequencer = sequence?.sequencer;
  if (!Sequencer || Sequencer.name !== "BaseSequencer") return order;
  const defaultSort = Sequencer.prototype.sort;
  let baselineRank = null;
  if (preserveBaseline) {
    // Capture the baseline order once before any mutant run updates Vitest's
    // in-memory failure cache. Pre-sorting keeps ties deterministic when
    // Vitest 4 has no stats cache populated yet.
    const sorted = await defaultSort.call(
      new Sequencer(vitest),
      allSpecifications.toSorted(compareSpecifications),
    );
    baselineRank = new Map(
      sorted.map((spec, index) => [moduleKey(spec.project, spec.moduleId), index]),
    );
  }
  sequence.sequencer = class FixedOrderSequencer extends Sequencer {
    async sort(files) {
      if (order.requested !== null) {
        return files.toSorted((a, b) => {
          const rankA = order.requested.get(moduleKey(a.project, a.moduleId));
          const rankB = order.requested.get(moduleKey(b.project, b.moduleId));
          if (rankA !== undefined && rankB !== undefined && rankA !== rankB) return rankA - rankB;
          if (rankA !== undefined && rankB === undefined) return -1;
          if (rankA === undefined && rankB !== undefined) return 1;
          return compareSpecifications(a, b);
        });
      }
      if (order.fixed) return files.toSorted(compareSpecifications);
      if (baselineRank !== null) {
        return files.toSorted((a, b) => {
          const rankA = baselineRank.get(moduleKey(a.project, a.moduleId));
          const rankB = baselineRank.get(moduleKey(b.project, b.moduleId));
          if (rankA !== undefined && rankB !== undefined && rankA !== rankB) return rankA - rankB;
          if (rankA !== undefined && rankB === undefined) return -1;
          if (rankA === undefined && rankB !== undefined) return 1;
          return compareSpecifications(a, b);
        });
      }
      return defaultSort.call(this, files);
    }
  };
  return order;
};

/** Gives the hook timeout of a run: never shorter than `timeout_ms`, and no limit stays no limit. */
const runHookTimeout = (projectHook, timeoutMs) =>
  hasTimeoutLimit(projectHook) ? Math.max(projectHook, timeoutMs ?? 0) : projectHook;

/**
 * Sets the test and hook timeouts of each project for one run. Vitest
 * serializes the project config for the workers at each run, so a changed
 * timeout applies to the next run.
 *
 * A run sets the test timeout to `timeout_ms`. A hook keeps the project hook
 * timeout when it is longer: `timeout_ms` comes from the test durations of
 * the dry run, which do not include a suite hook such as `beforeAll`. A
 * shorter hook timeout would report a slow hook as a kill. The API watchdog
 * stays the hard bound of a run. A dry run (`timeoutMs` null) runs the
 * instrumented code, so it uses the project values times
 * `DRY_RUN_TIMEOUT_FACTOR`. Vitest reads a timeout of 0 as no limit, so a
 * project timeout that is not a positive finite number stays as it is.
 */
const createTimeoutControl = (projects) => {
  const original = new Map(
    projects.map((project) => [
      project,
      { test: project.config.testTimeout, hook: project.config.hookTimeout },
    ]),
  );
  return (timeoutMs) => {
    for (const [project, values] of original) {
      if (timeoutMs === null) {
        project.config.testTimeout = dryRunTimeout(values.test);
        project.config.hookTimeout = dryRunTimeout(values.hook);
        continue;
      }
      project.config.testTimeout = timeoutMs;
      project.config.hookTimeout = runHookTimeout(values.hook, timeoutMs);
    }
  };
};

/**
 * Turns module isolation off for a run, so that Vitest runs the test files of
 * the run in one worker. Each run still starts a new worker, so the modules
 * stay fresh for each mutant. A project in browser mode keeps its value.
 * `shared: false` gives each project its own value back.
 */
const createIsolationControl = (projects) => {
  const original = new Map(projects.map((project) => [project, project.config.isolate]));
  return (shared) => {
    for (const [project, isolate] of original) {
      const browser = project.config.browser?.enabled === true;
      project.config.isolate = shared && !browser ? false : isolate;
    }
  };
};

// A reused worker reads `testTimeout` only when it starts. A run rounds its
// timeout up to a multiple of this step, so that most runs keep the process.
// Rounding up never ends a test earlier than `timeout_ms`, and the step stays
// below the 2 second grace of the watchdog of the API.
const REUSED_TIMEOUT_STEP_MS = 1000;

const reusedTimeout = (timeoutMs) =>
  timeoutMs === null
    ? null
    : Math.ceil(timeoutMs / REUSED_TIMEOUT_STEP_MS) * REUSED_TIMEOUT_STEP_MS;

/**
 * Switches each `forks` or `threads` project to a reused pool for a run, and
 * back to its own pool for each other run. Each project gets its own process,
 * because the worker reads the project config at start.
 */
const createReuseControl = (projects, workers) => {
  const entries = projects.flatMap((project) => {
    const pool = project.config.pool;
    const WorkerClass = workers?.[pool];
    if (typeof WorkerClass !== "function" || project.config.browser?.enabled === true) return [];
    return [
      {
        project,
        pool,
        poolRunner: project.config.poolRunner,
        reused: createReusedPool(REUSED_POOLS[pool], WorkerClass),
      },
    ];
  });
  return {
    available: entries.length > 0,
    select: async (reused) => {
      for (const entry of entries) {
        const { project, reused: pool } = entry;
        if (reused) {
          const { testTimeout, hookTimeout, bail, includeTaskLocation } = project.config;
          await pool.prepare(JSON.stringify([testTimeout, hookTimeout, bail, includeTaskLocation]));
        }
        project.config.pool = reused ? pool.name : entry.pool;
        project.config.poolRunner = reused ? pool : entry.poolRunner;
        project.provide(FRESH_MODULES_KEY, reused);
      }
    },
    recycle: async () => {
      for (const entry of entries) await entry.reused.close();
    },
    close: async () => {
      for (const entry of entries) await entry.reused.close();
    },
  };
};

const DETECTED = new Set(["killed", "timeout"]);

// Check every test, even when its name changed or another failure decided
// the verdict. A suite hook reports its timeout outside the tests.
const hasTimeout = ({ testCases, body }) =>
  testCases.some(
    (testCase) => testCase.result().errors?.length > 0 && failureKind(testCase) === "timeout",
  ) || body.unhandled_errors.some((error) => TIMEOUT_MESSAGE.test(error.message));

/** The worker modes of a run request that share one worker for its files. */
const SHARED_MODES = new Set(["shared", "reused"]);

/** The start time of a test module in its worker, or infinity when unknown. */
const startTime = (testModule) => testModule.task?.result?.startTime ?? Number.POSITIVE_INFINITY;

/**
 * Sets the fail-fast value of a run on the root config and on each project.
 * The root value controls the cancellation of the pool. A worker reads the
 * serialized project config, and Vitest copies the root `bail` value into an
 * inline project only when it creates the project. Each run sets the value
 * again, so a run without bail never keeps the value of a mutant run.
 */
const setBail = (vitest, bail) => {
  const value = bail ? 1 : 0;
  vitest.config.bail = value;
  for (const project of vitest.projects) {
    project.config.bail = value;
  }
};

/**
 * Controls task location collection for each run. Dry runs always enable
 * `includeTaskLocation` so test line numbers are reported. Mutant runs and
 * worker checks restore each project's configured setting (defaulting to
 * `false` when unset), so projects whose tests read `task.location` keep
 * working while other projects avoid per-test stack-trace overhead.
 */
const createTaskLocationControl = (vitest) => {
  const rootOriginal = vitest.config.includeTaskLocation === true;
  const projectOriginal = new Map(
    vitest.projects.map((project) => [
      project,
      (project.config.includeTaskLocation ?? vitest.config.includeTaskLocation) === true,
    ]),
  );
  return (forDryRun) => {
    vitest.config.includeTaskLocation = forDryRun ? true : rootOriginal;
    for (const [project, original] of projectOriginal) {
      project.config.includeTaskLocation = forDryRun ? true : original;
    }
  };
};

const groupByFile = (specifications, root) => {
  const byFile = new Map();
  for (const specification of specifications) {
    const file = toPosix(relative(realPath(root), realPath(specification.moduleId)));
    byFile.set(file, [...(byFile.get(file) ?? []), specification]);
  }
  return byFile;
};

const requestedFiles = (files, byFile) =>
  files === undefined || files.length === 0
    ? [...byFile.keys()]
    : [...new Set(files.map((file) => toPosix(file)))];

/**
 * Selects the specifications of the test files as `[file, specification]`
 * pairs, ordered by file and then by project name. A file that more than one
 * project includes gives one pair for each project.
 */
const selectSpecifications = (specifications, root, files) => {
  const byFile = groupByFile(specifications, root);
  return requestedFiles(files, byFile)
    .toSorted(byCodeUnit)
    .flatMap((file) => {
      const matches = byFile.get(file);
      if (matches === undefined) {
        throw new CompanionError("test-file-missing", `not a Vitest test file: ${file}`);
      }
      return matches
        .toSorted((left, right) => byCodeUnit(left.project.name, right.project.name))
        .map((specification) => [file, specification]);
    });
};

/** The smallest epoch time in milliseconds that a start time can have. */
const EPOCH_FLOOR_MS = Date.UTC(2020, 0, 1);

/**
 * True when `testModule` started at or after `at` (epoch milliseconds), or
 * has no epoch start time. Vitest keeps the module of a file from its last
 * run. A file that bail cancels before it starts keeps the results of that
 * earlier run, for example a test timeout of a worker check, so these
 * results are not evidence of this run. A start time that is not an epoch
 * time cannot be compared with `at`, so the module counts.
 */
const startedSince = (testModule, at) => {
  const begun = testModule.task?.result?.startTime;
  return typeof begun !== "number" || begun < EPOCH_FLOOR_MS || begun >= at;
};

/**
 * Keeps the test modules of one run that started at or after `at`, in the
 * order of its specifications. The Vitest state also keeps the test modules
 * of earlier runs.
 */
const modulesOfRun = (testModules, specifications, at) => {
  const order = new Map(
    specifications.map((specification, index) => [
      moduleKey(specification.project, specification.moduleId),
      index,
    ]),
  );
  const position = (testModule) => order.get(moduleKey(testModule.project, testModule.moduleId));
  return testModules
    .filter((testModule) => position(testModule) !== undefined && startedSince(testModule, at))
    .toSorted((left, right) => position(left) - position(right));
};

const metaList = (meta, key) => (Array.isArray(meta[key]) ? meta[key] : []);

const testLine = (testCase) => testCase.location?.line ?? null;

const testDuration = (testCase) => testCase.diagnostic()?.duration ?? null;

const SETUP_PHASES = [
  "environmentSetupDuration",
  "prepareDuration",
  "collectDuration",
  "setupDuration",
  "duration",
];

/**
 * Gives the time of a test module outside its tests: environment setup,
 * module load and suite hooks such as `beforeAll`. The API adds it to the
 * watchdog wait of a run of the file, because `timeout_ms` covers only the
 * test durations.
 */
const moduleSetupMs = (testModule, entries) => {
  const diagnostic = testModule.diagnostic() ?? {};
  const total = SETUP_PHASES.reduce((sum, key) => sum + (diagnostic[key] ?? 0), 0);
  const tests = entries.reduce((sum, entry) => sum + (entry.report.duration_ms ?? 0), 0);
  return Math.max(0, total - tests);
};

/**
 * The failure fields of a failed test: its failure kind, and its first error
 * when it has one. A dry-run entry and a run entry carry the same fields.
 */
const failureFields = (testCase, directories) => {
  const fields = { failure_kind: failureKind(testCase) };
  const message = testErrorText(testCase.result().errors?.[0], directories);
  return message === null ? fields : { ...fields, message };
};

/** The dry-run report entry of one test, with the failure fields of a failed test. */
const dryRunReport = (testCase, base, directories) => {
  const report = { ...base, status: testStatus(testCase) ?? "skip" };
  return report.status === "fail" ? { ...report, ...failureFields(testCase, directories) } : report;
};

const isProbe = (id) => id.startsWith("r");

/**
 * True when the setup file took each reach probe after the last test of the
 * module, so that the module has each probe of its own run: the `aroundAll`
 * hook of the setup file marked it, the hooks run in stack order, and the
 * setup files run one after the other, so the hook of the setup file is the
 * outer one. Vitest 4.1 gives the worker the order of the root config, and
 * Vitest 5 the order of the project config, so both configs must agree.
 */
const ownsProbes = (testModule) => {
  const configs = [testModule.project.config, testModule.project.vitest?.config];
  return (
    testModule.meta().fallowOwnProbes === true &&
    configs.every((config) => {
      const sequence = config?.sequence ?? {};
      return sequence.hooks === "stack" && sequence.setupFiles !== "parallel";
    })
  );
};

/**
 * True when Vitest runs user setup files in parallel with the companion setup
 * file. A user setup file can then execute before the companion installs the
 * probe runtime, so its module and call probes can be lost.
 */
const hasParallelUserSetupFiles = (testModule, majorVersion) => {
  const configs =
    majorVersion >= 5
      ? [testModule.project.config]
      : [testModule.project.vitest?.config, testModule.project.config];
  return (
    configs.some((config) => config?.sequence?.setupFiles === "parallel") &&
    testModule.project.config.setupFiles.some((file) => file !== SETUP_FILE)
  );
};

/**
 * Moves the reach probes that fired outside each test of one dry-run module
 * (module loads, hooks, cleanups) to the hits of one test of the module, so
 * that the record of the file holds the probes of its own run, not the
 * probes of each file of the dry-run share. When the module does not own
 * each of its probes (see `ownsProbes`), or no test of it ran, the probes
 * stay static hits of the share, which holds them for each file of the
 * share. Gives the static hits that stay.
 */
const fileStaticProbes = (testModule, entries) => {
  const statics = entries.flatMap((entry) => entry.staticHits);
  const carrier = entries.find((entry) => hasRun(entry.report.status));
  const tail = metaList(testModule.meta(), "fallowTailProbes");
  if (carrier === undefined || !ownsProbes(testModule)) {
    return [...statics, ...tail];
  }
  const probes = [...statics.filter(isProbe), ...tail];
  if (probes.length > 0) carrier.hits = [...new Set([...carrier.hits, ...probes])];
  return statics.filter((id) => !isProbe(id));
};

/** Reads each test of one dry-run module with its hits, its loaded paths and its report entry. */
const readDryRunTests = (testModule, file, prefix, directories) => {
  const testCases = [...testModule.children.allTests()];
  const fullNames = testCases.map((testCase) => testCase.fullName);
  const names = uniqueNames(fullNames);
  const repeated = repeatedNameFlags(
    fullNames,
    testCases.map((testCase) => hasRun(testStatus(testCase))),
  );
  return testCases.map((testCase, index) => {
    const meta = testCase.meta();
    return {
      taskId: testCase.id,
      repeated: repeated[index],
      shared: isConcurrent(testCase),
      hits: metaList(meta, "fallowHits"),
      staticHits: metaList(meta, "fallowStaticHits"),
      loaded: metaList(meta, "fallowLoaded"),
      report: dryRunReport(
        testCase,
        {
          test_id: `${prefix}${file}${TEST_ID_SEPARATOR}${names[index]}`,
          file,
          name: names[index],
          line: testLine(testCase),
          duration_ms: testDuration(testCase),
        },
        directories,
      ),
    };
  });
};

/** The entry of a failed test, with its first error when it has one. */
const failedTestEntry = (testCase, testId, directories) => ({
  test_id: testId,
  status: "fail",
  ...failureFields(testCase, directories),
});

/** Gives the report entry of one test of a run, or no entry when it did not run. */
const runTestEntry = (testCase, testId, directories) => {
  const status = testStatus(testCase);
  if (testId === undefined || !hasRun(status)) return [];
  return status === "fail"
    ? [failedTestEntry(testCase, testId, directories)]
    : [{ test_id: testId, status }];
};

const collectRunTests = (testModules, testIdByTask, directories, root, testIdPrefix) => {
  let identityMismatch = false;
  const tests = testModules.flatMap((testModule) => {
    const testCases = [...testModule.children.allTests()];
    const names = uniqueNames(testCases.map((testCase) => testCase.fullName));
    const file = toPosix(relative(realPath(root), realPath(testModule.moduleId)));
    const prefix = testIdPrefix(testModule.project);
    return testCases.flatMap((testCase, index) => {
      const adoptedId = testIdByTask.get(testCase.id);
      if (adoptedId === undefined || !hasRun(testStatus(testCase))) return [];
      const collectedId = `${prefix}${file}${TEST_ID_SEPARATOR}${names[index]}`;
      if (collectedId !== adoptedId) {
        identityMismatch = true;
        return [];
      }
      return runTestEntry(testCase, adoptedId, directories);
    });
  });
  return { tests, identityMismatch };
};

/**
 * Sets the variables that the Vitest CLI sets before it calls `createVitest`.
 * The adapter calls `createVitest` directly, so without this step Vite sets
 * `NODE_ENV=development` and the test workers inherit it. A `NODE_ENV` value
 * of the environment stays, as with the CLI. The `options.env` values of the
 * init request come after this step, so they win.
 */
const setVitestEnv = () => {
  process.env.TEST = "true";
  process.env.VITEST = "true";
  process.env.NODE_ENV ??= "test";
};

/**
 * Vitest applies `VITEST_MAX_WORKERS` after the config options, so an
 * inherited value replaces the `maxWorkers: 1` of the adapter. The mutation
 * run starts one companion for each unit of `--concurrency`, and each
 * companion must run one worker. The step comes after the `options.env`
 * values, so no source of the variable can change the worker count.
 */
const WORKER_COUNT_ENV = "VITEST_MAX_WORKERS";

const clearWorkerCountEnv = () => {
  delete process.env[WORKER_COUNT_ENV];
};

/**
 * The project that loads a replay file: a project in Node (not browser mode)
 * whose root holds the file, the deepest root first. Without such a project,
 * the first project in Node, else the first project.
 */
const holdsPath = (root, path) => {
  const rel = relative(root, path);
  return rel !== ".." && !rel.startsWith(`..${sep}`) && !isAbsolute(rel);
};

const replayProject = (projects, path) => {
  const inNode = projects.filter((project) => project.config.browser?.enabled !== true);
  const holding = inNode
    .filter((project) => holdsPath(project.config.root, path))
    .toSorted((left, right) => right.config.root.length - left.config.root.length);
  return holding[0] ?? inNode[0] ?? projects[0];
};

/**
 * Creates the Vitest adapter for an `init` request. It starts one Vitest
 * instance with no file parallelism and one worker, and keeps the project
 * `isolate` setting.
 *
 * The companion reads this export from the `import()` namespace that
 * `loadAdapter` returns. The `ignoreExports` entry of the Fallow config
 * keeps it out of the unused-export and duplicate-export findings.
 */
export const createAdapter = async (init, loadVitest = loadProjectVitest) => {
  validateInit(init);
  const root = resolve(init.root);
  const { createVitest, version, workers } = await loadVitest(root);
  const majorVersion = parseVersion(version)?.[0] ?? 5;
  const overlay = buildOverlay(root, init.run_dir, init.path_map);
  const directories = errorDirectories(root, init.run_dir);
  const loaded = new Set();
  setVitestEnv();
  Object.assign(process.env, init.options?.env ?? {});
  clearWorkerCountEnv();

  const cacheOptions = moduleCacheOptions(version, root, init.run_dir);
  let onDryRunModuleEnd = null;
  const reporter = {
    onTestModuleEnd: (testModule) => onDryRunModuleEnd?.(testModule),
  };
  const vitest = await createVitestInstance({
    createVitest,
    init: { ...init, root },
    plugin: overlayPlugin(
      overlay,
      loaded,
      cacheOptions,
      new Set(init.options?.probe_only_files ?? []),
    ),
    cacheOptions,
    reporter,
  });
  await assertOverlayInEachProject(vitest);
  forceRunnerOptions(vitest, majorVersion);
  provideOverlay(vitest, overlay);
  const workDir = createWorkDir("fallow-mutation-vitest-", overlay);
  cacheWorkerCode(vitest, majorVersion, workDir.dir);
  provideSubprocessPreload(vitest, workDir.overlayPath);
  const freshModulesPerRun = vitest.projects.every(isProjectIsolated);
  const reloadInvalidates = !freshModulesPerRun && canInvalidateOnReload(vitest);
  const setTimeouts = createTimeoutControl(vitest.projects);
  const setTaskLocation = createTaskLocationControl(vitest);

  const allSpecifications = await vitest.globTestSpecifications();
  const fileOrder = await fileOrderSwitch(vitest, allSpecifications, !freshModulesPerRun);
  const initFiles = selectSpecifications(allSpecifications, root, init.options?.test_files);
  const testIndex = new Map();
  // With more than one project, a test id names its project, so that a file
  // that two projects include gives a distinct id for each project.
  const testIdPrefix = (project) =>
    vitest.projects.length > 1 ? `${project.name}${TEST_ID_SEPARATOR}` : "";

  const setShared = createIsolationControl(vitest.projects);
  // A run shares one worker for its test files, or also keeps the worker
  // process, only when its request names that mode. The API sends the mode
  // that a `check_workers` request proved for the same tests.
  const reuse = createReuseControl(vitest.projects, workers);
  const reload = async () => {
    if (freshModulesPerRun) return { method: "noop" };
    if (!reloadInvalidates) return { method: "restart_required" };
    await reuse.recycle();
    return { method: "invalidate" };
  };
  const runSpecifications = async (
    specifications,
    {
      mutantId,
      bail,
      timeoutMs = null,
      loopBudgetMs = null,
      shared = false,
      reusable = false,
      reuseProcess = null,
      recordArgs = false,
      includeTaskLocation = false,
    },
  ) => {
    provideActiveMutant(vitest, mutantId, loopBudgetMs);
    for (const project of vitest.projects) project.provide(RECORD_ARGS_KEY, recordArgs);
    // A mutant run in a shared worker keeps the worker process for the next
    // mutant run when its group allows it. Control and dry runs, and runs
    // without bail, start a new one. A worker check passes `reuseProcess` to
    // test the reused process.
    const reused = reuseProcess ?? (reusable && shared && bail && mutantId !== null);
    setTimeouts(reused ? reusedTimeout(timeoutMs) : timeoutMs);
    setBail(vitest, bail);
    setTaskLocation(includeTaskLocation);
    setShared(shared);
    fileOrder.fixed = shared;
    await reuse.select(reused);
    // Vitest copies the pool of the project into a specification when it
    // creates it, so a caller can create them only after the pool is set.
    const specs = typeof specifications === "function" ? specifications() : specifications;
    // Preserve the requested file order on overlay bail runs so the fastest
    // covering test file runs first before slower files are loaded.
    fileOrder.requested =
      mutantId === null && bail && !shared
        ? new Map(specs.map((spec, index) => [moduleKey(spec.project, spec.moduleId), index]))
        : null;
    const at = Date.now();
    let result;
    try {
      result = await withOverlayCheck(workDir.overlayPath, () =>
        vitest.runTestSpecifications(specs),
      );
    } finally {
      fileOrder.requested = null;
    }
    return {
      testModules: modulesOfRun(result.testModules, specs, at),
      unhandledErrors: result.unhandledErrors ?? [],
    };
  };

  const dryRunSelection = (files) =>
    files === undefined || files.length === 0
      ? initFiles
      : selectSpecifications(allSpecifications, root, files);

  /** Adds the tests of one dry-run module to the test index and the result. */
  const recordDryRunModule = (testModule, file, summary) => {
    const entries = readDryRunTests(
      testModule,
      file,
      testIdPrefix(testModule.project),
      directories,
    );
    for (const entry of entries) {
      for (const source of entry.loaded) loaded.add(source);
      testIndex.set(entry.report.test_id, {
        project: testModule.project,
        moduleId: testModule.moduleId,
        taskId: entry.taskId,
      });
      if (entry.repeated) summary.duplicates.add(entry.report.test_id);
      // Vitest derives a task id from the file path, the project name and
      // the position of the test in its file, so another companion of the
      // run can select the same test by it.
      const index =
        entry.report.status === "pass"
          ? { project: testModule.project.name, module: testModule.moduleId, task: entry.taskId }
          : undefined;
      summary.tests.push(index === undefined ? entry.report : { ...entry.report, index });
    }
    for (const id of fileStaticProbes(testModule, entries)) summary.staticHits.add(id);
    const meta = testModule.meta();
    for (const id of metaList(meta, "fallowChildStatics")) summary.staticHits.add(id);
    for (const id of metaList(meta, "fallowTailStatics")) summary.staticHits.add(id);
    for (const source of metaList(meta, "fallowChildLoaded")) loaded.add(source);
    if (meta.fallowChildLost === true || hasParallelUserSetupFiles(testModule, majorVersion)) {
      summary.incomplete.add(file);
    }
    Object.assign(summary.hits, Object.fromEntries(attributeHits(entries)));
    summary.setup[file] = (summary.setup[file] ?? 0) + moduleSetupMs(testModule, entries);
  };

  const dryRun = async (request, { reportProgress } = {}) => {
    validateDryRun(request);
    const selected = dryRunSelection(request.test_files);
    const started = performance.now();
    const specifications = selected.map(([, specification]) => specification);
    const fileByModule = new Map(
      selected.map(([file, spec]) => [moduleKey(spec.project, spec.moduleId), file]),
    );
    const reported = new Set();
    const total = fileByModule.size;
    onDryRunModuleEnd = (testModule) => {
      const key = moduleKey(testModule.project, testModule.moduleId);
      const file = fileByModule.get(key);
      if (file === undefined || reported.has(key)) return;
      reported.add(key);
      return reportProgress?.({ file, completed: reported.size, total });
    };
    let result;
    try {
      result = await runSpecifications(specifications, {
        mutantId: null,
        bail: false,
        includeTaskLocation: true,
      });
    } finally {
      onDryRunModuleEnd = null;
    }
    const summary = {
      tests: [],
      hits: {},
      staticHits: new Set(),
      duplicates: new Set(),
      incomplete: new Set(),
      setup: {},
    };
    for (const testModule of result.testModules) {
      const file = fileByModule.get(moduleKey(testModule.project, testModule.moduleId));
      recordDryRunModule(testModule, file, summary);
    }
    const report = dryRunResult({
      started,
      summary,
      errors: runErrors(result, root),
      pathMap: init.path_map,
      loaded,
    });
    if (summary.incomplete.size > 0) report.incomplete_files = [...summary.incomplete].toSorted();
    return report;
  };

  /**
   * Takes index entries of tests from the dry run of another companion of
   * the run. A later run can then select these tests with no dry run in this
   * companion.
   */
  const adopt = (request) => {
    validateAdopt(request);
    const projects = new Map(vitest.projects.map((project) => [project.name, project]));
    for (const { test_id: testId, index } of request.tests) {
      expectRequest(
        typeof index.project === "string" &&
          typeof index.module === "string" &&
          typeof index.task === "string",
        "a Vitest index entry needs the strings project, module and task",
      );
      const project = projects.get(index.project);
      expectRequest(project !== undefined, `unknown Vitest project: ${index.project}`);
      testIndex.set(testId, { project, moduleId: index.module, taskId: index.task });
    }
    return { tests: request.tests.length };
  };

  /**
   * Runs the dry-run test files once more with the recorder on, and gives
   * the recorded arguments. The test results of this pass count for
   * nothing, so a test that the wraps change never changes a run.
   */
  const record = async (request) => {
    validateRecord(request);
    const started = performance.now();
    const specifications = dryRunSelection(request.test_files).map(([, spec]) => spec);
    const result = await runSpecifications(specifications, {
      mutantId: null,
      bail: false,
      recordArgs: true,
    });
    const records = new Map();
    for (const testModule of result.testModules) {
      for (const testCase of testModule.children.allTests()) {
        addRecords(records, testCase.meta().fallowArgs);
      }
    }
    return {
      recorded_args: recordEntries(records),
      duration_ms: Math.round(performance.now() - started),
    };
  };

  /** Groups the requested tests into one specification for each test module. */
  const specificationsFor = (requested) => {
    const groups = new Map();
    const testIdByTask = new Map();
    for (const testId of requested) {
      const entry = testIndex.get(testId);
      expectRequest(entry !== undefined, `unknown test id (send dry_run first): ${testId}`);
      testIdByTask.set(entry.taskId, testId);
      const key = moduleKey(entry.project, entry.moduleId);
      const group = groups.get(key) ?? { ...entry, taskIds: [] };
      group.taskIds.push(entry.taskId);
      groups.set(key, group);
    }
    const specifications = [...groups.values()].map((group) =>
      group.project.createSpecification(group.moduleId, { testIds: group.taskIds }),
    );
    return { specifications, testIdByTask };
  };

  /** Builds the `run_result` body of one run of `requested`. */
  const describeRun = (request, requested, testIdByTask, result, started) => {
    const testCases = result.testModules.flatMap((testModule) => [
      ...testModule.children.allTests(),
    ]);
    const firstFailure = testCases.find(
      (testCase) => testIdByTask.has(testCase.id) && testStatus(testCase) === "fail",
    );
    const { tests, identityMismatch } = collectRunTests(
      result.testModules,
      testIdByTask,
      directories,
      root,
      testIdPrefix,
    );
    return {
      testCases,
      firstFailure,
      body: runResult({
        mutantId: request.mutant_id,
        tests,
        errors: runErrors(result, root),
        requestedCount: requested.length,
        durationMs: performance.now() - started,
        // Only the thread CPU clock makes a loop timeout final. Host load can
        // use wall time, so a wall-clock loop timeout gets the normal retry.
        loopTimeout: firstFailure !== undefined && hasErrorNamed(firstFailure, [LOOP_TIMEOUT_NAME]),
        runtimeError: identityMismatch,
      }),
    };
  };

  /**
   * The worker mode of one run: `reused` when a mutant run keeps the worker
   * process of the run before it, `shared` when its test files share one
   * worker, else `isolated`.
   */
  const workerModeOf = (request, { shared, reusable }) => {
    if (!shared) return "isolated";
    return reusable && request.bail && request.mutant_id !== null ? "reused" : "shared";
  };

  const runRequested = async (request, requested, { shared, reusable }) => {
    let testIdByTask;
    const specifications = () => {
      const selected = specificationsFor(requested);
      testIdByTask = selected.testIdByTask;
      return selected.specifications;
    };
    const started = performance.now();
    const result = await runSpecifications(specifications, {
      mutantId: request.mutant_id,
      bail: request.bail,
      timeoutMs: request.timeout_ms,
      loopBudgetMs: request.loop_budget_ms ?? null,
      shared,
      reusable,
    });
    const described = describeRun(request, requested, testIdByTask, result, started);
    const workerMode = workerModeOf(request, { shared, reusable });
    return { result, ...described, body: { ...described.body, worker_mode: workerMode } };
  };

  /**
   * The requested tests of the module that decided a kill in a shared run,
   * or null when that module ran first in the worker. A module that ran
   * first had a fresh worker, as in an isolated run.
   */
  const laterDecidingTests = (requested, result, firstFailure, polluted) => {
    const failing = result.testModules.filter(
      (testModule) =>
        moduleErrors(testModule, root).length > 0 ||
        [...testModule.children.allTests()].some((testCase) => testStatus(testCase) === "fail"),
    );
    if (firstFailure === undefined && failing.length === 0) return null;
    // The module that failed first in the worker decided the status.
    const deciding = failing.reduce(
      (earliest, testModule) =>
        earliest === undefined || startTime(testModule) < startTime(earliest)
          ? testModule
          : earliest,
      undefined,
    );
    if (deciding === undefined) return null;
    if (!polluted) {
      if (result.testModules.length < 2) return null;
      const first = result.testModules.reduce((earliest, testModule) =>
        startTime(testModule) < startTime(earliest) ? testModule : earliest,
      );
      if (first === deciding) return null;
    }
    const key = moduleKey(deciding.project, deciding.moduleId);
    const tests = requested.filter((testId) => {
      const entry = testIndex.get(testId);
      return moduleKey(entry.project, entry.moduleId) === key;
    });
    return tests.length > 0 ? tests : null;
  };

  /** True when each requested test passed and the run has no error outside a test. */
  const eachPassed = (result, requested, testIdByTask) => {
    if (runErrors(result, root).length > 0) return false;
    const passed = result.testModules
      .flatMap((testModule) => [...testModule.children.allTests()])
      .filter((testCase) => testIdByTask.has(testCase.id) && testStatus(testCase) === "pass");
    return passed.length === requested.length;
  };

  /**
   * Runs the requested tests with no active mutant in one shared worker and
   * gives true when each test passes. With `reuseProcess`, the run uses the
   * reused worker process. The first failure decides the round, so bail stops
   * it: a second test that waits forever then does not add a test timeout.
   */
  const passesShared = async (requested, timeoutMs, reuseProcess) => {
    try {
      let testIdByTask;
      const result = await runSpecifications(
        () => {
          const selected = specificationsFor(requested);
          testIdByTask = selected.testIdByTask;
          return selected.specifications;
        },
        { mutantId: null, bail: true, timeoutMs, shared: true, reuseProcess },
      );
      return eachPassed(result, requested, testIdByTask);
    } catch {
      return false;
    }
  };

  /** True when the requested tests are in one test file of one project. */
  const isOneModule = (requested) => {
    const first = testIndex.get(requested[0]);
    return requested.every((testId) => {
      const entry = testIndex.get(testId);
      return entry?.project === first?.project && entry?.moduleId === first?.moduleId;
    });
  };

  /**
   * Decides the worker mode of later runs of the requested tests. The API
   * sends only tests that passed in the dry run. The first round runs them
   * in one worker of a new reused process. The second round loads each
   * module a second time in the same process, which shows a module that
   * fails when it loads again. A first round that fails gets the plain
   * shared check. The mode is `isolated` when no round passes.
   */
  const workerModeFor = async (requested, timeoutMs) => {
    if (!freshModulesPerRun) return "isolated";
    // A single file needs a fresh worker to decide every verdict anyway.
    // A speculative run cannot narrow the confirmation to fewer files.
    if (isOneModule(requested)) return "isolated";
    if (!reuse.available) {
      return (await passesShared(requested, timeoutMs, false)) ? "shared" : "isolated";
    }
    await reuse.recycle();
    if (await passesShared(requested, timeoutMs, true)) {
      if (await passesShared(requested, timeoutMs, true)) {
        return "reused";
      }
      await reuse.recycle();
      return "shared";
    }
    await reuse.recycle();
    return (await passesShared(requested, timeoutMs, false)) ? "shared" : "isolated";
  };

  const checkWorkers = async (request) => {
    validateCheckWorkers(request);
    const requested = [...new Set(request.test_ids)];
    for (const testId of requested) {
      expectRequest(testIndex.has(testId), `unknown test id (send dry_run first): ${testId}`);
    }
    const started = performance.now();
    const workerMode = await workerModeFor(requested, request.timeout_ms);
    return { worker_mode: workerMode, duration_ms: Math.round(performance.now() - started) };
  };

  const run = async (request) => {
    validateRun(request);
    const requested = [...new Set(request.test_ids)];
    // A worker check runs without a mutant. Even the same test can take a
    // different branch under mutation and leave state in a dependency.
    // Only reuse a process when the scheduler will retry a pass in isolation.
    // A run without bail reports each killing test, and a file that runs
    // earlier in a shared worker can hide one.
    const shared =
      freshModulesPerRun &&
      request.bail &&
      SHARED_MODES.has(request.worker_mode) &&
      !request.isolate_passing_batches;
    const reusable =
      shared &&
      request.worker_mode === "reused" &&
      reuse.available &&
      request.share_process === true;
    const isolated = { shared: false, reusable: false };
    const runs = [];
    const execute = async (testIds, mode) => {
      const result = await runRequested(request, testIds, mode);
      runs.push({
        worker_mode: result.body.worker_mode,
        duration_ms: result.body.duration_ms,
      });
      return result;
    };
    const finish = (selected) => {
      if (runs.length <= 1) return selected.body;
      const totalMs = runs.reduce((sum, entry) => sum + entry.duration_ms, 0);
      return { ...selected.body, duration_ms: totalMs, worker_runs: runs };
    };
    const outcome = await execute(requested, { shared, reusable });
    const polluted = outcome.testCases.some((testCase) => testCase.meta().fallowPolluted);
    // A timeout can leave a pending promise that the worker state check
    // cannot see. Close the worker before confirmation or the next mutant.
    if (polluted || (outcome.body.worker_mode === "reused" && hasTimeout(outcome))) {
      await reuse.recycle();
    }
    const reused = outcome.body.worker_mode === "reused";
    if (outcome.body.status === "host_failure") return finish(outcome);
    // State of an earlier mutant or of an earlier file of the worker can hide
    // a failure. The isolated retry decides such a pass, so a kill there is no
    // disagreement with this run.
    if (
      outcome.body.status === "survived" &&
      (reused || (shared && request.share_process === true && !isOneModule(requested)))
    ) {
      return { ...outcome.body, shared_process: true };
    }
    // A reused process may also report an error outside any test, for
    // example from a pending promise. Without a deciding test, retry all.
    if (reused && (!DETECTED.has(outcome.body.status) || outcome.firstFailure === undefined)) {
      return finish(await execute(requested, isolated));
    }
    if (!shared || !DETECTED.has(outcome.body.status)) return finish(outcome);
    // A mutant can leave state in a module that a later test file of the
    // shared worker reads, which an isolated run never shows. A kill in a
    // later file, a polluted worker or any reused process must also kill
    // in a fresh worker. Use that worker's evidence for a reused run: the
    // earlier state can change which test failed and why.
    const later = laterDecidingTests(
      requested,
      outcome.result,
      outcome.firstFailure,
      polluted || reused,
    );
    if (later === null) return finish(reused ? await execute(requested, isolated) : outcome);
    const alone = await execute(later, isolated);
    if (DETECTED.has(alone.body.status)) return finish(reused ? alone : outcome);
    if (reusable) await reuse.recycle();
    if (later.length === requested.length) return finish(alone);
    return finish(await execute(requested, isolated));
  };

  /**
   * Gives the files of the request that the selected projects do not list
   * and that an unselected project lists. A second Vitest instance with no
   * project filter lists the test files of each project. It runs no test,
   * and it closes after the listing.
   */
  const listUnselected = async (request) => {
    validateListUnselected(request);
    const selected = new Set(initFiles.map(([file]) => file));
    const candidates = [...new Set(request.test_files.map(toPosix))].filter(
      (file) => !selected.has(file),
    );
    if (candidates.length === 0 || (init.options?.projects ?? []).length === 0) {
      return { test_files: [] };
    }
    const unfiltered = await createVitestInstance({
      createVitest,
      init: { ...init, root, options: { ...init.options, projects: [] } },
      plugin: { name: LIST_PLUGIN },
      cacheOptions,
    });
    try {
      const listed = groupByFile(await unfiltered.globTestSpecifications(), root);
      return { test_files: candidates.filter((file) => listed.has(file)).toSorted(byCodeUnit) };
    } finally {
      await unfiltered.close();
    }
  };

  /** Runs one replay call as the only test of a run, in a new worker. */
  const replayCall = async (project, request, call) => {
    const testTimeoutMs = request.call_timeout_ms + REPLAY_TEST_MARGIN_MS;
    for (const each of vitest.projects) {
      each.provide(REPLAY_KEY, { ...request, ...call, test_timeout_ms: testTimeoutMs });
    }
    const result = await runSpecifications(() => [project.createSpecification(REPLAY_FILE)], {
      mutantId: null,
      bail: false,
      timeoutMs: testTimeoutMs,
    });
    const testCase = result.testModules.flatMap((testModule) => [
      ...testModule.children.allTests(),
    ])[0];
    const replayed = testCase?.meta().fallowReplay;
    if (isPlainObject(replayed)) return replayed;
    const errors = [
      ...runErrors(result, root).map((error) => error.message),
      ...(testCase?.result().errors ?? []).map((error) => errorMessage(error)),
    ];
    throw new CompanionError(
      "internal",
      `the replay test gave no result${errors.length > 0 ? `: ${errors.join("; ")}` : ""}`,
    );
  };

  /**
   * Runs each call of the replay in its own run, so each call has a new
   * worker: globals, the environment and leftover timers of one call never
   * reach the next call or the other side.
   */
  const replay = async (request) => {
    validateReplay(request);
    const entry = replayEntry(overlay, request.file);
    const project = replayProject(vitest.projects, entry.path);
    const started = performance.now();
    const calls = [];
    for (let index = 1; index <= request.calls; index += 1) {
      for (const side of SIDES) {
        const call = await replayCall(project, request, { side, module_path: entry.path });
        calls.push({ side, index, ...call });
      }
    }
    return { calls, duration_ms: Math.round(performance.now() - started) };
  };

  return {
    runnerVersion: version,
    testFiles: [...new Set(initFiles.map(([file]) => file))],
    capabilities: vitestCapabilities(freshModulesPerRun),
    notes: runnerNotes(vitest.projects),
    dryRun,
    adopt,
    checkWorkers,
    run,
    replay,
    record,
    listUnselected,
    reload,
    close: async () => {
      try {
        await reuse.close();
        await vitest.close();
      } finally {
        workDir.remove();
      }
    },
  };
};

/**
 * The parts of the adapter that the Vitest plugin of a test run of the
 * project uses (`test-run/vitest.mjs`), so that its facts come from the same
 * code as a dry run.
 */
export const testRunParts = {
  overlayPlugin,
  readDryRunTests,
  ownsProbes,
  metaList,
  moduleSetupMs,
  moduleErrors,
  relativeTestFile,
  wasRetried,
  isProjectIsolated,
  vitestCapabilities,
  SETUP_FILE,
  SUBPROCESS_PRELOAD,
  ACTIVE_MUTANT_KEY,
  LOOP_BUDGET_KEY,
  OVERLAY_KEY,
  SUBPROCESS_PRELOAD_KEY,
  FRESH_MODULES_KEY,
  RECORD_ARGS_KEY,
};
