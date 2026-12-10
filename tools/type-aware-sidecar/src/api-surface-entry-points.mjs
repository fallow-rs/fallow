// The owner projects and the status of each entry point of an `api-surface`
// query.
//
// A project loads each file that it imports, also a file of another package.
// So the owner projects of an entry point are the selected projects that name
// the file in their root files (`files` and `include` of the tsconfig). When
// no selected project names the file, the owner projects are the selected
// projects that load it. A consumer project with diagnostics thus does not
// change the status of a library entry point.

import { canonicalFileIdentity } from "./file-identity.mjs";
import { projectSourceFiles, relativePath, sourceFileIdentity } from "./semantic-identity.mjs";

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

// A session snapshot can give a project a new Program, so the caches use
// the Program as key.
const loadedFilesByProgram = new WeakMap();
const rootFilesByProgram = new WeakMap();

const cachedIdentities = (cache, project, files) => {
  const cached = cache.get(project.program);
  if (cached) return cached;
  const identities = new Set(files());
  cache.set(project.program, identities);
  return identities;
};

const loadedFiles = (project) =>
  cachedIdentities(loadedFilesByProgram, project, () =>
    projectSourceFiles(project).map(sourceFileIdentity),
  );

const rootFiles = (project) =>
  cachedIdentities(rootFilesByProgram, project, () =>
    (project.rootFiles ?? []).map(canonicalFileIdentity),
  );

const ownerStates = (identity, states) => {
  const loaders = states.filter((state) => loadedFiles(state.project).has(identity));
  const named = loaders.filter((state) => rootFiles(state.project).has(identity));
  return (named.length > 0 ? named : loaders).toSorted((left, right) =>
    compareText(left.config, right.config),
  );
};

const requestedIdentities = (query) =>
  query.entryPoints.map((entryPoint) => canonicalFileIdentity(entryPoint.absolutePath));

const discoveredIdentities = (root, states, discoverEntryPoints) => {
  const identities = new Set();
  states.forEach((state) =>
    discoverEntryPoints(root, state.project, []).forEach((sourceFile) =>
      identities.add(sourceFileIdentity(sourceFile)),
    ),
  );
  return [...identities].toSorted((left, right) =>
    compareText(relativePath(root, left), relativePath(root, right)),
  );
};

/**
 * The entry points of an `api-surface` query with their owner projects, in
 * request order. A query without entry points gets the entry points that
 * discovery finds in the selected projects, sorted by path.
 */
export const apiSurfaceEntryPoints = (root, query, states, discoverEntryPoints) => {
  const identities =
    query.entryPoints.length > 0
      ? requestedIdentities(query)
      : discoveredIdentities(root, states, discoverEntryPoints);
  const entryPoints = identities.map((identity) => ({
    identity,
    path: relativePath(root, identity),
    owners: ownerStates(identity, states),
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

/** The indexes of the entry points that `project` owns and that load `identity`. */
export const ownedEntryPointIndexes = (ownership, project, identity) =>
  (ownership.indexesByIdentity.get(identity) ?? []).filter((index) =>
    ownership.entryPoints[index].owners.some((state) => state.project === project),
  );

const projectReason = (state) => state.reason_code ?? "blocking-diagnostics";

const entryPointStatus = (owners) => {
  if (owners.length === 0) return { status: "unavailable", reason_code: "unknown-entry-point" };
  const waiting = owners.find((state) => state.status !== "complete");
  if (!waiting) return { status: "complete", reason_code: null };
  const anyReady = owners.some((state) => state.status === "complete");
  return { status: anyReady ? "partial" : "unavailable", reason_code: projectReason(waiting) };
};

/**
 * The `data.entry_points` items. `entry_count` counts the entries that name
 * each entry point before the evidence limit.
 */
export const entryPointItems = (ownership, entries) =>
  ownership.entryPoints.map((entryPoint, index) => ({
    path: entryPoint.path,
    ...entryPointStatus(entryPoint.owners),
    projects: entryPoint.owners.map((state) => state.config),
    entry_count: entries.filter((entry) => entry.entry_point_indexes.includes(index)).length,
  }));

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
