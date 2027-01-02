import { readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";

import { isGlobalStorePackageHolder } from "./read-scope.mjs";

/** The virtual store directories that pnpm and Bun write inside a project. */
const VIRTUAL_STORES = new Set([".pnpm", ".bun"]);

/**
 * True when `holder` is a `node_modules` directory that a package manager
 * writes for one package, such as `.pnpm/<package>/node_modules`. It holds only
 * that package and the links to its dependencies. A flat `node_modules`
 * directory holds unrelated packages, so it gives false.
 */
const isIsolatedPackageStoreHolder = (holder) =>
  path.basename(holder) === "node_modules" &&
  (VIRTUAL_STORES.has(path.basename(path.dirname(path.dirname(holder)))) ||
    isGlobalStorePackageHolder(holder));

const readManifest = (manifest) => {
  try {
    return JSON.parse(readFileSync(manifest, "utf8"));
  } catch {
    return {};
  }
};

/** The real manifests of the installed packages that `manifest` depends on. */
const dependencyManifests = (manifest) => {
  const { resolve } = createRequire(manifest);
  const { dependencies, optionalDependencies } = readManifest(manifest);
  return Object.keys({ ...dependencies, ...optionalDependencies }).flatMap((name) => {
    try {
      return [realpathSync(resolve(`${name}/package.json`))];
    } catch {
      // The package manager installs only the package of the current platform.
      return [];
    }
  });
};

/**
 * The directories of the compiler whose package manifest is `manifestPath`:
 *
 * - its package directory;
 * - the `node_modules` directory that holds the package, only when that
 *   directory belongs to the package alone in an isolated package store. A flat
 *   `node_modules` directory can be outside the project, for example in a
 *   global install, and its other packages are not part of the compiler;
 * - the real directory of each installed package that the compiler depends on,
 *   also through another package. The platform package holds the library files
 *   such as `lib.es5.d.ts`.
 *
 * A package manager can keep each package in its own directory of a shared
 * store, for example pnpm with `enableGlobalVirtualStore`. The platform
 * package is then not next to the compiler, so its directory comes from the
 * same package lookup that the compiler uses to find its executable
 * (https://github.com/fallow-rs/fallow/issues/7363).
 *
 * @param {string} manifestPath
 * @returns {string[]}
 */
export const compilerDirs = (manifestPath) => {
  const manifest = realpathSync(manifestPath);
  const packageDir = path.dirname(manifest);
  const holders = [path.dirname(packageDir), path.dirname(path.dirname(packageDir))].filter(
    isIsolatedPackageStoreHolder,
  );
  // A set gives its later entries to the loop, so the walk is transitive.
  const manifests = new Set([manifest]);
  for (const current of manifests) {
    for (const dependency of dependencyManifests(current)) manifests.add(dependency);
  }
  const [, ...dependencies] = manifests;
  return [packageDir, ...holders, ...dependencies.map((file) => path.dirname(file))];
};
