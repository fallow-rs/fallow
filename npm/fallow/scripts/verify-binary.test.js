const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const {
  _verifyWithKey,
  _verifyWithKeys,
  _httpsJson,
  _fetchReleaseDigest,
  MAX_RELEASE_JSON_BYTES,
  isPreSigningVersion,
  describeSigMissing,
  verifyBinaryAt,
  verifyDigestAt,
  verifyInstalled,
  verifyInstalledSync,
  sha256Hex,
  normalizeDigest,
  readEmbeddedDigest,
  EMBEDDED_PUBLIC_KEY,
  ED25519_SPKI_HEADER,
  SKIP_ENV,
} = require("./verify-binary");
const { getPlatformPackage } = require("./platform-package");

function makeDigestProvider(_dir) {
  return ({ binaryPath }) => {
    const data = fs.readFileSync(binaryPath);
    return Promise.resolve("sha256:" + crypto.createHash("sha256").update(data).digest("hex"));
  };
}

function makeMismatchedDigestProvider() {
  return () => Promise.resolve("sha256:" + "a".repeat(64));
}

function makeKeypair() {
  const { privateKey, publicKey } = crypto.generateKeyPairSync("ed25519");
  const spki = publicKey.export({ format: "der", type: "spki" });
  const rawPub = spki.subarray(spki.length - 32);
  return { privateKey, rawPub };
}

function makeFixture(binaryBytes, signFn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-"));
  const binaryPath = path.join(dir, "fallow");
  fs.writeFileSync(binaryPath, binaryBytes);
  if (signFn) {
    fs.writeFileSync(`${binaryPath}.sig`, signFn(binaryBytes));
  }
  return { dir, binaryPath };
}

function cleanup(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
}

test("embedded public key is 32 bytes and SPKI header is 12 bytes", () => {
  assert.equal(EMBEDDED_PUBLIC_KEY.length, 32);
  assert.equal(ED25519_SPKI_HEADER.length, 12);
});

test("embedded public key reconstructs a valid Ed25519 SPKI key", () => {
  const spki = Buffer.concat([ED25519_SPKI_HEADER, EMBEDDED_PUBLIC_KEY]);
  const key = crypto.createPublicKey({ key: spki, format: "der", type: "spki" });
  assert.equal(key.asymmetricKeyType, "ed25519");
});

