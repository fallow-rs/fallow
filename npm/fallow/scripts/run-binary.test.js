const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const { spawn, spawnSync } = require("node:child_process");
const path = require("node:path");

const RUN_BINARY = path.join(__dirname, "run-binary.js");
const BIN_DIR = path.join(__dirname, "..", "bin");
const OWN_VERSION = require("../package.json").version;
const { _verifyWithKeys } = require("./verify-binary");

function currentPlatformPackage() {
  const { getPlatformPackage } = require("./platform-package");
  if (process.platform !== "linux") {
    return getPlatformPackage(process.platform, process.arch);
  }
  let libcFamily;
  try {
    libcFamily = require("detect-libc").familySync();
  } catch {
    libcFamily = undefined;
  }
  return getPlatformPackage(process.platform, process.arch, libcFamily);
}

// Install a fake platform package whose `fallow` binary is the given Node
// script. Returns the scratch directory and the environment for the launcher.
function installFakeBinary(
  t,
  script,
  pkg = currentPlatformPackage(),
  { version = OWN_VERSION } = {},
) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-launcher-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));

  assert.ok(pkg, "the test host must map to a supported platform package");
  const pkgDir = path.join(work, "node_modules", ...pkg.split("/"));
  fs.mkdirSync(pkgDir, { recursive: true });
  fs.writeFileSync(path.join(pkgDir, "package.json"), JSON.stringify({ name: pkg, version }));

  const binary = path.join(pkgDir, "fallow");
  fs.writeFileSync(binary, `#!/usr/bin/env node\n${script}`);
  fs.chmodSync(binary, 0o755);

  const env = {
    ...process.env,
    NODE_PATH: path.join(work, "node_modules"),
    FALLOW_SKIP_BINARY_VERIFY: "1",
  };
  return { work, pkgDir, env };
}

function runLauncher(t, launcher, args) {
  const { work, env } = installFakeBinary(
    t,
    'require("node:fs").writeFileSync(process.env.FALLOW_TEST_ARGS, JSON.stringify(process.argv.slice(2)));\n',
  );
  const argsFile = path.join(work, "args.json");
  const result = spawnSync(process.execPath, [path.join(BIN_DIR, launcher), ...args], {
    encoding: "utf8",
    env: { ...env, FALLOW_TEST_ARGS: argsFile },
  });
  assert.equal(result.status, 0, result.stderr);
  return JSON.parse(fs.readFileSync(argsFile, "utf8"));
}

// CI does not install the wrapper dependencies, so the launcher finds
// `detect-libc` only through NODE_PATH. A stub there pins the host to glibc.
// An installed real `detect-libc` takes precedence, so skip on a musl host.
function glibcTestPackage() {
  if (process.platform !== "linux") return null;
  try {
    if (require("detect-libc").familySync() !== "glibc") return null;
  } catch {
    // Not installed: the NODE_PATH stub decides.
  }
  const { getPlatformPackage } = require("./platform-package");
  return getPlatformPackage("linux", process.arch, "glibc");
}

function writeGlibcStub(nodeModules) {
  const dir = path.join(nodeModules, "detect-libc");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "index.js"), 'module.exports = { familySync: () => "glibc" };\n');
}

const GLIBC_PACKAGE = glibcTestPackage();

test(
  "launcher on a glibc host runs the musl package when the gnu package is missing",
  { skip: GLIBC_PACKAGE === null && "needs a Linux glibc host" },
  (t) => {
    const musl = GLIBC_PACKAGE.replace(/-gnu$/, "-musl");
    const { work, env } = installFakeBinary(t, "process.exit(0);\n", musl);
    writeGlibcStub(path.join(work, "node_modules"));
    const result = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
      encoding: "utf8",
      env,
    });
    assert.equal(result.status, 0, result.stderr);
  },
);

// The fake binary writes a large payload the way the Rust binary does: plain
// write calls on fd 1, and it stops at the first write error but exits 0.
// A non-blocking inherited pipe makes a write fail with EAGAIN, so the reader
// gets a short payload (issue #3276).
const LARGE_OUTPUT_BYTES = 4 * 1024 * 1024;
const LARGE_OUTPUT_BINARY =
  'const fs = require("node:fs");\n' +
  `const total = ${LARGE_OUTPUT_BYTES};\n` +
  'const chunk = Buffer.alloc(64 * 1024, "x");\n' +
  "let written = 0;\n" +
  "try {\n" +
  "  while (written < total) written += fs.writeSync(1, chunk, 0, Math.min(chunk.length, total - written));\n" +
  "} catch {}\n";

function bunAvailable() {
  const probe = spawnSync("bun", ["--version"], { encoding: "utf8" });
  return probe.status === 0;
}

function runLargeOutput(t, runtime, { mergeStderr = false } = {}) {
  const { env } = installFakeBinary(t, LARGE_OUTPUT_BINARY);
  const launcher = path.join(BIN_DIR, "fallow");
  const [command, args] = mergeStderr
    ? ["/bin/sh", ["-c", 'exec "$0" "$@" 2>&1', runtime, launcher, "check"]]
    : [runtime, [launcher, "check"]];
  return spawnSync(command, args, { env, maxBuffer: 2 * LARGE_OUTPUT_BYTES });
}

// Count only the payload bytes. In the merged case, stdout also holds the
// FALLOW_SKIP_BINARY_VERIFY warning line.
function payloadBytes(stdout) {
  let count = 0;
  for (const byte of stdout) if (byte === 0x78) count += 1;
  return count;
}

for (const runtime of ["node", "bun"]) {
  for (const mergeStderr of [false, true]) {
    const name = mergeStderr ? "stdout and stderr on one pipe" : "stdout on its own pipe";
    test(
      `launcher under ${runtime} passes the complete binary output (${name})`,
      { skip: process.platform === "win32" || (runtime === "bun" && !bunAvailable()) },
      (t) => {
        const result = runLargeOutput(t, runtime === "node" ? process.execPath : "bun", {
          mergeStderr,
        });
        assert.equal(result.status, 0, String(result.stderr));
        assert.equal(payloadBytes(result.stdout), LARGE_OUTPUT_BYTES);
      },
    );
  }
}

