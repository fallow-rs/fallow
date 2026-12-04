"use strict";

const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const ownManifest = require("../package.json");
const { isMldsaRequired, verifyBinary } = require("./verify-binary");

const PACKAGE_NAME = "@fallow-cli/fallow-similar-code-darwin-arm64";
const BINARY_NAME = "fallow-similar-code";

const digest = (bytes) => `sha256:${crypto.createHash("sha256").update(bytes).digest("hex")}`;

const makeFixture = (t, options = {}) => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-similar-code-verify-"));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const binaryPath = path.join(directory, BINARY_NAME);
  const manifestPath = path.join(directory, "package.json");
  const binary = options.binary ?? Buffer.from("trusted binary");
  fs.writeFileSync(binaryPath, binary);
  fs.writeFileSync(`${binaryPath}.sig`, options.signature ?? Buffer.alloc(64));
  if (options.mldsaSignature !== null) {
    fs.writeFileSync(
      `${binaryPath}.mldsa65.sig`,
      options.mldsaSignature ?? Buffer.alloc(MLDSA65_SIGNATURE_BYTES),
    );
  }
  const manifest = {
    name: PACKAGE_NAME,
    version: ownManifest.version,
    fallowDigests: { [BINARY_NAME]: options.digest ?? digest(binary) },
    ...options.manifest,
  };
  fs.writeFileSync(manifestPath, JSON.stringify(manifest));
  return {
    artifact: {
      packageName: PACKAGE_NAME,
      packageVersion: options.manifest?.version ?? ownManifest.version,
      manifestPath,
      binaryName: BINARY_NAME,
      binaryPath,
    },
    manifestPath,
  };
};

const MLDSA65_SIGNATURE_BYTES = 3309;

const acceptSignature = {
  verify: () => true,
  createPublicKey: () => ({}),
  mldsaSupported: true,
};

// Real Ed25519 and ML-DSA-65 test keys. `createPublicKey` returns the test key
// of the algorithm whose SPKI the verifier builds.
const realKeys = () => {
  const ed25519 = crypto.generateKeyPairSync("ed25519");
  const mldsa65 = crypto.generateKeyPairSync("ml-dsa-65");
  return {
    sign: (binary) => ({
      signature: crypto.sign(null, binary, ed25519.privateKey),
      mldsaSignature: crypto.sign(null, binary, mldsa65.privateKey),
    }),
    signMldsa: (binary) => crypto.sign(null, binary, mldsa65.privateKey),
    mldsaRaw: mldsa65.publicKey.export({ format: "der", type: "spki" }).subarray(-1952),
    options: {
      createPublicKey: ({ key }) => (key.length > 100 ? mldsa65.publicKey : ed25519.publicKey),
      mldsaSupported: true,
    },
  };
};

test("verifies Ed25519, ML-DSA-65 and the exact platform manifest digest before launch", (t) => {
  const binary = Buffer.from("signed trusted binary");
  const keys = realKeys();
  const { artifact } = makeFixture(t, { binary, ...keys.sign(binary) });
  assert.deepEqual(verifyBinary(artifact, keys.options), { ok: true });
});

test("rejects an ML-DSA-65 signature of another key or with the wrong length", (t) => {
  const binary = Buffer.from("signed trusted binary");
  const keys = realKeys();
  const other = realKeys().signMldsa(binary);
  const wrongKey = makeFixture(t, { binary, ...keys.sign(binary), mldsaSignature: other });
  const result = verifyBinary(wrongKey.artifact, keys.options);
  assert.equal(result.code, "sig-invalid");
  assert.match(result.message, /ML-DSA-65/);

  const short = makeFixture(t, {
    binary,
    ...keys.sign(binary),
    mldsaSignature: keys.signMldsa(binary).subarray(0, 3308),
  });
  assert.match(verifyBinary(short.artifact, keys.options).message, /unexpected length/);
});

test("rejects a changed binary with a valid ML-DSA-65 signature of the original", (t) => {
  const binary = Buffer.from("signed trusted binary");
  const keys = realKeys();
  const changed = Buffer.from("changed binary");
  const signed = keys.sign(binary);
  const fixture = makeFixture(t, {
    binary: changed,
    signature: keys.sign(changed).signature,
    mldsaSignature: signed.mldsaSignature,
  });
  assert.equal(verifyBinary(fixture.artifact, keys.options).code, "sig-invalid");
});

