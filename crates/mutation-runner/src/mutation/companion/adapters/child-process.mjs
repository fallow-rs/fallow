// Generated from tools/mutation-runner/src/adapters/child-process.mjs. Do not edit.
import { spawn } from "node:child_process";
import { existsSync, globSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, matchesGlob, resolve } from "node:path";

import { CompanionError } from "../protocol.mjs";
import { fileChildHitsPath, tailProbesPath } from "../runtime/child.mjs";
import { recordEntries } from "../runtime/records.mjs";
import {
  TEST_ID_SEPARATOR,
  addRecords,
  attributeHits,
  byCodeUnit,
  dryRunResult,
  errorDirectories,
  escapeRegExp,
  groupRequestedTests,
  hasRun,
  runResult,
  testErrorText,
  toPosix,
  repeatedNameFlags,
  uniqueNames,
  validateDryRun,
  validateRecord,
  validateRun,
} from "./common.mjs";

const SKIPPED_DIRECTORIES = new Set(["node_modules", ".git"]);
const NAME_SEPARATOR = " > ";

const inSkippedDirectory = (path) =>
  String(path)
    .split(/[\\/]/u)
    .some((part) => SKIPPED_DIRECTORIES.has(part));

const sortedPaths = (paths) => [...new Set(paths.map(toPosix))].toSorted(byCodeUnit);

/**
 * Lists the files below the root that match the default patterns of a
 * runner, as sorted root-relative paths. Files in `node_modules` and `.git`
 * are not listed.
 */
const discoverTestFiles = (root, patterns) =>
  sortedPaths(
    globSync(patterns, { cwd: root, exclude: inSkippedDirectory }).filter(
      (path) => !inSkippedDirectory(path),
    ),
  );

const listedTestFiles = (init) => init.options?.test_files ?? [];

const existingFiles = (root, files) => files.filter((file) => existsSync(resolve(root, file)));

/**
 * Removes the leading dots of each directory segment, so that a default
 * pattern with `**` also matches a path in a dot directory. The file name
 * stays as it is.
 */
const withoutDirectoryDots = (path) => {
  const parts = path.split("/");
  const name = parts.pop();
  return [...parts.map((part) => part.replace(/^\.+/u, "")), name].join("/");
};

const isInsideRoot = (path) => !isAbsolute(path) && !path.split("/").includes("..");

/**
 * Gives the extra test files that the runner can run: each file is a
 * relative path inside the root, exists, is not in `node_modules` or `.git`,
 * and matches a default pattern when its directories are not dot
 * directories. Glob discovery does not go into dot directories, so a mapped
 * test file there is not discovered.
 */
const acceptedExtraFiles = (root, extras, patterns) =>
  extras
    .map(toPosix)
    .filter(
      (path) =>
        isInsideRoot(path) &&
        !inSkippedDirectory(path) &&
        patterns.some((pattern) => matchesGlob(withoutDirectoryDots(path), pattern)) &&
        existsSync(resolve(root, path)),
    );

/**
 * Gives the test files of `init`: the `options.test_files` list when it is
 * not empty. Otherwise it gives the files that the default patterns match,
 * together with the accepted `options.extra_test_files`. A listed file that
 * does not exist is dropped, as a glob does not find it: a test of an earlier
 * companion can delete it. An extra file that is not accepted is dropped.
 */
export const initTestFiles = (root, init, patterns) => {
  const listed = listedTestFiles(init);
  if (listed.length > 0) return existingFiles(root, sortedPaths(listed));
  const extras = acceptedExtraFiles(root, init.options?.extra_test_files ?? [], patterns);
  return sortedPaths([...discoverTestFiles(root, patterns), ...extras]);
};

/**
 * Selects the test files of a dry run: the requested files, or each test
 * file of the adapter. A requested file that the adapter does not list is
 * an error.
 */
