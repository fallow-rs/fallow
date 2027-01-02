const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { ensureVerified, SENTINEL_SCHEMA_VERSION, _resetWarningState } = require("./lazy-verify");
const { SENTINEL_FILENAME, packageIdToFilename } = require("./sentinel-path");
const {
  _verifyWithKey,
  _verifyWithKeys,
  binaryTargetsForPlatform,
  SKIP_ENV,
} = require("./verify-binary");

// ---- shared fixtures ------------------------------------------------------

const DEFAULT_PLATFORM = "linux";
const DEFAULT_PACKAGE_NAME = "@fallow-cli/test-platform";

function makeKeypair() {
  const { privateKey, publicKey } = crypto.generateKeyPairSync("ed25519");
  const spki = publicKey.export({ format: "der", type: "spki" });
  const rawPub = spki.subarray(spki.length - 32);
  return { privateKey, rawPub };
}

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

function packageNameForPlatform(platform) {
  return platform === "win32" ? "@fallow-cli/win32-x64-msvc" : DEFAULT_PACKAGE_NAME;
}

function binaryNames(platform) {
  const ext = platform === "win32" ? ".exe" : "";
  return [`fallow${ext}`];
}

function computeDigestsForDir(dir, platform) {
  const out = {};
  for (const base of binaryNames(platform)) {
    const full = path.join(dir, base);
    out[base] = "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(full)).digest("hex");
  }
  return out;
}

function mkPlatformDir(privateKey, options) {
  const opts = options || {};
  const platform = opts.platform || DEFAULT_PLATFORM;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-lazy-test-"));
  for (const base of binaryNames(platform)) {
    const binaryPath = path.join(dir, base);
    const content = Buffer.from(`mock ${base}`);
    fs.writeFileSync(binaryPath, content);
    if (opts.skipSigFor === base) continue;
    const sig = crypto.sign(null, content, privateKey);
    if (opts.corruptSigFor === base) sig[0] ^= 0xff;
    fs.writeFileSync(`${binaryPath}.sig`, sig);
  }
  fs.writeFileSync(
    path.join(dir, "package.json"),
    JSON.stringify({
      name: opts.packageName || packageNameForPlatform(platform),
      version: opts.version || "2.81.0",
      fallowDigests: opts.skipDigests ? undefined : computeDigestsForDir(dir, platform),
    }),
  );
  return dir;
}

function cleanup(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
}

function captureStderr(t) {
  const lines = [];
  // lazy-verify writes diagnostics to fd 2 with fs.writeSync (issue #3276).
  const original = fs.writeSync;
  fs.writeSync = (fd, chunk, ...rest) => {
    if (fd !== 2) return original(fd, chunk, ...rest);
    lines.push(typeof chunk === "string" ? chunk : chunk.toString("utf8"));
    return chunk.length;
  };
  t.after(() => {
    fs.writeSync = original;
  });
  return { lines };
}

function setupCacheRoot(t) {
  const cacheRoot = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-lazy-cache-"));
  t.after(() => cleanup(cacheRoot));
  return cacheRoot;
}

function verifiedWithKey(rawPub) {
  return (binaryPath) => {
    const result = _verifyWithKey(binaryPath, rawPub);
    return result.ok ? { ...result, mldsa65: "verified" } : result;
  };
}

function baseInput(dir, rawPub, cacheRoot, extras) {
  const manifestPath = path.join(dir, "package.json");
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  const extraOpts = extras || {};
  const extraEnv = extraOpts.env || {};
  return {
    platformPkgDir: dir,
    packageName: manifest.name,
    manifestPath,
    verifyFn: verifiedWithKey(rawPub),
    ed25519PublicKey: rawPub,
    platform: DEFAULT_PLATFORM,
    ...extraOpts,
    env: { FALLOW_VERIFY_CACHE_DIR: cacheRoot, ...extraEnv },
  };
}

// ---- happy path: cache miss then cache hit --------------------------------

