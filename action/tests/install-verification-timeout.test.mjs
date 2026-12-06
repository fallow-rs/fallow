import { strict as assert } from "node:assert";
import { spawn } from "node:child_process";
import { copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const ACTION_DIR = resolve(TEST_DIR, "..");
const INSTALL_SCRIPT = process.env.INSTALL_SCRIPT_UNDER_TEST
  ? resolve(process.cwd(), process.env.INSTALL_SCRIPT_UNDER_TEST)
  : join(ACTION_DIR, "scripts", "install.sh");
const VERIFY_RUNNER = join(ACTION_DIR, "scripts", "verify-installed.mjs");
const HANG_VERIFY_TIMEOUT_MS = 50;
const NORMAL_VERIFY_TIMEOUT_MS = 5_000;
const HARD_WATCHDOG_MS = 8_000;
const MOCK_VERSION = "9.9.9";

const writeExecutable = async (path, contents) => {
  await writeFile(path, contents, { mode: 0o755 });
};

const FALLOW_MOCK = `#!/bin/sh
if [ "$1" = "--version" ]; then
  printf 'fallow ${MOCK_VERSION}\\n'
  exit 0
fi
printf 'unexpected fallow invocation: %s\\n' "$*" >&2
exit 1
`;

// The mock fallow always sits in the npm global bin folder, as after a real
// `npm install -g`. The layout decides what PATH holds:
// - "global": the npm global bin folder is on PATH (actions/setup-node).
// - "off-path": the folder is not on PATH, which pnpm/setup gives (#5242).
// - "shadowed": a different fallow comes first on PATH, and the folder does not.
const createHarness = async (verifyModule, { layout = "global" } = {}) => {
  const root = await mkdtemp(join(tmpdir(), "fallow-action-verify-"));
  const actionRoot = join(root, "action-root");
  const binDir = join(root, "bin");
  const globalPrefix = join(root, "global");
  const globalBin = join(globalPrefix, "bin");
  const globalRoot = join(globalPrefix, "node_modules");
  const projectRoot = join(root, "project");
  const verifyScript = join(actionRoot, "npm", "fallow", "scripts", "verify-binary.js");
  const verifyRunner = join(actionRoot, "action", "scripts", "verify-installed.mjs");

  await Promise.all([
    mkdir(dirname(verifyScript), { recursive: true }),
    mkdir(dirname(verifyRunner), { recursive: true }),
    mkdir(join(globalRoot, "fallow"), { recursive: true }),
    mkdir(projectRoot, { recursive: true }),
    mkdir(binDir, { recursive: true }),
    mkdir(globalBin, { recursive: true }),
  ]);
  await Promise.all([
    writeFile(verifyScript, verifyModule),
    writeFile(
      join(globalRoot, "fallow", "package.json"),
      `${JSON.stringify({ name: "fallow", version: MOCK_VERSION })}\n`,
    ),
    writeExecutable(
      join(binDir, "npm"),
      `#!/bin/sh
if [ "$1" = "root" ] && [ "$2" = "-g" ]; then
  printf '%s\\n' "$MOCK_GLOBAL_ROOT"
  exit 0
fi
if [ "$1" = "prefix" ] && [ "$2" = "-g" ]; then
  printf '%s\\n' "$MOCK_GLOBAL_PREFIX"
  exit 0
fi
if [ "$1" = "install" ]; then
  exit 0
fi
printf 'unexpected npm invocation: %s\\n' "$*" >&2
exit 1
`,
    ),
    writeExecutable(join(globalBin, "fallow"), FALLOW_MOCK),
  ]);
  if (layout === "shadowed") {
    await writeExecutable(join(binDir, "fallow"), "#!/bin/sh\nprintf 'fallow 1.0.0\\n'\n");
  }

  // The test PATH holds only this folder and the system folders, so a fallow
  // that the host installed cannot answer for the mock.
  await symlink(process.execPath, join(binDir, "node"));

  // origin/main has no runner yet and ignores this path. The fixed install
  // script requires the production runner, so copy it when it exists.
  try {
    await copyFile(VERIFY_RUNNER, verifyRunner);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }

  const path = [binDir, ...(layout === "global" ? [globalBin] : []), "/usr/bin", "/bin"].join(":");
  return { actionRoot, binDir, globalBin, globalPrefix, globalRoot, path, projectRoot, root };
};

const killProcessGroup = (child) => {
  if (child.pid === undefined) return;
  try {
    process.kill(-child.pid, "SIGKILL");
  } catch {
    child.kill("SIGKILL");
  }
};

const runInstall = (harness, verifyTimeoutMs = NORMAL_VERIFY_TIMEOUT_MS, extraEnv = {}) =>
  new Promise((resolveRun, rejectRun) => {
    const child = spawn("bash", [INSTALL_SCRIPT], {
      detached: true,
      env: {
        ...process.env,
        FALLOW_VERSION: MOCK_VERSION,
        ...extraEnv,
        FALLOW_ACTION_VERIFY_TIMEOUT_MS: String(verifyTimeoutMs),
        GITHUB_ACTION_PATH: harness.actionRoot,
        INPUT_ROOT: harness.projectRoot,
        INPUT_TYPE_AWARE: "false",
        MOCK_GLOBAL_PREFIX: harness.globalPrefix,
        MOCK_GLOBAL_ROOT: harness.globalRoot,
        NODE_ENV: "test",
        PATH: harness.path,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    let watchdogFired = false;

    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });

    const watchdog = setTimeout(() => {
      watchdogFired = true;
      killProcessGroup(child);
    }, HARD_WATCHDOG_MS);

    child.once("error", (error) => {
      clearTimeout(watchdog);
      rejectRun(error);
    });
    child.once("close", (code, signal) => {
      clearTimeout(watchdog);
      resolveRun({ code, signal, stderr, stdout, watchdogFired });
    });
  });

const assertWatchdogDidNotFire = (result) => {
  assert.equal(
    result.watchdogFired,
    false,
    `install.sh exceeded its ${HARD_WATCHDOG_MS}ms test watchdog; the verifier may be unsupervised\n${result.stdout}\n${result.stderr}`,
  );
};

test("install.sh bounds a verifier that never settles", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
process.on("SIGTERM", () => {});
const verifyInstalled = () => new Promise(() => {
  setInterval(() => {}, 1_000);
});
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness, HANG_VERIFY_TIMEOUT_MS);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 124, `${result.stdout}\n${result.stderr}`);
  assert.match(
    `${result.stdout}\n${result.stderr}`,
    /::error::fallow binary verification timed out after 50ms; the verifier process was terminated/,
  );
});

