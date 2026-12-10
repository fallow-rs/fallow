import { existsSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";

import { selectBackend, supportedRange, supportsVersion } from "./backend-selection.mjs";
import { createReadScope } from "./read-scope.mjs";

const SELECTED = selectBackend();
const { version: resolvedVersion } = await import(SELECTED.package);
if (!supportsVersion(SELECTED, resolvedVersion)) {
  throw new Error(
    `${SELECTED.package} backend version ${resolvedVersion} is outside the supported range ${supportedRange(SELECTED)}`,
  );
}

/**
 * The selected backend. `version` is the resolved package version, which can
 * differ from the tested version in the protocol manifest.
 */
export const BACKEND = Object.freeze({ ...SELECTED, version: resolvedVersion });
// TypeScript 7.1 serves the API at `typescript/sync`. TypeScript 7.0 and its
// 7.1 dev builds serve it at `typescript/unstable/sync`.
const importApi = async (subpath) => {
  try {
    return await import(`${BACKEND.package}/${subpath}`);
  } catch (error) {
    if (error?.code !== "ERR_PACKAGE_PATH_NOT_EXPORTED") throw error;
    return import(`${BACKEND.package}/unstable/${subpath}`);
  }
};
export const sync = await importApi("sync");
export const ast = await importApi("ast/is");
export const { SyntaxKind, NodeFlags } = await importApi("ast");
const { serverFS } = await importApi("fs");

/**
 * The value a `readFile` callback returns to read the file from disk.
 * TypeScript 7.0 reads from disk on `undefined`. TypeScript 7.1 treats
 * `undefined` as a missing file and needs the `serverFS.useOS` sentinel.
 */
export const READ_FROM_DISK = serverFS?.useOS;

/**
 * The value a `readFile` callback returns for a file that the checker must
 * treat as missing. An API with `serverFS` (TypeScript 7.1 and tsrs) reads
 * `undefined` as a missing file and refuses `null`. TypeScript 7.0 reads
 * `undefined` from disk, so it gets `null`.
 */
const MISSING_FILE = serverFS ? undefined : null;

const FS_CALLBACK_DEFAULTS = serverFS
  ? {
      readFile: serverFS.useOS,
      fileExists: serverFS.useOS,
      directoryExists: serverFS.useOS,
      getAccessibleEntries: serverFS.useOS,
      realpath: serverFS.useOS,
      stat: serverFS.useOS,
      writeFile: serverFS.useOS,
      removeFile: serverFS.useOS,
    }
  : {};

/**
 * TypeScript 7.0 finds a project by its config file name. TypeScript 7.1 keys
 * `getProject` by project id and finds a config file through
 * `getConfiguredProject`.
 */
const getProject = (snapshot, name) =>
  snapshot.getProject(name) ?? snapshot.getConfiguredProject(name);

/**
 * Give a TypeScript 7.1 API the TypeScript 7.0 `updateSnapshot(changes)`
 * contract: each call applies `changes` to the newest snapshot and returns
 * current programs.
 *
 * - 7.0 `fileChanges` become 7.1 `fileNotifications`, and `ensurePrograms`
 *   rebuilds the programs that those notifications make dirty.
 * - 7.1 derives a snapshot from a live base snapshot, so a snapshot that the
 *   caller disposes stays alive while it is the newest one. The caller's
 *   handle still acts as disposed, as it does on 7.0.
 * - 7.1 rejects the whole update when an `openFiles` entry does not exist.
 *   7.0 ignores that file, so the wrapper drops missing files first.
 */
const withLinearSnapshots = (api) => {
  const entries = new Set();
  let head;
  const disposeWhenUnused = (entry) => {
    if (entry === head || entry.open > 0) return;
    entries.delete(entry);
    if (!entry.snapshot.isDisposed()) entry.snapshot.dispose();
  };
  const handle = (entry) => {
    entry.open += 1;
    let released = false;
    const dispose = () => {
      if (released) return;
      released = true;
      entry.open -= 1;
      disposeWhenUnused(entry);
    };
    return new Proxy(entry.snapshot, {
      get(target, property) {
        if (property === "dispose" || property === Symbol.dispose) return dispose;
        if (property === "isDisposed") return () => released || target.isDisposed();
        if (released) throw new Error("Snapshot is disposed");
        if (property === "getProject") return getProject.bind(undefined, target);
        const value = Reflect.get(target, property, target);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  };
  const updateSnapshot = ({ fileChanges, openFiles, ...rest } = {}) => {
    const changes = {
      ...rest,
      ...(openFiles ? { openFiles: openFiles.filter((file) => existsSync(file)) } : {}),
      ...(fileChanges ? { fileNotifications: fileChanges } : {}),
      ensurePrograms: true,
    };
    const previous = head;
    head = {
      snapshot: previous ? previous.snapshot.update(changes) : api.createSnapshot(changes),
      open: 0,
    };
    entries.add(head);
    if (previous) disposeWhenUnused(previous);
    return handle(head);
  };
  const close = () => {
    for (const entry of entries) {
      if (!entry.snapshot.isDisposed()) entry.snapshot.dispose();
    }
    entries.clear();
    head = undefined;
    api.close();
  };
  return new Proxy(api, {
    get(target, property) {
      if (property === "updateSnapshot") return updateSnapshot;
      if (property === "close") return close;
      const value = Reflect.get(target, property, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
};

/**
 * The `node_modules` directory that holds the backend package. The platform
 * package of the compiler, with its library files, is installed next to it.
 */
const COMPILER_DIRS = (() => {
  try {
    const manifest = createRequire(import.meta.url).resolve(`${BACKEND.package}/package.json`);
    const packageDir = path.dirname(realpathSync(manifest));
    return [packageDir, path.dirname(packageDir), path.dirname(path.dirname(packageDir))].filter(
      (dir) => path.basename(dir) === "node_modules" || dir === packageDir,
    );
  } catch {
    return [];
  }
})();

/**
 * The answer of each scoped file system callback, besides `readFile`, for a
 * path outside the read scope: a directory lists no entries.
 *
 * Each scoped callback costs one round trip from the checker for each call.
 * So the callbacks that give no file content (`fileExists`,
 * `directoryExists`, `stat` and `realpath`) go to the checker host. The one
 * exception is `realpath` in a base snapshot (see `createReadScope`). A link
 * that `realpath` resolves to a path outside the scope stays unreadable,
 * because `readFile` checks the resolved path of each file itself.
 */
const REFUSED = {
  getAccessibleEntries: () => ({ files: [], directories: [] }),
};

/**
 * Give `fs` callbacks that keep the checker inside the read scope of `root`
 * (see {@link createReadScope}). A refused file reads as missing. A path in
 * scope goes to the callback of the caller, or to the file system.
 */
export const withReadScope = (scope, fs = {}) => {
  const scoped = { ...fs };
  const readFile = fs.readFile ?? (() => READ_FROM_DISK);
  scoped.readFile = (fileName) => (scope.readable(fileName) ? readFile(fileName) : MISSING_FILE);
  for (const [name, refused] of Object.entries(REFUSED)) {
    const inner = fs[name] ?? (() => FS_CALLBACK_DEFAULTS[name]);
    scoped[name] = (fileName) => (scope.inScope(fileName) ? inner(fileName) : refused(fileName));
  }
  if (scope.realpath) {
    const realpath = fs.realpath ?? (() => FS_CALLBACK_DEFAULTS.realpath);
    scoped.realpath = (fileName) => scope.realpath(fileName) ?? realpath(fileName);
  }
  return scope.baseView ? withBaseView(scope, scoped) : scoped;
};

/** The size limit for one base view file, the same as for each checker read. */
const MAX_BASE_VIEW_BYTES = 64 * 1024 * 1024;

const NO_ENTRIES = Object.freeze({ files: [], directories: [] });

const statOrNull = (file) => {
  try {
    return statSync(file);
  } catch {
    return null;
  }
};

// A link in the listing counts as the kind of its target, as in the
// listing of the checker host.
const listedEntries = (directory) => {
  const entries = { files: [], directories: [] };
  let dirents = [];
  try {
    dirents = readdirSync(directory, { withFileTypes: true });
  } catch {
    // A directory that disappears lists no entries.
  }
  for (const entry of dirents) {
    const stats = entry.isSymbolicLink() ? statOrNull(path.join(directory, entry.name)) : entry;
    if (stats?.isFile()) entries.files.push(entry.name);
    else if (stats?.isDirectory()) entries.directories.push(entry.name);
  }
  return entries;
};

const joinEntries = (left, right) => ({
  files: [...new Set([...left.files, ...right.files])],
  directories: [...new Set([...left.directories, ...right.directories])],
});

const isEmpty = (entries) => entries.files.length === 0 && entries.directories.length === 0;

const fileText = (file) => {
  const stats = statOrNull(file);
  if (!stats?.isFile() || stats.size > MAX_BASE_VIEW_BYTES) return MISSING_FILE;
  try {
    return readFileSync(file, "utf8");
  } catch {
    return MISSING_FILE;
  }
};

/**
 * Give the checker of a base snapshot the paths that `scope.baseView`
 * resolves (see `createBaseView`). A path whose answer is not `mapped` goes
 * to the callbacks of `scoped`, because the file system gives the same
 * answer. A mapped path answers from the resolved file, or from the source
 * of a shared file, and a missing path does not exist. A directory also
 * lists its shared children.
 */
const withBaseView = (scope, scoped) => {
  const view = scope.baseView;
  const fallback = (name) => scoped[name] ?? (() => FS_CALLBACK_DEFAULTS[name]);
  const readFile = fallback("readFile");
  const fileExists = fallback("fileExists");
  const directoryExists = fallback("directoryExists");
  const getAccessibleEntries = fallback("getAccessibleEntries");
  const mappedAnswer = (fileName) => {
    if (!path.isAbsolute(fileName)) return null;
    const answer = view.resolve(fileName);
    return answer.mapped ? answer : null;
  };
  const existsAs = (kind, otherwise) => (fileName) => {
    const answer = mappedAnswer(fileName);
    if (answer === null) return otherwise(fileName);
    if (answer.kind === "missing") return false;
    return answer.kind === "shared" || scope.inScope(answer.path)
      ? Boolean(answer.stats?.[kind]())
      : false;
  };
  const text = (fileName) => {
    const answer = mappedAnswer(fileName);
    if (answer === null) return readFile(fileName);
    if (answer.kind === "shared") return fileText(answer.source);
    if (answer.kind === "missing" || !scope.readable(answer.path)) return MISSING_FILE;
    return fileText(answer.path);
  };
  const entries = (directory) => {
    if (!path.isAbsolute(directory)) return getAccessibleEntries(directory);
    const answer = view.resolve(directory);
    const shared = view.sharedEntries(answer);
    if (!answer.mapped && isEmpty(shared)) return getAccessibleEntries(directory);
    if (answer.kind === "missing") return NO_ENTRIES;
    const own =
      answer.kind === "plain" && scope.inScope(answer.path)
        ? listedEntries(answer.path)
        : NO_ENTRIES;
    return joinEntries(own, shared);
  };
  return {
    ...scoped,
    readFile: text,
    fileExists: existsAs("isFile", fileExists),
    directoryExists: existsAs("isDirectory", directoryExists),
    getAccessibleEntries: entries,
  };
};

/** Drop the path cache of `scope` before each snapshot update of `api`. */
const resettingScope = (api, scope) =>
  new Proxy(api, {
    get(target, property) {
      const value = Reflect.get(target, property, target);
      if (property === "updateSnapshot") {
        return (...args) => {
          scope.reset();
          return value.apply(target, args);
        };
      }
      return typeof value === "function" ? value.bind(target) : value;
    },
  });

/** Time that the backend gets to exit after the end of its input. */
const BACKEND_EXIT_GRACE_MS = 5_000;

/**
 * Make `api.close()` end the backend through the end of its input, without a
 * signal.
 *
 * The API close destroys the stdin of the backend and then sends SIGTERM. The
 * native backend turns SIGTERM into a canceled context. Its request loop
 * checks that context before each read. When the signal arrives before the
 * loop reads the end of input, the backend writes "context canceled" to the
 * stderr that it shares with the sidecar (fallow-rs/fallow#4325). At the end
 * of input alone, the backend exits 0 with no output.
 *
 * A backend that is still alive after the grace time gets SIGKILL, which it
 * cannot handle. The timer keeps the sidecar alive until the backend exits.
 * Fallow waits for that exit anyway, because it reads the stderr that the
 * backend shares with the sidecar until the stderr closes.
 *
 * On Windows the kill ends the process with no handler, so the API keeps its
 * own kill there. `client.channel.child` is a private field of the API of
 * both backends. The tests of `close` fail when a backend release moves it.
 */
const endBackendWithoutSignal = (api) => {
  const child = api.client?.channel?.child;
  if (process.platform === "win32" || typeof child?.kill !== "function") return;
  const kill = child.kill.bind(child);
  child.kill = () => {
    if (child.exitCode !== null || child.signalCode !== null) return false;
    const timer = setTimeout(() => kill("SIGKILL"), BACKEND_EXIT_GRACE_MS);
    child.once("exit", () => clearTimeout(timer));
    return true;
  };
};

/**
 * Create a backend API with the TypeScript 7.0 snapshot contract. With a
 * `cwd`, the checker touches only the paths in the read scope of that root.
 * `scopeRoot` and `baseSnapshot` override the scope root and the base
 * snapshot relation that fallow sets in the environment.
 *
 * @param {{ cwd?: string, scopeRoot?: string, baseSnapshot?: ReturnType<typeof import("./read-scope.mjs").parseBaseSnapshot>, fs?: Record<string, unknown> }} options
 */
export const createApi = (options = {}) => {
  const { scopeRoot, baseSnapshot, ...apiOptions } = options;
  const scope = options.cwd
    ? createReadScope(options.cwd, COMPILER_DIRS, scopeRoot, baseSnapshot)
    : null;
  const scoped = scope ? withReadScope(scope, options.fs) : options.fs;
  const fs = scoped ? { ...FS_CALLBACK_DEFAULTS, ...scoped } : undefined;
  const api = new sync.API({ ...apiOptions, ...(fs ? { fs } : {}) });
  endBackendWithoutSignal(api);
  const linear = typeof api.createSnapshot === "function" ? withLinearSnapshots(api) : api;
  return scope ? resettingScope(linear, scope) : linear;
};

const INFERRED_PROJECT_ID = "/dev/null/inferred";

/**
 * Whether a project is the inferred project. Both versions give it the id
 * `/dev/null/inferred`. Only 7.0 also uses that id as its config file name.
 */
export const isInferredProject = (project) =>
  project.id.split(path.sep).join("/") === INFERRED_PROJECT_ID;

/** Config file name with the 7.0 value `/dev/null/inferred` for the inferred project. */
export const projectConfigFileName = (project) =>
  isInferredProject(project) ? INFERRED_PROJECT_ID : project.configFileName;

/**
 * Name node of a heritage clause type. TypeScript 7.0 wraps it in an
 * ExpressionWithTypeArguments (`expression`). TypeScript 7.1 uses a
 * TypeReference (`typeName`) in `implements` and interface `extends` clauses.
 */
export const heritageTypeName = (heritageType) => heritageType.expression ?? heritageType.typeName;

/**
 * Compiler options of a project. TypeScript 7.1 beta moves them from
 * `compilerOptions` to `parsedCommandLine.options`.
 */
export const projectCompilerOptions = (project) =>
  project.compilerOptions ?? project.parsedCommandLine?.options ?? {};
