// Shared launcher for bin/fallow, bin/fallow-lsp, and bin/fallow-mcp.
// Version queries include a `verified:` status line on stdout for integrity checks.

const { spawn } = require("node:child_process");
const { createRequire } = require("node:module");
const path = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const tty = require("node:tty");

const {
  getPlatformPackageCandidates,
  getSimilarCodePlatformPackageCandidates,
  resolveInstalledPlatformPackage,
} = require("./platform-package");
const { ensureVerified } = require("./lazy-verify");
const {
  isPreSigningVersion,
  normalizeDigest,
  verifyBinaryAt,
  verifyDigestAt,
  verifyDigestHex,
} = require("./verify-binary");

const ownPackageVersion = require("../package.json").version;

const SIMILAR_CODE_PROVIDER_ENV = "FALLOW_SIMILAR_CODE_PROVIDER";
// Allow more than Rust's 10-second REPORT_WAIT so `fallow mutation` can write
// its partial report after a first Ctrl+C or SIGTERM before escalation.
const TERMINATE_GRACE_MS = 12_000;
const HARD_EXIT_GRACE_MS = 1_000;
const POSIX_FORWARDED_SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"];

function isRegularFile(filePath) {
  try {
    const stat = fs.lstatSync(filePath);
    return !stat.isSymbolicLink() && stat.isFile();
  } catch {
    return false;
  }
}

function detectLibcFamily() {
  if (process.platform !== "linux") return undefined;
  try {
    return require("detect-libc").familySync();
  } catch {
    // Unknown libc selects the musl package: musl binaries are statically
    // linked and work on both glibc and musl.
    return null;
  }
}

// Root long options that consume the next argument when written without `=`.
const ROOT_VALUE_OPTIONS = new Set([
  "--root",
  "--config",
  "--format",
  "--changed-since",
  "--base",
  "--diff-file",
  "--max-file-size",
  "--baseline",
  "--baseline-mode",
  "--parent-run",
  "--save-baseline",
  "--workspace",
  "--changed-workspaces",
  "--group-by",
  "--group",
  "--sarif-file",
  "--json-file",
  "--output-file",
  "--report-path-prefix",
  "--annotations-path-prefix",
  "--baseline-base",
  "--tolerance",
  "--regression-baseline",
  "--only-analyses",
  "--skip-analyses",
  "--type-aware-project",
  "--type-aware-require",
  "--threads",
]);

// Root short options that consume a value (either attached or as the next argument).
const ROOT_SHORT_VALUE_OPTIONS = new Set(["r", "c", "f", "w", "o"]);

// Root long options that accept an optional non-flag value.
const ROOT_OPTIONAL_VALUE_OPTIONS = new Set(["--save-regression-baseline"]);

function isJsonFormat(value) {
  return typeof value === "string" && value.trim().toLowerCase() === "json";
}

function isVersionQuery(argv, env = process.env) {
  // The root command answers --version, -V, and -v, including after leading
  // root flags or options such as --quiet or --root <dir>. Stop at `--`, help,
  // or a subcommand or positional argument. Suppress the plain-text verified
  // status line when JSON output is requested so stdout stays valid JSON.
  const tail = argv.slice(2);
  let formatValue = env?.FALLOW_FORMAT;
  let foundVersion = false;

  for (let i = 0; i < tail.length; i += 1) {
    const arg = tail[i];
    if (arg === "--version" || arg === "-V" || arg === "-v") {
      foundVersion = true;
      continue;
    }
    if (arg === "--" || arg === "-h" || arg === "--help") {
      if (arg === "-h" || arg === "--help") {
        return false;
      }
      break;
    }
    if (!arg.startsWith("-") || arg === "-") {
      break;
    }
    if (arg.startsWith("--")) {
      if (arg.startsWith("--format=")) {
        formatValue = arg.slice("--format=".length);
        continue;
      }
      if (arg.includes("=")) {
        continue;
      }
      if (arg === "--format") {
        formatValue = tail[i + 1];
        i += 1;
        continue;
      }
      if (ROOT_VALUE_OPTIONS.has(arg)) {
        i += 1;
        continue;
      }
      if (ROOT_OPTIONAL_VALUE_OPTIONS.has(arg)) {
        if (i + 1 < tail.length && !tail[i + 1].startsWith("-")) {
          i += 1;
        }
        continue;
      }
      continue;
    }
    for (let j = 1; j < arg.length; j += 1) {
      const ch = arg[j];
      if (ch === "v" || ch === "V") {
        foundVersion = true;
        continue;
      }
      if (ch === "h") {
        return false;
      }
      if (ch === "f") {
        if (j === arg.length - 1) {
          formatValue = tail[i + 1];
          i += 1;
        } else {
          const rest = arg.slice(j + 1);
          formatValue = rest.startsWith("=") ? rest.slice(1) : rest;
        }
        break;
      }
      if (ROOT_SHORT_VALUE_OPTIONS.has(ch)) {
        if (j === arg.length - 1) {
          i += 1;
        }
        break;
      }
    }
  }
  return foundVersion && !isJsonFormat(formatValue);
}

