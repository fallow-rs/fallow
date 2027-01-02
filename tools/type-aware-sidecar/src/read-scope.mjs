import { lstatSync, readdirSync, realpathSync, statSync } from "node:fs";
import path from "node:path";

/**
 * The size limit for one file that the checker reads. Generated declaration
 * files of large packages stay well below it.
 */
export const MAX_CHECKER_READ_BYTES = 64 * 1024 * 1024;

/**
 * The environment variable that names the read scope base. fallow sets it to
 * the Git work tree of the analysis root, or to the root itself when that
 * work tree may not widen the scope (see `crates/io/src/read_scope.rs`).
 */
const SCOPE_ROOT_ENV = "FALLOW_TYPE_AWARE_SCOPE_ROOT";

/**
 * The environment variable that gives the checkout relation of an audit base
 * snapshot as JSON: `{"links": [[snapshot, checkout], ...], "tree":
 * [snapshot, checkout] | null}`. fallow sets it only when the root is inside
 * a base snapshot (see `crates/io/src/snapshot_checkout.rs`). Each link
 * is a `node_modules` or generated-context directory of the snapshot and the
 * checkout directory that it links to. The tree pair is the top of the
 * snapshot and the Git top level of the checkout.
 */
const BASE_SNAPSHOT_ENV = "FALLOW_TYPE_AWARE_BASE_SNAPSHOT";

const withSeparator = (dir) => (dir.endsWith(path.sep) ? dir : `${dir}${path.sep}`);

const lowerCase = (value) => value.toLowerCase();
const sameCase = (value) => value;

/**
 * The function that gives the form of a path to compare. Windows paths compare
 * without case, because the file system of Windows ignores case.
 */
const caseFold = (platform) => (platform === "win32" ? lowerCase : sameCase);

/** True when `file` is `dir` or below it (see {@link caseFold}). */
export const isWithin = (dir, file, platform = process.platform) => {
  const fold = caseFold(platform);
  const folded = fold(file);
  return folded === fold(dir) || folded.startsWith(fold(withSeparator(dir)));
};

