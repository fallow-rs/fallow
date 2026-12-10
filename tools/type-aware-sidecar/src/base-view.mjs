import { execFileSync } from "node:child_process";
import { lstatSync, readdirSync, readlinkSync } from "node:fs";
import path from "node:path";

import { isWithin } from "./path-within.mjs";

/**
 * The dependency and generated-context directories that fallow links or
 * copies into a base snapshot (`AUDIT_MATERIALIZED_CONTEXT_DIRS` in
 * `crates/engine/src/base_worktree_context.rs`). The links of the checkout
 * relation place these directories, so the base view never shares a path
 * below one of them.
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

/** The most links that one path can pass, as the `ELOOP` limit of Linux. */
const MAX_LINK_HOPS = 40;

/**
 * The paths that Git ignores below the work tree directory `checkout`, from
 * one `git ls-files` call. Each path is relative to `checkout` with `/`
 * separators. A directory that Git ignores as a whole ends with `/`, and
 * Git does not list the paths below it. A tracked file is never ignored.
 * Git runs with the limits of the Git commands of fallow: no repository from
 * the environment, no fsmonitor program and no hook of the repository. A
 * failure of Git gives no ignored path.
 *
 * @param {string} checkout
 * @returns {string[]}
 */
export const gitIgnoredPaths = (checkout) => {
  const env = { ...process.env, LC_ALL: "C" };
  for (const name of AMBIENT_GIT_ENV) delete env[name];
  const hooks = process.platform === "win32" ? "NUL" : "/dev/null";
  const limits = ["-c", "core.fsmonitor=false", "-c", "safe.bareRepository=explicit"];
  limits.push("-c", `core.hooksPath=${hooks}`, "-C", checkout);
  const listing = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"];
  try {
    const output = execFileSync("git", [...limits, ...listing], {
      env,
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "ignore"],
      windowsHide: true,
    });
    return output.split("\0").filter(Boolean);
  } catch {
    return [];
  }
};

const lstatOrNull = (file) => {
  try {
    return lstatSync(file);
  } catch {
    return null;
  }
};

const posixRelative = (dir, file) => path.relative(dir, file).split(path.sep).join("/");

/**
 * The ignore state of the paths of a checkout: `ignored` for a path that
 * Git ignores or that is below an ignored directory, `holder` for a
 * directory that holds an ignored path, and `null` otherwise. The file
 * systems of macOS and Windows ignore case, so the keys ignore case there.
 */
const createIgnoreIndex = (entries, platform) => {
  const fold = platform === "darwin" || platform === "win32" ? (v) => v.toLowerCase() : (v) => v;
  const ignored = new Set();
  const holders = new Set();
  for (const entry of entries) {
    const key = fold(entry.endsWith("/") ? entry.slice(0, -1) : entry);
    ignored.add(key);
    for (let dir = path.posix.dirname(key); dir !== "." && !holders.has(dir);) {
      holders.add(dir);
      dir = path.posix.dirname(dir);
    }
  }
  return (relative) => {
    const parts = fold(relative).split("/");
    for (let end = 1; end <= parts.length; end += 1) {
      if (ignored.has(parts.slice(0, end).join("/"))) return "ignored";
    }
    return holders.has(parts.join("/")) ? "holder" : null;
  };
};

/**
 * The view of the checkout that the checker of a base snapshot gets.
 *
 * The snapshot holds the tracked files of the base. Its `node_modules`
 * links point to the checkout, so a linked workspace package resolves to a
 * checkout directory. In a checkout of the base commit, the same link
 * resolves to the base version of the package. So `resolve(fileName)`
 * resolves a path one name at a time, and maps the target of each link
 * that lands below the checkout of the tree pair to the same place in the
 * snapshot. A target in a `passThrough` directory, such as the `node_modules`
 * directory of the checkout, stays as it is. The answer is one of:
 *
 * - `plain`: the resolved `path`, which the read scope checks.
 * - `shared`: no snapshot path exists, Git ignores the checkout path at the
 *   same place, and no link is on that checkout path. The base commit
 *   cannot hold such a file, such as the build output of a workspace
 *   package. The checker sees it at its snapshot `path` and reads it from
 *   `source`. A path below a dependency or generated-context directory is
 *   never shared. A directory that holds an ignored path is shared too.
 * - `missing`: the path does not exist for the base checker.
 *
 * `mapped` is true when the answer differs from the answer of the file
 * system: a link target was mapped into the snapshot, or the path is
 * shared. `sharedEntries(answer)` gives the shared children of a directory
 * that the directory does not list.
 *
 * @param {{ snapshot: string, checkout: string }} tree
 * @param {string[]} passThrough
 * @param {(checkout: string) => string[]} listIgnored
 * @param {string} [platform]
 */
