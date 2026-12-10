import { lstatSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

/**
 * The size limit for one file that the checker reads. Generated declaration
 * files of large packages stay well below it.
 */
const MAX_CHECKER_READ_BYTES = 64 * 1024 * 1024;

/**
 * The environment variable that names the read scope base. fallow sets it to
 * the Git work tree of the analysis root, or to the root itself when that
 * work tree may not widen the scope (see `crates/types/src/read_scope.rs`).
 */
const SCOPE_ROOT_ENV = "FALLOW_TYPE_AWARE_SCOPE_ROOT";

/**
 * The environment variable that names the checkout scope of an audit base
 * snapshot. fallow sets it only when the root is inside a base snapshot. The
 * snapshot links its `node_modules` directories to the checkout, so the
 * checker must read the link targets there. fallow sets the value to the read
 * scope base of the checkout, which is the scope of the head pass.
 */
const CHECKOUT_SCOPE_ROOT_ENV = "FALLOW_TYPE_AWARE_CHECKOUT_SCOPE_ROOT";

const withSeparator = (dir) => (dir.endsWith(path.sep) ? dir : `${dir}${path.sep}`);

const lowerCase = (value) => value.toLowerCase();
const sameCase = (value) => value;

/**
 * True when `file` is `dir` or below it. Windows paths compare without case,
 * because the file system of Windows ignores case.
 */
export const isWithin = (dir, file, platform = process.platform) => {
  const fold = platform === "win32" ? lowerCase : sameCase;
  const folded = fold(file);
  return folded === fold(dir) || folded.startsWith(fold(withSeparator(dir)));
};

const lstatOrNull = (file) => {
  try {
    return lstatSync(file);
  } catch {
    return null;
  }
};

/**
 * Resolve paths with one `realpath` call per directory. A file is resolved
 * on its own only when `lstat` shows that it is a link. A missing directory
 * is not cached, because it can appear later, also as a link. `reset` drops
 * the cache, so that each snapshot sees the current links.
 */
const createResolver = () => {
  const directories = new Map();
  const realDirectory = (dir) => {
    const cached = directories.get(dir);
    if (cached !== undefined) return cached;
    try {
      const real = realpathSync(dir);
      directories.set(dir, real);
      return real;
    } catch {
      const parent = path.dirname(dir);
      return parent === dir ? dir : path.join(realDirectory(parent), path.basename(dir));
    }
  };
  const resolve = (file) => {
    const absolute = path.resolve(file);
    const parent = path.dirname(absolute);
    if (parent === absolute) return { real: absolute, stats: lstatOrNull(absolute) };
    const located = path.join(realDirectory(parent), path.basename(absolute));
    const stats = lstatOrNull(located);
    if (!stats?.isSymbolicLink()) return { located, real: located, stats };
    try {
      const real = realpathSync(located);
      return { located, real, stats: statSync(real) };
    } catch {
      // A dangling link has no content to give.
      return { located, real: located, stats: null };
    }
  };
  resolve.reset = () => directories.clear();
  return resolve;
};

const realOrResolved = (file) => {
  try {
    return realpathSync(file);
  } catch {
    return path.resolve(file);
  }
};

/**
 * The read scope base of `root`: `scopeRoot` (or the scope root that fallow
 * sets in the environment) when it is the root or a directory above it, and
 * the resolved root otherwise.
 *
 * @param {string} root
 * @param {string | undefined} scopeRoot
 */
const readScopeBase = (root, scopeRoot = process.env[SCOPE_ROOT_ENV]) => {
  const realRoot = realOrResolved(root);
  if (!scopeRoot || !path.isAbsolute(scopeRoot)) return realRoot;
  const base = realOrResolved(scopeRoot);
  return isWithin(base, realRoot) ? base : realRoot;
};

/**
 * The resolved checkout scope of a base snapshot, or `null` when `value` is
 * not an absolute path.
 *
 * @param {string | undefined} value
 */
const checkoutScope = (value) => (value && path.isAbsolute(value) ? realOrResolved(value) : null);

/**
 * The `realpath` of the checker for a base snapshot at `snapshot` whose
 * dependency directories link to `checkout`.
 *
 * A resolved path in the checkout maps back to the same relative path in
 * the snapshot, when that path resolves to the same file. So the checker
 * sees a dependency file below the `node_modules` directory of the snapshot,
 * the same as it sees the file below the `node_modules` directory of the
 * checkout in the head pass. Without the map, the checker writes the module
 * path of a dependency type, such as `import("...").Program`, relative to
 * the checkout, and the signature text of the base differs from the head.
 *
 * The result is `undefined` for a path that does not resolve, so the
 * checker host resolves it.
 *
 * @param {string} snapshot the resolved read scope base of the snapshot
 * @param {string} checkout the resolved checkout scope
 */
const createSnapshotRealpath = (snapshot, checkout) => {
  const results = new Map();
  const realpath = (fileName) => {
    const cached = results.get(fileName);
    if (cached !== undefined) return cached;
    let real;
    try {
      real = realpathSync(fileName);
    } catch {
      return undefined;
    }
    let answer = real;
    if (isWithin(checkout, real) && !isWithin(snapshot, real)) {
      const mapped = path.join(snapshot, path.relative(checkout, real));
      try {
        if (realpathSync(mapped) === real) answer = mapped;
      } catch {
        // The snapshot has no entry at the mapped path.
      }
    }
    results.set(fileName, answer);
    return answer;
  };
  realpath.reset = () => results.clear();
  return realpath;
};

/**
 * A test of whether the checker may touch a path for the project at `root`.
 *
 * A path is in scope when its resolved path is inside the read scope base
 * (see {@link readScopeBase}), inside the checkout scope of a base snapshot,
 * or inside one of `compilerDirs`. So a
 * `node_modules` directory of the work tree, also a hoisted one above the
 * root, is in scope, and a `node_modules` directory above the base is not. A
 * workspace link or a pnpm virtual store link is in scope when its target is
 * inside the base, and a link to a store outside it is not. A path that is not
 * absolute, such as a bundled library file of the compiler, is left to the
 * compiler.
 *
 * The result names whether the path is in scope and, for a file that may be
 * read, whether it is a regular file of at most
 * {@link MAX_CHECKER_READ_BYTES} bytes. For a base snapshot, `realpath` is
 * the `realpath` of the checker (see {@link createSnapshotRealpath}), and
 * `null` otherwise.
 *
 * @param {string} root
 * @param {string[]} [compilerDirs] directories of the compiler and its library files
 * @param {string} [scopeRoot]
 * @param {string} [checkoutScopeRoot] the checkout scope of a base snapshot
 * @returns {{ inScope: (fileName: string) => boolean, readable: (fileName: string) => boolean, realpath: ((fileName: string) => string | undefined) | null, reset: () => void }}
 */
export const createReadScope = (
  root,
  compilerDirs = [],
  scopeRoot = undefined,
  checkoutScopeRoot = process.env[CHECKOUT_SCOPE_ROOT_ENV],
) => {
  const base = readScopeBase(root, scopeRoot);
  const checkout = checkoutScope(checkoutScopeRoot);
  const allowed = [base, ...(checkout ? [checkout] : []), ...compilerDirs.map(realOrResolved)];
  const resolve = createResolver();
  const realpath = checkout ? createSnapshotRealpath(base, checkout) : null;
  // The checker asks for one file several times (`realpath`, then
  // `readFile`). A result for an existing path is kept until the next reset.
  // A missing path is checked again, because it can appear later as a link.
  const results = new Map();
  const check = (fileName) => {
    if (!path.isAbsolute(fileName)) return { inScope: true, stats: undefined };
    const cached = results.get(fileName);
    if (cached) return cached;
    const { real, stats } = resolve(fileName);
    const result = { inScope: allowed.some((dir) => isWithin(dir, real)), stats };
    if (stats) results.set(fileName, result);
    return result;
  };
  return {
    reset: () => {
      results.clear();
      resolve.reset();
      realpath?.reset();
    },
    realpath,
    inScope: (fileName) => check(fileName).inScope,
    readable: (fileName) => {
      const { inScope, stats } = check(fileName);
      if (!inScope) return false;
      // A missing file has no content to give, and the compiler reports it.
      if (stats === undefined || stats === null) return true;
      return stats.isFile() && stats.size <= MAX_CHECKER_READ_BYTES;
    },
  };
};

/**
 * True when `file` resolves inside the read scope base of `root` (see
 * {@link readScopeBase}), also through links. A missing file is compared by
 * its path.
 */
export const resolvesInside = (root, file) =>
  isWithin(readScopeBase(root), createResolver()(file).real);