test("ensureVerified verifies on cache miss and writes the sentinel to the user cache", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, true);
  assert.equal(result.cached, false);
  assert.equal(
    result.sentinelPath,
    path.join(cacheRoot, packageIdToFilename(DEFAULT_PACKAGE_NAME, dir)),
  );
  assert.equal(fs.existsSync(path.join(dir, SENTINEL_FILENAME)), false);

  const sentinel = JSON.parse(fs.readFileSync(result.sentinelPath, "utf8"));
  assert.equal(sentinel.schemaVersion, SENTINEL_SCHEMA_VERSION);
  assert.equal(sentinel.packageVersion, "2.81.0");
  assert.equal(sentinel.packageName, "@fallow-cli/test-platform");
  assert.equal(sentinel.mldsa65, "verified");
  assert.equal(Object.keys(sentinel.binaries).length, 1);
});

test("ensureVerified verifies and caches a win32 executable on any host", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey, { platform: "win32" });
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));
  const input = baseInput(dir, rawPub, cacheRoot, { platform: "win32" });

  const verified = ensureVerified(input);
  assert.equal(verified.ok, true);
  assert.equal(verified.cached, false);
  const sentinel = JSON.parse(fs.readFileSync(verified.sentinelPath, "utf8"));
  assert.deepEqual(Object.keys(sentinel.binaries), ["fallow.exe"]);

  const cached = ensureVerified({
    ...input,
    verifyFn: () => assert.fail("full signature verification must not run on a cache hit"),
  });
  assert.equal(cached.ok, true);
  assert.equal(cached.cached, true);
});

test("sentinel records the same binaries that verify-binary verifies", (t) => {
  const cases = [
    { platform: "linux", platformId: "linux-x64-gnu" },
    { platform: "win32", platformId: "win32-x64-msvc" },
  ];
  for (const { platform, platformId } of cases) {
    _resetWarningState();
    const { privateKey, rawPub } = makeKeypair();
    const dir = mkPlatformDir(privateKey, { platform });
    const cacheRoot = setupCacheRoot(t);
    t.after(() => cleanup(dir));
    const input = baseInput(dir, rawPub, cacheRoot, { platform });

    const result = ensureVerified(input);
    assert.equal(result.ok, true);
    const sentinel = JSON.parse(fs.readFileSync(result.sentinelPath, "utf8"));
    const verified = binaryTargetsForPlatform(platformId).map((target) => target.binary);
    assert.deepEqual(Object.keys(sentinel.binaries), verified);
  }
});

test("ensureVerified returns cached:true on a valid sentinel", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  ensureVerified(baseInput(dir, rawPub, cacheRoot));

  let verifyCallCount = 0;
  const result = ensureVerified(
    baseInput(dir, rawPub, cacheRoot, {
      verifyFn: (p) => {
        verifyCallCount += 1;
        return verifiedWithKey(rawPub)(p);
      },
    }),
  );
  assert.equal(result.ok, true);
  assert.equal(result.cached, true);
  assert.equal(verifyCallCount, 0, "full sig verify should NOT have run on a cache hit");
});

// ---- cache invalidation modes ---------------------------------------------

test("ensureVerified invalidates sentinel on mtime drift", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  ensureVerified(baseInput(dir, rawPub, cacheRoot));

  // Bump the mtime of one binary; sentinel should now be stale.
  const newTime = new Date(Date.now() + 10_000);
  fs.utimesSync(path.join(dir, binaryNames(DEFAULT_PLATFORM)[0]), newTime, newTime);

  let verifyCallCount = 0;
  const result = ensureVerified(
    baseInput(dir, rawPub, cacheRoot, {
      verifyFn: (p) => {
        verifyCallCount += 1;
        return verifiedWithKey(rawPub)(p);
      },
    }),
  );
  assert.equal(result.ok, true);
  assert.equal(result.cached, false);
  assert.equal(
    verifyCallCount,
    binaryNames(DEFAULT_PLATFORM).length,
    "verify should rerun for every shipped binary",
  );
});

test("ensureVerified invalidates sentinel on packageVersion drift", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  ensureVerified(baseInput(dir, rawPub, cacheRoot));

  const manifest = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8"));
  manifest.version = "2.81.1";
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(manifest));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.cached, false);
});

test("ensureVerified invalidates sentinel on packageName drift", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const input = baseInput(dir, rawPub, cacheRoot);
  const verified = ensureVerified(input);
  assert.equal(verified.ok, true);
  assert.equal(ensureVerified(input).cached, true);

  const sentinel = JSON.parse(fs.readFileSync(verified.sentinelPath, "utf8"));
  sentinel.packageName = "@fallow-cli/wrong-name";
  fs.writeFileSync(verified.sentinelPath, JSON.stringify(sentinel));

  const reverified = ensureVerified(input);
  assert.equal(reverified.ok, true);
  assert.equal(reverified.cached, false);
});