const selectTestFiles = (requested, testFiles, runnerName) => {
  if (requested === undefined || requested.length === 0) return testFiles;
  const known = new Set(testFiles);
  const files = sortedPaths(requested);
  const unknown = files.find((file) => !known.has(file));
  if (unknown !== undefined) {
    throw new CompanionError("test-file-missing", `not a ${runnerName} test file: ${unknown}`);
  }
  return files;
};

/**
 * Starts `command` with no stdin and no stdout, and keeps the last
 * `tailBytes` of its stderr. `stderr()` gives the tail so far.
 */
export const spawnWithStderrTail = (command, args, { cwd, env, tailBytes }) => {
  const child = spawn(command, args, { cwd, env, stdio: ["ignore", "ignore", "pipe"] });
  let tail = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    tail = (tail + chunk).slice(-tailBytes);
  });
  return { child, stderr: () => tail };
};

/**
 * Creates a private work directory for the files that the adapter gives to
 * its test processes, and writes the overlay file there. `remove` deletes
 * the directory.
 */
export const createWorkDir = (prefix, overlay) => {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  const overlayPath = join(dir, "overlay.json");
  writeFileSync(overlayPath, JSON.stringify(Object.fromEntries(overlay)));
  return {
    dir,
    overlayPath,
    remove: () => rmSync(dir, { recursive: true, force: true }),
  };
};

/**
 * Gives each test of one file its name and test id, in report order. A test
 * whose full name another test that ran repeats has `repeated` set. The
 * name joins the names of the suites and the test with ` > `. Each test is
 * `{ parts, ... }`.
 */
export const withTestIds = (file, tests) => {
  const fullNames = tests.map((test) => test.parts.join(NAME_SEPARATOR));
  const names = uniqueNames(fullNames);
  const repeated = repeatedNameFlags(
    fullNames,
    tests.map((test) => hasRun(test.status)),
  );
  return tests.map((test, index) => ({
    ...test,
    name: names[index],
    repeated: repeated[index],
    testId: `${file}${TEST_ID_SEPARATOR}${names[index]}`,
  }));
};

/**
 * The pattern text of one test: the names of its suites and its own name,
 * joined with spaces. Each whitespace run matches any whitespace, because a
 * Node test process matches a name without its trailing whitespace. A
 * pattern that selects more tests than requested costs time only: the run
 * drops each result that it did not request.
 */
export const namePatternText = (parts) =>
  parts
    .map(escapeRegExp)
    .join(" ")
    .replace(/\s+/gu, "\\s*")
    // Process arguments cannot contain NUL. A fixed-width escape keeps
    // any following digits separate from the escape.
    .replaceAll("\0", "\\u0000")
    .replace(LONE_SURROGATE, escapeSurrogate);

/**
 * A lone UTF-16 surrogate. With the `u` flag, a surrogate pair is one code
 * point, so only a lone surrogate matches.
 */
const LONE_SURROGATE = /[\uD800-\uDFFF]/gu;

/**
 * Writes a lone surrogate as a `\uXXXX` escape. A Node test process does not
 * match a test name with a lone surrogate against a pattern that holds the
 * surrogate itself, but it matches the escape.
 */
const escapeSurrogate = (surrogate) =>
  `\\u${surrogate.charCodeAt(0).toString(16).padStart(4, "0")}`;

/**
 * The source of the name pattern that selects the tests of `entries`. A parent
 * test registers its subtests when its body runs, so the pattern selects each
 * parent test too.
 */
export const namePatternSource = (entries) => {
  const texts = entries.flatMap(({ parts, parents }) => [...parents, parts].map(namePatternText));
  return `^(?:${[...new Set(texts)].join("|")})$`;
};

/**
 * Gives the index entry of each test of a file: its id, its name parts and the
 * name parts of each parent test. An adapter without subtests gives no parents.
 */
const indexEntries = (tests) =>
  tests.map(({ testId, parts, parents = [] }) => ({ testId, parts, parents }));