test("_verifyWithKey returns ok for a valid signature", () => {
  const { privateKey, rawPub } = makeKeypair();
  const content = Buffer.from("hello world");
  const { dir, binaryPath } = makeFixture(content, (data) => crypto.sign(null, data, privateKey));
  try {
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.deepEqual(result, { ok: true });
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey returns sig-invalid when the signature is corrupted", () => {
  const { privateKey, rawPub } = makeKeypair();
  const content = Buffer.from("hello world");
  const { dir, binaryPath } = makeFixture(content, (data) => crypto.sign(null, data, privateKey));
  try {
    const sig = fs.readFileSync(`${binaryPath}.sig`);
    sig[0] ^= 0xff;
    fs.writeFileSync(`${binaryPath}.sig`, sig);
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-invalid");
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey returns sig-invalid for the wrong key", () => {
  const { rawPub } = makeKeypair();
  const wrongKey = makeKeypair();
  const content = Buffer.from("hello world");
  const { dir, binaryPath } = makeFixture(content, (data) =>
    crypto.sign(null, data, wrongKey.privateKey),
  );
  try {
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-invalid");
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey returns sig-invalid when the binary bytes are tampered", () => {
  const { privateKey, rawPub } = makeKeypair();
  const original = Buffer.from("hello world");
  const { dir, binaryPath } = makeFixture(original, (data) => crypto.sign(null, data, privateKey));
  try {
    fs.writeFileSync(binaryPath, Buffer.from("tampered"));
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-invalid");
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey returns sig-missing when the signature file does not exist", () => {
  const { rawPub } = makeKeypair();
  const { dir, binaryPath } = makeFixture(Buffer.from("hello world"));
  try {
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-missing");
  } finally {
    cleanup(dir);
  }
});

// The version-aware remediation lives in describeSigMissing (attached by
// verifyOneBinary{,Sync}), not in the low-level _verifyWithKey result. Refs #944.
test("isPreSigningVersion is true below 2.77.0 and false at/above it", () => {
  assert.equal(isPreSigningVersion("2.76.0"), true);
  assert.equal(isPreSigningVersion("2.73.0"), true);
  assert.equal(isPreSigningVersion("1.9.0"), true);
  assert.equal(isPreSigningVersion("2.77.0"), false);
  assert.equal(isPreSigningVersion("2.83.0"), false);
  assert.equal(isPreSigningVersion("2.88.2"), false);
  // Unknown / unparsable versions default to false so the caller uses the
  // cautious possible-tampering message rather than telling the user to bump.
  assert.equal(isPreSigningVersion("unknown"), false);
  assert.equal(isPreSigningVersion(undefined), false);
});

test("describeSigMissing gives upgrade guidance for a pre-signing version", () => {
  const base = { ok: false, code: "sig-missing", message: "signature not found at /x/fallow.sig" };
  const result = describeSigMissing(base, "2.76.0");
  // The security-critical invariant: enriching the message must never flip the
  // verdict. A sig-missing result stays a hard failure.
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-missing");
  assert.match(result.message, /predates signed binaries/);
  assert.match(result.message, /2\.77\.0/);
  // Names WHERE the pin lives so the user can act.
  assert.match(result.message, /package\.json/);
  // The bypass escape hatch is owned by the caller's trailer + SECURITY.md, not
  // surfaced inline, so it is not normalized in CI logs.
  assert.doesNotMatch(result.message, new RegExp(SKIP_ENV));
  // The original low-level detail is preserved.
  assert.match(result.message, /signature not found/);
});

test("describeSigMissing flags possible tampering for a signed-era version", () => {
  const base = { ok: false, code: "sig-missing", message: "signature not found at /x/fallow.sig" };
  const result = describeSigMissing(base, "2.83.0");
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-missing");
  assert.match(result.message, /tampered with or incomplete/);
  assert.match(result.message, /Reinstall/);
  // Must NOT nudge a possible-tampering victim toward bypassing verification.
  assert.doesNotMatch(result.message, new RegExp(SKIP_ENV));
});

test("describeSigMissing explains a missing ML-DSA-65 signature of a release before 3.54.0", () => {
  const base = {
    ok: false,
    code: "sig-missing",
    message: "ML-DSA-65 signature not found at /x/fallow.mldsa65.sig",
  };
  const result = describeSigMissing(base, "3.53.0");
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-missing");
  assert.match(result.message, /predates ML-DSA-65 signatures/);
  assert.match(result.message, /3\.54\.0/);
  assert.match(result.message, /exact version/);
  assert.doesNotMatch(result.message, /tampered/);
  assert.doesNotMatch(result.message, new RegExp(SKIP_ENV));
});

test("describeSigMissing flags a missing ML-DSA-65 signature of a release since 3.54.0 as possible tampering", () => {
  const base = {
    ok: false,
    code: "sig-missing",
    message: "ML-DSA-65 signature not found at /x/fallow.mldsa65.sig",
  };
  for (const version of ["3.54.0", "3.53.0-rc.1", "3.53.0+build"]) {
    const result = describeSigMissing(base, version);
    assert.match(result.message, /tampered with or incomplete/, version);
  }
});

test("describeSigMissing passes non-sig-missing results through untouched", () => {
  const base = { ok: false, code: "digest-mismatch", message: "digest mismatch" };
  const result = describeSigMissing(base, "2.76.0");
  assert.equal(result.message, "digest mismatch");
});

test("_verifyWithKey returns binary-missing when the binary does not exist", () => {
  const { rawPub } = makeKeypair();
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-"));
  try {
    const result = _verifyWithKey(path.join(dir, "nonexistent"), rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "binary-missing");
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey returns sig-invalid when the signature length is wrong", () => {
  const { rawPub } = makeKeypair();
  const { dir, binaryPath } = makeFixture(Buffer.from("hello"));
  try {
    fs.writeFileSync(`${binaryPath}.sig`, Buffer.from("short"));
    const result = _verifyWithKey(binaryPath, rawPub);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-invalid");
  } finally {
    cleanup(dir);
  }
});

test("_verifyWithKey throws when given a non-32-byte raw public key", () => {
  const { dir, binaryPath } = makeFixture(Buffer.from("hello world"));
  try {
    const result = _verifyWithKey(binaryPath, Buffer.from("too short"));
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-missing");
  } finally {
    cleanup(dir);
  }
});

test("verifyBinaryAt uses the embedded production public key", () => {
  // The embedded key cannot sign our test data because we do not have the
  // private key, so we only assert that verifyBinaryAt returns sig-invalid
  // for a random signature against the production key, not the underlying
  // crypto throwing. This locks in that the public API uses the embedded
  // key path.
  const { privateKey } = makeKeypair();
  const content = Buffer.from("hello world");
  const { dir, binaryPath } = makeFixture(content, (data) => crypto.sign(null, data, privateKey));
  try {
    const result = verifyBinaryAt(binaryPath);
    assert.equal(result.ok, false);
    assert.equal(result.code, "sig-invalid");
  } finally {
    cleanup(dir);
  }
});

// Mirror binaryTargetsForPlatform: the suffix comes from the platformId under
// test, never from the live process.platform. A `dirOverride` run without an
// explicit platformId is labelled "test-platform" by
// resolvePlatformPackageForVerify, so the binary it looks for is plain `fallow`
// on every host -- a fixture keyed off process.platform writes `fallow.exe` on a
// Windows host and the verify then finds nothing.
function extForPlatformId(platformId) {
  return typeof platformId === "string" && platformId.startsWith("win32") ? ".exe" : "";
}

function makePlatformDir(privateKey, options) {
  const opts = options || {};
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-"));
  const ext = extForPlatformId(opts.platformId);
  for (const base of ["fallow", "fallow-similar-code"]) {
    const binaryPath = path.join(dir, `${base}${ext}`);
    const content = Buffer.from(`mock ${base} contents`);
    fs.writeFileSync(binaryPath, content);
    if (opts.skipSigFor === base) {
      continue;
    }
    const data = opts.corruptBinaryFor === base ? Buffer.from("tampered") : content;
    const sig = crypto.sign(null, data, privateKey);
    if (opts.corruptSigFor === base) {
      sig[0] ^= 0xff;
    }
    fs.writeFileSync(`${binaryPath}.sig`, sig);
  }
  return dir;
}

function currentPlatformPackage() {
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

test("normalizeDigest accepts sha256: prefix and bare hex", () => {
  const sample = "a".repeat(64);
  assert.equal(normalizeDigest("sha256:" + sample), sample);
  assert.equal(normalizeDigest(sample), sample);
  assert.equal(normalizeDigest("SHA256:" + sample.toUpperCase()), sample);
});

test("normalizeDigest rejects malformed digests", () => {
  assert.equal(normalizeDigest(null), null);
  assert.equal(normalizeDigest(""), null);
  assert.equal(normalizeDigest("not-hex"), null);
  assert.equal(normalizeDigest("a".repeat(63)), null);
});

test("sha256Hex returns 64-char hex over file bytes", () => {
  const { dir, binaryPath } = makeFixture(Buffer.from("hello world"));
  try {
    const result = sha256Hex(binaryPath);
    assert.equal(result.ok, true);
    assert.equal(
      result.digest,
      crypto.createHash("sha256").update(Buffer.from("hello world")).digest("hex"),
    );
  } finally {
    cleanup(dir);
  }
});

test("verifyDigestAt accepts matching digest and rejects mismatched", () => {
  const { dir, binaryPath } = makeFixture(Buffer.from("hello world"));
  try {
    const correct = crypto.createHash("sha256").update(Buffer.from("hello world")).digest("hex");
    assert.deepEqual(verifyDigestAt(binaryPath, "sha256:" + correct), { ok: true });
    const wrong = "b".repeat(64);
    const bad = verifyDigestAt(binaryPath, wrong);
    assert.equal(bad.ok, false);
    assert.equal(bad.code, "digest-mismatch");
  } finally {
    cleanup(dir);
  }
});

test("verifyInstalled with dirOverride returns ok when every binary verifies", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
  });
  assert.equal(result.ok, true);
  assert.equal(result.package, "<override>");
});

// binaryTargetsForPlatform reads windows-ness off the platformId so a Windows
// verify can be synthesized anywhere. Nothing exercised that, which left the
// `.exe` target unverified on Linux CI and unverified on Windows too.
test("verifyInstalled verifies the .exe target for a win32 platformId on any host", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const platformId = "win32-x64-msvc";
  const dir = makePlatformDir(privateKey, { platformId });
  t.after(() => cleanup(dir));
  assert.ok(fs.existsSync(path.join(dir, "fallow.exe")), "fixture must write the .exe target");

  const result = await verifyInstalled({
    dirOverride: dir,
    platformId,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
  });
  assert.equal(result.ok, true);
});

test("verifyInstalled reports the .exe name when a win32 signature is absent", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const platformId = "win32-arm64-msvc";
  const dir = makePlatformDir(privateKey, { platformId, skipSigFor: "fallow" });
  t.after(() => cleanup(dir));

  const result = await verifyInstalled({
    dirOverride: dir,
    platformId,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-missing");
  assert.match(result.message, /fallow\.exe/);
});

// Install a signed fake platform package under a scratch global node_modules.
function writeGlobalInstall(t, pkg) {
  const { privateKey, rawPub } = makeKeypair();
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-global-"));
  t.after(() => cleanup(root));

  const resolveFrom = path.join(root, "node_modules", "fallow");
  const platformDir = path.join(root, "node_modules", ...pkg.split("/"));
  fs.mkdirSync(resolveFrom, { recursive: true });
  fs.mkdirSync(platformDir, { recursive: true });
  fs.writeFileSync(
    path.join(platformDir, "package.json"),
    JSON.stringify({ name: pkg, version: "9.9.9" }),
  );

  const ext = process.platform === "win32" ? ".exe" : "";
  for (const base of ["fallow", "fallow-similar-code"]) {
    const binaryPath = path.join(platformDir, `${base}${ext}`);
    const content = Buffer.from(`global install ${base}`);
    fs.writeFileSync(binaryPath, content);
    fs.writeFileSync(`${binaryPath}.sig`, crypto.sign(null, content, privateKey));
  }

  return { root, resolveFrom, rawPub };
}

const sha256OfFile = ({ binaryPath }) =>
  crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex");

async function verifyGlobalInstall(t, pkg) {
  const { resolveFrom, rawPub } = writeGlobalInstall(t, pkg);
  return verifyInstalled({
    resolveFrom,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: sha256OfFile,
  });
}

test("verifyInstalled resolves a global npm install from the fallow package directory", async (t) => {
  const pkg = currentPlatformPackage();
  if (!pkg) {
    t.skip("unsupported platform");
    return;
  }
  const result = await verifyGlobalInstall(t, pkg);
  assert.equal(result.ok, true);
  assert.equal(result.package, pkg);
  assert.equal(result.version, "9.9.9");
});

// CI does not install the wrapper dependencies, so a child process gets a
// `detect-libc` stub through NODE_PATH that pins the host to glibc. An installed
// real `detect-libc` takes precedence, so skip on a musl host.
function glibcTestPackage() {
  if (process.platform !== "linux") return null;
  try {
    if (require("detect-libc").familySync() !== "glibc") return null;
  } catch {
    // Not installed: the NODE_PATH stub decides.
  }
  return getPlatformPackage("linux", process.arch, "glibc");
}

test("verifyInstalled on a glibc host verifies the musl package when the gnu package is missing", (t) => {
  const gnu = glibcTestPackage();
  if (gnu === null) {
    t.skip("needs a Linux glibc host");
    return;
  }
  const musl = gnu.replace(/-gnu$/, "-musl");
  const { root, resolveFrom, rawPub } = writeGlobalInstall(t, musl);
  const stubDir = path.join(root, "stub", "detect-libc");
  fs.mkdirSync(stubDir, { recursive: true });
  fs.writeFileSync(
    path.join(stubDir, "index.js"),
    'module.exports = { familySync: () => "glibc" };\n',
  );

  const script = `
    const crypto = require("node:crypto");
    const fs = require("node:fs");
    const { verifyInstalled, _verifyWithKey } = require(${JSON.stringify(path.join(__dirname, "verify-binary.js"))});
    verifyInstalled({
      resolveFrom: process.env.RESOLVE_FROM,
      verifyFn: (p) => _verifyWithKey(p, Buffer.from(process.env.RAW_PUB, "hex")),
      digestProvider: ({ binaryPath }) =>
        crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex"),
    }).then((result) => process.stdout.write(JSON.stringify(result)));
  `;
  const child = spawnSync(process.execPath, ["-e", script], {
    encoding: "utf8",
    env: {
      ...process.env,
      NODE_PATH: path.join(root, "stub"),
      RESOLVE_FROM: resolveFrom,
      RAW_PUB: rawPub.toString("hex"),
    },
  });
  assert.equal(child.status, 0, child.stderr);
  const result = JSON.parse(child.stdout);
  assert.equal(result.ok, true, result.message);
  assert.equal(result.package, musl);
});

// The GitHub Action runs the verifier from the Action checkout, which has no
// `node_modules`. `detect-libc` is then only next to the installed `fallow`
// package, and npm installed only the gnu platform package on a glibc host.
test("verifyInstalled finds detect-libc in the installed package and verifies the gnu package", (t) => {
  const gnu = glibcTestPackage();
  if (gnu === null) {
    t.skip("needs a Linux glibc host");
    return;
  }
  const { root, resolveFrom, rawPub } = writeGlobalInstall(t, gnu);
  const stubDir = path.join(root, "node_modules", "detect-libc");
  fs.mkdirSync(stubDir, { recursive: true });
  fs.writeFileSync(
    path.join(stubDir, "index.js"),
    'module.exports = { familySync: () => "glibc" };\n',
  );

  const script = `
    const crypto = require("node:crypto");
    const fs = require("node:fs");
    const { verifyInstalled, _verifyWithKey } = require(${JSON.stringify(path.join(__dirname, "verify-binary.js"))});
    verifyInstalled({
      resolveFrom: process.env.RESOLVE_FROM,
      verifyFn: (p) => _verifyWithKey(p, Buffer.from(process.env.RAW_PUB, "hex")),
      digestProvider: ({ binaryPath }) =>
        crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex"),
    }).then((result) => process.stdout.write(JSON.stringify(result)));
  `;
  const env = { ...process.env, RESOLVE_FROM: resolveFrom, RAW_PUB: rawPub.toString("hex") };
  delete env.NODE_PATH;
  const child = spawnSync(process.execPath, ["-e", script], { encoding: "utf8", env });
  assert.equal(child.status, 0, child.stderr);
  const result = JSON.parse(child.stdout);
  assert.equal(result.ok, true, result.message);
  assert.equal(result.package, gnu);
});

test("verifyInstalled with dirOverride fails on a bad signature", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey, { corruptSigFor: "fallow" });
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.binary, /fallow/);
});

