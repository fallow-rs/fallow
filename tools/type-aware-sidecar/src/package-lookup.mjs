import path from "node:path";

import { isWithin } from "./read-scope.mjs";
import { readJsonQuiet, resolveRealOrLexical } from "./unresolved-requests.mjs";

const DEPENDENCY_FIELDS = [
  "dependencies",
  "devDependencies",
  "peerDependencies",
  "optionalDependencies",
];

/** The resolved path with the separators of the platform, as {@link isWithin} expects. */
export const realPath = (file) => path.normalize(resolveRealOrLexical(file));

const directoriesUpTo = (root, dir) => {
  const directories = [];
  for (let current = dir; isWithin(root, current); current = path.dirname(current)) {
    directories.push(current);
    if (current === path.dirname(current)) break;
  }
  return directories;
};

const typesPackageName = (name) =>
  `@types/${name.startsWith("@") ? name.slice(1).replace("/", "__") : name}`;

/** Whether `file` is part of the package at `dir`, and not of a package that it installs. */
export const isInPackage = (dir, file) =>
  isWithin(dir, file) && !path.relative(dir, file).split(path.sep).includes("node_modules");

/** Find the packages of the project at `root` that hold a file, from their manifests. */
export const createPackageLookup = (root) => {
  const realRoot = realPath(root);
  const manifests = new Map();
  const manifestOf = (dir) => {
    if (!manifests.has(dir)) {
      manifests.set(dir, readJsonQuiet(path.join(dir, "package.json"), realRoot));
    }
    return manifests.get(dir);
  };
  const manifestsAbove = (file) =>
    directoriesUpTo(realRoot, path.dirname(realPath(file)))
      .map((dir) => ({ dir, manifest: manifestOf(dir) }))
      .filter(({ manifest }) => manifest !== null && typeof manifest === "object");
  const packagesAbove = (file) =>
    manifestsAbove(file).filter(({ manifest }) => typeof manifest.name === "string");

  const dependencySpecifiers = (file, name) =>
    manifestsAbove(file).flatMap(({ manifest }) =>
      DEPENDENCY_FIELDS.flatMap((field) => [
        manifest[field]?.[name],
        manifest[field]?.[typesPackageName(name)],
      ]).filter((specifier) => typeof specifier === "string"),
    );
  const ownPackageDir = (file) => packagesAbove(file)[0]?.dir ?? realRoot;
  const nearestManifest = (file) => manifestsAbove(file)[0] ?? null;

  return {
    /** The packages that hold `file`, from the nearest one to the root. */
    holders: (file) => {
      const packages = packagesAbove(file);
      return {
        names: new Set(packages.map(({ manifest }) => manifest.name)),
        nearest: packages[0]?.dir ?? realRoot,
        manifest: packages[0]?.manifest ?? {},
        dirs: packages.map(({ dir }) => dir),
      };
    },
    dependencySpecifiers,
    nearestManifest,
    ownPackageDir,
  };
};
