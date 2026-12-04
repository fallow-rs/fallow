"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { isPlatformPackage } = require("./platform-package");
const ownManifest = require("../package.json");

const PUBLIC_KEY = Buffer.from([
  131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180, 3, 210, 216, 35, 77,
  85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
]);
const SPKI_HEADER = Buffer.from([
  0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
]);
// Raw 1952-byte ML-DSA-65 public key of the release signatures, as hex.
// scripts/signing-key-parity.mjs checks that every verifier holds the same key.
const MLDSA65_PUBLIC_KEY_HEX = [
  "4c48de0f1acf20ada796c8ab150711c85fe6bc6150700f3351a0954b120decce",
  "df3313f1ed909ab7e777f8e04737ac0e545728aea7caf36567efcf6896a56b0d",
  "4e0eb58eb3763066b80ec5d150de68bd8d970930d956552966062a7a8e71c218",
  "e680760d983ebcf29e2343b235d9c0ea0715538b30d4d01988d47082542b8645",
  "a61701ba8ef754e83381093b3c3c05922918fd09e6714ec7acbf5b3cf0d2da9e",
  "87f800c5e9094b11c7e189fe13f0dcb81c2121d870065a7e1ea3d060aa598428",
  "0873fa7726e4bbd4930b7724f87b3881469d84ed3c36fa6485492e663f92fed9",
  "95b7b87feabb654f5f481a41152bf74c78c18e05d7c91c569abe16179baba0ea",
  "cd96778236ea5b39a23d576012417fd3c02688396ffc0b9da9f572ab7ee66fa1",
  "eb8f19ab1dd8be3cb2bf3c40ce90495aa5b233dc37fe02c949bdc834c9ecfe1b",
  "d238531449354c78f44ff57d755d7cd6b679962994811fd319657f87e41bc4eb",
  "c4f253907f8c128e7e5c02d221b3121eeef70248fa415038bcdfe27bdf728282",
  "8db6a78682b08cfd7329040166479831cd6f01309f623a1413e969886d3fbccf",
  "b8f219cb2c30a2dac8a053f16608b6c371b1fcf7434658daf93a36c21bc95c8c",
  "34663e38689105313fe19e7af8da7fe365f8af794495700744fa3568ad0193bd",
  "ff8d5e5cf9a0876204dd0e27f05d11b8ec1365fdca938d97647fee413e4c94d6",
  "21ce28ab7f7d7c66adb56a626b01af005131142080c1aa82e629081b9e8bb2d0",
  "1982d9671ab9f4e31a5f624aeefdcda143e94d4582da8a6435f817dd2c03f20e",
  "8b1f462631e4fc82f6dcd0146d7365d4ed7611bd3b5e541d8f989f9693c98dbe",
  "1492960908bfa9f03ebf1af5244af44a537bc80f8bfd7d18acc4177a7b736f81",
  "6b035e2f20f9494fc9025ae0e9034b3010c9293fccbd7da4c8f5add8e1e3a7cf",
  "3ac3df9fa049e4201fd7a85a24992e4a5de268f89f4cae9f9f15b78f798eb5e3",
  "aa5c89561ae4a294da473d7454881a6333faf6855f4248e95accfce40b9ca8ff",
  "8cfc725ada938df53140c9c653e5221864b6551676f156365c619ead85520459",
  "f83a83c6044c1741d85855375eeab48193a90b3f726369deaa49b83107ed7e6c",
  "4852162c9f54e67cadd9dbc245b9794f1d65ba0f2d706fbd5eee034dcd37bbd0",
  "6d2028bd30795d564a50ef993a9eed3a2735182c73820bfafa9944a607c88c5b",
  "c69e27e31a6b7f4d4a804c7df1d1cea0968aa1ade59b69d38239e8fcdba466ea",
  "805ef10af3909b6671b3b6387d89d463e7e14700163e03f8e3a62573bb94af43",
  "2f1dabdb346fc2ef879afec074d89f02e8dea509e754f5436da51a773510ec87",
  "377e864f54034f3ee45430803f0215a746bd23ea6a7369fb8ec39cdefc7a79d5",
  "d6236bd0721139b289c6ea445963e9301403ed730203155156e00b56df4ca632",
  "0e8bde8bda8160d9fa48927013838e70cb4bd8ba55ed5ecbaeec118cbbac42bf",
  "efbf5ee5e631bcc0ffbcfbe1c2a6b317fe4ac4d19a18f02485a8745072c24b2b",
  "a59387a4cd49b4566bd552755cabdfa1c81d962eea7194270ddd0a4f89e014f4",
  "37ea18fcabb332676b305ae4ea023aa4bfbf49b76d666f611df9c66869e485d0",
  "ea6aa5c7de0bd02739022fc03e0a1178966bbe08506ced844685c05682b63ba8",
  "1efc7fc2e9167a8b163b2bd68085803928e9cf0db08c2032dc865d763a22bc93",
  "768b6046621ffcf5a79c1bf61b8fd39c9d6554edd3d1df89008f38967feee52b",
  "c91f573f3497cb0d3ea783388d583cf40807f315bbd30cf11589e764c9f66dbb",
  "acd537088be5d7233eaef5b629b7dda513173a321160db4237c0747bc3cb1b3e",
  "2ea6b3af60de4d2cbf7755a7063b79063ce850ab2aed158c9e0ab24d446f3fe8",
  "08076044e7913d2a8b81232f6ddd60d200a4122de028c372cb59ccd553b8d2ee",
  "430d47a39b5eb8f64288e4e6661518f7be79c00ecd73b9cb88bb907221af96f7",
  "ebad12a438a027a869ace3859a299bad8ad234b5a0bf5a7de50e0240a7db63fb",
  "ca9374087031fff30a10ab0c73d77e7acc262e3e1e5eeea7573374901d9700cb",
  "7a8acff745ea7229a7bc85b3fa2e7dff006e189b20d8e8046c09d6dc8362c82f",
  "c6a4dab850ce308789aaa8d472c74011f2e4d36b596e03804b58f020833d1beb",
  "a34cc7d1c01048ac27adc36e0d00da9f1d0109cae726b77cb0a96646fed2f4f5",
  "b9d4aaf33392f01167d762f380af298279345eee66df697cb1cc3fdb96fdc578",
  "94ae744bb03f68843bf0925c683061c486724e246241ea6b7b21787c3ce5304f",
  "30b3af3b5bb30921c630ad3691c02a67d70b7a1ad0bf03b740325f67632d1f36",
  "dc2fbf880f0c50a2906a8beea98214e20953eaeb35823b94514e1c3cc34c2a48",
  "9bc0a1f014a4d87519e1bb36ffeafecb1bc47081b4b96f771c3d700d9ef44c59",
  "7635ab3dbaa1f0fb43397166d7e6ab0abfafe4a731cab9c2f1c666bf663882b5",
  "ae70a8b6f29dcb5f8f62a383c2e294c186b6ebaa4f148e348de578fb1e611573",
  "d1bbb2474313b66ba4a0755095eb716e3f486fd771dce3d3f780d6ac01be7fa7",
  "24f3ae5576b1fb0a306a1cddf1a5b92c98041fd199ee541b73814d2d18aad8b8",
  "79167820f92944e3f2e34e5f331cfea5cb17a88b5d06d2adfb53413d7fc1886c",
  "050bb39b367313f0e0a3c9d2db819149e03b71d0240ee8a33e2bf2c32e3ab089",
  "4d05c50d941edcf18aef5298603326c0fa91521e08a0044948486bd5db9bf2e6",
].join("");
const MLDSA65_PUBLIC_KEY = Buffer.from(MLDSA65_PUBLIC_KEY_HEX, "hex");
// SPKI DER header for ML-DSA-65 (RFC 9881).
const MLDSA65_SPKI_HEADER = Buffer.from([
  0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
  0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
]);
const MLDSA65_SIGNATURE_BYTES = 3309;
// Last release without ML-DSA-65 signatures. A package of a later version
// must ship a .mldsa65.sig next to the binary.
const MLDSA_REQUIRED_AFTER_VERSION = "3.53.0";