// Signing status of the resolved CLI version, appended to the `verified:` line.
// Most informative on the `skipped` path: a fleet running with
// FALLOW_SKIP_BINARY_VERIFY can see whether the pinned version is even signable
// (pre-signing versions predate the 2.77.0 epoch and have no signature to
// verify). Best-effort: an unknown/unreadable version yields no annotation.
function describeSigning(version) {
  if (typeof version !== "string" || version.length === 0) {
    return "";
  }
  return isPreSigningVersion(version)
    ? `; fallow ${version} unsigned (predates 2.77.0)`
    : `; fallow ${version} signed`;
}

function describeVerified(result, version) {
  const status = describeVerifiedStatus(result);
  return `${status}${describeSigning(version)}`;
}

function describeVerifiedStatus(result) {
  if (result.skipped) {
    return `verified: skipped (${result.reason})`;
  }
  if (result.ok) {
    if (result.cached) {
      return `verified: yes (cache hit at ${result.sentinelPath})`;
    }
    if (result.sentinelPath) {
      return `verified: yes (sentinel ${result.sentinelPath})`;
    }
    return "verified: yes (sentinel not persisted)";
  }
  return `verified: no (${result.code})`;
}

// Resolve the platform package directory + manifest path, verify manifest
// ownership and version lockstep with this wrapper package, or print an
// actionable error and exit.
function resolvePlatformPaths() {
  const libcFamily = detectLibcFamily();
  const candidates = getPlatformPackageCandidates(process.platform, process.arch, libcFamily);
  if (candidates.length === 0) {
    reportToStderr(`Unsupported platform: ${process.platform}-${process.arch}\n`);
    process.exit(1);
  }
  const resolved = resolveInstalledPlatformPackage(candidates);
  if (resolved === null) {
    reportToStderr(missingPlatformPackageMessage(candidates[0], libcFamily));
    process.exit(1);
  }
  if (!isRegularFile(resolved.manifestPath)) {
    reportToStderr(
      `fallow: platform package manifest at ${resolved.manifestPath} is not a regular file.\n`,
    );
    process.exit(1);
  }
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(resolved.manifestPath, "utf8"));
  } catch (err) {
    reportToStderr(
      `fallow: cannot read platform package manifest at ${resolved.manifestPath}: ${err.message}\n`,
    );
    process.exit(1);
  }
  if (!manifest || typeof manifest !== "object" || manifest.name !== resolved.pkg) {
    reportToStderr(
      `fallow: platform package manifest mismatch at ${resolved.manifestPath}: expected ${resolved.pkg}, got ${String(manifest && manifest.name)}.\n`,
    );
    process.exit(1);
  }
  if (manifest.version !== ownPackageVersion) {
    reportToStderr(
      `fallow: platform package ${resolved.pkg} version ${String(manifest.version)} does not match fallow ${ownPackageVersion}. Reinstall fallow so the wrapper and platform package match.\n`,
    );
    process.exit(1);
  }
  return {
    ...resolved,
    platformPkgDir: path.dirname(resolved.manifestPath),
    resolvedVersion: manifest.version,
  };
}

// npm installs a Linux platform package only for the libc that it detects at
// install time, so a tree installed for another libc, or from macOS or
// Windows without `--libc`, has no matching binary.
function missingPlatformPackageMessage(pkg, libcFamily) {
  const hint = libcFamily
    ? ` This host uses ${libcFamily}. When node_modules was installed on another libc or OS, reinstall with \`npm install --os=linux --cpu=${process.arch} --libc=${libcFamily}\`.`
    : "";
  return `Could not find ${pkg}. Run 'npm install' to install the platform-specific binary.${hint}\n`;
}

