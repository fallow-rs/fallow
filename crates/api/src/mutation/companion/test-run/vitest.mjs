// Generated from tools/mutation-runner/src/test-run/vitest.mjs. Do not edit.
/**
 * The Vitest plugin of a test run of the project that writes the dry-run
 * facts of a mutation plan (`fallow mutation test-run`).
 *
 * The `fallow/vitest` entry of the npm package loads this module from the
 * companion that the binary installed, so the plugin code is always the code
 * of the binary that reads the facts. The plugin:
 *
 * - serves the instrumented copy of each plan file (the overlay plugin of
 *   the adapter);
 * - puts the setup file of the runtime first in each project, with no
 *   active mutant, so that each test records its hits in `task.meta`;
 * - adds a reporter that writes the facts of each test file at the end of
 *   the run, to a facts file of its own process in the plan directory.
 *
 * It keeps every option of the run of the project: pool, workers, file
 * parallelism, retry, timeouts and reporters. An option that makes the facts
 * unlike the facts of a dry run marks a file or the whole run as unusable,
 * and the mutation run then dry-runs those files itself.
 *
 * A fault of the plugin never fails the tests: each hook catches its errors,
 * prints one line on stderr, and the run writes no facts.
 */
import { renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { testRunParts as parts } from "../adapters/vitest.mjs";
import { createWorkDir } from "../adapters/child-process.mjs";
import {
  TEST_ID_SEPARATOR,
  attributeHits,
  buildOverlay,
  errorDirectories,
} from "../adapters/common.mjs";

/** The version of the plan file shape that this plugin reads. */
const PLAN_FORMAT = 2;
/** The version of the facts file shape that this plugin writes. */
const FACTS_FORMAT = 2;

/**
 * Each reason that the plugin writes. The mutation run reports them in
 * `cache.test_run`. A Rust test checks that each value is in the reason table
 * of the report.
 */
const REASONS = Object.freeze({
  watchMode: "watch-mode",
  testNameFilter: "test-name-filter",
  shard: "shard",
  isolateFalse: "isolate-false",
  vmPool: "vm-pool",
  coverageCustom: "coverage-custom",
  coverageEnabled: "coverage-enabled",
  cliOption: "cli-option",
  unknownOptions: "unknown-options",
  runInterrupted: "run-interrupted",
  bail: "bail",
  setupFileCount: "setup-file-count",
  browserProject: "browser-project",
  retriedTest: "retried-test",
  moduleNotFinished: "module-not-finished",
  failedTest: "failed-test",
  noHitRecord: "no-hit-record",
  fileInTwoProjects: "file-in-two-projects",
});

/**
 * The command-line options of Vitest that cannot change which tests run,
 * their result or their hits, with the reason. Each other option refuses the
 * facts of the run (`cli-option`), because a companion reads only the config
 * file. Vitest also lists the one-letter alias of each option that the
 * command line used; the long name is always next to it, so the check skips
 * the aliases.
 */
const ALLOWED_CLI_OPTIONS = Object.freeze({
  "--": "the argument separator",
  run: "the run mode; watch mode has its own reason",
  watch: "the run mode; watch mode has its own reason",
  color: "the output colors",
  reporter: "the output format",
  reporters: "the output format",
  outputFile: "the output file of a reporter",
  silent: "the console output of the tests",
  hideSkippedTests: "the output of skipped tests",
  printConsoleTrace: "the output of console calls",
  includeTaskLocation: "the location fields of the report",
  logHeapUsage: "the output of the heap size",
  clearScreen: "the terminal",
  passWithNoTests: "the exit code of a run with no test",
  cache: "the transform cache of Vite",
  maxWorkers: "the worker count; the facts of a test file do not depend on it",
  minWorkers: "the worker count; the facts of a test file do not depend on it",
  fileParallelism: "the worker count; the facts of a test file do not depend on it",
  pool: "the pool; a vm pool has its own reason",
  isolate: "the isolation; isolate false has its own reason",
  coverage: "the coverage report; a custom provider has its own reason",
  retry: "the retries; a retried test marks its file",
  bail: "the stop after a failure; a stopped run has its own reason",
  shard: "the shard; a shard has its own reason",
  testNamePattern: "the test name filter; it has its own reason",
  dir: "the test file selection; a file that does not run falls back",
  changed: "the test file selection; a file that does not run falls back",
  related: "the test file selection; a file that does not run falls back",
  exclude: "the test file selection; a file that does not run falls back",
  config: "the config file; the mutation run compares it with the plan",
  project: "the projects; the mutation run compares them with the plan",
  root: "the root; the mutation run compares it with the plan",
});

/**
 * The coverage providers whose runs gave the same facts and verdicts as a
 * dry run. A custom provider can transform the served instrumented copy in
 * an unknown way, so its run gives no facts.
 */
const ACCEPTED_COVERAGE_PROVIDERS = new Set(["v8", "istanbul"]);

/** The vm pools run no setup file with the synchronous module hooks. */
const isVmPool = (project) => String(project.config.pool ?? "").startsWith("vm");

const isFilter = (value) => typeof value === "string" || value instanceof RegExp;

const customCoverage = (vitest) => {
  const coverage = vitest.config.coverage;
  return coverage?.enabled === true && !ACCEPTED_COVERAGE_PROVIDERS.has(coverage.provider ?? "v8");
};

/**
 * The options of the command line, or of the API call that started Vitest.
 * Vitest 4 keeps them on `_cliOptions`, Vitest 5 on `config.cliOptions`. A
 * tool that starts Vitest through its API passes its options in the same
 * object, so the same allow list applies to it.
 */
const startOptions = (vitest) => vitest._cliOptions ?? vitest.config.cliOptions;

/** The options outside the allow list, with no one-letter alias. */
const refusedOptions = (vitest) =>
  Object.keys(startOptions(vitest) ?? {}).filter(
    (key) => key.length > 1 && !Object.hasOwn(ALLOWED_CLI_OPTIONS, key),
  );

/** Each run-level reason that makes each fact of the run unusable, with its check. */
const RUN_CHECKS = [
  [REASONS.watchMode, (vitest) => Boolean(vitest.config.watch)],
  [REASONS.testNameFilter, (vitest) => isFilter(vitest.config.testNamePattern)],
  [REASONS.shard, (vitest) => vitest.config.shard !== undefined && vitest.config.shard !== null],
  [
    REASONS.isolateFalse,
    (vitest) => vitest.projects.some((project) => project.config.isolate === false),
  ],
  [REASONS.vmPool, (vitest) => vitest.projects.some(isVmPool)],
  [REASONS.coverageCustom, customCoverage],
  [REASONS.unknownOptions, (vitest) => startOptions(vitest) === undefined],
  [REASONS.cliOption, (vitest) => refusedOptions(vitest).length > 0],
];

/** The run-level reasons that make each fact of the run unusable. */
const runReasons = (vitest) =>
  RUN_CHECKS.filter(([, check]) => check(vitest)).map(([reason]) => reason);

/** The file-level reasons, from the project of the module and its tests. */
const fileReasons = (testModule, entries, testCases) => {
  const reasons = [];
  if (testModule.project.config.browser?.enabled === true) reasons.push(REASONS.browserProject);
  if (testCases.some((testCase) => parts.wasRetried(testCase))) reasons.push(REASONS.retriedTest);
  const state = testModule.state();
  if (state !== "passed" && state !== "failed" && state !== "skipped") {
    reasons.push(REASONS.moduleNotFinished);
  }
  if (entries.some((entry) => entry.report.status === "fail")) reasons.push(REASONS.failedTest);
  // A test that ran without the setup file of the runtime has no hit
  // record, and its empty hits would read as "no coverage".
  const ran = testCases.filter((testCase) => {
    const result = testCase.result().state;
    return result === "passed" || result === "failed";
  });
  if (ran.some((testCase) => !Array.isArray(testCase.meta().fallowHits))) {
    reasons.push(REASONS.noHitRecord);
  }
  return reasons;
};

/**
 * Writes `text` to `path` through a new temporary file and a rename, so a
 * reader never sees half a file, and a symlink at `path` is replaced, not
 * written through.
 */
const writeAtomically = (path, text) => {
  const temporary = `${path}.tmp`;
  rmSync(temporary, { force: true });
  writeFileSync(temporary, text, { flag: "wx" });
  renameSync(temporary, path);
};

/**
 * The facts file of this process in the plan directory. Each Vitest process
 * of a test run writes its own file, and the mutation run joins them by test
 * file.
 */
const factsPath = (plan) =>
  join(plan.facts_dir, `facts-${process.pid}-${Date.now().toString(36)}.json`);

/** Prints the one line of the plugin on stderr. */
const say = (message) => {
  process.stderr.write(`fallow: ${message}\n`);
};

/** Runs `step`, and turns an error into one line: a fault never fails the tests. */
const guarded = (what, step) => {
  try {
    return step();
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    say(`${what} failed (${message}); the test run writes no mutation facts`);
    return undefined;
  }
};

/** The facts of one test module. */
const moduleFacts = (testModule, file, prefix, directories) => {
  const testCases = [...testModule.children.allTests()];
  const entries = parts.readDryRunTests(testModule, file, prefix, directories);
  const meta = testModule.meta();
  const loaded = new Set([
    ...entries.flatMap((entry) => entry.loaded),
    ...parts.metaList(meta, "fallowChildLoaded"),
  ]);
  // The reach probes after the last test of the file (its `afterAll` hooks
  // and cleanups) and the hits of the Node children outside each test are
  // static hits of the file too. `own_probes` says that the file has each
  // probe of its own run, so the mutation run can write its reach record
  // (see `ownsProbes` of the adapter). A child that ended without its hits
  // leaves the record incomplete.
  const staticHits = new Set([
    ...entries.flatMap((entry) => entry.staticHits),
    ...parts.metaList(meta, "fallowTailProbes"),
    ...parts.metaList(meta, "fallowChildStatics"),
  ]);
  const seenOf = new Map(
    testCases.map((testCase) => [testCase.id, testCase.meta().fallowSeenTest === true]),
  );
  const seen = testCases.some((testCase) => testCase.meta().fallowSeen === true);
  return {
    loaded,
    facts: {
      project: testModule.project.name,
      tests: entries.map((entry) => ({
        test_id: entry.report.test_id,
        duration_ms: entry.report.duration_ms,
        status: entry.report.status,
        seen: seenOf.get(entry.taskId) ?? false,
        ...(entry.report.status === "pass"
          ? {
              index: {
                project: testModule.project.name,
                module: testModule.moduleId,
                task: entry.taskId,
              },
            }
          : {}),
      })),
      hits: Object.fromEntries(attributeHits(entries)),
      static_hits: [...staticHits].toSorted(),
      own_probes: parts.ownsProbes(testModule) && meta.fallowChildLost !== true,
      setup_ms: Math.round(parts.moduleSetupMs(testModule, entries) * 1000) / 1000,
      duplicate_test_ids: entries
        .filter((entry) => entry.repeated)
        .map((entry) => entry.report.test_id),
      seen,
      unusable: fileReasons(testModule, entries, testCases),
    },
  };
};

/** The reasons of the end state of the run that make each fact unusable. */
const endReasons = (vitest, testModules, reason) => {
  const reasons = [];
  if (reason === "interrupted") reasons.push(REASONS.runInterrupted);
  // `--bail` stops the run after a failure, so later files did not run and
  // earlier files can be cut off.
  const failed = testModules.some((testModule) => testModule.state() === "failed");
  if ((vitest.config.bail ?? 0) > 0 && failed) reasons.push(REASONS.bail);
  // Each test file must run the setup file once. Twice registers two
  // `afterEach` hooks, and the second one stores empty hits.
  const once = vitest.projects.every(
    (project) => project.config.setupFiles.filter((file) => file === parts.SETUP_FILE).length === 1,
  );
  if (!once) reasons.push(REASONS.setupFileCount);
  return reasons;
};

/** Adds the facts of each test module to `facts`, and its served files to `loaded`. */
const addModules = (facts, testModules, context) => {
  const { vitest, root, directories, loaded } = context;
  const multi = vitest.projects.length > 1;
  for (const testModule of testModules) {
    const file = parts.relativeTestFile(root, testModule.moduleId);
    const prefix = multi ? `${testModule.project.name}${TEST_ID_SEPARATOR}` : "";
    facts.unhandled_errors.push(...parts.moduleErrors(testModule, root));
    const module = moduleFacts(testModule, file, prefix, directories);
    for (const path of module.loaded) loaded.add(path);
    const earlier = facts.files[file];
    if (earlier === undefined) facts.files[file] = module.facts;
    else earlier.unusable.push(REASONS.fileInTwoProjects);
  }
};

/** The facts that say which run this was: the projects, the config and the root. */
const runIdentity = (vitest) => {
  const options = startOptions(vitest) ?? {};
  const filter = options.project ?? [];
  return {
    projects: vitest.projects.map((project) => project.name).toSorted(),
    project_filter: (Array.isArray(filter) ? filter : [filter]).map(String).toSorted(),
    config_option: typeof options.config === "string",
    config_file: vitest.vite?.config?.configFile ?? null,
    root_option: typeof options.root === "string",
    root: vitest.config.root,
    cwd: process.cwd(),
  };
};

/** The one line of the end of the run, from the view of this process. */
const summary = (facts) => {
  if (facts.unusable.length > 0) {
    const refused = refusedOptions(facts.vitest);
    const detail = refused.length > 0 ? `: --${refused.join(", --")}` : "";
    return `wrote no usable mutation facts (${facts.unusable[0]}${detail})`;
  }
  const files = Object.values(facts.files);
  const unusable = files.filter((entry) => entry.unusable.length > 0);
  const counts = new Map();
  for (const entry of unusable)
    counts.set(entry.unusable[0], (counts.get(entry.unusable[0]) ?? 0) + 1);
  const detail = [...counts].map(([reason, count]) => `${reason} ${count}`).join(", ");
  const usable = files.length - unusable.length;
  return `recorded the mutation facts of ${usable} test ${usable === 1 ? "file" : "files"}${
    unusable.length > 0 ? ` (${unusable.length} unusable: ${detail})` : ""
  }`;
};

const createReporter = (context) => ({
  onTestRunEnd(testModules, unhandledErrors, reason) {
    guarded("the mutation facts write", () => {
      const { vitest, plan, root, loaded } = context;
      const facts = {
        format: FACTS_FORMAT,
        plan_id: plan.plan_id,
        nonce: plan.nonce,
        runner_version: vitest.version,
        runtime_version: process.version,
        capabilities: parts.vitestCapabilities(
          vitest.projects.every((project) => project.config.isolate !== false),
        ),
        ...runIdentity(vitest),
        files: {},
        unhandled_errors: unhandledErrors.map((error) => ({
          file: parts.relativeTestFile(root, error?.VITEST_TEST_PATH),
        })),
        unusable: [...runReasons(vitest), ...endReasons(vitest, testModules, reason)],
      };
      addModules(facts, testModules, context);
      // The overlay plugin records the served plan files of the whole run, not
      // of each file, as in a dry run. Each file carries that set: a mutation
      // run reads the union of the loaded files of its dry-run files.
      const paths = new Set(Object.keys(plan.path_map));
      const runLoaded = [...loaded].filter((path) => paths.has(path)).toSorted();
      for (const entry of Object.values(facts.files)) entry.loaded = runLoaded;
      writeAtomically(factsPath(plan), JSON.stringify(facts));
      say(summary({ ...facts, vitest }));
    });
    guarded("the clean-up of the mutation work directory", () => context.workDir?.remove());
  },
});

/** A refusal of the whole run, written when the run cannot record facts. */
const refusalReporter = (plan, reason) => ({
  onTestRunEnd: () =>
    guarded("the mutation facts write", () => {
      writeAtomically(
        factsPath(plan),
        JSON.stringify({
          format: FACTS_FORMAT,
          plan_id: plan.plan_id,
          nonce: plan.nonce,
          runner_version: "",
          runtime_version: process.version,
          capabilities: parts.vitestCapabilities(true),
          files: {},
          unusable: [reason],
        }),
      );
      say(`wrote no usable mutation facts (${reason})`);
    }),
});

/**
 * The reason why the run must serve no instrumented file, or null. A vm pool
 * cannot run the setup file. A coverage report of the run would count the
 * instrumented copies of the planned files, so coverage needs the opt-in
 * `fallowMutation({ coverage: true })`. `configureVitest` is the first hook
 * that sees the resolved coverage setting of the config and the command
 * line, and it runs before Vite serves a module.
 */
const plainRunReason = (vitest, options) => {
  if (vitest.projects.some(isVmPool)) return REASONS.vmPool;
  if (vitest.config.coverage?.enabled === true && options.coverage !== true) {
    return REASONS.coverageEnabled;
  }
  return null;
};

/** Sets up each project of `vitest` for the facts, and adds the reporter. */
const configure = (vitest, { plan, root, overlay, served, options }) => {
  const plain = plainRunReason(vitest, options);
  if (plain !== null) {
    // The run serves no instrumented file and adds no setup file, so it is a
    // plain run of the project. It writes only the refusal.
    overlay.clear();
    vitest.config.reporters.push(refusalReporter(plan, plain));
    return;
  }
  const workDir = createWorkDir("fallow-mutation-test-run-", overlay);
  const preload = new URL(parts.SUBPROCESS_PRELOAD);
  preload.searchParams.set("overlay", workDir.overlayPath);
  const entries = Object.fromEntries(
    [...overlay].map(([path, entry]) => [path, { source: entry.source, target: entry.target }]),
  );
  for (const project of vitest.projects) {
    if (!project.config.setupFiles.includes(parts.SETUP_FILE)) {
      project.config.setupFiles = [parts.SETUP_FILE, ...project.config.setupFiles];
    }
    project.provide(parts.ACTIVE_MUTANT_KEY, null);
    project.provide(parts.LOOP_BUDGET_KEY, null);
    project.provide(parts.FRESH_MODULES_KEY, false);
    project.provide(parts.RECORD_ARGS_KEY, false);
    project.provide(parts.OVERLAY_KEY, entries);
    project.provide(parts.SUBPROCESS_PRELOAD_KEY, preload.href);
  }
  vitest.config.reporters.push(
    createReporter({
      vitest,
      plan,
      root,
      directories: errorDirectories(root, plan.run_dir),
      loaded: served,
      workDir,
    }),
  );
};

/**
 * The plugins of a test run of `plan`, the parsed `plan.json` that
 * `fallow mutation test-run` wrote. `options.coverage` accepts a run with
 * the V8 or the Istanbul coverage provider; its coverage report of the
 * planned files is then not valid.
 */
// fallow-ignore-next-line unused-export -- the `fallow/vitest` entry imports this module by its installed path
export const testRunPlugins = (plan, options = {}) => {
  if (plan?.format !== PLAN_FORMAT) {
    throw new Error(`fallow: the test run plan has format ${plan?.format}, not ${PLAN_FORMAT}`);
  }
  const root = resolve(plan.root);
  const overlay = buildOverlay(root, plan.run_dir, plan.path_map);
  const served = new Set();
  const overlayPlugin = parts.overlayPlugin(overlay, served, {});
  const configured = new WeakSet();
  const factsPlugin = {
    name: "fallow-mutation-test-run",
    // Vitest gives the root plugins to no inline project, so the plugin adds
    // itself to each one, as the overlay plugin does.
    config(config) {
      guarded("the mutation plugin setup", () => {
        const projects = config.test?.projects;
        if (!Array.isArray(projects)) return;
        config.test.projects = projects.map((project) =>
          typeof project === "object" && project !== null && !Array.isArray(project)
            ? { ...project, plugins: [...(project.plugins ?? []), factsPlugin] }
            : project,
        );
      });
    },
    configureVitest({ vitest }) {
      if (configured.has(vitest)) return;
      configured.add(vitest);
      guarded("the mutation plugin setup", () =>
        configure(vitest, { plan, root, overlay, served, options }),
      );
    },
  };
  return [overlayPlugin, factsPlugin];
};
