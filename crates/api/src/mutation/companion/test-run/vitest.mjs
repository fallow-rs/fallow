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
 *   the run.
 *
 * It keeps every option of the run of the project: pool, workers, file
 * parallelism, retry, timeouts and reporters. An option that makes the facts
 * unlike the facts of a dry run marks a file or the whole run as unusable,
 * and the mutation run then dry-runs those files itself.
 */
import { renameSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

import { testRunParts as parts } from "../adapters/vitest.mjs";
import { createWorkDir } from "../adapters/child-process.mjs";
import {
  TEST_ID_SEPARATOR,
  attributeHits,
  buildOverlay,
  errorDirectories,
} from "../adapters/common.mjs";

/** The version of the plan file shape that this plugin reads. */
const PLAN_FORMAT = 1;
/** The version of the facts file shape that this plugin writes. */
const FACTS_FORMAT = 1;

/** The command-line options that make the facts unlike the facts of a dry run. */
const CLI_ONLY_OPTIONS = ["sequence", "maxConcurrency"];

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

/** Each run-level reason that makes each fact of the run unusable, with its check. */
const RUN_CHECKS = [
  ["watch-mode", (vitest) => Boolean(vitest.config.watch)],
  ["test-name-filter", (vitest) => isFilter(vitest.config.testNamePattern)],
  ["shard", (vitest) => vitest.config.shard !== undefined && vitest.config.shard !== null],
  [
    "isolate-false",
    (vitest) => vitest.projects.some((project) => project.config.isolate === false),
  ],
  ["vm-pool", (vitest) => vitest.projects.some(isVmPool)],
  ["coverage-custom", customCoverage],
];

/**
 * The command-line options that a companion does not see. They change the
 * facts: concurrent tests share their hits, so the hits of each test differ
 * from the hits of a dry run. Vitest 4 keeps these options on `_cliOptions`,
 * Vitest 5 on `config.cliOptions`.
 */
const cliReasons = (vitest) => {
  const cli = vitest._cliOptions ?? vitest.config.cliOptions ?? {};
  return CLI_ONLY_OPTIONS.filter((option) => cli[option] !== undefined).map(
    (option) => `cli-${option}`,
  );
};

/** The run-level reasons that make each fact of the run unusable. */
const runReasons = (vitest) => [
  ...RUN_CHECKS.filter(([, check]) => check(vitest)).map(([reason]) => reason),
  ...cliReasons(vitest),
];

/** The file-level reasons, from the project of the module and its tests. */
const fileReasons = (testModule, entries, testCases) => {
  const reasons = [];
  if (testModule.project.config.browser?.enabled === true) reasons.push("browser-project");
  if (testCases.some((testCase) => parts.wasRetried(testCase))) reasons.push("retried-test");
  const state = testModule.state();
  if (state !== "passed" && state !== "failed" && state !== "skipped") {
    reasons.push(`module-${state}`);
  }
  if (entries.some((entry) => entry.report.status === "fail")) reasons.push("failed-test");
  // A test that ran without the setup file of the runtime has no hit
  // record, and its empty hits would read as "no coverage".
  const ran = testCases.filter((testCase) => {
    const result = testCase.result().state;
    return result === "passed" || result === "failed";
  });
  if (ran.some((testCase) => !Array.isArray(testCase.meta().fallowHits))) {
    reasons.push("no-hit-record");
  }
  return reasons;
};

/**
 * Writes `text` to `path` through a new temporary file and a rename, so a
 * reader never sees half a file, and a symlink at `path` is replaced, not
 * written through.
 */
const writeAtomically = (path, text) => {
  const temporary = `${path}.${process.pid}.tmp`;
  rmSync(temporary, { force: true });
  writeFileSync(temporary, text, { flag: "wx" });
  renameSync(temporary, path);
};

/** The facts of one test module. */
const moduleFacts = (testModule, file, prefix, directories) => {
  const testCases = [...testModule.children.allTests()];
  const entries = parts.readDryRunTests(testModule, file, prefix, directories);
  const loaded = new Set(entries.flatMap((entry) => entry.loaded));
  const staticHits = new Set(entries.flatMap((entry) => entry.staticHits));
  const seen = testCases.some((testCase) => testCase.meta().fallowSeen === true);
  return {
    loaded,
    facts: {
      project: testModule.project.name,
      tests: entries.map((entry) => ({
        test_id: entry.report.test_id,
        duration_ms: entry.report.duration_ms,
        status: entry.report.status,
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
  if (reason === "interrupted") reasons.push("run-interrupted");
  // `--bail` stops the run after a failure, so later files did not run and
  // earlier files can be cut off.
  const failed = testModules.some((testModule) => testModule.state() === "failed");
  if ((vitest.config.bail ?? 0) > 0 && failed) reasons.push("bail");
  // Each test file must run the setup file once. Twice registers two
  // `afterEach` hooks, and the second one stores empty hits.
  const once = vitest.projects.every(
    (project) => project.config.setupFiles.filter((file) => file === parts.SETUP_FILE).length === 1,
  );
  if (!once) reasons.push("setup-file-count");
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
    else earlier.unusable.push("file-in-two-projects");
  }
};

const createReporter = (context) => ({
  onTestRunEnd(testModules, unhandledErrors, reason) {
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
    writeAtomically(plan.facts, JSON.stringify(facts));
    context.workDir.remove();
  },
});

/** A refusal of the whole run, written when the run cannot record facts. */
const refusalReporter = (plan, reason) => ({
  onTestRunEnd: () =>
    writeAtomically(
      plan.facts,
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
    ),
});

/**
 * The plugins of a test run of `plan`, the parsed `plan.json` that
 * `fallow mutation test-run` wrote.
 */
// fallow-ignore-next-line unused-export -- the `fallow/vitest` entry imports this module by its installed path
export const testRunPlugins = (plan) => {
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
      const projects = config.test?.projects;
      if (!Array.isArray(projects)) return;
      config.test.projects = projects.map((project) =>
        typeof project === "object" && project !== null && !Array.isArray(project)
          ? { ...project, plugins: [...(project.plugins ?? []), factsPlugin] }
          : project,
      );
    },
    configureVitest({ vitest }) {
      if (configured.has(vitest)) return;
      configured.add(vitest);
      if (vitest.projects.some(isVmPool)) {
        // The setup file cannot run in a vm pool, so the run serves no
        // instrumented file and writes only the refusal.
        overlay.clear();
        vitest.config.reporters.push(refusalReporter(plan, "vm-pool"));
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
    },
  };
  return [overlayPlugin, factsPlugin];
};