const failure = (code, message) => ({ ok: false, code, message });

const validateArtifact = (artifact) => {
  if (
    !artifact ||
    typeof artifact !== "object" ||
    typeof artifact.packageName !== "string" ||
    typeof artifact.packageVersion !== "string" ||
    typeof artifact.manifestPath !== "string" ||
    typeof artifact.binaryName !== "string" ||
    typeof artifact.binaryPath !== "string"
  ) {
    return failure("artifact-invalid", "similar-code binary artifact is incomplete");
  }
  const expectedBinaryName = artifact.packageName.includes("-win32-")
    ? "fallow-similar-code.exe"
    : "fallow-similar-code";
  if (!isPlatformPackage(artifact.packageName) || artifact.binaryName !== expectedBinaryName) {
    return failure(
      "package-mismatch",
      "similar-code artifact does not identify a supported platform package and binary",
    );
  }
  const manifestDirectory = path.resolve(path.dirname(artifact.manifestPath));
  const binaryDirectory = path.resolve(path.dirname(artifact.binaryPath));
  if (
    manifestDirectory !== binaryDirectory ||
    path.basename(artifact.manifestPath) !== "package.json" ||
    path.basename(artifact.binaryPath) !== artifact.binaryName
  ) {
    return failure(
      "package-mismatch",
      "similar-code binary and package manifest do not have the same package owner",
    );
  }
  return { ok: true };
};

