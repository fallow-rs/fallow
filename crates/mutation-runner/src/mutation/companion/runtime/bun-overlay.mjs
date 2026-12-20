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
import { basename, dirname, extname, isAbsolute, join, parse, relative, sep } from "node:path";

import { plugin, Transpiler } from "bun";

import { escapeRegExp, realPath } from "./child.mjs";

const LOADERS = { ".tsx": "tsx", ".jsx": "jsx", ".js": "js", ".mjs": "js", ".cjs": "js" };

/** The extensions that set the format of a file without module syntax. */
const COMMONJS_EXTENSIONS = new Set([".cjs", ".cts"]);
const MODULE_EXTENSIONS = new Set([".mjs", ".mts"]);

/** An import or export statement in source text, before the transpiler. */
const MODULE_STATEMENT = /^\s*(?:import\b(?!\s*\()|export\b)/mu;

/**
 * A use of `module` or `exports` in source text, before the transpiler, as in
 * `module.exports =`, `exports.name =`, `Object.defineProperty(exports, ...)`
 * and TypeScript `export =`. Most ES module files have none of these.
 */
const COMMONJS_USE = /\bmodule\s*[.[]|\bexports\s*[.[=,)]|\bexport\s*=/u;

/** An import or export statement, or `import.meta`, in transpiled code. */
const MODULE_SYNTAX = /^(?:import\b(?!\s*\()|export\b)|\bimport\.meta\b/mu;

/** A use of the CommonJS `module` or `exports` binding in transpiled code. */
const COMMONJS_SYNTAX = /(?<![\w$.])(?:module|exports)\b/u;

/** A string or template literal, so that its text is not read as code. */
const STRING_LITERAL = /"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`/gu;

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
 * Each folder from the file system root to each overlay source file becomes a
 * real folder in the mirror before the first `require`. Each other entry of
 * such a folder is a symbolic link to the original entry. Above the project
 * root, only the entries that the module resolution reads get a link. Bun
 * follows the links to the real paths. Relative, parent, and package imports
 * of the copy then resolve to the same modules as the original file. Building
 * the folder tree up front prevents Bun from caching a symlinked subfolder
 * that a later overlay load replaces with a real folder (issue #6923). The
 * copy has a unique name, so the link of the original file stays in the
 * folder.
 */
const createMirror = (overlayPath, overlay) => {
  const mirror = mkdtempSync(join(dirname(overlayPath), "strict-"));
  const volumes = new Map();
  const dirs = new Map();
  const filledInside = new Set();
  const isInside = (root, path) => {
    const rel = relative(root, path);
    return rel !== ".." && !rel.startsWith(`..${sep}`) && !isAbsolute(rel);
  };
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
  const projectRootOf = (sourcePath, entry) => {
    // `entry.source` is the path of the file below the project root. Derive the
    // root from `entry.path` first so a symlinked file does not shrink it.
    const below = entry.source.split("/").join(sep);
    const original = entry.path ?? sourcePath;
    if (original.endsWith(`${sep}${below}`)) {
      const root = realPath(original.slice(0, original.length - below.length));
      if (isInside(root, sourcePath)) return root;
    }
    return sourcePath.endsWith(`${sep}${below}`)
      ? sourcePath.slice(0, sourcePath.length - below.length)
      : parse(sourcePath).root;
  };
  const realDir = (from, projectRoot) => {
    const { root } = parse(from);
    let dir = volumeDir(root);
    let current = root;
    for (const part of relative(root, from).split(sep).filter(Boolean)) {
      dir = join(dir, part);
      current = join(current, part);
      const insideRoot = isInside(projectRoot, current);
      const stat = lstatSync(dir, { throwIfNoEntry: false });
      if (stat === undefined || stat.isSymbolicLink()) {
        // An entry above the project root has no link, and an entry of the
        // chain is a link to the original folder until this step.
        if (stat !== undefined) unlinkSync(dir);
        mkdirSync(dir);
        fillMirrorDir(dir, current, insideRoot);
        if (insideRoot) filledInside.add(dir);
      } else if (insideRoot && !filledInside.has(dir)) {
        // A later entry with a broader root can promote this folder inside it.
        fillMirrorDir(dir, current, true);
        filledInside.add(dir);
      }
    }
    return dir;
  };
  for (const [sourcePath, entry] of overlay) {
    const from = dirname(sourcePath);
    dirs.set(from, realDir(from, projectRootOf(sourcePath, entry)));
  }
  return (sourcePath, entry) => {
    const from = dirname(sourcePath);
    const dir = dirs.get(from) ?? realDir(from, projectRootOf(sourcePath, entry));
    const copy = join(dir, `.fallow-mutation.${basename(sourcePath)}`);
    // A project file with this name has a link here. The copy replaces the
    // link and never writes through it.
    rmSync(copy, { force: true });
    copyFileSync(entry.target, copy, constants.COPYFILE_EXCL);
    return copy;
  };
};

/** True when `value` is the namespace object of an ES module. */
const isModuleNamespace = (value) => Object.prototype.toString.call(value) === "[object Module]";

/** Gives the `type` field of the nearest `package.json` at or above `dir`. */
const packageType = (dir) => {
  for (let current = dir; ; current = dirname(current)) {
    const manifest = join(current, "package.json");
    if (existsSync(manifest)) {
      try {
        return JSON.parse(readFileSync(manifest, "utf8")).type;
      } catch {
        return undefined;
      }
    }
    if (dirname(current) === current) return undefined;
  }
};

/**
 * True when Bun loads the file at `sourcePath` with the source `text` as
 * CommonJS. Bun uses these rules, in this order:
 *
 * 1. A file with an import or export statement, or `import.meta`, is an ES
 *    module.
 * 2. A file that uses `module` or `exports` is CommonJS. TypeScript
 *    `export =` transpiles to `module.exports`.
 * 3. A `.cjs` or `.cts` file is CommonJS, and an `.mjs` or `.mts` file is an
 *    ES module.
 * 4. The `type` field `commonjs` of the nearest `package.json` makes the file
 *    CommonJS.
 *
 * An ES module file with no use of `module` or `exports` skips the
 * transpiler.
 */
const isCommonJs = (sourcePath, text) => {
  if (!COMMONJS_USE.test(text) && MODULE_STATEMENT.test(text)) return false;
  const extension = extname(sourcePath);
  const code = new Transpiler({ loader: LOADERS[extension] ?? "ts" })
    .transformSync(text)
    .replace(STRING_LITERAL, '""');
  if (MODULE_SYNTAX.test(code)) return false;
  if (COMMONJS_SYNTAX.test(code) || COMMONJS_EXTENSIONS.has(extension)) return true;
  return !MODULE_EXTENSIONS.has(extension) && packageType(dirname(sourcePath)) === "commonjs";
};

/**
 * Gives the CommonJS `module.exports` value as the exports of an object
 * module, as Bun gives them to an ES import:
 *
 * - each own property is a named export, also a property that is not
 *   enumerable;
 * - the default export is `module.exports`, or its `default` property when
 *   `__esModule` is set;
 * - the `module.exports` export is the value that `require` gives.
 *
 * The object module reads each property when the file loads. A property with
 * a getter that throws gives no export.
 */
const commonJsExports = (value) => {
  const named = {};
  if (value !== null && (typeof value === "object" || typeof value === "function")) {
    for (const name of Object.getOwnPropertyNames(value)) {
      try {
        named[name] = value[name];
      } catch {
        // The getter throws. An import of this name fails at link time.
      }
    }
  }
  named.default = value?.__esModule ? value.default : value;
  named["module.exports"] = value;
  return named;
};

/**
 * Gives a function that gives the `onLoad` result of an overlay entry as an
 * object module. The function loads a copy of the instrumented file with
 * `require` and gives its exports. The overlay uses it for these files:
 *
 * - each file under `--disallow-code-generation-from-strings=strict`, because
 *   Bun then refuses each module whose source comes from the `contents` of an
 *   `onLoad` hook (issue #6294);
 * - each CommonJS file, because Bun loads the `contents` of an `onLoad` hook
 *   as an ES module (issue #6301).
 *
 * The function removes the copy from `require.cache`. When a test deletes the
 * source file from `require.cache`, the next `require` loads the file again.
 *
 * An object module has these limits:
 *
 * - An importer does not see a later change of an exported `let`.
 * - An import cycle back to the source file fails.
 * - `import.meta.path`, `__dirname` and `__filename` of the file are paths of
 *   the copy.
 * - A namespace import of a CommonJS file also has a `module.exports` name.
 */
const objectLoader = (overlayPath, overlay) => {
  let copyOf;
  const served = new WeakSet();
  return (sourcePath, entry) => {
    copyOf ??= createMirror(overlayPath, overlay);
    const copy = copyOf(sourcePath, entry);
    // Bun asks for the file again for `require` after an ES import, and puts a
    // new entry in `require.cache` before a `require` after a delete. Only a
    // new entry loads the copy again.
    const current = require.cache[sourcePath];
    if (current !== undefined && !served.has(current)) delete require.cache[copy];
    const exports = require(copy);
    if (current === undefined) require.cache[sourcePath] = require.cache[copy];
    served.add(require.cache[sourcePath]);
    return {
      exports: isModuleNamespace(exports) ? exports : commonJsExports(exports),
      loader: "object",
    };
  };
};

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
  const objectLoad = objectLoader(overlayPath, overlay);
  const load = process.execArgv.includes(STRICT_FLAG)
    ? objectLoad
    : (sourcePath, entry) => {
        const text = readFileSync(entry.target, "utf8");
        if (isCommonJs(sourcePath, text)) return objectLoad(sourcePath, entry);
        return { contents: text, loader: LOADERS[extname(sourcePath)] ?? "ts" };
      };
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