function printVerifyError(verifyResult) {
  const where = verifyResult.binary ? ` ${verifyResult.binary}` : "";
  reportToStderr(
    `fallow: binary verification failed${where} (${verifyResult.code}): ${verifyResult.message}\n` +
      `See https://github.com/fallow-rs/fallow/blob/main/SECURITY.md for the trust model. ` +
      `Set FALLOW_SKIP_BINARY_VERIFY=1 only when you deliberately replace the published binary.\n`,
  );
}

// Call only after the child exits. Writes directly to fd 1 so a trailing
// status line flushes synchronously before process.exit(0) and never sets
// O_NONBLOCK on stdout under Bun (issue #3276).
function writeVerifiedLineIfVersionQuery(verifyResult, version) {
  if (!isVersionQuery(process.argv)) return;
  try {
    fs.writeSync(1, `${describeVerified(verifyResult, version)}\n`);
  } catch (err) {
    if (err && err.code === "EPIPE") {
      process.exit(0);
    }
    throw err;
  }
}

// Exit code for a child failure. A signal death has status === null; map it to
// the shell convention 128 + signal number so CI gates see a crash, never a
// success.
function exitCodeForChildFailure(e) {
  if (e.status !== null) return e.status;
  const signalNumber = os.constants.signals[e.signal];
  return signalNumber ? 128 + signalNumber : 1;
}

// True when `candidatePath` resides in the same `node_modules` tree as
// `basePath`, or in a workspace-root ancestor `node_modules` above `basePath`
// (excluding the filesystem root and home directory). Rejects ambient
// `NODE_PATH` and `~/.node_modules` entries outside the install ancestry.
function isSameOrAncestorInstallTree(basePath, candidatePath) {
  const baseTree = installTree(basePath);
  const candidateTree = installTree(candidatePath);
  if (baseTree === null || candidateTree === null) return false;
  if (candidateTree === baseTree) return true;
  let realBase;
  try {
    realBase = fs.realpathSync.native(basePath);
  } catch {
    return false;
  }
  const candidateRoot = path.dirname(candidateTree);
  if (candidateRoot === path.parse(candidateRoot).root) return false;
  let realHome = null;
  try {
    realHome = fs.realpathSync.native(os.homedir());
  } catch {}
  if (realHome !== null && candidateRoot === realHome) return false;
  return isAncestorDir(candidateRoot, realBase);
}

// `fallow` does not depend on its companions (`fallow-type-aware`,
// `fallow-similar-code`): a project installs one at the same version when it
// uses it. Both the launcher-local and project-root lookups require the
// resolved package to live inside the same (or workspace-root ancestor)
// node_modules tree as the running `fallow` package so ambient `NODE_PATH` or
// `~/.node_modules` entries cannot supply an unrelated companion. Bun with
// `globalStore` and pnpm with `enableGlobalVirtualStore` put each package in
// its own store directory, so `sharedStoreCompanion` handles those layouts
// after verifying the shared store identity. Only an exact version and name
// match is accepted.
function resolveCompanionManifest(
  packageName,
  fallowVersion,
  {
    resolvePackage = require.resolve,
    readFile = fs.readFileSync,
    projectRoot = process.cwd(),
    launcherDir = __dirname,
    startedPath = process.argv[1],
    nodePath = process.env.NODE_PATH,
  } = {},
) {
  const local = matchingManifest(packageName, fallowVersion, resolvePackage, readFile, {
    paths: [launcherDir],
  });
  if (local !== undefined && isSameOrAncestorInstallTree(launcherDir, local)) {
    return local;
  }
  const project = matchingManifest(packageName, fallowVersion, resolvePackage, readFile, {
    paths: [projectRoot],
  });
  if (project !== undefined && isSameOrAncestorInstallTree(launcherDir, project)) {
    return project;
  }
  return sharedStoreCompanion(packageName, fallowVersion, {
    readFile,
    launcherDir,
    startedPath,
    nodePath,
  });
}

