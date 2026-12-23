// Shared launcher for bin/fallow, bin/fallow-lsp, and bin/fallow-mcp.
// Version queries include a `verified:` status line on stdout for integrity checks.

const { execFileSync } = require("node:child_process");
const path = require("node:path");
const fs = require("node:fs");
const os = require("node:os");

const {
  getPlatformPackageCandidates,
  resolveInstalledPlatformPackage,
} = require("./platform-package");
const { ensureVerified } = require("./lazy-verify");
const { isPreSigningVersion } = require("./verify-binary");

const SIMILAR_CODE_PROVIDER_ENV = "FALLOW_SIMILAR_CODE_PROVIDER";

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

// Resolve the platform package directory + manifest path, or print an
// actionable error and exit. Keeps `runBinary` a flat top-level sequence.
function resolvePlatformPaths() {
  const libcFamily = detectLibcFamily();
  const candidates = getPlatformPackageCandidates(process.platform, process.arch, libcFamily);
  if (candidates.length === 0) {
    process.stderr.write(`Unsupported platform: ${process.platform}-${process.arch}\n`);
    process.exit(1);
  }
  const resolved = resolveInstalledPlatformPackage(candidates);
  if (resolved === null) {
    process.stderr.write(missingPlatformPackageMessage(candidates[0], libcFamily));
    process.exit(1);
  }
  return { ...resolved, platformPkgDir: path.dirname(resolved.manifestPath) };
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
  process.stderr.write(
    `fallow: binary verification failed${where} (${verifyResult.code}): ${verifyResult.message}\n` +
      `See https://github.com/fallow-rs/fallow/blob/main/SECURITY.md for the trust model. ` +
      `Set FALLOW_SKIP_BINARY_VERIFY=1 only when you deliberately replace the published binary.\n`,
  );
}

// Call only after the child exits. Bun sets O_NONBLOCK on fd 1 when a script
// first reads `process.stdout`. The child inherits that open file description,
// so a large write from the binary fails with EAGAIN and the output is cut
// short (issue #3276).
function writeVerifiedLineIfVersionQuery(verifyResult, version) {
  if (isVersionQuery(process.argv)) {
    guardBrokenStdout();
    process.stdout.write(`${describeVerified(verifyResult, version)}\n`);
  }
}

// Exit code for a child failure caught from execFileSync. A signal death has
// status === null; map it to the shell convention 128 + signal number so CI
// gates see a crash, never a success.
function exitCodeForChildFailure(e) {
  if (e.status !== null) return e.status;
  const signalNumber = os.constants.signals[e.signal];
  return signalNumber ? 128 + signalNumber : 1;
}

// Read the resolved CLI version from the platform package manifest (its version
// is released in lockstep with the CLI). Best-effort: never throws, so a
// missing/garbled manifest just omits the signing annotation on --version.
function readResolvedVersion(manifestPath) {
  try {
    const version = JSON.parse(fs.readFileSync(manifestPath, "utf8")).version;
    return typeof version === "string" ? version : undefined;
  } catch {
    return undefined;
  }
}

// `fallow` does not depend on its companions (`fallow-type-aware`,
// `fallow-similar-code`): a project installs one at the same version when it
// uses it. npm and Yarn hoist it next to `fallow`. pnpm links it only into the
// project node_modules, so a second lookup starts at the project root. That
// lookup accepts a companion only when it is in the same node_modules tree as
// the running `fallow` package. The first lookup also reads the directories in
// `NODE_PATH`, and `pnpm exec` can put those of the project there. Bun with
// `globalStore` and pnpm with a global virtual store put each package in its own
// store directory, so `bunStoreCompanion` and `pnpmStoreCompanion` do the last
// lookups. Only an exact version match is accepted.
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
  const local = matchingManifest(packageName, fallowVersion, resolvePackage, readFile, undefined);
  if (local !== undefined) return local;
  const project = matchingManifest(packageName, fallowVersion, resolvePackage, readFile, {
    paths: [projectRoot],
  });
  const tree = installTree(launcherDir);
  if (project !== undefined && tree !== null && tree === installTree(project)) return project;
  return (
    bunStoreCompanion(packageName, fallowVersion, { readFile, launcherDir, startedPath }) ??
    pnpmStoreCompanion(packageName, fallowVersion, { readFile, launcherDir, nodePath })
  );
}