test("install.sh keeps the successful verification path at status zero", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({
  ok: true,
  package: "fallow-test-binary",
  skipped: false,
  version: "${MOCK_VERSION}",
});
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /Verified Ed25519 signatures and SHA-256 digests on fallow binaries/);
  assert.match(result.stdout, /Installed fallow fallow 9\.9\.9/);
});

test("install.sh names both signatures when the verifier checked ML-DSA-65", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({
  ok: true,
  package: "fallow-test-binary",
  version: "${MOCK_VERSION}",
  mldsa65: "verified",
});
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.match(
    result.stdout,
    /Verified Ed25519 and ML-DSA-65 signatures and SHA-256 digests on fallow binaries/,
  );
  assert.doesNotMatch(result.stdout, /::warning::/);
});

test("install.sh allows a missing ML-DSA-65 signature only for an explicit version input of 3.53.0 or older", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async (opts) => {
  console.log("ALLOW_MISSING_MLDSA=" + String(Boolean(opts && opts.allowMissingMldsa)));
  return {
    ok: true,
    package: "fallow-test-binary",
    version: "${MOCK_VERSION}",
    mldsa65: opts && opts.allowMissingMldsa ? "not-present" : "verified",
  };
};
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  for (const version of ["3.53.0", "3.52.9", "2.77.0"]) {
    const allowed = await runInstall(harness, undefined, { FALLOW_VERSION: version });
    assertWatchdogDidNotFire(allowed);
    assert.equal(allowed.code, 0, `${version}: ${allowed.stdout}\n${allowed.stderr}`);
    assert.match(allowed.stdout, /ALLOW_MISSING_MLDSA=true/, version);
  }

  for (const version of ["", "latest", "3.53.1", "3.54.0", "^3.53.0", "3.53.0-rc.1"]) {
    const required = await runInstall(harness, undefined, { FALLOW_VERSION: version });
    assertWatchdogDidNotFire(required);
    assert.equal(required.code, 0, `${version}: ${required.stdout}\n${required.stderr}`);
    assert.match(required.stdout, /ALLOW_MISSING_MLDSA=false/, version);
  }
});

