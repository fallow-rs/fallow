/**
 * The project side of the warm parity harness: a seeded random generator, a
 * file tree with an undo log, and the inventory that mutations pick from.
 */

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative, sep } from "node:path";

/** A 32-bit generator with the same output on every platform. */
export class Rng {
  constructor(seed) {
    this.state = seed >>> 0;
  }

  next() {
    this.state = (this.state + 0x6d2b79f5) >>> 0;
    let t = this.state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return (t ^ (t >>> 14)) >>> 0;
  }

  below(limit) {
    return this.next() % limit;
  }

  chance(percent) {
    return this.below(100) < percent;
  }

  pick(items) {
    return items.length === 0 ? undefined : items[this.below(items.length)];
  }
}

/** Mix `value` into `seed`, so each sequence and step has its own generator. */
export const mixSeed = (seed, value) => {
  let mixed = (seed ^ Math.imul(value + 1, 0x9e3779b1)) >>> 0;
  mixed = Math.imul(mixed ^ (mixed >>> 16), 0x85ebca6b) >>> 0;
  return (mixed ^ (mixed >>> 13)) >>> 0;
};

const SOURCE_FILE = /\.(?:[cm]?[jt]sx?|vue|svelte|astro)$/;
const CONFIG_FILE =
  /(?:^|\/)(?:[^/]+\.config\.[^/]+|\.[a-z]+rc(?:\.[a-z]+)?|\.storybook\/[^/]+|angular\.json|nx\.json|turbo\.json|project\.json|lerna\.json)$/;
const FALLOW_CONFIG = /(?:^|\/)(?:\.fallowrc\.jsonc?|\.?fallow\.toml)$/;
const LOCKFILE =
  /(?:^|\/)(?:package-lock\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|deno\.lock)$/;
const COMMAND_FILE =
  /(?:^|\/)(?:\.github\/workflows\/[^/]+|\.gitlab-ci\.yml|\.husky\/[^/]+|[^/]+\.sh|Makefile|Dockerfile)$/;

const isTsconfig = (path) => /^tsconfig[^/]*\.jsonc?$/.test(basename(path));

/** Every file below `root` that is not in `node_modules` or `.git`. */
const walk = (root) => {
  const found = [];
  const visit = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === ".git" || entry.name === "node_modules") continue;
      const path = join(dir, entry.name);
      if (entry.isDirectory()) visit(path);
      else if (entry.isFile()) found.push(relative(root, path).split(sep).join("/"));
    }
  };
  visit(root);
  return found.toSorted();
};

const installedPackages = (root, dirs) => {
  const found = [];
  for (const dir of dirs) {
    const base = join(root, dir, "node_modules");
    if (!existsSync(base)) continue;
    for (const name of readdirSync(base)) {
      if (name.startsWith(".")) continue;
      const names = name.startsWith("@")
        ? readdirSync(join(base, name)).map((child) => `${name}/${child}`)
        : [name];
      for (const each of names) found.push(join(dir, "node_modules", each).split(sep).join("/"));
    }
  }
  return found.toSorted();
};

/** The files of the start state, by role. Mutations pick their targets here. */
export const inventory = (root) => {
  const files = walk(root);
  const manifests = files.filter((path) => basename(path) === "package.json");
  const packageDirs = manifests.map((path) => dirname(path)).map((dir) => (dir === "." ? "" : dir));
  const dependencyNames = new Set();
  for (const path of manifests) {
    try {
      const manifest = JSON.parse(readFileSync(join(root, path), "utf8"));
      for (const field of ["dependencies", "devDependencies", "peerDependencies"])
        for (const name of Object.keys(manifest[field] ?? {})) dependencyNames.add(name);
    } catch {
      // A fixture can hold a malformed manifest on purpose.
    }
  }
  return {
    commandFiles: files.filter((path) => COMMAND_FILE.test(path)),
    configs: files.filter((path) => CONFIG_FILE.test(path) && !FALLOW_CONFIG.test(path)),
    dependencyNames: [...dependencyNames].toSorted(),
    fallowConfigs: files.filter((path) => FALLOW_CONFIG.test(path)),
    files,
    ignoreFiles: files.filter((path) => basename(path) === ".gitignore"),
    installed: installedPackages(root, packageDirs),
    lockfiles: files.filter((path) => LOCKFILE.test(path)),
    manifests,
    packageDirs,
    sources: files.filter((path) => SOURCE_FILE.test(path) && !CONFIG_FILE.test(path)),
    tsconfigs: files.filter((path) => isTsconfig(path)),
  };
};

