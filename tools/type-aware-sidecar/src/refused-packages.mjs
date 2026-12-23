import path from "node:path";

import { ANY_TYPE_PACKAGE, moduleRequests, typesPackage } from "./module-requests.mjs";
import { isWithin, realOrResolved } from "./read-scope.mjs";

/**
 * A file outside the read scope that the checker asked for.
 *
 * `name` is the package that holds the file, and `holder` is the directory
 * with the `node_modules` of that package. Both are `null` for a file outside
 * a `node_modules` directory, such as the target of a linked package. `real`
 * is the resolved path. `explained` tells that an earlier revision of a
 * session found the request for the file.
 *
 * @typedef {{ file: string, real: string, name: string | null, holder: string | null, explained: boolean }} RefusedFile
 */

/** The TypeScript code for a module or its types that the checker cannot find. */
const UNRESOLVED_MODULE_CODE = 2307;

const isNamed = (request, name) =>
  request.name === name ||
  typesPackage(request.name) === name ||
  (request.name === ANY_TYPE_PACKAGE && name.startsWith("@types/"));

/** The resolved path of a request target, also when the target has no extension. */
const resolvedPath = (target) => {
  const parent = realOrResolved(path.dirname(target));
  return realOrResolved(path.join(parent, path.basename(target)));
};

const isBelowTarget = (target, file) => isWithin(target, file) || file.startsWith(`${target}.`);

/** True when `request` can load the refused files `group` of one package. */
const canLoad = (request, group) => {
  const [{ name, holder }] = group;
  if (request.path !== undefined) {
    const target = resolvedPath(request.path);
    return group.some(
      ({ file, real }) => isBelowTarget(request.path, file) || isBelowTarget(target, real),
    );
  }
  if (holder !== null && !isWithin(holder, request.from)) return false;
  return request.name === undefined || (name !== null && isNamed(request, name));
};

/** The package of a refused file, or the path of the file from `root`. */
const refusedName = (root, { name, file }) =>
  name ?? path.relative(root, file).replaceAll(path.sep, "/");

/** The refused files of each package, or of each file without a package. */
const filesByPackage = (root, refusedFiles) => {
  const groups = new Map();
  for (const refused of refusedFiles) {
    const key = JSON.stringify([refusedName(root, refused), refused.holder]);
    groups.set(key, [...(groups.get(key) ?? []), refused]);
  }
  return [...groups.values()];
};

/** True when the configuration of `project` extends one of the files `group`. */
const extendsFile = (project, group) => {
  const messages = project.program.getConfigFileParsingDiagnostics().map(({ text }) => text);
  return group.some(({ file }) => messages.some((message) => message.includes(`'${file}'`)));
};

/**
 * The projects that need the refused files `group` of one package, and
 * whether a request of a program explains why the checker asked for them.
 */
const usersOf = (requestsByProject, group) => {
  const users = new Set();
  let explained = false;
  for (const [project, requests] of requestsByProject) {
    const matches = requests.filter((request) => canLoad(request, group));
    const isUser =
      matches.some((request) => request.isOpen(group[0].holder)) || extendsFile(project, group);
    explained ||= isUser || matches.some((request) => request.name !== undefined || request.path);
    if (isUser) users.add(project);
  }
  return { users, explained };
};

/**
 * The sorted names of the packages that each project needs and that the read
 * scope refused. A file without a package gives its path from `root`.
 *
 * A project needs a package when its program has a request for that package
 * without a result. The checker asks only for files that it needs, so a
 * package without a request counts for all projects. The exception is a
 * package that had a request in an earlier revision: a session does not ask
 * again for a file that it knows. `explain` gets each file with a request.
 *
 * @template Project
 * @param {string} root
 * @param {Project[]} projects
 * @param {RefusedFile[]} refusedFiles
 * @param {(files: string[]) => void} [explain]
 * @returns {Map<Project, string[]>}
 */
export const refusedPackagesByProject = (root, projects, refusedFiles, explain = () => {}) => {
  const names = new Map(projects.map((project) => [project, new Set()]));
  if (refusedFiles.length > 0) {
    const requests = new Map(projects.map((project) => [project, moduleRequests(project)]));
    for (const group of filesByPackage(root, refusedFiles)) {
      const { users, explained } = usersOf(requests, group);
      const isKnown = explained || group.some((refused) => refused.explained);
      if (isKnown) explain(group.map(({ file }) => file));
      for (const project of isKnown ? users : projects) {
        names.get(project).add(refusedName(root, group[0]));
      }
    }
  }
  return new Map([...names].map(([project, set]) => [project, [...set].toSorted()]));
};

/**
 * One diagnostic for each package that a project needs and the read scope
 * refused. Without these types, the evidence of the project is not complete
 * (https://github.com/fallow-rs/fallow/issues/7363).
 *
 * @param {string[]} packages
 */
export const refusedPackageDiagnostics = (packages) =>
  packages.map((name) => ({
    code: UNRESOLVED_MODULE_CODE,
    text: `Fallow does not read the types of package '${name}', because its files are outside the project. Install the package inside the project.`,
  }));

/**
 * The warning for a configuration without projects that extends a refused
 * package, or no warning when the scope refused no file.
 *
 * @param {string} root
 * @param {RefusedFile[]} refusedFiles
 * @returns {string[]}
 */
export const refusedConfigWarnings = (root, refusedFiles) => {
  if (refusedFiles.length === 0) return [];
  const names = [...new Set(refusedFiles.map((refused) => refusedName(root, refused)))].toSorted();
  return [
    `The TypeScript configuration uses files outside the project that Fallow does not read. Install these packages inside the project: ${names.join(", ")}.`,
  ];
};
