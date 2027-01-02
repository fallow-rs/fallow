// Runs on every Node.js release that the package supports, also on a runtime
// without ML-DSA-65 support in node:crypto. CI runs this file on the lowest
// supported Node.js release, where only the bundled verifier can check it.
const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { _verifyWithKeys, isMldsaSupported } = require("./verify-binary");

const vector = JSON.parse(
  fs.readFileSync(
    path.join(__dirname, "../../../tests/fixtures/release-signing/mldsa65-node-vector.json"),
    "utf8",
  ),
);
const MESSAGE = Buffer.from(vector.message_utf8, "utf8");
const SIGNATURE = Buffer.from(vector.signature_hex, "hex");

const fixture = (t, mldsaSignature) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "fallow-mldsa-vector-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const binaryPath = path.join(dir, "fallow");
  const ed25519 = crypto.generateKeyPairSync("ed25519");
  fs.writeFileSync(binaryPath, MESSAGE);
  fs.writeFileSync(`${binaryPath}.sig`, crypto.sign(null, MESSAGE, ed25519.privateKey));
  fs.writeFileSync(`${binaryPath}.mldsa65.sig`, mldsaSignature);
  const keys = {
    ed25519: ed25519.publicKey.export({ format: "der", type: "spki" }).subarray(-32),
    mldsa65: Buffer.from(vector.public_key_hex, "hex"),
  };
  return { binaryPath, keys };
};

const modes = [
  ["the runtime probe", {}],
  ["the bundled verifier", { mldsaSupported: false }],
];

for (const [name, options] of modes) {
  test(`${name} accepts the signature of the release signing script`, (t) => {
    const { binaryPath, keys } = fixture(t, SIGNATURE);
    const result = _verifyWithKeys(binaryPath, keys, "3.54.0", options);
    assert.equal(result.ok, true);
    assert.equal(result.mldsa65, "verified");
    assert.equal(result.sha256, crypto.createHash("sha256").update(MESSAGE).digest("hex"));
    assert.equal(typeof result.mtimeMs, "number");
  });

  test(`${name} refuses a changed signature of the release signing script`, (t) => {
    const changed = Buffer.from(SIGNATURE);
    changed[0] ^= 1;
    const { binaryPath, keys } = fixture(t, changed);
    const result = _verifyWithKeys(binaryPath, keys, "3.54.0", options);
    assert.equal(result.code, "sig-invalid");
    assert.match(result.message, /ML-DSA-65 verification failed/);
  });
}

test("the runtime probe reports whether node:crypto supports ML-DSA-65", () => {
  const [major, minor] = process.versions.node.split(".").map(Number);
  if (major === 22) assert.equal(isMldsaSupported(), false);
  if (major >= 26 || (major === 24 && minor >= 7)) assert.equal(isMldsaSupported(), true);
});