const lstatOrNull = (path) => {
  try {
    return lstatSync(path);
  } catch {
    return null;
  }
};

/** True when `real`, a path without links, is `folder` or below it. */
export const isWithin = (folder, real) => {
  const steps = relative(realpathSync(folder), real);
  return steps !== ".." && !steps.startsWith(`..${sep}`) && !isAbsolute(steps);
};

/**
 * Delete `target`, and fail when it is not below `folder`. The check uses the
 * real path of the directory that holds `target`, because a link on the way
 * can lead out of `folder`. A `target` that is a link goes away itself, and
 * the place that it points at stays.
 */
export const removeInside = (folder, target) => {
  if (lstatOrNull(target) === null) return;
  const real = join(realpathSync(dirname(target)), basename(target));
  if (real === realpathSync(folder) || !isWithin(folder, real))
    throw new Error(`refused to delete ${target}, which is outside ${folder}`);
  rmSync(target, { force: true, recursive: true });
};

const GIT_SETTINGS = [
  "user.name=parity",
  "user.email=parity@example.com",
  "commit.gpgsign=false",
  "core.hooksPath=/dev/null",
  "core.fsmonitor=false",
  "gc.auto=0",
  "core.excludesFile=/dev/null",
].flatMap((setting) => ["-c", setting]);

/**
 * The environment without the Git variables that name another repository, and
 * without the Git settings of the user: a filter in them can run a command.
 */
const gitEnv = () => ({
  ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_"))),
  GIT_AUTHOR_DATE: "2026-01-01T00:00:00Z",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_COMMITTER_DATE: "2026-01-01T00:00:00Z",
});

/**
 * A project copy with an undo log. Each change pushes its inverse, so `undo`
 * gives the start tree back without a new copy of the project.
 */
export class ProjectTree {
  constructor(scope) {
    this.scope = scope;
    this.name = "project";
    this.stash = join(scope, "stash");
    this.stashed = 0;
    this.log = [];
    mkdirSync(this.stash, { recursive: true });
  }

  get root() {
    return join(this.scope, this.name);
  }

  path(relativePath) {
    return join(this.root, relativePath);
  }

  exists(relativePath) {
    return lstatOrNull(this.path(relativePath)) !== null;
  }

  isFile(relativePath) {
    return lstatOrNull(this.path(relativePath))?.isFile() ?? false;
  }

  read(relativePath) {
    try {
      return readFileSync(this.path(relativePath), "utf8");
    } catch {
      return null;
    }
  }

  /**
   * True when the directory that holds `relativePath` is inside the copy. A
   * link in the project can lead to a directory outside it, and a change
   * there would reach the files of another project.
   */
  isInside(relativePath) {
    let dir = dirname(this.path(relativePath));
    while (!existsSync(dir)) dir = dirname(dir);
    return isWithin(this.scope, realpathSync(dir));
  }

  /** Delete a path of the copy, and fail when a link leads out of the copy. */
  discard(absolute) {
    removeInside(this.scope, absolute);
  }

