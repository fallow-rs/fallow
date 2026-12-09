// Generated from tools/mutation-runner/src/adapters/bun-test.mjs. Do not edit.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { CompanionError } from "../protocol.mjs";
import { CHILD_ENV, overlayErrorsPath } from "../runtime/child.mjs";
import {
  hasProjectLoader,
  subprocessPreloadFlag,
  writeStartFile,
} from "../runtime/subprocess-options.mjs";
import {
  childProcessAdapter,
  createWorkDir,
  initTestFiles,
  spawnWithStderrTail,
  withTestIds,
} from "./child-process.mjs";
import {
  buildOverlay,
  dryRunTimeout,
  hasRun,
  isSupportedVersion,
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

const failureKind = (type) => {
  if (type === "TimeoutError") return "timeout";
  return type === "AssertionError" ? "assertion" : "error";
};

const numberOrNull = (text) => (text === undefined ? null : Number(text));

const secondsToMs = (text) => (text === undefined ? null : Number(text) * 1000);

/** Builds a test case. `suites` starts with the testsuite of the test file. */
const junitCase = (suites, attributes) => ({
  parts: [...suites.slice(1), attributes.name ?? ""],
  line: numberOrNull(attributes.line),
  durationMs: secondsToMs(attributes.time),
  status: "pass",
  failureKind: null,
  error: null,
});

const markFailed = (testCase, attributes) => {
  testCase.status = "fail";
  testCase.failureKind = failureKind(attributes.type);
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
    if (tag.close) state.suites.pop();
    else if (!tag.selfClose) state.suites.push(tag.attributes.name ?? "");
  },
  testcase: (state, tag) => {
    if (tag.close) {
      state.current = null;
      return;
    }
    const testCase = junitCase(state.suites, tag.attributes);
    state.cases.push(testCase);
    state.current = tag.selfClose ? null : testCase;
  },
  failure: markCase(markFailed),
  error: markCase(markFailed),
  skipped: markCase(markSkipped),
};

/**
 * Reads the test cases of a `bun test` JUnit report in document order. Each
 * case has the names of its suites and its own name, its line, its time,
 * and its status. The first `testsuite` is the test file.
 */
const parseJunit = (xml) => {
  const state = { suites: [], cases: [], current: null };
  for (const [, close, tag, attributeText, selfClose] of xml.matchAll(JUNIT_TAG)) {
    JUNIT_HANDLERS[tag](state, {
      close: close === "/",
      selfClose: selfClose === "/",
      attributes: xmlAttributes(attributeText),
    });
  }
  return state.cases;
};

const readJunit = (path) => (existsSync(path) ? parseJunit(readFileSync(path, "utf8")) : []);

const readLines = (path) =>
  existsSync(path)
    ? readFileSync(path, "utf8")
        .split("\n")
        .filter((line) => line.length > 0)
        .map((line) => JSON.parse(line))
    : [];

/** Starts one `bun test` process and waits for it. */
const spawnBun = (args, { cwd, env }) =>
  new Promise((resolveExit, rejectExit) => {
    const { child, stderr } = spawnWithStderrTail(process.execPath, args, {
      cwd,
      env,
      tailBytes: STDERR_TAIL_BYTES,
    });
    child.on("error", rejectExit);
    child.on("close", (code, signal) => resolveExit({ code, signal, stderr: stderr() }));
  });

const hasFailedCase = (cases) => cases.some((testCase) => testCase.status === "fail");

/**
 * True for a non-zero exit with no failed test: a failure outside a test,
 * for example a test file that throws when it loads, or an unhandled error.
 * A filter that matches no test also exits non-zero; the run then has no
 * executed test.
 */
const failedOutsideTests = (exit, cases) =>
  exit.code !== 0 && !hasFailedCase(cases) && !NO_MATCH.test(exit.stderr);

const exitReason = (exit) =>
  exit.signal === null ? `exit code ${exit.code}` : `signal ${exit.signal}`;

/** The first error line of the Bun output, or the end of the output. */
const errorDetail = (stderr) => {
  const lines = stderr.split("\n").map((line) => line.trim());
  const nonEmpty = lines.filter((line) => line.length > 0);
  return lines.find((line) => ERROR_LINE.test(line)) ?? nonEmpty.slice(-5).join("\n");
};

