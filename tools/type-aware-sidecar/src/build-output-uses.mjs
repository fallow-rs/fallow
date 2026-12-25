// Uses that the checker links to the build output of a workspace package. A
// project that imports a built package loads its declaration files. A use then
// names a declaration of the output, and the query names the source
// declaration, so the use stays invisible. Such a declaration gets the edit
// blocker `build-output-types`, so an automatic fix keeps it.

import path from "node:path";

import { projectCompilerOptions, projectConfigFileName, projectRootFiles } from "./backend.mjs";
import { canonicalFileIdentity } from "./file-identity.mjs";
import { isInPackage, realPath } from "./package-lookup.mjs";
import { loadedSources } from "./project-ownership.mjs";
import { isWithin } from "./read-scope.mjs";

const BUILD_OUTPUT_TYPES = "build-output-types";
const DECLARATION_FILE = /\.d\.(?:[^./\\]+\.)?[cm]?ts$/u;
const JAVASCRIPT_EXTENSION = /\.([cm]?)jsx?$/u;
const INSTALLED_PACKAGE = /^.*[\\/]node_modules[\\/]((?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/su;

const installedPackageName = (file) => INSTALLED_PACKAGE.exec(file)?.[1].replaceAll("\\", "/");

const groupByInstalled = (declarations) => {
  const groups = new Map();
  for (const file of declarations) {
    if (file.installed === undefined) continue;
    const group = groups.get(file.installed) ?? [];
    group.push(file);
    groups.set(file.installed, group);
  }
  return groups;
};

const stringLeaves = (value) => {
  if (typeof value === "string") return [value];
  if (value === null || typeof value !== "object") return [];
  return Object.values(value).flatMap(stringLeaves);
};

const escapePattern = (text) => text.replace(/[\\^$.*+?()[\]{}|]/gu, "\\$&");

/** A test for the declaration files that the manifest of the package at `dir` names. */
const manifestTargetTest = (dir, { types, typings, main, exports }) => {
  const patterns = [types, typings, main, ...stringLeaves(exports)]
    .filter((target) => typeof target === "string")
    .map((target) => path.normalize(target).replace(JAVASCRIPT_EXTENSION, ".d.$1ts"))
    .filter((target) => DECLARATION_FILE.test(target))
    .map((target) => new RegExp(`^${target.split("*").map(escapePattern).join(".+")}$`, "u"));
  return (file) => patterns.some((pattern) => pattern.test(path.relative(dir, file)));
};

const outputDirectories = (states) =>
  states.flatMap(({ project }) => {
    const { outDir, declarationDir } = projectCompilerOptions(project);
    const configDir = path.dirname(projectConfigFileName(project) ?? "");
    return [outDir, declarationDir]
      .filter((dir) => typeof dir === "string")
      .map((dir) => realPath(path.resolve(configDir, dir)));
  });

/** A test for `name` as a full identifier. A bundler can add a `$1` suffix. */
const identifierTest = (name) => {
  const pattern = new RegExp(`(?<![\\w$])${escapePattern(name)}(?!\\w)`, "u");
  return (text) => pattern.test(text);
};

/**
 * Collect the build output that the project `states` load, for the edit
 * blockers of the queries. The states include the projects that Fallow did not
 * scan.
 */
export const createBuildOutputUses = (root, states, packages) => {
  const outputs = outputDirectories(states);
  const realRoot = realPath(root);
  // Most programs load the same dependencies, so they share the file records.
  // The real path of a linked workspace package is in the package itself, so
  // `installed` names only a package that is in a `node_modules` of the project
  // or outside the project.
  const files = new Map();
  const declarationFile = (fileName) => {
    if (!files.has(fileName)) {
      const real = realPath(fileName);
      const local = isWithin(realRoot, real) ? real.slice(realRoot.length) : real;
      files.set(fileName, { fileName, real, installed: installedPackageName(local) });
    }
    return files.get(fileName);
  };
  const programs = new Map();
  const programOf = (project) => {
    if (!programs.has(project)) {
      const declarations = project.program
        .getSourceFileNames()
        .filter((fileName) => DECLARATION_FILE.test(fileName) && path.isAbsolute(fileName))
        .map(declarationFile);
      programs.set(project, {
        local: declarations.filter(({ installed }) => installed === undefined),
        installed: groupByInstalled(declarations),
        texts: new Map(),
      });
    }
    return programs.get(project);
  };
  const textOf = (project, { texts }, fileName) => {
    if (!texts.has(fileName)) {
      texts.set(fileName, project.program.getSourceFile(fileName)?.text ?? "");
    }
    return texts.get(fileName);
  };

  // The declaration files of the package of `source` that `project` loads, when
  // one of them is build output. An entry file leads to the other output files,
  // so a use can name a declaration of each of them.
  const packageOutput = (project, source, { names, nearest, manifest }) => {
    const program = programOf(project);
    const own = program.local.filter(({ real }) => isInPackage(nearest, real));
    const copies = [...names].flatMap((name) => program.installed.get(name) ?? []);
    if (own.length === 0) return copies;
    const isManifestTarget = manifestTargetTest(nearest, manifest);
    const isKnownOutput = ({ real }) =>
      isManifestTarget(real) ||
      outputs.some((dir) => isWithin(dir, real) && !isWithin(dir, source));
    if (own.some(isKnownOutput)) return [...copies, ...own];
    // Another declaration file is hand-written when the project names it, or
    // when the project also has the source file.
    const loadsSource = loadedSources(project).has(canonicalFileIdentity(source));
    if (loadsSource) return copies;
    const roots = new Set(projectRootFiles(project).map(canonicalFileIdentity));
    return own.some(({ fileName }) => !roots.has(canonicalFileIdentity(fileName)))
      ? [...copies, ...own]
      : copies;
  };

  const outputByProject = new Map();
  const outputOf = (project, file) => {
    const byFile = outputByProject.get(project) ?? new Map();
    outputByProject.set(project, byFile);
    if (!byFile.has(file)) {
      const source = realPath(file);
      byFile.set(file, packageOutput(project, source, packages.holders(file)));
    }
    return byFile.get(file);
  };

  return {
    /** The edit blockers of a declaration that has no visible use. */
    editBlockers: ({ symbol }) => {
      const names = [...new Set([symbol.localName, symbol.exportedName])];
      // Declaration output keeps each name that a use can read. A default
      // export has no name in the output.
      const tests = names.map(identifierTest);
      const isNamed = names.includes("default")
        ? () => true
        : (text) => tests.some((matches) => matches(text));
      const isHidden = states.some(({ project }) =>
        outputOf(project, symbol.absolutePath).some(({ fileName }) =>
          isNamed(textOf(project, programOf(project), fileName)),
        ),
      );
      return isHidden ? [BUILD_OUTPUT_TYPES] : [];
    },
  };
};
