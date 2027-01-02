import path from "node:path";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { isRegularFile, RESOLUTION_EXTENSIONS } from "./unresolved-requests.mjs";

const withExtensions = (stem) => RESOLUTION_EXTENSIONS.map((extension) => `${stem}${extension}`);

// The extensions that the extension of a specifier can name, in the order of
// TypeScript: `./user.js` names `user.ts` before the emitted `user.js`.
const TYPESCRIPT_FIRST = [".ts", ".tsx", ".d.ts", ".js", ".jsx"];
const JSX_FIRST = [".tsx", ".ts", ".d.ts", ".jsx", ".js"];
const ESM = [".mts", ".d.mts", ".mjs"];
const COMMON_JS = [".cts", ".d.cts", ".cjs"];
const NAMED_EXTENSIONS = new Map([
  [".js", TYPESCRIPT_FIRST],
  [".ts", TYPESCRIPT_FIRST],
  [".jsx", JSX_FIRST],
  [".tsx", JSX_FIRST],
  [".mjs", ESM],
  [".mts", ESM],
  [".cjs", COMMON_JS],
  [".cts", COMMON_JS],
]);

// `.`, `..`, `./dir/` and `./dir/..` name a directory, never a file.
const DIRECTORY_SPECIFIER = /(?:^|\/)\.{0,2}$/u;

/**
 * The files that a relative specifier can name, for its path `resolved`. A
 * file name can have a dot that starts no module extension: `./user.service`
 * names `user.service.ts`, not `user.ts`. So only a module extension is
 * replaced, and each other name gets an extension after the full name.
 */
const moduleCandidates = (resolved, isDirectory) => {
  const index = withExtensions(path.join(resolved, "index"));
  if (isDirectory) return index;
  const extension = path.extname(resolved);
  const stem = resolved.slice(0, resolved.length - extension.length);
  const named = NAMED_EXTENSIONS.get(extension.toLowerCase()) ?? [];
  return [
    ...named.map((replacement) => `${stem}${replacement}`),
    ...withExtensions(resolved),
    resolved,
    ...index,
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
    const isDirectory = DIRECTORY_SPECIFIER.test(specifierText);
    const key = isDirectory ? `${resolved}${path.sep}` : resolved;
    const { files, identities } = programOf(project);
    if (!identities.has(key)) {
      const candidates = moduleCandidates(resolved, isDirectory);
      // The checker loads the module that an import names, so a program file
      // is a better match than a file that is only on disk.
      const found = candidates.find((file) => files.has(file)) ?? candidates.find(isOnDisk);
      identities.set(key, found && canonicalFileIdentity(found));
    }
    return identities.get(key);
  };
};
