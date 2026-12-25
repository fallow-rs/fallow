// Uses that the checker cannot see, because a module request of a project does
// not resolve. Such a use gives a declaration the edit blocker
// `unresolved-types`, so an automatic fix keeps the declaration.

import { isBuiltin } from "node:module";
import path from "node:path";

import { ast } from "./backend.mjs";
import { hasUntypedHeritage } from "./heritage-provenance.mjs";
import { isWithin } from "./read-scope.mjs";
import { ownerDeclaration } from "./semantic-identity.mjs";
import { isLiteralMemberName, isRenamingKey, patternOfKey } from "./shorthand-references.mjs";
import {
  findInstalledPackageDir,
  isRegularFile,
  packageNameFromSpecifier,
  readJsonQuiet,
  resolveRealOrLexical,
} from "./unresolved-requests.mjs";

const { isPropertyAccessExpression } = ast;

const UNRESOLVED_TYPES = "unresolved-types";
const DEPENDENCY_FIELDS = [
  "dependencies",
  "devDependencies",
  "peerDependencies",
  "optionalDependencies",
];
// A dependency with one of these specifiers can be a project package with
// another name. `workspace:*` and `workspace:^1.0.0` keep the name.
const RENAMED_LOCAL_DEPENDENCY = /^(?:link:|file:|portal:|workspace:(?:\.|@?[a-z]))/iu;

/** The resolved path with the separators of the platform, as {@link isWithin} expects. */
const realPath = (file) => path.normalize(resolveRealOrLexical(file));

// `path.relative` ignores case on Windows, where one directory can have paths
// with a different case.
const isSameDirectory = (left, right) => path.relative(left, right) === "";

const JAVASCRIPT_FILE = /\.[cm]?jsx?$/u;
const JAVASCRIPT_SUFFIXES = [".js", ".jsx", ".mjs", ".cjs"].flatMap((extension) => [
  extension,
  `${path.sep}index${extension}`,
]);

const isJavaScriptModule = (target) =>
  JAVASCRIPT_FILE.test(target)
    ? isRegularFile(target)
    : JAVASCRIPT_SUFFIXES.some((suffix) => isRegularFile(`${target}${suffix}`));

/**
 * Whether a request for `target` can hide a use of a declaration. The target
 * can be missing build output, or JavaScript output without declaration files.
 * Another existing file, such as a style sheet or a script, holds no module
 * that Fallow can miss.
 */
const canHideUse = (cause, target) =>
  cause === "not-a-module" ? isJavaScriptModule(target) : cause !== "no-declarations";

const isPathSpecifier = (specifier) => specifier.startsWith(".") || path.isAbsolute(specifier);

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

