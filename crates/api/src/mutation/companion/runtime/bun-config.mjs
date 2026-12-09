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

export const tomlTable = (entries, separator) => {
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
 * does not parse. A `--config=` option of `bunOptions` names the file, else the
 * `bunfig.toml` of the folder. Bun reads a `.json` config file as JSON with
 * comments and trailing commas, and any other file as TOML.
 */
export const projectConfig = (dir, bunOptions) => {
  const path = resolve(dir, optionsConfig(bunOptions) ?? BUNFIG);
  if (!existsSync(path)) return {};
  const parse = /\.json$/iu.test(path) ? Bun.JSONC.parse : Bun.TOML.parse;
  try {
    const config = parse(readFileSync(path, "utf8"));
    return isPlainObject(config) ? config : null;
  } catch {
    return null;
  }
};

export const asList = (value) => (value === undefined ? [] : [value].flat());

/** The start file of the Bun subprocess preload (see `writeStartFile`). */
const START_FILE = /fallow-subprocess-[0-9a-f]{16}\.cjs$/u;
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

/**
 * The text of the child config of `cwd`, or null when the project config of
 * `cwd` has no top-level `preload`, does not parse, or has a value with no
 * TOML text here.
 */
const childConfigText = (cwd, bunOptions, startFile) => {
  const config = projectConfig(cwd, bunOptions);
  if (config === null) return null;
  const preload = asList(config.preload).map((entry) => absolutePreload(cwd, entry));
  if (preload.length === 0) return null;
  const text = tomlTable(Object.entries({ ...config, preload: [startFile, ...preload] }), "\n");
  return text === null ? null : `${text}\n`;
};

/**
 * Gives `env` with the child config of a Bun process that starts in `cwd`.
 *
 * A Bun process runs the top-level `preload` of its config before the
 * preloads of BUN_OPTIONS. A top-level preload that imports a source file
 * then loads the original file before the subprocess preload serves the
 * instrumented file, and the child runs the original code for each mutant
 * (issue #6037). When the project config of `cwd` has a top-level `preload`,
 * this function writes a copy of that config with the start file first, and
 * adds `--config=<copy>` at the end of BUN_OPTIONS. Bun reads relative paths
 * of a config file from the working folder, so the copy keeps them, but a
 * relative preload path becomes absolute.
 *
 * The decision is made for each child, from its own working folder, because
 * `--config` replaces the config of that folder. A child config of an earlier
 * process is removed first. The other options keep their text. `env` is
 * returned unchanged when its BUN_OPTIONS has no start file of Fallow.
 */
const withChildConfig = (env, cwd) => {
  const options = env.BUN_OPTIONS;
  if (typeof options !== "string") return env;
  const startFile = bunOptionArgs(options)
    .map((arg) => /^--preload=(.+)$/su.exec(arg)?.[1])
    .find((path) => path !== undefined && START_FILE.test(path));
  if (startFile === undefined) return env;
  const own = options.replace(CHILD_CONFIG_OPTION, "");
  const text = childConfigText(cwd, own, startFile);
  const flag =
    text === null ? null : quoteBunOption(`--config=${writeChildConfig(startFile, text)}`);
  const next = flag === null ? own : `${own} ${flag}`;
  return next === options ? env : { ...env, BUN_OPTIONS: next };
};

/** True for a command that starts Bun. */
const isBun = (command) =>
  typeof command === "string" &&
  (command === process.execPath || /^bun(?:\.exe)?$/iu.test(basename(command)));

/**
 * The `--cwd` option of a Bun command line, or undefined. Bun reads the config
 * of that folder. The scan stops at the first argument that is not an option,
 * except the `run` command.
 */
const argvCwd = (argv) => {
  for (let index = 1; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--cwd") return argv[index + 1];
    if (arg.startsWith("--cwd=")) return arg.slice("--cwd=".length);
    if (!arg.startsWith("-") && arg !== "run") return undefined;
  }
  return undefined;
};

/**
 * Gives the options of a `Bun.spawn` or `Bun.spawnSync` call with the child
 * config of the folder that the child reads its config from. Only a Bun
 * command gets a child config: another process, such as a shell, can start
 * Bun in another folder. A call with no `env` option, or a null `env`, gives
 * the child `startEnv`, the environment of the process start.
 */
export const withChildSpawnConfig = (options, argv, startEnv) => {
  if (!Array.isArray(argv) || !isBun(argv[0])) return options;
  const env = options?.env ?? startEnv;
  const cwd = resolve(options?.cwd ?? ".", argvCwd(argv) ?? ".");
  const next = withChildConfig(env, cwd);
  return next === env ? options : { ...options, env: next };
};
