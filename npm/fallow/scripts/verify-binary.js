// Ed25519 + ML-DSA-65 + SHA-256 binary verification for the fallow npm wrapper.
//
// Verifies each platform binary against the .sig (Ed25519) and .mldsa65.sig
// (ML-DSA-65, FIPS 204) files shipped alongside it in the
// @fallow-cli/<platform> package, then cross-checks the binary bytes against
// an expected SHA-256 digest. The release workflow writes the signatures
// with `.github/scripts/sign-binary.mjs` and
// `.github/scripts/sign-binary-mldsa.mjs`. The matching public keys are
// embedded below and are identical to the values that the VS Code extension
// at editors/vscode/src/download.ts holds.
//
// ML-DSA-65 policy: a present .mldsa65.sig must verify. A missing one is
// refused whenever the package version is known, unless the caller explicitly
// passes `allowMissingMldsa: true`. Only the GitHub Action passes it, for an
// exact pin of 3.53.0 or older in its `version` input or in package.json.
// node:crypto checks the signature when the runtime supports ML-DSA-65. On
// an older runtime (the Node.js 22 line), the bundled pure JavaScript
// verifier in vendor/ml-dsa65.bundle.js checks it. So every supported Node.js
// release checks both signatures.
//
// SHA-256 digest source (in order of preference, refs #465 and #597):
//   1. `fallowDigests` field in the platform package's package.json, written
//      at release time by the `npm-prep` job. This is the steady-state path:
//      no network traffic, immune to GitHub API rate limits.
//   2. Fallback: GitHub Release asset digest via the public REST API. Kept
//      for backwards compatibility with platform packages published before
//      #597 that lack the embedded field. Shared-IP CI runners (Buildkite,
//      pooled GHA runners) can exceed the 60 req/hr unauthenticated limit;
//      that failure mode is what motivated #597.
//
// Reached from scripts/lazy-verify.js on every bin/fallow, bin/fallow-lsp and
// bin/fallow-mcp invocation, and from the GitHub Action installer at
// action/scripts/install.sh. There is no postinstall hook: npm RFC 868 made
// lifecycle scripts unreliable, and a CI gate fails the build if
// scripts/postinstall.js reappears in the packed tarball. The escape hatch
// FALLOW_SKIP_BINARY_VERIFY=1 is documented in SECURITY.md.
//
// No external dependencies: uses node:crypto and node:fs only.

const crypto = require("node:crypto");
const fs = require("node:fs");
const https = require("node:https");
const path = require("node:path");
const {
  getPlatformPackageCandidates,
  resolveInstalledPlatformPackage,
} = require("./platform-package");

const GITHUB_REPO = "fallow-rs/fallow";
const DIGEST_TIMEOUT_MS = 10000;
const MAX_RELEASE_JSON_BYTES = 2 * 1024 * 1024;
const RELEASE_VERSION_RE = /^[0-9A-Za-z][0-9A-Za-z.+_-]{0,127}$/;

// 32-byte Ed25519 public key, identical to BINARY_SIGNING_PUBLIC_KEY in
// editors/vscode/src/download.ts and to the ED25519_BINARY_SIGNING_PUBLIC_KEY
// repo variable on fallow-rs/fallow. Embedded rather than fetched so verification
// works offline and cannot be silently downgraded by tampering with the network
// path.
const EMBEDDED_PUBLIC_KEY = Buffer.from([
  131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180, 3, 210, 216, 35, 77,
  85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
]);