test("ensureVerified invalidates sentinel on malformed JSON", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const first = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  fs.writeFileSync(first.sentinelPath, "not-json-at-all");

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.cached, false);
});

test("ensureVerified invalidates sentinel on schemaVersion drift", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const first = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  const data = JSON.parse(fs.readFileSync(first.sentinelPath, "utf8"));
  data.schemaVersion = 999;
  fs.writeFileSync(first.sentinelPath, JSON.stringify(data));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.cached, false);
});

test("ensureVerified rejects a sentinel whose mldsa65 field is null", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const first = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  const data = JSON.parse(fs.readFileSync(first.sentinelPath, "utf8"));
  data.mldsa65 = null;
  fs.writeFileSync(first.sentinelPath, JSON.stringify(data));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, true);
  assert.equal(result.cached, false);
});

// ---- failure modes --------------------------------------------------------

test("ensureVerified returns sig-invalid on a tampered signature", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey, { corruptSigFor: binaryNames(DEFAULT_PLATFORM)[0] });
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.binary, /fallow/);
  assert.equal(
    fs.existsSync(path.join(cacheRoot, packageIdToFilename(DEFAULT_PACKAGE_NAME, dir))),
    false,
  );
});

test("ensureVerified returns digest-unavailable on a pre-#597 manifest", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey, { skipDigests: true });
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-unavailable");
  assert.match(result.message, /predates fallow 2\.78\.1/);
  assert.match(result.message, new RegExp(SKIP_ENV));
});

// ---- cache-dir cascade ----------------------------------------------------

test("ensureVerified honors FALLOW_VERIFY_CACHE_DIR", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, true);
  assert.equal(result.cached, false);
  assert.match(result.sentinelPath, new RegExp(cacheRoot.replace(/\\/g, "\\\\")));
});

test("ensureVerified emits a single warning when no sentinel location is writable", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  const stderr = captureStderr(t);
  t.after(() => cleanup(dir));
  const input = {
    ...baseInput(dir, rawPub, cacheRoot),
    homedir: undefined,
    isWritable: () => false,
  };

  const result = ensureVerified(input);
  assert.equal(result.sentinelPath, null);
  const warnings = stderr.lines.filter((line) => line.includes("no writable cache location"));
  assert.equal(warnings.length, 1);

  ensureVerified(input);
  const repeatedWarnings = stderr.lines.filter((line) =>
    line.includes("no writable cache location"),
  );
  assert.equal(repeatedWarnings.length, 1);
});

// ---- FALLOW_SKIP_BINARY_VERIFY -------------------------------------------

test("ensureVerified short-circuits when FALLOW_SKIP_BINARY_VERIFY is set", () => {
  _resetWarningState();
  const result = ensureVerified({
    platformPkgDir: "/this/path/does/not/exist",
    packageName: "@fallow-cli/x",
    manifestPath: "/also/missing",
    env: { [SKIP_ENV]: "1" },
  });
  assert.equal(result.ok, true);
  assert.equal(result.skipped, true);
  assert.match(result.reason, new RegExp(SKIP_ENV));
});

// ---- FALLOW_VERIFY_LOG ----------------------------------------------------

test("ensureVerified emits one stderr line per outcome when FALLOW_VERIFY_LOG=1", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const stderr = captureStderr(t);
  ensureVerified(baseInput(dir, rawPub, cacheRoot, { env: { FALLOW_VERIFY_LOG: "1" } }));
  ensureVerified(baseInput(dir, rawPub, cacheRoot, { env: { FALLOW_VERIFY_LOG: "1" } }));

  const logs = stderr.lines.filter((l) => l.startsWith("fallow-verify "));
  assert.equal(logs.length, 2);
  assert.match(logs[0], /outcome=ok cache=miss/);
  assert.match(logs[1], /outcome=ok cache=hit/);
});

test("ensureVerified does not log when FALLOW_VERIFY_LOG is unset", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const stderr = captureStderr(t);
  ensureVerified(baseInput(dir, rawPub, cacheRoot));
  const logs = stderr.lines.filter((l) => l.startsWith("fallow-verify "));
  assert.equal(logs.length, 0);
});

