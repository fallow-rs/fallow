"use strict";

const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn, spawnSync } = require("node:child_process");
const { once } = require("node:events");
const { getPlatformPackage, isPlatformPackage } = require("./platform-package");
const { MLDSA_UNSUPPORTED_WARNING, verifyBinary } = require("./verify-binary");
const ownManifest = require("../package.json");

const SETUP_PROCESS_TIMEOUT_MS = 55 * 60 * 1000;
const SETUP_TERMINATE_GRACE_MS = 1000;
const SETUP_HARD_EXIT_GRACE_MS = 1000;
const SETUP_TIMEOUT_EXIT_CODE = 124;
const SETUP_TIMEOUT_MESSAGE =
  "local model setup timed out; check DNS, proxy, and network connectivity before retrying";
const SIGNAL_EXIT_CODES = [
  ["SIGINT", 130],
  ["SIGTERM", 143],
];

const detectLibc = () => {
  try {
    return require("detect-libc").familySync();
  } catch {
    return null;
  }
};

const isInstalled = (packageName, resolve) => {
  try {
    resolve(`${packageName}/package.json`);
    return true;
  } catch {
    return false;
  }
};

// npm installs a Linux platform package only for the libc that it detects at
// install time. The musl binaries are statically linked and also run on glibc,
// so a glibc host accepts an installed musl package. A glibc binary does not
// run on musl, so there is no fallback in that direction. An unknown libc
// selects musl.
const resolvePlatformPackage = ({
  platform = process.platform,
  arch = process.arch,
  libc = platform === "linux" ? detectLibc() : undefined,
  resolve = require.resolve,
} = {}) => {
  const primary = getPlatformPackage(platform, arch, libc);
  if (!primary?.endsWith("-gnu") || isInstalled(primary, resolve)) return primary;
  const musl = primary.replace(/-gnu$/, "-musl");
  return isInstalled(musl, resolve) ? musl : primary;
};

const resolveBinaryArtifact = (
  packageName,
  resolve = require.resolve,
  readFile = fs.readFileSync,
  stat = fs.lstatSync,
  platform = process.platform,
) => {
  if (!isPlatformPackage(packageName)) {
    throw new Error(`unsupported similar-code platform package: ${String(packageName)}`);
  }
  const manifestPath = resolve(`${packageName}/package.json`);
  const manifestMetadata = stat(manifestPath);
  if (!manifestMetadata.isFile() || manifestMetadata.isSymbolicLink()) {
    throw new Error(`platform manifest is not a regular file: ${manifestPath}`);
  }
  const manifest = JSON.parse(readFile(manifestPath, "utf8"));
  if (manifest.name !== packageName) {
    throw new Error(
      `platform package ownership mismatch, expected ${packageName} but manifest declares ${String(manifest.name)}`,
    );
  }
  if (manifest.version !== ownManifest.version) {
    throw new Error(
      `version mismatch: fallow-similar-code ${ownManifest.version} requires ${packageName} ${ownManifest.version}, found ${manifest.version}`,
    );
  }
  const binaryName = platform === "win32" ? "fallow-similar-code.exe" : "fallow-similar-code";
  const binaryPath = path.join(path.dirname(manifestPath), binaryName);
  const metadata = stat(binaryPath);
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    throw new Error(`native sidecar is not a regular file: ${binaryPath}`);
  }
  return Object.freeze({
    packageName,
    packageVersion: manifest.version,
    manifestPath,
    binaryName,
    binaryPath,
  });
};

const setupTimeoutFor = (args) => (args[0] === "setup" ? SETUP_PROCESS_TIMEOUT_MS : null);

const spawnNative = (binaryPath, args, spawnProcess = spawnSync) => {
  const options = { env: process.env, stdio: "inherit" };
  const result = spawnProcess(binaryPath, args, options);
  if (result.error) {
    throw result.error;
  }
  return result;
};

const superviseSetup = async (
  binaryPath,
  args,
  {
    spawnProcess = spawn,
    timeoutMs = SETUP_PROCESS_TIMEOUT_MS,
    terminateGraceMs = SETUP_TERMINATE_GRACE_MS,
    hardExitGraceMs = SETUP_HARD_EXIT_GRACE_MS,
  } = {},
) => {
  const child = spawnProcess(binaryPath, args, {
    env: process.env,
    stdio: "inherit",
  });
  let forceTimer;
  let hardExitTimer;
  let forwardedExit;
  let timedOut = false;
  let resolveHardExit;
  const hardExit = new Promise((resolve) => {
    resolveHardExit = resolve;
  });

  const terminate = (signal, status) => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    child.kill(signal);
    if (forceTimer) return;
    forceTimer = setTimeout(() => {
      if (child.exitCode !== null || child.signalCode !== null) return;
      child.kill("SIGKILL");
      hardExitTimer = setTimeout(() => {
        child.unref();
        resolveHardExit([status, null]);
      }, hardExitGraceMs);
    }, terminateGraceMs);
  };

  const signalHandlers = new Map();
  for (const [signal, status] of SIGNAL_EXIT_CODES) {
    const handler = () => {
      if (child.exitCode !== null || child.signalCode !== null) return;
      forwardedExit ??= { signal, status, timedOut: false };
      terminate(signal, forwardedExit.status);
    };
    signalHandlers.set(signal, handler);
    process.on(signal, handler);
  }

  const timeout = setTimeout(() => {
    if (child.exitCode !== null || child.signalCode !== null) return;
    timedOut = true;
    terminate("SIGTERM", SETUP_TIMEOUT_EXIT_CODE);
  }, timeoutMs);

  try {
    const [status, signal] = await Promise.race([once(child, "exit"), hardExit]);
    if (timedOut) {
      return { status: SETUP_TIMEOUT_EXIT_CODE, signal: null, timedOut: true };
    }
    return forwardedExit ?? { status: status ?? 1, signal, timedOut: false };
  } finally {
    clearTimeout(timeout);
    if (forceTimer) clearTimeout(forceTimer);
    if (hardExitTimer) clearTimeout(hardExitTimer);
    for (const [signal, handler] of signalHandlers) process.removeListener(signal, handler);
  }
};

const run = async (args) => {
  try {
    const packageName = resolvePlatformPackage();
    const artifact = resolveBinaryArtifact(packageName);
    const verification = verifyBinary(artifact);
    if (!verification.ok) {
      throw new Error(`binary verification failed: ${verification.message}`);
    }
    if (verification.mldsa65 === "unsupported") {
      process.stderr.write(`fallow-similar-code: ${MLDSA_UNSUPPORTED_WARNING}\n`);
    }
    const result =
      setupTimeoutFor(args) === null
        ? spawnNative(artifact.binaryPath, args)
        : await superviseSetup(artifact.binaryPath, args);
    if (result.timedOut) {
      throw new Error(SETUP_TIMEOUT_MESSAGE);
    }
    if (result.signal) {
      process.stderr.write(`fallow-similar-code terminated by signal ${result.signal}\n`);
      const signalNumber = os.constants.signals[result.signal];
      process.exit(result.status ?? (signalNumber ? 128 + signalNumber : 1));
    }
    process.exit(result.status ?? 1);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    process.stderr.write(`fallow-similar-code: ${message}\n`);
    process.exit(1);
  }
};

module.exports = {
  SETUP_PROCESS_TIMEOUT_MS,
  SETUP_TIMEOUT_EXIT_CODE,
  SETUP_TIMEOUT_MESSAGE,
  resolveBinaryArtifact,
  resolvePlatformPackage,
  run,
  setupTimeoutFor,
  spawnNative,
  superviseSetup,
};
