// Project ownership for a file across selected TypeScript projects.
//
// A project loads each file that it imports, including files of another
// workspace package. The owner projects of a file are therefore:
// 1. Selected projects that name the file in their root files (`files` / `include`).
// 2. Otherwise, selected projects that load the file as a project source file.
// 3. Otherwise, selected projects whose program loads the file in another way.

import { isInferredProject, projectRootFiles } from "./backend.mjs";
import { canonicalFileIdentity } from "./file-identity.mjs";
import { projectSourceFiles, sourceFileIdentity } from "./semantic-identity.mjs";

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

// A session snapshot can give a project a new Program, so the caches use
// the Program as key.
const sourcesByProgram = new WeakMap();
const rootFilesByProgram = new WeakMap();
const programIdentitiesByProgram = new WeakMap();

const cached = (cache, project, compute) => {
  const value = cache.get(project.program) ?? compute();
  cache.set(project.program, value);
  return value;
};

/** The project source files of `project` by canonical file identity. */
export const loadedSources = (project) =>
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
// depend on the loaded source files. An inferred project has no tsconfig
// `files` or `include`, so it only owns files that it actually loads.
const rootFiles = (project) =>
  cached(rootFilesByProgram, project, () =>
    isInferredProject(project)
      ? new Set()
      : new Set(projectRootFiles(project).map(canonicalFileIdentity)),
  );

const programIdentities = (project) =>
  cached(
    programIdentitiesByProgram,
    project,
    () => new Set(project.program.getSourceFileNames().map(canonicalFileIdentity)),
  );

// A program also loads a declaration or external file that a source file
// imports. The project source files leave it out, so the program answers for it.
const programLoads = (project, fileName, identity) => {
  try {
    if (project.program.getSourceFile(fileName)) return true;
  } catch {
    return false;
  }
  return identity !== undefined && programIdentities(project).has(identity);
};

/**
 * The owner project states of a file, ordered by config path.
 * Uses 3-tier precedence: root files, then loaded project sources, then any
 * program-loaded file.
 */
export const ownerStates = ({ identity, fileName }, states) => {
  const tiers = [
    (state) => rootFiles(state.project).has(identity),
    (state) => loadedSources(state.project).has(identity),
    (state) => programLoads(state.project, fileName, identity),
  ];
  for (const inTier of tiers) {
    const owners = states.filter(inTier);
    if (owners.length > 0) {
      return owners.toSorted((left, right) => compareText(left.config, right.config));
    }
  }
  return [];
};

/**
 * Every selected project state that names or loads a file, regardless of
 * ownership tier, ordered by config path.
 */
export const loadingStates = ({ identity, fileName }, states) =>
  states
    .filter(
      (state) =>
        rootFiles(state.project).has(identity) ||
        loadedSources(state.project).has(identity) ||
        programLoads(state.project, fileName, identity),
    )
    .toSorted((left, right) => compareText(left.config, right.config));
