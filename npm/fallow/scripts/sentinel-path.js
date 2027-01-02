// Cascading cache-dir resolution for the lazy-verify sentinel.
//
// Preference order (user-private directories outside node_modules only):
//   1. $FALLOW_VERIFY_CACHE_DIR/<package-id>.json
//   2. $XDG_CACHE_HOME/fallow/sentinels/<package-id>.json   (Linux/macOS)
//      or %LOCALAPPDATA%\fallow\sentinels\<package-id>.json (Windows)
//      or ~/.cache/fallow/sentinels/<package-id>.json       (POSIX fallback)
//   3. Every location read-only: returns { path: null, location: 'none', writable: false }.
//      Callers run full verification on every invocation and surface
//      FALLOW_SKIP_BINARY_VERIFY=1 as the escape hatch.
//
// See SECURITY.md for binary distribution and verification.

const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const SENTINEL_FILENAME = ".fallow-verified";
const PRIVATE_DIR_MODE = 0o700;

// Strip trailing path separators (preserving root paths like `/` or `C:\`) so
// POSIX lstatSync inspects the directory entry itself instead of following a
// trailing-slash symlink.
function stripTrailingSeparators(dir) {
  if (typeof dir !== "string" || dir.length <= 1) return dir;
  let end = dir.length;
  while (end > 1 && (dir[end - 1] === "/" || dir[end - 1] === "\\")) {
    if (end === 3 && dir[1] === ":") break;
    end -= 1;
  }
  return dir.slice(0, end);
}

function isWindowsAbsolute(value) {
  return /^(?:[A-Za-z]:[\\/]|\\\\)/.test(value);
}

function isAbsoluteDir(value, platformId) {
  if (typeof value !== "string" || value.length === 0) return false;
  if (process.platform === "win32") {
    if (isWindowsAbsolute(value)) return true;
    // Allow synthetic POSIX paths when Windows tests simulate linux/darwin.
    return platformId !== "win32" && path.posix.isAbsolute(value);
  }
  if (platformId === "win32") {
    // Allow POSIX tmpdirs when POSIX tests simulate win32.
    return isWindowsAbsolute(value) || path.posix.isAbsolute(value);
  }
  return path.posix.isAbsolute(value);
}

function isRealDirectory(dir) {
  try {
    const stat = fs.lstatSync(stripTrailingSeparators(dir));
    return !stat.isSymbolicLink() && stat.isDirectory();
  } catch {
    return false;
  }
}

function isSymlinkIfPresent(filePath) {
  try {
    return fs.lstatSync(stripTrailingSeparators(filePath)).isSymbolicLink();
  } catch (err) {
    return !(err && err.code === "ENOENT");
  }
}

// Returns true when the directory exists as a real (non-symlink) directory
// and the current process can create a file in it. Tries an atomic
// O_CREAT|O_EXCL write so an existing sentinel is never disturbed.
function isWritable(dir) {
  if (typeof dir !== "string" || dir.length === 0) {
    return false;
  }
  if (!isRealDirectory(dir)) {
    return false;
  }
  const probe = path.join(dir, `.fallow-verify-probe-${process.pid}-${Date.now()}`);
  let fd;
  try {
    fd = fs.openSync(probe, "wx", 0o600);
  } catch {
    return false;
  }
  let closed = false;
  try {
    fs.closeSync(fd);
    closed = true;
    fs.unlinkSync(probe);
    return true;
  } catch {
    if (!closed) {
      try {
        fs.unlinkSync(probe);
      } catch {}
    }
    return false;
  }
}

function ensureDirExists(dir) {
  const normalized = stripTrailingSeparators(dir);
  try {
    const existing = fs.lstatSync(normalized);
    return !existing.isSymbolicLink() && existing.isDirectory();
  } catch (err) {
    if (!err || err.code !== "ENOENT") return false;
  }
  try {
    fs.mkdirSync(normalized, { recursive: true, mode: PRIVATE_DIR_MODE });
    return isRealDirectory(normalized);
  } catch {
    return false;
  }
}

