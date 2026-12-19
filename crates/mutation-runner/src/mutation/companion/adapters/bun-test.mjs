// Generated from tools/mutation-runner/src/adapters/bun-test.mjs. Do not edit.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, posix, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { CompanionError } from "../protocol.mjs";
import {
  asList,
  isPlainObject,
  projectConfig,
  quoteBunOption,
  tomlTable,
} from "../runtime/bun-config.mjs";
import { CHILD_ENV, overlayErrorsPath } from "../runtime/child.mjs";
import { LOOP_TIMEOUT_NAME, WALL_LOOP_TIMEOUT_NAME } from "../runtime/global.mjs";
import {
  hasProjectLoader,
  subprocessPreloadFlag,
  writeStartFile,
} from "../runtime/subprocess-options.mjs";
import {
  childProcessAdapter,
  createWorkDir,
  initTestFiles,
  namePatternText,
  spawnWithStderrTail,
  withTestIds,
} from "./child-process.mjs";
import {
  buildOverlay,
  dryRunTimeout,
  hasRun,
  isSupportedVersion,
  realPath,
  unsupportedVersion,
  validateInit,
} from "./common.mjs";

const RUNNER_NAME = "bun-test";
const PRELOAD = fileURLToPath(new URL("../runtime/bun-test-preload.mjs", import.meta.url));
const SUBPROCESS_PRELOAD = new URL("../runtime/bun-subprocess-preload.mjs", import.meta.url);
const NODE_SUBPROCESS_PRELOAD = new URL("../runtime/node-subprocess-preload.mjs", import.meta.url);
const STDERR_TAIL_BYTES = 4000;
const NO_MATCH = /matched 0 tests/u;
/** The first line of an error in the Bun output, such as `error: load failure`. */
const ERROR_LINE = /^(?:error|[A-Za-z]*Error):/u;

/** The default test file patterns of `bun test`. */
const TEST_FILE_PATTERNS = [
  "**/*.test.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
  "**/*_test.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
  "**/*.spec.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
  "**/*_spec.{js,jsx,ts,tsx,mjs,cjs,mts,cts}",
];

/** The default test timeout of `bun test`. */
const BUN_DEFAULT_TIMEOUT_MS = 5000;
/**
 * The timeout of a dry run. The dry run runs the instrumented code, so it
 * gets the Bun default times `DRY_RUN_TIMEOUT_FACTOR`.
 */
const DRY_RUN_TIMEOUT_MS = dryRunTimeout(BUN_DEFAULT_TIMEOUT_MS);

/** The config file that `bun test` reads from its working folder. */
const BUNFIG = "bunfig.toml";

/** A `bunfig.toml` line that runs the tests in a random order. */
const RANDOMIZE = /^\s*randomize\s*=\s*true\b/mu;

/** Reads the Bun version, or throws when the companion does not run on Bun. */
const bunVersion = () => {
  const version = process.versions.bun;
  if (version === undefined) {
    throw new CompanionError(
      "runner-not-found",
      "the bun-test runner needs the Bun runtime; the companion runs on Node.js",
    );
  }
  if (!isSupportedVersion(RUNNER_NAME, version)) {
    throw unsupportedVersion(RUNNER_NAME, `bun test of Bun ${version}`);
  }
  return version;
};

const ENTITIES = { lt: "<", gt: ">", amp: "&", quot: '"', apos: "'" };

const numericEntity = (text) =>
  /^x/iu.test(text) ? Number.parseInt(text.slice(1), 16) : Number.parseInt(text, 10);

const decodeEntity = (match, code) => {
  if (code.startsWith("#")) return String.fromCodePoint(numericEntity(code.slice(1)));
  return ENTITIES[code] ?? match;
};

