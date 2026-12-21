import path from "node:path";

import { discoverConventionalProjects, expandExplicitProjects } from "./workspace-projects.mjs";

/** Source extensions accepted by the semantic backend, including declaration-file suffixes. */
export const MODULE_SOURCE_EXTENSIONS = [
  ".ts",
  ".tsx",
  ".mts",
  ".cts",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
];

/** Whether the backend can parse the query's source without a component transform. */
export const isSupportedSemanticQuery = (query) =>
  !query.symbol ||
  MODULE_SOURCE_EXTENSIONS.includes(path.extname(query.symbol.absolutePath).toLowerCase());

/** Component files must stay out of openFiles because the backend cannot infer their script kind. */
export const semanticOpenFiles = (queries) =>
  queries
    .filter((query) => query.symbol && isSupportedSemanticQuery(query))
    .map((query) => query.symbol.absolutePath);

/**
 * True when the request named projects. Such a request gets only the named
 * projects that are left, and no fallback to another project.
 */
export const projectsNamed = (projects) => projects.named ?? projects.length > 0;

/** Resolve explicit projects or the conventional root and workspace projects. */
export const semanticOpenProjects = (root, projects) => {
  if (projectsNamed(projects)) {
    const expanded = expandExplicitProjects(root, projects);
    return { openProjects: expanded.projects, warnings: expanded.warnings };
  }
  return { openProjects: discoverConventionalProjects(root), warnings: [] };
};

/** The projects of the graph queries: the explicit ones, else each project with files. */
export const graphProjects = (snapshot, explicitProjects) =>
  (explicitProjects.length > 0 ? explicitProjects : snapshot.getProjects()).filter(
    (project) => project.program.getSourceFileNames().length > 0,
  );
