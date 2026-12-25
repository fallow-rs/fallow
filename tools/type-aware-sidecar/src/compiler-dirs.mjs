import { readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";

/**
 * The directories of the compiler whose package manifest is `manifestPath`:
 *
 * - its package directory, and each `node_modules` directory that directly
 *   holds the package or its scope;
 * - the real directory of each installed platform package, which holds the
 *   library files such as `lib.es5.d.ts`.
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
    (dir) => path.basename(dir) === "node_modules",
  );
  const { resolve } = createRequire(manifest);
  const { optionalDependencies = {} } = JSON.parse(readFileSync(manifest, "utf8"));
  const platformDirs = Object.keys(optionalDependencies).flatMap((name) => {
    try {
      return [path.dirname(realpathSync(resolve(`${name}/package.json`)))];
    } catch {
      // The package manager installs only the package of the current platform.
      return [];
    }
  });
  return [packageDir, ...holders, ...platformDirs];
};
