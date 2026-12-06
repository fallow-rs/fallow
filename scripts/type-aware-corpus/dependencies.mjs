import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

export const DEPENDENCY_DIRECTORY_NAMES = new Set(["node_modules", ".pnpm-store"]);

/**
 * The tracked, pinned dependency set of the corpus. Its install is the only
 * place where the fixtures resolve packages and the sidecar resolves
 * TypeScript, so a change of the root dependencies cannot change the corpus
 * evidence.
 */
const CORPUS_DEPENDENCY_SET = resolve(REPO_ROOT, "benchmarks/type-aware-corpus-dependencies");

const DEPENDENCY_SET_FILES = ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml"];

/**
 * The files of the published sidecar package besides its entry file. The
 * sidecar reads its version from its own `package.json`.
 */
const SIDECAR_RUNTIME_ENTRIES = ["package.json", "src"];

const INSTALL_STAMP = ".dependency-set.sha256";

const ancestorDirectories = (root) => {
  const directories = [];
  let ancestor = dirname(resolve(root));
  while (true) {
    directories.push(ancestor);
    const parent = dirname(ancestor);
    if (parent === ancestor) return directories;
    ancestor = parent;
  }
};

const containsInstalledDependencies = (root) =>
  [...DEPENDENCY_DIRECTORY_NAMES].some((name) => existsSync(resolve(root, name)));

// Fallow and the sidecar canonicalize the analysis root, so the corpus must
// judge dependency resolution from the same real path.
const realPath = (path) => {
  const lexical = resolve(path);
  let existing = lexical;
  while (!existsSync(existing)) existing = dirname(existing);
  return join(realpathSync.native(existing), relative(existing, lexical));
};

/**
 * The corpus home of an artifact directory: a directory outside the
 * repository that holds the pinned dependency install, a copy of the sidecar
 * runtime and the prepared fixtures. A fixture inside the repository would
 * also resolve packages from the root `node_modules`, because module
 * resolution reads every ancestor directory. The name comes from the absolute
 * path of the artifact directory, not its real path, so a build cache that
 * links `target` to a new directory keeps the same home.
 */
export const corpusHome = (outDir, base = tmpdir()) =>
  join(
    realPath(base),
    "fallow-type-aware-corpus",
    createHash("sha256").update(resolve(outDir)).digest("hex").slice(0, 16),
  );

/** The nearest directory above `root` with a `node_modules` directory, or null. */
export const nearestDependencyRoot = (root) =>
  ancestorDirectories(realPath(root)).find((directory) =>
    existsSync(resolve(directory, "node_modules")),
  ) ?? null;

// The install holds platform packages, such as the native compiler, so an
// install of another platform or architecture is not reused.
const dependencySetDigest = (setDirectory) => {
  const digest = createHash("sha256");
  digest.update(`${process.platform}-${process.arch}\0`);
  for (const name of DEPENDENCY_SET_FILES) {
    digest.update(name);
    digest.update("\0");
    digest.update(readFileSync(resolve(setDirectory, name)));
    digest.update("\0");
  }
  return digest.digest("hex");
};