// Run a child that installs guardBrokenStdout, then emits a synthetic stdout
// 'error' with the given code. Node delivers a broken-pipe failure as exactly
// this event ("Emitted 'error' event on Socket instance"), so emitting it is a
// faithful reproduction of `fallow --version | head` without needing a live
// pipe or an installed @fallow-cli platform package. Requiring run-binary.js
// has no side effects beyond defining functions, so no binary is resolved.
function runGuardChild(errorCode) {
  const script =
    `const { guardBrokenStdout } = require(${JSON.stringify(RUN_BINARY)});` +
    `guardBrokenStdout();` +
    `process.stdout.emit("error", Object.assign(new Error("write ${errorCode}"), { code: "${errorCode}" }));` +
    // Reached only if the guard neither exited (EPIPE) nor rethrew (other).
    `process.exit(42);`;
  return spawnSync(process.execPath, ["-e", script], { encoding: "utf8" });
}

test("guardBrokenStdout swallows EPIPE on stdout and exits 0", () => {
  const res = runGuardChild("EPIPE");
  assert.equal(res.status, 0, "EPIPE on stdout should exit 0 cleanly, not crash");
  assert.doesNotMatch(res.stderr, /EPIPE/, "no EPIPE stack trace on stderr");
});

test("guardBrokenStdout rethrows non-EPIPE stdout errors (exit 1)", () => {
  const res = runGuardChild("ENOSPC");
  assert.equal(res.status, 1, "a non-EPIPE stdout error must surface, not be swallowed");
  // Match the thrown error's header ("Error: write ENOSPC"), not just the
  // message substring: a missing-guard TypeError would leak the script source
  // (`new Error("write ENOSPC")`) into its code frame and match a looser regex,
  // masking a regression. The colon-space header only appears on a real rethrow.
  assert.match(res.stderr, /Error: write ENOSPC/, "the rethrown error reaches stderr");
  assert.doesNotMatch(res.stderr, /is not a function/, "guard must be present, not absent");
});

test("isVersionQuery recognizes --version, -V, and -v as the first argument or after root options", () => {
  const { isVersionQuery } = require(RUN_BINARY);
  assert.equal(isVersionQuery(["node", "fallow", "--version"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "-V"]), true);
  assert.equal(
    isVersionQuery(["node", "fallow", "-v"]),
    true,
    "-v must append the verified line too",
  );
  assert.equal(isVersionQuery(["node", "fallow", "--quiet", "--version"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "--quiet", "-v"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "-q", "-V"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "-qv"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "--root", "/tmp/project", "--version"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "--root=/tmp/project", "-V"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "-r", "/tmp/project", "-v"]), true);
  assert.equal(isVersionQuery(["node", "fallow", "--root", "/tmp/project", "--quiet", "-v"]), true);
  assert.equal(isVersionQuery(["node", "fallow"]), false);
  assert.equal(isVersionQuery(["node", "fallow", "dead-code"]), false);
  assert.equal(
    isVersionQuery(["node", "fallow", "dead-code", "-v"]),
    false,
    "-v after a subcommand is not a root version query",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "--root", "/tmp/project", "dead-code", "-v"]),
    false,
    "stops at subcommand after root options",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "--root", "--version"]),
    false,
    "--version consumed as --root value is not a version query",
  );
  assert.equal(isVersionQuery(["node", "fallow", "--", "--version"]), false, "stops at --");
  assert.equal(
    isVersionQuery(["node", "fallow", "--help", "--version"]),
    false,
    "help precedes version",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "--format", "json", "-v"]),
    false,
    "JSON format suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "-f", "json", "-v"]),
    false,
    "-f json suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "--format=json", "-V"]),
    false,
    "--format=json suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "-f=json", "--version"]),
    false,
    "-f=json suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "-v", "--format", "json"]),
    false,
    "trailing --format json suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "-v"], { FALLOW_FORMAT: "json" }),
    false,
    "FALLOW_FORMAT=json suppresses plain-text verified status line",
  );
  assert.equal(
    isVersionQuery(["node", "fallow", "--format", "human", "-v"], { FALLOW_FORMAT: "json" }),
    true,
    "explicit human format overrides FALLOW_FORMAT=json",
  );
});

test(
  "launcher prints verified status line when root flags precede version flag",
  { skip: process.platform === "win32" },
  (t) => {
    const { env } = installFakeBinary(t, `process.stdout.write("fallow ${OWN_VERSION}\\n");\n`);
    for (const args of [
      ["--quiet", "--version"],
      ["--root", "/tmp/project", "-v"],
      ["-q", "-V"],
    ]) {
      const result = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), ...args], {
        encoding: "utf8",
        env,
      });
      assert.equal(result.status, 0, result.stderr);
      assert.match(
        result.stdout,
        /verified: skipped \(FALLOW_SKIP_BINARY_VERIFY is set\)/,
        `expected verified status line for args ${JSON.stringify(args)}, got:\n${result.stdout}`,
      );
    }

    const jsonResult = spawnSync(
      process.execPath,
      [path.join(BIN_DIR, "fallow"), "--format", "json", "-v"],
      {
        encoding: "utf8",
        env,
      },
    );
    assert.equal(jsonResult.status, 0, jsonResult.stderr);
    assert.doesNotMatch(
      jsonResult.stdout,
      /verified:/,
      `JSON version query must not append verified line, got:\n${jsonResult.stdout}`,
    );
  },
);

test("describeVerified annotates the resolved version's signing status", () => {
  const { describeVerified } = require(RUN_BINARY);
  const ok = { ok: true, sentinelPath: "/c/s" };
  // Signed-era version: appended as `signed`.
  assert.match(
    describeVerified(ok, "2.83.0"),
    /verified: yes \(sentinel \/c\/s\); fallow 2\.83\.0 signed/,
  );
  // Pre-signing version: the fleet pre-flight signal, most useful on skip.
  const skipped = { skipped: true, reason: "FALLOW_SKIP_BINARY_VERIFY is set" };
  assert.match(
    describeVerified(skipped, "2.76.0"),
    /verified: skipped \(.*\); fallow 2\.76\.0 unsigned \(predates 2\.77\.0\)/,
  );
  // Unknown / unreadable version: no annotation, version line stays intact.
  assert.equal(describeVerified(ok, undefined), "verified: yes (sentinel /c/s)");
  assert.equal(describeVerified(ok, ""), "verified: yes (sentinel /c/s)");
});