// ---- concurrency ----------------------------------------------------------

test("ensureVerified is idempotent under concurrent first-runs", async (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const calls = await Promise.all([
    Promise.resolve().then(() => ensureVerified(baseInput(dir, rawPub, cacheRoot))),
    Promise.resolve().then(() => ensureVerified(baseInput(dir, rawPub, cacheRoot))),
    Promise.resolve().then(() => ensureVerified(baseInput(dir, rawPub, cacheRoot))),
  ]);

  for (const r of calls) assert.equal(r.ok, true);
  const sentinelPath = path.join(cacheRoot, packageIdToFilename(DEFAULT_PACKAGE_NAME, dir));
  const sentinel = JSON.parse(fs.readFileSync(sentinelPath, "utf8"));
  assert.equal(sentinel.schemaVersion, SENTINEL_SCHEMA_VERSION);
  assert.equal(sentinel.packageName, "@fallow-cli/test-platform");

  const files = fs.readdirSync(cacheRoot);
  const tmps = files.filter((f) => f.includes(".tmp"));
  assert.deepEqual(tmps, [], "no leftover temp files from concurrent writes");
});

// ---- forgery and single-read security regression tests --------------------

test("ensureVerified ignores a forged .fallow-verified file planted in platformPkgDir", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey, { corruptSigFor: "fallow" });
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const binPath = path.join(dir, "fallow");
  const stat = fs.statSync(binPath);
  const sha = crypto.createHash("sha256").update(fs.readFileSync(binPath)).digest("hex");
  fs.writeFileSync(
    path.join(dir, SENTINEL_FILENAME),
    JSON.stringify({
      schemaVersion: SENTINEL_SCHEMA_VERSION,
      verifiedAt: new Date().toISOString(),
      packageVersion: "2.81.0",
      packageName: DEFAULT_PACKAGE_NAME,
      platformPkgDir: dir,
      binaries: { fallow: { mtimeMs: stat.mtimeMs, sha256: sha } },
      mldsa65: "verified",
    }),
  );

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
});

test("ensureVerified rejects a forged sentinel in FALLOW_VERIFY_CACHE_DIR when binary fails Ed25519", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const binPath = path.join(dir, "fallow");
  const tampered = Buffer.from("attacker-replaced binary");
  fs.writeFileSync(binPath, tampered);
  const stat = fs.statSync(binPath);
  const tamperedSha = crypto.createHash("sha256").update(tampered).digest("hex");

  const sentinelPath = path.join(cacheRoot, packageIdToFilename(DEFAULT_PACKAGE_NAME, dir));
  fs.writeFileSync(
    sentinelPath,
    JSON.stringify({
      schemaVersion: SENTINEL_SCHEMA_VERSION,
      verifiedAt: new Date().toISOString(),
      packageVersion: "2.81.0",
      packageName: DEFAULT_PACKAGE_NAME,
      platformPkgDir: dir,
      binaries: { fallow: { mtimeMs: stat.mtimeMs, sha256: tamperedSha } },
      mldsa65: "verified",
    }),
  );

  const result = ensureVerified(baseInput(dir, rawPub, cacheRoot));
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
});

test("ensureVerified reads the binary only once on a cache miss", (t) => {
  _resetWarningState();
  const signer = makeDualSigner();
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-lazy-single-read-"));
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  const binPath = path.join(dir, "fallow");
  const content = Buffer.from("single-read binary payload");
  fs.writeFileSync(binPath, content);
  fs.writeFileSync(`${binPath}.sig`, signer.signEd25519(content));
  fs.writeFileSync(`${binPath}.mldsa65.sig`, signer.signMldsa65(content));
  const sha = crypto.createHash("sha256").update(content).digest("hex");
  const manifestPath = path.join(dir, "package.json");
  fs.writeFileSync(
    manifestPath,
    JSON.stringify({
      name: DEFAULT_PACKAGE_NAME,
      version: "4.0.0",
      fallowDigests: { fallow: `sha256:${sha}` },
    }),
  );

  let binaryReads = 0;
  const origReadFileSync = fs.readFileSync;
  t.mock.method(fs, "readFileSync", (target, ...args) => {
    if (target === binPath) binaryReads += 1;
    return origReadFileSync.call(fs, target, ...args);
  });

  const result = ensureVerified({
    platformPkgDir: dir,
    packageName: DEFAULT_PACKAGE_NAME,
    manifestPath,
    platform: DEFAULT_PLATFORM,
    env: { FALLOW_VERIFY_CACHE_DIR: cacheRoot },
    ed25519PublicKey: signer.keys.ed25519,
    verifyFn: (p, version) => _verifyWithKeys(p, signer.keys, version),
  });
  assert.equal(result.ok, true);
  assert.equal(result.cached, false);
  assert.equal(binaryReads, 1, "cache miss must read the binary exactly once");
});

