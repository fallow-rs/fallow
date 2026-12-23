import { existsSync } from "node:fs";
import path from "node:path";

import { projectCompilerOptions, projectConfigFileName } from "./backend.mjs";

/**
 * A request of a program for a module or for a type package.
 *
 * `name` is a package name, and `path` is an absolute path without a TypeScript
 * or JavaScript extension. A request without both is a subpath import such as
 * `#db`, which can load each package. `from` is the directory of the request.
 * `isOpen` tells whether the program lacks the result of the request, when
 * `holder` is the directory that has the `node_modules` of the package.
 *
 * @typedef {{ name?: string, path?: string, from: string, isOpen: (holder: string | null) => boolean }} ModuleRequest
 */

const MODULE_EXTENSION = /(?:\.d)?\.[cm]?[jt]sx?$/u;
const JSX_FILE = /\.(?:[jt]sx|js)$/u;
const JSX_IMPORT_SOURCE = /@jsxImportSource\s+(\S+)/u;
/** The values `react-jsx` and `react-jsxdev` of the option `jsx`. */
const AUTOMATIC_JSX = new Set([4, 5]);

/** The entry of the option `types` for each type package. */
export const ANY_TYPE_PACKAGE = "*";

const always = () => true;
const never = () => false;

const packageName = (specifier) => /^(?:@[^/]+\/)?[^/]+/u.exec(specifier)?.[0] ?? specifier;

/** The package that declares the types of `name`: `@types/a__b` for `@a/b`. */
export const typesPackage = (name) => `@types/${name.replace(/^@([^/]+)\//u, "$1__")}`;

const isPathSpecifier = (specifier) => /^\.{0,2}\//u.test(specifier) || path.isAbsolute(specifier);

const pathWithoutExtension = (from, target) =>
  path.resolve(from, target).replace(MODULE_EXTENSION, "");

/** The text that `*` stands for in `key`, or `null` when `key` does not match. */
const patternMatch = (key, specifier) => {
  const [prefix, suffix] = key.split("*");
  if (suffix === undefined) return key === specifier ? "" : null;
  const matches =
    specifier.length >= prefix.length + suffix.length &&
    specifier.startsWith(prefix) &&
    specifier.endsWith(suffix);
  return matches ? specifier.slice(prefix.length, specifier.length - suffix.length) : null;
};

/** The packages and paths that the compiler can try for `specifier`. */
const specifierTargets = (options, configDir, from, specifier) => {
  if (isPathSpecifier(specifier)) return [{ path: pathWithoutExtension(from, specifier) }];
  const mapped = Object.entries(options.paths ?? {}).flatMap(([key, targets]) => {
    const match = patternMatch(key, specifier);
    if (match === null) return [];
    return targets.map((target) => ({
      path: pathWithoutExtension(options.pathsBasePath ?? configDir, target.replace("*", match)),
    }));
  });
  return [...mapped, specifier.startsWith("#") ? {} : { name: packageName(specifier) }];
};

/** The nearest directory at or above `dir` that has the package `name`. */
const nearestHolder = (dir, name) => {
  if (existsSync(path.join(dir, "node_modules", name))) return dir;
  const parent = path.dirname(dir);
  return parent === dir ? null : nearestHolder(parent, name);
};

/**
 * Requests for the types of the package `name` that have no import in a file,
 * so the checker has no symbol for them. The nearest package answers.
 */
const typePackageRequests = (from, name) =>
  [name, typesPackage(name)].map((candidate) => ({
    name: candidate,
    from,
    isOpen: (holder) => holder === nearestHolder(from, candidate),
  }));

const optionRequests = (options, from) =>
  (options.types ?? []).flatMap((type) => [
    ...(type === ANY_TYPE_PACKAGE
      ? [{ name: ANY_TYPE_PACKAGE, from, isOpen: always }]
      : typePackageRequests(from, packageName(type))),
    ...(options.typeRoots ?? []).map((typeRoot) => ({
      path: path.resolve(typeRoot, type === ANY_TYPE_PACKAGE ? "." : type),
      from,
      isOpen: always,
    })),
  ]);

/**
 * Requests for the modules that the compiler imports into each module without
 * an import in the source: the JSX runtime and the emit helpers. No file uses
 * the types of the helpers, and only a JSX file uses the types of the runtime.
 */
const implicitRequests = (options, file, from, text) => {
  const pragma = JSX_IMPORT_SOURCE.exec(text)?.[1];
  const isAutomatic = AUTOMATIC_JSX.has(options.jsx) || options.jsxImportSource;
  const source = pragma ?? (isAutomatic ? options.jsxImportSource || "react" : null);
  const runtime = source === null ? [] : typePackageRequests(from, packageName(source));
  return [
    ...(JSX_FILE.test(file) ? runtime : runtime.map((request) => ({ ...request, isOpen: never }))),
    ...(options.importHelpers ? [{ name: "tslib", from, isOpen: never }] : []),
  ];
};

const importRequests = (project, options, configDir, from, node) => {
  const isOpen = () => project.checker.getSymbolAtLocation(node) === undefined;
  return specifierTargets(options, configDir, from, node.text).map((target) => ({
    ...target,
    from,
    isOpen,
  }));
};

const fileRequests = (project, options, configDir, file) => {
  const source = project.program.getSourceFile(file);
  if (!source) return [];
  const from = path.dirname(file);
  const typePackages = [
    ...(source.moduleAugmentations ?? []).map(({ text }) => text),
    ...(source.typeReferenceDirectives ?? []).map(({ fileName }) => fileName),
  ].filter((name) => !isPathSpecifier(name));
  return [
    ...(source.imports ?? []).flatMap((node) =>
      importRequests(project, options, configDir, from, node),
    ),
    ...typePackages.flatMap((name) => typePackageRequests(from, packageName(name))),
    ...(source.isDeclarationFile ? [] : implicitRequests(options, file, from, source.text)),
  ];
};

/**
 * Each request of the program of `project`, from its compiler options and its
 * files.
 *
 * @returns {ModuleRequest[]}
 */
export const moduleRequests = (project) => {
  const options = projectCompilerOptions(project);
  const configDir = path.dirname(projectConfigFileName(project));
  return [
    ...optionRequests(options, configDir),
    ...project.program
      .getSourceFileNames()
      .flatMap((file) => fileRequests(project, options, configDir, file)),
  ];
};
