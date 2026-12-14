import { sync } from "./backend.mjs";
import {
  declarationNamespaces,
  declarationsForSymbol,
  isDeclaration,
  isProjectSource,
  resolveAlias,
  sourceFileIdentity,
  stableDeclarationKey,
} from "./semantic-identity.mjs";

const { SymbolFlags } = sync;

const safeCheckerValue = (operation, fallback) => {
  try {
    return operation() ?? fallback;
  } catch {
    return fallback;
  }
};

const isProjectTypeDeclaration = (project, declaration) =>
  isProjectSource(project, declaration.getSourceFile()) &&
  isDeclaration(declaration) &&
  declarationNamespaces(declaration).has("type");

const exportedTypeKeysForFile = (project, sourceFile, cache) => {
  const fileKey = sourceFileIdentity(sourceFile);
  const cached = cache.get(fileKey);
  if (cached) return cached;
  const keys = new Set();
  const moduleSymbol = project.checker.getSymbolAtLocation(sourceFile);
  if (moduleSymbol) {
    const visited = new Set([moduleSymbol]);
    const pending = [moduleSymbol];
    while (pending.length > 0) {
      const container = pending.pop();
      const members = safeCheckerValue(() => project.checker.getExportsOfModule(container), []);
      for (const exportedSymbol of members) {
        const target = resolveAlias(project.checker, exportedSymbol);
        if (!target) continue;
        for (const declaration of declarationsForSymbol(project, target)) {
          if (isProjectTypeDeclaration(project, declaration)) {
            keys.add(stableDeclarationKey(declaration, "type"));
          }
        }
        if (
          !visited.has(target) &&
          (target.flags & (SymbolFlags.ValueModule | SymbolFlags.NamespaceModule)) !== 0
        ) {
          visited.add(target);
          pending.push(target);
        }
      }
    }
  }
  cache.set(fileKey, keys);
  return keys;
};

export const isPrivateTypeLeakTarget = (project, state, exported, declaration, targetKey) => {
  if (state.publicKeys.has(targetKey)) return false;
  // A private type leak belongs to the file that declares the unexported type.
  if (
    sourceFileIdentity(exported.declaration.getSourceFile()) !==
    sourceFileIdentity(declaration.getSourceFile())
  ) {
    return false;
  }
  return !exportedTypeKeysForFile(
    project,
    declaration.getSourceFile(),
    state.moduleExportsCache,
  ).has(targetKey);
};

export const confirmedPrivateLeakIds = (query, leaks) => {
  const confirmedLeakKeys = new Set(
    leaks.map((leak) =>
      JSON.stringify([
        leak.evidence.path,
        leak.exposed_symbol.exported_name,
        leak.private_declaration.local_name,
      ]),
    ),
  );
  return query.privateLeakCandidates
    .filter((candidate) =>
      confirmedLeakKeys.has(
        JSON.stringify([candidate.path, candidate.exportName, candidate.typeName]),
      ),
    )
    .map((candidate) => candidate.id)
    .toSorted((left, right) => left - right);
};
