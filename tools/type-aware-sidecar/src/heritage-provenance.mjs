import path from "node:path";

import { ast, heritageTypeName, sync } from "./backend.mjs";
import { declarationsForSymbol, resolveAlias, symbolForDeclaration } from "./semantic-identity.mjs";

const {
  isClassDeclaration,
  isClassExpression,
  isImportClause,
  isImportSpecifier,
  isInterfaceDeclaration,
  isNamespaceImport,
} = ast;
const { SymbolFlags, TypeFlags } = sync;

const isImportAlias = (node) =>
  isImportSpecifier(node) || isNamespaceImport(node) || isImportClause(node);

/**
 * Whether a heritage type that a framework contract names resolves to no
 * declaration, or only to the import that names it. Such a type can come
 * from a file that the checker did not read, so its provenance is unknown.
 *
 * @param {unknown} heritageType
 * @param {unknown} project
 * @param {unknown} symbol
 * @param {{ contracts: Array<{ relation: string, heritageSymbol: string, heritageNames: string[] }>, relation: string }} match
 */
export const isUnresolvedContractHeritage = (
  heritageType,
  project,
  symbol,
  { contracts, relation },
) => {
  if (!declarationsForSymbol(project, symbol).every(isImportAlias)) return false;
  const name = heritageTypeName(heritageType)?.getText?.();
  return contracts.some(
    (contract) =>
      contract.relation === relation &&
      (contract.heritageSymbol === name || contract.heritageNames.includes(name)),
  );
};

/** Whether a declaration is in a file inside `root`. */
export const declarationIsProjectLocal = (root, declaration) => {
  const relative = path.relative(root, declaration.getSourceFile().fileName);
  return relative === "" || (!path.isAbsolute(relative) && !relative.startsWith(`..${path.sep}`));
};

/** The npm package name of a declaration file below `node_modules`. */
export const packageNameForDeclaration = (declaration) => {
  const normalized = declaration.getSourceFile().fileName.replaceAll("\\", "/");
  const marker = "/node_modules/";
  const index = normalized.lastIndexOf(marker);
  if (index < 0) return undefined;
  const segments = normalized.slice(index + marker.length).split("/");
  if (segments[0]?.startsWith("@")) {
    return segments.length >= 2 ? `${segments[0]}/${segments[1]}` : undefined;
  }
  return segments[0] || undefined;
};

/** Whether a contract member is optional (`name?` or an optional symbol). */
export const optionalContractDeclaration = (symbol, declaration) =>
  (symbol.flags & SymbolFlags.Optional) !== 0 || declaration?.questionToken !== undefined;

// A dependency or the platform can call an optional member of its own
// interface as a hook, and that call is outside the program. An optional
// member of a project contract has its callers in the program. A workspace
// package outside the analysis root is project code, so only a file below
// `node_modules` or a default library file is a dependency contract.
export const optionalContractRelation = (project, contractDeclaration) =>
  packageNameForDeclaration(contractDeclaration) !== undefined ||
  project.program.isSourceFileDefaultLibrary(contractDeclaration.getSourceFile())
    ? "dependency-hook"
    : "optional-contract";

const isHeritageOwner = (node) =>
  Boolean(node) &&
  (isInterfaceDeclaration(node) || isClassDeclaration(node) || isClassExpression(node));

const mergedOwnerDeclarations = (project, owner) => {
  const declarations = declarationsForSymbol(project, symbolForDeclaration(project, owner));
  return declarations.length > 0 ? declarations : [owner];
};

const heritageTypeOwners = (project, heritageType, type) => {
  const { checker } = project;
  const rawSymbols = [
    checker.getSymbolAtLocation(heritageTypeName(heritageType)),
    type?.getAliasSymbol?.(),
    type?.getSymbol?.(),
  ].filter(Boolean);
  const owners = [];
  for (const rawSymbol of rawSymbols) {
    const resolved = resolveAlias(checker, rawSymbol);
    for (const declaration of declarationsForSymbol(project, resolved)) {
      if (isHeritageOwner(declaration)) owners.push(declaration);
    }
  }
  return owners;
};

const collectFromOwner = (project, owner, memberName, targetDeclarations, visitedOwners) => {
  if (!isHeritageOwner(owner)) return;
  for (const ownerDeclaration of mergedOwnerDeclarations(project, owner)) {
    if (visitedOwners.has(ownerDeclaration)) continue;
    visitedOwners.add(ownerDeclaration);
    for (const clause of ownerDeclaration.heritageClauses ?? []) {
      for (const heritageType of clause.types ?? []) {
        collectFromHeritageType(
          project,
          heritageType,
          memberName,
          targetDeclarations,
          visitedOwners,
        );
      }
    }
  }
};

const collectFromType = (project, type, memberName, targetDeclarations, visitedOwners) => {
  if (!type) return;
  const symbol = project.checker
    .getPropertiesOfType(type)
    .find((property) => property.name === memberName);
  if (symbol) {
    for (const declaration of declarationsForSymbol(project, symbol)) {
      if (
        optionalContractDeclaration(symbol, declaration) &&
        optionalContractRelation(project, declaration) === "optional-contract"
      ) {
        targetDeclarations.push(declaration);
        collectFromOwner(
          project,
          declaration.parent,
          memberName,
          targetDeclarations,
          visitedOwners,
        );
      }
    }
  }
  if (Array.isArray(type.types)) {
    for (const constituent of type.types) {
      collectFromType(project, constituent, memberName, targetDeclarations, visitedOwners);
      const constituentSymbol = resolveAlias(project.checker, constituent.getSymbol?.());
      for (const declaration of declarationsForSymbol(project, constituentSymbol)) {
        collectFromOwner(project, declaration, memberName, targetDeclarations, visitedOwners);
      }
    }
  }
};

const collectFromHeritageType = (
  project,
  heritageType,
  memberName,
  targetDeclarations,
  visitedOwners,
) => {
  const type = project.checker.getTypeAtLocation(heritageType);
  collectFromType(project, type, memberName, targetDeclarations, visitedOwners);
  for (const owner of heritageTypeOwners(project, heritageType, type)) {
    collectFromOwner(project, owner, memberName, targetDeclarations, visitedOwners);
  }
};

/**
 * Project-local optional contract declarations reachable from `heritageType`,
 * including sibling base interfaces and shadowed base contracts.
 */
export const collectOptionalContractDeclarations = (
  project,
  heritageType,
  declaration,
  memberName,
  targetDeclarations,
  visitedOwners = new Set(),
) => {
  targetDeclarations.push(declaration);
  collectFromOwner(project, declaration.parent, memberName, targetDeclarations, visitedOwners);
  collectFromHeritageType(project, heritageType, memberName, targetDeclarations, visitedOwners);
};

/**
 * Whether a type in the heritage chain of `owner` has no known members,
 * because the checker did not resolve it.
 */
export const hasUntypedHeritage = (project, owner, visitedOwners = new Set()) => {
  if (!isHeritageOwner(owner)) return false;
  return mergedOwnerDeclarations(project, owner).some((ownerDeclaration) => {
    if (visitedOwners.has(ownerDeclaration)) return false;
    visitedOwners.add(ownerDeclaration);
    return (ownerDeclaration.heritageClauses ?? []).some((clause) =>
      (clause.types ?? []).some((heritageType) => {
        const type = project.checker.getTypeAtLocation(heritageType);
        if (!type || type.isErrorType?.() || (type.flags & TypeFlags.Any) !== 0) return true;
        return heritageTypeOwners(project, heritageType, type).some((base) =>
          hasUntypedHeritage(project, base, visitedOwners),
        );
      }),
    );
  });
};
