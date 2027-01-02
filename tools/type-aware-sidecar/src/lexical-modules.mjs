import path from "node:path";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { MODULE_SOURCE_EXTENSIONS } from "./semantic-input.mjs";
import { isRegularFile, RESOLUTION_EXTENSIONS } from "./unresolved-requests.mjs";

const withExtensions = (stem) => RESOLUTION_EXTENSIONS.map((extension) => `${stem}${extension}`);

/**
 * The files that a relative specifier can name, for its path `resolved`. A
 * file name can have a dot that starts no module extension: `./user.service`
 * names `user.service.ts`, not `user.ts`. So each extension goes after the full
 * name first. Only a module extension is replaced, because `./user.js` can name
 * `user.ts`.
 */
const moduleCandidates = (resolved) => {
  const extension = path.extname(resolved);
  const replaced = MODULE_SOURCE_EXTENSIONS.includes(extension.toLowerCase())
    ? withExtensions(resolved.slice(0, -extension.length))
    : [];
  return [
    resolved,
    ...withExtensions(resolved),
    ...replaced,
    ...withExtensions(path.join(resolved, "index")),
  ];
};

/**
 * Find modules of relative specifiers from their paths, without the checker.
 * The results hold for one analysis, because a later one can see other files.
 *
 * @param {{ inScope: (fileName: string) => boolean } | undefined} readScope
 *   the read scope of the checker. A file outside it is not probed on disk.
 */
export const createLexicalModules = (readScope) => {
  const programs = new Map();
  const programOf = (project) => {
    if (!programs.has(project)) {
      // The checker gives file names with `/`, and the candidates have the
      // separators of the platform.
      const files = new Set(
        project.program.getSourceFileNames().map((file) => path.normalize(file)),
      );
      programs.set(project, { files, identities: new Map() });
    }
    return programs.get(project);
  };
  const isOnDisk = (file) => (!readScope || readScope.inScope(file)) && isRegularFile(file);

  /** The identity of the module that `specifierText` in `sourceFile` names. */
  return (project, sourceFile, specifierText) => {
    if (!specifierText?.startsWith(".")) return undefined;
    const resolved = path.resolve(path.dirname(sourceFile.fileName), specifierText);
    const { files, identities } = programOf(project);
    if (!identities.has(resolved)) {
      const found = moduleCandidates(resolved).find((file) => files.has(file) || isOnDisk(file));
      identities.set(resolved, found && canonicalFileIdentity(found));
    }
    return identities.get(resolved);
  };
};
