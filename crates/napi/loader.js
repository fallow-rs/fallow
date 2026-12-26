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

function isObjectPrototype(object) {
  return (
    object !== null &&
    Object.getPrototypeOf(object) === null &&
    Object.hasOwn(object, "isPrototypeOf")
  );
}

function isPlainObject(value) {
  const proto = Object.getPrototypeOf(value);
  return proto === null || isObjectPrototype(proto);
}

function optionKeys(value) {
  const keys = new Set();
  const seen = new Set();
  for (
    let proto = value;
    proto !== null && proto !== Object.prototype && (proto === value || !isObjectPrototype(proto));
    proto = Object.getPrototypeOf(proto)
  ) {
    for (const key of Object.getOwnPropertyNames(proto)) {
      if (seen.has(key)) continue;
      seen.add(key);
      if (key === "constructor") continue;
      const descriptor = Object.getOwnPropertyDescriptor(proto, key);
      if (!descriptor) continue;
      if (typeof descriptor.get === "function") {
        keys.add(key);
      } else if ("value" in descriptor && typeof descriptor.value !== "function") {
        keys.add(key);
      }
    }
  }
  return keys;
}

// Copy the options and read each property one time, so the native binding gets
// the values that this check saw. The native conversion rejects NaN and
// Infinity without the option name. `optionKeys` includes class getters and
// non-enumerable data properties while ignoring methods and setter-only keys.
// `copies` keeps a shared or cyclic object as one copy.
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
  const keys = optionKeys(value);
  if (keys.size === 0 && !isPlainObject(value)) {
    throw new Error(`Invalid ${name || "options"}: the object has no option that fallow can read`);
  }
  const copy = Object.create(null);
  copies.set(value, copy);
  for (const key of keys) {
    copy[key] = snapshotOptions(value[key], name ? `${name}.${key}` : key, copies);
  }
  return copy;
}

function wrap(run) {
  return async (options = {}) => {
    try {
      return await run(snapshotOptions(options));
    } catch (error) {
      if (error && error.name === "FallowError") throw error;
      const message =
        error && typeof error === "object" && typeof error.message === "string"
          ? error.message
          : String(error);
      const failure = new Error(message, { cause: error });
      failure.name = "FallowError";
      failure.code =
        error && typeof error.code === "string" && error.code.startsWith("FALLOW_")
          ? error.code
          : "FALLOW_INVALID_INPUT";
      failure.exitCode = error && typeof error.exitCode === "number" ? error.exitCode : 2;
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
