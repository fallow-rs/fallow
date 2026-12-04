// ML-DSA-65-verify a file and its signature against the public key in
// MLDSA65_BINARY_SIGNING_PUBLIC_KEY.
//
// The variable holds the base64 SPKI DER form of the public key (1974 bytes).
// The check is pure ML-DSA-65 (FIPS 204) with an empty context.
//
// Usage:
//   node verify-binary-mldsa.mjs <input-file> <input-sig>

import { readFileSync } from "node:fs";
import { createPublicKey, verify } from "node:crypto";

const SPKI_BYTES = 1974;

const [, , filePath, sigPath] = process.argv;
if (!filePath || !sigPath) {
  console.error("usage: verify-binary-mldsa.mjs <input-file> <input-sig>");
  process.exit(1);
}

const spkiB64 = process.env.MLDSA65_BINARY_SIGNING_PUBLIC_KEY;
if (!spkiB64 || !spkiB64.trim()) {
  console.error("MLDSA65_BINARY_SIGNING_PUBLIC_KEY env var is required");
  process.exit(1);
}

const spki = Buffer.from(spkiB64.trim(), "base64");
if (spki.length !== SPKI_BYTES) {
  console.error(
    `expected a ${SPKI_BYTES}-byte ML-DSA-65 SPKI public key, got ${spki.length} bytes`,
  );
  process.exit(1);
}

const publicKey = createPublicKey({ key: spki, format: "der", type: "spki" });
if (publicKey.asymmetricKeyType !== "ml-dsa-65") {
  console.error(`expected an ML-DSA-65 public key, got ${publicKey.asymmetricKeyType}`);
  process.exit(1);
}

if (!verify(null, readFileSync(filePath), publicKey, readFileSync(sigPath))) {
  console.error(`ml-dsa-65 verification FAILED for ${filePath}`);
  process.exit(1);
}

console.log(`ml-dsa-65 verification ok: ${filePath}`);
