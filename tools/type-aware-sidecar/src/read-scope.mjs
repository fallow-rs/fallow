import { lstatSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

import { createBaseView, gitIgnoredPaths } from "./base-view.mjs";
import { isWithin } from "./path-within.mjs";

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

export { isWithin };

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
 *   view (see `createBaseView`). A hidden path keeps its checkout path,
 *   which the read scope refuses.
 *
 * The result is `undefined` for a path that does not resolve, so the
 * checker host resolves it.
 *
 * @param {string} snapshot
 * @param {NonNullable<ReturnType<typeof parseBaseSnapshot>>} relation
 * @param {ReturnType<typeof createResolver>} resolve the path resolver of the read scope
 * @param {ReturnType<typeof createBaseView> | null} baseView
 */
const createSnapshotRealpath = (snapshot, { links }, resolve, baseView) => {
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
    return real;
  };
  const realpath = (fileName) => {
    const cached = results.get(fileName);
    if (cached !== undefined) return cached;
    const view = baseView?.(fileName);
    if (view && view.kind !== "hidden") return view.path;
    const real = resolved(fileName);
    if (real === null) return undefined;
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
 * `null` otherwise. For a base snapshot with a tree pair, `baseView` gives
 * the base view of a checkout path (see `createBaseView`), and is `null`
 * otherwise.
 *
 * @param {string} root
 * @param {string[]} [compilerDirs] directories of the compiler and its library files
 * @param {string} [scopeRoot]
 * @param {ReturnType<typeof parseBaseSnapshot>} [baseSnapshot] the checkout relation of a base snapshot
 * @param {(checkout: string) => Set<string>} [listIgnored] the paths that Git ignores in the checkout
 * @returns {{ inScope: (fileName: string) => boolean, readable: (fileName: string) => boolean, realpath: ((fileName: string) => string | undefined) | null, baseView: ReturnType<typeof createBaseView> | null, reset: () => void }}
 */
export const createReadScope = (
  root,
  compilerDirs = [],
  scopeRoot = undefined,
  baseSnapshot = parseBaseSnapshot(process.env[BASE_SNAPSHOT_ENV]),
  listIgnored = gitIgnoredPaths,
) => {
  const base = readScopeBase(root, scopeRoot);
  const linked = baseSnapshot?.links.map((link) => link.checkout) ?? [];
  const allowed = [base, ...linked, ...compilerDirs.map(realOrResolved)];
  const resolve = createResolver();
  const passThrough = [...linked, ...compilerDirs.map(realOrResolved)];
  const view = baseSnapshot?.tree
    ? createBaseView(baseSnapshot.tree, resolve, passThrough, listIgnored)
    : null;
  const baseView = view
    ? Object.assign((fileName) => (path.isAbsolute(fileName) ? view(fileName) : null), {
        extraEntries: view.extraEntries,
        reset: view.reset,
      })
    : null;
  const realpath = baseSnapshot
    ? createSnapshotRealpath(base, baseSnapshot, resolve, baseView)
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
  return {
    reset: () => {
      results.clear();
      resolve.reset();
      realpath?.reset();
      baseView?.reset();
    },
    realpath,
    baseView,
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
