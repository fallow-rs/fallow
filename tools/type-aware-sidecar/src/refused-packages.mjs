import path from "node:path";

import { projectCompilerOptions } from "./backend.mjs";
import { isWithin } from "./read-scope.mjs";

/**
 * A file outside the read scope that the checker asked for.
 *
 * `name` is the package that holds the file, and `holder` is the directory
 * with the `node_modules` of that package. Both are `null` for a file outside
 * a `node_modules` directory, such as the target of a linked package. A
 * `carried` file is from an earlier revision of a session.
 *
 * @typedef {{ file: string, name: string | null, holder: string | null, carried: boolean }} RefusedFile
 */

const MAX_NAMED_PACKAGES = 5;

const TYPES_SCOPE = "@types/";

/** An import through the `imports` field of a manifest, such as `#db`. */
const SUBPATH_IMPORT = /\b(?:from|import|require)\s*\(?\s*["'`]#/u;

const canNamePackage = (text, name) =>
  SUBPATH_IMPORT.test(text) ||
  ['"', "'", "`"].some(
    (quote) => text.includes(`${quote}${name}${quote}`) || text.includes(`${quote}${name}/`),
  );

/** True when the JSON text of the compiler options has a path in the package. */
const hasPackagePath = (options, name) =>
  ["/", '"'].some((end) => options.includes(`node_modules/${name}${end}`));

/**
 * True when `project` can still use the package of a carried file: its
 * compiler options name the package, or a program file below the holder does.
 * The compiler can include a `@types` package without a specifier.
 */
const canUsePackage = (project, { name, holder }) => {
  // The options also hold absolute paths, and the project path can contain the name.
  const options = JSON.stringify(projectCompilerOptions(project));
  if (canNamePackage(options, name) || hasPackagePath(options, name)) return true;
  const files = project.program.getSourceFileNames().filter((file) => isWithin(holder, file));
  return (
    files.some(() => name.startsWith(TYPES_SCOPE)) ||
    files.some((file) => canNamePackage(project.program.getSourceFile(file)?.text ?? "", name))
  );
};

/**
 * True when a refused file counts for the current programs. The checker asks
 * only for files that it needs, so a file that is not carried counts. A
 * session does not ask again for a file that it knows, so the text of the
 * current programs decides for a carried file. When no program file is below
 * the holder, the text cannot decide, and the file counts.
 */
const isCurrent = (root, projects, refused) =>
  !refused.carried ||
  refused.holder === null ||
  !(isWithin(root, refused.holder) || isWithin(refused.holder, root)) ||
  projects.some((project) => canUsePackage(project, refused));

/**
 * The sorted names of the packages whose types `projects` need and the read
 * scope refused. A file without a package gives its path from `root`.
 *
 * @param {string} root
 * @param {any[]} projects
 * @param {RefusedFile[]} refusedFiles
 * @returns {string[]}
 */
export const refusedPackageNames = (root, projects, refusedFiles) => {
  const current = refusedFiles.filter((refused) => isCurrent(root, projects, refused));
  const names = current.map(
    ({ name, file }) => name ?? path.relative(root, file).replaceAll(path.sep, "/"),
  );
  return [...new Set(names)].toSorted();
};

/**
 * The warning for packages whose files the read scope refused, or no warning
 * for an empty list. The names come last, because the protocol cuts the end
 * of a long warning.
 *
 * @param {string[]} packages
 * @returns {string[]}
 */
export const refusedPackageWarnings = (packages) => {
  if (packages.length === 0) return [];
  const named = packages.slice(0, MAX_NAMED_PACKAGES).join(", ");
  const rest = packages.length - MAX_NAMED_PACKAGES;
  const count = packages.length === 1 ? "1 package" : `${packages.length} packages`;
  return [
    `The type checker did not read the types of ${count} outside the project, for example in a global package store. Results that depend on these types can be incomplete, also with the status complete. To include them, install the packages inside the project. Fallow reads a pnpm or Bun global store only through a dependency link in the node_modules directory of the project. Packages: ${named}${rest > 0 ? `, and ${rest} more` : ""}.`,
  ];
};