// With Bun (`linker = "isolated"` and `globalStore = true`) or pnpm
// (`enableGlobalVirtualStore: true`), the package manager links `fallow` and
// its companion from the project node_modules to separate directories of one
// shared store, so their real paths have no common node_modules (issues #7410,
// #7363). The store also serves other projects. Thus this lookup uses the
// node_modules tree of the path that started this process, before store links
// are resolved, or the `node_modules` tree named by a pnpm `.bin` shim in
// `NODE_PATH` (pnpm 12), and never the working directory. The companion must
// also be in the same store as the running `fallow`.
function sharedStoreCompanion(
  packageName,
  fallowVersion,
  { readFile, launcherDir, startedPath, nodePath },
) {
  let realFallow;
  try {
    realFallow = fs.realpathSync.native(path.dirname(launcherDir));
  } catch {
    return undefined;
  }
  const pnpmStore = pnpmVirtualStore(realFallow, "fallow");
  const store = bunStore(realFallow, "fallow") ?? pnpmStore;
  if (store === null) return undefined;

  const candidates = [];
  const startedTree = typeof startedPath === "string" ? startedNodeModules(startedPath) : null;
  if (startedTree !== null) candidates.push(startedTree);
  if (pnpmStore !== null) {
    for (const tree of pnpmShimNodeModules(nodePath, realFallow)) {
      if (!candidates.includes(tree)) candidates.push(tree);
    }
  }

  for (const tree of candidates) {
    const inTree = (request) => path.join(tree, request);
    const linked = matchingManifest(packageName, fallowVersion, inTree, readFile, undefined);
    if (linked === undefined) continue;
    if (store === sharedStore(path.dirname(linked), packageName)) {
      return fs.realpathSync.native(linked);
    }
  }
  return undefined;
}

// Extract the project `node_modules` directories from the `NODE_PATH` that a
// pnpm `.bin` shim exports. With pnpm 12 and `enableGlobalVirtualStore`, the
// shim starts `<store>/links/@/fallow/.../bin/fallow` directly, so `argv[1]`
// loses the project path, while `NODE_PATH` prepends
// `<invoked>/node_modules/.bin/<..s>/.pnpm/node_modules` (or the resolved
// `<root>/node_modules/.pnpm/node_modules` on Windows). Stop after the first
// `.pnpm/node_modules` entry so an inherited `NODE_PATH` from an outer project
// tool cannot supply a companion to a global `fallow`. Only a tree that links
// `fallow` to the running package is accepted.
function pnpmShimNodeModules(nodePath, realFallow) {
  if (typeof nodePath !== "string" || nodePath.length === 0) return [];
  const trees = [];
  const add = (tree) => {
    if (tree !== null && !trees.includes(tree)) trees.push(tree);
  };
  for (const rawEntry of nodePath.split(path.delimiter)) {
    if (!rawEntry || !path.isAbsolute(rawEntry)) continue;
    const resolved = path.resolve(rawEntry);
    const rootTree = pnpmHiddenNodeModulesParent(resolved);
    if (rootTree === null) continue;
    const binTree = binPrefixNodeModules(rawEntry);
    if (binTree !== null && linksToPackage(binTree, "fallow", realFallow)) {
      add(binTree);
      if (rootTree !== binTree && isAncestorDir(path.dirname(rootTree), binTree)) {
        add(rootTree);
      }
    } else if (linksToPackage(rootTree, "fallow", realFallow)) {
      add(rootTree);
    }
    break;
  }
  return trees;
}

function pnpmHiddenNodeModulesParent(resolved) {
  if (path.basename(resolved) !== "node_modules") return null;
  const pnpmDir = path.dirname(resolved);
  if (path.basename(pnpmDir) !== ".pnpm") return null;
  const parent = path.dirname(pnpmDir);
  return path.basename(parent) === "node_modules" ? parent : null;
}

function binPrefixNodeModules(rawEntry) {
  const parts = rawEntry.split(/[\\/]/u);
  for (let i = 1; i + 1 < parts.length; i += 1) {
    if (parts[i - 1] === "node_modules" && parts[i] === ".bin" && parts[i + 1] === "..") {
      return path.resolve(parts.slice(0, i).join(path.sep));
    }
  }
  return null;
}

function linksToPackage(tree, name, realTarget) {
  try {
    return fs.realpathSync.native(path.join(tree, name)) === realTarget;
  } catch {
    return false;
  }
}

function isAncestorDir(ancestor, child) {
  const rel = path.relative(ancestor, child);
  return rel.length > 0 && !rel.startsWith("..") && !path.isAbsolute(rel);
}

// The outermost node_modules directory of the started path. The command of a
// global install is a link outside node_modules, so its links are followed one
// at a time until a path has a node_modules directory.
function startedNodeModules(startedPath) {
  let file = path.resolve(startedPath);
  for (let links = 0; links < 16; links += 1) {
    const tree = outerNodeModules(file);
    if (tree !== null) return tree;
    try {
      const target = fs.readlinkSync(file);
      file = path.resolve(fs.realpathSync.native(path.dirname(file)), target);
    } catch {
      return null;
    }
  }
  return null;
}

