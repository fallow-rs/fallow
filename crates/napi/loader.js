const crypto = require("node:crypto");
const fs = require("node:fs");
const { createRequire } = require("node:module");
const os = require("node:os");
const path = require("node:path");
const { configureTypeAwareCommand } = require("./type-aware-command.js");

const packageVersion = require("./package.json").version;

const isRegularFile = (filePath) => {
  try {
    const stat = fs.lstatSync(filePath);
    return !stat.isSymbolicLink() && stat.isFile();
  } catch {
    return false;
  }
};

const outerNodeModules = (file) => {
  const parts = file.split(path.sep);
  const index = parts.indexOf("node_modules");
  return index === -1 ? null : parts.slice(0, index + 1).join(path.sep);
};

const installTree = (file) => {
  let real;
  try {
    real = fs.realpathSync.native(file);
  } catch {
    return null;
  }
  return outerNodeModules(real);
};

const isAncestorDir = (ancestor, child) => {
  const rel = path.relative(ancestor, child);
  return rel.length > 0 && !rel.startsWith("..") && !path.isAbsolute(rel);
};

const bunStore = (real, name) => {
  const nameParts = name.split("/");
  const nodeModules =
    nameParts.length === 2 ? path.dirname(path.dirname(real)) : path.dirname(real);
  const entry = path.dirname(nodeModules);
  const expectedPrefix = nameParts.length === 2 ? `${nameParts[0]}+${nameParts[1]}@` : `${name}@`;
  const isEntry =
    path.basename(nodeModules) === "node_modules" &&
    real === path.join(nodeModules, ...nameParts) &&
    path.basename(entry).startsWith(expectedPrefix);
  return isEntry ? path.dirname(entry) : null;
};

const pnpmVirtualStore = (real, name) => {
  const nameParts = name.split("/");
  const nodeModules =
    nameParts.length === 2 ? path.dirname(path.dirname(real)) : path.dirname(real);
  if (path.basename(nodeModules) !== "node_modules") return null;
  if (real !== path.join(nodeModules, ...nameParts)) return null;
  const hashDir = path.dirname(nodeModules);
  const versionDir = path.dirname(hashDir);
  const pkgDir = path.dirname(versionDir);
  if (nameParts.length === 2) {
    const scopeDir = path.dirname(pkgDir);
    if (path.basename(pkgDir) !== nameParts[1] || path.basename(scopeDir) !== nameParts[0]) {
      return null;
    }
    const store = path.dirname(scopeDir);
    return store !== path.dirname(store) ? store : null;
  }
  if (path.basename(pkgDir) !== name) return null;
  const parent = path.dirname(pkgDir);
  const store = path.basename(parent) === "@" ? path.dirname(parent) : parent;
  return store !== path.dirname(store) ? store : null;
};

const sharedStore = (packageDir, name) => {
  let real;
  try {
    real = fs.realpathSync.native(packageDir);
  } catch {
    return null;
  }
  return bunStore(real, name) ?? pnpmVirtualStore(real, name);
};

// Accept a companion only when it lives in the same (or workspace-root
// ancestor) `node_modules` tree or the same Bun/pnpm global store as the
// package resolving it. Blocks ambient `NODE_PATH` and `~/.node_modules`.
const isAllowedCompanionOrigin = (baseDir, basePkg, candidateManifestPath, candidatePkg) => {
  const baseTree = installTree(baseDir);
  const candidateTree = installTree(candidateManifestPath);
  if (baseTree !== null && candidateTree !== null) {
    if (candidateTree === baseTree) return true;
    try {
      const realBase = fs.realpathSync.native(baseDir);
      const candidateRoot = path.dirname(candidateTree);
      let realHome = null;
      try {
        realHome = fs.realpathSync.native(os.homedir());
      } catch {}
      if (
        candidateRoot !== path.parse(candidateRoot).root &&
        (realHome === null || candidateRoot !== realHome) &&
        isAncestorDir(candidateRoot, realBase)
      ) {
        return true;
      }
    } catch {}
  }
  const baseStore = sharedStore(baseDir, basePkg);
  if (baseStore !== null) {
    return sharedStore(path.dirname(candidateManifestPath), candidatePkg) === baseStore;
  }
  return false;
};

// Detect Linux libc without loading external npm packages (avoids unlisted
// dependencies and NODE_PATH module execution).
const detectLibcFamily = () => {
  if (process.platform !== "linux") return undefined;
  try {
    if (fs.readFileSync("/usr/bin/ldd", "utf8").includes("musl")) return "musl";
  } catch {}
  try {
    if (process.report && typeof process.report.getReport === "function") {
      const report = process.report.getReport();
      if (report && report.header && report.header.glibcVersionRuntime) return "glibc";
      if (
        report &&
        Array.isArray(report.sharedObjects) &&
        report.sharedObjects.some(
          (entry) =>
            typeof entry === "string" &&
            (entry.includes("libc.musl-") || entry.includes("ld-musl-")),
        )
      ) {
        return "musl";
      }
    }
  } catch {}
  return null;
};

const getSimilarCodePlatformCandidates = (platform, arch, libcFamily) => {
  let primary = null;
  if (platform === "win32") {
    if (arch === "x64") primary = "@fallow-cli/fallow-similar-code-win32-x64-msvc";
    else if (arch === "arm64") primary = "@fallow-cli/fallow-similar-code-win32-arm64-msvc";
  } else if (platform === "darwin") {
    if (arch === "x64" || arch === "arm64") {
      primary = `@fallow-cli/fallow-similar-code-darwin-${arch}`;
    }
  } else if (platform === "linux") {
    const libc = libcFamily === "glibc" ? "gnu" : "musl";
    if (arch === "x64" || arch === "arm64") {
      primary = `@fallow-cli/fallow-similar-code-linux-${arch}-${libc}`;
    }
  }
  if (primary === null) return [];
  return primary.endsWith("-gnu") ? [primary, primary.replace(/-gnu$/, "-musl")] : [primary];
};

