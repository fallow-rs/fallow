import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const KEY_LENGTH = 32;
const HEX_LENGTH = KEY_LENGTH * 2;
const BASE64_PATTERN = /^[A-Za-z0-9+/]{43}=$/u;

const escapeRegExp = (value) => value.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");

const parseKeyBytes = (list, surface) => {
  const tokens = list
    .split(",")
    .map((token) => token.trim())
    .filter(Boolean);
  assert.equal(tokens.length, KEY_LENGTH, `${surface}: expected exactly ${KEY_LENGTH} key bytes`);

  const bytes = tokens.map((token, index) => {
    assert.match(token, /^(?:0|[1-9]\d{0,2})$/u, `${surface}: invalid byte ${index + 1}`);
    const value = Number(token);
    assert.ok(value <= 255, `${surface}: byte ${index + 1} is outside 0..255`);
    return value;
  });

  return Buffer.from(bytes);
};

export const parseEmbeddedPublicKey = (source, constantName, surface) => {
  const pattern = new RegExp(
    `\\bconst\\s+${escapeRegExp(constantName)}\\s*=\\s*Buffer\\.from\\(\\s*\\[([\\s\\S]*?)\\]\\s*\\)`,
    "u",
  );
  const match = source.match(pattern);
  assert.ok(match, `${surface}: missing ${constantName} Buffer.from array`);
  return parseKeyBytes(match[1], surface);
};

/** Parses `const NAME: [u8; 32] = [ ... ];` from Rust source. */
export const parseRustPublicKey = (source, constantName, surface) => {
  const pattern = new RegExp(
    `\\bconst\\s+${escapeRegExp(constantName)}\\s*:\\s*\\[u8;\\s*32\\]\\s*=\\s*\\[([\\s\\S]*?)\\]\\s*;`,
    "u",
  );
  const match = source.match(pattern);
  assert.ok(match, `${surface}: missing ${constantName} [u8; 32] array`);
  return parseKeyBytes(match[1], surface);
};