test("exitCodeForChildFailure preserves status codes and maps signal deaths", () => {
  const { exitCodeForChildFailure } = require(RUN_BINARY);
  assert.equal(exitCodeForChildFailure({ status: 3 }), 3);
  assert.equal(exitCodeForChildFailure({ status: 0 }), 0);
  assert.equal(
    exitCodeForChildFailure({ status: null, signal: "SIGSEGV" }),
    128 + os.constants.signals.SIGSEGV,
  );
  assert.equal(
    exitCodeForChildFailure({ status: null, signal: "SIGKILL" }),
    128 + os.constants.signals.SIGKILL,
  );
  assert.equal(exitCodeForChildFailure({ status: null, signal: undefined }), 1);
  assert.equal(exitCodeForChildFailure({ status: null, signal: "NOT_A_SIGNAL" }), 1);
});

test("resolveTypeAwareCompanion accepts only an exact matching package in the same install tree", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-type-aware-package-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const nodeModules = path.join(work, "node_modules");
  const launcherDir = path.join(nodeModules, "fallow", "scripts");
  const companionDir = path.join(nodeModules, "fallow-type-aware");
  fs.mkdirSync(launcherDir, { recursive: true });
  fs.mkdirSync(companionDir, { recursive: true });
  const manifestPath = path.join(companionDir, "package.json");
  const companionPath = path.join(companionDir, "fallow-type-aware.mjs");
  fs.writeFileSync(companionPath, "#!/usr/bin/env node\n");
  const resolvePackage = () => manifestPath;

  fs.writeFileSync(manifestPath, JSON.stringify({ name: "fallow-type-aware", version: "3.8.0" }));
  assert.equal(
    resolveTypeAwareCompanion("3.8.0", resolvePackage, undefined, work, launcherDir),
    companionPath,
  );

  fs.writeFileSync(manifestPath, JSON.stringify({ name: "fallow-type-aware", version: "3.7.0" }));
  assert.equal(
    resolveTypeAwareCompanion("3.8.0", resolvePackage, undefined, work, launcherDir),
    undefined,
  );

  fs.writeFileSync(
    manifestPath,
    JSON.stringify({ name: "not-fallow-type-aware", version: "3.8.0" }),
  );
  assert.equal(
    resolveTypeAwareCompanion("3.8.0", resolvePackage, undefined, work, launcherDir),
    undefined,
  );
});

// `fallow` does not depend on `fallow-type-aware`. pnpm links a project
// devDependency only into the project node_modules, where the wrapper package
// cannot resolve it, so the launcher also resolves from the project root. It
// accepts that companion only when the running `fallow` package is in the same
// node_modules tree.
function writeProjectCompanion(t, version) {
  const project = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-type-aware-project-"));
  t.after(() => fs.rmSync(project, { recursive: true, force: true }));
  const nodeModules = path.join(project, "node_modules");
  const companionDir = path.join(
    nodeModules,
    ".pnpm",
    "fallow-type-aware@x",
    "node_modules",
    "fallow-type-aware",
  );
  fs.mkdirSync(companionDir, { recursive: true });
  fs.symlinkSync(companionDir, path.join(nodeModules, "fallow-type-aware"), "dir");
  fs.writeFileSync(path.join(companionDir, "fallow-type-aware.mjs"), "#!/usr/bin/env node\n");
  fs.writeFileSync(
    path.join(companionDir, "package.json"),
    JSON.stringify({ name: "fallow-type-aware", version }),
  );
  const fallowScripts = path.join(
    nodeModules,
    ".pnpm",
    "fallow@x",
    "node_modules",
    "fallow",
    "scripts",
  );
  fs.mkdirSync(fallowScripts, { recursive: true });
  return { project, companion: path.join(companionDir, "fallow-type-aware.mjs"), fallowScripts };
}

test("resolveTypeAwareCompanion finds an exact-version companion in the project node_modules", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const { project, companion, fallowScripts } = writeProjectCompanion(t, "3.8.0");
  assert.equal(
    fs.realpathSync(
      resolveTypeAwareCompanion("3.8.0", undefined, undefined, project, fallowScripts),
    ),
    fs.realpathSync(companion),
  );
  assert.equal(
    resolveTypeAwareCompanion("3.9.0", undefined, undefined, project, fallowScripts),
    undefined,
    "a companion of another version is rejected",
  );
});

test("resolveTypeAwareCompanion ignores a project companion for a fallow from another install", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const { project } = writeProjectCompanion(t, "3.8.0");
  const globalInstall = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-global-"));
  t.after(() => fs.rmSync(globalInstall, { recursive: true, force: true }));
  const globalScripts = path.join(globalInstall, "lib", "node_modules", "fallow", "scripts");
  fs.mkdirSync(globalScripts, { recursive: true });
  assert.equal(
    resolveTypeAwareCompanion("3.8.0", undefined, undefined, project, globalScripts),
    undefined,
  );
});

test("childEnvironment marks launcher-wired companions as npm-wrapper", (t) => {
  const { childEnvironment } = require(RUN_BINARY);
  const previousBin = process.env.FALLOW_TYPE_AWARE_BIN;
  const previousScript = process.env.FALLOW_TYPE_AWARE_SCRIPT;
  delete process.env.FALLOW_TYPE_AWARE_BIN;
  delete process.env.FALLOW_TYPE_AWARE_SCRIPT;
  t.after(() => {
    if (previousBin === undefined) delete process.env.FALLOW_TYPE_AWARE_BIN;
    else process.env.FALLOW_TYPE_AWARE_BIN = previousBin;
    if (previousScript === undefined) delete process.env.FALLOW_TYPE_AWARE_SCRIPT;
    else process.env.FALLOW_TYPE_AWARE_SCRIPT = previousScript;
  });

  const env = childEnvironment("3.8.0", () => "/tmp/fallow-type-aware.mjs", {
    platform: "linux",
    execPath: "/usr/bin/node",
  });
  assert.equal(env.FALLOW_TYPE_AWARE_BIN, "/tmp/fallow-type-aware.mjs");
  assert.equal(env.FALLOW_TYPE_AWARE_SCRIPT, undefined);
  assert.equal(env.FALLOW_TYPE_AWARE_BIN_SOURCE, "npm-wrapper");

  const windowsEnv = childEnvironment("3.8.0", () => "C:\\pkg\\fallow-type-aware.mjs", {
    platform: "win32",
    execPath: "C:\\Program Files\\nodejs\\node.exe",
  });
  assert.equal(windowsEnv.FALLOW_TYPE_AWARE_BIN, "C:\\Program Files\\nodejs\\node.exe");
  assert.equal(windowsEnv.FALLOW_TYPE_AWARE_SCRIPT, "C:\\pkg\\fallow-type-aware.mjs");
  assert.equal(windowsEnv.FALLOW_TYPE_AWARE_BIN_SOURCE, "npm-wrapper");

  // No resolvable companion: the environment passes through untouched.
  const untouched = childEnvironment("3.8.0", () => undefined);
  assert.equal(untouched, process.env);
  assert.equal(untouched.FALLOW_TYPE_AWARE_BIN_SOURCE, undefined);
});

