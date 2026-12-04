import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, createPublicKey } from "node:crypto";
import { resolve } from "node:path";
import { test } from "node:test";
import {
  MLDSA65_SPKI_HEADER,
  assertMldsaKeyParity,
  assertSigningKeyParity,
  checkRepositoryMldsaKeyParity,
  checkRepositorySigningKeyParity,
  decodeReleaseMldsaPublicKey,
  decodeReleasePublicKey,
  parseEmbeddedPublicKey,
  parseJsMldsaKey,
  parseRustMldsaKey,
} from "./signing-key-parity.mjs";

const bytes = Array.from({ length: 32 }, (_, index) => index);
const key = Buffer.from(bytes);
const embedded = (name, values = bytes) => `const ${name} = Buffer.from([
  ${values.join(", ")},
]);`;
const rustConstant = (name, values = bytes) => `const ${name}: [u8; 32] = [
    ${values.join(", ")},
];`;
const securityPolicy = (value = key) => `**Public key fingerprint (raw 32-byte Ed25519, hex):**

\`\`\`
${value.toString("hex")}
\`\`\`

The base64 form of the public key above (\`${value.toString("base64")}\`) is canonical.
`;
const surfaces = (overrides = {}) => ({
  vscodeSource: embedded("BINARY_SIGNING_PUBLIC_KEY"),
  npmVerifierSource: embedded("EMBEDDED_PUBLIC_KEY"),
  companionVerifierSource: embedded("PUBLIC_KEY"),
  rustProviderSource: rustConstant("RELEASE_BINARY_SIGNING_KEY"),
  zedSource: rustConstant("BINARY_SIGNING_VERIFY_KEY"),
  securityPolicy: securityPolicy(),
  ...overrides,
});

test("current repository signing public keys agree", () => {
  assert.equal(checkRepositorySigningKeyParity().length, 32);
});

test("embedded public key parsing requires a complete byte array", () => {
  assert.throws(
    () => parseEmbeddedPublicKey(embedded("KEY", bytes.slice(0, 31)), "KEY", "fixture"),
    /expected exactly 32 key bytes/u,
  );
  assert.throws(
    () =>
      parseEmbeddedPublicKey(
        embedded("KEY", [...bytes.slice(0, 31), "not-a-byte"]),
        "KEY",
        "fixture",
      ),
    /invalid byte 32/u,
  );
});

test("either embedded consumer fails with its named surface", () => {
  const changed = [...bytes];
  changed[0] = 255;

  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({ vscodeSource: embedded("BINARY_SIGNING_PUBLIC_KEY", changed) }),
      ),
    /npm verifier: embedded public key differs from VS Code/u,
  );
  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({ npmVerifierSource: embedded("EMBEDDED_PUBLIC_KEY", changed) }),
      ),
    /npm verifier: embedded public key differs from VS Code/u,
  );
  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({ companionVerifierSource: embedded("PUBLIC_KEY", changed) }),
      ),
    /similar-code companion verifier: embedded public key differs from VS Code/u,
  );
  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({ rustProviderSource: rustConstant("RELEASE_BINARY_SIGNING_KEY", changed) }),
      ),
    /Rust release signature check: embedded public key differs from VS Code/u,
  );
  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({ zedSource: rustConstant("BINARY_SIGNING_VERIFY_KEY", changed) }),
      ),
    /Zed extension: embedded public key differs from VS Code/u,
  );
});

test("documented hex and base64 drift identify SECURITY.md", () => {
  const changed = Buffer.from(key);
  changed[0] = 255;

  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({
          securityPolicy: securityPolicy().replace(key.toString("hex"), changed.toString("hex")),
        }),
      ),
    /SECURITY\.md: hex fingerprint differs/u,
  );
  assert.throws(
    () =>
      assertSigningKeyParity(
        surfaces({
          securityPolicy: securityPolicy().replace(
            key.toString("base64"),
            changed.toString("base64"),
          ),
        }),
      ),
    /SECURITY\.md: base64 public key differs/u,
  );
});

test("release public key accepts parity and rejects drift", () => {
  assert.deepEqual(decodeReleasePublicKey(key.toString("base64")), key);
  assert.equal(
    assertSigningKeyParity(surfaces({ releasePublicKey: key.toString("base64") })).length,
    32,
  );

  const changed = Buffer.from(key);
  changed[0] = 255;
  assert.throws(
    () => assertSigningKeyParity(surfaces({ releasePublicKey: changed.toString("base64") })),
    /release environment: public key differs from committed public key/u,
  );
});