const readManifestDigest = (artifact, readFile) => {
  let manifest;
  try {
    manifest = JSON.parse(readFile(artifact.manifestPath, "utf8"));
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return failure("manifest-invalid", `cannot read platform package manifest: ${message}`);
  }
  if (!manifest || typeof manifest !== "object") {
    return failure("manifest-invalid", "platform package manifest must be a JSON object");
  }
  if (manifest.name !== artifact.packageName) {
    return failure(
      "package-mismatch",
      `platform package ownership mismatch, expected ${artifact.packageName} but got ${String(manifest.name)}`,
    );
  }
  if (
    artifact.packageVersion !== ownManifest.version ||
    manifest.version !== artifact.packageVersion
  ) {
    return failure(
      "version-mismatch",
      `similar-code platform package must match companion version ${ownManifest.version}`,
    );
  }
  if (!manifest.fallowDigests || typeof manifest.fallowDigests !== "object") {
    return failure("digest-missing", "platform package manifest has no fallowDigests object");
  }
  const digest = manifest.fallowDigests[artifact.binaryName];
  if (digest === undefined) {
    return failure(
      "digest-missing",
      `platform package manifest has no SHA-256 digest for ${artifact.binaryName}`,
    );
  }
  if (typeof digest !== "string" || !/^sha256:[0-9a-f]{64}$/.test(digest)) {
    return failure(
      "digest-invalid",
      `platform package manifest has a malformed SHA-256 digest for ${artifact.binaryName}`,
    );
  }
  return { ok: true, digest: digest.slice("sha256:".length) };
};

const readBinary = (binaryPath, readFile) => {
  try {
    return { ok: true, bytes: readFile(binaryPath) };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return failure("read-error", `cannot read similar-code binary: ${message}`);
  }
};

const readSignature = (binaryPath, readFile) => {
  try {
    const signature = readFile(`${binaryPath}.sig`);
    return signature.length === 64
      ? { ok: true, signature }
      : failure("sig-invalid", "signature has an unexpected length");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return failure("sig-missing", `cannot read detached signature: ${message}`);
  }
};

const verifySignature = (binary, signature, verify, createPublicKey) => {
  try {
    const key = createPublicKey({
      key: Buffer.concat([SPKI_HEADER, PUBLIC_KEY]),
      format: "der",
      type: "spki",
    });
    return verify(null, binary, key, signature)
      ? { ok: true }
      : failure("sig-invalid", "Ed25519 signature verification failed");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return failure("sig-invalid", `Ed25519 signature verification failed: ${message}`);
  }
};

// True when node:crypto of this runtime can verify an ML-DSA-65 signature.
// When it returns false (the Node.js 22 line), the bundled pure JavaScript
// verifier in vendor/ml-dsa65.bundle.js checks the signature.
const isMldsaSupported = () => {
  try {
    const key = crypto.createPublicKey({
      key: Buffer.concat([MLDSA65_SPKI_HEADER, MLDSA65_PUBLIC_KEY]),
      format: "der",
      type: "spki",
    });
    return key.asymmetricKeyType === "ml-dsa-65";
  } catch {
    return false;
  }
};

// Parse a plain major.minor.patch version. A pre-release or build suffix
// does not parse.
const parseVersion = (value) => {
  const match = String(value)
    .trim()
    .match(/^v?(\d+)\.(\d+)\.(\d+)$/);
  return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null;
};