const runPnpmInstall = (home) => {
  const result = spawnSync("pnpm", ["install", "--frozen-lockfile", "--ignore-scripts"], {
    cwd: home,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.status !== 0) {
    const detail = `${result.stderr ?? ""}${result.stdout ?? ""}`.trim().slice(-2_000);
    throw new Error(`pinned corpus dependency install failed in ${home}: ${detail}`);
  }
};

const installedDigest = (home) => {
  const stamp = resolve(home, INSTALL_STAMP);
  if (!existsSync(resolve(home, "node_modules")) || !existsSync(stamp)) return null;
  return readFileSync(stamp, "utf8");
};

/**
 * Installs the pinned dependency set in `home`. The install runs again only
 * when the tracked set changed since the last install.
 */
const installDependencySet = (home, setDirectory, install) => {
  const digest = dependencySetDigest(setDirectory);
  if (installedDigest(home) === digest) return;
  rmSync(resolve(home, "node_modules"), { recursive: true, force: true });
  rmSync(resolve(home, INSTALL_STAMP), { force: true });
  for (const name of DEPENDENCY_SET_FILES) {
    cpSync(resolve(setDirectory, name), resolve(home, name));
  }
  install(home);
  writeFileSync(resolve(home, INSTALL_STAMP), digest);
};

/** The regular files below `root`, sorted. Links are not followed. */
export const filesBelow = (root) => {
  if (!existsSync(root)) return [];
  const files = [];
  const visit = (directory) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) visit(path);
      else if (entry.isFile()) files.push(path);
    }
  };
  visit(root);
  return files.toSorted();
};

const sidecarRuntimeDigest = (sourceDirectory, entries) => {
  const digest = createHash("sha256");
  const files = entries.flatMap((entry) => {
    const path = resolve(sourceDirectory, entry);
    if (!existsSync(path)) return [];
    return lstatSync(path).isDirectory() ? filesBelow(path) : [path];
  });
  for (const file of files) {
    digest.update(relative(sourceDirectory, file).replaceAll("\\", "/"));
    digest.update("\0");
    digest.update(readFileSync(file));
    digest.update("\0");
  }
  return digest.digest("hex").slice(0, 16);
};

/**
 * Copies the sidecar runtime to `home/sidecar-<digest>`. The copy has no
 * `node_modules` of its own, so the sidecar resolves TypeScript from the
 * pinned install, and the read scope of the checker covers that install. The
 * directory name comes from the content, so a second corpus command never
 * replaces the files of a copy that a running command uses. Returns the path
 * of the copied entry file.
 */
const copySidecarRuntime = (home, sidecarBin) => {
  const sourceDirectory = dirname(realPath(sidecarBin));
  if (sourceDirectory.startsWith(`${realPath(home)}${sep}`)) return resolve(sidecarBin);
  const entries = [basename(sidecarBin), ...SIDECAR_RUNTIME_ENTRIES];
  const stagedDirectory = resolve(
    home,
    `sidecar-${sidecarRuntimeDigest(sourceDirectory, entries)}`,
  );
  const stagedBin = resolve(stagedDirectory, basename(sidecarBin));
  if (existsSync(stagedBin)) return stagedBin;
  const partial = `${stagedDirectory}.${process.pid}.tmp`;
  rmSync(partial, { recursive: true, force: true });
  mkdirSync(partial, { recursive: true });
  for (const entry of entries) {
    const source = resolve(sourceDirectory, entry);
    if (existsSync(source)) cpSync(source, resolve(partial, entry), { recursive: true });
  }
  try {
    renameSync(partial, stagedDirectory);
  } catch (error) {
    // Another command made the same copy first.
    rmSync(partial, { recursive: true, force: true });
    if (!existsSync(stagedBin)) throw error;
  }
  return stagedBin;
};

/**
 * Creates `directory` for the current user only, or checks an existing one.
 * The temporary directory can be shared between users, as `/tmp` on Linux.
 * The corpus runs the sidecar copy and the install in the home, so a
 * directory that another user made or can write is refused.
 */
const assertPrivateDirectory = (directory) => {
  mkdirSync(dirname(directory), { recursive: true });
  try {
    mkdirSync(directory, { mode: 0o700 });
  } catch (error) {
    if (error?.code !== "EEXIST") throw error;
  }
  const stats = lstatSync(directory);
  const refuse = (reason) => {
    throw new Error(`corpus home base ${directory} ${reason}; remove it and run again`);
  };
  if (!stats.isDirectory()) refuse("is not a real directory");
  if (process.platform === "win32") return;
  if (stats.uid !== process.getuid()) refuse("belongs to another user");
  if ((stats.mode & 0o022) !== 0) refuse("is writable by other users");
};

