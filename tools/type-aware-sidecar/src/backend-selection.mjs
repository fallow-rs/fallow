import { BACKENDS, BACKEND_FAMILY } from "./generated-protocol.mjs";

const BACKEND_ENV = "FALLOW_TYPE_AWARE_BACKEND";
export const RUN_EXTERNAL_CODE_ENV = "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE";
const TRUTHY_VALUES = new Set(["1", "true", "yes", "on"]);
const FALSY_VALUES = new Set(["0", "false", "no", "off"]);

/**
 * Resolve whether the trusted caller opted into external TypeScript content
 * mappers through `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE`. Defaults to `false`.
 *
 * @param {NodeJS.ProcessEnv} env
 * @returns {boolean}
 */
export const parseRunExternalCode = (env = process.env) => {
  const raw = env[RUN_EXTERNAL_CODE_ENV];
  if (raw === undefined) return false;
  const trimmed = raw.trim();
  if (trimmed === "") return false;
  const normalized = trimmed.toLowerCase();
  if (FALSY_VALUES.has(normalized)) return false;
  if (TRUTHY_VALUES.has(normalized)) return true;
  throw new Error(
    `unknown ${RUN_EXTERNAL_CODE_ENV} value \`${trimmed}\`; expected one of: true, false, 1, 0, yes, no, on, off`,
  );
};

/**
 * Whether `backend` accepts the `runExternalCode` option on `new sync.API`.
 * Only `tsrs` supports TypeScript content mappers.
 *
 * @param {{ family?: string }} backend
 * @returns {boolean}
 */
export const supportsRunExternalCode = (backend) => backend?.family === "tsrs";

/**
 * Resolve the backend that `FALLOW_TYPE_AWARE_BACKEND` selects. An unset or
 * empty value selects the default backend.
 *
 * @param {NodeJS.ProcessEnv} env
 * @returns {{ family: string, package: string, version: string }}
 */
export const selectBackend = (env = process.env) => {
  const requested = env[BACKEND_ENV]?.trim() || BACKEND_FAMILY;
  const backend = BACKENDS.find((candidate) => candidate.family === requested);
  if (backend) return backend;
  const known = BACKENDS.map((candidate) => candidate.family).join(", ");
  throw new Error(`unknown ${BACKEND_ENV} value \`${requested}\`; expected one of: ${known}`);
};

const versionCore = (version) => {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:[-+]|$)/u.exec(version);
  return match ? match.slice(1).map(Number) : undefined;
};

const compareCores = (left, right) =>
  left.map((part, index) => part - right[index]).find((difference) => difference !== 0) ?? 0;

/**
 * Whether a resolved backend package version is in one of the ranges that the
 * protocol manifest supports. Only `major.minor.patch` counts, so a tsrs build
 * tag such as `-ts7.1.0-beta`, `-beta.tsrs3` or `-rc.1`, or a TypeScript
 * prerelease, stays in range.
 *
 * @param {{ supported_ranges: ReadonlyArray<{ minimum_version: string, below_version: string }> }} backend
 * @param {string} version
 */
export const supportsVersion = (backend, version) => {
  const core = versionCore(version);
  if (!core) return false;
  return backend.supported_ranges.some(
    (range) =>
      compareCores(core, versionCore(range.minimum_version)) >= 0 &&
      compareCores(core, versionCore(range.below_version)) < 0,
  );
};

/**
 * The supported ranges in npm notation, for messages.
 *
 * @param {{ supported_ranges: ReadonlyArray<{ minimum_version: string, below_version: string }> }} backend
 */
export const supportedRange = (backend) =>
  backend.supported_ranges
    .map((range) => `>=${range.minimum_version} <${range.below_version}`)
    .join(" || ");