export const parseDocumentedPublicKey = (securityPolicy) => {
  const fingerprint = securityPolicy.match(
    /\*\*Public key fingerprint \(raw 32-byte Ed25519, hex\):\*\*\s*```[^\n]*\n([0-9a-fA-F]+)\n```/u,
  )?.[1];
  assert.ok(fingerprint, "SECURITY.md: missing public key fingerprint");
  assert.equal(
    fingerprint.length,
    HEX_LENGTH,
    `SECURITY.md: expected exactly ${HEX_LENGTH} fingerprint characters`,
  );

  const base64 = securityPolicy.match(/base64 form of the public key above \(`([^`]+)`\)/u)?.[1];
  assert.ok(base64, "SECURITY.md: missing base64 public key");
  assert.match(base64, BASE64_PATTERN, "SECURITY.md: public key is not canonical base64");

  return {
    fingerprint: Buffer.from(fingerprint, "hex"),
    base64: Buffer.from(base64, "base64"),
  };
};

export const decodeReleasePublicKey = (value) => {
  assert.ok(value, "release environment: ED25519_BINARY_SIGNING_PUBLIC_KEY is missing");
  assert.match(value, BASE64_PATTERN, "release environment: public key is not canonical base64");
  const key = Buffer.from(value, "base64");
  assert.equal(
    key.length,
    KEY_LENGTH,
    `release environment: expected exactly ${KEY_LENGTH} public key bytes`,
  );
  return key;
};

export const assertSigningKeyParity = ({
  vscodeSource,
  npmVerifierSource,
  companionVerifierSource,
  rustProviderSource,
  zedSource,
  securityPolicy,
  releasePublicKey,
}) => {
  const vscodeKey = parseEmbeddedPublicKey(
    vscodeSource,
    "BINARY_SIGNING_PUBLIC_KEY",
    "VS Code extension",
  );
  const npmKey = parseEmbeddedPublicKey(npmVerifierSource, "EMBEDDED_PUBLIC_KEY", "npm verifier");
  const companionKey = parseEmbeddedPublicKey(
    companionVerifierSource,
    "PUBLIC_KEY",
    "similar-code companion verifier",
  );
  const rustProviderKey = parseRustPublicKey(
    rustProviderSource,
    "RELEASE_BINARY_SIGNING_KEY",
    "Rust release signature check",
  );
  const zedKey = parseRustPublicKey(zedSource, "BINARY_SIGNING_VERIFY_KEY", "Zed extension");
  const documented = parseDocumentedPublicKey(securityPolicy);

  assert.deepEqual(npmKey, vscodeKey, "npm verifier: embedded public key differs from VS Code");
  assert.deepEqual(
    companionKey,
    vscodeKey,
    "similar-code companion verifier: embedded public key differs from VS Code",
  );
  assert.deepEqual(
    rustProviderKey,
    vscodeKey,
    "Rust release signature check: embedded public key differs from VS Code",
  );
  assert.deepEqual(zedKey, vscodeKey, "Zed extension: embedded public key differs from VS Code");
  assert.deepEqual(
    documented.fingerprint,
    vscodeKey,
    "SECURITY.md: hex fingerprint differs from embedded public key",
  );
  assert.deepEqual(
    documented.base64,
    vscodeKey,
    "SECURITY.md: base64 public key differs from embedded public key",
  );

  if (releasePublicKey !== undefined) {
    assert.deepEqual(
      decodeReleasePublicKey(releasePublicKey),
      vscodeKey,
      "release environment: public key differs from committed public key",
    );
  }

  return vscodeKey;
};

// ML-DSA-65 (FIPS 204) release key. Each verifier holds the raw 1952-byte
// key as hex: JavaScript as `const MLDSA65_PUBLIC_KEY_HEX = [...].join("")`,
// Rust as `const MLDSA65_PUBLIC_KEY_HEX: &str = concat!(...)`. Each verifier
// also holds `MLDSA_REQUIRED_AFTER_VERSION`, the last release without
// ML-DSA-65 signatures.
const MLDSA65_KEY_LENGTH = 1952;

/** SPKI DER header of an ML-DSA-65 public key (RFC 9881). */
export const MLDSA65_SPKI_HEADER = Buffer.from([
  0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
  0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
]);

const parseHexChunks = (body, surface) => {
  const chunks = [...body.matchAll(/"([^"]*)"/gu)].map((match) => match[1]);
  const hex = chunks.join("");
  assert.match(hex, /^[0-9a-f]*$/u, `${surface}: ML-DSA-65 key is not lowercase hex`);
  assert.equal(
    hex.length,
    MLDSA65_KEY_LENGTH * 2,
    `${surface}: expected exactly ${MLDSA65_KEY_LENGTH} ML-DSA-65 key bytes`,
  );
  return Buffer.from(hex, "hex");
};

/** Parses `const MLDSA65_PUBLIC_KEY_HEX = [ "..", ... ].join("");` from JavaScript. */
export const parseJsMldsaKey = (source, surface) => {
  const match = source.match(
    /\bconst\s+MLDSA65_PUBLIC_KEY_HEX\s*=\s*\[([\s\S]*?)\]\s*\.join\(\s*""\s*\)/u,
  );
  assert.ok(match, `${surface}: missing MLDSA65_PUBLIC_KEY_HEX array`);
  return parseHexChunks(match[1], surface);
};

/** Parses `const MLDSA65_PUBLIC_KEY_HEX: &str = concat!( "..", ... );` from Rust. */
export const parseRustMldsaKey = (source, surface) => {
  const match = source.match(
    /\bconst\s+MLDSA65_PUBLIC_KEY_HEX\s*:\s*&str\s*=\s*concat!\(([\s\S]*?)\)\s*;/u,
  );
  assert.ok(match, `${surface}: missing MLDSA65_PUBLIC_KEY_HEX`);
  return parseHexChunks(match[1], surface);
};

const parseRequiredAfterVersion = (source, surface) => {
  const version = source.match(
    /\bconst\s+MLDSA_REQUIRED_AFTER_VERSION\s*(?::\s*&str\s*)?=\s*"([^"]+)"\s*;/u,
  )?.[1];
  assert.ok(version, `${surface}: missing MLDSA_REQUIRED_AFTER_VERSION`);
  assert.match(
    version,
    /^\d+\.\d+\.\d+$/u,
    `${surface}: MLDSA_REQUIRED_AFTER_VERSION is malformed`,
  );
  return version;
};

export const parseDocumentedMldsaFingerprint = (securityPolicy) => {
  const fingerprint = securityPolicy.match(
    /\*\*ML-DSA-65 public key fingerprint \(SHA-256 of the raw 1952-byte key, hex\):\*\*\s*```[^\n]*\n([0-9a-f]{64})\n```/u,
  )?.[1];
  assert.ok(fingerprint, "SECURITY.md: missing ML-DSA-65 public key fingerprint");
  return fingerprint;
};

export const decodeReleaseMldsaPublicKey = (value) => {
  assert.ok(value, "release environment: MLDSA65_BINARY_SIGNING_PUBLIC_KEY is missing");
  const spki = Buffer.from(value.trim(), "base64");
  assert.equal(
    spki.length,
    MLDSA65_SPKI_HEADER.length + MLDSA65_KEY_LENGTH,
    `release environment: expected a ${MLDSA65_SPKI_HEADER.length + MLDSA65_KEY_LENGTH}-byte ML-DSA-65 SPKI public key`,
  );
  assert.deepEqual(
    spki.subarray(0, MLDSA65_SPKI_HEADER.length),
    MLDSA65_SPKI_HEADER,
    "release environment: MLDSA65_BINARY_SIGNING_PUBLIC_KEY is not an ML-DSA-65 SPKI key",
  );
  return spki.subarray(MLDSA65_SPKI_HEADER.length);
};

export const assertMldsaKeyParity = ({
  vscodeSource,
  npmVerifierSource,
  companionVerifierSource,
  rustProviderSource,
  zedSource,
  securityPolicy,
  releasePublicKey,
}) => {
  const key = parseJsMldsaKey(vscodeSource, "VS Code extension");
  const version = parseRequiredAfterVersion(vscodeSource, "VS Code extension");
  for (const [surface, source, parse] of [
    ["npm verifier", npmVerifierSource, parseJsMldsaKey],
    ["similar-code companion verifier", companionVerifierSource, parseJsMldsaKey],
    ["Rust release signature check", rustProviderSource, parseRustMldsaKey],
    ["Zed extension", zedSource, parseRustMldsaKey],
  ]) {
    assert.deepEqual(
      parse(source, surface),
      key,
      `${surface}: ML-DSA-65 public key differs from VS Code`,
    );
    assert.equal(
      parseRequiredAfterVersion(source, surface),
      version,
      `${surface}: MLDSA_REQUIRED_AFTER_VERSION differs from VS Code`,
    );
  }
  assert.equal(
    parseDocumentedMldsaFingerprint(securityPolicy),
    createHash("sha256").update(key).digest("hex"),
    "SECURITY.md: ML-DSA-65 fingerprint differs from the embedded public key",
  );
  if (releasePublicKey !== undefined) {
    assert.deepEqual(
      decodeReleaseMldsaPublicKey(releasePublicKey),
      key,
      "release environment: ML-DSA-65 public key differs from committed public key",
    );
  }
  return { key, version };
};

const repositorySources = (root) => ({
  vscodeSource: readFileSync(resolve(root, "editors/vscode/src/download.ts"), "utf8"),
  npmVerifierSource: readFileSync(resolve(root, "npm/fallow/scripts/verify-binary.js"), "utf8"),
  companionVerifierSource: readFileSync(
    resolve(root, "npm/fallow-similar-code/scripts/verify-binary.js"),
    "utf8",
  ),
  rustProviderSource: readFileSync(resolve(root, "crates/api/src/release_signature.rs"), "utf8"),
  zedSource: readFileSync(resolve(root, "editors/zed/src/fallow.rs"), "utf8"),
  securityPolicy: readFileSync(resolve(root, "SECURITY.md"), "utf8"),
});

const REPOSITORY_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export const checkRepositorySigningKeyParity = ({
  root = REPOSITORY_ROOT,
  releasePublicKey,
} = {}) => assertSigningKeyParity({ ...repositorySources(root), releasePublicKey });

export const checkRepositoryMldsaKeyParity = ({ root = REPOSITORY_ROOT, releasePublicKey } = {}) =>
  assertMldsaKeyParity({ ...repositorySources(root), releasePublicKey });

const isDirectInvocation =
  process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isDirectInvocation) {
  const args = process.argv.slice(2);
  const mode = args[0];
  assert.ok(
    args.length === 0 ||
      (args.length === 1 && (mode === "--release-env" || mode === "--print-mldsa65-spki")),
    "usage: node scripts/signing-key-parity.mjs [--release-env | --print-mldsa65-spki]",
  );
  // With --release-env an absent variable must fail like an empty one, not
  // skip the release check.
  const releaseEnv = mode === "--release-env";
  checkRepositorySigningKeyParity({
    releasePublicKey: releaseEnv
      ? (process.env.ED25519_BINARY_SIGNING_PUBLIC_KEY ?? "")
      : undefined,
  });
  const { key } = checkRepositoryMldsaKeyParity({
    releasePublicKey: releaseEnv
      ? (process.env.MLDSA65_BINARY_SIGNING_PUBLIC_KEY ?? "")
      : undefined,
  });
  if (mode === "--print-mldsa65-spki") {
    process.stdout.write(Buffer.concat([MLDSA65_SPKI_HEADER, key]).toString("base64"));
  } else {
    console.log("Signing public-key parity verified.");
  }
}
