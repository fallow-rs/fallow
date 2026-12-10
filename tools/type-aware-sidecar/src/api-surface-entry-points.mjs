// The owner projects and the status of each entry point of an `api-surface`
// query.
//
// A project loads each file that it imports, also a file of another package.
// So the owner projects of an entry point are the selected projects that name
// the file in their root files (`files` and `include` of the tsconfig). When
// no selected project names the file, the owner projects are the selected
// projects that load it. A consumer project with diagnostics thus does not
// change the status of a library entry point.

import path from "node:path";

import { projectRootFiles } from "./backend.mjs";
import { canonicalFileIdentity } from "./file-identity.mjs";
import { projectSourceFiles, relativePath, sourceFileIdentity } from "./semantic-identity.mjs";

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

// A session snapshot can give a project a new Program, so the caches use
// the Program as key.
const sourcesByProgram = new WeakMap();
const rootFilesByProgram = new WeakMap();

const cached = (cache, project, compute) => {
  const value = cache.get(project.program) ?? compute();
  cache.set(project.program, value);
  return value;
};

/** The project source files of `project` by file identity. */
const loadedSources = (project) =>
  cached(
    sourcesByProgram,
    project,
    () =>
      new Map(
        projectSourceFiles(project).map((sourceFile) => [
          sourceFileIdentity(sourceFile),
          sourceFile,
        ]),
      ),
  );

// A root file can be missing or a declaration file, so the check does not
// depend on the loaded source files.
const rootFiles = (project) =>
  cached(
    rootFilesByProgram,
    project,
    () => new Set(projectRootFiles(project).map(canonicalFileIdentity)),
  );

// A program also loads a declaration file that a source file imports. The
// project source files leave it out, so the program answers for it.
const programLoads = (project, fileName) => {
  try {
    return Boolean(project.program.getSourceFile(fileName));
  } catch {
    return false;
  }
};

// The owners are the projects that name the file in their root files, else
// the projects that load it as a source file, else the projects whose
// program loads it in another way.
const ownerStates = ({ identity, fileName }, states) => {
  const tiers = [
    (state) => rootFiles(state.project).has(identity),
    (state) => loadedSources(state.project).has(identity),
    (state) => programLoads(state.project, fileName),
  ];
  for (const inTier of tiers) {
    const owners = states.filter(inTier);
    if (owners.length > 0) {
      return owners.toSorted((left, right) => compareText(left.config, right.config));
    }
  }
  return [];
};

/** An owner that can make the entries of the entry point: ready, and it loads the file. */
const usableOwner = (identity, state) =>
  state.status === "complete" && loadedSources(state.project).has(identity);

const ownerReason = (state) =>
  state.status === "complete"
    ? "unknown-entry-point"
    : (state.reason_code ?? "blocking-diagnostics");

const slashRelative = (root, absolutePath) =>
  path.relative(path.resolve(root), absolutePath).split(path.sep).join("/");

// A requested entry point keeps the path of the request, so a reader can
// match each item with its request.
const requestedEntryPoints = (root, query) =>
  query.entryPoints.map((entryPoint) => ({
    identity: canonicalFileIdentity(entryPoint.absolutePath),
    fileName: entryPoint.absolutePath,
    path: slashRelative(root, entryPoint.absolutePath),
  }));

const discoveredEntryPoints = (root, states, discoverEntryPoints) => {
  const identities = new Set();
  states.forEach((state) =>
    discoverEntryPoints(root, state.project, []).forEach((sourceFile) =>
      identities.add(sourceFileIdentity(sourceFile)),
    ),
  );
  return [...identities]
    .map((identity) => ({ identity, fileName: identity, path: relativePath(root, identity) }))
    .toSorted((left, right) => compareText(left.path, right.path));
};

/**
 * The entry points of an `api-surface` query with their owner projects, in
 * request order. A query without entry points gets the entry points that
 * discovery finds in the selected projects, sorted by path.
 */
export const apiSurfaceEntryPoints = (root, query, states, discoverEntryPoints) => {
  const listed =
    query.entryPoints.length > 0
      ? requestedEntryPoints(root, query)
      : discoveredEntryPoints(root, states, discoverEntryPoints);
  const entryPoints = listed.map((entryPoint) => ({
    ...entryPoint,
    owners: ownerStates(entryPoint, states),
  }));
  const indexesByIdentity = new Map();
  entryPoints.forEach((entryPoint, index) =>
    indexesByIdentity.set(entryPoint.identity, [
      ...(indexesByIdentity.get(entryPoint.identity) ?? []),
      index,
    ]),
  );
  return { entryPoints, indexesByIdentity };
};

/** The source files of the entry points whose entries `project` makes. */
export const ownedEntrySources = (ownership, project) =>
  ownership.entryPoints
    .filter((entryPoint) =>
      entryPoint.owners.some(
        (state) => state.project === project && usableOwner(entryPoint.identity, state),
      ),
    )
    .map((entryPoint) => loadedSources(project).get(entryPoint.identity));

/** The indexes of the entry points that `project` owns and that load `identity`. */
export const ownedEntryPointIndexes = (ownership, project, identity) =>
  (ownership.indexesByIdentity.get(identity) ?? []).filter((index) =>
    ownership.entryPoints[index].owners.some((state) => state.project === project),
  );

const entryPointStatus = ({ identity, owners }) => {
  if (owners.length === 0) return { status: "unavailable", reason_code: "unknown-entry-point" };
  const waiting = owners.find((state) => !usableOwner(identity, state));
  if (!waiting) return { status: "complete", reason_code: null };
  const anyUsable = owners.some((state) => usableOwner(identity, state));
  return { status: anyUsable ? "partial" : "unavailable", reason_code: ownerReason(waiting) };
};

/**
 * The `data.entry_points` items. `entry_count` counts the entries that name
 * each entry point before the evidence limit.
 */
export const entryPointItems = (ownership, entries) => {
  const counts = Array.from({ length: ownership.entryPoints.length }, () => 0);
  entries.forEach((entry) =>
    entry.entry_point_indexes.forEach((index) => {
      counts[index] += 1;
    }),
  );
  return ownership.entryPoints.map((entryPoint, index) => ({
    path: entryPoint.path,
    ...entryPointStatus(entryPoint),
    projects: entryPoint.owners.map((state) => state.config),
    entry_count: counts[index],
  }));
};

/**
 * Join the entry point indexes of entries that differ only in their indexes.
 * Each entry keeps sorted indexes without duplicates.
 */
export const joinEntries = (entries) => {
  const joined = new Map();
  entries.forEach(({ entry_point_indexes: indexes, ...entry }) => {
    const key = JSON.stringify(entry);
    const current = joined.get(key);
    if (current) {
      indexes.forEach((index) => current.indexes.add(index));
    } else {
      joined.set(key, { entry, indexes: new Set(indexes) });
    }
  });
  return [...joined.values()].map(({ entry, indexes }) => ({
    ...entry,
    entry_point_indexes: [...indexes].toSorted((left, right) => left - right),
  }));
};