// The shared store directory of a package installed by Bun `globalStore` or
// pnpm `enableGlobalVirtualStore`, or null for a package in another layout.
function sharedStore(packageDir, name) {
  let real;
  try {
    real = fs.realpathSync.native(packageDir);
  } catch {
    return null;
  }
  return bunStore(real, name) ?? pnpmVirtualStore(real, name);
}

// Bun global store:
// - unscoped: `<store>/<name>@<version>-<hash>/node_modules/<name>`
// - scoped:   `<store>/@scope+<pkg>@<version>-<hash>/node_modules/@scope/<pkg>`
function bunStore(real, name) {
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
}

// pnpm global virtual store:
// - v11/v12 unscoped: `<store>/@/<name>/<version>/<hash>/node_modules/<name>`
// - v10 unscoped: `<store>/<name>/<version>/<hash>/node_modules/<name>`
// - scoped: `<store>/@scope/<pkg>/<version>/<hash>/node_modules/@scope/<pkg>`
function pnpmVirtualStore(real, name) {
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
}

function matchingManifest(packageName, fallowVersion, resolvePackage, readFile, options) {
  try {
    const manifestPath = resolvePackage(`${packageName}/package.json`, options);
    if (!isRegularFile(manifestPath)) return undefined;
    const manifest = JSON.parse(readFile(manifestPath, "utf8"));
    return manifest &&
      typeof manifest === "object" &&
      manifest.name === packageName &&
      manifest.version === fallowVersion
      ? manifestPath
      : undefined;
  } catch {
    return undefined;
  }
}

// The outermost node_modules directory of a real path, or null outside one.
function installTree(file) {
  let real;
  try {
    real = fs.realpathSync.native(file);
  } catch {
    return null;
  }
  return outerNodeModules(real);
}

function outerNodeModules(file) {
  const parts = file.split(path.sep);
  const index = parts.indexOf("node_modules");
  return index === -1 ? null : parts.slice(0, index + 1).join(path.sep);
}

function resolveTypeAwareCompanion(
  fallowVersion,
  resolvePackage = require.resolve,
  readFile = fs.readFileSync,
  projectRoot = process.cwd(),
  launcherDir = __dirname,
  startedPath = process.argv[1],
  nodePath = process.env.NODE_PATH,
) {
  const manifestPath = resolveCompanionManifest("fallow-type-aware", fallowVersion, {
    resolvePackage,
    readFile,
    projectRoot,
    launcherDir,
    startedPath,
    nodePath,
  });
  if (manifestPath === undefined) return undefined;
  const companion = path.join(path.dirname(manifestPath), "fallow-type-aware.mjs");
  return isRegularFile(companion) ? companion : undefined;
}

function sameInstallOrigin(companionManifestPath, platformManifestPath, platformPkg) {
  if (isSameOrAncestorInstallTree(companionManifestPath, platformManifestPath)) {
    return true;
  }
  const companionStore = sharedStore(path.dirname(companionManifestPath), "fallow-similar-code");
  if (companionStore === null) return false;
  return sharedStore(path.dirname(platformManifestPath), platformPkg) === companionStore;
}