test("a missing ML-DSA-65 signature follows the package version", (t) => {
  for (const version of ["3.53.0", "v3.53.0", "3.40.0"]) {
    assert.equal(isMldsaRequired(version), false, version);
  }
  for (const version of ["3.53.1", "3.54.0", "latest", "", "3.53.0-rc.1", "3.53.0+build"]) {
    assert.equal(isMldsaRequired(version), true, version);
  }

  // The verifier accepts only its own version, so the outcome of a missing
  // signature depends on the version of this package.
  const binary = Buffer.from("signed trusted binary");
  const keys = realKeys();
  const fixture = makeFixture(t, {
    binary,
    signature: keys.sign(binary).signature,
    mldsaSignature: null,
  });
  const result = verifyBinary(fixture.artifact, keys.options);
  if (isMldsaRequired(ownManifest.version)) {
    assert.equal(result.code, "sig-missing");
  } else {
    assert.deepEqual(result, { ok: true });
  }
});

test("a runtime without ML-DSA-65 support in node:crypto checks ML-DSA-65 with the bundled verifier", (t) => {
  const binary = Buffer.from("signed trusted binary");
  const keys = realKeys();
  const fixture = makeFixture(t, { binary, ...keys.sign(binary) });
  const bundled = { ...keys.options, mldsaSupported: false, mldsaPublicKey: keys.mldsaRaw };
  assert.deepEqual(verifyBinary(fixture.artifact, bundled), { ok: true });

  fs.writeFileSync(`${fixture.artifact.binaryPath}.mldsa65.sig`, Buffer.alloc(3309));
  const forged = verifyBinary(fixture.artifact, bundled);
  assert.equal(forged.code, "sig-invalid");
  assert.match(forged.message, /ML-DSA-65 signature verification failed/);

  const tampered = keys.signMldsa(binary);
  tampered[10] ^= 1;
  fs.writeFileSync(`${fixture.artifact.binaryPath}.mldsa65.sig`, tampered);
  assert.equal(verifyBinary(fixture.artifact, bundled).code, "sig-invalid");
});

test("rejects the legacy path-only call instead of falling back to signature-only", () => {
  const result = verifyBinary("/native/fallow-similar-code", acceptSignature);
  assert.equal(result.ok, false);
  assert.equal(result.code, "artifact-invalid");
});

test("rejects malformed and invalid detached signatures", (t) => {
  const malformed = makeFixture(t, { signature: Buffer.alloc(63) });
  assert.equal(verifyBinary(malformed.artifact).code, "sig-invalid");

  const invalid = makeFixture(t);
  assert.equal(
    verifyBinary(invalid.artifact, {
      verify: () => false,
      createPublicKey: () => ({}),
    }).code,
    "sig-invalid",
  );
});

test("fails closed when the embedded digest is missing or malformed", (t) => {
  const absent = makeFixture(t, { manifest: { fallowDigests: undefined } });
  assert.equal(verifyBinary(absent.artifact, acceptSignature).code, "digest-missing");

  const missingEntry = makeFixture(t, { manifest: { fallowDigests: {} } });
  assert.equal(verifyBinary(missingEntry.artifact, acceptSignature).code, "digest-missing");

  const malformed = makeFixture(t, {
    manifest: { fallowDigests: { [BINARY_NAME]: "not-a-digest" } },
  });
  assert.equal(verifyBinary(malformed.artifact, acceptSignature).code, "digest-invalid");
});

test("rejects digest tampering even when signature verification succeeds", (t) => {
  const binary = Buffer.from("authentically signed but stale digest");
  const keys = realKeys();
  const fixture = makeFixture(t, {
    binary,
    ...keys.sign(binary),
    digest: `sha256:${"a".repeat(64)}`,
  });
  const result = verifyBinary(fixture.artifact, keys.options);
  assert.equal(result.ok, false);
  assert.equal(result.code, "digest-mismatch");
});

test("rejects a manifest owned by another package or version", (t) => {
  const wrongOwner = makeFixture(t, { manifest: { name: "@fallow-cli/other" } });
  assert.equal(verifyBinary(wrongOwner.artifact, acceptSignature).code, "package-mismatch");

  const wrongVersion = makeFixture(t, { manifest: { version: "0.0.0" } });
  assert.equal(verifyBinary(wrongVersion.artifact, acceptSignature).code, "version-mismatch");
});

test("rejects a digest from an adjacent manifest", (t) => {
  const fixture = makeFixture(t);
  const adjacent = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-similar-code-adjacent-"));
  t.after(() => fs.rmSync(adjacent, { recursive: true, force: true }));
  const result = verifyBinary(
    { ...fixture.artifact, manifestPath: path.join(adjacent, "package.json") },
    acceptSignature,
  );
  assert.equal(result.ok, false);
  assert.equal(result.code, "package-mismatch");
});

test("rejects a missing platform manifest", (t) => {
  const fixture = makeFixture(t);
  fs.rmSync(fixture.manifestPath);
  assert.equal(verifyBinary(fixture.artifact, acceptSignature).code, "manifest-invalid");
});