export const createBaseView = (tree, passThrough, listIgnored, platform = process.platform) => {
  let ignoreState = null;
  const stateOf = (relative) => {
    ignoreState ??= createIgnoreIndex(listIgnored(tree.checkout), platform);
    return ignoreState(relative);
  };
  // The checkout path at `relative` when no name on it is a link.
  const plainCheckout = new Map();
  const checkoutPath = (relative) => {
    if (plainCheckout.has(relative)) return plainCheckout.get(relative);
    const parent = path.posix.dirname(relative);
    const parentOk = parent === "." || checkoutPath(parent) !== null;
    const file = path.join(tree.checkout, ...relative.split("/"));
    const stats = parentOk ? lstatOrNull(file) : null;
    const answer = stats && !stats.isSymbolicLink() ? { file, stats } : null;
    plainCheckout.set(relative, answer);
    return answer;
  };
  const share = (snapshotPath) => {
    if (!isWithin(tree.snapshot, snapshotPath) || snapshotPath === tree.snapshot) return null;
    const relative = posixRelative(tree.snapshot, snapshotPath);
    if (relative.split("/").some((name) => OVERLAY_DIRS.has(name))) return null;
    const state = stateOf(relative);
    if (state === null) return null;
    const checkout = checkoutPath(relative);
    if (checkout === null || (state === "holder" && !checkout.stats.isDirectory())) return null;
    return {
      kind: "shared",
      path: snapshotPath,
      source: checkout.file,
      stats: checkout.stats,
      mapped: true,
    };
  };
  const mapTarget = (target) =>
    isWithin(tree.checkout, target) && !passThrough.some((dir) => isWithin(dir, target))
      ? path.join(tree.snapshot, path.relative(tree.checkout, target))
      : target;

  const results = new Map();
  const missing = (file, mapped) => ({ kind: "missing", path: file, mapped });
  const step = (parent, name, hops) => {
    const next = path.join(parent.path, name);
    if (parent.kind === "missing") return missing(next, parent.mapped);
    if (parent.kind === "shared") return share(next) ?? missing(next, true);
    const stats = lstatOrNull(next);
    if (stats === null) {
      return share(next) ?? missing(next, parent.mapped);
    }
    if (!stats.isSymbolicLink()) return { kind: "plain", path: next, stats, mapped: parent.mapped };
    if (hops >= MAX_LINK_HOPS) return missing(next, parent.mapped);
    const target = path.resolve(parent.path, readlinkSync(next));
    const mappedTarget = mapTarget(target);
    const answer = resolveWith(mappedTarget, hops + 1);
    return mappedTarget === target ? answer : { ...answer, mapped: true };
  };
  const resolveWith = (fileName, hops) => {
    const absolute = path.resolve(fileName);
    const cached = results.get(absolute);
    if (cached !== undefined) return cached;
    const parentPath = path.dirname(absolute);
    const answer =
      parentPath === absolute
        ? { kind: "plain", path: absolute, stats: lstatOrNull(absolute), mapped: false }
        : step(resolveWith(parentPath, hops), path.basename(absolute), hops);
    results.set(absolute, answer);
    return answer;
  };
  const resolve = (fileName) => resolveWith(fileName, 0);

  const sharedEntries = (answer) => {
    const entries = { files: [], directories: [] };
    if (answer.kind === "missing" || !isWithin(tree.snapshot, answer.path)) return entries;
    const relative = answer.path === tree.snapshot ? "" : posixRelative(tree.snapshot, answer.path);
    if (relative !== "" && stateOf(relative) === null) return entries;
    const checkout = relative === "" ? { file: tree.checkout } : checkoutPath(relative);
    if (checkout === null) return entries;
    let names = [];
    try {
      names = readdirSync(checkout.file);
    } catch {
      // A directory that disappears lists no entries.
    }
    for (const name of names) {
      const child = path.join(answer.path, name);
      if (answer.kind === "plain" && lstatOrNull(child) !== null) continue;
      const shared = share(child);
      if (shared?.stats.isFile()) entries.files.push(name);
      else if (shared?.stats.isDirectory()) entries.directories.push(name);
    }
    return entries;
  };

  return {
    resolve,
    sharedEntries,
    reset: () => {
      ignoreState = null;
      plainCheckout.clear();
      results.clear();
    },
  };
};