test("verifyInstalled with dirOverride reports sig-missing when a .sig is absent", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey, { skipSigFor: "fallow" });
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-missing");
  assert.match(result.binary, /fallow/);
});

test("verifyInstalled threads the resolved version into the sig-missing message", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const preDir = makePlatformDir(privateKey, { skipSigFor: "fallow" });
  const eraDir = makePlatformDir(privateKey, { skipSigFor: "fallow" });
  t.after(() => {
    cleanup(preDir);
    cleanup(eraDir);
  });
  const pre = await verifyInstalled({
    dirOverride: preDir,
    version: "2.76.0",
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(preDir),
  });
  assert.equal(pre.code, "sig-missing");
  assert.match(pre.message, /predates signed binaries/);
  const era = await verifyInstalled({
    dirOverride: eraDir,
    version: "2.83.0",
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(eraDir),
  });
  assert.equal(era.code, "sig-missing");
  assert.match(era.message, /tampered with or incomplete/);
});

test("verifyInstalled reports digest-mismatch when SHA-256 disagrees with the provider", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeMismatchedDigestProvider(),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-mismatch");
});

test("verifyInstalled reports digest-unavailable when the provider rejects", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: () => Promise.reject(new Error("network down")),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-unavailable");
  assert.match(result.message, /network down/);
});

