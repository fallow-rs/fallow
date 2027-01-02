// Lazy first-run binary verification for the fallow npm wrapper.
//
// Called from bin/fallow, bin/fallow-lsp, and bin/fallow-mcp before each
// invocation starts the platform binary.
//
// On every invocation:
//   1. Resolve a user-private writable sentinel location (see sentinel-path.js).
//   2. If a valid sentinel exists, read the binary once, verify its Ed25519
//      signature against the embedded public key, and verify its SHA-256
//      against the sentinel (which caches the ML-DSA-65 check).
//   3. Otherwise run verifyInstalledSync (Ed25519, ML-DSA-65 and SHA-256),
//      write the sentinel on success, and return the result.
//
// Verification is fail-closed: any non-ok outcome surfaces to the caller and
// bin/fallow exits non-zero before starting the binary.
// FALLOW_SKIP_BINARY_VERIFY remains the documented escape hatch.
//
// See SECURITY.md for binary distribution and verification.
//
// No external deps beyond node:fs / node:path / node:crypto.

const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");

const { resolveSentinelPath } = require("./sentinel-path");
const {
  verifyInstalledSync,
  binaryTargetsForPlatform,
  isSkipRequested,
  _verifyWithKey,
  EMBEDDED_PUBLIC_KEY,
  SKIP_ENV,
} = require("./verify-binary");

// Schema version for sentinel JSON files in user-private cache directories.
// Schema 6 requires mldsa65 === "verified" and pairs every cache hit with
// direct Ed25519 verification against the embedded public key.
const SENTINEL_SCHEMA_VERSION = 6;
const VERIFY_LOG_ENV = "FALLOW_VERIFY_LOG";

// One-shot warning state: each warning class fires once per process,
// keyed by `code` so independent failure modes are still surfaced.
const _warningEmitted = new Set();

// Write to fd 2 directly. Under Bun, the first use of `process.stderr` sets
// O_NONBLOCK on the pipe, and the platform binary inherits that pipe (and
// stdout too when stderr and stdout share one pipe). See issue #3276.
// Diagnostics are best-effort, so a failed write is ignored.
function writeStderr(text) {
  try {
    fs.writeSync(2, text);
  } catch {
    // Ignore: no reader, or a closed descriptor.
  }
}

function warnOnce(code, message) {
  if (_warningEmitted.has(code)) {
    return;
  }
  _warningEmitted.add(code);
  writeStderr(`fallow: ${message}\n`);
}

function isVerifyLogEnabled(env) {
  const v = (env || process.env)[VERIFY_LOG_ENV];
  if (typeof v !== "string") return false;
  const lower = v.trim().toLowerCase();
  return lower === "1" || lower === "true" || lower === "yes";
}

