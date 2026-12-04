"use strict";

// Runs on every Node.js release that the package supports, also on a runtime
// without ML-DSA-65 support in node:crypto. CI runs this file on the lowest
// supported Node.js release, where only the bundled verifier can check it.
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const ownManifest = require("../package.json");
const { verifyBinary } = require("./verify-binary");

const PACKAGE_NAME = "@fallow-cli/fallow-similar-code-darwin-arm64";
const BINARY_NAME = "fallow-similar-code";

const vector = JSON.parse(
  fs.readFileSync(
    path.join(__dirname, "../../../tests/fixtures/release-signing/mldsa65-node-vector.json"),
    "utf8",
  ),
);
const MESSAGE = Buffer.from(vector.message_utf8, "utf8");
const SIGNATURE = Buffer.from(vector.signature_hex, "hex");
const MLDSA_PUBLIC_KEY = Buffer.from(vector.public_key_hex, "hex");

// Sign with a test Ed25519 key. `createPublicKey` returns that key for the
// Ed25519 SPKI and builds the ML-DSA-65 key from the real DER bytes.
const fixture = (t, mldsaSignature) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-similar-code-vector-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const binaryPath = path.join(dir, BINARY_NAME);
  const manifestPath = path.join(dir, "package.json");
  const ed25519 = crypto.generateKeyPairSync("ed25519");
  fs.writeFileSync(binaryPath, MESSAGE);
  fs.writeFileSync(`${binaryPath}.sig`, crypto.sign(null, MESSAGE, ed25519.privateKey));
  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, mldsaSignature);
  const digest = crypto.createHash("sha256").update(MESSAGE).digest("hex");
  fs.writeFileSync(
    manifestPath,
    JSON.stringify({
      name: PACKAGE_NAME,
      version: ownManifest.version,
      fallowDigests: { [BINARY_NAME]: `sha256:${digest}` },
    }),
  );
  return {
    artifact: {
      packageName: PACKAGE_NAME,
      packageVersion: ownManifest.version,
      manifestPath,
      binaryName: BINARY_NAME,
      binaryPath,
    },
    options: {
      mldsaPublicKey: MLDSA_PUBLIC_KEY,
      createPublicKey: (input) =>
        input.key.length > 100 ? crypto.createPublicKey(input) : ed25519.publicKey,
    },
  };
};

const modes = [
  ["the runtime probe", {}],
  ["the bundled verifier", { mldsaSupported: false }],
];

for (const [name, mode] of modes) {
  test(`${name} accepts the signature of the release signing script`, (t) => {
    const { artifact, options } = fixture(t, SIGNATURE);
    assert.deepEqual(verifyBinary(artifact, { ...options, ...mode }), { ok: true });
  });

  test(`${name} refuses a changed signature of the release signing script`, (t) => {
    const changed = Buffer.from(SIGNATURE);
    changed[0] ^= 1;
    const { artifact, options } = fixture(t, changed);
    const result = verifyBinary(artifact, { ...options, ...mode });
    assert.equal(result.code, "sig-invalid");
    assert.match(result.message, /ML-DSA-65 signature verification failed/);
  });
}