test("verifyInstalled honors FALLOW_SKIP_BINARY_VERIFY", async (t) => {
  const previous = process.env[SKIP_ENV];
  process.env[SKIP_ENV] = "1";
  t.after(() => {
    if (previous === undefined) delete process.env[SKIP_ENV];
    else process.env[SKIP_ENV] = previous;
  });
  const result = await verifyInstalled({ dirOverride: "/does/not/exist" });
  assert.equal(result.ok, true);
  assert.equal(result.skipped, true);
});

function computeDigestsForDir(dir, platformId) {
  const ext = extForPlatformId(platformId);
  const out = {};
  for (const base of ["fallow", "fallow-similar-code"]) {
    const fileName = `${base}${ext}`;
    const full = path.join(dir, fileName);
    out[fileName] =
      "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(full)).digest("hex");
  }
  return out;
}

function writeManifest(dir, body) {
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(body));
}

test("readEmbeddedDigest returns null when manifest is missing", () => {
  assert.equal(readEmbeddedDigest("/does/not/exist/package.json", "fallow"), null);
});

test("readEmbeddedDigest returns null when fallowDigests field is absent", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-emb-"));
  t.after(() => cleanup(dir));
  writeManifest(dir, { name: "@fallow-cli/x", version: "1.0.0" });
  assert.equal(readEmbeddedDigest(path.join(dir, "package.json"), "fallow"), null);
});