function xdgCacheRoot(env, homeDir, platformId) {
  if (platformId === "win32") {
    return isAbsoluteDir(env.LOCALAPPDATA, platformId)
      ? stripTrailingSeparators(env.LOCALAPPDATA)
      : null;
  }
  if (isAbsoluteDir(env.XDG_CACHE_HOME, platformId)) {
    return stripTrailingSeparators(env.XDG_CACHE_HOME);
  }
  return isAbsoluteDir(homeDir, platformId)
    ? path.join(stripTrailingSeparators(homeDir), ".cache")
    : null;
}

// Convert an npm package name like "@fallow-cli/darwin-arm64" into a stable
// filesystem-safe identifier used as the sentinel's file basename. When
// `platformPkgDir` is supplied, append a short hash of the install directory
// so multiple projects on the same host do not overwrite each other's sentinel.
function packageIdToFilename(packageName, platformPkgDir) {
  const base =
    typeof packageName === "string" && packageName.length > 0
      ? packageName.replace(/^@/, "").replace(/[/\\]/g, "__")
      : "unknown";
  if (typeof platformPkgDir === "string" && platformPkgDir.length > 0) {
    const dirHash = crypto.createHash("sha256").update(platformPkgDir).digest("hex").slice(0, 16);
    return `${base}__${dirHash}.json`;
  }
  return `${base}.json`;
}

function tryCacheDirEnv(env, platformId, filename, ensureDir, writableProbe) {
  const rawDir = env.FALLOW_VERIFY_CACHE_DIR;
  if (!isAbsoluteDir(rawDir, platformId)) return null;
  const dir = stripTrailingSeparators(rawDir);
  if (isSymlinkIfPresent(dir)) return null;
  if (!ensureDir(dir) || !writableProbe(dir)) return null;
  const sentinelPath = path.join(dir, filename);
  if (isSymlinkIfPresent(sentinelPath)) return null;
  return { path: sentinelPath, location: "cache-dir-env", writable: true };
}

function xdgLocationLabel(env, platformId) {
  if (platformId === "win32") return "localappdata";
  return isAbsoluteDir(env.XDG_CACHE_HOME, platformId) ? "xdg" : "home-cache";
}

function tryXdgFallback(env, homeDir, platformId, filename, ensureDir, writableProbe) {
  const root = xdgCacheRoot(env, homeDir, platformId);
  if (!root) return null;
  const fallowDir = path.join(root, "fallow");
  if (isSymlinkIfPresent(fallowDir)) return null;
  const dir = path.join(fallowDir, "sentinels");
  if (!ensureDir(dir) || !writableProbe(dir)) return null;
  const sentinelPath = path.join(dir, filename);
  if (isSymlinkIfPresent(sentinelPath)) return null;
  return {
    path: sentinelPath,
    location: xdgLocationLabel(env, platformId),
    writable: true,
  };
}

// Resolve the sentinel path according to the user-private cascade above.
// Dependency-inject env / homedir / platform / isWritable / ensureDir so tests can
// exercise every branch without touching real filesystem state.
//
// Returns: {
//   path: string | null,        // null means "no writable cache location"
//   location: 'cache-dir-env' | 'xdg' | 'localappdata' | 'home-cache' | 'none',
//   writable: boolean,
// }
function resolveSentinelPath(options) {
  const opts = options || {};
  const env = opts.env || process.env;
  // Using `in` so an explicit `homedir: undefined` opts out of the os.homedir()
  // fallback (tests rely on this to exercise the "no cache home" branch).
  const homeDir = "homedir" in opts ? opts.homedir : os.homedir();
  const platformId = opts.platform || process.platform;
  const writableProbe = typeof opts.isWritable === "function" ? opts.isWritable : isWritable;
  const ensureDir = typeof opts.ensureDir === "function" ? opts.ensureDir : ensureDirExists;
  const filename = packageIdToFilename(opts.packageName, opts.platformPkgDir);

  return (
    tryCacheDirEnv(env, platformId, filename, ensureDir, writableProbe) ||
    tryXdgFallback(env, homeDir, platformId, filename, ensureDir, writableProbe) || {
      path: null,
      location: "none",
      writable: false,
    }
  );
}

module.exports = {
  SENTINEL_FILENAME,
  packageIdToFilename,
  resolveSentinelPath,
  // exported for tests
  _isWritable: isWritable,
};
