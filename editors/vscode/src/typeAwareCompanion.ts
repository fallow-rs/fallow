import { existsSync, readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, isAbsolute, join, relative } from "node:path";
import {
  deleteEnvCaseInsensitive,
  getEnvCaseInsensitive,
  setEnvCaseInsensitive,
} from "./analysisBackoff.js";

const TYPE_AWARE_ENV = "FALLOW_TYPE_AWARE_BIN";
const TYPE_AWARE_SCRIPT_ENV = "FALLOW_TYPE_AWARE_SCRIPT";
const TYPE_AWARE_SOURCE_ENV = "FALLOW_TYPE_AWARE_BIN_SOURCE";
// `type-aware status` reads this marker as "a launcher resolved a
// version-matched companion from node_modules", not as a user override.
const PROJECT_COMPANION_SOURCE = "npm-wrapper";
const COMPANION_PACKAGE = "fallow-type-aware";
const COMPANION_FILE = "fallow-type-aware.mjs";

interface TypeAwareCommand {
  readonly binary: string;
  readonly script: string | null;
}

/** Resolve the executable form required by the Rust sidecar transport. */
export const typeAwareCommand = (
  companion: string,
  platform: NodeJS.Platform = process.platform,
  execPath: string = process.execPath,
): TypeAwareCommand =>
  platform === "win32"
    ? { binary: execPath, script: companion }
    : { binary: companion, script: null };

let bundledCompanion: string | null = null;

/**
 * Record the companion bundled in the extension. The extension gives it to
 * each Fallow child process through {@link typeAwareEnvironment}.
 */
export const configureBundledTypeAwareCompanion = (extensionPath: string): string | null => {
  const bundled = join(extensionPath, "dist", "type-aware", COMPANION_FILE);
  bundledCompanion = existsSync(bundled) ? bundled : null;
  return bundledCompanion;
};

const readVersion = (manifest: string): string | null => {
  try {
    const version: unknown = JSON.parse(readFileSync(manifest, "utf8")).version;
    return typeof version === "string" ? version : null;
  } catch {
    return null;
  }
};

const isInside = (parent: string, child: string): boolean => {
  const rel = relative(parent, child);
  return rel !== "" && !rel.startsWith("..") && !isAbsolute(rel);
};

/**
 * The `fallow-type-aware` package directory for a project `node_modules`. npm
 * and yarn hoist it to the top level. pnpm keeps it next to the `fallow`
 * wrapper in its store, so resolve it from the real wrapper path, as the npm
 * wrapper does.
 */
const companionPackageDir = (nodeModules: string): string | null => {
  const hoisted = join(nodeModules, COMPANION_PACKAGE);
  if (existsSync(join(hoisted, "package.json"))) {
    return hoisted;
  }
  try {
    const wrapper = realpathSync(join(nodeModules, "fallow", "package.json"));
    return dirname(createRequire(wrapper).resolve(`${COMPANION_PACKAGE}/package.json`));
  } catch {
    return null;
  }
};

/**
 * Find the `fallow-type-aware` companion in the project `node_modules` for a
 * Fallow binary from the same `node_modules`. The Rust client rejects a
 * companion with a different version, so accept only an exact version match.
 */
const projectTypeAwareCompanion = (
  fallowBinary: string,
  workspaceRoot: string | null,
): string | null => {
  if (!workspaceRoot) {
    return null;
  }
  const nodeModules = join(workspaceRoot, "node_modules");
  if (!isInside(nodeModules, fallowBinary)) {
    return null;
  }
  // The platform package manifest gives the version of the native binary.
  // The `.bin` launcher has no manifest, so use the wrapper package version.
  const fallowVersion =
    readVersion(join(dirname(fallowBinary), "package.json")) ??
    readVersion(join(nodeModules, "fallow", "package.json"));
  const companionDir = companionPackageDir(nodeModules);
  if (
    !fallowVersion ||
    !companionDir ||
    readVersion(join(companionDir, "package.json")) !== fallowVersion
  ) {
    return null;
  }
  const companion = join(companionDir, COMPANION_FILE);
  return existsSync(companion) ? companion : null;
};

interface TypeAwareEnvironmentOptions {
  readonly bundled?: string | null;
  readonly env?: NodeJS.ProcessEnv;
  readonly platform?: NodeJS.Platform;
  readonly execPath?: string;
}

const RUN_EXTERNAL_CODE_ENV = "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE";

/**
 * Whether `env` sets `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` under any letter
 * case (Windows environment keys are case-insensitive).
 */
export const hasRunExternalCodeEnv = (env: NodeJS.ProcessEnv = process.env): boolean =>
  Object.entries(env).some(
    ([key, value]) => key.toUpperCase() === RUN_EXTERNAL_CODE_ENV && Boolean(value?.trim()),
  );

/**
 * The full environment for a Fallow child process: the extension host
 * environment plus the type-aware companion entries. An executable LSP server
 * gets these options as they are, with no merge, so it needs the full set.
 *
 * Strips `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` (case-insensitively for Windows)
 * unless `workspaceTrusted` is `true`, so an untrusted workspace in Restricted
 * Mode cannot execute its own TypeScript content mappers.
 */
export const fallowChildEnvironment = (
  fallowBinary: string,
  workspaceRoot: string | null,
  env: NodeJS.ProcessEnv = process.env,
  workspaceTrusted = false,
): NodeJS.ProcessEnv => {
  const childEnv: NodeJS.ProcessEnv = { ...env };
  const companionEntries = typeAwareEnvironment(fallowBinary, workspaceRoot, { env });
  for (const [key, value] of Object.entries(companionEntries)) {
    setEnvCaseInsensitive(childEnv, key, value);
  }
  if (!workspaceTrusted) {
    deleteEnvCaseInsensitive(childEnv, RUN_EXTERNAL_CODE_ENV);
  }
  return childEnv;
};

/**
 * Environment entries that point a Fallow child process at its type-aware
 * companion. A user-set `FALLOW_TYPE_AWARE_BIN` wins. Next is a version-matched
 * project companion for a project-local binary. Last is the bundled companion.
 */
export const typeAwareEnvironment = (
  fallowBinary: string,
  workspaceRoot: string | null,
  {
    bundled = bundledCompanion,
    env = process.env,
    platform = process.platform,
    execPath = process.execPath,
  }: TypeAwareEnvironmentOptions = {},
): Readonly<Record<string, string>> => {
  if (getEnvCaseInsensitive(env, TYPE_AWARE_ENV)?.trim()) {
    return {};
  }
  const project = projectTypeAwareCompanion(fallowBinary, workspaceRoot);
  const companion = project ?? bundled;
  if (!companion) {
    return {};
  }
  const command = typeAwareCommand(companion, platform, execPath);
  return {
    [TYPE_AWARE_ENV]: command.binary,
    // An empty value counts as unset, so a stale script from the shell does not
    // reach a companion that runs directly.
    [TYPE_AWARE_SCRIPT_ENV]: command.script ?? "",
    ...(project ? { [TYPE_AWARE_SOURCE_ENV]: PROJECT_COMPANION_SOURCE } : {}),
  };
};