// Resolve and verify the native similar-code binary directly from the
// companion package's manifest and platform sub-package without executing any
// JavaScript from `fallow-similar-code`. The Rust host re-verifies the
// detached signatures before spawning the binary.
function resolveSimilarCodeProvider(fallowVersion, options = {}) {
  const {
    report = reportToStderr,
    readFile = fs.readFileSync,
    platform = process.platform,
    arch = process.arch,
    libcFamily = platform === "linux" ? detectLibcFamily() : undefined,
    platformPackages,
    verifyBinary = verifyBinaryAt,
  } = options;
  const manifestPath = resolveCompanionManifest("fallow-similar-code", fallowVersion, options);
  if (manifestPath === undefined) return undefined;
  try {
    const companionManifest = JSON.parse(readFile(manifestPath, "utf8"));
    const candidates =
      platformPackages ?? getSimilarCodePlatformPackageCandidates(platform, arch, libcFamily);
    if (candidates.length === 0) {
      report(
        `fallow: the similar-code companion failed verification: unsupported platform ${platform}-${arch}\n`,
      );
      return undefined;
    }

    const companionRequire = createRequire(manifestPath);
    let resolvedPlatform = null;
    for (const pkg of candidates) {
      let platformManifestPath;
      try {
        platformManifestPath = companionRequire.resolve(`${pkg}/package.json`);
      } catch {
        continue;
      }
      if (!sameInstallOrigin(manifestPath, platformManifestPath, pkg)) {
        continue;
      }
      resolvedPlatform = { pkg, manifestPath: platformManifestPath };
      break;
    }
    if (resolvedPlatform === null) {
      report(
        `fallow: the similar-code companion failed verification: platform package ${candidates[0]} is not installed\n`,
      );
      return undefined;
    }

    const { pkg, manifestPath: platformManifestPath } = resolvedPlatform;
    if (
      companionManifest.optionalDependencies &&
      companionManifest.optionalDependencies[pkg] !== undefined &&
      companionManifest.optionalDependencies[pkg] !== fallowVersion
    ) {
      report(
        `fallow: the similar-code companion failed verification: optionalDependencies version mismatch for ${pkg}\n`,
      );
      return undefined;
    }
    if (!isRegularFile(platformManifestPath)) {
      report(
        `fallow: the similar-code companion failed verification: platform manifest is not a regular file\n`,
      );
      return undefined;
    }
    const platformManifest = JSON.parse(readFile(platformManifestPath, "utf8"));
    if (
      !platformManifest ||
      typeof platformManifest !== "object" ||
      platformManifest.name !== pkg ||
      platformManifest.version !== fallowVersion
    ) {
      report(
        `fallow: the similar-code companion failed verification: platform package ownership or version mismatch for ${pkg}\n`,
      );
      return undefined;
    }

    const binaryName = platform === "win32" ? "fallow-similar-code.exe" : "fallow-similar-code";
    const binaryPath = path.join(path.dirname(platformManifestPath), binaryName);
    if (!isRegularFile(binaryPath)) {
      report(
        `fallow: the similar-code companion failed verification: native binary is not a regular file\n`,
      );
      return undefined;
    }

    const rawDigest =
      platformManifest.fallowDigests && typeof platformManifest.fallowDigests === "object"
        ? platformManifest.fallowDigests[binaryName]
        : undefined;
    const expectedDigest = normalizeDigest(rawDigest);
    if (!expectedDigest) {
      report(
        `fallow: the similar-code companion failed verification: missing or invalid SHA-256 digest for ${binaryName}\n`,
      );
      return undefined;
    }

    const sigResult = verifyBinary(binaryPath, fallowVersion);
    if (!sigResult || !sigResult.ok) {
      report(
        `fallow: the similar-code companion failed verification: ${sigResult ? sigResult.message : "verification failed"}\n`,
      );
      return undefined;
    }
    const digestResult =
      typeof sigResult.sha256 === "string" && sigResult.sha256.length === 64
        ? verifyDigestHex(sigResult.sha256, expectedDigest, binaryPath)
        : verifyDigestAt(binaryPath, expectedDigest);
    if (!digestResult.ok) {
      report(`fallow: the similar-code companion failed verification: ${digestResult.message}\n`);
      return undefined;
    }
    return binaryPath;
  } catch (error) {
    report(`fallow: the similar-code companion failed verification: ${error.message}\n`);
  }
  return undefined;
}

// Write to fd 2 directly: under Bun, `process.stderr` makes the pipes that the
// child inherits non-blocking (issue #3276). A failed write is ignored.
function reportToStderr(message) {
  try {
    fs.writeSync(2, message);
  } catch {
    // Best effort.
  }
}

// Only these commands start the similar-code provider, so other runs skip the
// lookup and its digest check.
function usesSimilarCode(args) {
  return args.includes("similar-code") || args.includes("mcp-server");
}

// The first `node.exe` on a Windows PATH that is not Bun. `bunx --bun` runs
// this launcher under Bun and puts its `node` in a `bun-node-*` folder, but
// the type-aware companion needs Node.js (issue #6343). A relative folder and
// a folder in `node_modules` are skipped, so a project cannot supply the
// interpreter.
function windowsNodeOnPath(pathValue, realpath = fs.realpathSync) {
  for (const rawDir of (pathValue ?? "").split(path.win32.delimiter)) {
    const dir = rawDir.trim().replace(/^"(.*)"$/, "$1");
    if (!path.win32.isAbsolute(dir) || dir.toLowerCase().split(/[\\/]/u).includes("node_modules")) {
      continue;
    }
    if (path.win32.basename(dir).toLowerCase().startsWith("bun-node-")) continue;
    const candidate = path.win32.join(dir, "node.exe");
    let target;
    try {
      target = realpath(candidate);
    } catch {
      continue;
    }
    if (path.win32.basename(target).toLowerCase() === "bun.exe") continue;
    return candidate;
  }
  return undefined;
}

