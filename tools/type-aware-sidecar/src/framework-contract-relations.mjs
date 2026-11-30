import { ast, heritageTypeName } from "./backend.mjs";
import {
  declarationIsProjectLocal,
  isUnresolvedContractHeritage,
  packageNameForDeclaration,
} from "./heritage-provenance.mjs";
import {
  declarationName,
  declarationsForSymbol,
  ownerDeclaration,
  resolveAlias,
  stableSymbolIdentity,
} from "./semantic-identity.mjs";

const { isClassDeclaration, isClassExpression } = ast;

const heritageTypesOf = (owner) =>
  (owner.heritageClauses ?? []).flatMap((clause) => {
    const relation = clause.getText(clause.getSourceFile()).startsWith("implements")
      ? "implements"
      : "extends";
    return (clause.types ?? []).map((heritageType) => ({ relation, heritageType }));
  });

const heritageSymbolOf = (project, heritageType) => {
  const { checker } = project;
  const rawSymbol =
    checker.getSymbolAtLocation(heritageTypeName(heritageType)) ??
    checker.getTypeAtLocation(heritageType).aliasSymbol ??
    checker.getTypeAtLocation(heritageType).symbol;
  return resolveAlias(checker, rawSymbol);
};

// A heritage declaration outside every package relates to no contract. When
// it is also outside the project, its provenance is unknown.
const declarationRelations = (root, heritageDeclaration, contracts, relation) => {
  const named = contracts.filter(
    (contract) =>
      contract.relation === relation &&
      contract.heritageSymbol === declarationName(heritageDeclaration),
  );
  const declarationPackage = packageNameForDeclaration(heritageDeclaration);
  if (!declarationPackage) {
    return {
      relations: [],
      provenanceUnknown: named.length > 0 && !declarationIsProjectLocal(root, heritageDeclaration),
    };
  }
  return {
    relations: named
      .filter((contract) => contract.package === declarationPackage)
      .map((contract) => ({
        framework: contract.framework,
        package: contract.package,
        relation: contract.relation,
        declaration: stableSymbolIdentity(
          root,
          heritageDeclaration,
          "value",
          contract.heritageSymbol,
        ),
      })),
    provenanceUnknown: false,
  };
};

/**
 * The framework contract relations of a class member: the heritage types of
 * its class that a requested framework contract names, from the exact package.
 */
export const frameworkContractRelationsFor = (
  root,
  project,
  declaration,
  contracts,
  memberName,
) => {
  const owner = ownerDeclaration(declaration);
  if (!owner || (!isClassDeclaration(owner) && !isClassExpression(owner))) {
    return { relations: [], provenanceUnknown: false };
  }
  const matchingContracts = contracts.filter((contract) => contract.members.includes(memberName));
  const relations = [];
  let provenanceUnknown = false;
  for (const { relation, heritageType } of heritageTypesOf(owner)) {
    const symbol = heritageSymbolOf(project, heritageType);
    provenanceUnknown ||= isUnresolvedContractHeritage(heritageType, project, symbol, {
      contracts: matchingContracts,
      relation,
    });
    for (const heritageDeclaration of declarationsForSymbol(project, symbol)) {
      const found = declarationRelations(root, heritageDeclaration, matchingContracts, relation);
      provenanceUnknown ||= found.provenanceUnknown;
      relations.push(...found.relations);
    }
  }
  return { relations, provenanceUnknown };
};