/**
 * The failure fields of a failed test: its failure kind, and its first error
 * when it has one. A dry-run entry and a run entry carry the same fields.
 */
const failureFields = (test, directories) => {
  const fields = { failure_kind: test.failureKind };
  const message = testErrorText(test.error, directories);
  return message === null ? fields : { ...fields, message };
};

const failedEntry = (test, directories) => ({
  test_id: test.testId,
  status: "fail",
  ...failureFields(test, directories),
});

const runEntry = (test, directories) =>
  test.status === "fail"
    ? failedEntry(test, directories)
    : { test_id: test.testId, status: "pass" };

/** Gives a timeout failure for each requested test of a file with no result. */
const timedOutEntries = (entries, reported) => {
  const done = new Set(reported.map((test) => test.testId));
  return entries
    .filter((entry) => !done.has(entry.testId))
    .map((entry) => ({ test_id: entry.testId, status: "fail", failure_kind: "timeout" }));
};

/** The report entries and first-failure loop-timeout flag of one file or batch. */
const collectRunEntries = (result, entries, wanted, directories) => {
  const reported = result.tests.filter((test) => wanted.has(test.testId) && hasRun(test.status));
  const timedOut = result.timedOut ? timedOutEntries(entries, reported) : [];
  const firstFailure = reported.find((test) => test.status === "fail");
  return {
    tests: [...reported.map((test) => runEntry(test, directories)), ...timedOut],
    hasFailure: firstFailure !== undefined || timedOut.length > 0,
    loopTimeout: firstFailure?.loopTimeout === true,
  };
};

const hasFailure = (tests, errors) =>
  errors.length > 0 || tests.some((test) => test.status === "fail");

const dryRunReport = (file, test, directories) => {
  const report = {
    test_id: test.testId,
    file,
    name: test.name,
    line: test.line,
    duration_ms: test.durationMs,
    status: test.status,
  };
  return test.status === "fail" ? { ...report, ...failureFields(test, directories) } : report;
};

const dryRunEntry = (file, test, shared, directories) => ({
  shared,
  hits: test.hits,
  report: dryRunReport(file, test, directories),
});

const addAll = (target, values) => {
  for (const value of values) target.add(value);
};

const durationOf = (value) => value ?? 0;

/** Gives the time of a file process outside its tests. */
const setupMs = (result) => {
  const testMs = result.tests.reduce((sum, test) => sum + durationOf(test.durationMs), 0);
  return Math.max(0, durationOf(result.durationMs) - testMs);
};

/** Adds the result of one dry-run file to the summary. */
const recordDryRunFile = (file, result, summary, directories) => {
  const entries = result.tests.map((test) => dryRunEntry(file, test, result.shared, directories));
  summary.tests.push(...entries.map((entry) => entry.report));
  for (const test of result.tests) if (test.repeated) summary.duplicates.add(test.testId);
  const probes = [];
  for (const id of result.staticHits) {
    if (id.startsWith("r")) probes.push(id);
    else summary.staticHits.add(id);
  }
  if (probes.length > 0) summary.fileHits[file] = probes.toSorted();
  addAll(summary.loaded, result.loaded);
  Object.assign(summary.hits, Object.fromEntries(attributeHits(entries)));
  summary.errors.push(...result.errors);
  summary.setup[file] = setupMs(result);
};

const strings = (values) =>
  Array.isArray(values) ? values.filter((value) => typeof value === "string") : [];

/** Reads the child hits of one test file process, or none without the file. */
const readFileChildHits = (path) => {
  if (!existsSync(path)) return { hits: [], loaded: [], lost: false };
  try {
    const { hits, loaded, lost } = JSON.parse(readFileSync(path, "utf8"));
    return { hits: strings(hits), loaded: strings(loaded), lost: lost === true };
  } catch {
    return { hits: [], loaded: [], lost: true };
  }
};