/**
 * Prepares the corpus home: the pinned dependency install and, when a
 * sidecar is given, a fresh copy of its runtime. Returns the path of the
 * copied sidecar entry file, or null without a sidecar.
 */
export const stageCorpusHome = ({
  home,
  sidecarBin = null,
  setDirectory = CORPUS_DEPENDENCY_SET,
  install = runPnpmInstall,
}) => {
  if (realPath(home).startsWith(`${realPath(REPO_ROOT)}${sep}`)) {
    throw new Error(`corpus home ${home} must be outside the repository ${REPO_ROOT}`);
  }
  assertPrivateDirectory(dirname(home));
  mkdirSync(home, { recursive: true, mode: 0o700 });
  installDependencySet(home, setDirectory, install);
  return sidecarBin === null ? null : copySidecarRuntime(home, sidecarBin);
};

/**
 * Checks that the fixture at `root` resolves its packages only from the
 * pinned install in `home`, and returns the dependency provenance of the
 * fixture.
 */
export const fixtureDependencyEnvironment = (root, projectId, home) => {
  if (!existsSync(root)) {
    throw new Error(`${projectId} fixture is missing: ${root}; run prepare or supplemental first`);
  }
  const realHome = realPath(home);
  const realRoot = realPath(root);
  if (!realRoot.startsWith(`${realHome}${sep}`)) {
    throw new Error(
      `${projectId} fixture path ${resolve(root)} resolves to ${realRoot}, outside the corpus home ${realHome}`,
    );
  }
  const dependencyRoots = ancestorDirectories(realRoot).filter(containsInstalledDependencies);
  if (dependencyRoots.some((dependencyRoot) => dependencyRoot !== realHome)) {
    throw new Error(
      `${projectId} resolves dependencies from an unapproved ancestor: ${dependencyRoots.join(", ")}`,
    );
  }
  if (dependencyRoots.length === 0) {
    throw new Error(
      `${projectId} finds no installed dependencies above ${realRoot}; run prepare to install the pinned corpus dependencies in ${realHome}`,
    );
  }
  return {
    dependency_installation: "pinned-corpus-set",
    dependency_root: realHome,
  };
};

const sha256File = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

const dependencyTypeTreeHashes = new Map();

const dependencyTypeTreeHash = (root) => {
  const cached = dependencyTypeTreeHashes.get(root);
  if (cached) return cached;
  const dependencyRoot = resolve(root, "node_modules");
  const paths = filesBelow(dependencyRoot).filter(
    (path) =>
      basename(path) === "package.json" ||
      path.endsWith(".d.ts") ||
      path.endsWith(".d.mts") ||
      path.endsWith(".d.cts"),
  );
  const digest = createHash("sha256");
  for (const path of paths) {
    digest.update(relative(dependencyRoot, path).replaceAll("\\", "/"));
    digest.update("\0");
    digest.update(readFileSync(path));
    digest.update("\0");
  }
  const hash = digest.digest("hex");
  dependencyTypeTreeHashes.set(root, hash);
  return hash;
};

// The corpus home is a temporary directory, so the published provenance names
// the tracked dependency set instead of the install path. The
// `node_modules/...` paths of the records are relative to the install.
export const publishDependencyEnvironment = (environment) => {
  const lockfile = resolve(CORPUS_DEPENDENCY_SET, "pnpm-lock.yaml");
  return {
    dependency_installation: environment.dependency_installation,
    path_base: "corpus-dependency-install",
    dependency_root: relative(REPO_ROOT, CORPUS_DEPENDENCY_SET).replaceAll("\\", "/"),
    lockfile: relative(REPO_ROOT, lockfile).replaceAll("\\", "/"),
    lockfile_sha256: sha256File(lockfile),
    type_declaration_tree_sha256: dependencyTypeTreeHash(environment.dependency_root),
  };
};