test("install.sh allows a missing ML-DSA-65 signature for an exact pin of 3.53.0 or older in package.json", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async (opts) => {
  console.log("ALLOW_MISSING_MLDSA=" + String(Boolean(opts && opts.allowMissingMldsa)));
  return { ok: true, package: "fallow-test-binary", version: "${MOCK_VERSION}", mldsa65: "verified" };
};
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const cases = [
    ["3.53.0", true],
    ["3.40.2", true],
    ["^3.53.0", false],
    ["3.54.0", false],
  ];
  for (const [spec, allowed] of cases) {
    await writeFile(
      join(harness.projectRoot, "package.json"),
      `${JSON.stringify({ devDependencies: { fallow: spec } })}\n`,
    );
    const result = await runInstall(harness, undefined, { FALLOW_VERSION: "" });
    assertWatchdogDidNotFire(result);
    assert.equal(result.code, 0, `${spec}: ${result.stdout}\n${result.stderr}`);
    assert.match(result.stdout, new RegExp(`ALLOW_MISSING_MLDSA=${allowed}`), spec);
  }
});

test("install.sh keeps the skipped verification path at status zero", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({ ok: true, skipped: true });
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /::warning::Binary verification skipped because/);
});

test("install.sh preserves a verifier failure", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({
  binary: "/tmp/fallow",
  code: "sig-invalid",
  message: "test signature mismatch",
  ok: false,
});
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 1, `${result.stdout}\n${result.stderr}`);
  assert.match(
    `${result.stdout}\n${result.stderr}`,
    /::error::fallow binary verification failed \/tmp\/fallow \(sig-invalid\): test signature mismatch/,
  );
  assert.match(result.stdout, /Verification ran against fallow 9\.9\.9/);
});

test("install.sh escapes the verification failure context", async (context) => {
  const harness = await createHarness(`
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({
  binary: "/tmp/fallow",
  code: "sig-invalid",
  message: "test signature mismatch",
  ok: false,
});
module.exports = { SKIP_ENV, verifyInstalled };
`);
  context.after(() => rm(harness.root, { force: true, recursive: true }));

  const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS, {
    GITHUB_ACTION_REF: "v3%\r\n::error::injected",
  });
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 1, `${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /The Action ref \(v3%25%0D%0A::error::injected\)/);
  assert.doesNotMatch(result.stdout, /^::error::injected/m);
});

const PASSING_VERIFIER = `
const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";
const verifyInstalled = async () => ({
  ok: true,
  package: "fallow-test-binary",
  skipped: false,
  version: "${MOCK_VERSION}",
});
module.exports = { SKIP_ENV, verifyInstalled };
`;

test("install.sh puts the npm global bin folder on PATH when fallow is not on it", async (context) => {
  const harness = await createHarness(PASSING_VERIFIER, { layout: "off-path" });
  context.after(() => rm(harness.root, { force: true, recursive: true }));
  const githubPath = join(harness.root, "github-path");
  await writeFile(githubPath, "");

  const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS, { GITHUB_PATH: githubPath });
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /Installed fallow fallow 9\.9\.9/);
  assert.equal(await readFile(githubPath, "utf8"), `${harness.globalBin}\n`);
});

test("install.sh leaves GITHUB_PATH alone when fallow is already on PATH", async (context) => {
  const harness = await createHarness(PASSING_VERIFIER);
  context.after(() => rm(harness.root, { force: true, recursive: true }));
  const githubPath = join(harness.root, "github-path");
  await writeFile(githubPath, "");

  const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS, { GITHUB_PATH: githubPath });
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.equal(await readFile(githubPath, "utf8"), "");
});

test("install.sh puts the npm global bin folder first when another fallow is on PATH", async (context) => {
  const harness = await createHarness(PASSING_VERIFIER, { layout: "shadowed" });
  context.after(() => rm(harness.root, { force: true, recursive: true }));
  const githubPath = join(harness.root, "github-path");
  await writeFile(githubPath, "");

  const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS, { GITHUB_PATH: githubPath });
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /Installed fallow fallow 9\.9\.9/);
  assert.equal(await readFile(githubPath, "utf8"), `${harness.globalBin}\n`);
});

test("install.sh fails at install time when npm installed no fallow command", async (context) => {
  const harness = await createHarness(PASSING_VERIFIER, { layout: "off-path" });
  context.after(() => rm(harness.root, { force: true, recursive: true }));
  await rm(join(harness.globalBin, "fallow"));

  const result = await runInstall(harness);
  assertWatchdogDidNotFire(result);
  assert.equal(result.code, 1, `${result.stdout}\n${result.stderr}`);
  assert.match(
    result.stdout,
    /::error::npm installed fallow 9\.9\.9, but the npm global bin folder .* does not contain a fallow command/,
  );
  assert.doesNotMatch(result.stdout, /unknown version/);
});
