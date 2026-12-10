import { execFileSync } from "node:child_process";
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
 * The environment variable that gives the checkout relation of an audit base
 * snapshot as JSON: `{"links": [[snapshot, checkout], ...], "tree":
 * [snapshot, checkout] | null}`. fallow sets it only when the root is inside
 * a base snapshot (see `crates/config/src/snapshot_checkout.rs`). Each link
 * is a `node_modules` or generated-context directory of the snapshot and the
 * checkout directory that it links to. The tree pair is the directory of the
 * snapshot that stands for the read scope base of the checkout, and that
 * base.
 */
const BASE_SNAPSHOT_ENV = "FALLOW_TYPE_AWARE_BASE_SNAPSHOT";

/**
 * The dependency and generated-context directories that fallow links or
 * copies into a base snapshot (`AUDIT_MATERIALIZED_CONTEXT_DIRS` in
 * `crates/engine/src/base_worktree_context.rs`). The links of the checkout
 * relation give these directories. A missing one has no place in the
 * snapshot, so a path below it is never shared from the checkout.
 */
const OVERLAY_DIRS = new Set(["node_modules", ".nuxt", ".astro", ".svelte-kit"]);

/** The Git variables of the environment that name another repository. */
const AMBIENT_GIT_ENV = [
  "GIT_DIR",
  "GIT_WORK_TREE",
  "GIT_INDEX_FILE",
  "GIT_OBJECT_DIRECTORY",
  "GIT_COMMON_DIR",
  "GIT_PREFIX",
];

/**
 * True when Git ignores the path `relative` below the work tree `checkout`.
 * A tracked file is not ignored, also when an ignore rule matches it. Each
 * failure of Git counts as not ignored.
 *
 * @param {string} checkout
 * @param {string} relative
 */
const gitIgnores = (checkout, relative) => {
  // The same limits as the Git commands of fallow: no repository from the
  // environment, no fsmonitor program and no hook of the repository.
  const env = { ...process.env, LC_ALL: "C" };
  for (const name of AMBIENT_GIT_ENV) delete env[name];
  const args = ["-c", "core.fsmonitor=false", "-c", "safe.bareRepository=explicit"];
  args.push("-c", `core.hooksPath=${process.platform === "win32" ? "NUL" : "/dev/null"}`);
  try {
    execFileSync("git", [...args, "-C", checkout, "check-ignore", "-q", "--", relative], {
      env,
      stdio: "ignore",
      windowsHide: true,
    });
    return true;
  } catch {
    return false;
  }
};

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

const absolutePair = (value) =>
  Array.isArray(value) &&
  value.length === 2 &&
  value.every((dir) => typeof dir === "string" && path.isAbsolute(dir))
    ? { snapshot: path.resolve(value[0]), checkout: path.resolve(value[1]) }
    : null;

/**
 * The checkout relation of a base snapshot from the JSON `text` (see
 * {@link BASE_SNAPSHOT_ENV}), or `null` for no text, text that does not
 * parse, or a relation without pairs. A pair with a path that is not absolute
 * is left out. fallow gives resolved paths, so the relation resolves no link.
 *
 * @param {string | undefined} text
 * @returns {{ links: { snapshot: string, checkout: string }[], tree: { snapshot: string, checkout: string } | null } | null}
 */
export const parseBaseSnapshot = (text) => {
  if (!text) return null;
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (value === null || typeof value !== "object") return null;
  const links = Array.isArray(value.links) ? value.links.map(absolutePair).filter(Boolean) : [];
  const tree = absolutePair(value.tree);
  return links.length > 0 || tree ? { links, tree } : null;
};

/**
 * The base versions of checkout files for a base snapshot with the checkout
 * relation `tree` (see {@link parseBaseSnapshot}).
 *
 * `baseVersion(real)` gives the file that stands for the checkout path `real`
 * in the base, or `null`:
 *
 * - The file at the same relative path below the top of the snapshot, when
 *   it exists. A workspace package that a `node_modules` link points to then
 *   reads as its base version.
 * - Else the checkout file itself, when Git ignores it. The snapshot holds
 *   only tracked files, so an ignored file, such as the build output of a
 *   workspace package, has no base version. The base pass reads it from the
 *   checkout, as it reads the shared `node_modules` and generated-context
 *   directories. A tracked file that the base does not have stays missing.
 *   A path below a dependency or generated-context directory is never
 *   shared this way, because the links of the relation place those
 *   directories in the snapshot.
 *
 * The answer names the snapshot `path` that the checker sees, the `source`
 * file that holds the content, and the stats of that file.
 *
 * @param {{ snapshot: string, checkout: string }} tree
 * @param {ReturnType<typeof createResolver>} resolve the path resolver of the read scope
 * @param {(checkout: string, relative: string) => boolean} ignored
 */
