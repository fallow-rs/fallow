// Generated from tools/mutation-runner/src/runtime/bun-overlay.mjs. Do not edit.
import {
  constants,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  unlinkSync,
} from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, extname, join, parse, relative, sep } from "node:path";

import { plugin } from "bun";

import { escapeRegExp, realPath } from "./child.mjs";

const LOADERS = { ".tsx": "tsx", ".jsx": "jsx", ".js": "js", ".mjs": "js", ".cjs": "js" };

const STRICT_FLAG = "--disallow-code-generation-from-strings=strict";

const require = createRequire(import.meta.url);

/**
 * The entries of a folder above the project root that the module resolution of
 * Bun reads: packages, the package type and the path aliases.
 */
const RESOLUTION_ENTRIES = [
  "node_modules",
  "package.json",
  "tsconfig.json",
  "jsconfig.json",
  "bunfig.toml",
];

/**
 * Links each entry of the folder `from` into the mirror folder `dir`. Above
 * the project root, only the entries of `RESOLUTION_ENTRIES` get a link.
 */
const fillMirrorDir = (dir, from, insideRoot) => {
  const names = insideRoot
    ? readdirSync(from)
    : RESOLUTION_ENTRIES.filter((name) => existsSync(join(from, name)));
  for (const name of names) {
    try {
      symlinkSync(join(from, name), join(dir, name));
    } catch (error) {
      // The chain of an earlier copy already made this entry a real folder.
      if (error?.code !== "EEXIST") throw error;
    }
  }
};

/**
 * Gives a function that copies the instrumented file of an overlay entry into
 * a private mirror of the folder tree, and gives the path of the copy.
 *
 * Each folder from the file system root to the source file has a real folder
 * in the mirror. Each other entry of such a folder is a symbolic link to the
 * original entry. Above the project root, only the entries that the module
 * resolution reads get a link. Bun follows the links to the real paths, so a relative
 * import, a parent folder import or a package import of the copy loads the
 * same module as the import of the original file. The copy has a unique name,
 * so the link of the original file stays in the folder.
 */
const createMirror = (overlayPath) => {
  const mirror = mkdtempSync(join(dirname(overlayPath), "strict-"));
  const volumes = new Map();
  const volumeDir = (root) => {
    let dir = volumes.get(root);
    if (dir === undefined) {
      // One mirror folder for each volume root, for example `C:\` and `D:\`.
      dir = join(mirror, root.replace(/[^A-Za-z0-9]/gu, "") || "root");
      mkdirSync(dir);
      fillMirrorDir(dir, root, false);
      volumes.set(root, dir);
    }
    return dir;
  };
  const realDir = (from, projectRoot) => {
    const { root } = parse(from);
    let dir = volumeDir(root);
    let current = root;
    for (const part of relative(root, from).split(sep).filter(Boolean)) {
      dir = join(dir, part);
      current = join(current, part);
      const insideRoot = !relative(projectRoot, current).startsWith("..");
      const stat = lstatSync(dir, { throwIfNoEntry: false });
      if (stat === undefined || stat.isSymbolicLink()) {
        // An entry above the project root has no link, and an entry of the
        // chain is a link to the original folder until this step.
        if (stat !== undefined) unlinkSync(dir);
        mkdirSync(dir);
        fillMirrorDir(dir, current, insideRoot);
      }
    }
    return dir;
  };
  return (sourcePath, entry) => {
    // `entry.source` is the path of the file below the project root. When the
    // real path does not end with it, each folder counts as inside the root.
    const below = entry.source.split("/").join(sep);
    const projectRoot = sourcePath.endsWith(`${sep}${below}`)
      ? sourcePath.slice(0, sourcePath.length - below.length)
      : parse(sourcePath).root;
    const copy = join(
      realDir(dirname(sourcePath), projectRoot),
      `.fallow-mutation.${basename(sourcePath)}`,
    );
    // A project file with this name has a link here. The copy replaces the
    // link and never writes through it.
    rmSync(copy, { force: true });
    copyFileSync(entry.target, copy, constants.COPYFILE_EXCL);
    return copy;
  };
};

/** True when `value` is the namespace object of an ES module. */
const isModuleNamespace = (value) => Object.prototype.toString.call(value) === "[object Module]";

/**
 * Gives the `onLoad` result for an overlay entry under
 * `--disallow-code-generation-from-strings=strict`. With that flag, Bun refuses
 * each module whose source comes from the `contents` of an `onLoad` hook
 * (issue #6294). The hook loads a copy of the instrumented file with `require`
 * and gives its exports as an object module. A CommonJS file also gets its
 * `module.exports` as the default export, as in an ES import of it.
 *
 * An object module has these limits:
 *
 * - An importer does not see a later change of an exported `let`.
 * - `require` of a CommonJS file gives an object, also when
 *   `module.exports` is a function.
 * - An import cycle back to the source file fails.
 * - `import.meta.path` of the file is the path of the copy.
 */
const strictLoader = (overlayPath) => {
  const copyOf = createMirror(overlayPath);
  return (sourcePath, entry) => {
    const exports = require(copyOf(sourcePath, entry));
    return {
      exports: isModuleNamespace(exports) ? exports : { ...exports, default: exports },
      loader: "object",
    };
  };
};

/** Gives the source text of the instrumented file to Bun. */
const contentsLoader = (sourcePath, entry) => ({
  contents: readFileSync(entry.target, "utf8"),
  loader: LOADERS[extname(sourcePath)] ?? "ts",
});

/**
 * Serves the instrumented file of each overlay entry through a Bun plugin.
 * `overlay` is the map of `readOverlay` from the file at `overlayPath`. Gives
 * the set of the source paths that the process loaded.
 */
export const serveBunOverlay = (overlay, overlayPath) => {
  const loaded = new Set();
  // The filter names each overlay file by its real path and by the path in the
  // map, so that no other file goes through the hook.
  const overlayPaths = [
    ...new Set([...overlay].flatMap(([real, entry]) => [real, entry.path ?? real])),
  ];
  if (overlayPaths.length === 0) return loaded;
  const filter = new RegExp(`^(?:${overlayPaths.map(escapeRegExp).join("|")})$`, "u");
  const load = process.execArgv.includes(STRICT_FLAG) ? strictLoader(overlayPath) : contentsLoader;
  plugin({
    name: "fallow-mutation-overlay",
    setup(build) {
      build.onLoad({ filter }, (args) => {
        const sourcePath = realPath(args.path);
        const entry = overlay.get(sourcePath);
        loaded.add(entry.source);
        return load(sourcePath, entry);
      });
    },
  });
  return loaded;
};