test("readEmbeddedDigest returns null when the per-binary entry is malformed", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-emb-"));
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "1.0.0",
    fallowDigests: { fallow: "not-a-real-digest" },
  });
  assert.equal(readEmbeddedDigest(path.join(dir, "package.json"), "fallow"), null);
});

test("readEmbeddedDigest returns normalized hex for a valid sha256: prefixed entry", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vbtest-emb-"));
  t.after(() => cleanup(dir));
  const hex = "a".repeat(64);
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "1.0.0",
    fallowDigests: { fallow: "sha256:" + hex },
  });
  assert.equal(readEmbeddedDigest(path.join(dir, "package.json"), "fallow"), hex);
});

test("verifyInstalled uses the embedded digest without calling the provider", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "1.0.0",
    fallowDigests: computeDigestsForDir(dir),
  });
  let providerCalls = 0;
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: () => {
      providerCalls += 1;
      return Promise.reject(new Error("provider should not be called"));
    },
  });
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(providerCalls, 0);
});

test("verifyInstalled falls back to the provider when the embedded digest is missing", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  // No package.json at all; legacy platform package shape.
  let providerCalls = 0;
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => {
      providerCalls += 1;
      return Promise.resolve(
        "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex"),
      );
    },
  });
  assert.equal(result.ok, true);
  assert.equal(providerCalls, 1);
});