/**
 * Runs one file with no active mutant and adds the hits outside its tests to
 * the result. `run()` runs the file. The Node children outside each test (for
 * example in a `before` hook) and the children that exit after their test give
 * their hits to the file. `lost` is true when a child left no hits, so the
 * record of the file is not complete.
 */
export const collectFileResult = async (overlayPath, run) => {
  const tail = tailProbesPath(overlayPath);
  const childFile = fileChildHitsPath(overlayPath);
  rmSync(tail, { force: true });
  rmSync(childFile, { force: true });
  const result = await run();
  if (existsSync(tail)) {
    addAll(result.staticHits, readFileSync(tail, "utf8").trimEnd().split("\n"));
  }
  const children = readFileChildHits(childFile);
  addAll(result.staticHits, children.hits);
  addAll(result.loaded, children.loaded);
  return { result, lost: children.lost };
};

const emptySummary = () => ({
  tests: [],
  hits: {},
  staticHits: new Set(),
  fileHits: Object.create(null),
  incomplete: new Set(),
  duplicates: new Set(),
  loaded: new Set(),
  setup: {},
  errors: [],
});

/**
 * Creates the dry run and the run of an adapter that starts one test process
 * for each test file, or batches files when `planBatches` and `runBatch` are
 * set. `runFile(file, options)` runs one file and gives
 * `{ tests, staticHits, loaded, shared, timedOut, signalled, errors, durationMs }`. Each
 * test has `testId`, `name`, `parts`, `line`, `durationMs`, `status`,
 * `failureKind`, `loopTimeout`, `error` (the first error of a failed test, or
 * null) and `hits`. `shared` is true when a hit cannot name its test.
 * `timedOut` is true when the timeout stopped the whole file process, so a
 * requested test with no result timed out. `signalled` is true when a signal
 * ended the file process, so the run is a runtime error. The options are
 * `mutantId` (null in a dry run), `timeoutMs`, `loopBudgetMs`, `pattern` (the
 * source of a name pattern), `wanted` (the requested test ids) and `bail`.
 *
 * `planBatches(groups, { wanted, fileTests, shareProcess })` gives the batches
 * as an iterable, which can be async. A run that stops asks for no further
 * batch. The time to get a batch is not in the duration of the run. `shareProcess` is true when the
 * request allows a process that does not run its files as the dry run did. A
 * result of `runBatch` with `inProcess` comes from such a process. A result
 * with `needsIsolation` does not decide the run: each file then runs again
 * alone, the file `suspect` of the result first. `onDryRunFile(file, result)` gets each dry-run result.
 */
