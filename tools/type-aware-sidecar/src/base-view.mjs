import { execFileSync } from "node:child_process";
import { lstatSync, readdirSync } from "node:fs";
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
 * @returns {Set<string>}
 */
export const gitIgnoredPaths = (checkout) => {
  const env = { ...process.env, LC_ALL: "C" };
  for (const name of AMBIENT_GIT_ENV) delete env[name];
  const hooks = process.platform === "win32" ? "NUL" : "/dev/null";
  const limits = ["-c", "core.fsmonitor=false", "-c", "safe.bareRepository=explicit"];
  limits.push("-c", `core.hooksPath=${hooks}`, "-C", checkout);
  const listing = ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"];
  const args = [...limits, ...listing];
  try {
    const output = execFileSync("git", args, {
      env,
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "ignore"],
      windowsHide: true,
    });
    return new Set(output.split("\0").filter(Boolean));
  } catch {
    return new Set();
  }
};

const lstatOrNull = (file) => {
  try {
    return lstatSync(file);
  } catch {
    return null;
  }
};

const posix = (relative) => relative.split(path.sep).join("/");

const hasOverlaySegment = (relative) =>
  relative.split(path.sep).some((segment) => OVERLAY_DIRS.has(segment));

/**
 * The view of the checkout that the checker of a base snapshot gets.
 *
 * The snapshot holds the tracked files of the base. Its `node_modules`
 * links point to the checkout, so a linked workspace package resolves to a
 * checkout path. The base checker must see the base version of such a path,
 * as it would in a checkout of the base commit. `view(fileName, stats)`
 * gives one of these answers for a path of the checkout below the tree pair,
 * and for a missing path of the snapshot below the tree pair:
 *
 * - `base`: the file or directory at the same relative path in the
 *   snapshot. The checker reads it in place of the checkout path.
 * - `shared`: no base version exists, and Git ignores the checkout path and
 *   its resolved target, such as the build output of a workspace package.
 *   The base commit cannot hold such a file, so the checker reads the
 *   checkout file at its path in the snapshot. A path below a dependency or
 *   generated-context directory is never shared.
 * - `hidden`: no base version exists, and the path is not shared. A tracked
 *   file that only the head has is hidden, also from `fileExists`.
 *
 * The answer is `null` for each other path. Each answer names the snapshot
 * `path` that the checker sees. `base` and `shared` also name the `source`
 * that holds the content, and its stats. `extraEntries(dir)` gives the
 * shared children of a directory of the snapshot that the directory itself
 * does not list.
 *
 * @param {{ snapshot: string, checkout: string }} tree
 * @param {(file: string) => { located?: string, real: string, stats: import("node:fs").Stats | null }} resolve
 * @param {string[]} passThrough directories that the read scope gives as they are
 * @param {(checkout: string) => Set<string>} listIgnored
 */
export const createBaseView = (tree, resolve, passThrough, listIgnored) => {
  let ignoredPaths = null;
  const isIgnored = (relative) => {
    ignoredPaths ??= listIgnored(tree.checkout);
    const parts = posix(relative).split("/");
    for (let end = 1; end <= parts.length; end += 1) {
      if (ignoredPaths.has(`${parts.slice(0, end).join("/")}/`)) return true;
    }
    return ignoredPaths.has(parts.join("/"));
  };
  const shareable = (relative) => {
    if (hasOverlaySegment(relative) || !isIgnored(relative)) return null;
    const checkout = resolve(path.join(tree.checkout, relative));
    if (!checkout.stats || !isWithin(tree.checkout, checkout.real)) return null;
    // A link gives the content of its target, so the target must be an
    // ignored path too. Else an ignored link to a tracked file gives the
    // head version of that file.
    const target = path.relative(tree.checkout, checkout.real);
    if (target !== relative && (hasOverlaySegment(target) || !isIgnored(target))) return null;
    return checkout;
  };
  const results = new Map();
  const forRelative = (relative) => {
    const cached = results.get(relative);
    if (cached !== undefined) return cached;
    const inSnapshot = path.join(tree.snapshot, relative);
    const base = resolve(inSnapshot);
    let answer = { kind: "hidden", path: inSnapshot };
    if (base.stats) {
      if (isWithin(tree.snapshot, base.real)) {
        answer = { kind: "base", path: base.real, source: base.real, stats: base.stats };
      }
    } else if (lstatOrNull(inSnapshot) === null) {
      const checkout = shareable(relative);
      if (checkout) {
        answer = { kind: "shared", path: inSnapshot, source: checkout.real, stats: checkout.stats };
      }
    }
    results.set(relative, answer);
    return answer;
  };
  const relativeIn = (dir, file) => {
    if (!isWithin(dir, file)) return null;
    const relative = path.relative(dir, file);
    return relative === "" ? null : relative;
  };
  const view = (fileName) => {
    const { located, real, stats } = resolve(fileName);
    const target = stats ? real : (located ?? real);
    if (passThrough.some((dir) => isWithin(dir, target))) return null;
    const inCheckout = relativeIn(tree.checkout, target);
    if (inCheckout !== null) return forRelative(inCheckout);
    const inSnapshot = stats ? null : relativeIn(tree.snapshot, target);
    if (inSnapshot === null) return null;
    const answer = forRelative(inSnapshot);
    return answer.kind === "shared" ? answer : null;
  };
  // The path of a snapshot directory below the tree pair, `""` for the
  // directory of the pair itself, or `null` outside it.
  const snapshotPrefix = (directory) => {
    const { located, real, stats } = resolve(directory);
    const target = stats ? real : (located ?? real);
    if (target === tree.snapshot) return "";
    return relativeIn(tree.snapshot, target);
  };
  const checkoutNames = (prefix) => {
    try {
      return readdirSync(path.join(tree.checkout, prefix));
    } catch {
      return [];
    }
  };
  view.extraEntries = (directory) => {
    const entries = { files: [], directories: [] };
    const prefix = snapshotPrefix(directory);
    if (prefix === null) return entries;
    for (const name of checkoutNames(prefix)) {
      const answer = forRelative(path.join(prefix, name));
      if (answer.kind !== "shared") continue;
      if (answer.stats.isFile()) entries.files.push(name);
      else if (answer.stats.isDirectory()) entries.directories.push(name);
    }
    return entries;
  };
  view.reset = () => {
    ignoredPaths = null;
    results.clear();
  };
  return view;
};