  /** Create the missing parent directories, and log their removal. */
  ensureParent(relativePath) {
    if (!this.isInside(relativePath)) return false;
    const missing = [];
    let dir = dirname(this.path(relativePath));
    while (!existsSync(dir)) {
      missing.push(dir);
      dir = dirname(dir);
    }
    if (!lstatSync(dir).isDirectory() && !existsSync(join(dir, "."))) return false;
    mkdirSync(dirname(this.path(relativePath)), { recursive: true });
    const top = missing.at(-1);
    if (top) this.logRemoval(top);
    return true;
  }

  logRemoval(absolute) {
    const fromScope = relative(this.root, absolute);
    this.log.push(() => this.discard(join(this.root, fromScope)));
  }

  /** Move what is at `relativePath` out of the project, and log its return. */
  remove(relativePath) {
    const stat = lstatOrNull(this.path(relativePath));
    if (!stat || !this.isInside(relativePath)) return false;
    this.stashed += 1;
    const kept = join(this.stash, String(this.stashed));
    renameSync(this.path(relativePath), kept);
    this.log.push(() => {
      this.discard(this.path(relativePath));
      renameSync(kept, this.path(relativePath));
    });
    return true;
  }

  /**
   * Write `content`. An existing file keeps its inode, as with an editor that
   * writes in place. `keepTimes` restores the old modification time with all
   * its nanoseconds, so the step fails when the file system cannot do that.
   */
  write(relativePath, content, { keepTimes = false } = {}) {
    if (!this.isInside(relativePath)) return false;
    const path = this.path(relativePath);
    const stat = lstatOrNull(path);
    if (stat?.isFile()) {
      let previous;
      try {
        previous = readFileSync(path);
      } catch {
        return false;
      }
      this.log.push(() => {
        // A later step can leave the file without the write permission.
        if (existsSync(this.path(relativePath))) chmodSync(this.path(relativePath), 0o600);
        writeFileSync(this.path(relativePath), previous);
        chmodSync(this.path(relativePath), stat.mode & 0o7777);
        utimesSync(this.path(relativePath), stat.atime, stat.mtime);
      });
      if (keepTimes) this.keepTimes(path, () => writeFileSync(path, content));
      else writeFileSync(path, content);
      return true;
    }
    if (stat || !this.ensureParent(relativePath)) return false;
    writeFileSync(path, content);
    this.logRemoval(path);
    return true;
  }

  /**
   * Run `change`, then give `path` its old times back. A JavaScript `Date`
   * loses the nanoseconds, which fallow reads, so `touch` copies the times.
   */
  keepTimes(path, change) {
    const reference = join(this.stash, "times");
    const modified = () => statSync(path, { bigint: true }).mtimeNs;
    const before = modified();
    const copyTimes = (from, to) => spawnSync("touch", ["-r", from, to]);
    copyTimes(path, reference);
    change();
    copyTimes(reference, path);
    if (modified() !== before) throw new Error(`the modification time of ${path} changed`);
  }

  rename(from, to) {
    if (!this.exists(from) || !this.isInside(from)) return false;
    if (this.exists(to) || !this.ensureParent(to)) return false;
    renameSync(this.path(from), this.path(to));
    this.log.push(() => renameSync(this.path(to), this.path(from)));
    return true;
  }

  /** Replace what is at `relativePath` with a link that points at `target`. */
  link(relativePath, target) {
    const ready = this.exists(relativePath)
      ? this.remove(relativePath)
      : this.ensureParent(relativePath);
    if (!ready) return false;
    symlinkSync(target, this.path(relativePath));
    this.logRemoval(this.path(relativePath));
    return true;
  }

  linkTarget(relativePath) {
    try {
      return readlinkSync(this.path(relativePath));
    } catch {
      return null;
    }
  }

  chmod(relativePath, mode) {
    const stat = lstatOrNull(this.path(relativePath));
    if (!stat?.isFile() || !this.isInside(relativePath)) return false;
    chmodSync(this.path(relativePath), mode);
    this.log.push(() => chmodSync(this.path(relativePath), stat.mode & 0o7777));
    return true;
  }