test("verifyInstalled falls back to the provider when fallowDigests is partial / malformed", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "1.0.0",
    fallowDigests: { fallow: "not-a-real-digest" },
  });
  let providerCalls = 0;
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: ({ binaryPath }) => {
      providerCalls += 1;
      return Promise.resolve(
        "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex"),
      );
    },
  });
  assert.equal(result.ok, true);
  // The shipped binary falls back because its embedded entry is absent or malformed.
  assert.equal(providerCalls, 1);
});

test("verifyInstalled returns digest-mismatch when the embedded digest disagrees with the binary", async (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  const ext = extForPlatformId();
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "1.0.0",
    fallowDigests: {
      [`fallow${ext}`]: "sha256:" + "a".repeat(64),
    },
  });
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: () => Promise.reject(new Error("should not be reached")),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-mismatch");
});

test("verifyInstalled ignores skip env when allowSkipEnv is false", async (t) => {
  const previous = process.env[SKIP_ENV];
  process.env[SKIP_ENV] = "1";
  t.after(() => {
    if (previous === undefined) delete process.env[SKIP_ENV];
    else process.env[SKIP_ENV] = previous;
  });
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  const result = await verifyInstalled({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeDigestProvider(dir),
    allowSkipEnv: false,
  });
  assert.equal(result.ok, true);
  assert.notEqual(result.skipped, true);
});

// ---- verifyInstalledSync (lazy first-run path) ----------------------------

function makeSyncDigestProvider(_dir) {
  return ({ binaryPath }) =>
    "sha256:" + crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex");
}

test("verifyInstalledSync with embedded digests returns ok end-to-end", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "9.9.9",
    fallowDigests: computeDigestsForDir(dir),
  });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
  });
  assert.equal(result.ok, true);
  assert.equal(result.package, "<override>");
});

test("verifyInstalledSync fails on a bad signature", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey, { corruptSigFor: "fallow" });
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "9.9.9",
    fallowDigests: computeDigestsForDir(dir),
  });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.binary, /fallow/);
});

test("verifyInstalledSync reports digest-mismatch when bytes diverge from embedded digest", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "9.9.9",
    fallowDigests: {
      fallow: "sha256:" + "a".repeat(64),
      "fallow.exe": "sha256:" + "a".repeat(64),
    },
  });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-mismatch");
});

test("verifyInstalledSync reports digest-unavailable when no embedded digest and no provider", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, { name: "@fallow-cli/x", version: "9.9.9" });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-unavailable");
  assert.match(result.message, /predates fallow 2\.78\.1/);
  assert.match(result.message, new RegExp(SKIP_ENV));
});

test("verifyInstalledSync accepts a sync digestProvider for test isolation", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  // No fallowDigests on manifest; the sync provider supplies them.
  writeManifest(dir, { name: "@fallow-cli/x", version: "9.9.9" });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: makeSyncDigestProvider(dir),
  });
  assert.equal(result.ok, true);
});