const decodeXml = (text) => text.replace(/&(#x[0-9a-f]+|#\d+|\w+);/giu, decodeEntity);

const xmlAttributes = (text) =>
  Object.fromEntries(
    [...text.matchAll(/([\w:-]+)="([^"]*)"/gu)].map(([, name, value]) => [name, decodeXml(value)]),
  );

const JUNIT_TAG = /<(\/?)(testsuite|testcase|failure|error|skipped)\b([^>]*?)(\/?)>/gu;

const isLoopTimeoutType = (type) => type === LOOP_TIMEOUT_NAME || type === WALL_LOOP_TIMEOUT_NAME;

const failureKind = (type) => {
  if (type === "TimeoutError" || isLoopTimeoutType(type)) return "timeout";
  return type === "AssertionError" ? "assertion" : "error";
};

const numberOrNull = (text) => (text === undefined ? null : Number(text));

const secondsToMs = (text) => (text === undefined ? null : Number(text) * 1000);

/**
 * Cap on combined CLI arguments (`-t` pattern and file paths) of one batched
 * `bun test` process. Leaves headroom below the Windows CreateProcess limit.
 */
const MAX_BATCH_ARG_CHARS = 24_000;

/** Builds a test case. `suites` starts with the testsuite of the test file. */
const junitCase = (suites, file, attributes) => ({
  file: attributes.file ?? file,
  parts: [...suites.slice(1), attributes.name ?? ""],
  line: numberOrNull(attributes.line),
  durationMs: secondsToMs(attributes.time),
  status: "pass",
  failureKind: null,
  loopTimeout: false,
  error: null,
});

/**
 * True for the test case that Bun 1.5 and later add to the suite of a file for
 * an error outside a test. It is not a test: the exit code and the stderr give
 * the error. Bun writes it with no `line` and a `time` of exactly 0, so a test
 * of a project with the same name stays a test.
 */
const isUnhandledErrorCase = (suites, attributes) =>
  suites.length === 1 &&
  attributes.name === "(unhandled error)" &&
  attributes.line === undefined &&
  attributes.time === "0";

const markFailed = (testCase, attributes) => {
  const alreadyFailed = testCase.status === "fail";
  testCase.status = "fail";
  const kind = failureKind(attributes.type);
  // Only the thread CPU clock makes a loop timeout final. Host load can use
  // wall time, so a wall-clock loop timeout gets the normal retry. Preserve
  // loop-timeout and timeout classification when a test emits multiple tags.
  if (attributes.type === LOOP_TIMEOUT_NAME) {
    testCase.loopTimeout = true;
    testCase.failureKind = "timeout";
    if (attributes.message !== undefined) {
      testCase.error = { name: attributes.type, message: attributes.message };
    }
    return;
  }
  if (testCase.loopTimeout) return;
  if (kind === "timeout") {
    testCase.failureKind = "timeout";
    if (attributes.message !== undefined) {
      testCase.error = { name: attributes.type, message: attributes.message };
    }
    return;
  }
  if (alreadyFailed && testCase.failureKind === "timeout") return;
  testCase.failureKind = kind;
  if (attributes.message !== undefined) {
    testCase.error = { name: attributes.type, message: attributes.message };
  }
};

const markSkipped = (testCase, attributes) => {
  testCase.status = attributes.message === "TODO" ? "todo" : "skip";
};

/** Applies `mark` to the open test case for an opening tag. */
const markCase = (mark) => (state, tag) => {
  if (state.current === null || tag.close) return;
  mark(state.current, tag.attributes);
};

const JUNIT_HANDLERS = {
  testsuite: (state, tag) => {
    if (tag.close) {
      state.suites.pop();
      if (state.suites.length > 0) return;
      // A file that registered no test gives the same report in each Bun version.
      if (state.unhandledError && state.cases.length === state.firstCase) {
        state.files.delete(state.file);
      }
      state.file = null;
      return;
    }
    const isFileSuite = state.suites.length === 0;
    const file = tag.attributes.file ?? tag.attributes.name ?? null;
    if (isFileSuite && file !== null) state.files.add(file);
    if (!tag.selfClose) {
      state.suites.push(tag.attributes.name ?? "");
      if (isFileSuite) {
        state.file = file;
        state.firstCase = state.cases.length;
        state.unhandledError = false;
      }
    }
  },
  testcase: (state, tag) => {
    if (tag.close) {
      state.current = null;
      return;
    }
    if (isUnhandledErrorCase(state.suites, tag.attributes)) {
      state.unhandledError = true;
      state.current = null;
      return;
    }
    const testCase = junitCase(state.suites, state.file, tag.attributes);
    state.cases.push(testCase);
    state.current = tag.selfClose ? null : testCase;
  },
  failure: markCase(markFailed),
  error: markCase(markFailed),
  skipped: markCase(markSkipped),
};

/**
 * Reads the test cases and file testsuites of a `bun test` JUnit report in
 * document order. Each case carries its file, suite and test names, line,
 * duration, and status. Each top-level `testsuite` is one test file.
 */
const parseJunit = (xml) => {
  const state = {
    suites: [],
    file: null,
    files: new Set(),
    cases: [],
    current: null,
    firstCase: 0,
    unhandledError: false,
  };
  for (const [, close, tag, attributeText, selfClose] of xml.matchAll(JUNIT_TAG)) {
    JUNIT_HANDLERS[tag](state, {
      close: close === "/",
      selfClose: selfClose === "/",
      attributes: xmlAttributes(attributeText),
    });
  }
  return { cases: state.cases, files: state.files };
};

const readJunit = (path) =>
  existsSync(path) ? parseJunit(readFileSync(path, "utf8")) : { cases: [], files: new Set() };

const readLines = (path) =>
  existsSync(path)
    ? readFileSync(path, "utf8")
        .split("\n")
        .filter((line) => line.length > 0)
        .map((line) => JSON.parse(line))
    : [];

// oxlint-disable-next-line no-control-regex -- XML 1.0 excludes these control characters
const OMITTED_CONTROL = /[\x00-\x08\x0b\x0c\x0e-\x1f]/u;
// oxlint-disable-next-line no-control-regex -- only remove console color codes
const COLOR_CODE = /\x1b\[[\d;]*m/gu;

/** Keep the JUnit suite boundaries even when a name contains " > ". */
const restoreControlCharacters = (parts, title) => {
  let offset = 0;
  const restored = [];
  for (const part of parts) {
    const start = offset;
    for (let i = 0; i < part.length; i++) {
      while (OMITTED_CONTROL.test(title[offset])) offset++;
      if (title[offset++] !== part[i]) return parts;
    }
    while (OMITTED_CONTROL.test(title[offset])) offset++;
    restored.push(title.slice(start, offset));
    if (restored.length < parts.length) {
      if (!title.startsWith(" > ", offset)) return parts;
      offset += 3;
    }
  }
  return /^(?: \[[\d.]+ms\])?\r?(?:\n|$)/u.test(title.slice(offset)) ? restored : parts;
};

/**
 * Bun omits controls such as NUL from JUnit XML but prints them (#6865).
 * Keep only results with these characters, in execution order. The stderr tail can
 * lose early results in a large file.
 */
const trackControlNames = (stream) => {
  const names = new Map();
  let count = 0;
  let pending = "";
  let current = null;
  const finish = () => {
    if (current !== null && OMITTED_CONTROL.test(current)) names.set(count - 1, current);
  };
  stream.on("data", (chunk) => {
    const lines = (pending + chunk).split("\n");
    pending = lines.pop().slice(-MAX_BATCH_ARG_CHARS);
    for (const line of lines) {
      const plain = line.startsWith("\x1b[") ? line.replace(COLOR_CODE, "") : line;
      const match = /^(?:\(pass\)|\(fail\)|✓|✗) (.*)$/su.exec(plain);
      if (match) {
        finish();
        count++;
        current = match[1];
      } else if (current !== null && current.length < MAX_BATCH_ARG_CHARS) {
        // A test title can span several lines.
        current += "\n" + plain.slice(0, MAX_BATCH_ARG_CHARS);
      }
    }
  });
  return (cases) => {
    finish();
    if (names.size === 0) return;
    const ran = cases.filter((entry) => hasRun(entry.status));
    if (ran.length !== count) return;
    for (const [index, title] of names) {
      const entry = ran[index];
      entry.parts = restoreControlCharacters(entry.parts, title);
    }
  };
};

/** Starts one `bun test` process and waits for it. */
const spawnBun = (args, { cwd, env }) =>
  new Promise((resolveExit, rejectExit) => {
    const { child, stderr } = spawnWithStderrTail(process.execPath, args, {
      cwd,
      env,
      tailBytes: STDERR_TAIL_BYTES,
    });
    const restoreNames = trackControlNames(child.stderr);
    child.on("error", rejectExit);
    child.on("close", (code, signal) =>
      resolveExit({ code, signal, stderr: stderr(), restoreNames }),
    );
  });

const hasFailedCase = (cases) => cases.some((testCase) => testCase.status === "fail");

/**
 * True for a non-zero exit with no failed test: a failure outside a test,
 * for example a test file that throws when it loads, or an unhandled error.
 * A signal exit is a runner fault, not a test or load failure. A filter that
 * matches no test also exits non-zero; the run then has no executed test.
 */
const failedOutsideTests = (exit, cases) =>
  exit.signal === null && exit.code !== 0 && !hasFailedCase(cases) && !NO_MATCH.test(exit.stderr);

/** The first error line of the Bun output, or the end of the output. */
const errorDetail = (stderr) => {
  const lines = stderr.split("\n").map((line) => line.trim());
  const nonEmpty = lines.filter((line) => line.length > 0);
  return lines.find((line) => ERROR_LINE.test(line)) ?? nonEmpty.slice(-5).join("\n");
};

const signalMessage = (signal, stderr) => {
  const detail = errorDetail(stderr);
  return detail.length === 0
    ? `bun test ended on signal ${signal}`
    : `bun test ended on signal ${signal}: ${detail}`;
};

const classifyHostError = (error) => (error.signal === null ? "unhandled" : "host");

/** Gives the errors outside a test of one process, or its signal termination. */
const processErrors = (exit, cases, file) => {
  const origin = classifyHostError(exit);
  if (exit.signal !== null)
    return [{ origin, message: signalMessage(exit.signal, exit.stderr), file }];
  return failedOutsideTests(exit, cases)
    ? [
        {
          origin,
          message: `bun test failed outside a test (exit code ${exit.code}): ${errorDetail(exit.stderr)}`,
          file,
        },
      ]
    : [];
};

const isOrdered = (ran, rows, randomized) =>
  !randomized && rows.length === ran.length && !rows.some((row) => row.overlap);

/**
 * Joins the hit lines of the preload to the tests that ran, by order. The
 * join is not safe when the counts differ, when tests overlap, or when Bun
 * runs the tests in a random order. Each test that ran then gets the hits
 * of the file, and the result is shared.
 */
const joinHits = (tests, rows, randomized) => {
  const ran = tests.filter((test) => hasRun(test.status));
  const ordered = isOrdered(ran, rows, randomized);
  const allHits = [...new Set(rows.flatMap((row) => row.hits))];
  for (const [index, test] of ran.entries()) {
    test.hits = ordered ? rows[index].hits : allHits;
  }
  return !ordered;
};

const optionalArgs = (condition, args) => (condition ? args : []);

/**
 * The arguments that load the preload of the adapter. With a generated config
 * file, the preload runs before each project preload. Without one, the preload
 * runs after the project preloads (see `writeBunConfig`).
 */
const preloadArgs = (config) => (config === null ? ["--preload", PRELOAD] : [`--config=${config}`]);

/**
 * The arguments of one `bun test` process. Each path in `files` is relative
 * to its folder, and `config` is the path of the generated config file or null.
 */
const bunArgs = (files, junit, config, { timeoutMs = DRY_RUN_TIMEOUT_MS, pattern, bail }) => [
  "test",
  ...preloadArgs(config),
  "--reporter=junit",
  `--reporter-outfile=${junit}`,
  "--timeout",
  String(timeoutMs),
  ...optionalArgs(bail === true, ["--bail"]),
  ...optionalArgs(pattern !== undefined, ["-t", pattern]),
  // A path that starts with `./` names one file. A bare name is a filter.
  ...files.map((file) => `./${file}`),
];

/**
 * The BUN_OPTIONS of a `bun test` process: a preload of the start file of
 * the subprocess preload, and then the project value. Each Bun process that a
 * test starts reads BUN_OPTIONS, so it serves the instrumented files with the
 * active mutant. Bun runs the preloads in order, so the overlay is ready
 * before a project preload imports a source file.
 */
const bunOptions = (overlayPath, mutantId) => {
  const current = process.env.BUN_OPTIONS ?? "";
  const url = new URL(SUBPROCESS_PRELOAD);
  url.searchParams.set("overlay", overlayPath);
  url.searchParams.set("parent", String(process.pid));
  if (mutantId !== null) url.searchParams.set("active", mutantId);
  const flag = quoteBunOption(`--preload=${writeStartFile(url)}`);
  if (flag === null) {
    throw new CompanionError(
      "overlay-incomplete",
      `the run directory path holds both quote characters, so Bun cannot preload from it: ${overlayPath}`,
    );
  }
  return current.trim().length > 0 ? `${flag} ${current}` : flag;
};

/**
 * The NODE_OPTIONS of a `bun test` process: the project value and then the
 * Node subprocess preload with the active mutant. Bun does not read
 * NODE_OPTIONS, so only a Node process that a test starts loads the preload
 * (issue #6031). In a dry run, that process takes the token of its test from
 * the environment (see `bun-test-preload.mjs`).
 */
let pathNodeHasHooks;

/**
 * True when the `node` on PATH has `module.registerHooks`. A loader flag of
 * the project makes the preload an `--import` flag, and a Node version
 * without that function ends at the import of the preload. A `--require`
 * start file checks the version itself.
 */
const nodeHasHooks = () => {
  pathNodeHasHooks ??=
    spawnSync("node", ["-p", 'typeof require("node:module").registerHooks'], {
      encoding: "utf8",
      env: { ...process.env, NODE_OPTIONS: "" },
    }).stdout?.trim() === "function";
  return pathNodeHasHooks;
};

const nodeOptions = (overlayPath, mutantId) => {
  const current = process.env.NODE_OPTIONS ?? "";
  if (hasProjectLoader(current) && !nodeHasHooks()) return current;
  const params = { overlay: overlayPath, active: mutantId };
  return [current, subprocessPreloadFlag(NODE_SUBPROCESS_PRELOAD.href, params, current)]
    .filter(Boolean)
    .join(" ");
};

const childEnv = (workDir, hits, mutantId, loopBudgetMs = null) => {
  const env = {
    ...process.env,
    // Bun hides passing titles in agent sessions. Restore AGENT in the
    // adapter preload.
    AGENT: "0",
    [CHILD_ENV.agent]: process.env.AGENT,
    [CHILD_ENV.overlay]: workDir.overlayPath,
    BUN_OPTIONS: bunOptions(workDir.overlayPath, mutantId),
    NODE_OPTIONS: nodeOptions(workDir.overlayPath, mutantId),
  };
  if (hits === null) delete env[CHILD_ENV.hits];
  else env[CHILD_ENV.hits] = hits;
  if (mutantId === null) delete env[CHILD_ENV.active];
  else env[CHILD_ENV.active] = mutantId;
  if (loopBudgetMs === null || loopBudgetMs === undefined) delete env[CHILD_ENV.loopBudget];
  else env[CHILD_ENV.loopBudget] = String(loopBudgetMs);
  return env;
};

/**
 * Writes the config file of the `bun test` processes of a folder to `target`.
 * The file is the project config with the preload of the adapter first in
 * `[test] preload`. Gives the path, or null when the project config does not
 * parse or has a value with no TOML text here.
 *
 * Bun runs the `[test] preload` entries first, then the preloads of
 * BUN_OPTIONS, and then `--preload` of the command line. A project preload
 * that imports a source file before the adapter preload loads the original
 * file, and Bun keeps that module for the test file (issue #6030). With
 * `--config`, Bun does not read the `bunfig.toml` of the working folder.
 * Bun resolves the relative paths of the file from the working folder, so
 * the copy keeps their meaning.
 */
const writeBunConfig = (dir, target) => {
  const config = projectConfig(dir, process.env.BUN_OPTIONS ?? "");
  if (config === null) return null;
  const test = config.test ?? {};
  if (!isPlainObject(test)) return null;
  const text = tomlTable(
    Object.entries({ ...config, test: { ...test, preload: [PRELOAD, ...asList(test.preload)] } }),
    "\n",
  );
  if (text === null) return null;
  writeFileSync(target, `${text}\n`);
  return target;
};

const isRandomized = (dir) => {
  const bunfig = join(dir, BUNFIG);
  return existsSync(bunfig) && RANDOMIZE.test(readFileSync(bunfig, "utf8"));
};

/**
 * The folder of the nearest `bunfig.toml` from the test file up to the root,
 * relative to the root, or `.` for the root. Bun reads the project
 * `bunfig.toml` only from its working folder and does not search the parent
 * folders. A workspace package with its own file therefore runs its tests
 * from that folder, as `cd <package> && bun test` does (issue #5286). A file
 * above the root never applies.
 */
const bunfigFolder = (root, file) => {
  for (let dir = posix.dirname(file); dir !== "."; dir = posix.dirname(dir)) {
    if (existsSync(join(root, dir, BUNFIG))) return dir;
  }
  return ".";
};

/**
 * Gives the working folder of each test file, with the file path relative
 * to that folder, the random-order setting of its `bunfig.toml`, and the
 * generated config file of the folder in `workDir` (see `writeBunConfig`).
 */
const runFolders = (root, workDir) => {
  const folders = new Map();
  const folder = (dir) => {
    const cwd = join(root, dir);
    const config = writeBunConfig(cwd, join(workDir, `bunfig-${folders.size + 1}.toml`));
    return { cwd, realCwd: realPath(cwd), config, randomized: isRandomized(cwd) };
  };
  return (file) => {
    const dir = bunfigFolder(root, file);
    if (!folders.has(dir)) folders.set(dir, folder(dir));
    const entry = folders.get(dir);
    const folderFile = posix.relative(dir, file);
    return {
      ...entry,
      dir,
      file: folderFile,
      realFile: realPath(join(entry.cwd, folderFile)),
    };
  };
};

const normalizeJunitFile = (value) =>
  value === null || value === undefined
    ? null
    : value.replaceAll("\\", "/").replace(/^(?:\.\/)+/u, "");

/** Maps a JUnit `file` attribute back to its root-relative test file path. */
const resolveJunitFile = (rawFile, fileByPath, cwd, fallbackFile) => {
  const normalized = normalizeJunitFile(rawFile);
  if (normalized === null) return fallbackFile;
  const direct = fileByPath.get(normalized);
  if (direct !== undefined) return direct;
  const rel = normalizeJunitFile(relative(cwd, rawFile));
  if (fileByPath.has(rel)) return fileByPath.get(rel);
  const resolvedReal = normalizeJunitFile(realPath(resolve(cwd, rawFile)));
  return fileByPath.get(resolvedReal) ?? fallbackFile;
};

/** Reads the result of one finished dry-run `bun test` process. */
const fileResult = ({ file, exit, junit, hits, randomized, durationMs }) => {
  const { cases } = junit;
  const tests = withTestIds(file, cases).map((test) => ({ ...test, hits: [] }));
  const rows = readLines(hits);
  return {
    tests,
    shared: joinHits(tests, rows, randomized),
    staticHits: new Set(rows.flatMap((row) => row.static_hits)),
    loaded: new Set(rows.flatMap((row) => row.loaded)),
    timedOut: false,
    signalled: exit.signal !== null,
    errors: processErrors(exit, cases, file),
    durationMs,
  };
};

/**
 * True when a test failed in a file other than the first file of the batch.
 * Bun runs the files in the order of the command line. The dry run runs each
 * test file in a process of its own. An earlier file of a batch can leave
 * global state, for example an environment variable, that makes a later file
 * fail with no active mutant (issue #6271). Such a failure is no kill, so the
 * batch runs again with each file alone. A failure in the first file has the
 * same context as in a run of that file alone. The JUnit report does not
 * give the first file: Bun leaves out a file that ran but registered no test.
 */
const failedAfterAnotherFile = (casesByFile, firstFile) =>
  [...casesByFile].some(([file, fileCases]) => file !== firstFile && hasFailedCase(fileCases));

/** Reads the result of one finished batched `bun test` process. */
const batchResult = ({ batch, fileByPath, cwd, exit, junit, bail, durationMs }) => {
  const { cases, files } = junit;
  const fallbackFile = batch.length === 1 ? batch[0].file : null;
  const casesByFile = new Map();
  for (const testCase of cases) {
    const file = resolveJunitFile(testCase.file, fileByPath, cwd, fallbackFile);
    if (file === null) continue;
    const list = casesByFile.get(file);
    if (list === undefined) casesByFile.set(file, [testCase]);
    else list.push(testCase);
  }
  const tests = [...casesByFile].flatMap(([file, fileCases]) =>
    withTestIds(file, fileCases).map((test) => ({ ...test, hits: [] })),
  );
  const reportedFiles = new Set(casesByFile.keys());
  for (const rawFile of files) {
    const resolved = resolveJunitFile(rawFile, fileByPath, cwd, null);
    if (resolved !== null) reportedFiles.add(resolved);
  }
  const errorFile = batch.find((group) => !reportedFiles.has(group.file))?.file ?? batch[0].file;
  const outsideTestError = failedOutsideTests(exit, cases);
  const missingFileOnError =
    !bail &&
    exit.signal === null &&
    exit.code !== 0 &&
    batch.some((group) => !reportedFiles.has(group.file));
  return {
    tests,
    timedOut: false,
    signalled: exit.signal !== null,
    needsIsolation:
      batch.length > 1 &&
      (exit.signal !== null ||
        outsideTestError ||
        missingFileOnError ||
        failedAfterAnotherFile(casesByFile, batch[0].file)),
    errors: processErrors(exit, cases, errorFile),
    durationMs,
  };
};

const patternRegex = (texts) => new RegExp(`^(?:${[...texts].join("|")})$`, "u");

const patternLength = (texts) => {
  let length = 5; // "^(?:" + ")$"
  for (const text of texts) length += text.length + 1;
  return length;
};

const groupBatchMeta = (group, folder, wanted, fileTests) => {
  const ownPatterns = new Set(group.entries.map((entry) => namePatternText(entry.parts)));
  const ownRegex = patternRegex(ownPatterns);
  // Keep every unrequested test in the collision set, including tests that
  // Bun may match with a leading space from an empty `describe("")` and
  // conditional `skipIf` tests that a mutant could enable.
  const unrequestedNames = (fileTests.get(group.file) ?? [])
    .filter((test) => !wanted.has(test.testId))
    .map((test) => test.parts.join(" "));
  return {
    group,
    dir: folder.dir,
    randomized: folder.randomized,
    realFile: folder.realFile,
    argLength: folder.file.length + 5, // `"./path" ` including quoting margin
    ownPatterns,
    ownRegex,
    unrequestedNames,
  };
};

const hasPatternCollision = (batch, candidate) => {
  if (candidate.unrequestedNames.length > 0) {
    batch.regex ??= patternRegex(batch.patternTexts);
    if (candidate.unrequestedNames.some((name) => batch.regex.test(name))) return true;
  }
  for (const name of batch.unrequestedNames) {
    if (candidate.ownRegex.test(name)) return true;
  }
  return false;
};

const mergedArgChars = (batch, candidate) => {
  let extraPattern = 0;
  for (const text of candidate.ownPatterns) {
    if (!batch.patternTexts.has(text)) extraPattern += text.length + 1;
  }
  return batch.fileArgChars + candidate.argLength + batch.patternChars + extraPattern;
};

const startBatch = (candidate) => ({
  dir: candidate.dir,
  randomized: candidate.randomized,
  groups: [candidate.group],
  realPaths: new Set([candidate.realFile]),
  patternTexts: new Set(candidate.ownPatterns),
  patternChars: patternLength(candidate.ownPatterns),
  fileArgChars: candidate.argLength,
  unrequestedNames: new Set(candidate.unrequestedNames),
  regex: candidate.ownRegex,
});

const appendToBatch = (batch, candidate) => {
  batch.groups.push(candidate.group);
  batch.realPaths.add(candidate.realFile);
  batch.fileArgChars += candidate.argLength;
  let patternChanged = false;
  for (const text of candidate.ownPatterns) {
    if (!batch.patternTexts.has(text)) {
      batch.patternTexts.add(text);
      batch.patternChars += text.length + 1;
      patternChanged = true;
    }
  }
  if (patternChanged) batch.regex = null;
  for (const name of candidate.unrequestedNames) batch.unrequestedNames.add(name);
};

/**
 * Partitions the requested file groups of a mutant into `bun test` batches
 * while preserving request order. Contiguous files in the same `bunfig.toml`
 * folder share a process unless `randomize = true` is set, two symlinks
 * resolve to the same file, `-t` would match an unrequested test in another
 * file of the batch, or adding the file would exceed the CLI argument cap.
 */
const planBunBatches = (groups, { folderOf, wanted, fileTests }) => {
  const batches = [];
  let current = null;
  for (const group of groups) {
    const candidate = groupBatchMeta(group, folderOf(group.file), wanted, fileTests);
    const canMerge =
      current !== null &&
      !current.randomized &&
      !candidate.randomized &&
      candidate.dir === current.dir &&
      !current.realPaths.has(candidate.realFile) &&
      !hasPatternCollision(current, candidate) &&
      mergedArgChars(current, candidate) <= MAX_BATCH_ARG_CHARS;
    if (canMerge) {
      appendToBatch(current, candidate);
    } else {
      if (current !== null) batches.push(current.groups);
      current = startBatch(candidate);
    }
  }
  if (current !== null) batches.push(current.groups);
  return batches;
};

/**
 * Creates the bun test adapter for an `init` request. The companion runs on
 * Bun. Each dry run starts one `bun test` process for each test file, with a
 * preload that serves the instrumented files and records the hits of each
 * test. Each mutant run batches covering files by `bunfig.toml` folder.
 *
 * The companion reads this export from the `import()` namespace that
 * `loadAdapter` returns. The `ignoreExports` entry of the Fallow config
 * keeps it out of the unused-export and duplicate-export findings.
 */
export const createAdapter = async (init) => {
  validateInit(init);
  const version = bunVersion();
  const root = resolve(init.root);
  const overlay = buildOverlay(root, init.run_dir, init.path_map);
  const testFiles = initTestFiles(root, init, TEST_FILE_PATTERNS);
  const workDir = createWorkDir("fallow-mutation-bun-", overlay);
  const folderOf = runFolders(root, workDir.dir);
  Object.assign(process.env, init.options?.env ?? {});
  let processCount = 0;

  const runBunProcess = async ({ files, folder, hits, options }) => {
    processCount += 1;
    const junitPath = join(workDir.dir, `junit-${processCount}.xml`);
    // A Node child of a test writes a file that its overlay hook cannot serve
    // for certain (see `overlay-hook.mjs`).
    const errorsPath = overlayErrorsPath(workDir.overlayPath);
    writeFileSync(errorsPath, "");
    const started = performance.now();
    try {
      const exit = await spawnBun(bunArgs(files, junitPath, folder.config, options), {
        cwd: folder.cwd,
        env: childEnv(workDir, hits, options.mutantId, options.loopBudgetMs),
      });
      const durationMs = performance.now() - started;
      const incomplete = readFileSync(errorsPath, "utf8").trim();
      if (incomplete.length > 0) throw new CompanionError("overlay-incomplete", incomplete);
      const junit = readJunit(junitPath);
      exit.restoreNames(junit.cases);
      return { exit, junit, durationMs };
    } finally {
      rmSync(junitPath, { force: true });
    }
  };

  const runFile = async (file, options) => {
    const hits = join(workDir.dir, `hits-${processCount + 1}.jsonl`);
    const folder = folderOf(file);
    try {
      const { exit, junit, durationMs } = await runBunProcess({
        files: [folder.file],
        folder,
        hits,
        options,
      });
      return fileResult({
        file,
        exit,
        junit,
        hits,
        randomized: folder.randomized,
        durationMs,
      });
    } finally {
      rmSync(hits, { force: true });
    }
  };

  const runBatch = async (batch, options) => {
    const folders = batch.map((group) => folderOf(group.file));
    const folder = folders[0];
    const fileByPath = new Map();
    for (const [index, group] of batch.entries()) {
      const entry = folders[index];
      fileByPath.set(entry.file, group.file);
      fileByPath.set(normalizeJunitFile(relative(entry.realCwd, entry.realFile)), group.file);
      fileByPath.set(normalizeJunitFile(entry.realFile), group.file);
    }
    const { exit, junit, durationMs } = await runBunProcess({
      files: folders.map((entry) => entry.file),
      folder,
      hits: null,
      options,
    });
    return batchResult({
      batch,
      fileByPath,
      cwd: folder.cwd,
      exit,
      junit,
      bail: options.bail,
      durationMs,
    });
  };

  return childProcessAdapter({
    runnerName: RUNNER_NAME,
    init,
    version,
    testFiles,
    workDir,
    runFile,
    planBatches: (groups, context) => planBunBatches(groups, { ...context, folderOf }),
    runBatch,
  });
};
