import { strict as assert } from "node:assert";
import { spawn } from "node:child_process";
import { copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const ACTION_DIR = resolve(TEST_DIR, "..");
const REPO_ROOT = resolve(ACTION_DIR, "..");
const require = createRequire(import.meta.url);
const { describeVerified } = require(join(REPO_ROOT, "npm", "fallow", "scripts", "run-binary.js"));
const INSTALL_SCRIPT = process.env.INSTALL_SCRIPT_UNDER_TEST
  ? resolve(process.cwd(), process.env.INSTALL_SCRIPT_UNDER_TEST)
  : join(ACTION_DIR, "scripts", "install.sh");
const VERIFY_RUNNER = join(ACTION_DIR, "scripts", "verify-installed.mjs");
const HANG_VERIFY_TIMEOUT_MS = 50;
const NORMAL_VERIFY_TIMEOUT_MS = 5_000;
const HARD_WATCHDOG_MS = 8_000;
const MOCK_VERSION = "4.9.9";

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
        INPUT_TYPE_AWARE: "false",
        ...extraEnv,
        FALLOW_ACTION_VERIFY_TIMEOUT_MS: String(verifyTimeoutMs),
        GITHUB_ACTION_PATH: harness.actionRoot,
        INPUT_ROOT: harness.projectRoot,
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
  assert.match(result.stdout, /Installed fallow 4\.9\.9/);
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
  assert.match(result.stdout, /Verification ran against fallow 4\.9\.9/);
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
  assert.match(result.stdout, /Installed fallow 4\.9\.9/);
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
  assert.match(result.stdout, /Installed fallow 4\.9\.9/);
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
    /::error::npm installed fallow 4\.9\.9, but the npm global bin folder .* does not contain a fallow command/,
  );
  assert.doesNotMatch(result.stdout, /unknown version/);
});

for (const major of [3, 5]) {
  test(`install.sh rejects major ${major} before analysis`, async (context) => {
    const harness = await createHarness(PASSING_VERIFIER);
    context.after(() => rm(harness.root, { force: true, recursive: true }));
    await writeExecutable(
      join(harness.globalBin, "fallow"),
      `#!/bin/sh\necho fallow ${major}.0.0\n`,
    );
    const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS);
    assert.equal(result.code, 2, result.stdout + result.stderr);
    assert.ok(result.stdout.includes(`Use fallow-rs/fallow@v${major}`));
  });
}

const writeVersionMock = async (binPath, body) => {
  await writeExecutable(
    binPath,
    `#!/bin/sh
if [ "$1" = "--version" ]; then
${body}
fi
printf 'unexpected fallow invocation: %s\\n' "$*" >&2
exit 1
`,
  );
};

test("install.sh accepts the two-line npm launcher --version output", async (context) => {
  const cases = [
    {
      label: "cache hit",
      verified: describeVerified(
        { ok: true, cached: true, sentinelPath: "/example/.fallow-verified" },
        MOCK_VERSION,
      ),
      eol: "\\n",
    },
    {
      label: "fresh sentinel with parentheses in Windows path",
      verified: describeVerified(
        { ok: true, sentinelPath: "C:\\Program Files (x86)\\fallow\\.fallow-verified" },
        MOCK_VERSION,
      ),
      eol: "\\r\\n",
    },
    {
      label: "skipped verification",
      verified: describeVerified(
        { ok: true, skipped: true, reason: "FALLOW_SKIP_BINARY_VERIFY is set" },
        MOCK_VERSION,
      ),
      eol: "\\n",
    },
    {
      label: "sentinel not persisted without version annotation",
      verified: describeVerified({ ok: true }, ""),
      eol: "\\n",
    },
    {
      label: "sentinel path containing legacy runner command marker",
      verified: describeVerified(
        { ok: true, sentinelPath: "/tmp/##[error]boom/.fallow-verified" },
        MOCK_VERSION,
      ),
      eol: "\\n",
    },
  ];
  for (const item of cases) {
    const harness = await createHarness(PASSING_VERIFIER);
    context.after(() => rm(harness.root, { force: true, recursive: true }));
    await writeVersionMock(
      join(harness.globalBin, "fallow"),
      `  printf 'fallow ${MOCK_VERSION}${item.eol}%s${item.eol}' ${JSON.stringify(item.verified)}\n  exit 0`,
    );
    const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS);
    assertWatchdogDidNotFire(result);
    assert.equal(result.code, 0, `${item.label}\n${result.stdout}\n${result.stderr}`);
    assert.match(result.stdout, /^Installed fallow 4\.9\.9$/m, item.label);
    assert.match(
      result.stdout,
      /^::stop-commands::([0-9a-f]+)\nverified: .+\n::\1::$/m,
      `${item.label}\n${result.stdout}`,
    );
    assert.ok(result.stdout.includes(item.verified), `${item.label}\n${result.stdout}`);
  }
});

