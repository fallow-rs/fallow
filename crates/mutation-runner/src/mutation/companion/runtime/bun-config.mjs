// Generated from tools/mutation-runner/src/runtime/bun-config.mjs. Do not edit.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

// The `bunfig.toml` helpers of the bun-test adapter and of the Bun preloads.
// Only Bun loads this module.

/** The config file that Bun reads from its working folder. */
const BUNFIG = "bunfig.toml";

/**
 * Quotes one BUN_OPTIONS argument. Bun splits BUN_OPTIONS at each space
 * outside quotes, so a path with a space needs quotes. Gives null for a value
 * that holds both quote characters.
 */
export const quoteBunOption = (value) => {
  if (!value.includes('"')) return `"${value}"`;
  return value.includes("'") ? null : `'${value}'`;
};

export const isPlainObject = (value) => {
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

/**
 * The TOML text of the entries of a table. TOML has no null, so an entry with
 * a null value (from a JSON config) is left out.
 */
export const tomlTable = (entries, separator) => {
  const pairs = entries
    .filter(([, value]) => value !== null)
    .map(([key, value]) => [tomlString(key), tomlValue(value)]);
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
 * The parsed config file at `path`, `{}` for no file, or null when it does
 * not parse. Bun reads a `.json` or `.jsonc` config file as JSON with
 * comments and trailing commas, and any other file as TOML.
 */
const readConfig = (path) => {
  if (!existsSync(path)) return {};
  const parse = /\.jsonc?$/iu.test(path) ? Bun.JSONC.parse : Bun.TOML.parse;
  try {
    const config = parse(readFileSync(path, "utf8"));
    return isPlainObject(config) ? config : null;
  } catch {
    return null;
  }
};

/**
 * The parsed project config of a folder (see `readConfig`). A `--config=`
 * option of `bunOptions` names the file, else the `bunfig.toml` of the folder.
 */
export const projectConfig = (dir, bunOptions) =>
  readConfig(resolve(dir, optionsConfig(bunOptions) ?? BUNFIG));

export const asList = (value) => (value === undefined ? [] : [value].flat());

/** The start file of the Bun subprocess preload (see `writeStartFile`). */
const START_FILE = /fallow-subprocess-[0-9a-f]{16}\.cjs$/u;
/** The file name of a child config that `writeChildConfig` writes. */
const CHILD_CONFIG = /fallow-child-bunfig-[0-9a-f]{16}\.toml$/u;
/** A quoted `--config` option of a child config that `withChildConfig` adds. */
const CHILD_CONFIG_OPTION =
  /\s*(["'])--config=(?:(?!\1).)*fallow-child-bunfig-[0-9a-f]{16}\.toml\1/gu;

/** A preload entry that starts with `./` or `../`, as an absolute path from `dir`. */
const absolutePreload = (dir, entry) =>
  typeof entry === "string" && /^\.\.?[\\/]/u.test(entry) ? resolve(dir, entry) : entry;

/**
 * Writes a child config file next to the start file, and gives its path.
 * Parallel processes can write the same file. The rename makes each write
 * complete before a child can read it.
 */
const writeChildConfig = (startFile, text) => {
  const hash = createHash("sha256").update(text).digest("hex").slice(0, 16);
  const path = join(dirname(startFile), `fallow-child-bunfig-${hash}.toml`);
  if (existsSync(path)) return path;
  const temporary = `${path}.${process.pid}.tmp`;
  writeFileSync(temporary, text);
  try {
    renameSync(temporary, path);
  } catch (error) {
    rmSync(temporary, { force: true });
    if (!existsSync(path)) throw error;
  }
  return path;
};

/** `preload` with the start file first, and each relative entry absolute from `cwd`. */
const withStartFile = (preload, cwd, startFile) => [
  startFile,
  ...asList(preload).map((entry) => absolutePreload(cwd, entry)),
];

/**
 * The path of a child config of `config`, the parsed config of a Bun child
 * that starts in `cwd`, or null when `config` has no preload or has a value
 * with no TOML text here.
 *
 * A `bun test` process runs the `[test] preload` entries and any other Bun
 * process runs the top-level `preload` entries, in both cases before the
 * preloads of BUN_OPTIONS. The child config puts the start file first in each
 * of the two lists that the config has.
 */
const childConfigFile = (config, cwd, startFile) => {
  if (config === null) return null;
  const test = isPlainObject(config.test) ? config.test : {};
  const hasTopLevel = asList(config.preload).length > 0;
  const hasTest = asList(test.preload).length > 0;
  if (!hasTopLevel && !hasTest) return null;
  const child = { ...config };
  if (hasTopLevel) child.preload = withStartFile(config.preload, cwd, startFile);
  if (hasTest) child.test = { ...test, preload: withStartFile(test.preload, cwd, startFile) };
  const text = tomlTable(Object.entries(child), "\n");
  return text === null ? null : writeChildConfig(startFile, `${text}\n`);
};

/** The start file of Fallow that a BUN_OPTIONS value preloads, or undefined. */
const optionsStartFile = (options) =>
  bunOptionArgs(options)
    .map((arg) => /^--preload=(.+)$/su.exec(arg)?.[1])
    .find((path) => path !== undefined && START_FILE.test(path));

/**
 * Gives `env` with the child config of a Bun process that starts in `cwd`.
 *
 * A Bun process runs the preloads of its config before the preloads of
 * BUN_OPTIONS. A config preload that imports a source file then loads the
 * original file before the subprocess preload serves the instrumented file,
 * and the child runs the original code for each mutant (issues #6037 and
 * #6058). When the project config of `cwd` has a preload, this function
 * writes a copy of that config with the start file first (see
 * `childConfigFile`), and adds `--config=<copy>` at the end of BUN_OPTIONS.
 * Bun reads relative paths of a config file from the working folder, so the
 * copy keeps them, but a relative preload path becomes absolute.
 *
 * The decision is made for each child, from its own working folder, because
 * `--config` replaces the config of that folder. A child config of an earlier
 * process is removed first. The other options keep their text. `env` is
 * returned unchanged when its BUN_OPTIONS has no start file of Fallow.
 */
const withChildConfig = (env, cwd, startFile) => {
  const options = env.BUN_OPTIONS;
  const own = options.replace(CHILD_CONFIG_OPTION, "");
  const path = childConfigFile(projectConfig(cwd, own), cwd, startFile);
  const flag = path === null ? null : quoteBunOption(`--config=${path}`);
  const next = flag === null ? own : `${own} ${flag}`;
  return next === options ? env : { ...env, BUN_OPTIONS: next };
};

/** True for a command that starts Bun. */
const isBun = (command) =>
  typeof command === "string" &&
  (command === process.execPath || /^bun(?:\.exe)?$/iu.test(basename(command)));

/**
 * The options of `bun` that take their value as the next argument (measured
 * on Bun 1.4.3). The scan skips that value, so a value such as the path of
 * `--preload ./setup.ts` is not the entry file.
 */
const VALUE_OPTIONS = new Set([
  "--conditions",
  "--console-depth",
  "--cpu-prof-dir",
  "--cpu-prof-interval",
  "--cpu-prof-name",
  "--cron-period",
  "--cron-title",
  "--define",
  "--disable-warning",
  "--dns-result-order",
  "--drop",
  "--elide-lines",
  "--env-file",
  "--eval",
  "--extension-order",
  "--feature",
  "--fetch-preconnect",
  "--filter",
  "--heap-prof-dir",
  "--heap-prof-interval",
  "--heap-prof-name",
  "--import",
  "--install",
  "--jsx-factory",
  "--jsx-fragment",
  "--jsx-import-source",
  "--jsx-runtime",
  "--loader",
  "--main-fields",
  "--max-http-header-size",
  "--port",
  "--preload",
  "--print",
  "--redirect-warnings",
  "--require",
  "--shell",
  "--title",
  "--tsconfig-override",
  "--unhandled-rejections",
  "--user-agent",
  "--watch-kill-signal",
  "-F",
  "-d",
  "-e",
  "-l",
  "-p",
  "-r",
]);

/**
 * The `--cwd` and `--config=` options of a Bun command line. `cwd` and
 * `config` are undefined when the command line has no such option, and
 * `configIndex` is the index of the last `--config=` option.
 *
 * Bun reads the options before the entry file, after a `run` command, and
 * among the file filters of a `test` command. The scan stops at the entry
 * file. Bun 1.4.3 reads no other form of the config option from the command
 * line (`-c` and `--config <path>` have no effect).
 */
const argvOptions = (argv) => {
  const found = { cwd: undefined, config: undefined, configIndex: -1 };
  let command = null;
  for (let index = 1; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--") break;
    if (arg === "--cwd") {
      found.cwd = argv[index + 1];
      index += 1;
    } else if (arg.startsWith("--cwd=")) {
      found.cwd = arg.slice("--cwd=".length);
    } else if (VALUE_OPTIONS.has(arg)) {
      index += 1;
    } else if (arg.startsWith("--config=")) {
      found.config = arg.slice("--config=".length);
      found.configIndex = index;
    } else if (!arg.startsWith("-") && command !== "test") {
      if (command !== null || (arg !== "run" && arg !== "test")) break;
      command = arg;
    }
  }
  return found;
};

/**
 * Gives the command line and the options of a Bun child with the child config
 * of the config that the child reads, as `[argv, options]`. The two values are
 * the input values when nothing changes.
 *
 * Only a Bun command gets a child config: another process, such as a shell,
 * can start Bun in another folder. A call with no `env` option, or a null
 * `env`, gives the child `startEnv`, the environment of the process start.
 * A `--config=` option of the command line wins over the one of BUN_OPTIONS,
 * so it gets the path of a child config of its own file.
 */
const withChildSpawnConfig = (argv, options, startEnv) => {
  if (!Array.isArray(argv) || !isBun(argv[0])) return [argv, options];
  const env = options?.env ?? startEnv;
  if (typeof env.BUN_OPTIONS !== "string") return [argv, options];
  const startFile = optionsStartFile(env.BUN_OPTIONS);
  if (startFile === undefined) return [argv, options];
  const found = argvOptions(argv);
  const cwd = resolve(options?.cwd ?? ".", found.cwd ?? ".");
  const nextEnv = withChildConfig(env, cwd, startFile);
  const nextOptions = nextEnv === env ? options : { ...options, env: nextEnv };
  const configPath = found.config === undefined ? undefined : resolve(cwd, found.config);
  if (configPath === undefined || CHILD_CONFIG.test(configPath)) return [argv, nextOptions];
  const path = childConfigFile(readConfig(configPath), cwd, startFile);
  if (path === null) return [argv, nextOptions];
  return [argv.with(found.configIndex, `--config=${path}`), nextOptions];
};

/**
 * Gives the arguments of a `Bun.spawn` or `Bun.spawnSync` call with the child
 * config of the child (see `withChildSpawnConfig`). The call takes either a
 * command line and options, or one object with the command line in `cmd`.
 */
export const withChildSpawnArgs = (command, options, startEnv) => {
  if (Array.isArray(command)) return withChildSpawnConfig(command, options, startEnv);
  const [argv, next] = withChildSpawnConfig(command?.cmd, command, startEnv);
  return [argv === command?.cmd ? next : { ...next, cmd: argv }, options];
};