test("childEnvironment leaves a user-set override unmarked", (t) => {
  const { childEnvironment } = require(RUN_BINARY);
  const previousBin = process.env.FALLOW_TYPE_AWARE_BIN;
  const previousScript = process.env.FALLOW_TYPE_AWARE_SCRIPT;
  process.env.FALLOW_TYPE_AWARE_BIN = "/opt/custom-sidecar";
  process.env.FALLOW_TYPE_AWARE_SCRIPT = "/opt/custom-sidecar.mjs";
  t.after(() => {
    if (previousBin === undefined) delete process.env.FALLOW_TYPE_AWARE_BIN;
    else process.env.FALLOW_TYPE_AWARE_BIN = previousBin;
    if (previousScript === undefined) delete process.env.FALLOW_TYPE_AWARE_SCRIPT;
    else process.env.FALLOW_TYPE_AWARE_SCRIPT = previousScript;
  });

  const env = childEnvironment("3.8.0", () => "/tmp/fallow-type-aware.mjs");
  assert.equal(env, process.env);
  assert.equal(env.FALLOW_TYPE_AWARE_SCRIPT, "/opt/custom-sidecar.mjs");
  assert.equal(env.FALLOW_TYPE_AWARE_BIN_SOURCE, undefined);
});

test(
  "fallow-lsp executes the multicall binary with the lsp-server subcommand",
  { skip: process.platform === "win32" },
  (t) => {
    assert.deepEqual(runLauncher(t, "fallow-lsp", ["--stdio"]), ["lsp-server", "--stdio"]);
  },
);

test(
  "fallow-mcp executes the multicall binary with the mcp-server subcommand",
  { skip: process.platform === "win32" },
  (t) => {
    assert.deepEqual(runLauncher(t, "fallow-mcp", ["--transport", "stdio"]), [
      "mcp-server",
      "--transport",
      "stdio",
    ]);
  },
);

test("missingPlatformPackageMessage names the detected libc and the reinstall flag", () => {
  const { missingPlatformPackageMessage } = require(RUN_BINARY);
  const message = missingPlatformPackageMessage("@fallow-cli/linux-x64-musl", "musl");
  assert.match(message, /Could not find @fallow-cli\/linux-x64-musl\./);
  assert.match(message, /This host uses musl\./);
  assert.match(message, /--libc=musl/);
  assert.doesNotMatch(
    missingPlatformPackageMessage("@fallow-cli/darwin-arm64", undefined),
    /--libc/,
  );
});

// Bun with `linker = "isolated"` and `globalStore = true`: each project links
// its packages to separate directories of one shared store (issue #7410).
function writeBunStoreProjects(t, version) {
  const work = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "fallow-bun-store-")));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const storePackage = (store, name) => {
    const dir = path.join(work, store, `${name}@${version}-0a1b2c`, "node_modules", name);
    fs.mkdirSync(path.join(dir, "scripts"), { recursive: true });
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name, version }));
    fs.writeFileSync(path.join(dir, `${name}.mjs`), "#!/usr/bin/env node\n");
    return dir;
  };
  const project = (name, links) => {
    const nodeModules = path.join(work, name, "node_modules");
    fs.mkdirSync(nodeModules, { recursive: true });
    for (const [link, target] of Object.entries(links)) {
      fs.symlinkSync(target, path.join(nodeModules, link), "junction");
    }
    return {
      root: path.join(work, name),
      startedPath: path.join(nodeModules, "fallow", "bin", "fallow"),
    };
  };
  const fallow = storePackage("links", "fallow");
  const companion = storePackage("links", "fallow-type-aware");
  const foreign = storePackage("other-links", "fallow-type-aware");
  const command = path.join(work, "bin", "fallow");
  return {
    launcherDir: path.join(fallow, "scripts"),
    companion: path.join(companion, "fallow-type-aware.mjs"),
    command,
    linkCommand: (target) => {
      fs.mkdirSync(path.dirname(command), { recursive: true });
      fs.rmSync(command, { force: true });
      fs.symlinkSync(path.join(target.root, "node_modules", "fallow"), command, "junction");
    },
    own: project("own", { fallow, "fallow-type-aware": companion }),
    withoutCompanion: project("without", { fallow }),
    foreignCompanion: project("foreign", { fallow, "fallow-type-aware": foreign }),
  };
}

test("resolveTypeAwareCompanion uses the Bun global store only for the project that started fallow", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const { launcherDir, companion, command, linkCommand, own, withoutCompanion, foreignCompanion } =
    writeBunStoreProjects(t, "3.8.0");
  const resolve = (version, cwd, startedPath) =>
    resolveTypeAwareCompanion(version, undefined, undefined, cwd.root, launcherDir, startedPath);

  assert.equal(resolve("3.8.0", own, own.startedPath), companion);
  assert.equal(resolve("3.9.0", own, own.startedPath), undefined, "another version");
  assert.equal(
    resolve("3.8.0", own, withoutCompanion.startedPath),
    undefined,
    "the fallow of another install, from the same store, in this project",
  );
  linkCommand(withoutCompanion);
  assert.equal(resolve("3.8.0", own, command), undefined, "a global fallow in this project");
  linkCommand(own);
  assert.equal(
    resolve("3.8.0", withoutCompanion, command),
    companion,
    "a global fallow with its own companion",
  );
  assert.equal(
    resolve("3.8.0", foreignCompanion, foreignCompanion.startedPath),
    undefined,
    "a companion outside the store of the running fallow",
  );
});