// True when a package of `version` must ship an ML-DSA-65 signature. A
// pre-release, a build suffix or a malformed version requires one, so a
// crafted label cannot skip the check.
const isMldsaRequired = (version) => {
  const parsed = parseVersion(version);
  const threshold = parseVersion(MLDSA_REQUIRED_AFTER_VERSION);
  if (!parsed || !threshold) return true;
  const index = parsed.findIndex((part, position) => part !== threshold[position]);
  return index !== -1 && parsed[index] > threshold[index];
};

const readMldsaSignature = (binaryPath, readFile) => {
  try {
    return { ok: true, signature: readFile(`${binaryPath}.mldsa65.sig`) };
  } catch (error) {
    if (error && error.code === "ENOENT") return { ok: true, signature: null };
    const message = error instanceof Error ? error.message : String(error);
    return failure("read-error", `cannot read ML-DSA-65 signature: ${message}`);
  }
};

// The bundle loads only on a runtime without ML-DSA-65 support in
// node:crypto, so other runtimes do not parse it.
const verifyWithBundle = (signature, binary, publicKey) => {
  const { ml_dsa65 } = require("./vendor/ml-dsa65.bundle.js");
  return ml_dsa65.verify(
    new Uint8Array(signature),
    new Uint8Array(binary),
    new Uint8Array(publicKey),
  );
};

const verifyMldsaSignature = (
  binary,
  artifact,
  { readFile, verify, createPublicKey, supported, publicKey },
) => {
  const read = readMldsaSignature(artifact.binaryPath, readFile);
  if (!read.ok) return read;
  if (read.signature === null) {
    return isMldsaRequired(artifact.packageVersion)
      ? failure("sig-missing", "ML-DSA-65 signature is missing")
      : { ok: true };
  }
  if (read.signature.length !== MLDSA65_SIGNATURE_BYTES) {
    return failure("sig-invalid", "ML-DSA-65 signature has an unexpected length");
  }
  try {
    const valid = supported
      ? verify(
          null,
          binary,
          createPublicKey({
            key: Buffer.concat([MLDSA65_SPKI_HEADER, publicKey]),
            format: "der",
            type: "spki",
          }),
          read.signature,
        )
      : verifyWithBundle(read.signature, binary, publicKey);
    return valid ? { ok: true } : failure("sig-invalid", "ML-DSA-65 signature verification failed");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return failure("sig-invalid", `ML-DSA-65 signature verification failed: ${message}`);
  }
};

const verifyDigest = (binary, expectedDigest) => {
  const actual = crypto.createHash("sha256").update(binary).digest();
  const expected = Buffer.from(expectedDigest, "hex");
  return crypto.timingSafeEqual(actual, expected)
    ? { ok: true }
    : failure("digest-mismatch", "embedded SHA-256 digest does not match the binary");
};

const verifyBinary = (
  artifact,
  {
    readFile = fs.readFileSync,
    verify = crypto.verify,
    createPublicKey = crypto.createPublicKey,
    mldsaSupported = isMldsaSupported(),
    mldsaPublicKey = MLDSA65_PUBLIC_KEY,
  } = {},
) => {
  const artifactResult = validateArtifact(artifact);
  if (!artifactResult.ok) return artifactResult;

  const manifestResult = readManifestDigest(artifact, readFile);
  if (!manifestResult.ok) return manifestResult;

  const binaryResult = readBinary(artifact.binaryPath, readFile);
  if (!binaryResult.ok) return binaryResult;

  const signatureResult = readSignature(artifact.binaryPath, readFile);
  if (!signatureResult.ok) return signatureResult;

  const signatureVerification = verifySignature(
    binaryResult.bytes,
    signatureResult.signature,
    verify,
    createPublicKey,
  );
  if (!signatureVerification.ok) return signatureVerification;

  const mldsaVerification = verifyMldsaSignature(binaryResult.bytes, artifact, {
    readFile,
    verify,
    createPublicKey,
    supported: mldsaSupported,
    publicKey: mldsaPublicKey,
  });
  if (!mldsaVerification.ok) return mldsaVerification;

  const digestVerification = verifyDigest(binaryResult.bytes, manifestResult.digest);
  if (!digestVerification.ok) return digestVerification;
  return { ok: true };
};

module.exports = {
  MLDSA65_PUBLIC_KEY,
  MLDSA_REQUIRED_AFTER_VERSION,
  isMldsaRequired,
  PUBLIC_KEY,
  SPKI_HEADER,
  verifyBinary,
};