function typeAwareCommand(
  companion,
  {
    platform = process.platform,
    execPath = process.execPath,
    bunVersion = process.versions.bun,
    pathValue = process.env.PATH,
    realpath = fs.realpathSync,
  } = {},
) {
  if (platform !== "win32") return { binary: companion, script: undefined };
  const node = bunVersion === undefined ? undefined : windowsNodeOnPath(pathValue, realpath);
  return { binary: node ?? execPath, script: companion };
}

function childEnvironment(
  resolvedVersion,
  resolveCompanion = resolveTypeAwareCompanion,
  commandOptions,
  { args = [], resolveProvider = resolveSimilarCodeProvider } = {},
) {
  let environment = process.env;
  if (!process.env.FALLOW_TYPE_AWARE_BIN) {
    const companion = resolveCompanion(resolvedVersion);
    if (companion !== undefined) {
      environment = typeAwareEnvironment(environment, typeAwareCommand(companion, commandOptions));
    }
  }
  if (!process.env[SIMILAR_CODE_PROVIDER_ENV] && usesSimilarCode(args)) {
    const provider = resolveProvider(resolvedVersion);
    if (provider !== undefined) {
      environment = { ...environment, [SIMILAR_CODE_PROVIDER_ENV]: provider };
    }
  }
  return environment;
}

function typeAwareEnvironment(base, command) {
  const environment = {
    ...base,
    FALLOW_TYPE_AWARE_BIN: command.binary,
    // Marks the wiring as launcher-provided node_modules resolution so
    // `type-aware status` does not report it as a user-set override.
    FALLOW_TYPE_AWARE_BIN_SOURCE: "npm-wrapper",
  };
  if (command.script) {
    environment.FALLOW_TYPE_AWARE_SCRIPT = command.script;
  } else {
    delete environment.FALLOW_TYPE_AWARE_SCRIPT;
  }
  return environment;
}

// Swallow EPIPE on stdout. When fallow's output is piped into a reader that
// closes early (e.g. `fallow --version | head`), the trailing `verified:`
// status line would otherwise surface as an unhandled EPIPE 'error' event and
// dump a Node stack trace. EPIPE arrives as an async 'error' event on the
// stdout stream, not as a throw, so a try/catch around the write cannot catch
// it. The child binary's primary output is already written via inherited
// stdio; the status line is best-effort, so exit cleanly once the reader is
// gone. Scoped to stdout so a genuine error write to stderr still sets exit 1.
function guardBrokenStdout() {
  process.stdout.on("error", (err) => {
    if (err && err.code === "EPIPE") {
      process.exit(0);
    }
    throw err;
  });
}