/** Gives the errors outside a test of one process. */
const processErrors = (exit, cases, file) =>
  failedOutsideTests(exit, cases)
    ? [
        {
          message: `bun test failed outside a test (${exitReason(exit)}): ${errorDetail(exit.stderr)}`,
          file,
        },
      ]
    : [];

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
 * The arguments of one `bun test` process. `file` is relative to its folder,
 * and `config` is the path of the generated config file or null.
 */
const bunArgs = (file, junit, config, { timeoutMs = DRY_RUN_TIMEOUT_MS, pattern, bail }) => [
  "test",
  ...preloadArgs(config),
  "--reporter=junit",
  `--reporter-outfile=${junit}`,
  "--timeout",
  String(timeoutMs),
  ...optionalArgs(bail === true, ["--bail"]),
  ...optionalArgs(pattern !== undefined, ["-t", pattern]),
  // A path that starts with `./` names one file. A bare name is a filter.
  `./${file}`,
];

/**
 * Quotes one BUN_OPTIONS argument. Bun splits BUN_OPTIONS at each space
 * outside quotes, so a path with a space needs quotes. Gives null for a value
 * that holds both quote characters.
 */
const quoteBunOption = (value) => {
  if (!value.includes('"')) return `"${value}"`;
  return value.includes("'") ? null : `'${value}'`;
};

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

const childEnv = (workDir, hits, mutantId) => {
  const env = {
    ...process.env,
    [CHILD_ENV.overlay]: workDir.overlayPath,
    [CHILD_ENV.hits]: hits,
    BUN_OPTIONS: bunOptions(workDir.overlayPath, mutantId),
    NODE_OPTIONS: nodeOptions(workDir.overlayPath, mutantId),
  };
  if (mutantId !== null) env[CHILD_ENV.active] = mutantId;
  return env;
};

const isPlainObject = (value) => {
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
};

/**
 * A float stays a float: `String(1e20)` has no exponent, and TOML reads that
 * text as an integer outside the 64-bit range.
 */
const tomlNumber = (value) => {
  if (Number.isNaN(value)) return "nan";
  if (!Number.isFinite(value)) return value > 0 ? "inf" : "-inf";
  return Number.isSafeInteger(value) || !Number.isInteger(value)
    ? String(value)
    : value.toExponential();
};

/** JSON escapes the control characters below U+0020, and TOML also needs U+007F. */
const tomlString = (value) => JSON.stringify(value).replaceAll("\x7f", "\\u007F");

/** A date or time of TOML, as `Bun.TOML.parse` gives it (a `Temporal` value). */
const TOML_DATE_TIME =
  /^(?:\d{4}-\d{2}-\d{2}(?:T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})?)?|\d{2}:\d{2}:\d{2}(?:\.\d+)?)$/u;

const tomlDateTime = (value) => {
  const text = String(value);
  return TOML_DATE_TIME.test(text) ? text : null;
};

const tomlArray = (items) => {
  const values = items.map(tomlValue);
  return values.includes(null) ? null : `[${values.join(", ")}]`;
};

const tomlTable = (entries, separator) => {
  const pairs = entries.map(([key, value]) => [tomlString(key), tomlValue(value)]);
  if (pairs.some(([, value]) => value === null)) return null;
  return pairs.map(([key, value]) => `${key} = ${value}`).join(separator);
};

const tomlInlineTable = (value) => {
  const entries = Object.entries(value);
  if (entries.length === 0) return "{}";
  const text = tomlTable(entries, ", ");
  return text === null ? null : `{ ${text} }`;
};

const tomlObject = (value) => {
  if (Array.isArray(value)) return tomlArray(value);
  return isPlainObject(value) ? tomlInlineTable(value) : tomlDateTime(value);
};

/**
 * The TOML text of a value of `Bun.TOML.parse`, with each table as an inline
 * table. Gives null for a value with no TOML text here.
 */
