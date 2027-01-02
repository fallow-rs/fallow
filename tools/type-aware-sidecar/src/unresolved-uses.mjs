// Uses that the checker cannot see, because a module request of a project does
// not resolve. Such a use gives the query of a declaration an input gap, and
// the edit blocker `unresolved-types`, so an automatic fix keeps the
// declaration.

import { isBuiltin } from "node:module";
import path from "node:path";

import { ast } from "./backend.mjs";
import { canonicalFileIdentity } from "./file-identity.mjs";
import { hasUntypedHeritage } from "./heritage-provenance.mjs";
import { isInPackage, realPath } from "./package-lookup.mjs";
import { resolvePackageImportsTargets } from "./package-targets.mjs";
import { ownerDeclaration, sourceFileIdentity } from "./semantic-identity.mjs";
import { isLiteralMemberName, isRenamingKey, patternOfKey } from "./shorthand-references.mjs";
import {
  findInstalledPackageDir,
  isRegularFile,
  packageNameFromSpecifier,
} from "./unresolved-requests.mjs";

const { isPropertyAccessExpression } = ast;

// A dependency with one of these specifiers can be a project package with
// another name. `workspace:*` and `workspace:^1.0.0` keep the name.
const RENAMED_LOCAL_DEPENDENCY = /^(?:link:|file:|portal:|workspace:(?:\.|@?[a-z]))/iu;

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

/** Answer which modules an unresolved request of the project at `root` can name. */
const createRequestReach = (root, packages) => {
  const { dependencySpecifiers, nearestManifest, ownPackageDir } = packages;
  const addBareTarget = (fileName, target, names, dirs) => {
    const name = packageNameFromSpecifier(target);
    if (name === null || isBuiltin(target)) return false;
    names.push(name);
    const installed = findInstalledPackageDir(path.dirname(fileName), root, name);
    if (installed) {
      dirs.push(realPath(installed));
      return false;
    }
    const specifiers = dependencySpecifiers(fileName, name);
    return specifiers.some((text) => RENAMED_LOCAL_DEPENDENCY.test(text));
  };
  return {
    /**
     * The modules that a request can name: `paths`, package `names` with their
     * installed directories `dirs`, or `any` module. A name that no manifest
     * declares can be an alias of a bundler, so it can name each module of the
     * package that holds the importing file.
     */
    reach: ({ fileName, specifier, cause, pathTargets }) => {
      if (cause === "virtual-module") return { paths: [] };
      if (isPathSpecifier(specifier)) {
        const target = path.resolve(path.dirname(realPath(fileName)), specifier);
        return { paths: canHideUse(cause, target) ? [target] : [] };
      }
      const paths = pathTargets.map(realPath);
      if (specifier.startsWith("#")) {
        const nearest = nearestManifest(fileName);
        const importsTargets = resolvePackageImportsTargets(nearest?.manifest?.imports, specifier);
        const names = [];
        const dirs = [];
        let any = false;
        for (const target of importsTargets) {
          if (isPathSpecifier(target)) {
            paths.push(realPath(path.resolve(nearest.dir, target)));
          } else if (!target.startsWith("#") && addBareTarget(fileName, target, names, dirs)) {
            any = true;
          }
        }
        if (paths.length === 0 && names.length === 0) paths.push(ownPackageDir(fileName));
        return { paths, names, dirs, any };
      }
      const name = packageNameFromSpecifier(specifier);
      if (name === null || isBuiltin(specifier)) return { paths };
      const installed = findInstalledPackageDir(path.dirname(fileName), root, name);
      if (installed) return { paths, names: [name], dirs: [realPath(installed)] };
      const specifiers = dependencySpecifiers(fileName, name);
      if (specifiers.length === 0 && paths.length === 0) paths.push(ownPackageDir(fileName));
      return {
        paths,
        names: [name],
        dirs: [],
        any: specifiers.some((text) => RENAMED_LOCAL_DEPENDENCY.test(text)),
      };
    },
  };
};

/**
 * The number of distinct unresolved requests of `states` that can name the
 * module of a file. The states include the projects that Fallow did not scan.
 * Projects that share a file can resolve its request to different `paths`, so
 * each project has its own reach, and the count joins them on the request.
 */
const createModuleGapCount = (root, states, packages) => {
  const requests = states.flatMap((state) => state._hiddenRequests ?? []);
  if (requests.length === 0) return () => 0;
  const { reach } = createRequestReach(root, packages);
  const reaches = requests.map((request) => ({
    ...reach(request),
    key: `${canonicalFileIdentity(request.fileName)}\0${request.specifier}`,
  }));
  const results = new Map();
  return (file) => {
    const { names, nearest, dirs } = packages.holders(file);
    if (!results.has(nearest)) {
      const matched = reaches.filter(
        ({ any, paths, names: targetNames, dirs: targetDirs }) =>
          any ||
          targetNames?.some((name) => names.has(name)) ||
          targetDirs?.some((dir) => dirs.some((holder) => isSameDirectory(holder, dir))) ||
          paths.some((target) => isInPackage(nearest, target)),
      );
      results.set(nearest, new Set(matched.map(({ key }) => key)).size);
    }
    return results.get(nearest);
  };
};

const presentGaps = (counts) =>
  counts.filter(([, count]) => count > 0).map(([kind, count]) => ({ kind, count }));

/**
 * Collect the unresolved requests of the project `states` for the input gaps
 * of the queries.
 */
export const createUnresolvedUses = (root, states, packages) => {
  const moduleGapCount = createModuleGapCount(root, states, packages);
  const projects = new Set(
    states.filter((state) => state._hiddenRequests?.length > 0).map((state) => state.project),
  );
  const memberReads = new Map();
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
        if (!classMemberEntriesByName.has(node.text)) return;
        if (!isUntypedMemberRead(node, readSymbols[index])) return;
        const reads = memberReads.get(node.text) ?? new Set();
        reads.add(`${sourceFileIdentity(node.getSourceFile())}\0${node.pos}`);
        memberReads.set(node.text, reads);
      });
    },
    /** The input gaps of a declaration that has no visible use. */
    inputGaps: ({ symbol }, { ownerContexts }) => {
      const requests = moduleGapCount(symbol.absolutePath);
      if (!["class_method", "class_property"].includes(symbol.declarationKind)) {
        return presentGaps([["unresolved-module-request", requests]]);
      }
      const untypedOwners = ownerContexts
        .filter(({ project }) => projects.has(project))
        .map(({ project, declaration }) => ({ project, owner: ownerDeclaration(declaration) }))
        .filter(({ project, owner }) => hasUntypedHeritage(project, owner))
        .map(({ owner }) => `${sourceFileIdentity(owner.getSourceFile())}\0${owner.pos}`);
      return presentGaps([
        ["unresolved-module-request", requests],
        ["untyped-member-read", memberReads.get(symbol.localName)?.size ?? 0],
        ["untyped-heritage", new Set(untypedOwners).size],
      ]);
    },
  };
};

// The key of a pattern reads a property of the source. A key without a rename
// also has the symbol of its own binding, so only a second symbol shows that
// the property is known.
export const isUntypedMemberRead = (node, symbols) => {
  if (patternOfKey(node)) {
    return symbols.length === 1 && (symbols[0] === undefined || !isRenamingKey(node));
  }
  const isMemberName =
    (isPropertyAccessExpression(node.parent) && node.parent.name === node) ||
    isLiteralMemberName(node);
  return isMemberName && symbols[0] === undefined;
};