/** Answer which module requests can name a declaration of the project at `root`. */
const createPackageLookup = (root) => {
  const realRoot = realPath(root);
  const manifests = new Map();
  const manifestOf = (dir) => {
    if (!manifests.has(dir)) manifests.set(dir, readJsonQuiet(path.join(dir, "package.json")));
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

  return {
    /** The packages that hold `file`, from the nearest one to the root. */
    holders: (file) => {
      const packages = packagesAbove(file);
      return {
        names: new Set(packages.map(({ manifest }) => manifest.name)),
        nearest: packages[0]?.dir ?? realRoot,
        dirs: packages.map(({ dir }) => dir),
      };
    },
    /**
     * The modules that a request can name: `paths`, a package `name` with its
     * installed directory `dir`, or `any` module. A name that no manifest
     * declares can be an alias of a bundler, so it can name each module of the
     * package that holds the importing file.
     */
    reach: ({ fileName, specifier, cause, pathTargets }) => {
      if (cause === "virtual-module") return { paths: [] };
      if (isPathSpecifier(specifier)) {
        const target = path.resolve(path.dirname(realPath(fileName)), specifier);
        return { paths: canHideUse(cause, target) ? [target] : [] };
      }
      if (specifier.startsWith("#")) {
        return { paths: [ownPackageDir(fileName)] };
      }
      const paths = pathTargets.map(realPath);
      const name = packageNameFromSpecifier(specifier);
      if (name === null || isBuiltin(specifier)) return { paths };
      const installed = findInstalledPackageDir(path.dirname(fileName), root, name);
      if (installed) return { paths, name, dir: realPath(installed) };
      const specifiers = dependencySpecifiers(fileName, name);
      if (specifiers.length === 0 && paths.length === 0) paths.push(ownPackageDir(fileName));
      return { paths, name, any: specifiers.some((text) => RENAMED_LOCAL_DEPENDENCY.test(text)) };
    },
  };
};

const isInPackage = (dir, file) =>
  isWithin(dir, file) && !path.relative(dir, file).split(path.sep).includes("node_modules");

/**
 * A test of whether an unresolved request of `states` can name the module of
 * a file. The states include the projects that Fallow did not scan.
 */
const createModuleGapTest = (root, states) => {
  const requests = states.flatMap((state) => state._hiddenRequests ?? []);
  if (requests.length === 0) return () => false;
  const lookup = createPackageLookup(root);
  const reaches = requests.map(lookup.reach);
  const results = new Map();
  return (file) => {
    const { names, nearest, dirs } = lookup.holders(file);
    if (!results.has(nearest)) {
      results.set(
        nearest,
        reaches.some(
          ({ any, paths, name, dir }) =>
            any ||
            names.has(name) ||
            (dir !== undefined && dirs.some((holder) => isSameDirectory(holder, dir))) ||
            paths.some((target) => isInPackage(nearest, target)),
        ),
      );
    }
    return results.get(nearest);
  };
};

/**
 * Collect the unresolved requests of the project `states` for the edit
 * blockers of the queries.
 */
export const createUnresolvedUses = (root, states) => {
  const canNameModule = createModuleGapTest(root, states);
  const projects = new Set(
    states.filter((state) => state._hiddenRequests?.length > 0).map((state) => state.project),
  );
  const memberNames = new Set();
  return {
    /** Whether {@link recordMemberReads} needs the names that `project` reads. */
    tracksMemberReads: (project, { classMemberEntriesByName }) =>
      projects.has(project) && classMemberEntriesByName.size > 0,
    /**
     * Record each candidate member name in `nodes` that reads a value without
     * a known type. `readSymbols` holds the symbols that each name reads.
     */
    recordMemberReads: (project, nodes, readSymbols, { classMemberEntriesByName }) => {
      if (!projects.has(project)) return;
      nodes.forEach((node, index) => {
        if (!classMemberEntriesByName.has(node.text) || memberNames.has(node.text)) return;
        if (isUntypedMemberRead(node, readSymbols[index])) memberNames.add(node.text);
      });
    },
    /** The edit blockers of a declaration that has no visible use. */
    editBlockers: ({ symbol }, { ownerContexts }) => {
      const isMember = ["class_method", "class_property"].includes(symbol.declarationKind);
      const isHidden =
        canNameModule(symbol.absolutePath) ||
        (isMember &&
          (memberNames.has(symbol.localName) ||
            ownerContexts.some(
              ({ project, declaration }) =>
                projects.has(project) && hasUntypedHeritage(project, ownerDeclaration(declaration)),
            )));
      return isHidden ? [UNRESOLVED_TYPES] : [];
    },
  };
};

// The key of a pattern reads a property of the source. A key without a rename
// also has the symbol of its own binding, so only a second symbol shows that
// the property is known.
const isUntypedMemberRead = (node, symbols) => {
  if (patternOfKey(node)) {
    return symbols.length === 1 && (symbols[0] === undefined || !isRenamingKey(node));
  }
  const isMemberName =
    (isPropertyAccessExpression(node.parent) && node.parent.name === node) ||
    isLiteralMemberName(node);
  return isMemberName && symbols[0] === undefined;
};