test("signing-key-parity.mjs checks the release key when Node starts it", () => {
  // An all-zero key is fake, so the release check must report drift.
  const fakeKey = Buffer.alloc(32).toString("base64");
  const result = spawnSync(process.execPath, ["scripts/signing-key-parity.mjs", "--release-env"], {
    cwd: resolve(import.meta.dirname, ".."),
    encoding: "utf8",
    env: { ED25519_BINARY_SIGNING_PUBLIC_KEY: fakeKey, PATH: process.env.PATH ?? "" },
  });

  assert.equal(result.status, 1, result.stderr);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /release environment: public key differs from committed public key/u);
});

test("signing-key-parity.mjs --release-env fails when the release key is absent", () => {
  const result = spawnSync(process.execPath, ["scripts/signing-key-parity.mjs", "--release-env"], {
    cwd: resolve(import.meta.dirname, ".."),
    encoding: "utf8",
    env: { PATH: process.env.PATH ?? "" },
  });

  assert.equal(result.status, 1, result.stdout);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /release environment: ED25519_BINARY_SIGNING_PUBLIC_KEY is missing/u);
});

const mldsaKey = Buffer.from(Array.from({ length: 1952 }, (_, index) => (index * 7) % 256));
const hexChunks = (value) => value.toString("hex").match(/.{1,64}/gu);
const jsMldsa = (value = mldsaKey, version = "3.53.0") => `const MLDSA65_PUBLIC_KEY_HEX = [
${hexChunks(value)
  .map((chunk) => `  "${chunk}",`)
  .join("\n")}
].join("");
const MLDSA_REQUIRED_AFTER_VERSION = "${version}";`;
const rustMldsa = (
  value = mldsaKey,
  version = "3.53.0",
) => `pub const MLDSA_REQUIRED_AFTER_VERSION: &str = "${version}";
const MLDSA65_PUBLIC_KEY_HEX: &str = concat!(
${hexChunks(value)
  .map((chunk) => `    "${chunk}",`)
  .join("\n")}
);`;
const mldsaPolicy = (
  value = mldsaKey,
) => `**ML-DSA-65 public key fingerprint (SHA-256 of the raw 1952-byte key, hex):**

\`\`\`
${createHash("sha256").update(value).digest("hex")}
\`\`\`
`;
const mldsaSurfaces = (overrides = {}) => ({
  vscodeSource: jsMldsa(),
  npmVerifierSource: jsMldsa(),
  companionVerifierSource: jsMldsa(),
  rustProviderSource: rustMldsa(),
  zedSource: rustMldsa().replace("pub const", "const"),
  securityPolicy: mldsaPolicy(),
  ...overrides,
});

test("current repository ML-DSA-65 keys and thresholds agree", () => {
  const { key: committed, version } = checkRepositoryMldsaKeyParity();
  assert.equal(committed.length, 1952);
  assert.equal(version, "3.53.0");
  const spki = createPublicKey({
    key: Buffer.concat([MLDSA65_SPKI_HEADER, committed]),
    format: "der",
    type: "spki",
  });
  assert.equal(spki.asymmetricKeyType, "ml-dsa-65");
});