const tomlValue = (value) => {
  switch (typeof value) {
    case "string":
      return tomlString(value);
    case "boolean":
    case "bigint":
      return String(value);
    case "number":
      return tomlNumber(value);
    case "object":
      return value === null ? null : tomlObject(value);
    default:
      return null;
  }
};

/**
 * Splits BUN_OPTIONS into arguments as Bun does: at each space outside
 * quotes. A quote pair around a whole argument is removed.
 */
const bunOptionArgs = (options) =>
  [...options.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/gu)].map(
    ([, double, single, bare]) => double ?? single ?? bare,
  );

/**
 * The config file that a `--config=<path>` option of BUN_OPTIONS names, or
 * undefined for none. The last option wins. Bun 1.4.3 reads no other form of
 * the option from BUN_OPTIONS (`-c` and `--config <path>` have no effect).
 */
const optionsConfig = (options) =>
  bunOptionArgs(options)
    .map((arg) => /^--config=(.+)$/su.exec(arg)?.[1])
    .findLast((path) => path !== undefined);

/**
 * The parsed project config of a folder, `{}` for no file, or null when it
 * does not parse. A `--config=` option of BUN_OPTIONS names the file, else the
 * `bunfig.toml` of the folder. The `--config` of the adapter replaces either.
 */
const projectConfig = (dir) => {
  const path = resolve(dir, optionsConfig(process.env.BUN_OPTIONS ?? "") ?? BUNFIG);
  if (!existsSync(path)) return {};
  try {
    const config = Bun.TOML.parse(readFileSync(path, "utf8"));
    return isPlainObject(config) ? config : null;
  } catch {
    return null;
  }
};

const asList = (value) => (value === undefined ? [] : [value].flat());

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
  const config = projectConfig(dir);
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
    return { cwd, config, randomized: isRandomized(cwd) };
  };
  return (file) => {
    const dir = bunfigFolder(root, file);
    if (!folders.has(dir)) folders.set(dir, folder(dir));
    return { ...folders.get(dir), file: posix.relative(dir, file) };
  };
};

/** Reads the result of one finished `bun test` process. */
const fileResult = ({ file, exit, junit, hits, randomized, durationMs }) => {
  const cases = readJunit(junit);
  const tests = withTestIds(file, cases).map((test) => ({ ...test, hits: [] }));
  const rows = readLines(hits);
  return {
    tests,
    shared: joinHits(tests, rows, randomized),
    staticHits: new Set(rows.flatMap((row) => row.static_hits)),
    loaded: new Set(rows.flatMap((row) => row.loaded)),
    timedOut: false,
    errors: processErrors(exit, cases, file),
    durationMs,
  };
};

/**
 * Creates the bun test adapter for an `init` request. The companion runs on
 * Bun. Each dry run and each run starts one `bun test` process for each test
 * file, with a preload that serves the instrumented files and records the
 * hits of each test.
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

  const runFile = async (file, options) => {
    processCount += 1;
    const junit = join(workDir.dir, `junit-${processCount}.xml`);
    const hits = join(workDir.dir, `hits-${processCount}.jsonl`);
    const folder = folderOf(file);
    // A Node child of a test writes a file that its overlay hook cannot serve
    // for certain (see `overlay-hook.mjs`).
    const errorsPath = overlayErrorsPath(workDir.overlayPath);
    writeFileSync(errorsPath, "");
    const started = performance.now();
    try {
      const exit = await spawnBun(bunArgs(folder.file, junit, folder.config, options), {
        cwd: folder.cwd,
        env: childEnv(workDir, hits, options.mutantId),
      });
      const durationMs = performance.now() - started;
      const incomplete = readFileSync(errorsPath, "utf8").trim();
      if (incomplete.length > 0) throw new CompanionError("overlay-incomplete", incomplete);
      return fileResult({
        file,
        exit,
        junit,
        hits,
        randomized: folder.randomized,
        durationMs,
      });
    } finally {
      rmSync(junit, { force: true });
      rmSync(hits, { force: true });
    }
  };

  return childProcessAdapter({
    runnerName: RUNNER_NAME,
    init,
    version,
    testFiles,
    workDir,
    runFile,
  });
};