// ---- cross-install sentinel reuse (security regression test) ----------

test("ensureVerified rejects a sentinel written for a different install dir", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const installA = mkPlatformDir(privateKey);
  const installB = mkPlatformDir(privateKey);
  fs.writeFileSync(
    path.join(installB, binaryNames(DEFAULT_PLATFORM)[0]),
    Buffer.from("tampered bytes"),
  );
  const sharedCache = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-shared-cache-"));

  t.after(() => {
    cleanup(installA);
    cleanup(installB);
    cleanup(sharedCache);
  });

  const resultA = ensureVerified(baseInput(installA, rawPub, sharedCache));
  assert.equal(resultA.ok, true);
  assert.match(resultA.sentinelPath, new RegExp(sharedCache.replace(/\\/g, "\\\\")));

  // Copy install A's sentinel onto install B's sentinel slot and match mtimes
  // to verify platformPkgDir + SHA-256 + Ed25519 still reject cross-install reuse.
  const sentinelBPath = path.join(sharedCache, packageIdToFilename(DEFAULT_PACKAGE_NAME, installB));
  assert.notEqual(resultA.sentinelPath, sentinelBPath);
  fs.copyFileSync(resultA.sentinelPath, sentinelBPath);

  for (const name of binaryNames(DEFAULT_PLATFORM)) {
    const aStat = fs.statSync(path.join(installA, name));
    fs.utimesSync(path.join(installB, name), aStat.atime, aStat.mtime);
  }

  let verifyCallCount = 0;
  const resultB = ensureVerified(
    baseInput(installB, rawPub, sharedCache, {
      verifyFn: (p) => {
        verifyCallCount += 1;
        return verifiedWithKey(rawPub)(p);
      },
    }),
  );
  assert.equal(resultB.ok, false);
  assert.equal(resultB.code, "sig-invalid");
  assert.ok(verifyCallCount > 0, "expected re-verify on cross-install sentinel read");
});

test("ensureVerified rejects a sentinel where bytes drift but mtime stays", (t) => {
  _resetWarningState();
  const { privateKey, rawPub } = makeKeypair();
  const dir = mkPlatformDir(privateKey);
  const cacheRoot = setupCacheRoot(t);
  t.after(() => cleanup(dir));

  ensureVerified(baseInput(dir, rawPub, cacheRoot));

  const binPath = path.join(dir, binaryNames(DEFAULT_PLATFORM)[0]);
  const before = fs.statSync(binPath);
  fs.writeFileSync(binPath, Buffer.from("tampered"));
  fs.utimesSync(binPath, before.atime, before.mtime);

  let verifyCallCount = 0;
  const result = ensureVerified(
    baseInput(dir, rawPub, cacheRoot, {
      verifyFn: (p) => {
        verifyCallCount += 1;
        return verifiedWithKey(rawPub)(p);
      },
    }),
  );
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
  assert.ok(verifyCallCount > 0, "expected re-verify when bytes diverge from sentinel SHA");
});

// ---- FALLOW_SKIP_BINARY_VERIFY warning (regression test for documented contract) ----

test("ensureVerified warns once on stderr when FALLOW_SKIP_BINARY_VERIFY is set", (t) => {
  _resetWarningState();
  const stderr = captureStderr(t);
  const env = { [SKIP_ENV]: "1" };
  ensureVerified({ platformPkgDir: "/x", packageName: "@fallow-cli/y", manifestPath: "/z", env });
  ensureVerified({ platformPkgDir: "/x", packageName: "@fallow-cli/y", manifestPath: "/z", env });
  const warnings = stderr.lines.filter(
    (l) => l.includes(`${SKIP_ENV} is set`) && l.includes("verification is skipped"),
  );
  assert.equal(warnings.length, 1, "warning should fire exactly once per process");
});