test("ML-DSA-65 key parsing requires 1952 bytes of hex", () => {
  assert.deepEqual(parseJsMldsaKey(jsMldsa(), "fixture"), mldsaKey);
  assert.deepEqual(parseRustMldsaKey(rustMldsa(), "fixture"), mldsaKey);
  assert.throws(
    () => parseJsMldsaKey(jsMldsa(mldsaKey.subarray(0, 1951)), "fixture"),
    /fixture: expected exactly 1952 ML-DSA-65 key bytes/u,
  );
  assert.throws(
    () => parseRustMldsaKey(rustMldsa().replace(/"[0-9a-f]{4}/u, '"zz00'), "fixture"),
    /fixture: ML-DSA-65 key is not lowercase hex/u,
  );
  assert.throws(
    () => parseJsMldsaKey("const OTHER = 1;", "fixture"),
    /fixture: missing MLDSA65_PUBLIC_KEY_HEX/u,
  );
});

test("each ML-DSA-65 key copy fails with its named surface", () => {
  assert.deepEqual(assertMldsaKeyParity(mldsaSurfaces()).key, mldsaKey);
  const changed = Buffer.from(mldsaKey);
  changed[100] ^= 1;
  for (const [surface, field, source] of [
    ["npm verifier", "npmVerifierSource", jsMldsa(changed)],
    ["similar-code companion verifier", "companionVerifierSource", jsMldsa(changed)],
    ["Rust release signature check", "rustProviderSource", rustMldsa(changed)],
    ["Zed extension", "zedSource", rustMldsa(changed)],
  ]) {
    assert.throws(
      () => assertMldsaKeyParity(mldsaSurfaces({ [field]: source })),
      new RegExp(`${surface}: ML-DSA-65 public key differs from VS Code`, "u"),
    );
  }
  assert.throws(
    () => assertMldsaKeyParity(mldsaSurfaces({ securityPolicy: mldsaPolicy(changed) })),
    /SECURITY\.md: ML-DSA-65 fingerprint differs from the embedded public key/u,
  );
});

test("each MLDSA_REQUIRED_AFTER_VERSION copy must agree", () => {
  for (const [surface, field, source] of [
    ["npm verifier", "npmVerifierSource", jsMldsa(mldsaKey, "3.54.0")],
    ["similar-code companion verifier", "companionVerifierSource", jsMldsa(mldsaKey, "3.54.0")],
    ["Rust release signature check", "rustProviderSource", rustMldsa(mldsaKey, "3.54.0")],
    ["Zed extension", "zedSource", rustMldsa(mldsaKey, "3.54.0")],
  ]) {
    assert.throws(
      () => assertMldsaKeyParity(mldsaSurfaces({ [field]: source })),
      new RegExp(`${surface}: MLDSA_REQUIRED_AFTER_VERSION differs from VS Code`, "u"),
    );
  }
  assert.throws(
    () =>
      assertMldsaKeyParity(
        mldsaSurfaces({
          vscodeSource: jsMldsa().replace(/MLDSA_REQUIRED_AFTER_VERSION[^\n]*/u, ""),
        }),
      ),
    /VS Code extension: missing MLDSA_REQUIRED_AFTER_VERSION/u,
  );
});

test("the ML-DSA-65 release variable must hold the committed key as SPKI DER", () => {
  const spki = Buffer.concat([MLDSA65_SPKI_HEADER, mldsaKey]).toString("base64");
  assert.deepEqual(decodeReleaseMldsaPublicKey(spki), mldsaKey);
  assert.deepEqual(assertMldsaKeyParity(mldsaSurfaces({ releasePublicKey: spki })).key, mldsaKey);

  const changed = Buffer.from(mldsaKey);
  changed[0] ^= 1;
  assert.throws(
    () =>
      assertMldsaKeyParity(
        mldsaSurfaces({
          releasePublicKey: Buffer.concat([MLDSA65_SPKI_HEADER, changed]).toString("base64"),
        }),
      ),
    /release environment: ML-DSA-65 public key differs from committed public key/u,
  );
  assert.throws(
    () => decodeReleaseMldsaPublicKey(mldsaKey.toString("base64")),
    /release environment: expected a 1974-byte ML-DSA-65 SPKI public key/u,
  );
  assert.throws(
    () => decodeReleaseMldsaPublicKey(""),
    /release environment: MLDSA65_BINARY_SIGNING_PUBLIC_KEY is missing/u,
  );
});

test("signing-key-parity.mjs --release-env needs the ML-DSA-65 variable", () => {
  const result = spawnSync(process.execPath, ["scripts/signing-key-parity.mjs", "--release-env"], {
    cwd: resolve(import.meta.dirname, ".."),
    encoding: "utf8",
    env: {
      ED25519_BINARY_SIGNING_PUBLIC_KEY: "g05v13Mz5u7fd5NHxxCstAPS2CNNVZ9e18h+VSreC9E=",
      PATH: process.env.PATH ?? "",
    },
  });
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stderr, /MLDSA65_BINARY_SIGNING_PUBLIC_KEY is missing/u);
});

test("signing-key-parity.mjs --print-mldsa65-spki prints the committed SPKI key", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/signing-key-parity.mjs", "--print-mldsa65-spki"],
    { cwd: resolve(import.meta.dirname, ".."), encoding: "utf8" },
  );
  assert.equal(result.status, 0, result.stderr);
  const spki = Buffer.from(result.stdout, "base64");
  assert.equal(spki.length, 1974);
  assert.deepEqual(spki.subarray(22), checkRepositoryMldsaKeyParity().key);
});
