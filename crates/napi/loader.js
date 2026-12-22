const fs = require("node:fs");
const path = require("node:path");
const { configureTypeAwareCommand } = require("./type-aware-command.js");

const packageVersion = require("./package.json").version;

const existingCompanion = (manifestPath) => {
  const companion = path.join(path.dirname(manifestPath), "fallow-type-aware.mjs");
  return fs.existsSync(companion) ? companion : null;
};

const resolveTypeAwareCompanion = () => {
  try {
    const manifestPath = require.resolve("fallow-type-aware/package.json");
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    return manifest.version === packageVersion ? existingCompanion(manifestPath) : null;
  } catch {
    return null;
  }
};

const configureTypeAwareCompanion = () => {
  if (process.env.FALLOW_TYPE_AWARE_BIN) return;
  const companion = resolveTypeAwareCompanion();
  if (companion) {
    configureTypeAwareCommand(companion);
  }
};

let similarCodeCompanion;

const resolveSimilarCodeCompanion = () => {
  if (similarCodeCompanion !== undefined) return similarCodeCompanion;
  try {
    const manifestPath = require.resolve("fallow-similar-code/package.json");
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    if (manifest.version !== packageVersion) {
      throw new Error(
        `similar-code companion version mismatch, expected ${packageVersion} but got ${manifest.version}`,
      );
    }
    const {
      resolveBinaryArtifact,
      resolvePlatformPackage,
    } = require("fallow-similar-code/scripts/run-binary.js");
    const { verifyBinary } = require("fallow-similar-code/scripts/verify-binary.js");
    const artifact = resolveBinaryArtifact(resolvePlatformPackage());
    const verification = verifyBinary(artifact);
    if (!verification.ok) {
      const error = new Error(
        `similar-code companion verification failed: ${verification.message}`,
      );
      error.code = verification.code;
      throw error;
    }
    similarCodeCompanion = { binary: artifact.binaryPath };
  } catch (error) {
    similarCodeCompanion = { error };
  }
  return similarCodeCompanion;
};

const similarCodeProviderError = (cause) => {
  const error = new Error(
    "The exact local similar-code companion is unavailable. Reinstall @fallow-cli/fallow-node, then run `fallow similar-code setup --local`.",
  );
  error.name = "FallowError";
  error.code = "FALLOW_SIMILAR_CODE_PROVIDER_NOT_READY";
  error.exitCode = 3;
  error.help = "Model setup is an explicit CLI action and is never started by the Node API.";
  error.cause = cause;
  return error;
};

configureTypeAwareCompanion();
const native = require("./index.js");

// Copy the options and read each property one time, so the native binding gets
// the values that this check saw. The native conversion rejects NaN and
// Infinity without the option name. `for...in` reads the same keys as that
// conversion. `copies` keeps a shared or cyclic object as one copy.
function snapshotOptions(value, name = "", copies = new Map()) {
  if (typeof value === "number" && !Number.isFinite(value)) {
    throw new Error(`Invalid ${name || "options"}: must be a finite number (got ${value})`);
  }
  if (value === null || typeof value !== "object") return value;
  if (copies.has(value)) return copies.get(value);
  if (Array.isArray(value)) {
    const copy = [];
    copies.set(value, copy);
    const { length } = value;
    for (let index = 0; index < length; index += 1) {
      copy.push(snapshotOptions(value[index], `${name}[${index}]`, copies));
    }
    return copy;
  }
  const copy = Object.create(null);
  copies.set(value, copy);
  for (const key in value) {
    copy[key] = snapshotOptions(value[key], name ? `${name}.${key}` : key, copies);
  }
  return copy;
}

function wrap(run) {
  return async (options = {}) => {
    try {
      return await run(snapshotOptions(options));
    } catch (error) {
      if (error.name === "FallowError") throw error;
      const failure = new Error(error.message, { cause: error });
      failure.name = "FallowError";
      failure.code = error.code?.startsWith("FALLOW_") ? error.code : "FALLOW_INVALID_INPUT";
      failure.exitCode = error.exitCode ?? 2;
      throw failure;
    }
  };
}

const binding = {
  analyze: wrap(native.analyze),
  guard: wrap(native.guard),
  impactClosure: wrap(native.impactClosure),
  inspect: wrap(native.inspect),
  project: wrap(native.project),
  security: wrap(native.security),
  audit: wrap(native.audit),
  similarCode: wrap((options) => {
    const companion = resolveSimilarCodeCompanion();
    if (companion.error) throw similarCodeProviderError(companion.error);
    return native.similarCode({ ...options, adapterProviderPath: companion.binary });
  }),
};

const removed = {
  detectDeadCode: 'analyze({ kind: "dead-code" })',
  detectArchitecture: 'analyze({ kind: "architecture" })',
  detectCircularDependencies: 'analyze({ kind: "architecture", onlyRules: ["cycles"] })',
  detectBoundaryViolations: 'analyze({ kind: "architecture", onlyRules: ["boundaries"] })',
  detectDuplication: 'analyze({ kind: "duplication" })',
  detectFeatureFlags: 'analyze({ kind: "flags" })',
  computeComplexity: 'analyze({ kind: "health", complexity: true })',
  computeHealth: 'analyze({ kind: "health" })',
  detectSimilarCode: "similarCode(options)",
};
module.exports = new Proxy(binding, {
  get(target, name, receiver) {
    if (!Object.hasOwn(removed, name)) return Reflect.get(target, name, receiver);
    const replacement = removed[name];
    const error = new Error(name + " was removed in v4. Use " + replacement + ".");
    error.name = "FallowRemovedExportError";
    error.replacement = replacement;
    throw error;
  },
});