// Run the resolved platform binary. `options.prependArgs` (default none) is a
// list of leading arguments inserted before the process argv, used by the
// `fallow-lsp` / `fallow-mcp` launcher shims to spawn the multicall binary as
// `fallow lsp-server` / `fallow mcp-server`. Because the platform packages ship
// a single `fallow` binary, those shims pass `binaryBaseName = "fallow"` and
// the subcommand via `prependArgs`; signal, exit-code, and version-line
// handling stay identical to a bare `fallow` invocation.
function runBinary(binaryBaseName, options = {}) {
  const prependArgs = Array.isArray(options.prependArgs) ? options.prependArgs : [];
  // Do not access `process.stdout` or `process.stderr` before the child exits:
  // under Bun that sets O_NONBLOCK on the inherited pipes (issue #3276).
  const { pkg, manifestPath, platformPkgDir, resolvedVersion } = resolvePlatformPaths();

  const binaryName = process.platform === "win32" ? `${binaryBaseName}.exe` : binaryBaseName;
  const binaryPath = path.join(platformPkgDir, binaryName);
  if (!isRegularFile(binaryPath)) {
    reportToStderr(`Binary not found or not a regular file at ${binaryPath}\n`);
    process.exit(1);
  }

  const verifyResult = ensureVerified({ platformPkgDir, packageName: pkg, manifestPath });
  if (!verifyResult.ok) {
    printVerifyError(verifyResult);
    process.exit(1);
  }

  const childArgs = [...prependArgs, ...process.argv.slice(2)];
  const child = spawn(binaryPath, childArgs, {
    stdio: "inherit",
    env: childEnvironment(resolvedVersion, undefined, undefined, { args: childArgs }),
  });

  let settled = false;
  let forwardedSignal = null;
  let forceTimer = null;
  let hardExitTimer = null;
  const signalHandlers = new Map();

  const cleanup = () => {
    if (forceTimer) {
      clearTimeout(forceTimer);
      forceTimer = null;
    }
    if (hardExitTimer) {
      clearTimeout(hardExitTimer);
      hardExitTimer = null;
    }
    for (const [sig, handler] of signalHandlers) {
      process.removeListener(sig, handler);
    }
    signalHandlers.clear();
  };

  if (process.platform === "win32") {
    // Windows console Ctrl+C is delivered directly to the child process group.
    // Keep the wrapper alive until the child exits cleanly.
    const ignoreSigint = () => {};
    signalHandlers.set("SIGINT", ignoreSigint);
    process.on("SIGINT", ignoreSigint);

    const forwardSigterm = () => {
      if (
        settled ||
        forwardedSignal !== null ||
        child.exitCode !== null ||
        child.signalCode !== null
      ) {
        return;
      }
      forwardedSignal = "SIGTERM";
      try {
        child.kill();
      } catch {}
    };
    signalHandlers.set("SIGTERM", forwardSigterm);
    process.on("SIGTERM", forwardSigterm);
  } else {
    // On an interactive TTY, Ctrl+C delivers SIGINT to the whole foreground
    // process group, including the child binary. Forwarding the first SIGINT
    // would send a duplicate signal and abort `fallow mutation` before it
    // writes its partial report.
    const interactiveTty = Boolean(tty.isatty(0));
    let ttySigintCount = 0;
    for (const sig of POSIX_FORWARDED_SIGNALS) {
      const handler = () => {
        if (settled || child.exitCode !== null || child.signalCode !== null) return;
        if (forwardedSignal === null) {
          forwardedSignal = sig;
        }
        let deliverToChild = true;
        if (sig === "SIGINT" && interactiveTty) {
          ttySigintCount += 1;
          deliverToChild = ttySigintCount > 1;
        }
        if (deliverToChild) {
          try {
            child.kill(sig);
          } catch {}
        }
        if (!forceTimer) {
          forceTimer = setTimeout(() => {
            if (settled || child.exitCode !== null || child.signalCode !== null) return;
            try {
              child.kill("SIGKILL");
            } catch {}
            hardExitTimer = setTimeout(() => {
              if (settled) return;
              settled = true;
              cleanup();
              child.unref();
              const signalNumber = os.constants.signals[forwardedSignal];
              process.exit(signalNumber ? 128 + signalNumber : 1);
            }, HARD_EXIT_GRACE_MS);
            hardExitTimer.unref();
          }, TERMINATE_GRACE_MS);
          forceTimer.unref();
        }
      };
      signalHandlers.set(sig, handler);
      process.on(sig, handler);
    }
  }

  child.on("error", (err) => {
    if (settled) return;
    settled = true;
    cleanup();
    reportToStderr(`fallow: failed to start binary ${binaryPath}: ${err.message}\n`);
    process.exit(1);
  });

  child.on("exit", (code, signal) => {
    if (settled) return;
    settled = true;
    cleanup();
    if (code !== null) {
      if (code === 0 && forwardedSignal === null) {
        writeVerifiedLineIfVersionQuery(verifyResult, resolvedVersion);
      }
      process.exit(code);
    }
    if (forwardedSignal !== null) {
      const signalNumber = os.constants.signals[forwardedSignal];
      process.exit(signalNumber ? 128 + signalNumber : 1);
    }
    if (signal !== null) {
      reportToStderr(`fallow binary terminated by signal ${signal}\n`);
      process.exit(exitCodeForChildFailure({ status: null, signal }));
    }
    process.exit(1);
  });
}

module.exports = {
  runBinary,
  describeVerified, // test-only
  isVersionQuery, // test-only
  guardBrokenStdout, // test-only
  exitCodeForChildFailure, // test-only
  missingPlatformPackageMessage, // test-only
  resolveTypeAwareCompanion, // test-only
  resolveSimilarCodeProvider, // test-only
  childEnvironment, // test-only
  typeAwareCommand, // test-only
};