  touch(relativePath) {
    const stat = lstatOrNull(this.path(relativePath));
    if (!stat?.isFile() || !this.isInside(relativePath)) return false;
    const now = new Date();
    utimesSync(this.path(relativePath), now, now);
    this.log.push(() => utimesSync(this.path(relativePath), stat.atime, stat.mtime));
    return true;
  }

  /** Move the whole project to a directory with another name. */
  relocate(name) {
    const previous = this.name;
    if (previous === name) return false;
    renameSync(this.root, join(this.scope, name));
    this.name = name;
    this.log.push(() => {
      renameSync(this.root, join(this.scope, previous));
      this.name = previous;
    });
    return true;
  }

  git(...args) {
    return spawnSync("git", ["-C", this.root, ...GIT_SETTINGS, ...args], {
      encoding: "utf8",
      env: gitEnv(),
    });
  }

  /**
   * Check out `branch` over the current tree, as `git checkout -f` does. Each
   * file that the checkout can change goes into the undo log first.
   */
  checkout(branch) {
    const changed = new Set();
    for (const args of [
      ["diff", "--name-only", "-z", "HEAD", branch],
      ["diff", "--name-only", "-z", "HEAD"],
    ])
      for (const path of this.git(...args).stdout.split("\0")) if (path) changed.add(path);
    const before = [...changed].map((path) => {
      const stat = lstatOrNull(this.path(path));
      if (stat?.isSymbolicLink()) return { link: readlinkSync(this.path(path)), path };
      if (!stat?.isFile()) return { path };
      try {
        return { content: readFileSync(this.path(path)), path, stat };
      } catch {
        return { path, skip: true };
      }
    });
    const head = this.git("symbolic-ref", "--short", "HEAD").stdout.trim();
    if (this.git("checkout", "-q", "-f", branch).status !== 0) return false;
    this.log.push(() => {
      this.git("checkout", "-q", "-f", head);
      for (const { content, link, path, skip, stat } of before) {
        if (skip) continue;
        const absolute = this.path(path);
        if (content === undefined || !existsSync(absolute) || !lstatSync(absolute).isFile())
          this.discard(absolute);
        if (link !== undefined) {
          mkdirSync(dirname(absolute), { recursive: true });
          symlinkSync(link, absolute);
        } else if (content !== undefined) {
          mkdirSync(dirname(absolute), { recursive: true });
          writeFileSync(absolute, content);
          chmodSync(absolute, stat.mode & 0o7777);
          utimesSync(absolute, stat.atime, stat.mtime);
        }
      }
    });
    return true;
  }

  /** Give the start tree back. */
  undo() {
    while (this.log.length > 0) this.log.pop()();
    this.discard(this.stash);
    mkdirSync(this.stash, { recursive: true });
  }
}

/** Choose the damage for a cache file of `size` bytes. */
export const planDamage = (size, rng) => {
  const way = rng.pick(["truncate", "flip", "zero", "empty"]);
  return { size, start: way === "empty" ? 0 : rng.below(size), way };
};

/**
 * Damage one cache file in place, and name the changed bytes. A file with
 * another size than the planned one takes the damage at the same share.
 */
export const damageCacheFile = (path, { size, start: planned, way }) => {
  const bytes = readFileSync(path);
  const start =
    bytes.length === size ? planned : Math.floor((planned / size) * Math.max(bytes.length, 1));
  if (way === "empty" || way === "truncate") {
    writeFileSync(path, bytes.subarray(0, start));
    return `${way}, ${start} of ${bytes.length} bytes stay`;
  }
  const end = Math.min(bytes.length, start + (way === "flip" ? 1 : 64));
  const before = bytes.subarray(start, end).toString("hex");
  for (let index = start; index < end; index += 1)
    bytes[index] = way === "flip" ? bytes[index] ^ 0x41 : 0;
  writeFileSync(path, bytes);
  return `${way}, bytes ${start} to ${end} of ${bytes.length}, was ${before}`;
};