test("verifyInstalledSync surfaces provider errors as digest-unavailable", (t) => {
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, { name: "@fallow-cli/x", version: "9.9.9" });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: () => {
      throw new Error("disk on fire");
    },
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-unavailable");
  assert.match(result.message, /disk on fire/);
});

test("verifyInstalledSync honors FALLOW_SKIP_BINARY_VERIFY", (t) => {
  const previous = process.env[SKIP_ENV];
  process.env[SKIP_ENV] = "1";
  t.after(() => {
    if (previous === undefined) delete process.env[SKIP_ENV];
    else process.env[SKIP_ENV] = previous;
  });
  const result = verifyInstalledSync({ dirOverride: "/does/not/exist" });
  assert.equal(result.ok, true);
  assert.equal(result.skipped, true);
});

test("verifyInstalledSync ignores skip env when allowSkipEnv is false", (t) => {
  const previous = process.env[SKIP_ENV];
  process.env[SKIP_ENV] = "1";
  t.after(() => {
    if (previous === undefined) delete process.env[SKIP_ENV];
    else process.env[SKIP_ENV] = previous;
  });
  const { privateKey, rawPub } = makeKeypair();
  const dir = makePlatformDir(privateKey);
  t.after(() => cleanup(dir));
  writeManifest(dir, {
    name: "@fallow-cli/x",
    version: "9.9.9",
    fallowDigests: computeDigestsForDir(dir),
  });
  const result = verifyInstalledSync({
    dirOverride: dir,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    allowSkipEnv: false,
  });
  assert.equal(result.ok, true);
  assert.notEqual(result.skipped, true);
});

// ---- symlink rejection and manifest ownership -----------------------------

test(
  "verification rejects symlinked binaries, signatures, and manifests",
  { skip: process.platform === "win32" },
  async (t) => {
    const { privateKey, rawPub } = makeKeypair();
    const mldsa = crypto.generateKeyPairSync("ml-dsa-65");
    const keys = {
      ed25519: rawPub,
      mldsa65: mldsa.publicKey.export({ format: "der", type: "spki" }).subarray(-1952),
    };
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-vb-symlink-"));
    t.after(() => cleanup(work));

    const realBin = path.join(work, "real-fallow");
    const content = Buffer.from("binary payload");
    fs.writeFileSync(realBin, content);
    const sigBytes = crypto.sign(null, content, privateKey);
    const mldsaBytes = crypto.sign(null, content, mldsa.privateKey);

    // Symlinked binary
    const binDir = path.join(work, "sym-bin");
    fs.mkdirSync(binDir);
    fs.symlinkSync(realBin, path.join(binDir, "fallow"));
    fs.writeFileSync(path.join(binDir, "fallow.sig"), sigBytes);
    fs.writeFileSync(path.join(binDir, "fallow.mldsa65.sig"), mldsaBytes);
    assert.equal(
      _verifyWithKeys(path.join(binDir, "fallow"), keys, "4.0.0").code,
      "symlink-rejected",
    );

    // Symlinked .sig
    const sigDir = path.join(work, "sym-sig");
    fs.mkdirSync(sigDir);
    fs.writeFileSync(path.join(sigDir, "fallow"), content);
    const realSig = path.join(work, "real.sig");
    fs.writeFileSync(realSig, sigBytes);
    fs.symlinkSync(realSig, path.join(sigDir, "fallow.sig"));
    fs.writeFileSync(path.join(sigDir, "fallow.mldsa65.sig"), mldsaBytes);
    assert.equal(
      _verifyWithKeys(path.join(sigDir, "fallow"), keys, "4.0.0").code,
      "symlink-rejected",
    );

    // Symlinked .mldsa65.sig
    const mldsaDir = path.join(work, "sym-mldsa");
    fs.mkdirSync(mldsaDir);
    fs.writeFileSync(path.join(mldsaDir, "fallow"), content);
    fs.writeFileSync(path.join(mldsaDir, "fallow.sig"), sigBytes);
    const realMldsa = path.join(work, "real.mldsa65.sig");
    fs.writeFileSync(realMldsa, mldsaBytes);
    fs.symlinkSync(realMldsa, path.join(mldsaDir, "fallow.mldsa65.sig"));
    assert.equal(
      _verifyWithKeys(path.join(mldsaDir, "fallow"), keys, "4.0.0").code,
      "symlink-rejected",
    );

    // Symlinked manifest returns null from readEmbeddedDigest
    const realManifest = path.join(work, "real-pkg.json");
    const sha = crypto.createHash("sha256").update(content).digest("hex");
    fs.writeFileSync(realManifest, JSON.stringify({ fallowDigests: { fallow: `sha256:${sha}` } }));
    const linkManifest = path.join(work, "link-pkg.json");
    fs.symlinkSync(realManifest, linkManifest);
    assert.equal(readEmbeddedDigest(linkManifest, "fallow"), null);
  },
);