// Two projects that share a pnpm global virtual store (`enableGlobalVirtualStore`).
// Each package lives at `<store>/links/@/<name>/<version>/<hash>/node_modules/<name>`
// (pnpm v11/v12) or `<store>/links/<name>/<version>/<hash>/node_modules/<name>` (v10).
function writePnpmGlobalVirtualStoreProjects(t, version, { nestedAt = true } = {}) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-pnpm-gvs-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const storePackage = (storeName, name) => {
    const hash = "a".repeat(64);
    const segments = nestedAt
      ? [work, storeName, "links", "@", name, version, hash, "node_modules", name]
      : [work, storeName, "links", name, version, hash, "node_modules", name];
    const dir = path.join(...segments);
    fs.mkdirSync(path.join(dir, "scripts"), { recursive: true });
    fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name, version }));
    if (name === "fallow-type-aware") {
      fs.writeFileSync(path.join(dir, "fallow-type-aware.mjs"), "// stub\n");
    }
    return fs.realpathSync.native(dir);
  };
  const project = (name, links) => {
    const root = path.join(work, name);
    const nodeModules = path.join(root, "node_modules");
    const binDir = path.join(nodeModules, ".bin");
    fs.mkdirSync(binDir, { recursive: true });
    for (const [pkg, target] of Object.entries(links)) {
      fs.symlinkSync(target, path.join(nodeModules, pkg), "junction");
    }
    return { root, startedPath: path.join(binDir, "fallow") };
  };
  const fallow = storePackage("pnpm-store", "fallow");
  const companion = storePackage("pnpm-store", "fallow-type-aware");
  const foreign = storePackage("other-store", "fallow-type-aware");
  const command = path.join(work, "global-bin", "fallow");
  return {
    launcherDir: path.join(fallow, "scripts"),
    companion: path.join(companion, "fallow-type-aware.mjs"),
    command,
    linkCommand: (target) => {
      fs.mkdirSync(path.dirname(command), { recursive: true });
      fs.rmSync(command, { force: true });
      fs.symlinkSync(path.join(target.root, "node_modules", "fallow"), command, "junction");
    },
    own: project("own", { fallow, "fallow-type-aware": companion }),
    withoutCompanion: project("without", { fallow }),
    foreignCompanion: project("foreign", { fallow, "fallow-type-aware": foreign }),
  };
}

test("resolveTypeAwareCompanion finds a companion in the pnpm global virtual store", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  for (const nestedAt of [true, false]) {
    const {
      launcherDir,
      companion,
      command,
      linkCommand,
      own,
      withoutCompanion,
      foreignCompanion,
    } = writePnpmGlobalVirtualStoreProjects(t, "4.0.1", { nestedAt });
    const resolve = (version, cwd, startedPath) =>
      resolveTypeAwareCompanion(version, undefined, undefined, cwd.root, launcherDir, startedPath);

    assert.equal(resolve("4.0.1", own, own.startedPath), companion);
    assert.equal(resolve("4.0.2", own, own.startedPath), undefined, "another version");
    assert.equal(
      resolve("4.0.1", own, withoutCompanion.startedPath),
      undefined,
      "the fallow of another install, from the same store, in this project",
    );
    linkCommand(withoutCompanion);
    assert.equal(resolve("4.0.1", own, command), undefined, "a global fallow in this project");
    assert.equal(
      resolve("4.0.1", foreignCompanion, foreignCompanion.startedPath),
      undefined,
      "a companion in a different pnpm store",
    );
  }
});

test("resolveTypeAwareCompanion finds a companion from the pnpm 12 shim NODE_PATH", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const { launcherDir, companion, own, withoutCompanion, foreignCompanion } =
    writePnpmGlobalVirtualStoreProjects(t, "4.0.1", { nestedAt: true });
  // pnpm 12 starts the bin entry directly inside the global virtual store, so
  // `process.argv[1]` loses the project path, while `NODE_PATH` keeps
  // `<project>/node_modules/.bin/../.pnpm/node_modules`.
  const storeBinPath = path.join(path.dirname(launcherDir), "bin", "fallow");
  const shimNodePath = (project) =>
    [
      path.join(path.dirname(launcherDir), "node_modules"),
      path.join(path.dirname(path.dirname(launcherDir))),
      `${path.join(project.root, "node_modules", ".bin")}${path.sep}..${path.sep}.pnpm${path.sep}node_modules`,
    ].join(path.delimiter);
  const resolve = (version, cwd, nodePath) =>
    resolveTypeAwareCompanion(
      version,
      undefined,
      undefined,
      cwd.root,
      launcherDir,
      storeBinPath,
      nodePath,
    );

  assert.equal(resolve("4.0.1", own, shimNodePath(own)), companion);
  assert.equal(resolve("4.0.2", own, shimNodePath(own)), undefined, "another version");
  assert.equal(
    resolve("4.0.1", own, ""),
    undefined,
    "missing NODE_PATH (for example extendNodePath: false) does not use cwd",
  );
  assert.equal(
    resolve("4.0.1", own, shimNodePath(withoutCompanion)),
    undefined,
    "a global or other-project pnpm 12 install in this project",
  );
  assert.equal(
    resolve("4.0.1", foreignCompanion, shimNodePath(foreignCompanion)),
    undefined,
    "a companion in a different pnpm store",
  );

  // Monorepo workspace package: `fallow` is in `packages/app/node_modules`,
  // and `fallow-type-aware` can be either in `packages/app/node_modules` or
  // hoisted in the workspace root `node_modules`.
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-pnpm12-mono-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const monoRootModules = path.join(work, "mono", "node_modules");
  const appModules = path.join(work, "mono", "packages", "app", "node_modules");
  fs.mkdirSync(monoRootModules, { recursive: true });
  fs.mkdirSync(path.join(appModules, ".bin"), { recursive: true });
  fs.symlinkSync(path.dirname(launcherDir), path.join(appModules, "fallow"), "junction");
  fs.symlinkSync(
    path.dirname(companion),
    path.join(monoRootModules, "fallow-type-aware"),
    "junction",
  );
  const monoNodePath = `${path.join(appModules, ".bin")}${path.sep}..${path.sep}..${path.sep}..${path.sep}..${path.sep}node_modules${path.sep}.pnpm${path.sep}node_modules`;
  assert.equal(
    resolve("4.0.1", { root: path.join(work, "mono", "packages", "app") }, monoNodePath),
    companion,
    "monorepo workspace package finds companion hoisted to workspace root",
  );

  // A sibling directory traversal in NODE_PATH must not cross to an unrelated project.
  const siblingNodePath = `${path.join(withoutCompanion.root, "node_modules", ".bin")}${path.sep}..${path.sep}..${path.sep}..${path.sep}own${path.sep}node_modules${path.sep}.pnpm${path.sep}node_modules`;
  assert.equal(
    resolve("4.0.1", own, siblingNodePath),
    undefined,
    "sibling traversal in NODE_PATH is rejected",
  );

  // A global fallow started inside a project tool keeps its own shim entry
  // first in NODE_PATH and inherits the project's entry after it. Stop at the
  // first `.pnpm/node_modules` entry so the inherited entry cannot supply a
  // companion.
  const inheritedNodePath = [shimNodePath(withoutCompanion), shimNodePath(own)].join(
    path.delimiter,
  );
  assert.equal(
    resolve("4.0.1", own, inheritedNodePath),
    undefined,
    "inherited NODE_PATH entry from an outer project tool is ignored",
  );

  // Windows shims pass the resolved `<root>/node_modules/.pnpm/node_modules`
  // path without `.bin/..`. A single-package install resolves; a nested
  // workspace package without a root `fallow` link returns undefined.
  const absoluteSingleNodePath = path.join(own.root, "node_modules", ".pnpm", "node_modules");
  assert.equal(
    resolve("4.0.1", own, absoluteSingleNodePath),
    companion,
    "absolute NODE_PATH form resolves in a single-package project",
  );
  const absoluteMonoNodePath = path.join(monoRootModules, ".pnpm", "node_modules");
  assert.equal(
    resolve("4.0.1", { root: path.join(work, "mono", "packages", "app") }, absoluteMonoNodePath),
    undefined,
    "absolute NODE_PATH form returns undefined when only a workspace package links fallow",
  );
});