for (const [version, expectedRef] of [
  ["3.59.1", "v3"],
  ["5.0.0", "v5"],
  ["99999999999999999999.0.0", "v5"],
]) {
  test(`install.sh reports the major-version diagnostic for two-line npm launcher ${version} output`, async (context) => {
    const harness = await createHarness(PASSING_VERIFIER);
    context.after(() => rm(harness.root, { force: true, recursive: true }));
    const verified = describeVerified(
      { ok: true, cached: true, sentinelPath: "/example/.fallow-verified" },
      version,
    );
    await writeVersionMock(
      join(harness.globalBin, "fallow"),
      `  printf 'fallow ${version}\\n%s\\n' ${JSON.stringify(verified)}\n  exit 0`,
    );
    const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS);
    assertWatchdogDidNotFire(result);
    assert.equal(result.code, 2, result.stdout + result.stderr);
    assert.match(
      result.stdout,
      new RegExp(
        `::error::Fallow Action v4 needs fallow 4\\.0\\.0 or later, found ${version.replaceAll(".", "\\.")}\\. Use fallow-rs/fallow@${expectedRef} or upgrade fallow\\.`,
      ),
    );
    assert.doesNotMatch(result.stdout, /Cannot read the installed Fallow version/);
    assert.doesNotMatch(result.stderr, /integer expression expected|out of range/i);
  });
}

test("install.sh rejects failing or malformed --version output", async (context) => {
  const badCases = [
    {
      label: "non-zero exit after valid version line",
      body: `  printf 'fallow ${MOCK_VERSION}\\n'\n  exit 1`,
    },
    { label: "empty stdout", body: "  exit 0" },
    { label: "leading blank line", body: `  printf '\\nfallow ${MOCK_VERSION}\\n'\n  exit 0` },
    { label: "trailing LF blank line", body: `  printf 'fallow ${MOCK_VERSION}\\n\\n'\n  exit 0` },
    {
      label: "trailing CRLF blank line",
      body: `  printf 'fallow ${MOCK_VERSION}\\r\\n\\r\\n'\n  exit 0`,
    },
    { label: "non-semver version", body: "  printf 'fallow 4.0\\n'\n  exit 0" },
    { label: "leading zero major", body: "  printf 'fallow 04.9.9\\n'\n  exit 0" },
    { label: "malformed prerelease dots", body: "  printf 'fallow 4.1.2-..\\n'\n  exit 0" },
    {
      label: "unexpected second line",
      body: `  printf 'fallow ${MOCK_VERSION}\\ngarbage\\n'\n  exit 0`,
    },
    {
      label: "embedded CR in verified line",
      body: `  printf 'fallow ${MOCK_VERSION}\\nverified: yes (ok\\r::error::injected)\\n'\n  exit 0`,
    },
    {
      label: "arbitrary signing annotation",
      body: `  printf 'fallow ${MOCK_VERSION}\\nverified: yes (sentinel /tmp/s); fallow ${MOCK_VERSION} tampered\\n'\n  exit 0`,
    },
    {
      label: "failed verification status line",
      body: `  printf 'fallow ${MOCK_VERSION}\\nverified: no (sig-invalid)\\n'\n  exit 0`,
    },
    {
      label: "empty verified detail",
      body: `  printf 'fallow ${MOCK_VERSION}\\nverified: yes ()\\n'\n  exit 0`,
    },
    {
      label: "extra third line",
      body: `  printf 'fallow ${MOCK_VERSION}\\nverified: yes (sentinel /tmp/s)\\nextra\\n'\n  exit 0`,
    },
    {
      label: "blank middle line",
      body: `  printf 'fallow ${MOCK_VERSION}\\n\\nverified: yes (sentinel /tmp/s)\\n'\n  exit 0`,
    },
  ];
  for (const item of badCases) {
    const harness = await createHarness(PASSING_VERIFIER);
    context.after(() => rm(harness.root, { force: true, recursive: true }));
    await writeVersionMock(join(harness.globalBin, "fallow"), item.body);
    const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS);
    assertWatchdogDidNotFire(result);
    assert.equal(result.code, 2, `${item.label}\n${result.stdout}\n${result.stderr}`);
    assert.match(
      result.stdout,
      /::error::Cannot read the installed Fallow version\. Install Fallow 4\./,
      item.label,
    );
    assert.doesNotMatch(result.stdout, /::error::injected/, item.label);
  }
});