const existingCompanion = (manifestPath) => {
  const companion = path.join(path.dirname(manifestPath), "fallow-type-aware.mjs");
  return isRegularFile(companion) ? companion : null;
};

const resolveTypeAwareCompanion = () => {
  try {
    const manifestPath = require.resolve("fallow-type-aware/package.json", {
      paths: [__dirname],
    });
    if (
      !isAllowedCompanionOrigin(
        __dirname,
        "@fallow-cli/fallow-node",
        manifestPath,
        "fallow-type-aware",
      )
    ) {
      return null;
    }
    if (!isRegularFile(manifestPath)) return null;
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    return manifest &&
      typeof manifest === "object" &&
      manifest.name === "fallow-type-aware" &&
      manifest.version === packageVersion
      ? existingCompanion(manifestPath)
      : null;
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

const companionError = (code, message) => {
  const error = new Error(message);
  error.code = code;
  return error;
};

const resolveSimilarCodeCompanion = () => {
  if (similarCodeCompanion !== undefined) return similarCodeCompanion;
  try {
    const manifestPath = require.resolve("fallow-similar-code/package.json", {
      paths: [__dirname],
    });
    if (
      !isAllowedCompanionOrigin(
        __dirname,
        "@fallow-cli/fallow-node",
        manifestPath,
        "fallow-similar-code",
      )
    ) {
      throw companionError(
        "install-tree-mismatch",
        "similar-code companion resolved outside the fallow-node install tree",
      );
    }
    if (!isRegularFile(manifestPath)) {
      throw companionError(
        "manifest-invalid",
        "similar-code companion manifest is not a regular file",
      );
    }
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    if (
      !manifest ||
      typeof manifest !== "object" ||
      manifest.name !== "fallow-similar-code" ||
      manifest.version !== packageVersion
    ) {
      throw companionError(
        "version-mismatch",
        `similar-code companion mismatch, expected fallow-similar-code@${packageVersion} but got ${String(manifest && manifest.name)}@${String(manifest && manifest.version)}`,
      );
    }

    const companionRequire = createRequire(manifestPath);
    const companionDir = path.dirname(manifestPath);
    const libcFamily = detectLibcFamily();
    const candidates = getSimilarCodePlatformCandidates(process.platform, process.arch, libcFamily);
    if (candidates.length === 0) {
      throw companionError(
        "platform-unsupported",
        `unsupported platform for similar-code companion: ${process.platform}-${process.arch}`,
      );
    }

    let resolvedPlatform = null;
    for (const pkg of candidates) {
      let platformManifestPath;
      try {
        platformManifestPath = companionRequire.resolve(`${pkg}/package.json`);
      } catch {
        continue;
      }
      if (
        !isAllowedCompanionOrigin(companionDir, "fallow-similar-code", platformManifestPath, pkg)
      ) {
        continue;
      }
      resolvedPlatform = { pkg, manifestPath: platformManifestPath };
      break;
    }
    if (resolvedPlatform === null) {
      throw companionError(
        "platform-package-missing",
        `similar-code platform package ${candidates[0]} is not installed in the fallow-node tree`,
      );
    }

    const { pkg, manifestPath: platformManifestPath } = resolvedPlatform;
    if (
      manifest.optionalDependencies &&
      manifest.optionalDependencies[pkg] !== undefined &&
      manifest.optionalDependencies[pkg] !== packageVersion
    ) {
      throw companionError(
        "version-mismatch",
        `similar-code companion optionalDependencies version mismatch for ${pkg}`,
      );
    }
    if (!isRegularFile(platformManifestPath)) {
      throw companionError(
        "manifest-invalid",
        `similar-code platform manifest is not a regular file: ${platformManifestPath}`,
      );
    }
    const platformManifest = JSON.parse(fs.readFileSync(platformManifestPath, "utf8"));
    if (
      !platformManifest ||
      typeof platformManifest !== "object" ||
      platformManifest.name !== pkg ||
      platformManifest.version !== packageVersion
    ) {
      throw companionError(
        "package-mismatch",
        `similar-code platform package mismatch, expected ${pkg}@${packageVersion}`,
      );
    }

    const binaryName =
      process.platform === "win32" ? "fallow-similar-code.exe" : "fallow-similar-code";
    const binaryPath = path.join(path.dirname(platformManifestPath), binaryName);
    if (!isRegularFile(binaryPath)) {
      throw companionError(
        "binary-missing",
        `similar-code native binary is not a regular file: ${binaryPath}`,
      );
    }

    const digests = platformManifest.fallowDigests;
    if (!digests || typeof digests !== "object" || digests[binaryName] === undefined) {
      throw companionError(
        "digest-missing",
        `similar-code platform manifest has no SHA-256 digest for ${binaryName}`,
      );
    }
    const rawDigest = digests[binaryName];
    if (typeof rawDigest !== "string" || !/^sha256:[0-9a-f]{64}$/i.test(rawDigest)) {
      throw companionError(
        "digest-invalid",
        `similar-code platform manifest has an invalid SHA-256 digest for ${binaryName}`,
      );
    }
    const expectedDigest = Buffer.from(rawDigest.slice("sha256:".length).toLowerCase(), "hex");
    const actualDigest = crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest();
    if (!crypto.timingSafeEqual(actualDigest, expectedDigest)) {
      throw companionError(
        "digest-mismatch",
        `similar-code binary SHA-256 digest does not match ${pkg} manifest`,
      );
    }

    similarCodeCompanion = { binary: binaryPath };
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