const createBaseVersions = (tree, resolve, ignored) => {
  const ignoredResults = new Map();
  const isIgnored = (relative) => {
    const cached = ignoredResults.get(relative);
    if (cached !== undefined) return cached;
    // Git ignores each path below an ignored directory.
    const answer =
      ignoredResults.get(path.dirname(relative)) === true || ignored(tree.checkout, relative);
    ignoredResults.set(relative, answer);
    return answer;
  };
  const forRelative = (relative) => {
    if (relative === "" || relative.startsWith("..")) return null;
    const inSnapshot = path.join(tree.snapshot, relative);
    const base = resolve(inSnapshot);
    if (base.stats) {
      return isWithin(tree.snapshot, base.real)
        ? { path: base.real, source: base.real, stats: base.stats }
        : null;
    }
    if (relative.split(path.sep).some((segment) => OVERLAY_DIRS.has(segment))) return null;
    const checkout = resolve(path.join(tree.checkout, relative));
    if (!checkout.stats || !isWithin(tree.checkout, checkout.real)) return null;
    return isIgnored(relative)
      ? { path: inSnapshot, source: checkout.real, stats: checkout.stats }
      : null;
  };
  const baseVersion = (real) =>
    isWithin(tree.checkout, real) ? forRelative(path.relative(tree.checkout, real)) : null;
  // A snapshot path without a file: the place of an ignored checkout file.
  baseVersion.ofMissing = (located) =>
    isWithin(tree.snapshot, located) && lstatOrNull(located) === null
      ? forRelative(path.relative(tree.snapshot, located))
      : null;
  baseVersion.reset = () => ignoredResults.clear();
  return baseVersion;
};

/**
 * The `realpath` of the checker for a base snapshot whose read scope base is
 * `snapshot` and whose checkout relation is `relation`.
 *
 * The checker of the head pass sees each dependency file below a
 * `node_modules` directory of the checkout. In the snapshot, that directory
 * links to the checkout, so the resolved path of a dependency file is in the
 * checkout. The checker then writes the module path of a dependency type,
 * such as `import("...").Program`, relative to the checkout, and the
 * signature text of the base differs from the head. So a resolved path maps
 * back into the snapshot:
 *
 * - A path below the checkout directory of a link maps to the same path
 *   below the snapshot directory of the link.
 * - Another path of the checkout maps to the snapshot path of its base
 *   version (see {@link createBaseVersions}). A path without a base version
 *   keeps its checkout path, which the read scope refuses.
 *
 * The result is `undefined` for a path that does not resolve, so the
 * checker host resolves it.
 *
 * @param {string} snapshot
 * @param {NonNullable<ReturnType<typeof parseBaseSnapshot>>} relation
 * @param {ReturnType<typeof createResolver>} resolve the path resolver of the read scope
 * @param {ReturnType<typeof createBaseVersions> | null} baseVersion
 */
const createSnapshotRealpath = (snapshot, { links }, resolve, baseVersion) => {
  const results = new Map();
  const resolved = (file) => {
    const { real, stats } = resolve(file);
    return stats ? real : null;
  };
  const inSnapshot = (real) => {
    if (isWithin(snapshot, real)) return real;
    for (const link of links) {
      if (!isWithin(link.checkout, real)) continue;
      const mapped = path.join(link.snapshot, path.relative(link.checkout, real));
      if (resolved(mapped) === real) return mapped;
    }
    return baseVersion?.(real)?.path ?? real;
  };
  const realpath = (fileName) => {
    const cached = results.get(fileName);
    if (cached !== undefined) return cached;
    const real = resolved(fileName);
    if (real === null) {
      // An ignored checkout file has its place in the snapshot, not a file.
      return baseVersion?.ofMissing(resolve(fileName).located ?? fileName)?.path;
    }
    const answer = inSnapshot(real);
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
 * (see {@link readScopeBase}), inside the checkout directory of a link of a
 * base snapshot (see {@link parseBaseSnapshot}), or inside one of
 * `compilerDirs`. So a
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
 * `null` otherwise. For a base snapshot with a tree pair, `baseFile` gives
 * the base version of a path that the scope does not give (see
 * {@link createBaseVersions}), and is `null` otherwise. The checker reads
 * that file in place of the path.
 *
 * @param {string} root
 * @param {string[]} [compilerDirs] directories of the compiler and its library files
 * @param {string} [scopeRoot]
 * @param {ReturnType<typeof parseBaseSnapshot>} [baseSnapshot] the checkout relation of a base snapshot
 * @param {(checkout: string, relative: string) => boolean} [ignored] the ignore test of the checkout
 * @returns {{ inScope: (fileName: string) => boolean, readable: (fileName: string) => boolean, realpath: ((fileName: string) => string | undefined) | null, baseFile: ((fileName: string) => { path: string, source: string, stats: import("node:fs").Stats } | null) | null, reset: () => void }}
 */
export const createReadScope = (
  root,
  compilerDirs = [],
  scopeRoot = undefined,
  baseSnapshot = parseBaseSnapshot(process.env[BASE_SNAPSHOT_ENV]),
  ignored = gitIgnores,
) => {
  const base = readScopeBase(root, scopeRoot);
  const linked = baseSnapshot?.links.map((link) => link.checkout) ?? [];
  const allowed = [base, ...linked, ...compilerDirs.map(realOrResolved)];
  const resolve = createResolver();
  const baseVersion = baseSnapshot?.tree
    ? createBaseVersions(baseSnapshot.tree, resolve, ignored)
    : null;
  const realpath = baseSnapshot
    ? createSnapshotRealpath(base, baseSnapshot, resolve, baseVersion)
    : null;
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
  const baseFile = baseVersion
    ? (fileName) => {
        if (!path.isAbsolute(fileName)) return null;
        const { inScope, stats } = check(fileName);
        if (!stats) return baseVersion.ofMissing(resolve(fileName).located ?? fileName);
        return inScope ? null : baseVersion(resolve(fileName).real);
      }
    : null;
  return {
    reset: () => {
      results.clear();
      resolve.reset();
      realpath?.reset();
      baseVersion?.reset();
    },
    realpath,
    baseFile,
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