// SPKI DER header for Ed25519 (RFC 8410). 12 bytes prepended to a 32-byte raw
// public key produces a complete SPKI structure that node:crypto.createPublicKey
// accepts directly.
const ED25519_SPKI_HEADER = Buffer.from([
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
const EMBEDDED_MLDSA65_PUBLIC_KEY = Buffer.from(MLDSA65_PUBLIC_KEY_HEX, "hex");

// SPKI DER header for ML-DSA-65 (RFC 9881). 22 bytes prepended to the raw
// public key produce a complete SPKI structure.
const MLDSA65_SPKI_HEADER = Buffer.from([
  0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03,
  0x12, 0x03, 0x82, 0x07, 0xa1, 0x00,
]);
const MLDSA65_SIGNATURE_BYTES = 3309;

const SKIP_ENV = "FALLOW_SKIP_BINARY_VERIFY";

// The capability probe result, computed once per process.
let mldsaSupportCache;

// True when node:crypto of this runtime can verify an ML-DSA-65 signature.
// When it returns false, the bundled verifier checks the signature.
// A runtime without ML-DSA support cannot import the ML-DSA-65 public key.
function isMldsaSupported() {
  if (mldsaSupportCache === undefined) {
    try {
      const key = crypto.createPublicKey({
        key: Buffer.concat([MLDSA65_SPKI_HEADER, EMBEDDED_MLDSA65_PUBLIC_KEY]),
        format: "der",
        type: "spki",
      });
      mldsaSupportCache = key.asymmetricKeyType === "ml-dsa-65";
    } catch {
      mldsaSupportCache = false;
    }
  }
  return mldsaSupportCache;
}

// Check an ML-DSA-65 signature with node:crypto when the runtime supports
// it, else with the bundled verifier. The bundle loads only on that path, so
// a runtime with ML-DSA support does not parse it. Returns true or false.
function verifyMldsa65(binaryBytes, signature, rawMldsaKey, useNodeCrypto) {
  if (useNodeCrypto) {
    const publicKey = crypto.createPublicKey({
      key: Buffer.concat([MLDSA65_SPKI_HEADER, rawMldsaKey]),
      format: "der",
      type: "spki",
    });
    return crypto.verify(null, binaryBytes, publicKey, signature);
  }
  const { ml_dsa65 } = require("./vendor/ml-dsa65.bundle.js");
  return ml_dsa65.verify(
    new Uint8Array(signature),
    new Uint8Array(binaryBytes),
    new Uint8Array(rawMldsaKey),
  );
}

function buildPublicKey(rawPubKey) {
  if (!Buffer.isBuffer(rawPubKey) || rawPubKey.length !== 32) {
    throw new Error("expected 32-byte raw Ed25519 public key");
  }
  const spki = Buffer.concat([ED25519_SPKI_HEADER, rawPubKey]);
  return crypto.createPublicKey({ key: spki, format: "der", type: "spki" });
}

function readRegularFileOrError(filePath, missingCode, label) {
  let stat;
  try {
    stat = fs.lstatSync(filePath);
  } catch (err) {
    if (err && err.code === "ENOENT") {
      return { ok: false, code: missingCode, message: `${label} not found at ${filePath}` };
    }
    return {
      ok: false,
      code: "read-error",
      message: `cannot read ${label} at ${filePath}: ${err.message}`,
    };
  }
  if (stat.isSymbolicLink()) {
    return {
      ok: false,
      code: "symlink-rejected",
      message: `${label} at ${filePath} is a symbolic link`,
    };
  }
  if (!stat.isFile()) {
    return {
      ok: false,
      code: "not-regular-file",
      message: `${label} at ${filePath} is not a regular file`,
    };
  }
  try {
    return { ok: true, bytes: fs.readFileSync(filePath), mtimeMs: stat.mtimeMs };
  } catch (err) {
    if (err && err.code === "ENOENT") {
      return { ok: false, code: missingCode, message: `${label} not found at ${filePath}` };
    }
    return {
      ok: false,
      code: "read-error",
      message: `cannot read ${label} at ${filePath}: ${err.message}`,
    };
  }
}

// `preloadedBytes` lets a caller check several signatures against one read of
// the binary, so a file that changes between the checks cannot pass.
function _verifyWithKey(binaryPath, rawPubKey, preloadedBytes) {
  let binaryBytes = preloadedBytes;
  if (binaryBytes === undefined) {
    const binaryRead = readRegularFileOrError(binaryPath, "binary-missing", "binary");
    if (!binaryRead.ok) return binaryRead;
    binaryBytes = binaryRead.bytes;
  }

  const sigPath = `${binaryPath}.sig`;
  // Low-level result: the version-aware guidance is attached one layer up
  // in verifyOneBinary{,Sync}, which knows the resolved platform-package
  // version and can distinguish a pre-signing version from a >=2.77.0
  // package whose signature is missing (a tampering signal). Refs #944.
  const sigRead = readRegularFileOrError(sigPath, "sig-missing", "signature");
  if (!sigRead.ok) return sigRead;
  const signature = sigRead.bytes;

  if (signature.length !== 64) {
    return {
      ok: false,
      code: "sig-invalid",
      message: `signature at ${sigPath} has unexpected length ${signature.length} (want 64)`,
    };
  }

  let publicKey;
  try {
    publicKey = buildPublicKey(rawPubKey);
  } catch (err) {
    return {
      ok: false,
      code: "key-invalid",
      message: `cannot construct public key: ${err.message}`,
    };
  }

  let valid;
  try {
    valid = crypto.verify(null, binaryBytes, publicKey, signature);
  } catch (err) {
    return { ok: false, code: "sig-invalid", message: `crypto.verify threw: ${err.message}` };
  }
  if (!valid) {
    return {
      ok: false,
      code: "sig-invalid",
      message: `Ed25519 verification failed for ${binaryPath}`,
    };
  }
  return { ok: true };
}

// True when a package of `version` must ship ML-DSA-65 signatures. An unknown
// version returns false; every known version requires an ML-DSA-65 signature.
function isMldsaRequired(version) {
  return version !== undefined && version !== null;
}

// Check the .mldsa65.sig sibling of a binary. Returns { ok: true, mldsa65 }
// where `mldsa65` is "verified" or "not-present", or a failure.
function _verifyMldsaWithKey(
  binaryPath,
  binaryBytes,
  rawMldsaKey,
  version,
  useNodeCrypto,
  allowMissingMldsa,
) {
  const sigPath = `${binaryPath}.mldsa65.sig`;
  const sigRead = readRegularFileOrError(sigPath, "sig-missing", "ML-DSA-65 signature");
  if (!sigRead.ok) {
    if (sigRead.code === "sig-missing") {
      if (!allowMissingMldsa && isMldsaRequired(version)) {
        return sigRead;
      }
      return { ok: true, mldsa65: "not-present" };
    }
    return sigRead;
  }
  const signature = sigRead.bytes;
  if (signature.length !== MLDSA65_SIGNATURE_BYTES) {
    return {
      ok: false,
      code: "sig-invalid",
      message: `ML-DSA-65 signature at ${sigPath} has unexpected length ${signature.length} (want ${MLDSA65_SIGNATURE_BYTES})`,
    };
  }
  let valid;
  try {
    valid = verifyMldsa65(binaryBytes, signature, rawMldsaKey, useNodeCrypto);
  } catch (err) {
    return {
      ok: false,
      code: "sig-invalid",
      message: `ML-DSA-65 verification threw: ${err.message}`,
    };
  }
  if (!valid) {
    return {
      ok: false,
      code: "sig-invalid",
      message: `ML-DSA-65 verification failed for ${binaryPath}`,
    };
  }
  return { ok: true, mldsa65: "verified" };
}

// Check both signatures of a binary against a single read of the file.
// `keys` is { ed25519, mldsa65 } with raw public keys. `options.mldsaSupported`
// replaces the runtime probe (tests): false selects the bundled verifier.
function _verifyWithKeys(binaryPath, keys, version, options) {
  const binaryRead = readRegularFileOrError(binaryPath, "binary-missing", "binary");
  if (!binaryRead.ok) return binaryRead;
  const binaryBytes = binaryRead.bytes;

  const ed25519 = _verifyWithKey(binaryPath, keys.ed25519, binaryBytes);
  if (!ed25519.ok) {
    return ed25519;
  }
  const useNodeCrypto =
    options && typeof options.mldsaSupported === "boolean"
      ? options.mldsaSupported
      : isMldsaSupported();
  const allowMissingMldsa = Boolean(options && options.allowMissingMldsa);
  const mldsa = _verifyMldsaWithKey(
    binaryPath,
    binaryBytes,
    keys.mldsa65,
    version,
    useNodeCrypto,
    allowMissingMldsa,
  );
  if (!mldsa.ok) {
    return mldsa;
  }
  const sha256 = crypto.createHash("sha256").update(binaryBytes).digest("hex");
  return { ok: true, mldsa65: mldsa.mldsa65, sha256, mtimeMs: binaryRead.mtimeMs };
}

function verifyBinaryAt(binaryPath, version, options) {
  return _verifyWithKeys(
    binaryPath,
    { ed25519: EMBEDDED_PUBLIC_KEY, mldsa65: EMBEDDED_MLDSA65_PUBLIC_KEY },
    version,
    options,
  );
}

function normalizeDigest(digest) {
  if (typeof digest !== "string") {
    return null;
  }
  const lower = digest.trim().toLowerCase();
  const value = lower.startsWith("sha256:") ? lower.slice("sha256:".length) : lower;
  return /^[0-9a-f]{64}$/.test(value) ? value : null;
}

function sha256Hex(binaryPath) {
  const binaryRead = readRegularFileOrError(binaryPath, "binary-missing", "binary");
  if (!binaryRead.ok) return binaryRead;
  return {
    ok: true,
    digest: crypto.createHash("sha256").update(binaryRead.bytes).digest("hex"),
  };
}

function verifyDigestHex(actualHex, expectedDigest, binaryPath) {
  const normalized = normalizeDigest(expectedDigest);
  if (!normalized) {
    return {
      ok: false,
      code: "digest-invalid",
      message: `invalid SHA-256 digest '${expectedDigest}'`,
    };
  }
  const actualBuf = Buffer.from(actualHex, "hex");
  const expectedBuf = Buffer.from(normalized, "hex");
  if (actualBuf.length !== 32 || !crypto.timingSafeEqual(actualBuf, expectedBuf)) {
    return {
      ok: false,
      code: "digest-mismatch",
      message: `SHA-256 digest mismatch for ${binaryPath}: got ${actualHex}, want ${normalized}`,
    };
  }
  return { ok: true };
}

function verifyDigestAt(binaryPath, expectedDigest) {
  const normalized = normalizeDigest(expectedDigest);
  if (!normalized) {
    return {
      ok: false,
      code: "digest-invalid",
      message: `invalid SHA-256 digest '${expectedDigest}'`,
    };
  }

  const actual = sha256Hex(binaryPath);
  if (!actual.ok) {
    return actual;
  }
  return verifyDigestHex(actual.digest, normalized, binaryPath);
}

function httpsJson(url, redirects = 0, getFn = https.get) {
  return new Promise((resolve, reject) => {
    let settled = false;
    const resolveOnce = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    const rejectOnce = (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    };

    const request = getFn(
      url,
      { headers: { "User-Agent": "fallow-binary-verifier" }, timeout: DIGEST_TIMEOUT_MS },
      (response) => {
        if (
          response.statusCode &&
          response.statusCode >= 300 &&
          response.statusCode < 400 &&
          response.headers.location
        ) {
          response.resume();
          if (redirects >= 5) {
            rejectOnce(new Error("GitHub release API exceeded maximum redirects"));
            return;
          }
          let next;
          try {
            next = new URL(response.headers.location, url);
          } catch (err) {
            rejectOnce(new Error(`GitHub release API returned invalid redirect: ${err.message}`));
            return;
          }
          if (next.protocol !== "https:") {
            rejectOnce(new Error(`refusing non-HTTPS redirect to ${next.protocol}`));
            return;
          }
          httpsJson(next.href, redirects + 1, getFn).then(resolveOnce, rejectOnce);
          return;
        }

        const chunks = [];
        let totalBytes = 0;
        let ended = false;
        response.on("data", (chunk) => {
          if (settled) return;
          totalBytes += chunk.length;
          if (totalBytes > MAX_RELEASE_JSON_BYTES) {
            const err = new Error(
              `GitHub release API response exceeded ${MAX_RELEASE_JSON_BYTES} bytes`,
            );
            rejectOnce(err);
            request.destroy(err);
            return;
          }
          chunks.push(chunk);
        });
        response.on("aborted", () => {
          rejectOnce(new Error("GitHub release API response aborted before completion"));
        });
        response.on("error", (err) => {
          rejectOnce(err);
        });
        response.on("close", () => {
          if (!ended) {
            rejectOnce(new Error("GitHub release API connection closed before response completed"));
          }
        });
        response.on("end", () => {
          ended = true;
          if (settled) return;
          const body = Buffer.concat(chunks).toString("utf8");
          if (!response.statusCode || response.statusCode >= 400) {
            rejectOnce(
              new Error(
                `GitHub release API returned HTTP ${response.statusCode || "unknown"}: ${body.slice(0, 200)}`,
              ),
            );
            return;
          }
          try {
            resolveOnce(JSON.parse(body));
          } catch (err) {
            rejectOnce(new Error(`GitHub release API returned invalid JSON: ${err.message}`));
          }
        });
      },
    );
    request.on("timeout", () =>
      request.destroy(new Error(`timed out after ${DIGEST_TIMEOUT_MS}ms`)),
    );
    request.on("error", rejectOnce);
  });
}

const releaseDigestCache = new Map();

async function fetchReleaseDigest(version, assetName, fetchJson = httpsJson) {
  if (typeof version !== "string" || !RELEASE_VERSION_RE.test(version)) {
    throw new Error(`invalid release version '${String(version)}'`);
  }
  const key = version;
  let release = releaseDigestCache.get(key);
  if (!release) {
    const url = `https://api.github.com/repos/${GITHUB_REPO}/releases/tags/v${encodeURIComponent(version)}`;
    release = await fetchJson(url);
    releaseDigestCache.set(key, release);
  }
  const asset = Array.isArray(release.assets)
    ? release.assets.find((candidate) => candidate && candidate.name === assetName)
    : null;
  if (!asset) {
    throw new Error(`release v${version} does not contain asset ${assetName}`);
  }
  const digest = normalizeDigest(asset.digest);
  if (!digest) {
    throw new Error(`release asset ${assetName} is missing a valid SHA-256 digest`);
  }
  return digest;
}

function platformPackageDir(pkg, resolveFrom) {
  // require.resolve('<pkg>/package.json') is reliable across npm, pnpm, yarn,
  // bun. It returns the absolute path to the package's package.json; the
  // binaries sit next to it.
  const options = resolveFrom ? { paths: [resolveFrom] } : undefined;
  const manifestPath = require.resolve(`${pkg}/package.json`, options);
  return { dir: path.dirname(manifestPath), manifestPath };
}

// Read the SHA-256 digest for a binary embedded in the platform package's
// package.json (written by the npm-prep job at release time as
// `fallowDigests[<filename>]`). Returns the normalized digest hex or null
// when the manifest does not exist, cannot be parsed, lacks the field, or
// the value is malformed. Refs #597.
function readEmbeddedDigest(manifestPath, binaryFileName) {
  if (typeof manifestPath !== "string" || manifestPath.length === 0) {
    return null;
  }
  const read = readRegularFileOrError(manifestPath, "manifest-invalid", "manifest");
  if (!read.ok) {
    return null;
  }
  let manifest;
  try {
    manifest = JSON.parse(read.bytes.toString("utf8"));
  } catch {
    return null;
  }
  if (!manifest || typeof manifest !== "object") {
    return null;
  }
  const digests = manifest.fallowDigests;
  if (!digests || typeof digests !== "object") {
    return null;
  }
  return normalizeDigest(digests[binaryFileName]);
}

function binaryTargetsForPlatform(platformId) {
  // Derive the `.exe` suffix from the platformId, not from the live
  // process.platform. Production callers pass `<platform>-<arch>...` strings
  // that already encode windows-ness (`win32-x64-msvc`, `win32-arm64-msvc`),
  // and tests can synthesize a Windows verify without running on Windows.
  const isWindows = typeof platformId === "string" && platformId.startsWith("win32");
  const ext = isWindows ? ".exe" : "";
  // The platform package ships only the multicall CLI. The similar-code
  // provider ships in the `fallow-similar-code` package, whose own verifier
  // checks it.
  return [{ binary: `fallow${ext}`, asset: `fallow-${platformId}${ext}` }];
}

function isSkipRequested(env = process.env) {
  const v = env[SKIP_ENV];
  return v === "1" || v === "true" || v === "yes";
}

// `detect-libc` is a dependency of the installed `fallow` package. The GitHub
// Action runs this file from the Action checkout, which has no `node_modules`,
// so a plain `require` fails there. Without the fallback to the installed
// package, a glibc host looks for the musl package, which npm did not install.
function detectLibcFamily(resolveOptions) {
  try {
    return require("detect-libc").familySync();
  } catch {
    // Not next to this file; try the installed package.
  }
  if (resolveOptions === undefined) return undefined;
  try {
    return require(require.resolve("detect-libc", resolveOptions)).familySync();
  } catch {
    return undefined;
  }
}

// The same selection as the launcher in run-binary.js, so that verification
// checks the binary that the launcher runs.
function currentPlatformPackageName(resolveFrom) {
  const options = resolveFrom ? { paths: [resolveFrom] } : undefined;
  const libcFamily = process.platform === "linux" ? detectLibcFamily(options) : undefined;
  const candidates = getPlatformPackageCandidates(process.platform, process.arch, libcFamily);
  if (candidates.length === 0) return null;
  const installed = resolveInstalledPlatformPackage(candidates, (request) =>
    require.resolve(request, options),
  );
  return installed ? installed.pkg : candidates[0];
}

function readManifestForPackage(manifestPath, pkg) {
  const read = readRegularFileOrError(manifestPath, "manifest-invalid", "manifest");
  if (!read.ok) {
    return { ...read, package: pkg };
  }
  let manifest;
  try {
    manifest = JSON.parse(read.bytes.toString("utf8"));
  } catch (err) {
    return {
      ok: false,
      code: "manifest-invalid",
      message: `cannot read platform package manifest for ${pkg}: ${err.message}`,
      package: pkg,
    };
  }
  if (!manifest || typeof manifest !== "object") {
    return {
      ok: false,
      code: "manifest-invalid",
      message: `platform package ${pkg} manifest is not a JSON object`,
      package: pkg,
    };
  }
  if (pkg !== "<override>" && manifest.name !== pkg) {
    return {
      ok: false,
      code: "manifest-invalid",
      message: `platform package manifest name mismatch: expected ${pkg}, got ${String(manifest.name)}`,
      package: pkg,
    };
  }
  const version = manifest.version;
  if (typeof version !== "string" || !version.trim()) {
    return {
      ok: false,
      code: "manifest-invalid",
      message: `platform package ${pkg} does not declare a version`,
      package: pkg,
    };
  }
  return { ok: true, version };
}

// Shared platform-package resolution used by both the async and sync verify
// paths. Returns either { ok: true, dir, manifestPath, pkg, version, platformId }
// or { ok: false, code, message, package? } matching verifyInstalled's error
// shape. dirOverride is a test-only knob; production callers must not set it.
function resolvePlatformPackageForVerify(opts) {
  if (typeof opts.dirOverride === "string" && opts.dirOverride.length > 0) {
    return {
      ok: true,
      dir: opts.dirOverride,
      manifestPath: path.join(opts.dirOverride, "package.json"),
      pkg: "<override>",
      version: opts.version || "0.0.0",
      platformId: opts.platformId || "test-platform",
    };
  }

  const pkg = currentPlatformPackageName(opts.resolveFrom);
  if (!pkg) {
    return {
      ok: false,
      code: "platform-unsupported",
      message: `no prebuilt binary for ${process.platform}-${process.arch}`,
    };
  }

  let dir;
  let manifestPath;
  try {
    ({ dir, manifestPath } = platformPackageDir(pkg, opts.resolveFrom));
  } catch (err) {
    return {
      ok: false,
      code: "platform-package-missing",
      message: `platform package ${pkg} not installed: ${err.message}`,
      package: pkg,
    };
  }

  const manifest = readManifestForPackage(manifestPath, pkg);
  if (!manifest.ok) return manifest;

  return {
    ok: true,
    dir,
    manifestPath,
    pkg,
    version: manifest.version,
    platformId: pkg.replace(/^@fallow-cli\//, ""),
  };
}

// Signed platform binaries ship from fallow 2.77.0 onward (the `.sig` staging
// step, the `files` entries, and this verifier all landed in #488, first
// released in 2.77.0). A resolved version below this epoch has no signature and
// never will (npm is immutable), so its missing-sig failure is expected and the
// fix is to upgrade the pin. A version at or above the epoch whose signature is
// absent is a different, alarming case (tampered or incomplete package).
const SIGNING_EPOCH = [2, 77, 0];

// True when `version` is a parseable semver strictly below the signing epoch.
// An unparsable / unknown version returns false so the caller uses the
// cautious (possible-tampering) message rather than telling the user to bump.
function isPreSigningVersion(version) {
  if (typeof version !== "string") {
    return false;
  }
  const match = version.trim().match(/^(\d+)\.(\d+)\.(\d+)/);
  if (!match) {
    return false;
  }
  const parts = [Number(match[1]), Number(match[2]), Number(match[3])];
  for (let i = 0; i < SIGNING_EPOCH.length; i += 1) {
    if (parts[i] < SIGNING_EPOCH[i]) {
      return true;
    }
    if (parts[i] > SIGNING_EPOCH[i]) {
      return false;
    }
  }
  return false;
}

// Attach version-aware remediation to a `sig-missing` low-level result. Other
// failure codes pass through untouched. The split distinguishes a pre-signing
// version (no signature exists and never will, so the fix is to upgrade the
// pin) from a >=2.77.0 package whose signature is unexpectedly absent (a
// tampering signal). Each message gives the CONSTRUCTIVE fix only; the bypass
// escape hatch (FALLOW_SKIP_BINARY_VERIFY) is owned by the caller's trailer and
// SECURITY.md, deliberately not surfaced here so a tampering victim is never
// nudged to bypass and the env is not normalized in CI logs.
// The first release with ML-DSA-65 signatures. Only the error text uses it:
// the signature policy is in isMldsaRequired.
const MLDSA_EPOCH = [3, 54, 0];

function describeMldsaMissing(message, version) {
  const match =
    typeof version === "string" ? version.trim().match(/^v?(\d+)\.(\d+)\.(\d+)$/) : null;
  const parts = match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null;
  const index = parts ? parts.findIndex((part, position) => part !== MLDSA_EPOCH[position]) : -1;
  if (parts && index !== -1 && parts[index] < MLDSA_EPOCH[index]) {
    return (
      `${message}. fallow ${version} predates ML-DSA-65 signatures (they ship in 3.54.0 and ` +
      `later). Upgrade fallow to 3.54.0 or later. In the GitHub Action, you can also pin the exact ` +
      `version ${version} in the \`version\` input or in the \`fallow\` dependency of package.json.`
    );
  }
  return (
    `${message}. fallow ${version} should carry an ML-DSA-65 signature but it is missing; the ` +
    `platform package may be tampered with or incomplete. Reinstall with \`npm install fallow@latest\` ` +
    `and report it if it persists on a clean install.`
  );
}

function describeSigMissing(result, version) {
  if (result.code !== "sig-missing") {
    return result;
  }
  if (result.message.startsWith("ML-DSA-65")) {
    return { ...result, message: describeMldsaMissing(result.message, version) };
  }
  const message = isPreSigningVersion(version)
    ? `${result.message}. fallow ${version} predates signed binaries (signatures ship in 2.77.0 ` +
      `and later), so this package has no signature to verify. Bump the \`fallow\` dependency in ` +
      `your project's package.json to >=2.77.0 (for example \`npm install fallow@latest\`).`
    : `${result.message}. fallow ${version} should be signed but its signature is missing; the ` +
      `platform package may be tampered with or incomplete. Reinstall with \`npm install fallow@latest\` ` +
      `and report it if it persists on a clean install.`;
  return { ...result, message };
}

// Verify one binary against its sig + expected SHA-256. Used by both the
// sync and async verify-installed entry points; the digest provider may be
// sync (returns string) or async (returns Promise<string>), and the loop body
// awaits the value regardless. Keeps the outer functions a flat for-loop so
// cyclomatic + cognitive complexity stays low.
async function verifyOneBinary(
  target,
  dir,
  pkg,
  manifestPath,
  verifyFn,
  digestProvider,
  version,
  verifyOptions,
) {
  const binaryPath = path.join(dir, target.binary);
  const sigResult = verifyOptions
    ? verifyFn(binaryPath, version, verifyOptions)
    : verifyFn(binaryPath, version);
  if (!sigResult.ok) {
    return { ...describeSigMissing(sigResult, version), binary: binaryPath, package: pkg };
  }
  // Prefer the digest embedded in the platform package's package.json
  // (written at release time by `npm-prep`). Falling back to the GitHub
  // release API only when no embedded digest is present preserves
  // backwards compatibility with platform packages published before #597.
  let expectedDigest = manifestPath ? readEmbeddedDigest(manifestPath, target.binary) : null;
  if (!expectedDigest && digestProvider) {
    try {
      expectedDigest = await digestProvider({
        assetName: target.asset,
        binaryPath,
        packageName: pkg,
      });
    } catch (err) {
      return {
        ok: false,
        code: "digest-unavailable",
        message: `cannot load SHA-256 digest for ${target.asset}: ${err.message}`,
        binary: binaryPath,
        package: pkg,
      };
    }
  }
  if (!expectedDigest) {
    return {
      ok: false,
      code: "digest-unavailable",
      message: "no digest",
      binary: binaryPath,
      package: pkg,
    };
  }
  const digestResult =
    typeof sigResult.sha256 === "string" && sigResult.sha256.length === 64
      ? verifyDigestHex(sigResult.sha256, expectedDigest, binaryPath)
      : verifyDigestAt(binaryPath, expectedDigest);
  if (!digestResult.ok) {
    return { ...digestResult, binary: binaryPath, package: pkg };
  }
  return { ok: true, mldsa65: sigResult.mldsa65 };
}

// The weakest ML-DSA-65 outcome over all binaries: "not-present" before
// "verified". An injected verifyFn without the field leaves it undefined.
function combineMldsaOutcome(current, next) {
  const rank = { "not-present": 0, verified: 1 };
  if (current === undefined) return next;
  if (next === undefined) return current;
  return rank[next] < rank[current] ? next : current;
}

// Locate the platform package the wrapper would use at runtime and verify
// every binary binaryTargetsForPlatform lists. Returns the same result shape as
// verifyBinaryAt, with `binary` populated on failure so callers can produce
// a useful error.
//
// options:
//   allowSkipEnv  - if false, ignore FALLOW_SKIP_BINARY_VERIFY. Default true.
//   dirOverride   - absolute path to a directory containing the binaries.
//                   Skips platform-package resolution entirely. Test-only
//                   knob; production call sites must not pass it.
//   verifyFn      - function (binaryPath) -> result. Replaces verifyBinaryAt
//                   for tests that need to inject a non-production key.
//   digestProvider - function ({ assetName, binaryPath, packageName, version })
//                   -> sha256 digest. Replaces GitHub Release API lookup in tests.
//   resolveFrom    - module resolution base for locating platform packages.
//                   The GitHub Action passes the global npm root so verifier
//                   code from the action checkout does not trust installed code.
async function verifyInstalled(options) {
  const opts = options || {};
  const skipEnvAllowed = opts.allowSkipEnv !== false;
  if (skipEnvAllowed && isSkipRequested()) {
    return { ok: true, skipped: true, reason: `${SKIP_ENV} is set` };
  }

  const verify = typeof opts.verifyFn === "function" ? opts.verifyFn : verifyBinaryAt;
  const digestProvider =
    typeof opts.digestProvider === "function"
      ? opts.digestProvider
      : ({ assetName, version }) => fetchReleaseDigest(version, assetName);

  const resolved = resolvePlatformPackageForVerify(opts);
  if (!resolved.ok) return resolved;
  const { dir, manifestPath, pkg, version, platformId } = resolved;

  // digestProvider here is always defined (the fallback above guarantees it),
  // so verifyOneBinary always reaches a digest. Bind `version` into the
  // provider so the per-binary loop body does not need to thread it.
  const boundProvider = async (args) => digestProvider({ ...args, version });

  const verifyOptions = opts.allowMissingMldsa ? { allowMissingMldsa: true } : undefined;
  let mldsa65;
  for (const target of binaryTargetsForPlatform(platformId)) {
    const result = await verifyOneBinary(
      target,
      dir,
      pkg,
      manifestPath,
      verify,
      boundProvider,
      version,
      verifyOptions,
    );
    if (!result.ok) return result;
    mldsa65 = combineMldsaOutcome(mldsa65, result.mldsa65);
  }
  return { ok: true, package: pkg, version, mldsa65 };
}

// Synchronous variant used by the lazy-verify first-run path in bin/fallow,
// bin/fallow-lsp, and bin/fallow-mcp. Matches verifyInstalled's result shape
// but never falls back to the GitHub Release API: callers that need network
// fallback must use the async verifyInstalled instead. This keeps bin-wrapper
// startup synchronous and bounded.
//
// options:
//   allowSkipEnv   - if false, ignore FALLOW_SKIP_BINARY_VERIFY. Default true.
//   dirOverride    - test-only directory containing binaries.
//   verifyFn       - replaces verifyBinaryAt for tests.
//   digestProvider - sync function ({ assetName, binaryPath, packageName, version })
//                    returning a sha256 digest string or null. When absent and
//                    no embedded digest is present, returns a
//                    `digest-unavailable` error pointing the user at
//                    `npm install fallow@latest` (the embedded-digest field
//                    landed in 2.78.1 / #597; pre-#597 platform packages
//                    cannot be lazily verified). When supplied (tests), used
//                    in place of the embedded-digest read.
//   resolveFrom    - module resolution base for locating platform packages.
function verifyInstalledSync(options) {
  const opts = options || {};
  const skipEnvAllowed = opts.allowSkipEnv !== false;
  if (skipEnvAllowed && isSkipRequested()) {
    return { ok: true, skipped: true, reason: `${SKIP_ENV} is set` };
  }

  const verify = typeof opts.verifyFn === "function" ? opts.verifyFn : verifyBinaryAt;
  const digestProvider = typeof opts.digestProvider === "function" ? opts.digestProvider : null;

  const resolved = resolvePlatformPackageForVerify(opts);
  if (!resolved.ok) return resolved;
  const { dir, manifestPath, pkg, version, platformId } = resolved;

  let mldsa65;
  const binaries = {};
  for (const target of binaryTargetsForPlatform(platformId)) {
    const result = verifyOneBinarySync(
      target,
      dir,
      pkg,
      manifestPath,
      verify,
      digestProvider,
      version,
    );
    if (!result.ok) return result;
    mldsa65 = combineMldsaOutcome(mldsa65, result.mldsa65);
    if (typeof result.sha256 === "string" && typeof result.mtimeMs === "number") {
      binaries[target.binary] = { mtimeMs: result.mtimeMs, sha256: result.sha256 };
    }
  }
  return { ok: true, package: pkg, version, mldsa65, binaries };
}

// Sync counterpart to verifyOneBinary. Different from the async version in
// three ways: no `await`, the missing-embedded-digest path returns a clear
// actionable error pointing the user at `npm install fallow@latest` (since
// there is no network fallback in lazy mode), and the digestProvider is
// optional (tests inject one; production callers rely on the embedded digest).
function verifyOneBinarySync(target, dir, pkg, manifestPath, verifyFn, digestProvider, version) {
  const binaryPath = path.join(dir, target.binary);
  const sigResult = verifyFn(binaryPath, version);
  if (!sigResult.ok) {
    return { ...describeSigMissing(sigResult, version), binary: binaryPath, package: pkg };
  }
  let expectedDigest = manifestPath ? readEmbeddedDigest(manifestPath, target.binary) : null;
  if (!expectedDigest && digestProvider) {
    try {
      expectedDigest = digestProvider({ assetName: target.asset, binaryPath, packageName: pkg });
    } catch (err) {
      return {
        ok: false,
        code: "digest-unavailable",
        message: `cannot load SHA-256 digest for ${target.asset}: ${err.message}`,
        binary: binaryPath,
        package: pkg,
      };
    }
  }
  if (!expectedDigest) {
    return {
      ok: false,
      code: "digest-unavailable",
      message:
        `no embedded SHA-256 digest for ${target.binary} in ${pkg} ` +
        `(platform package predates fallow 2.78.1). ` +
        `Run \`npm install fallow@latest\` to refresh, or set ${SKIP_ENV}=1 ` +
        `to bypass verification (logged once per process).`,
      binary: binaryPath,
      package: pkg,
    };
  }
  const digestResult =
    typeof sigResult.sha256 === "string" && sigResult.sha256.length === 64
      ? verifyDigestHex(sigResult.sha256, expectedDigest, binaryPath)
      : verifyDigestAt(binaryPath, expectedDigest);
  if (!digestResult.ok) {
    return { ...digestResult, binary: binaryPath, package: pkg };
  }
  return {
    ok: true,
    mldsa65: sigResult.mldsa65,
    sha256: sigResult.sha256,
    mtimeMs: sigResult.mtimeMs,
  };
}

module.exports = {
  verifyBinaryAt,
  _verifyWithKeys,
  isMldsaRequired,
  isMldsaSupported,
  EMBEDDED_MLDSA65_PUBLIC_KEY,
  MLDSA65_SPKI_HEADER,
  verifyDigestAt,
  verifyDigestHex,
  verifyInstalled,
  verifyInstalledSync,
  _verifyWithKey,
  _httpsJson: httpsJson,
  _fetchReleaseDigest: fetchReleaseDigest,
  MAX_RELEASE_JSON_BYTES,
  isPreSigningVersion,
  describeSigMissing,
  normalizeDigest,
  readEmbeddedDigest,
  sha256Hex,
  EMBEDDED_PUBLIC_KEY,
  ED25519_SPKI_HEADER,
  SKIP_ENV,
  binaryTargetsForPlatform,
  isSkipRequested,
};
