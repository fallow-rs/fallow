// ML-DSA-65-sign a file with the private key in MLDSA65_BINARY_SIGNING_PRIVATE_KEY.
//
// The secret holds a PKCS#8 PEM ML-DSA-65 private key, as
// `openssl genpkey -algorithm ML-DSA-65` writes it. The script makes a pure
// ML-DSA-65 signature (FIPS 204) with an empty context. The signature is the
// raw 3309-byte value.
//
// Usage:
//   node sign-binary-mldsa.mjs <input-file> <output-sig>

import { readFileSync, writeFileSync } from "node:fs";
import { createPrivateKey, sign } from "node:crypto";

const SIGNATURE_BYTES = 3309;

const [, , inputPath, outputPath] = process.argv;
if (!inputPath || !outputPath) {
  console.error("usage: sign-binary-mldsa.mjs <input-file> <output-sig>");
  process.exit(1);
}

const pem = process.env.MLDSA65_BINARY_SIGNING_PRIVATE_KEY;
if (!pem || !pem.trim()) {
  console.error("MLDSA65_BINARY_SIGNING_PRIVATE_KEY env var is required");
  process.exit(1);
}

let privateKey;
try {
  privateKey = createPrivateKey(pem);
} catch (error) {
  console.error(`cannot read the ML-DSA-65 private key: ${error.message}`);
  process.exit(1);
}
if (privateKey.asymmetricKeyType !== "ml-dsa-65") {
  console.error(`expected an ML-DSA-65 private key, got ${privateKey.asymmetricKeyType}`);
  process.exit(1);
}

const signature = sign(null, readFileSync(inputPath), privateKey);
if (signature.length !== SIGNATURE_BYTES) {
  console.error(`unexpected signature length ${signature.length} (want ${SIGNATURE_BYTES})`);
  process.exit(1);
}

writeFileSync(outputPath, signature);
console.log(`wrote ${signature.length}-byte ML-DSA-65 signature to ${outputPath}`);
