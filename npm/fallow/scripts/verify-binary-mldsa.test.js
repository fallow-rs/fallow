const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const {
  _verifyWithKeys,
  isMldsaRequired,
  isMldsaSupported,
  verifyInstalledSync,
  EMBEDDED_MLDSA65_PUBLIC_KEY,
  MLDSA65_SPKI_HEADER,
} = require("./verify-binary");
const { ensureVerified, _resetWarningState } = require("./lazy-verify");

const BINARY = Buffer.from("fallow test binary");
const BINARY_SHA256 = crypto.createHash("sha256").update(BINARY).digest("hex");

const rawKey = (publicKey, length) => {
  const spki = publicKey.export({ format: "der", type: "spki" });
  return spki.subarray(spki.length - length);
};

const makeSigner = () => {
  const ed25519 = crypto.generateKeyPairSync("ed25519");
  const mldsa65 = crypto.generateKeyPairSync("ml-dsa-65");
  return {
    keys: {
      ed25519: rawKey(ed25519.publicKey, 32),
      mldsa65: rawKey(mldsa65.publicKey, 1952),
    },
    signEd25519: (data) => crypto.sign(null, data, ed25519.privateKey),
    signMldsa65: (data) => crypto.sign(null, data, mldsa65.privateKey),
  };
};

const makeFixture = (t, signatures) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-mldsa-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const binaryPath = path.join(dir, "fallow");
  fs.writeFileSync(binaryPath, BINARY);
  if (signatures.ed25519) fs.writeFileSync(`${binaryPath}.sig`, signatures.ed25519);
  if (signatures.mldsa65) fs.writeFileSync(`${binaryPath}.mldsa65.sig`, signatures.mldsa65);
  return { dir, binaryPath };
};

test("the embedded ML-DSA-65 key is a valid SPKI key of 1952 raw bytes", () => {
  assert.equal(EMBEDDED_MLDSA65_PUBLIC_KEY.length, 1952);
  const key = crypto.createPublicKey({
    key: Buffer.concat([MLDSA65_SPKI_HEADER, EMBEDDED_MLDSA65_PUBLIC_KEY]),
    format: "der",
    type: "spki",
  });
  assert.equal(key.asymmetricKeyType, "ml-dsa-65");
  assert.equal(isMldsaSupported(), true);
});

test("isMldsaRequired applies whenever the version is known", () => {
  for (const version of [undefined, null]) {
    assert.equal(isMldsaRequired(version), false, String(version));
  }
  for (const version of [
    "3.53.0",
    "v3.53.0",
    "3.52.9",
    "2.77.0",
    "3.53.1",
    "3.54.0",
    "3.54.0-rc.1",
    "4.0.0",
    "",
    "latest",
    "3.54",
    "3.53.0-rc.1",
    "3.52.0-x",
    "3.53.0+",
    "3.53.0+build",
  ]) {
    assert.equal(isMldsaRequired(version), true, version);
  }
});

test("both valid signatures verify at every version", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: signer.signMldsa65(BINARY),
  });
  for (const version of [undefined, "3.53.0", "3.54.0"]) {
    const result = _verifyWithKeys(binaryPath, signer.keys, version);
    assert.equal(result.ok, true);
    assert.equal(result.mldsa65, "verified");
    assert.equal(result.sha256, BINARY_SHA256);
    assert.equal(typeof result.mtimeMs, "number");
  }
});

test("an ML-DSA-65 signature of another key is refused", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: makeSigner().signMldsa65(BINARY),
  });
  const result = _verifyWithKeys(binaryPath, signer.keys, "3.53.0");
  assert.equal(result.ok, false);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.message, /ML-DSA-65 verification failed/);
});

test("a tampered binary or ML-DSA-65 signature is refused", (t) => {
  const signer = makeSigner();
  const mldsa65 = signer.signMldsa65(BINARY);
  mldsa65[10] ^= 1;
  const { binaryPath } = makeFixture(t, { ed25519: signer.signEd25519(BINARY), mldsa65 });
  assert.equal(_verifyWithKeys(binaryPath, signer.keys, undefined).code, "sig-invalid");

  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, signer.signMldsa65(Buffer.from("other bytes")));
  assert.equal(_verifyWithKeys(binaryPath, signer.keys, undefined).code, "sig-invalid");
});

test("an ML-DSA-65 signature with the wrong length is refused", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: signer.signMldsa65(BINARY).subarray(0, 3308),
  });
  const result = _verifyWithKeys(binaryPath, signer.keys, undefined);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.message, /unexpected length 3308/);
});

test("a bad Ed25519 signature fails even with a valid ML-DSA-65 signature", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: makeSigner().signEd25519(BINARY),
    mldsa65: signer.signMldsa65(BINARY),
  });
  const result = _verifyWithKeys(binaryPath, signer.keys, undefined);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.message, /Ed25519/);
});

test("a missing ML-DSA-65 signature is refused for any known version unless allowMissingMldsa is set", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, { ed25519: signer.signEd25519(BINARY) });
  for (const version of ["3.53.0", "2.77.0", "3.54.0"]) {
    const result = _verifyWithKeys(binaryPath, signer.keys, version);
    assert.equal(result.ok, false, version);
    assert.equal(result.code, "sig-missing", version);
    assert.match(result.message, /ML-DSA-65 signature not found/);
  }
  const allowed = _verifyWithKeys(binaryPath, signer.keys, "3.53.0", { allowMissingMldsa: true });
  assert.equal(allowed.ok, true);
  assert.equal(allowed.mldsa65, "not-present");
  assert.equal(allowed.sha256, BINARY_SHA256);
  assert.equal(typeof allowed.mtimeMs, "number");
});