test("verifyInstalled rejects a platform manifest whose name does not match the package", async (t) => {
  const pkg = currentPlatformPackage();
  if (!pkg) {
    t.skip("unsupported platform");
    return;
  }
  const { resolveFrom, rawPub, root } = writeGlobalInstall(t, pkg);
  const manifestPath = path.join(root, "node_modules", ...pkg.split("/"), "package.json");
  fs.writeFileSync(manifestPath, JSON.stringify({ name: "@evil/spoofed", version: "9.9.9" }));
  const result = await verifyInstalled({
    resolveFrom,
    verifyFn: (p) => _verifyWithKey(p, rawPub),
    digestProvider: sha256OfFile,
  });
  assert.equal(result.ok, false);
  assert.equal(result.code, "manifest-invalid");
  assert.match(result.message, /name mismatch/);
});

// ---- httpsJson and fetchReleaseDigest hardening ---------------------------

test("httpsJson resolves relative HTTPS redirects and rejects non-HTTPS redirects", async () => {
  const { EventEmitter } = require("node:events");
  const requested = [];
  const fakeGet = (responses) => (url, _opts, cb) => {
    requested.push(url);
    const req = new EventEmitter();
    req.destroy = (err) => {
      if (err) process.nextTick(() => req.emit("error", err));
    };
    const next = responses.shift();
    process.nextTick(() => {
      const res = new EventEmitter();
      res.statusCode = next.statusCode;
      res.headers = next.headers || {};
      res.resume = () => {};
      cb(res);
      if (next.chunks) {
        for (const chunk of next.chunks) res.emit("data", chunk);
      }
      res.emit("end");
    });
    return req;
  };

  const ok = await _httpsJson(
    "https://api.github.com/repos/fallow-rs/fallow/releases/tags/v4.0.0",
    0,
    fakeGet([
      { statusCode: 302, headers: { location: "/redirected/release.json" } },
      { statusCode: 200, chunks: [Buffer.from('{"ok":true}')] },
    ]),
  );
  assert.deepEqual(ok, { ok: true });
  assert.deepEqual(requested, [
    "https://api.github.com/repos/fallow-rs/fallow/releases/tags/v4.0.0",
    "https://api.github.com/redirected/release.json",
  ]);

  await assert.rejects(
    () =>
      _httpsJson(
        "https://api.github.com/start",
        0,
        fakeGet([{ statusCode: 302, headers: { location: "http://evil.example/payload" } }]),
      ),
    /refusing non-HTTPS redirect/,
  );

  await assert.rejects(
    () =>
      _httpsJson(
        "https://api.github.com/large",
        0,
        fakeGet([
          {
            statusCode: 200,
            chunks: [Buffer.alloc(MAX_RELEASE_JSON_BYTES + 1, 0x61)],
          },
        ]),
      ),
    /exceeded/,
  );

  await assert.rejects(
    () =>
      _httpsJson("https://api.github.com/truncated", 0, (_url, _opts, cb) => {
        const req = new EventEmitter();
        req.destroy = () => {};
        process.nextTick(() => {
          const res = new EventEmitter();
          res.statusCode = 200;
          res.headers = {};
          res.resume = () => {};
          cb(res);
          res.emit("data", Buffer.from('{"partial":'));
          res.emit("close");
        });
        return req;
      }),
    /closed before response completed/,
  );
});

test("fetchReleaseDigest rejects invalid version strings before making any request", async () => {
  let called = false;
  const fetchJson = async () => {
    called = true;
    return { assets: [] };
  };
  for (const badVersion of ["../other", "1.0.0?foo=bar", "1.0.0#frag", "v1/../../x", ""]) {
    await assert.rejects(
      () => _fetchReleaseDigest(badVersion, "fallow-linux-x64-gnu", fetchJson),
      /invalid release version/,
    );
  }
  assert.equal(called, false);
});