const lstatOrNull = (file) => {
  try {
    return lstatSync(file, { throwIfNoEntry: false }) ?? null;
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

/** The real path of `file`, or its absolute path when it does not resolve. */
export const realOrResolved = (file) => {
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
 * Map a resolved checkout path back into the base snapshot through a recorded
 * overlay link or the snapshot tree. Returns `real` unchanged when no mapping
 * applies.
 */
const mapCheckoutPathToSnapshot = (real, { links, tree }, resolved) => {
  for (const link of links) {
    if (!isWithin(link.checkout, real)) continue;
    const mapped = path.join(link.snapshot, path.relative(link.checkout, real));
    if (resolved(mapped) === real) return mapped;
  }
  if (tree && isWithin(tree.checkout, real)) {
    const base = resolved(path.join(tree.snapshot, path.relative(tree.checkout, real)));
    if (base !== null && isWithin(tree.snapshot, base)) return base;
  }
  return real;
};

let cachedBaseSnapshotEnv;
let cachedBaseSnapshot = null;

/**
 * Map a resolved checkout path back into the active audit base snapshot from
 * {@link BASE_SNAPSHOT_ENV}, when set. Returns `real` unchanged outside a
 * base snapshot or when no recorded link maps it.
 *
 * @param {string} real
 * @returns {string}
 */
export const mapToActiveBaseSnapshot = (real) => {
  const envText = process.env[BASE_SNAPSHOT_ENV];
  if (!envText) return real;
  if (envText !== cachedBaseSnapshotEnv) {
    cachedBaseSnapshotEnv = envText;
    cachedBaseSnapshot = parseBaseSnapshot(envText);
  }
  if (!cachedBaseSnapshot) return real;
  if (cachedBaseSnapshot.tree && isWithin(cachedBaseSnapshot.tree.snapshot, real)) return real;
  return mapCheckoutPathToSnapshot(real, cachedBaseSnapshot, (file) => {
    try {
      return realpathSync(file);
    } catch {
      return null;
    }
  });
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
 * - Another path of the checkout, such as a workspace package that a
 *   `node_modules` link points to, maps to its base version: the file at the
 *   same relative path below the top of the snapshot. A path without a base
 *   version keeps its checkout path, which the read scope refuses.
 *
 * The result is `undefined` for a path that does not resolve, so the
 * checker host resolves it.
 *
 * @param {string} snapshot
 * @param {NonNullable<ReturnType<typeof parseBaseSnapshot>>} relation
 * @param {ReturnType<typeof createResolver>} resolve the path resolver of the read scope
 */
const createSnapshotRealpath = (snapshot, relation, resolve) => {
  const results = new Map();
  const resolved = (file) => {
    const { real, stats } = resolve(file);
    return stats ? real : null;
  };
  const inSnapshot = (real) =>
    isWithin(snapshot, real) ? real : mapCheckoutPathToSnapshot(real, relation, resolved);
  const realpath = (fileName) => {
    const cached = results.get(fileName);
    if (cached !== undefined) return cached;
    const real = resolved(fileName);
    if (real === null) return undefined;
    const answer = inSnapshot(real);
    results.set(fileName, answer);
    return answer;
  };
  realpath.reset = () => results.clear();
  return realpath;
};

const PNPM_VIRTUAL_STORE_PACKAGE =
  /^(.*)[\\/]links[\\/](?:(?:@|@[^\\/]+)[\\/])?[^\\/]+[\\/][^\\/]+[\\/][0-9a-f]{16,}[\\/]node_modules[\\/]/iu;

/**
 * True when `storeRoot` has the layout of a pnpm content-addressable store:
 * a `files` directory beside `index.db` (pnpm v11+) or `index/` (pnpm v10).
 */
const isPnpmStoreRoot = (storeRoot) => {
  const files = lstatOrNull(path.join(storeRoot, "files"));
  if (!files?.isDirectory()) return false;
  const indexDb = lstatOrNull(path.join(storeRoot, "index.db"));
  if (indexDb?.isFile()) return true;
  const indexDir = lstatOrNull(path.join(storeRoot, "index"));
  return Boolean(indexDir?.isDirectory());
};

const BUN_STORE_PACKAGE =
  /^(.*)[\\/]links[\\/][^\\/]+@[^\\/]*-[0-9a-f]{16}[\\/]node_modules[\\/]/iu;

const BUN_MANIFEST = /^[0-9a-f]{16}(?:-[0-9a-f]{16})?\.npm$/iu;
const BUN_UNPACKED_PACKAGE = /^.+@@@[0-9]+$/u;

const directoryEntries = (dir) => {
  try {
    return readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
};

/**
 * True when `cacheRoot` has the layout of a Bun cache: a registry manifest
 * `<hash>.npm` (`<hash>-<hash>.npm` for a registry other than the default), or
 * an unpacked package `<name>@<version>@@@<number>`, which is in a scope
 * directory for a scoped name. This is the rule of
 * `crates/io/src/global_store.rs`.
 */
const isBunCacheRoot = (cacheRoot) => {
  const isUnpacked = (entry) => entry.isDirectory() && BUN_UNPACKED_PACKAGE.test(entry.name);
  const entries = directoryEntries(cacheRoot);
  return (
    entries.some(
      (entry) => isUnpacked(entry) || (entry.isFile() && BUN_MANIFEST.test(entry.name)),
    ) ||
    entries.some(
      (entry) =>
        entry.isDirectory() &&
        entry.name.startsWith("@") &&
        directoryEntries(path.join(cacheRoot, entry.name)).some(isUnpacked),
    )
  );
};

const GLOBAL_STORES = [
  { layout: PNPM_VIRTUAL_STORE_PACKAGE, isRoot: isPnpmStoreRoot },
  { layout: BUN_STORE_PACKAGE, isRoot: isBunCacheRoot },
];

/**
 * The `links` directory of a pnpm or Bun global store when `real` is inside a
 * package directory of that store, or `null` otherwise. `realpath` keeps the
 * case of its input on Windows, so `fold` (see {@link caseFold}) gives each
 * store one form for the comparison.
 */
const globalStoreLinksDir = (real, storeCache, fold) => {
  for (const { layout, isRoot } of GLOBAL_STORES) {
    const match = layout.exec(real);
    // An empty store root would make the layout check read the current directory.
    if (!match?.[1]) continue;
    const storeRoot = fold(match[1]);
    let valid = storeCache.get(storeRoot);
    if (valid === undefined) {
      valid = isRoot(match[1]);
      storeCache.set(storeRoot, valid);
    }
    return valid ? path.join(storeRoot, "links") : null;
  }
  return null;
};

/**
 * True when `holder` is the `node_modules` directory of one package entry in
 * a pnpm or Bun global store. Such a directory holds only that package and the
 * links to its dependencies.
 */
export const isGlobalStorePackageHolder = (holder) => {
  const dir = withSeparator(holder);
  return GLOBAL_STORES.some(({ layout, isRoot }) => {
    const match = layout.exec(dir);
    return match?.[0] === dir && Boolean(match[1]) && isRoot(match[1]);
  });
};

/**
 * The package that holds `file`, from its last `node_modules` directory:
 * `name`, and `holder`, the directory that has that `node_modules`.
 */
const packageOf = (file) => {
  const match = /^(.*)[\\/]node_modules[\\/]((?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/su.exec(file);
  return match
    ? { name: match[2].replaceAll("\\", "/"), holder: match[1] }
    : { name: null, holder: null };
};

/**
 * Give each file its package. The checker asks for the files of a linked
 * package through the link and also through the resolved path. So a file below
 * the target of a package link belongs to the package of that link.
 */
const withPackages = (files) => {
  const links = new Map();
  for (const { file } of files) {
    const { name, holder } = packageOf(file);
    if (name === null) continue;
    const dir = path.join(holder, "node_modules", name);
    const target = realOrResolved(dir);
    if (target !== path.resolve(dir)) links.set(dir, { name, holder, target });
  }
  return files.map(({ file, real, carried }) => {
    const own = packageOf(file);
    const isLink = own.name !== null && links.has(path.join(own.holder, "node_modules", own.name));
    const link = isLink ? null : [...links.values()].find(({ target }) => isWithin(target, real));
    const { name, holder } = link ?? own;
    return { file, name, holder, carried };
  });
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
 * inside the base, and a link to a store outside it is not. The exception is a
 * pnpm or Bun global store: when a dependency link of the project leads into
 * the `links` directory of such a store, each package in that directory is in
 * scope. A path that is not absolute, such as a bundled library file of the
 * compiler, is left to the compiler.
 *
 * The result names whether the path is in scope and, for a file that may be
 * read, whether it is a regular file of at most
 * {@link MAX_CHECKER_READ_BYTES} bytes. For a base snapshot, `realpath` is
 * the `realpath` of the checker (see {@link createSnapshotRealpath}), and
 * `null` otherwise.
 *
 * `refusedFiles` gives each existing file that the checker asked for and that
 * is outside the scope, with its package. The scope keeps each such file
 * across `reset`, because a checker session does not ask again for a file that
 * it knows. `resetAll` also drops these files, for an update that makes the
 * checker read each file again. `startRevision` marks the files so far as
 * carried. The list leaves out these files, and the scope forgets them:
 *
 * - a file that is in scope now;
 * - a `package.json` outside a package, because the compiler looks for one in
 *   each directory above a file;
 * - a source file of the checkout that has no version in a base snapshot. A
 *   file of an installed package is not such a file.
 *
 * @param {string} root
 * @param {string[]} [compilerDirs] directories of the compiler and its library files
 * @param {string} [scopeRoot]
 * @param {ReturnType<typeof parseBaseSnapshot>} [baseSnapshot] the checkout relation of a base snapshot
 * @param {NodeJS.Platform} [platform] the platform whose path case rule applies to a global store
 * @returns {{ inScope: (fileName: string) => boolean, readable: (fileName: string) => boolean, realpath: ((fileName: string) => string | undefined) | null, refusedFiles: () => import("./refused-packages.mjs").RefusedFile[], startRevision: () => void, reset: () => void, resetAll: () => void }}
 */
export const createReadScope = (
  root,
  compilerDirs = [],
  scopeRoot = undefined,
  baseSnapshot = parseBaseSnapshot(process.env[BASE_SNAPSHOT_ENV]),
  platform = process.platform,
) => {
  const base = readScopeBase(root, scopeRoot);
  const linked = baseSnapshot?.links.map((link) => link.checkout) ?? [];
  const projectDirs = [base, ...linked];
  const allowed = [...projectDirs, ...compilerDirs.map(realOrResolved)];
  const globalStoreCache = new Map();
  const verifiedStores = new Set();
  // The last path that verified each store. The checker does not ask again for
  // a link that it knows, so the first check after a reset resolves this path.
  const storeLinks = new Map();
  const storeLinksDir = (real) => globalStoreLinksDir(real, globalStoreCache, caseFold(platform));
  const resolve = createResolver();
  const realpath = baseSnapshot ? createSnapshotRealpath(base, baseSnapshot, resolve) : null;
  // The checker asks for one file several times (`realpath`, then
  // `readFile`). A result for an existing path is kept until the next reset.
  // A missing path is checked again, because it can appear later as a link.
  const results = new Map();
  // Each refused file, and whether it is from an earlier revision.
  const refused = new Map();
  // Files rejected because they exceed MAX_CHECKER_READ_BYTES.
  const oversized = new Map();
  // The first `node_modules` directory of the path decides, because Bun links
  // `node_modules/.bun/<entry>` to the store.
  const isProjectDependency = (fileName) => {
    const holder = /^(.*?)[\\/]node_modules[\\/]/su.exec(path.resolve(fileName))?.[1];
    // The holder of `/node_modules` or `C:\node_modules` has no absolute path here,
    // and it is not a project directory.
    if (holder === undefined || !path.isAbsolute(holder)) return false;
    const resolvedHolder = realOrResolved(holder);
    return projectDirs.some((dir) => isWithin(dir, resolvedHolder));
  };
  const inVerifiedStore = (fileName, real) => {
    const linksDir = storeLinksDir(real);
    if (linksDir === null) return false;
    if (verifiedStores.has(linksDir)) return true;
    const known = storeLinks.get(linksDir);
    const link = [fileName, known].find(
      (file) =>
        file !== undefined &&
        isProjectDependency(file) &&
        (file === fileName || storeLinksDir(resolve(file).real) === linksDir),
    );
    if (link === undefined) return false;
    storeLinks.set(linksDir, link);
    verifiedStores.add(linksDir);
    return true;
  };
  const check = (fileName) => {
    if (!path.isAbsolute(fileName)) return { inScope: true, real: fileName, stats: undefined };
    const cached = results.get(fileName);
    if (cached) return cached;
    const { real, stats } = resolve(fileName);
    const inScope = allowed.some((dir) => isWithin(dir, real)) || inVerifiedStore(fileName, real);
    const result = { inScope, real, stats };
    if (stats) results.set(fileName, result);
    return result;
  };
  const isRefusedFile = (fileName) => {
    const { inScope, real, stats } = check(fileName);
    if (inScope || stats?.isFile() !== true) return false;
    const isHeadOnly =
      baseSnapshot?.tree &&
      isWithin(baseSnapshot.tree.checkout, real) &&
      packageOf(real).name === null;
    const isLoneManifest =
      path.basename(fileName) === "package.json" && packageOf(fileName).name === null;
    return !isHeadOnly && !isLoneManifest;
  };
  const currentOversizedSize = (fileName) => {
    const { inScope, stats } = check(fileName);
    if (!inScope || stats?.isFile() !== true || stats.size <= MAX_CHECKER_READ_BYTES) {
      return null;
    }
    return stats.size;
  };
  const reset = () => {
    results.clear();
    globalStoreCache.clear();
    verifiedStores.clear();
    resolve.reset();
    realpath?.reset();
  };
  return {
    refusedFiles: () => {
      for (const file of refused.keys()) {
        if (!isRefusedFile(file)) refused.delete(file);
      }
      return withPackages(
        [...refused].map(([file, carried]) => ({ file, real: check(file).real, carried })),
      );
    },
    oversizedFiles: () => {
      const active = [];
      for (const file of oversized.keys()) {
        const size = currentOversizedSize(file);
        if (size === null) {
          oversized.delete(file);
        } else {
          oversized.set(file, size);
          active.push({ file, size });
        }
      }
      return active;
    },
    startRevision: () => {
      for (const file of refused.keys()) refused.set(file, true);
    },
    reset,
    resetAll: () => {
      reset();
      refused.clear();
      oversized.clear();
      storeLinks.clear();
    },
    realpath,
    inScope: (fileName) => check(fileName).inScope,
    readable: (fileName) => {
      const { inScope, stats } = check(fileName);
      if (!inScope) {
        oversized.delete(fileName);
        refused.set(fileName, false);
        return false;
      }
      // A missing file has no content to give, and the compiler reports it.
      if (stats === undefined || stats === null) {
        oversized.delete(fileName);
        return true;
      }
      if (!stats.isFile()) {
        oversized.delete(fileName);
        return false;
      }
      if (stats.size > MAX_CHECKER_READ_BYTES) {
        oversized.set(fileName, stats.size);
        return false;
      }
      oversized.delete(fileName);
      return true;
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

/**
 * Returns the check of {@link resolvesInside} as a predicate, with one
 * directory cache for all its calls. The base can be above `root`, so a config
 * that a workspace package shares with its repository is in scope.
 *
 * @param {string} root
 * @param {string} [scopeRoot]
 */
export const createScopeConfinementCheck = (root, scopeRoot = undefined) => {
  const base = readScopeBase(root, scopeRoot);
  const resolve = createResolver();
  return (file) => isWithin(base, resolve(file).real);
};

/**
 * Returns a predicate that checks whether a path resolves physically inside
 * `root`, following directory and file symlinks with a per-call directory
 * cache.
 */
export const createRootConfinementCheck = (root) => {
  const realRoot = realOrResolved(root);
  const resolve = createResolver();
  return (file) => isWithin(realRoot, resolve(file).real);
};