const createChildProcessRunner = ({
  runnerName,
  init,
  testFiles,
  runFile,
  planBatches,
  runBatch,
  onDryRunFile,
  workDir,
}) => {
  const testIndex = new Map();
  const fileTests = new Map();
  const directories = errorDirectories(init.root, init.run_dir);

  const dryRun = async (request, { reportProgress } = {}) => {
    validateDryRun(request);
    const files = selectTestFiles(request.test_files, testFiles, runnerName);
    const started = performance.now();
    const summary = emptySummary();
    let completed = 0;
    const total = files.length;
    for (const file of files) {
      const { result, lost } = await collectFileResult(workDir.overlayPath, () =>
        runFile(file, { mutantId: null }),
      );
      if (lost) summary.incomplete.add(file);
      onDryRunFile?.(file, result);
      const entries = indexEntries(result.tests);
      fileTests.set(file, entries);
      for (const { testId, parts, parents } of entries)
        testIndex.set(testId, { file, parts, parents });
      recordDryRunFile(file, result, summary, directories);
      completed += 1;
      await reportProgress?.({ file, completed, total });
    }
    const report = dryRunResult({
      started,
      summary,
      errors: summary.errors,
      pathMap: init.path_map,
      loaded: summary.loaded,
    });
    if (Object.keys(summary.fileHits).length > 0) report.file_hits = summary.fileHits;
    if (summary.incomplete.size > 0) report.incomplete_files = [...summary.incomplete].toSorted();
    return report;
  };

  // A record pass runs each file again with the recorder on. Its test
  // results count for nothing.
  const record = async (request) => {
    validateRecord(request);
    const started = performance.now();
    const records = new Map();
    for (const file of selectTestFiles(request.test_files, testFiles, runnerName)) {
      const result = await runFile(file, { mutantId: null, recordArgs: true });
      addRecords(records, recordEntries(result.records ?? new Map()));
    }
    return {
      recorded_args: recordEntries(records),
      duration_ms: Math.round(performance.now() - started),
    };
  };

  const recordRunResult = (result, entries, state, wanted) => {
    const collected = collectRunEntries(result, entries, wanted, directories);
    if (!state.hasFailure && collected.hasFailure) {
      state.hasFailure = true;
      state.loopTimeout = collected.loopTimeout;
    }
    state.tests.push(...collected.tests);
    if (result.signalled === true) {
      state.runtimeError = true;
      state.signalErrors.push(...result.errors);
    } else {
      state.errors.push(...result.errors);
    }
  };

  // True when a run of each file alone can differ from the result.
  const canIsolate = (batch, result) => batch.length > 1 || result.inProcess === true;

  // True when each test of a multi-file batch passed and the process gave
  // no error.
  const passedBatch = (batch, result, entries, wanted) => {
    if (batch.length < 2 || result.signalled === true || result.errors.length > 0) return false;
    const collected = collectRunEntries(result, entries, wanted, directories);
    return !collected.hasFailure;
  };

  const shouldBail = (request, state) =>
    request.bail && (hasFailure(state.tests, state.errors) || state.runtimeError);

  const runGroupsIndividually = async (groups, request, state, wanted, runSingle) => {
    for (const group of groups) {
      const result = await runSingle(group, {
        mutantId: request.mutant_id,
        timeoutMs: request.timeout_ms,
        loopBudgetMs: request.loop_budget_ms ?? null,
        pattern: namePatternSource(group.entries),
        wanted,
        bail: request.bail,
      });
      recordRunResult(result, group.entries, state, wanted);
      if (shouldBail(request, state)) return;
    }
  };

  // The groups with the group of the file `suspect` first. With `bail`, its
  // failure then ends the run before the other files start.
  const suspectFirst = (groups, suspect) =>
    groups.toSorted((a, b) => Number(b.file === suspect) - Number(a.file === suspect));

  // A signal, load error, or outside-test error in a multi-file process can
  // drop earlier results or blur which file failed, so each file runs again
  // alone. The batch fault stays when these runs do not reproduce it.
  const isolateFaultedBatch = async (batch, result, { request, state, wanted, runSingle }) => {
    const beforeTests = state.tests.length;
    const beforeErrors = state.errors.length;
    const beforeSignals = state.signalErrors.length;
    const groups = suspectFirst(batch, result.suspect);
    await runGroupsIndividually(groups, request, state, wanted, runSingle);
    const retrySignalled = state.signalErrors.length > beforeSignals;
    const retryFailed = hasFailure(
      state.tests.slice(beforeTests),
      state.errors.slice(beforeErrors),
    );
    if (result.signalled === true && !retrySignalled) {
      state.runtimeError = true;
      state.signalErrors.push(...result.errors);
    } else if (result.errors.length > 0 && !retrySignalled && !retryFailed) {
      state.errors.push(...result.errors);
    }
  };

  // An earlier file of a batch can leave global state that makes a later
  // file pass with the mutant active. The dry run ran each file alone, so a
  // run of each file alone decides (issue #6280). The first file runs again
  // too: the `-t` pattern of the batch can run a test of that file that a run
  // of the file alone does not run. The mark tells that the first failure of
  // the run comes from these runs, not from an earlier batch of the run.
  const isolatePassingBatch = async (batch, { request, state, wanted, runSingle }) => {
    const failedBefore = hasFailure(state.tests, state.errors) || state.runtimeError;
    await runGroupsIndividually(batch, request, state, wanted, runSingle);
    const failedAfter = hasFailure(state.tests, state.errors) || state.runtimeError;
    if (!failedBefore && failedAfter) state.isolatedAfterPass = true;
  };

  // A run starts one process for each file or batch, in request order. With
  // `bail`, a failure stops the run before the next file or batch.
  const run = async (request) => {
    validateRun(request);
    const requested = [...new Set(request.test_ids)];
    const wanted = new Set(requested);
    const state = {
      tests: [],
      errors: [],
      signalErrors: [],
      runtimeError: false,
      hasFailure: false,
      loopTimeout: false,
      isolatedAfterPass: false,
      sharedProcess: false,
    };
    const groups = groupRequestedTests(requested, testIndex);
    const batches = planBatches?.(groups, {
      wanted,
      fileTests,
      shareProcess: request.share_process === true && request.isolate_passing_batches !== true,
    });
    const started = performance.now();
    let planMs = 0;
    if (batches === undefined) {
      const runSingle = (group, options) => runFile(group.file, options);
      await runGroupsIndividually(groups, request, state, wanted, runSingle);
    } else {
      const runSingle = (group, options) => runBatch([group], options);
      let asked = started;
      for await (const batch of batches) {
        planMs += performance.now() - asked;
        const entries = batch.flatMap((group) => group.entries);
        const result = await runBatch(batch, {
          mutantId: request.mutant_id,
          timeoutMs: request.timeout_ms,
          loopBudgetMs: request.loop_budget_ms ?? null,
          pattern: namePatternSource(entries),
          wanted,
          bail: request.bail,
        });
        const context = { request, state, wanted, runSingle };
        if (
          canIsolate(batch, result) &&
          (result.signalled === true || result.needsIsolation === true)
        ) {
          await isolateFaultedBatch(batch, result, context);
        } else if (
          request.isolate_passing_batches === true &&
          passedBatch(batch, result, entries, wanted)
        ) {
          await isolatePassingBatch(batch, context);
        } else {
          state.sharedProcess ||= result.inProcess === true;
          recordRunResult(result, entries, state, wanted);
        }
        asked = performance.now();
        if (shouldBail(request, state)) break;
      }
      planMs += performance.now() - asked;
    }
    return runResult({
      mutantId: request.mutant_id,
      tests: state.tests,
      errors: [...state.signalErrors, ...state.errors],
      requestedCount: requested.length,
      durationMs: performance.now() - started - planMs,
      loopTimeout: state.loopTimeout,
      runtimeError: state.runtimeError,
      isolatedAfterPass: state.isolatedAfterPass,
      sharedProcess: state.sharedProcess,
    });
  };

  return { dryRun, run, record };
};

/**
 * Creates an adapter that starts one test process for each test file, or for
 * each batch of files when `planBatches` and `runBatch` are given. Each run
 * starts new test processes, so no module state remains and a reload needs
 * no action. A run stops the test process at the first failure. `close` ends
 * the processes that the adapter keeps between runs.
 */
export const childProcessAdapter = ({
  runnerName,
  init,
  version,
  testFiles,
  workDir,
  runFile,
  planBatches,
  runBatch,
  onDryRunFile,
  close = async () => {},
  records = false,
}) => {
  const { dryRun, run, record } = createChildProcessRunner({
    runnerName,
    init,
    testFiles,
    runFile,
    planBatches,
    runBatch,
    onDryRunFile,
    workDir,
  });
  return {
    runnerVersion: version,
    testFiles,
    capabilities: {
      per_test_attribution: true,
      test_filter: true,
      hot_switch: false,
      bail: true,
      fresh_modules_per_run: true,
      batch_mutants: false,
    },
    notes: [],
    dryRun,
    run,
    ...(records ? { record } : {}),
    reload: async () => ({ method: "noop" }),
    close: async () => {
      await close();
      workDir.remove();
    },
  };
};