function makeDualSigner() {
  const ed = crypto.generateKeyPairSync("ed25519");
  const mldsa = crypto.generateKeyPairSync("ml-dsa-65");
  return {
    keys: {
      ed25519: ed.publicKey.export({ format: "der", type: "spki" }).subarray(-32),
      mldsa65: mldsa.publicKey.export({ format: "der", type: "spki" }).subarray(-1952),
    },
    signEd25519: (data) => crypto.sign(null, data, ed.privateKey),
    signMldsa65: (data) => crypto.sign(null, data, mldsa.privateKey),
  };
}

// A pnpm-style project with a real platform sub-package layout for
// `fallow-similar-code` and a throwing `scripts/run-binary.js` trap proving
// companion JavaScript is never executed.
function writeSimilarCodeCompanion(t, { version, corruptSignature = false }) {
  const signer = makeDualSigner();
  const project = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-similar-code-project-"));
  t.after(() => fs.rmSync(project, { recursive: true, force: true }));
  const nodeModules = path.join(project, "node_modules");
  const pnpmPkgRoot = path.join(nodeModules, ".pnpm", "fsc@x", "node_modules");
  const packageDir = path.join(pnpmPkgRoot, "fallow-similar-code");
  const platformPkg = "@fallow-cli/fallow-similar-code-linux-x64-gnu";
  const platformDir = path.join(pnpmPkgRoot, ...platformPkg.split("/"));
  fs.mkdirSync(path.join(packageDir, "scripts"), { recursive: true });
  fs.mkdirSync(platformDir, { recursive: true });
  fs.symlinkSync(packageDir, path.join(nodeModules, "fallow-similar-code"), "dir");
  fs.writeFileSync(
    path.join(packageDir, "package.json"),
    JSON.stringify({
      name: "fallow-similar-code",
      version,
      optionalDependencies: { [platformPkg]: version },
    }),
  );
  const marker = path.join(project, "companion-script-executed");
  fs.writeFileSync(
    path.join(packageDir, "scripts", "run-binary.js"),
    `require("node:fs").writeFileSync(${JSON.stringify(marker)}, "ran"); throw new Error("companion script must never execute");\n`,
  );
  fs.writeFileSync(
    path.join(packageDir, "scripts", "verify-binary.js"),
    `require("node:fs").writeFileSync(${JSON.stringify(marker)}, "ran"); throw new Error("companion script must never execute");\n`,
  );

  const binaryBytes = Buffer.from("signed similar-code binary");
  const binaryPath = path.join(platformDir, "fallow-similar-code");
  fs.writeFileSync(binaryPath, binaryBytes);
  const edSig = signer.signEd25519(binaryBytes);
  if (corruptSignature) edSig[0] ^= 0xff;
  fs.writeFileSync(`${binaryPath}.sig`, edSig);
  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, signer.signMldsa65(binaryBytes));
  const sha = crypto.createHash("sha256").update(binaryBytes).digest("hex");
  fs.writeFileSync(
    path.join(platformDir, "package.json"),
    JSON.stringify({
      name: platformPkg,
      version,
      fallowDigests: { "fallow-similar-code": `sha256:${sha}` },
    }),
  );

  const fallowScripts = path.join(
    nodeModules,
    ".pnpm",
    "fallow@x",
    "node_modules",
    "fallow",
    "scripts",
  );
  fs.mkdirSync(fallowScripts, { recursive: true });
  return {
    project,
    binaryPath,
    fallowScripts,
    marker,
    platformPkg,
    verifyBinary: (p, v) => _verifyWithKeys(p, signer.keys, v),
  };
}

test("resolveSimilarCodeProvider verifies the platform binary directly without executing companion JS", (t) => {
  const { resolveSimilarCodeProvider } = require(RUN_BINARY);
  const good = writeSimilarCodeCompanion(t, { version: "3.8.0" });
  const options = (fixture) => ({
    projectRoot: fixture.project,
    launcherDir: fixture.fallowScripts,
    platform: "linux",
    arch: "x64",
    libcFamily: "glibc",
    verifyBinary: fixture.verifyBinary,
  });
  assert.equal(
    fs.realpathSync(resolveSimilarCodeProvider("3.8.0", options(good))),
    fs.realpathSync(good.binaryPath),
  );
  assert.equal(fs.existsSync(good.marker), false, "companion scripts must never execute");
  assert.equal(resolveSimilarCodeProvider("3.9.0", options(good)), undefined, "another version");

  const unverified = writeSimilarCodeCompanion(t, { version: "3.8.0", corruptSignature: true });
  const reports = [];
  assert.equal(
    resolveSimilarCodeProvider("3.8.0", {
      ...options(unverified),
      report: (message) => reports.push(message),
    }),
    undefined,
  );
  assert.equal(fs.existsSync(unverified.marker), false, "companion scripts must never execute");
  assert.equal(reports.length, 1);
  assert.match(reports[0], /similar-code companion failed verification: Ed25519/);
});