// With `linker = "isolated"` and `globalStore = true`, Bun links `fallow` and
// its companion from the project node_modules to separate directories of one
// shared store, so their real paths have no common node_modules (issue #7410).
// The store also serves other projects. Thus this lookup uses the node_modules
// tree of the path that started this process, before Bun links are resolved, and
// not the working directory. The companion must also be in the same store as the
// running `fallow`.
function bunStoreCompanion(packageName, fallowVersion, { readFile, launcherDir, startedPath }) {
  const tree = typeof startedPath === "string" ? startedNodeModules(startedPath) : null;
  if (tree === null) return undefined;
  const inTree = (request) => path.join(tree, request);
  const linked = matchingManifest(packageName, fallowVersion, inTree, readFile, undefined);
  if (linked === undefined) return undefined;
  const store = bunStore(path.dirname(launcherDir), "fallow");
  return store !== null && store === bunStore(path.dirname(linked), packageName)
    ? fs.realpathSync.native(linked)
    : undefined;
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

// The store of a package at `<store>/<name>@<version>-<hash>/node_modules/<name>`,
// or null for a package in another layout.
function bunStore(packageDir, name) {
  let real;
  try {
    real = fs.realpathSync.native(packageDir);
  } catch {
    return null;
  }
  const entry = path.dirname(path.dirname(real));
  const isEntry =
    real === path.join(entry, "node_modules", name) && path.basename(entry).startsWith(`${name}@`);
  return isEntry ? path.dirname(entry) : null;
}

// The companion of a pnpm project that uses the global virtual store. There,
// each package is in its own store entry, and the `.bin/fallow` file of pnpm
// starts the launcher by its store path. That file also puts the
// `node_modules` directory of its install in NODE_PATH, which a cloned project
// cannot set. The companion must be next to the `fallow` that runs: the
// `fallow` of that directory is this launcher, and both packages are entries
// of one private store outside the project. So this lookup never gives a global
// `fallow` the companion of a cloned project, also when the project ships a
// store.
function pnpmStoreCompanion(packageName, fallowVersion, { readFile, launcherDir, nodePath }) {
  const launcher = realPath(path.dirname(launcherDir));
  const store = launcher === null ? null : storeOfEntry(launcher);
  if (store === null || !isPrivateStore(store)) return undefined;
  for (const modules of pnpmModulesDirs(nodePath)) {
    if (realPath(path.join(modules, "fallow")) !== launcher) continue;
    if (isWithin(repositoryRoot(path.dirname(modules)), store)) continue;
    const companion = realPath(path.join(modules, packageName));
    if (companion === null || storeOfEntry(companion) !== store) continue;
    const manifest = path.join(companion, "package.json");
    if (matchingManifest(packageName, fallowVersion, () => manifest, readFile)) return manifest;
  }
  return undefined;
}

// The `<project>/node_modules` directory of each NODE_PATH entry with the form
// `<project>/node_modules/.pnpm/node_modules`.
function pnpmModulesDirs(nodePath = "") {
  const hoisted = path.join(path.sep, "node_modules", ".pnpm", "node_modules");
  return nodePath
    .split(path.delimiter)
    .filter((entry) => path.isAbsolute(entry))
    .map((entry) => path.resolve(entry))
    .filter((entry) => entry.endsWith(hoisted))
    .map((entry) => path.resolve(entry, "..", ".."));
}

// The `links` directory of the pnpm global virtual store that has the package
// directory `dir` as an entry, or null:
// `<store>/v11/links/<scope>/<name>/<version>/<64 hex digits>/node_modules/<package>`.
function storeOfEntry(dir) {
  const [, links] =
    /^(.*[\\/]v\d+[\\/]links)[\\/]@[^\\/]*[\\/][^\\/]+[\\/][^\\/]+[\\/][0-9a-f]{64}[\\/]node_modules[\\/](?:@[^\\/]+[\\/])?[^\\/]+$/u.exec(
      dir,
    ) ?? [];
  return links ?? null;
}

// The resolved directory at or above `project` that has a `.git` entry, or
// `project` when no directory has one.
function repositoryRoot(project) {
  const start = realPath(project) ?? project;
  for (let dir = start; ; dir = path.dirname(dir)) {
    if (fs.existsSync(path.join(dir, ".git"))) return dir;
    if (dir === path.dirname(dir)) return start;
  }
}

function isWithin(dir, file) {
  const relative = path.relative(dir, file);
  return relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

// The rule of `is_private_store` in `crates/io/src/read_scope.rs`: the current
// user owns `links` and the versioned directory above it, and no other user
// can write to them or replace them through a directory above. Node gives no
// owner on Windows, so a store there does not count. Node also does not give
// the extended ACL of macOS, which the Rust rule checks.
function isPrivateStore(links) {
  if (typeof process.geteuid !== "function") return false;
  const user = process.geteuid();
  const version = path.dirname(links);
  for (let dir = links; ; dir = path.dirname(dir)) {
    const stats = statOrNull(dir);
    if (stats === null) return false;
    const otherUserWrites =
      (stats.mode & 0o002) !== 0 || ((stats.mode & 0o020) !== 0 && stats.gid !== stats.uid);
    const isStoreDir = dir === links || dir === version;
    const ownerIsTrusted = stats.uid === user || (!isStoreDir && stats.uid === 0);
    const isSticky = !isStoreDir && (stats.mode & 0o1000) !== 0;
    if (!ownerIsTrusted || (otherUserWrites && !isSticky)) return false;
    if (dir === path.dirname(dir)) return true;
  }
}

function statOrNull(file) {
  try {
    return fs.statSync(file);
  } catch {
    return null;
  }
}

function realPath(file) {
  try {
    return fs.realpathSync.native(file);
  } catch {
    return null;
  }
}

function matchingManifest(packageName, fallowVersion, resolvePackage, readFile, options) {
  try {
    const manifestPath = resolvePackage(`${packageName}/package.json`, options);
    const manifest = JSON.parse(readFile(manifestPath, "utf8"));
    return manifest.version === fallowVersion ? manifestPath : undefined;
  } catch {
    return undefined;
  }
}

// The outermost node_modules directory of a real path, or null outside one.
function installTree(file) {
  const real = realPath(file);
  return real === null ? null : outerNodeModules(real);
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
  return fs.existsSync(companion) ? companion : undefined;
}

// The binary of the exact-version `fallow-similar-code` package, after its own
// resolver and verifier accept it (the Node API loader uses the same pair).
// The Rust code checks the signature again before it runs the binary.
function resolveSimilarCodeProvider(fallowVersion, options = {}) {
  const { report = reportToStderr } = options;
  const manifestPath = resolveCompanionManifest("fallow-similar-code", fallowVersion, options);
  if (manifestPath === undefined) return undefined;
  const scripts = path.join(path.dirname(manifestPath), "scripts");
  try {
    const { resolveBinaryArtifact, resolvePlatformPackage } = require(
      path.join(scripts, "run-binary.js"),
    );
    const { verifyBinary } = require(path.join(scripts, "verify-binary.js"));
    const artifact = resolveBinaryArtifact(resolvePlatformPackage());
    const verification = verifyBinary(artifact);
    if (verification.ok) return artifact.binaryPath;
    report(`fallow: the similar-code companion failed verification: ${verification.message}\n`);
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
  for (const dir of (pathValue ?? "").split(path.win32.delimiter)) {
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
  // Do not read `process.stdout` or write to `process.stderr` before the child
  // exits: under Bun that makes the inherited pipes non-blocking for the child.
  const { pkg, manifestPath, platformPkgDir } = resolvePlatformPaths();
  const resolvedVersion = readResolvedVersion(manifestPath);

  const binaryName = process.platform === "win32" ? `${binaryBaseName}.exe` : binaryBaseName;
  const binaryPath = path.join(platformPkgDir, binaryName);
  if (!fs.existsSync(binaryPath)) {
    process.stderr.write(`Binary not found at ${binaryPath}\n`);
    process.exit(1);
  }

  const verifyResult = ensureVerified({ platformPkgDir, packageName: pkg, manifestPath });
  if (!verifyResult.ok) {
    printVerifyError(verifyResult);
    process.exit(1);
  }

  try {
    execFileSync(binaryPath, [...prependArgs, ...process.argv.slice(2)], {
      stdio: "inherit",
      env: childEnvironment(resolvedVersion, undefined, undefined, {
        args: [...prependArgs, ...process.argv.slice(2)],
      }),
    });
  } catch (e) {
    if (e.status === undefined) throw e;
    if (e.status === null) {
      process.stderr.write(`fallow binary terminated by signal ${e.signal ?? "unknown"}\n`);
    }
    // Child has already written its --version line via inherited stdio;
    // append the verified line here only on a clean exit.
    if (e.status === 0) writeVerifiedLineIfVersionQuery(verifyResult, resolvedVersion);
    process.exit(exitCodeForChildFailure(e));
  }

  writeVerifiedLineIfVersionQuery(verifyResult, resolvedVersion);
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
