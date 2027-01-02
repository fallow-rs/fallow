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
export const semanticOpenProjects = (root, projects, inspectBatch) => {
  if (projectsNamed(projects)) {
    const expanded = expandExplicitProjects(root, projects, inspectBatch);
    return { openProjects: expanded.projects, warnings: expanded.warnings };
  }
  return { openProjects: discoverConventionalProjects(root), warnings: [] };
};

/**
 * Open semantic projects for a snapshot. Auto mode opens the conventional
 * workspace projects in one update. Explicit mode opens candidate projects
 * level by level so TypeScript's effective config parsing decides whether each
 * config has root source files or is an empty solution config whose in-root
 * references should expand.
 */
export const openSemanticSnapshot = ({
  root,
  projects,
  newlyOpenedFiles,
  closeFiles,
  api,
  sessionState,
  allowDefaultFallback,
}) => {
  if (allowDefaultFallback) {
    const { openProjects, warnings } = semanticOpenProjects(root, projects);
    const openProjectSet = new Set(openProjects);
    const newlyOpenedProjects = sessionState
      ? openProjects.filter((project) => !sessionState.openProjects.has(project))
      : openProjects;
    const closeProjects = sessionState
      ? [...sessionState.openProjects].filter((project) => !openProjectSet.has(project))
      : [];
    const snapshot = api.updateSnapshot({
      openFiles: [...new Set(newlyOpenedFiles)],
      openProjects: newlyOpenedProjects,
      closeFiles,
      closeProjects,
      ...(sessionState?.fileChanges ? { fileChanges: sessionState.fileChanges } : {}),
    });
    return { snapshot, openProjects, openProjectSet, warnings };
  }

  const currentlyOpenProjects = new Set(sessionState ? sessionState.openProjects : []);
  let currentSnapshot;
  let filesUpdated = false;

  const updateExplicitSnapshot = (toOpen, toClose) => {
    const nextOpen = toOpen.filter((project) => !currentlyOpenProjects.has(project));
    const nextClose = toClose.filter((project) => currentlyOpenProjects.has(project));
    if (currentSnapshot && nextOpen.length === 0 && nextClose.length === 0 && filesUpdated) {
      return currentSnapshot;
    }
    const nextSnapshot = api.updateSnapshot({
      openFiles: filesUpdated ? [] : [...new Set(newlyOpenedFiles)],
      openProjects: nextOpen,
      closeFiles: filesUpdated ? [] : closeFiles,
      closeProjects: nextClose,
      ...(!filesUpdated && sessionState?.fileChanges
        ? { fileChanges: sessionState.fileChanges }
        : {}),
    });
    if (currentSnapshot) currentSnapshot.dispose();
    currentSnapshot = nextSnapshot;
    filesUpdated = true;
    for (const project of nextOpen) currentlyOpenProjects.add(project);
    for (const project of nextClose) currentlyOpenProjects.delete(project);
    return currentSnapshot;
  };

  const inspectBatch = (configPaths) => {
    const snapshot = updateExplicitSnapshot(configPaths, []);
    const hasFiles = new Map();
    for (const configPath of configPaths) {
      const project = snapshot.getProject(configPath);
      hasFiles.set(configPath, (project?.program.getSourceFileNames().length ?? 0) > 0);
    }
    return hasFiles;
  };

  try {
    const { openProjects, warnings } = semanticOpenProjects(root, projects, inspectBatch);
    const openProjectSet = new Set(openProjects);
    const closeProjects = [...currentlyOpenProjects].filter(
      (project) => !openProjectSet.has(project),
    );
    const snapshot = updateExplicitSnapshot(openProjects, closeProjects);
    return { snapshot, openProjects, openProjectSet, warnings };
  } catch (error) {
    currentSnapshot?.dispose();
    throw error;
  }
};

/** The projects of the graph queries: the explicit ones, else each project with files. */
export const graphProjects = (snapshot, explicitProjects) =>
  (explicitProjects.length > 0 ? explicitProjects : snapshot.getProjects()).filter(
    (project) => project.program.getSourceFileNames().length > 0,
  );