function emitVerifyLog(env, payload) {
  if (!isVerifyLogEnabled(env)) return;
  // Stable single-line format. Fields are space-separated key=value pairs.
  // Order matters for log-grep ergonomics; do not reorder casually.
  const parts = [];
  for (const key of ["outcome", "cache", "sentinel", "reason", "code", "binary"]) {
    if (payload[key] !== undefined && payload[key] !== null) {
      const v = String(payload[key]).replace(/[\s"]/g, "_");
      parts.push(`${key}=${v}`);
    }
  }
  writeStderr(`fallow-verify ${parts.join(" ")}\n`);
}

// The sentinel binds the same binaries that verify-binary checks, so a new
// binary cannot pass verification without also invalidating the sentinel.
function binaryNamesForPlatform(platform) {
  return binaryTargetsForPlatform(platform).map((t) => t.binary);
}

function statRegularFile(absPath) {
  try {
    const stat = fs.lstatSync(absPath);
    if (stat.isSymbolicLink() || !stat.isFile()) return null;
    return stat;
  } catch {
    return null;
  }
}

function readManifestVersion(manifestPath) {
  if (!statRegularFile(manifestPath)) return null;
  try {
    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    if (typeof manifest.version === "string" && manifest.version.length > 0) {
      return { version: manifest.version, name: manifest.name };
    }
  } catch {}
  return null;
}

// Parse the sentinel JSON file, rejecting symlinks and non-regular files.
function readSentinelFile(sentinelPath) {
  if (typeof sentinelPath !== "string" || sentinelPath.length === 0) {
    return null;
  }
  if (!statRegularFile(sentinelPath)) {
    return null;
  }
  let raw;
  try {
    raw = fs.readFileSync(sentinelPath, "utf8");
  } catch {
    return null;
  }
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : null;
  } catch {
    return null;
  }
}

// True when the structural fields (schema, version, name, binaries map,
// install identity, ML-DSA-65 verified marker) all match.
function sentinelStructureMatches(parsed, manifest, platformPkgDir) {
  if (!parsed) return false;
  if (parsed.schemaVersion !== SENTINEL_SCHEMA_VERSION) return false;
  if (parsed.packageVersion !== manifest.version) return false;
  if (parsed.packageName !== manifest.name) return false;
  if (parsed.platformPkgDir !== platformPkgDir) return false;
  if (parsed.mldsa65 !== "verified") return false;
  return parsed.binaries && typeof parsed.binaries === "object";
}

// True when every recorded binary is a regular file with matching mtime,
// matching SHA-256 (binding to the cached ML-DSA-65 verification), and a
// valid Ed25519 signature over the exact same in-memory buffer.
function sentinelBinariesMatch(parsed, platformPkgDir, platform, verifyEd25519) {
  for (const target of binaryNamesForPlatform(platform)) {
    const recorded = parsed.binaries[target];
    if (!recorded || typeof recorded.mtimeMs !== "number") return false;
    if (typeof recorded.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(recorded.sha256)) {
      return false;
    }
    const binaryPath = path.join(platformPkgDir, target);
    const stat = statRegularFile(binaryPath);
    if (!stat) return false;
    // 1ms tolerance covers NFS / FAT mtime rounding.
    if (Math.abs(stat.mtimeMs - recorded.mtimeMs) > 1) return false;
    let binaryBytes;
    try {
      binaryBytes = fs.readFileSync(binaryPath);
    } catch {
      return false;
    }
    const actualSha = crypto.createHash("sha256").update(binaryBytes).digest();
    const expectedSha = Buffer.from(recorded.sha256, "hex");
    if (!crypto.timingSafeEqual(actualSha, expectedSha)) return false;
    const edResult = verifyEd25519(binaryPath, binaryBytes);
    if (!edResult || !edResult.ok) return false;
  }
  return true;
}

// Read and validate the sentinel. Returns true only when the sentinel matches
// the platform package state AND Ed25519 verifies over the single-read binary
// bytes. Any failure returns false and triggers full verification.
function isSentinelValid(sentinelPath, platformPkgDir, manifest, platform, verifyEd25519) {
  const parsed = readSentinelFile(sentinelPath);
  if (!sentinelStructureMatches(parsed, manifest, platformPkgDir)) return false;
  return sentinelBinariesMatch(parsed, platformPkgDir, platform, verifyEd25519);
}

function buildSentinelPayload(platformPkgDir, manifest, platform, mldsa65, verifiedBinaries) {
  if (mldsa65 !== "verified") {
    return null;
  }
  const binaries = {};
  for (const target of binaryNamesForPlatform(platform)) {
    const cached = verifiedBinaries && verifiedBinaries[target];
    if (cached && typeof cached.mtimeMs === "number" && typeof cached.sha256 === "string") {
      binaries[target] = { mtimeMs: cached.mtimeMs, sha256: cached.sha256 };
      continue;
    }
    const binaryPath = path.join(platformPkgDir, target);
    const stat = statRegularFile(binaryPath);
    if (!stat) return null;
    let sha256;
    try {
      sha256 = crypto.createHash("sha256").update(fs.readFileSync(binaryPath)).digest("hex");
    } catch {
      return null;
    }
    binaries[target] = { mtimeMs: stat.mtimeMs, sha256 };
  }
  return {
    schemaVersion: SENTINEL_SCHEMA_VERSION,
    verifiedAt: new Date().toISOString(),
    packageVersion: manifest.version,
    packageName: manifest.name,
    platformPkgDir,
    binaries,
    mldsa65,
  };
}

// Write the sentinel via tmp + rename for atomicity, refusing symlinked
// directories or target files.
function writeSentinel(sentinelPath, payload) {
  const dir = path.dirname(sentinelPath);
  let dirStat;
  try {
    dirStat = fs.lstatSync(dir);
  } catch (err) {
    return { ok: false, code: err.code || "unknown", message: err.message };
  }
  if (dirStat.isSymbolicLink() || !dirStat.isDirectory()) {
    return { ok: false, code: "symlink-rejected", message: `sentinel directory is unsafe: ${dir}` };
  }
  try {
    const existing = fs.lstatSync(sentinelPath);
    if (existing.isSymbolicLink()) {
      return {
        ok: false,
        code: "symlink-rejected",
        message: `sentinel path is a symbolic link: ${sentinelPath}`,
      };
    }
  } catch (err) {
    if (!err || err.code !== "ENOENT") {
      return { ok: false, code: err.code || "unknown", message: err.message };
    }
  }

  const tmpName = `${path.basename(sentinelPath)}.${process.pid}.${crypto.randomBytes(6).toString("hex")}.tmp`;
  const tmpPath = path.join(dir, tmpName);
  try {
    fs.writeFileSync(tmpPath, JSON.stringify(payload), { flag: "wx", mode: 0o600 });
    fs.renameSync(tmpPath, sentinelPath);
    return { ok: true };
  } catch (err) {
    // Best-effort cleanup; ignore unlink errors.
    try {
      fs.unlinkSync(tmpPath);
    } catch {}
    return { ok: false, code: err.code || "unknown", message: err.message };
  }
}

function buildVerifyOptions(input, manifest) {
  const opts = {
    dirOverride: input.platformPkgDir,
    version: manifest.version,
    platformId: (input.packageName || "").replace(/^@fallow-cli\//, "") || "unknown",
  };
  if (typeof input.verifyFn === "function") opts.verifyFn = input.verifyFn;
  if (typeof input.digestProvider === "function") opts.digestProvider = input.digestProvider;
  return opts;
}

function buildSentinelOptions(input, platformPkgDir, packageName, env, platform) {
  const opts = { platformPkgDir, packageName, env, platform };
  for (const key of ["homedir", "isWritable", "ensureDir"]) {
    if (Object.prototype.hasOwnProperty.call(input, key)) {
      opts[key] = input[key];
    }
  }
  return opts;
}

function resolveEd25519Verifier(input) {
  if (typeof input.verifyEd25519Fn === "function") {
    return input.verifyEd25519Fn;
  }
  const key = Buffer.isBuffer(input.ed25519PublicKey)
    ? input.ed25519PublicKey
    : EMBEDDED_PUBLIC_KEY;
  return (binaryPath, binaryBytes) => _verifyWithKey(binaryPath, key, binaryBytes);
}

// Persist the sentinel on a successful verify. Logs (warn-once) when no
// user-private cache location is writable.
function persistSentinel(sentinel, platformPkgDir, manifest, platform, mldsa65, verifiedBinaries) {
  if (!sentinel.path) {
    warnOnce(
      "sentinel-no-writable-location",
      `no writable cache location for verify sentinel (` +
        `$FALLOW_VERIFY_CACHE_DIR unset, $XDG_CACHE_HOME / %LOCALAPPDATA% unavailable). ` +
        `Binary verification will re-run on every invocation. Set ${SKIP_ENV}=1 to ` +
        `bypass verification entirely.`,
    );
    return;
  }
  const payload = buildSentinelPayload(
    platformPkgDir,
    manifest,
    platform,
    mldsa65,
    verifiedBinaries,
  );
  if (!payload) return;
  const write = writeSentinel(sentinel.path, payload);
  if (write.ok) return;
  warnOnce(
    "sentinel-write-failed",
    `could not persist verify sentinel at ${sentinel.path} (${write.code}): ` +
      `verification will re-run on next invocation. Set FALLOW_VERIFY_CACHE_DIR ` +
      `to a writable location to enable caching.`,
  );
}

function ensureVerified(input) {
  const opts = input || {};
  const {
    platformPkgDir,
    packageName,
    manifestPath,
    env = process.env,
    platform = process.platform,
  } = opts;

  if (isSkipRequested(env || process.env)) {
    const reason = `${SKIP_ENV} is set`;
    warnOnce(
      "skip-binary-verify-set",
      `${SKIP_ENV} is set; binary verification is skipped. ` +
        `Unset the variable to re-enable signature and SHA-256 verification. ` +
        `See SECURITY.md for the trust model.`,
    );
    emitVerifyLog(env, { outcome: "skipped", reason });
    return { ok: true, skipped: true, reason };
  }

  if (typeof platformPkgDir !== "string" || platformPkgDir.length === 0) {
    return { ok: false, code: "platform-package-missing", message: "platformPkgDir is required" };
  }

  const manifest = manifestPath ? readManifestVersion(manifestPath) : null;
  if (!manifest) {
    return {
      ok: false,
      code: "manifest-invalid",
      message: `cannot read platform package manifest at ${manifestPath}`,
    };
  }

  const sentinel = resolveSentinelPath(
    buildSentinelOptions(opts, platformPkgDir, packageName, env, platform),
  );
  const verifyEd25519 = resolveEd25519Verifier(opts);

  if (
    sentinel.path &&
    isSentinelValid(sentinel.path, platformPkgDir, manifest, platform, verifyEd25519)
  ) {
    emitVerifyLog(env, { outcome: "ok", cache: "hit", sentinel: sentinel.path });
    return { ok: true, cached: true, sentinelPath: sentinel.path };
  }

  // Cache miss: run full Ed25519 + ML-DSA-65 + SHA-256 verification.
  const result = verifyInstalledSync(buildVerifyOptions(opts, manifest));

  if (!result.ok) {
    emitVerifyLog(env, {
      outcome: "fail",
      cache: "miss",
      code: result.code,
      binary: result.binary,
    });
    return { ...result, package: packageName };
  }

  persistSentinel(sentinel, platformPkgDir, manifest, platform, result.mldsa65, result.binaries);
  emitVerifyLog(env, { outcome: "ok", cache: "miss", sentinel: sentinel.path || "<none>" });
  return { ok: true, cached: false, sentinelPath: sentinel.path };
}

// Reset the warn-once memo. Test-only.
function _resetWarningState() {
  _warningEmitted.clear();
}

module.exports = {
  ensureVerified,
  SENTINEL_SCHEMA_VERSION,
  _resetWarningState,
};