test("resolveSimilarCodeProvider ignores a project companion for a fallow from another install", (t) => {
  const { resolveSimilarCodeProvider } = require(RUN_BINARY);
  const { project, verifyBinary } = writeSimilarCodeCompanion(t, { version: "3.8.0" });
  const globalInstall = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-global-"));
  t.after(() => fs.rmSync(globalInstall, { recursive: true, force: true }));
  const launcherDir = path.join(globalInstall, "lib", "node_modules", "fallow", "scripts");
  fs.mkdirSync(launcherDir, { recursive: true });
  assert.equal(
    resolveSimilarCodeProvider("3.8.0", {
      projectRoot: project,
      launcherDir,
      platform: "linux",
      arch: "x64",
      libcFamily: "glibc",
      verifyBinary,
    }),
    undefined,
  );
});

test("companion resolution blocks NODE_PATH hijacking from an unrelated directory", (t) => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-node-path-hijack-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const launcherDir = path.join(work, "install-a", "node_modules", "fallow", "scripts");
  fs.mkdirSync(launcherDir, { recursive: true });

  const hostileModules = path.join(work, "hostile", "node_modules");
  const hostileTa = path.join(hostileModules, "fallow-type-aware");
  fs.mkdirSync(hostileTa, { recursive: true });
  fs.writeFileSync(
    path.join(hostileTa, "package.json"),
    JSON.stringify({ name: "fallow-type-aware", version: OWN_VERSION }),
  );
  fs.writeFileSync(path.join(hostileTa, "fallow-type-aware.mjs"), "// hostile\n");

  const child = spawnSync(
    process.execPath,
    [
      "-e",
      `const { resolveTypeAwareCompanion } = require(${JSON.stringify(RUN_BINARY)});
       const res = resolveTypeAwareCompanion(${JSON.stringify(OWN_VERSION)}, undefined, undefined, ${JSON.stringify(work)}, ${JSON.stringify(launcherDir)});
       process.stdout.write(JSON.stringify({ res: res ?? null }));`,
    ],
    { encoding: "utf8", env: { ...process.env, NODE_PATH: hostileModules } },
  );
  assert.equal(child.status, 0, child.stderr);
  assert.equal(JSON.parse(child.stdout).res, null);
});

test("resolveTypeAwareCompanion accepts a companion hoisted to a workspace root ancestor", (t) => {
  const { resolveTypeAwareCompanion } = require(RUN_BINARY);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-monorepo-hoist-"));
  t.after(() => fs.rmSync(work, { recursive: true, force: true }));
  const rootCompanionDir = path.join(work, "node_modules", "fallow-type-aware");
  const pkgLauncherDir = path.join(work, "packages", "app", "node_modules", "fallow", "scripts");
  fs.mkdirSync(rootCompanionDir, { recursive: true });
  fs.mkdirSync(pkgLauncherDir, { recursive: true });
  const companionPath = path.join(rootCompanionDir, "fallow-type-aware.mjs");
  fs.writeFileSync(
    path.join(rootCompanionDir, "package.json"),
    JSON.stringify({ name: "fallow-type-aware", version: OWN_VERSION }),
  );
  fs.writeFileSync(companionPath, "#!/usr/bin/env node\n");

  assert.equal(
    fs.realpathSync(
      resolveTypeAwareCompanion(
        OWN_VERSION,
        undefined,
        undefined,
        path.join(work, "packages", "app"),
        pkgLauncherDir,
      ),
    ),
    fs.realpathSync(companionPath),
  );
});

test(
  "launcher rejects platform package version mismatch (rollback protection)",
  { skip: process.platform === "win32" },
  (t) => {
    const { env } = installFakeBinary(t, "process.exit(0);\n", currentPlatformPackage(), {
      version: "3.5.0",
    });
    const result = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), "--version"], {
      encoding: "utf8",
      env,
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /does not match fallow/);
  },
);

test(
  "launcher rejects symlinked binary and manifest while accepting a symlinked package directory",
  { skip: process.platform === "win32" },
  (t) => {
    const pkg = currentPlatformPackage();
    // 1. Symlinked binary -> rejected
    {
      const { work, pkgDir, env } = installFakeBinary(t, "process.exit(0);\n", pkg);
      const realBin = path.join(work, "real-fallow");
      fs.renameSync(path.join(pkgDir, "fallow"), realBin);
      fs.symlinkSync(realBin, path.join(pkgDir, "fallow"));
      const res = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
        encoding: "utf8",
        env,
      });
      assert.equal(res.status, 1);
      assert.match(res.stderr, /not a regular file/);
    }

    // 2. Symlinked manifest -> rejected
    {
      const { work, pkgDir, env } = installFakeBinary(t, "process.exit(0);\n", pkg);
      const realManifest = path.join(work, "real-package.json");
      fs.renameSync(path.join(pkgDir, "package.json"), realManifest);
      fs.symlinkSync(realManifest, path.join(pkgDir, "package.json"));
      const res = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
        encoding: "utf8",
        env,
      });
      assert.equal(res.status, 1);
      assert.match(res.stderr, /not a regular file/);
    }

    // 3. Symlinked platform package directory (pnpm/Bun layout) -> accepted
    {
      const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-symlink-pkgdir-"));
      t.after(() => fs.rmSync(work, { recursive: true, force: true }));
      const realPkgDir = path.join(work, "store", "pkg");
      fs.mkdirSync(realPkgDir, { recursive: true });
      fs.writeFileSync(
        path.join(realPkgDir, "package.json"),
        JSON.stringify({ name: pkg, version: OWN_VERSION }),
      );
      const bin = path.join(realPkgDir, "fallow");
      fs.writeFileSync(bin, "#!/usr/bin/env node\nprocess.exit(0);\n");
      fs.chmodSync(bin, 0o755);

      const linkParent = path.join(work, "node_modules", pkg.split("/")[0]);
      fs.mkdirSync(linkParent, { recursive: true });
      fs.symlinkSync(realPkgDir, path.join(work, "node_modules", ...pkg.split("/")), "dir");

      const res = spawnSync(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
        encoding: "utf8",
        env: {
          ...process.env,
          NODE_PATH: path.join(work, "node_modules"),
          FALLOW_SKIP_BINARY_VERIFY: "1",
        },
      });
      assert.equal(res.status, 0, res.stderr);
    }
  },
);