for (const { label, cliVersion, manifestVersion } of [
  { label: "manifest matches CLI", cliVersion: MOCK_VERSION, manifestVersion: MOCK_VERSION },
  { label: "manifest missing", cliVersion: MOCK_VERSION, manifestVersion: null },
  { label: "stale manifest differs from CLI", cliVersion: MOCK_VERSION, manifestVersion: "4.9.8" },
  {
    label: "prerelease hyphenated suffix",
    cliVersion: "4.1.2-rc-hotfix.1",
    manifestVersion: "4.1.2-rc-hotfix.1",
  },
  { label: "build metadata suffix", cliVersion: "4.1.2+ci.7", manifestVersion: "4.1.2+ci.7" },
]) {
  test(`install.sh provisions the exact-version sidecar with two-line npm launcher output (${label})`, async (context) => {
    const harness = await createHarness(PASSING_VERIFIER);
    context.after(() => rm(harness.root, { force: true, recursive: true }));
    const sidecarInstallLog = join(harness.root, "npm-install.log");
    const githubEnv = join(harness.root, "github-env");
    const runnerTemp = join(harness.root, "runner-temp");
    await mkdir(runnerTemp, { recursive: true });
    await writeFile(githubEnv, "");
    if (manifestVersion === null) {
      await rm(join(harness.globalRoot, "fallow", "package.json"));
    } else {
      await writeFile(
        join(harness.globalRoot, "fallow", "package.json"),
        `${JSON.stringify({ name: "fallow", version: manifestVersion })}\n`,
      );
    }
    const verified = describeVerified(
      { ok: true, cached: true, sentinelPath: "/example/.fallow-verified" },
      cliVersion,
    );
    await writeVersionMock(
      join(harness.globalBin, "fallow"),
      `  printf 'fallow ${cliVersion}\\n%s\\n' ${JSON.stringify(verified)}\n  exit 0`,
    );
    await writeExecutable(
      join(harness.binDir, "npm"),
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
  printf '%s\\n' "$*" >> "$MOCK_NPM_LOG"
  if [ "$2" = "--prefix" ]; then
    tool_dir="$3"
    pkg="$5"
    version="\${pkg#fallow-type-aware@}"
    mkdir -p "$tool_dir/node_modules/fallow-type-aware"
    printf '#!/usr/bin/env node\\n' > "$tool_dir/node_modules/fallow-type-aware/fallow-type-aware.mjs"
    chmod +x "$tool_dir/node_modules/fallow-type-aware/fallow-type-aware.mjs"
    printf '{"name":"fallow-type-aware","version":"%s"}\\n' "$version" > "$tool_dir/node_modules/fallow-type-aware/package.json"
  fi
  exit 0
fi
printf 'unexpected npm invocation: %s\\n' "$*" >&2
exit 1
`,
    );

    const result = await runInstall(harness, NORMAL_VERIFY_TIMEOUT_MS, {
      FALLOW_VERSION: "^4",
      GITHUB_ENV: githubEnv,
      INPUT_TYPE_AWARE: "true",
      MOCK_NPM_LOG: sidecarInstallLog,
      RUNNER_TEMP: runnerTemp,
    });
    assertWatchdogDidNotFire(result);
    assert.equal(result.code, 0, `${result.stdout}\n${result.stderr}`);
    assert.ok(result.stdout.includes(`Installed fallow ${cliVersion}`), result.stdout);
    assert.ok(
      result.stdout.includes(`Installed fallow-type-aware ${cliVersion} sidecar`),
      result.stdout,
    );
    const npmLog = await readFile(sidecarInstallLog, "utf8");
    assert.ok(
      npmLog.includes(`--ignore-scripts fallow-type-aware@${cliVersion}`),
      `expected ${cliVersion} in npm log:\n${npmLog}`,
    );
    const envContents = await readFile(githubEnv, "utf8");
    assert.match(envContents, /FALLOW_TYPE_AWARE_BIN=.*fallow-type-aware\.mjs/);
    assert.match(envContents, /FALLOW_TYPE_AWARE_BIN_SOURCE=github-action/);
  });
}