test("a missing ML-DSA-65 signature is accepted for an unknown version", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, { ed25519: signer.signEd25519(BINARY) });
  const result = _verifyWithKeys(binaryPath, signer.keys, undefined);
  assert.equal(result.ok, true);
  assert.equal(result.mldsa65, "not-present");
  assert.equal(result.sha256, BINARY_SHA256);
  assert.equal(typeof result.mtimeMs, "number");
});

test("a runtime without ML-DSA-65 support in node:crypto checks ML-DSA-65 with the bundled verifier", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: signer.signMldsa65(BINARY),
  });
  const result = _verifyWithKeys(binaryPath, signer.keys, "3.54.0", { mldsaSupported: false });
  assert.equal(result.ok, true);
  assert.equal(result.mldsa65, "verified");
  assert.equal(result.sha256, BINARY_SHA256);
  assert.equal(typeof result.mtimeMs, "number");
});

test("the bundled verifier refuses a forged or foreign ML-DSA-65 signature", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: Buffer.alloc(3309),
  });
  const forged = _verifyWithKeys(binaryPath, signer.keys, "3.54.0", { mldsaSupported: false });
  assert.equal(forged.code, "sig-invalid");
  assert.match(forged.message, /ML-DSA-65 verification failed/);

  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, makeSigner().signMldsa65(BINARY));
  assert.equal(
    _verifyWithKeys(binaryPath, signer.keys, "3.54.0", { mldsaSupported: false }).code,
    "sig-invalid",
  );

  const tampered = signer.signMldsa65(BINARY);
  tampered[10] ^= 1;
  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, tampered);
  assert.equal(
    _verifyWithKeys(binaryPath, signer.keys, "3.54.0", { mldsaSupported: false }).code,
    "sig-invalid",
  );
});

test("a runtime without ML-DSA-65 support still refuses a missing signature of a known version", (t) => {
  const signer = makeSigner();
  const { binaryPath } = makeFixture(t, { ed25519: signer.signEd25519(BINARY) });
  assert.equal(
    _verifyWithKeys(binaryPath, signer.keys, "3.54.0", { mldsaSupported: false }).code,
    "sig-missing",
  );
});

test("verifyInstalledSync passes the package version to the signature check", (t) => {
  const signer = makeSigner();
  const { dir } = makeFixture(t, { ed25519: signer.signEd25519(BINARY) });
  const digest = crypto.createHash("sha256").update(BINARY).digest("hex");
  const run = (version) =>
    verifyInstalledSync({
      allowSkipEnv: false,
      dirOverride: dir,
      version,
      platformId: "linux-x64-gnu",
      verifyFn: (binaryPath, packageVersion) =>
        _verifyWithKeys(binaryPath, signer.keys, packageVersion),
      digestProvider: () => digest,
    });
  const older = run("3.53.0");
  assert.equal(older.code, "sig-missing");
  assert.match(older.message, /predates ML-DSA-65 signatures/);
  const newer = run("3.54.0");
  assert.equal(newer.code, "sig-missing");
  assert.match(newer.message, /should carry an ML-DSA-65 signature but it is missing/);
});

const lazyFixture = (t, signer) => {
  const { dir } = makeFixture(t, {
    ed25519: signer.signEd25519(BINARY),
    mldsa65: signer.signMldsa65(BINARY),
  });
  const cacheDir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-mldsa-cache-"));
  t.after(() => fs.rmSync(cacheDir, { recursive: true, force: true }));
  const manifestPath = path.join(dir, "package.json");
  const digest = crypto.createHash("sha256").update(BINARY).digest("hex");
  fs.writeFileSync(
    manifestPath,
    JSON.stringify({
      name: "@fallow-cli/linux-x64-gnu",
      version: "3.54.0",
      fallowDigests: { fallow: `sha256:${digest}` },
    }),
  );
  return { dir, manifestPath, cacheDir };
};

test("lazy verify re-checks a sentinel that records an unchecked ML-DSA-65 signature", (t) => {
  _resetWarningState();
  const signer = makeSigner();
  const { dir, manifestPath, cacheDir } = lazyFixture(t, signer);
  const input = {
    platformPkgDir: dir,
    packageName: "@fallow-cli/linux-x64-gnu",
    manifestPath,
    platform: "linux",
    env: { FALLOW_VERIFY_CACHE_DIR: cacheDir },
    ed25519PublicKey: signer.keys.ed25519,
    verifyFn: (binaryPath, version) =>
      _verifyWithKeys(binaryPath, signer.keys, version, { mldsaSupported: false }),
  };

  const first = ensureVerified(input);
  assert.equal(first.ok, true);
  assert.equal(first.cached, false);
  assert.equal(JSON.parse(fs.readFileSync(first.sentinelPath, "utf8")).mldsa65, "verified");
  assert.equal(ensureVerified(input).cached, true);

  // An earlier wrapper on a runtime without ML-DSA-65 support wrote
  // "unsupported". That sentinel proves only the Ed25519 signature.
  const sentinel = JSON.parse(fs.readFileSync(first.sentinelPath, "utf8"));
  fs.writeFileSync(first.sentinelPath, JSON.stringify({ ...sentinel, mldsa65: "unsupported" }));
  const rechecked = ensureVerified(input);
  assert.equal(rechecked.ok, true);
  assert.equal(rechecked.cached, false);
  assert.equal(JSON.parse(fs.readFileSync(rechecked.sentinelPath, "utf8")).mldsa65, "verified");
});