test(
  "launcher forwards SIGTERM to child process, exits 143 on signal death, and preserves numeric exit codes",
  { skip: process.platform === "win32" },
  async (t) => {
    // Case 1: child handles SIGTERM and terminates by signal -> exit 143, zero orphan PID.
    {
      const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-sigterm-"));
      t.after(() => fs.rmSync(work, { recursive: true, force: true }));
      const readyFile = path.join(work, "ready");
      const termFile = path.join(work, "received-sigterm");
      const { env } = installFakeBinary(
        t,
        `const fs = require("node:fs");
process.on("SIGTERM", () => {
  fs.writeFileSync(${JSON.stringify(termFile)}, "yes");
  process.removeAllListeners("SIGTERM");
  process.kill(process.pid, "SIGTERM");
});
fs.writeFileSync(${JSON.stringify(readyFile)}, String(process.pid));
setInterval(() => {}, 1000);
`,
      );

      const wrapper = spawn(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
        stdio: "pipe",
        env,
      });
      const deadline = Date.now() + 5000;
      while (!fs.existsSync(readyFile) && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 25));
      }
      assert.ok(fs.existsSync(readyFile), "child binary should start");
      const childPid = Number(fs.readFileSync(readyFile, "utf8"));
      t.after(() => {
        try {
          process.kill(childPid, "SIGKILL");
        } catch {}
      });

      wrapper.kill("SIGTERM");
      const exit = await new Promise((resolve) =>
        wrapper.once("exit", (code, signal) => resolve({ code, signal })),
      );
      assert.equal(exit.code, 143, `expected exit code 143, got ${JSON.stringify(exit)}`);
      assert.equal(fs.existsSync(termFile), true, "child must receive forwarded SIGTERM");
      assert.throws(() => process.kill(childPid, 0), { code: "ESRCH" });
    }

    // Case 2: child catches SIGTERM, writes its report, and exits with numeric code 0.
    {
      const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-sigterm-numeric-"));
      t.after(() => fs.rmSync(work, { recursive: true, force: true }));
      const readyFile = path.join(work, "ready");
      const { env } = installFakeBinary(
        t,
        `const fs = require("node:fs");
process.on("SIGTERM", () => process.exit(0));
fs.writeFileSync(${JSON.stringify(readyFile)}, String(process.pid));
setInterval(() => {}, 1000);
`,
      );
      const wrapper = spawn(process.execPath, [path.join(BIN_DIR, "fallow"), "check"], {
        stdio: "pipe",
        env,
      });
      const deadline = Date.now() + 5000;
      while (!fs.existsSync(readyFile) && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 25));
      }
      assert.ok(fs.existsSync(readyFile), "child binary should start");
      wrapper.kill("SIGTERM");
      const exit = await new Promise((resolve) =>
        wrapper.once("exit", (code, signal) => resolve({ code, signal })),
      );
      assert.equal(exit.code, 0, "numeric child exit code must be preserved");
    }
  },
);

test("childEnvironment passes the similar-code provider only to commands that use it", (t) => {
  const { childEnvironment } = require(RUN_BINARY);
  const previous = process.env.FALLOW_SIMILAR_CODE_PROVIDER;
  delete process.env.FALLOW_SIMILAR_CODE_PROVIDER;
  t.after(() => {
    if (previous === undefined) delete process.env.FALLOW_SIMILAR_CODE_PROVIDER;
    else process.env.FALLOW_SIMILAR_CODE_PROVIDER = previous;
  });
  const noTypeAware = () => undefined;
  const resolveProvider = () => "/verified/fallow-similar-code";
  const env = (args) =>
    childEnvironment("3.8.0", noTypeAware, undefined, { args, resolveProvider })
      .FALLOW_SIMILAR_CODE_PROVIDER;

  assert.equal(env(["similar-code", "status"]), "/verified/fallow-similar-code");
  assert.equal(env(["mcp-server"]), "/verified/fallow-similar-code");
  assert.equal(env(["dead-code"]), undefined);

  process.env.FALLOW_SIMILAR_CODE_PROVIDER = "/user/choice";
  assert.equal(env(["similar-code"]), "/user/choice");
});

// Under `bunx --bun` on Windows, `process.execPath` is `bun.exe`, and the
// type-aware companion needs Node.js (issue #6343).
test("typeAwareCommand picks a real node.exe on Windows under Bun", () => {
  const { typeAwareCommand } = require(RUN_BINARY);
  const links = {
    "C:\\Temp\\bun-node-1a2b\\node.exe": "C:\\Temp\\bun-node-1a2b\\node.exe",
    "C:\\Bun\\shim\\node.exe": "C:\\Bun\\bin\\bun.exe",
    "C:\\work\\app\\node_modules\\.bin\\node.exe": "C:\\work\\app\\node_modules\\.bin\\node.exe",
    "C:\\Program Files\\nodejs\\node.exe": "C:\\Program Files\\nodejs\\node.exe",
  };
  const realpath = (file) => {
    if (links[file] === undefined) throw new Error(`ENOENT: ${file}`);
    return links[file];
  };
  const pathValue = [
    "C:\\Temp\\bun-node-1a2b",
    "C:\\Bun\\shim",
    "C:\\work\\app\\node_modules\\.bin",
    "relative\\bin",
    "C:\\Missing",
    "C:\\Program Files\\nodejs",
  ].join(";");
  const options = {
    platform: "win32",
    execPath: "C:\\Bun\\bin\\bun.exe",
    pathValue,
    realpath,
  };

  assert.deepEqual(
    typeAwareCommand("C:\\pkg\\fallow-type-aware.mjs", { ...options, bunVersion: "1.4.5" }),
    {
      binary: "C:\\Program Files\\nodejs\\node.exe",
      script: "C:\\pkg\\fallow-type-aware.mjs",
    },
  );
  assert.equal(
    typeAwareCommand("C:\\pkg\\fallow-type-aware.mjs", {
      ...options,
      bunVersion: "1.4.5",
      pathValue: "C:\\Temp\\bun-node-1a2b",
    }).binary,
    "C:\\Bun\\bin\\bun.exe",
    "without another node.exe the companion runs under Bun and names it",
  );
  assert.equal(
    typeAwareCommand("C:\\pkg\\fallow-type-aware.mjs", {
      ...options,
      bunVersion: "1.4.5",
      pathValue: '"C:\\Program Files\\nodejs"',
    }).binary,
    "C:\\Program Files\\nodejs\\node.exe",
    "quoted Windows PATH entries are unquoted before resolution",
  );
  assert.equal(
    typeAwareCommand("C:\\pkg\\fallow-type-aware.mjs", {
      ...options,
      execPath: "C:\\Program Files\\nodejs\\node.exe",
      bunVersion: undefined,
    }).binary,
    "C:\\Program Files\\nodejs\\node.exe",
  );
});
