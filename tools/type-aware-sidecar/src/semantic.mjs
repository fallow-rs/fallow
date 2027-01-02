import { accessorPairExists, countsAsAccessorUse } from "./accessor-direction.mjs";
import { hasAttachedComment } from "./attached-comment.mjs";
import { declarationEditGuard } from "./edit-guard.mjs";
import { ast, createApi as createBackendApi, isInferredProject, sync } from "./backend.mjs";
import {
  collectOptionalContractDeclarations,
  optionalContractDeclaration,
  optionalContractRelation,
} from "./heritage-provenance.mjs";

import { canonicalFileIdentity, resetFileIdentityCache } from "./file-identity.mjs";
import { createLexicalModules } from "./lexical-modules.mjs";
import { frameworkContractRelationsFor } from "./framework-contract-relations.mjs";
import {
  combineOmissions,
  compareOmissions,
  ownerConfigs,
  projectStateReason,
  recordProgramReuse,
  recordProjectOutcomes,
  unavailableProjectOmissions,
  unavailableProjectReason,
} from "./project-outcomes.mjs";
import { loadedSources, loadingStates, ownerStates } from "./project-ownership.mjs";
import { projectResult, projectState } from "./project-state.mjs";
import { refusedPackageNames, refusedPackageWarnings } from "./refused-packages.mjs";
import { unresolvedRequestWarnings } from "./unresolved-requests.mjs";
import { createHiddenUses } from "./hidden-uses.mjs";
import {
  declarationName,
  declarationNamespaces,
  declarationsForSymbol,
  findDeclaration,
  isDeclaration,
  isExportAnchor,
  nodeText,
  ownerDeclaration,
  projectExportIndex,
  projectSourceFiles,
  resolveAlias,
  semanticQueryIdentity,
  sourceFileIdentity,
  stableDeclarationKey,
  stableSymbolIdentity,
  symbolForDeclaration,
} from "./semantic-identity.mjs";
import { recordDeclarationEmitUses } from "./declaration-emit-uses.mjs";
import {
  collectStructuralAccessSite,
  resolveStructuralMemberUses,
} from "./structural-member-uses.mjs";
import {
  publicApiEntry,
  publicApiGraph,
  signatureInputGaps,
  uniqueSorted,
} from "./public-api-graph.mjs";
import { isTypePosition, location } from "./source-position.mjs";
import { analyzeSymbolImpact } from "./symbol-impact.mjs";
import { isJavaScriptFile, referenceNames } from "./reference-names.mjs";
import { recordComputedMemberAccess } from "./computed-member-access.mjs";
import {
  namespaceSourceIdentity,
  recordDynamicImportUncertainty,
  recordNamespaceUse,
} from "./namespace-uses.mjs";
import {
  isLiteralMemberName,
  patternOfKey,
  qualifierExpression,
  referenceValueSymbol,
  shorthandReferenceSymbols,
} from "./shorthand-references.mjs";
import { isUntypedMemberRead } from "./unresolved-uses.mjs";
import {
  hasDecidingContract,
  isFileInScope,
  isInTypeQuery,
  isSuperAccess,
  matchesDirectTarget,
  matchingAliasEntries,
  matchingSymbolEntries,
  mergeOutOfScopeEditBlockers,
  recordSymbolUncertainty,
  symbolUseBatchState,
  targetName,
} from "./symbol-targets.mjs";
import { recordBoundedUse } from "./symbol-use-evidence.mjs";
import { analyzeTypeCoupling } from "./type-coupling.mjs";
import { discoverEntryPoints } from "./entry-point-discovery.mjs";
import {
  apiSurfaceEntryPoints,
  entryPointItems,
  joinEntries,
  ownedEntryPointIndexes,
  ownedEntrySources,
} from "./api-surface-entry-points.mjs";
import {
  isSupportedSemanticQuery,
  openSemanticSnapshot,
  semanticOpenFiles,
  projectsNamed,
  graphProjects,
} from "./semantic-input.mjs";
import { confirmedPrivateLeakIds } from "./private-type-leaks.mjs";
import { actionForReason } from "./gap-reasons.mjs";

const { TypeFlags } = sync;
const {
  isArrowFunction,
  isBindingElement,
  isCallExpression,
  isClassDeclaration,
  isClassExpression,
  isComputedPropertyName,
  isDecorator,
  isElementAccessExpression,
  isExportDeclaration,
  isExportSpecifier,
  isFunctionExpression,
  isIdentifier,
  isImportDeclaration,
  isImportSpecifier,
  isImportTypeNode,
  isNamespaceImport,
  isNewExpression,
  isNonNullExpression,
  isObjectBindingPattern,
  isParameterDeclaration,
  isParenthesizedExpression,
  isPropertyAccessExpression,
  isShorthandPropertyAssignment,
  isStringLiteralLikeNode,
  isVariableDeclaration,
} = ast;

const DECLARATION_KINDS = new Set([
  "export",
  "class",
  "interface",
  "type_alias",
  "enum",
  "function",
  "namespace",
  "variable",
  "class_method",
  "class_property",
]);

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));
const locationKey = ({ path: filePath, line, col }) => `${filePath}\0${line}\0${col}`;

const visit = (node, callback) => {
  callback(node);
  node.forEachChild((child) => {
    visit(child, callback);
    return undefined;
  });
};

const conservativeAssertion = (operation) =>
  ({
    "symbol-use": "no-confirmed-use",
    "symbol-trace": "no-references-found",
    "api-surface": "no-leak-confirmed",
    "symbol-impact": "no-consumers-found",
    "type-coupling": "no-coupling-found",
  })[operation];

const unavailable = (query, reasonCode, action, projects = [], failedProjects = []) => ({
  queryId: query.id,
  operation: query.operation,
  assertion: conservativeAssertion(query.operation),
  status: "unavailable",
  reasonCode,
  actions: [action],
  evidence: [],
  totalEvidenceCount: 0,
  truncated: false,
  omissions: [{ reason_code: reasonCode, count: 1 }],
  ...(query.operation === "symbol-use" ? { projects, failedProjects } : {}),
  data: {},
});

const orderedEvidence = (evidence) =>
  [...evidence].toSorted((left, right) => compareText(JSON.stringify(left), JSON.stringify(right)));

const evidenceLimitOmission = (totalEvidence, returnedEvidenceCount) =>
  totalEvidence > returnedEvidenceCount
    ? [{ reason_code: "evidence-limit", count: totalEvidence - returnedEvidenceCount }]
    : [];

const resultStatus = (partial) => (partial ? "partial" : "complete");
const resultReason = (omissions) => (omissions.length > 0 ? omissions[0].reason_code : null);
const resultActions = (omissions) =>
  omissions.map((omission) => actionForReason(omission.reason_code));

const boundedResult = ({
  query,
  assertion,
  evidence,
  data,
  evidenceLimit,
  totalEvidenceCount,
  omissions: extraOmissions = [],
  evidenceLimitIsGap = true,
  inputGaps,
  projects,
  failedProjects,
}) => {
  const ordered = orderedEvidence(evidence);
  const totalEvidence = totalEvidenceCount === undefined ? ordered.length : totalEvidenceCount;
  const returnedEvidenceCount = Math.min(ordered.length, evidenceLimit);
  const omissions = combineOmissions([
    ...(evidenceLimitIsGap ? evidenceLimitOmission(totalEvidence, returnedEvidenceCount) : []),
    ...extraOmissions,
  ]).toSorted(compareOmissions);
  const partial = omissions.length > 0;
  const truncated = omissions.some((omission) => omission.reason_code === "evidence-limit");
  return {
    queryId: query.id,
    operation: query.operation,
    assertion,
    status: resultStatus(partial),
    reasonCode: resultReason(omissions),
    actions: resultActions(omissions),
    evidence: ordered.slice(0, evidenceLimit),
    totalEvidenceCount: totalEvidence,
    truncated: truncated || totalEvidence > returnedEvidenceCount,
    omissions,
    ...(inputGaps === undefined ? {} : { inputGaps }),
    ...(projects === undefined ? {} : { projects }),
    ...(failedProjects === undefined ? {} : { failedProjects }),
    data,
  };
};

const referenceRoleAt = (node) => {
  const rules = [
    [isImportSpecifier, node.isTypeOnly ? "type-import" : "import"],
    [isExportSpecifier, node.isTypeOnly ? "type-re-export" : "re-export"],
    [isCallExpression, "call"],
    [isPropertyAccessExpression, "property-access"],
  ];
  return rules.find(([matches]) => matches(node))?.[1];
};

const referenceRole = (node) => {
  if (isTypePosition(node)) return "type-reference";
  const role = referenceRoleAt(node);
  if (role) return role;
  if (isReferenceBoundary(node)) return "value-reference";
  return referenceRole(node.parent);
};

const isReferenceBoundary = (node) => !node.parent || isDeclaration(node);
const isAliasSpecifier = (node) => isImportSpecifier(node) || isExportSpecifier(node);

const aliasNode = (node) => {
  if (!node) return undefined;
  if (isDeclaration(node)) return undefined;
  if (isAliasSpecifier(node)) return node;
  return aliasNode(node.parent);
};

const aliasRelation = (alias) => (isImportSpecifier(alias) ? "import-alias" : "re-export");
const aliasNames = (alias) => {
  const aliasName = nodeText(alias.name);
  const fromName = nodeText(alias.propertyName) ?? aliasName;
  return { fromName, toName: aliasName ?? fromName };
};

const aliasHop = (root, node) => {
  const alias = aliasNode(node);
  if (!alias) return undefined;
  const names = aliasNames(alias);
  return {
    ...location(root, alias),
    from_name: names.fromName,
    to_name: names.toName,
    relation: aliasRelation(alias),
  };
};

const semanticUse = (root, node, namespace) => {
  const hop = aliasHop(root, node);
  return {
    ...location(root, node),
    role: referenceRole(node),
    source: "checker",
    namespace,
    via: hop ? [hop] : [],
  };
};

const candidateNameMatches = (candidateNames, name) => !candidateNames || candidateNames.has(name);

const isIdentifierReference = (node, names) =>
  isIdentifier(node) && candidateNameMatches(names, node.text);

const isElementReference = (node, candidateNames) =>
  isStringLiteralLikeNode(node) &&
  candidateNameMatches(candidateNames, node.text) &&
  isLiteralMemberName(node);

const addSymbolTarget = (root, state, entry, declaration, namespace, { direct = true } = {}) => {
  if (!declarationNamespaces(declaration).has(namespace)) return;
  state.declarationLocationsByQuery
    .get(entry.query.id)
    .add(locationKey(location(root, declaration.name ?? declaration)));
  state.targetNames.add(targetName(declaration));
  const key = stableDeclarationKey(declaration, namespace);
  if (direct) state.directTargetKeysByQuery.get(entry.query.id).add(key);
  const targets = state.targetsByKey.get(key) ?? [];
  if (!targets.includes(entry)) targets.push(entry);
  state.targetsByKey.set(key, targets);
};

const registerSymbolTargets = (root, state, entry) => {
  state.candidateNames.add(entry.query.symbol.localName);
  state.candidateNames.add(entry.query.symbol.exportedName);
  if (entry.query.symbol.declarationKind === "export") {
    state.exportedNames.add(entry.query.symbol.exportedName);
    const moduleIdentity = canonicalFileIdentity(entry.query.symbol.absolutePath);
    const entries = state.exportEntriesByModule.get(moduleIdentity) ?? new Set();
    entries.add(entry);
    state.exportEntriesByModule.set(moduleIdentity, entries);
    entry.resolved.completeLoadingProjects.forEach((project) => {
      const projectEntries = state.exportEntriesByProject.get(project) ?? new Set();
      projectEntries.add(entry);
      state.exportEntriesByProject.set(project, projectEntries);
    });
  }
  entry.resolved.ownerContexts.forEach(({ declaration, anchor }) => {
    const namespaces =
      entry.query.symbol.declarationKind === "export"
        ? declarationNamespaces(declaration)
        : new Set([entry.query.symbol.namespace]);
    namespaces.forEach((namespace) => addSymbolTarget(root, state, entry, declaration, namespace));
    if (entry.query.symbol.declarationKind === "export" && anchor) {
      declarationNamespaces(anchor).forEach((namespace) =>
        addSymbolTarget(root, state, entry, anchor, namespace),
      );
    }
  });
  entry.resolved.optionalContractDeclarations.forEach((contractDeclaration) => {
    declarationNamespaces(contractDeclaration).forEach((namespace) =>
      addSymbolTarget(root, state, entry, contractDeclaration, namespace, { direct: false }),
    );
  });
  state.contractRelationsByQuery.set(entry.query.id, entry.resolved.contractRelations);
};

const isDeclarationReference = (root, state, entry, node) => {
  const locations = state.declarationLocationsByQuery.get(entry.query.id);
  if (locations.has(locationKey(location(root, node)))) return true;
  return node === entry.resolved.declaration.name || node.parent === entry.resolved.declaration;
};

const moduleEdgeDeclaration = (node) => {
  let current = node;
  while (current) {
    if (isImportDeclaration(current) || isExportDeclaration(current)) return current;
    current = current.parent;
  }
  return undefined;
};

const ancestorImportType = (node) => {
  let current = node;
  while (current) {
    if (isImportTypeNode(current)) return current;
    current = current.parent;
  }
  return undefined;
};

const importTypeSpecifier = (node) => {
  const argument = ancestorImportType(node)?.argument;
  const literal = argument?.literal;
  return literal && isStringLiteralLikeNode(literal) ? literal : undefined;
};

const moduleIdentityForSpecifier = (lexicalModule, project, specifier) => {
  if (!specifier) return undefined;
  const lexicalIdentity = lexicalModule(project, specifier.getSourceFile(), specifier.text);
  if (lexicalIdentity) return lexicalIdentity;
  const moduleSymbol = project.checker.getSymbolAtLocation(specifier);
  const moduleDeclaration = declarationsForSymbol(project, moduleSymbol)[0];
  return moduleDeclaration ? sourceFileIdentity(moduleDeclaration.getSourceFile()) : undefined;
};

const namespaceImportDeclaration = (project, node) => {
  const namespace = qualifierExpression(node);
  if (!namespace || !isIdentifier(namespace)) return undefined;
  const symbol = project.checker.getSymbolAtLocation(namespace);
  return symbol?.declarations
    ?.map((declaration) => declaration.resolve(project))
    .find(isNamespaceImport);
};

const localAliasModuleEdgeDeclaration = (project, node, rawSymbol) => {
  const isShorthand = isShorthandPropertyAssignment(node.parent) && node.parent.name === node;
  const symbol =
    isShorthand || rawSymbol === undefined ? referenceValueSymbol(project, node) : rawSymbol;
  return symbol?.declarations
    ?.map((declaration) => moduleEdgeDeclaration(declaration.resolve(project)))
    .find(Boolean);
};

const referencedModuleIdentity = (state, project, node, rawSymbol) => {
  let byNode = state.referencedModuleByProject.get(project);
  if (!byNode) {
    byNode = new WeakMap();
    state.referencedModuleByProject.set(project, byNode);
  }
  if (byNode.has(node)) return byNode.get(node);
  const { lexicalModule } = state;
  const importType = ancestorImportType(node);
  const lexicalImportType = importType
    ?.getText(importType.getSourceFile())
    .match(/import\s*\(\s*["']([^"']+)["']/u)?.[1];
  const lexicalIdentity = lexicalModule(project, node.getSourceFile(), lexicalImportType);
  if (lexicalIdentity) {
    byNode.set(node, lexicalIdentity);
    return lexicalIdentity;
  }
  const declaration =
    moduleEdgeDeclaration(node) ??
    moduleEdgeDeclaration(namespaceImportDeclaration(project, node)) ??
    localAliasModuleEdgeDeclaration(project, node, rawSymbol);
  const declarationSpecifier = declaration?.moduleSpecifier;
  const specifier =
    declarationSpecifier && isStringLiteralLikeNode(declarationSpecifier)
      ? declarationSpecifier
      : importTypeSpecifier(node);
  const resolved = moduleIdentityForSpecifier(lexicalModule, project, specifier);
  byNode.set(node, resolved);
  return resolved;
};

const isExactExportReference = (state, project, entry, node, rawSymbol) => {
  if (entry.query.symbol.declarationKind !== "export") return true;
  const referencedModule =
    referencedModuleIdentity(state, project, node, rawSymbol) ??
    namespaceSourceIdentity(project, node);
  if (!referencedModule) return false;
  const queryModule = canonicalFileIdentity(entry.query.symbol.absolutePath);
  return (
    referencedModule === queryModule ||
    sourceFileIdentity(entry.resolved.declaration.getSourceFile()) === queryModule
  );
};

const recordSymbolUse = (
  root,
  state,
  project,
  entry,
  node,
  namespace,
  viaContract = false,
  rawSymbol = undefined,
) => {
  if (isDeclarationReference(root, state, entry, node)) return;
  if (isDeclaration(node.parent) && node.parent.name === node) return;
  const moduleEdge = moduleEdgeDeclaration(node);
  if (moduleEdge) return;
  if (viaContract && (isSuperAccess(node) || isInTypeQuery(node))) return;
  if (!countsAsAccessorUse(entry.resolved.declaration, node, { viaContract })) return;
  const fileIdentity = sourceFileIdentity(node.getSourceFile());
  const use = semanticUse(root, node, namespace);
  const siteKey = `${fileIdentity}\0${use.line}\0${use.col}\0${namespace}`;
  const recordedSites = state.recordedUseSitesByQuery.get(entry.query.id);
  if (recordedSites.has(siteKey)) return;
  if (!isExactExportReference(state, project, entry, node, rawSymbol)) return;
  recordedSites.add(siteKey);
  const evidence = state.evidenceByQuery.get(entry.query.id);
  state.totalByQuery.set(entry.query.id, state.totalByQuery.get(entry.query.id) + 1);
  state.directFilesByQuery.get(entry.query.id).add(fileIdentity);
  if (use.via.length > 0) {
    state.aliasHopTotalByQuery.set(
      entry.query.id,
      state.aliasHopTotalByQuery.get(entry.query.id) + use.via.length,
    );
  }
  recordBoundedUse(evidence, use, entry.query.operation, state.evidenceLimit);
};

const projectLoadsEntry = (project, entry) => entry.resolved.completeLoadingProjects.has(project);

const classMemberEntrySetForProject = (state, project) => {
  const cached = state.classMemberEntrySetsByProject.get(project);
  if (cached) return cached;
  const entries = new Set(
    state.classMemberEntries.filter((entry) => projectLoadsEntry(project, entry)),
  );
  state.classMemberEntrySetsByProject.set(project, entries);
  return entries;
};

const isExactElementReference = (node) =>
  isLiteralMemberName(node) && typeof node.text === "string";

const recordNameUncertainty = (state, projectEntries, node, inScope) =>
  (state.classMemberEntriesByName.get(node.text) ?? [])
    .filter((entry) => projectEntries.has(entry))
    .forEach((entry) => recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope));

const recordStringDispatchedMemberAccess = (state, projectEntries, node, inScope) => {
  if (!isStringLiteralLikeNode(node) || isExactElementReference(node)) return;
  recordNameUncertainty(state, projectEntries, node, inScope);
};

const referenceNamespaces = (project, node, rawSymbol) => {
  const alias = aliasNode(node);
  if (!alias || !isExportSpecifier(alias)) {
    return [isTypePosition(node) ? "type" : "value"];
  }
  if (alias.isTypeOnly || alias.parent?.parent?.isTypeOnly) return ["type"];
  const namespaces = new Set(
    declarationsForSymbol(project, resolveAlias(project.checker, rawSymbol)).flatMap(
      (declaration) => [...declarationNamespaces(declaration)],
    ),
  );
  return namespaces.size > 0 ? [...namespaces] : [isTypePosition(node) ? "type" : "value"];
};

const relatedSurfaceEntries = (state, project, entry, namespace) => {
  let byEntry = state.surfaceRelatedByProject.get(project);
  if (!byEntry) {
    byEntry = new Map();
    state.surfaceRelatedByProject.set(project, byEntry);
  }
  const key = `${entry.query.id}\0${namespace}`;
  const cached = byEntry.get(key);
  if (cached) return cached;
  const related = new Set();
  for (const { declaration } of entry.resolved.ownerContexts) {
    const symbol = resolveAlias(project.checker, symbolForDeclaration(project, declaration));
    matchingSymbolEntries(project, symbol, namespace, state).forEach((item) => related.add(item));
  }
  byEntry.set(key, related);
  return related;
};

const surfaceEntriesForNode = (state, project, node, namespace, rawSymbol) => {
  // Resolving the referenced module costs checker round trips, so skip every
  // identifier that cannot name an export query.
  if (!state.exportedNames.has(node.text) || moduleEdgeDeclaration(node)) return new Set();
  const moduleIdentity = referencedModuleIdentity(state, project, node, rawSymbol);
  if (!moduleIdentity) return new Set();
  const direct = [...(state.exportEntriesByModule.get(moduleIdentity) ?? [])].filter(
    (entry) =>
      entry.query.symbol.exportedName === node.text && entry.query.symbol.namespace === namespace,
  );
  const entries = new Set(direct);
  for (const entry of direct) {
    relatedSurfaceEntries(state, project, entry, namespace).forEach((related) =>
      entries.add(related),
    );
  }
  return entries;
};

const isErrorType = (type) => {
  if (!type) return false;
  if (type.isErrorType?.()) return true;
  if ((type.flags & TypeFlags.Union) !== 0) {
    return (type.getTypes?.() ?? []).some((member) => member?.isErrorType?.());
  }
  return false;
};

const errorTypeCheckNodes = (node) => {
  const parent = node.parent;
  if (isPropertyAccessExpression(parent) && parent.name === node) return [parent];
  if (
    isElementAccessExpression(parent) &&
    parent.argumentExpression === node &&
    isLiteralMemberName(node)
  ) {
    return [parent];
  }
  const pattern = patternOfKey(node);
  if (pattern && isObjectBindingPattern(pattern)) {
    const bindingElement = isComputedPropertyName(parent) ? parent.parent : parent;
    return bindingElement?.name ? [bindingElement.name, pattern] : [pattern];
  }
  return [];
};

const unwrapCallbackReceiver = (expr) => {
  let current = expr;
  while (current) {
    if (isParenthesizedExpression(current) || isNonNullExpression(current)) {
      current = current.expression;
      continue;
    }
    if (
      isPropertyAccessExpression(current) ||
      isElementAccessExpression(current) ||
      isCallExpression(current)
    ) {
      current = current.expression;
      continue;
    }
    return isIdentifier(current) ? current : undefined;
  }
  return undefined;
};

const enclosingCallbackCallee = (param) => {
  if (!isParameterDeclaration(param) || param.type !== undefined) return undefined;
  const fn = param.parent;
  if (!fn || (!isArrowFunction(fn) && !isFunctionExpression(fn))) return undefined;
  let arg = fn;
  while (arg.parent && isParenthesizedExpression(arg.parent)) arg = arg.parent;
  const call = arg.parent;
  if (
    !call ||
    (!isCallExpression(call) && !isNewExpression(call)) ||
    !call.arguments?.includes(arg)
  ) {
    return undefined;
  }
  return call.expression;
};

const parameterOfBindingPattern = (pattern) => {
  let current = pattern;
  while (current) {
    const parent = current.parent;
    if (isParameterDeclaration(parent) && parent.name === current) return parent;
    if (
      isBindingElement(parent) &&
      parent.name === current &&
      parent.parent &&
      isObjectBindingPattern(parent.parent)
    ) {
      current = parent.parent;
      continue;
    }
    return undefined;
  }
  return undefined;
};

// An unannotated callback parameter passed to an error-typed callee receives
// an implicit `any` instead of TypeScript's error type, so follow the receiver
// back to its enclosing callback callee.
const callbackErrorCalleeNode = (project, node) => {
  const parent = node.parent;
  let receiverExpr;
  if (isPropertyAccessExpression(parent) && parent.name === node) {
    receiverExpr = parent.expression;
  } else if (
    isElementAccessExpression(parent) &&
    parent.argumentExpression === node &&
    isLiteralMemberName(node)
  ) {
    receiverExpr = parent.expression;
  } else {
    const pattern = patternOfKey(node);
    if (pattern && isObjectBindingPattern(pattern)) {
      const param = parameterOfBindingPattern(pattern);
      if (param) return enclosingCallbackCallee(param);
      const outer = pattern.parent;
      if (isVariableDeclaration(outer) && outer.name === pattern && outer.initializer) {
        receiverExpr = outer.initializer;
      }
    }
  }
  if (!receiverExpr) return undefined;
  const rootId = unwrapCallbackReceiver(receiverExpr);
  if (!rootId) return undefined;
  const symbol = project.checker.getSymbolAtLocation(rootId);
  const decl = declarationsForSymbol(project, symbol)[0];
  if (!decl) return undefined;
  if (isParameterDeclaration(decl)) return enclosingCallbackCallee(decl);
  if (isBindingElement(decl) && decl.parent && isObjectBindingPattern(decl.parent)) {
    return enclosingCallbackCallee(parameterOfBindingPattern(decl.parent));
  }
  return undefined;
};

const addErrorTypedEntries = (state, projectEntries, bucket, name) => {
  for (const entry of state.classMemberEntriesByName.get(name) ?? []) {
    if (projectEntries.has(entry)) bucket.add(entry);
  }
};

// In a project with resolved imports, an unresolved member read whose access
// or enclosing callback callee has an error type means the call failed to
// typecheck. Defer the uncertainty until every project has scanned so a
// confirmed use in another project wins.
const recordErrorTypedMemberReads = (
  state,
  project,
  projectEntries,
  nodes,
  readSymbols,
  inScope,
) => {
  if (projectEntries.size === 0 || state.hiddenUses.tracksMemberReads(project, state)) return;
  const checks = [];
  const checkNodes = [];
  const callbackChecks = [];
  const callbackCallees = [];
  nodes.forEach((node, index) => {
    if (!state.classMemberEntriesByName.has(node.text)) return;
    if (!isUntypedMemberRead(node, readSymbols[index])) {
      // An unannotated destructured callback parameter passed to an error-typed
      // callee gets a synthetic `{ member: any }` type whose property symbol
      // satisfies `isUntypedMemberRead`, so check its enclosing callee directly.
      const pattern = patternOfKey(node);
      const param =
        pattern && isObjectBindingPattern(pattern) ? parameterOfBindingPattern(pattern) : undefined;
      const callee = param ? enclosingCallbackCallee(param) : undefined;
      if (callee) {
        callbackChecks.push({ node, index: callbackCallees.length });
        callbackCallees.push(callee);
      }
      return;
    }
    const targets = errorTypeCheckNodes(node);
    if (targets.length === 0) return;
    const start = checkNodes.length;
    checkNodes.push(...targets);
    checks.push({ node, start, end: checkNodes.length });
  });
  if (checks.length === 0 && callbackCallees.length === 0) return;
  const bucket = inScope ? state.inScopeErrorTypedEntries : state.outOfScopeErrorTypedEntries;
  if (checks.length > 0) {
    let types;
    try {
      types = project.checker.getTypeAtLocation(checkNodes);
    } catch {
      types = null;
    }
    for (const { node, start, end } of checks) {
      const slice = types === null ? null : types.slice(start, end);
      if (slice === null || slice.some((type) => isErrorType(type))) {
        addErrorTypedEntries(state, projectEntries, bucket, node.text);
        continue;
      }
      if (slice.some((type) => ((type?.flags ?? 0) & TypeFlags.Any) !== 0)) {
        let callee;
        try {
          callee = callbackErrorCalleeNode(project, node);
        } catch {
          addErrorTypedEntries(state, projectEntries, bucket, node.text);
          continue;
        }
        if (callee) {
          callbackChecks.push({ node, index: callbackCallees.length });
          callbackCallees.push(callee);
        }
      }
    }
  }
  if (callbackCallees.length === 0) return;
  let calleeTypes;
  try {
    calleeTypes = project.checker.getTypeAtLocation(callbackCallees);
  } catch {
    calleeTypes = null;
  }
  for (const { node, index } of callbackChecks) {
    if (calleeTypes === null || isErrorType(calleeTypes[index])) {
      addErrorTypedEntries(state, projectEntries, bucket, node.text);
    }
  }
};

const applyDeferredErrorTypedMemberReads = (state) => {
  for (const entry of state.inScopeErrorTypedEntries) {
    if (state.totalByQuery.get(entry.query.id) > 0 || hasDecidingContract(entry)) continue;
    recordSymbolUncertainty(state, entry, "unresolved-types", true);
  }
  for (const entry of state.outOfScopeErrorTypedEntries) {
    if (
      state.inScopeErrorTypedEntries.has(entry) ||
      state.totalByQuery.get(entry.query.id) > 0 ||
      hasDecidingContract(entry)
    ) {
      continue;
    }
    recordSymbolUncertainty(state, entry, "unresolved-types", false);
  }
};

const scanSymbolUseFile = (root, state, project, sourceFile, names, inScope) => {
  const projectEntries = classMemberEntrySetForProject(state, project);
  const fileNames = isJavaScriptFile(sourceFile) ? undefined : names;
  const nodes = [];
  visit(sourceFile, (node) => {
    recordDynamicImportUncertainty(state, project, node, state.moduleIdentityOf, inScope);
    if (projectEntries.size > 0) {
      recordStringDispatchedMemberAccess(state, projectEntries, node, inScope);
      recordComputedMemberAccess(state, project, projectEntries, node, inScope);
    }
    if (isIdentifierReference(node, fileNames)) {
      nodes.push(node);
      return;
    }
    if (isElementReference(node, state.candidateNames)) nodes.push(node);
  });
  const symbols = project.checker.getSymbolAtLocation(nodes);
  const references = shorthandReferenceSymbols(project, nodes, symbols, state);
  state.hiddenUses.recordMemberReads(project, nodes, references.symbols, state);
  recordErrorTypedMemberReads(state, project, projectEntries, nodes, references.symbols, inScope);
  references.unresolved.forEach((node) =>
    recordNameUncertainty(state, projectEntries, node, inScope),
  );
  nodes.forEach((node, index) => {
    const rawSymbol = symbols[index];
    recordNamespaceUse(state, project, node, rawSymbol, inScope);
    referenceNamespaces(project, node, rawSymbol).forEach((namespace) => {
      const entries = new Set([
        ...references.symbols[index].flatMap((symbol) => [
          ...matchingAliasEntries(project, symbol, namespace, state),
        ]),
        ...surfaceEntriesForNode(state, project, node, namespace, rawSymbol),
      ]);
      entries.forEach((entry) => {
        const viaContract =
          entry.resolved.optionalContractDeclarations.length > 0 &&
          !matchesDirectTarget(project, references.symbols[index], namespace, state, entry);
        recordSymbolUse(root, state, project, entry, node, namespace, viaContract, rawSymbol);
      });
      if (namespace === "value" && !(isDeclaration(node.parent) && node.parent.name === node)) {
        collectStructuralAccessSite(state, project, projectEntries, node, entries);
      }
    });
  });
};

const scanSymbolUseProjects = (root, state, projects, names) => {
  const scannedFiles = new Set();
  for (const project of projects) {
    for (const sourceFile of projectSourceFiles(project)) {
      const fileIdentity = sourceFileIdentity(sourceFile);
      const inScope = isFileInScope(state, fileIdentity);
      scannedFiles.add(fileIdentity);
      scanSymbolUseFile(root, state, project, sourceFile, names, inScope);
    }
  }
  return scannedFiles.size;
};

const batchSymbolUseEvidence = (
  root,
  resolvedQueries,
  scanProjects,
  evidenceLimit,
  scopeFileIdentities,
  hiddenUses,
  lexicalModule,
) => {
  const state = {
    ...symbolUseBatchState(resolvedQueries, evidenceLimit, scopeFileIdentities),
    hiddenUses,
    lexicalModule,
    moduleIdentityOf: (project, specifier) =>
      moduleIdentityForSpecifier(lexicalModule, project, specifier),
  };
  resolvedQueries.forEach((entry) => registerSymbolTargets(root, state, entry));
  const names = referenceNames(scanProjects, [...state.candidateNames, ...state.targetNames]);
  const sourceScanCount = scanSymbolUseProjects(root, state, scanProjects, names);
  resolveStructuralMemberUses(root, state, location);
  recordDeclarationEmitUses(root, scanProjects, state, resolvedQueries, location);
  applyDeferredErrorTypedMemberReads(state);
  return {
    evidenceByQuery: state.evidenceByQuery,
    totalByQuery: state.totalByQuery,
    directFilesByQuery: state.directFilesByQuery,
    aliasHopTotalByQuery: state.aliasHopTotalByQuery,
    contractRelationsByQuery: state.contractRelationsByQuery,
    uncertaintiesByQuery: state.uncertaintiesByQuery,
    outOfScopeUncertaintiesByQuery: state.outOfScopeUncertaintiesByQuery,
    hiddenUses,
    sourceScanCount,
  };
};

const selectProjectForSymbol = (snapshot, explicitProjects, absolutePath, allowDefaultFallback) => {
  if (allowDefaultFallback) {
    const defaultProject = snapshot.getDefaultProjectForFile(absolutePath);
    if (
      defaultProject &&
      !isInferredProject(defaultProject) &&
      defaultProject.program.getSourceFile(absolutePath)
    ) {
      return defaultProject;
    }
    return (
      explicitProjects.find((project) => project.program.getSourceFile(absolutePath)) ??
      defaultProject
    );
  }
  return explicitProjects.find((project) => project.program.getSourceFile(absolutePath));
};

const symbolResolutionError = (query, reasonCode, action, projects = [], failedProjects = []) => ({
  error: unavailable(query, reasonCode, action, projects, failedProjects),
});

const isCompleteProjectState = (state) => state?.status === "complete";
const owningProjectContexts = (statesByProject, absolutePath) => {
  const identity = canonicalFileIdentity(absolutePath);
  return ownerStates({ identity, fileName: absolutePath }, [...statesByProject.values()]).map(
    (state) => ({ project: state.project, state }),
  );
};
const loadingProjectContexts = (statesByProject, absolutePath) => {
  const identity = canonicalFileIdentity(absolutePath);
  return loadingStates({ identity, fileName: absolutePath }, [...statesByProject.values()]).map(
    (state) => ({ project: state.project, state }),
  );
};

const selectSymbolContext = (
  snapshot,
  explicitProjects,
  statesByProject,
  query,
  allowDefaultFallback,
) => {
  let owners = owningProjectContexts(statesByProject, query.symbol.absolutePath);
  let loaders = loadingProjectContexts(statesByProject, query.symbol.absolutePath);
  if (owners.length === 0) {
    const fallback = selectProjectForSymbol(
      snapshot,
      explicitProjects,
      query.symbol.absolutePath,
      allowDefaultFallback,
    );
    const fallbackState = statesByProject.get(fallback);
    if (fallback && fallbackState) {
      owners = [{ project: fallback, state: fallbackState }];
      if (!loaders.some(({ project }) => project === fallback)) {
        loaders = [...loaders, { project: fallback, state: fallbackState }];
      }
    }
  }
  if (!isSupportedSemanticQuery(query) || !DECLARATION_KINDS.has(query.symbol.declarationKind)) {
    return symbolResolutionError(
      query,
      "unsupported-syntax",
      "Use a supported TypeScript or JavaScript declaration or retain the syntactic finding.",
      ownerConfigs(owners),
    );
  }
  if (owners.length === 0) {
    return symbolResolutionError(
      query,
      "no-project",
      "Pass a tsconfig containing the declaration with --type-aware-project.",
    );
  }
  const completeOwners = owners.filter(({ state }) => isCompleteProjectState(state));
  const incompleteOwners = owners.filter(({ state }) => !isCompleteProjectState(state));
  const completeLoadingProjects = new Set(
    loaders.filter(({ state }) => isCompleteProjectState(state)).map(({ project }) => project),
  );
  const incompleteLoaderCount = loaders.filter(
    ({ state }) => !isCompleteProjectState(state),
  ).length;
  if (completeOwners.length === 0) {
    const selectedOwner = [...owners].toSorted((left, right) =>
      compareOmissions(
        { reason_code: projectStateReason(left.state) },
        { reason_code: projectStateReason(right.state) },
      ),
    )[0];
    const reasonCode = projectStateReason(selectedOwner.state);
    return {
      ...selectedOwner,
      incompleteOwners,
      ...symbolResolutionError(
        query,
        reasonCode,
        actionForReason(reasonCode),
        ownerConfigs(owners),
      ),
    };
  }
  return {
    owners,
    completeOwners,
    incompleteOwners,
    completeLoadingProjects,
    incompleteLoaderCount,
  };
};

const resolvedAnchorTarget = (project, anchor, requestedSymbol) => {
  if (!anchor) return undefined;
  if (!isExportAnchor(anchor)) {
    return declarationNamespaces(anchor).has(requestedSymbol.namespace)
      ? { declaration: anchor, namespace: requestedSymbol.namespace }
      : undefined;
  }
  const checkerSymbol = project.checker.getSymbolAtLocation(anchor.name);
  const declarations = declarationsForSymbol(project, resolveAlias(project.checker, checkerSymbol));
  const exact = declarations.find((node) =>
    declarationNamespaces(node).has(requestedSymbol.namespace),
  );
  if (exact) return { declaration: exact, namespace: requestedSymbol.namespace };
  if (requestedSymbol.declarationKind !== "export") return undefined;
  const fallback = declarations
    .flatMap((declaration) =>
      [...declarationNamespaces(declaration)].map((namespace) => ({ declaration, namespace })),
    )
    .toSorted((left, right) =>
      compareText(
        stableDeclarationKey(left.declaration, left.namespace),
        stableDeclarationKey(right.declaration, right.namespace),
      ),
    )[0];
  return fallback;
};

const requiresExportIndex = (symbol) =>
  symbol.declarationKind === "export" || symbol.exportedName !== symbol.localName;

const exportAliasMatches = (project, symbol, target) => {
  if (!target) return false;
  if (!requiresExportIndex(symbol)) return true;
  const candidateKey = stableDeclarationKey(target.declaration, target.namespace);
  return projectExportIndex(project).has(`${symbol.exportedName}\0${candidateKey}`);
};

const symbolQueryAnchor = (project, query) => {
  const sourceFile =
    loadedSources(project).get(canonicalFileIdentity(query.symbol.absolutePath)) ??
    project.program.getSourceFile(query.symbol.absolutePath);
  return sourceFile ? findDeclaration(sourceFile, query.symbol) : undefined;
};

const symbolQueryResolved = (project, symbol, anchor, target) =>
  Boolean(anchor) && exportAliasMatches(project, symbol, target);

const modifierNamed = (node, name) =>
  Boolean(node?.modifiers?.some((modifier) => modifier.getText(node.getSourceFile()) === name));

const hasDecorator = (node) =>
  Boolean(node?.decorators?.length) ||
  Boolean(node?.modifiers?.some((modifier) => isDecorator(modifier)));

const sameNamedMemberCount = (declaration) => {
  const owner = ownerDeclaration(declaration);
  const name = declarationName(declaration);
  return owner?.members?.filter((member) => declarationName(member) === name).length ?? 0;
};

const heritageRelation = (clause, declaration) => {
  const text = clause.getText(clause.getSourceFile());
  if (text.startsWith("implements")) return "interface-implementation";
  if (modifierNamed(declaration, "abstract")) return "abstract-implementation";
  return "override";
};

const contractRelationsFor = (root, project, declaration, memberName) => {
  const owner = ownerDeclaration(declaration);
  if (
    !owner ||
    (!isClassDeclaration(owner) && !isClassExpression(owner)) ||
    modifierNamed(declaration, "static")
  ) {
    return { relations: [], optionalContractDeclarations: [] };
  }
  const relations = [];
  const optionalContractDeclarations = [];
  const visitedOwners = new Set();
  for (const clause of owner.heritageClauses ?? []) {
    for (const heritageType of clause.types ?? []) {
      const type = project.checker.getTypeAtLocation(heritageType);
      const symbol = project.checker
        .getPropertiesOfType(type)
        .find((property) => property.name === memberName);
      if (!symbol) continue;
      for (const contractDeclaration of declarationsForSymbol(project, symbol)) {
        const optional = optionalContractDeclaration(symbol, contractDeclaration);
        const relation = optional
          ? optionalContractRelation(project, contractDeclaration)
          : heritageRelation(clause, contractDeclaration);
        relations.push({
          relation,
          declaration: stableSymbolIdentity(root, contractDeclaration, "value", memberName),
          optional,
        });
        if (relation === "optional-contract") {
          collectOptionalContractDeclarations(
            project,
            heritageType,
            contractDeclaration,
            memberName,
            optionalContractDeclarations,
            visitedOwners,
          );
        }
      }
    }
  }
  return { relations: uniqueSorted(relations), optionalContractDeclarations };
};

const resolvedOwnerContext = (query, owner) => {
  const anchor = symbolQueryAnchor(owner.project, query);
  const target = resolvedAnchorTarget(owner.project, anchor, query.symbol);
  return symbolQueryResolved(owner.project, query.symbol, anchor, target)
    ? { ...owner, anchor, ...target }
    : undefined;
};

const resolvedIdentityKey = (context) =>
  stableDeclarationKey(context.declaration, context.namespace);

const resolutionOmissions = (
  incompleteLoaderCount,
  completeOwners,
  resolvedOwners,
  identityCount,
) => [
  {
    reason_code: "incomplete-project-coverage",
    count: incompleteLoaderCount,
  },
  {
    reason_code: "unknown-symbol",
    count: completeOwners.length - resolvedOwners.length,
  },
  {
    reason_code: "ambiguous-project",
    count: Math.max(0, identityCount - 1),
  },
];

const resolveSymbolQuery = (
  root,
  snapshot,
  explicitProjects,
  statesByProject,
  query,
  allowDefaultFallback,
) => {
  const context = selectSymbolContext(
    snapshot,
    explicitProjects,
    statesByProject,
    query,
    allowDefaultFallback,
  );
  if (context.error) return context;
  const ownerContexts = [];
  const failedOwners = [];
  for (const owner of context.completeOwners) {
    const resolvedOwner = resolvedOwnerContext(query, owner);
    if (resolvedOwner) ownerContexts.push(resolvedOwner);
    else failedOwners.push(owner);
  }
  if (ownerContexts.length === 0) {
    return {
      ...context.completeOwners[0],
      failedOwners,
      incompleteOwners: context.incompleteOwners,
      ...symbolResolutionError(
        query,
        "unknown-symbol",
        "Refresh the syntactic result and retry with its exact declaration identity.",
        ownerConfigs(context.owners),
        ownerConfigs(failedOwners),
      ),
    };
  }
  const identityCount = new Set(ownerContexts.map(resolvedIdentityKey)).size;
  const primary = ownerContexts[0];
  const contractEvidence = ownerContexts.map(({ project, declaration }) =>
    contractRelationsFor(root, project, declaration, query.symbol.localName),
  );
  const contractRelations = uniqueSorted(contractEvidence.flatMap(({ relations }) => relations));
  const optionalContractDeclarations = contractEvidence.flatMap(
    ({ optionalContractDeclarations: declarations }) => declarations,
  );
  const frameworkContractEvidence = ownerContexts.map(({ project, declaration }) =>
    frameworkContractRelationsFor(
      root,
      project,
      declaration,
      query.frameworkContracts ?? [],
      query.symbol.localName,
    ),
  );
  const frameworkContractRelations = uniqueSorted(
    frameworkContractEvidence.flatMap(({ relations }) => relations),
  );
  const declarationOwnerNode = ownerDeclaration(primary.declaration);
  const declarationUncertainties = new Set();
  if (frameworkContractEvidence.some(({ provenanceUnknown }) => provenanceUnknown)) {
    declarationUncertainties.add("framework-contract-provenance");
  }
  if (hasDecorator(primary.declaration) || hasDecorator(declarationOwnerNode)) {
    declarationUncertainties.add("decorated-declaration");
  }
  if (primary.declaration.name && !isIdentifier(primary.declaration.name)) {
    declarationUncertainties.add("dynamic-member-access");
  }
  if (contractRelations.some((relation) => relation.relation === "optional-contract")) {
    declarationUncertainties.add("optional-contract");
  }
  if (accessorPairExists(primary.declaration)) {
    declarationUncertainties.add("accessor-pair");
  }
  if (sameNamedMemberCount(primary.declaration) > 1 && !accessorPairExists(primary.declaration)) {
    declarationUncertainties.add("overload-set");
  }
  const editBlockers = new Set();
  if (hasAttachedComment(primary.project, primary.declaration, primary.anchor)) {
    editBlockers.add("attached-comment");
  }
  if (modifierNamed(primary.declaration, "abstract")) {
    declarationUncertainties.add("abstract-declaration");
  }
  return {
    ...primary,
    ownerContexts,
    failedOwners,
    incompleteOwners: context.incompleteOwners,
    completeLoadingProjects: context.completeLoadingProjects,
    owningProjects: ownerConfigs(context.owners),
    failedProjects: ownerConfigs(failedOwners),
    contractRelations,
    optionalContractDeclarations,
    frameworkContractRelations,
    declarationUncertainties,
    editBlockers: [...editBlockers].toSorted(compareText),
    editGuard: declarationEditGuard(primary.declaration),
    omissions: resolutionOmissions(
      context.incompleteLoaderCount,
      context.completeOwners,
      ownerContexts,
      identityCount,
    ),
  };
};

const analyzeSymbolUse = (
  root,
  query,
  resolved,
  evidenceLimit,
  evidence,
  totalEvidenceCount,
  batchUncertainties,
  batchOutOfScopeUncertainties,
  hiddenUses,
) => {
  const uncertainties = new Set([...resolved.declarationUncertainties, ...batchUncertainties]);
  const requiredContracts = resolved.contractRelations.filter(
    (relation) => relation.relation !== "optional-contract",
  );
  const frameworkContracts = resolved.frameworkContractRelations;
  if (totalEvidenceCount > 0 || requiredContracts.length > 0 || frameworkContracts.length > 0) {
    uncertainties.delete("optional-contract");
  }
  const omissions = [
    ...resolved.omissions,
    ...[...uncertainties].map((reason_code) => ({ reason_code, count: 1 })),
  ];
  const isNegative =
    totalEvidenceCount === 0 && requiredContracts.length === 0 && frameworkContracts.length === 0;
  const hidden = isNegative
    ? hiddenUses.negativeEvidence(query, resolved)
    : { inputGaps: [], editBlockers: [] };
  const editBlockers = mergeOutOfScopeEditBlockers(
    [...resolved.editBlockers, ...hidden.editBlockers],
    uncertainties,
    batchOutOfScopeUncertainties,
    compareText,
  );
  const closedWorldEligible = isNegative && omissions.every((omission) => omission.count === 0);
  const assertion =
    totalEvidenceCount > 0
      ? "confirmed-used"
      : requiredContracts.length > 0 || frameworkContracts.length > 0
        ? "contract-preserved"
        : closedWorldEligible
          ? "confirmed-no-static-references"
          : "no-confirmed-use";
  return boundedResult({
    query,
    assertion,
    evidence,
    evidenceLimit,
    totalEvidenceCount,
    omissions,
    // A capped use keeps one item per file. A negative assertion needs every reference.
    evidenceLimitIsGap: assertion !== "confirmed-used",
    inputGaps: hidden.inputGaps,
    projects: resolved.owningProjects,
    failedProjects: resolved.failedProjects,
    data: {
      symbol: semanticQueryIdentity(root, query, resolved),
      selected_project: resolved.state.config,
      owning_projects: resolved.owningProjects,
      total_reference_count: totalEvidenceCount,
      contract_relations: resolved.contractRelations,
      framework_contract_relations: frameworkContracts,
      closed_world_eligible: closedWorldEligible,
      edit_guard: resolved.editGuard,
      edit_blockers: editBlockers,
    },
  });
};

const analyzeSymbolTrace = (
  root,
  query,
  resolved,
  evidenceLimit,
  references,
  totalReferenceCount,
  totalAliasHopCount,
) => {
  const declaration = {
    ...location(root, resolved.declaration),
    role: "declaration",
    source: "checker",
  };
  const aliasHops = references
    .flatMap((entry) => entry.via)
    .toSorted((left, right) => compareText(JSON.stringify(left), JSON.stringify(right)));
  return boundedResult({
    query,
    assertion: totalReferenceCount > 0 ? "references-found" : "no-references-found",
    evidence: [declaration, ...references],
    evidenceLimit,
    totalEvidenceCount: totalReferenceCount + 1,
    data: {
      symbol: semanticQueryIdentity(root, query, resolved),
      selected_project: resolved.state.config,
      alias_hops: aliasHops.slice(0, evidenceLimit),
      total_alias_hop_count: totalAliasHopCount,
      checker_evidence_count: totalReferenceCount,
      graph_evidence_count: totalAliasHopCount,
    },
  });
};

// Only an owner project of an entry point makes the entries of that entry point.
const ownedApiEntries = (root, project, graph, ownership) =>
  graph.exports.flatMap((exported) => {
    const indexes = ownedEntryPointIndexes(
      ownership,
      project,
      sourceFileIdentity(exported.entryPoint),
    );
    if (indexes.length === 0) return [];
    return [
      {
        ...publicApiEntry(root, project, graph.edges, exported),
        entry_point_indexes: indexes,
      },
    ];
  });

const readyProjectStates = (query, states) => {
  const ready = states.filter((state) => state.status === "complete");
  if (ready.length > 0) return { ready };
  const reasonCode = unavailableProjectReason(states);
  return {
    error: unavailable(query, reasonCode, actionForReason(reasonCode)),
  };
};

const graphCollection = () => ({
  exports: [],
  entries: [],
  leaks: [],
  edges: [],
  untypedExports: new Set(),
  resolvedEntryPoints: new Set(),
});

const collectApiSurfaceGraph = (root, query, ready, ownership) => {
  const collected = graphCollection();
  ready.forEach((state) => {
    const entryPoints = discoverEntryPoints(root, state.project, query.entryPoints);
    entryPoints.forEach((entryPoint) =>
      collected.resolvedEntryPoints.add(sourceFileIdentity(entryPoint)),
    );
    // Discovery of this project can miss an entry point that it owns.
    const owned = ownedEntrySources(ownership, state.project).filter(
      (sourceFile) => !entryPoints.includes(sourceFile),
    );
    const graph = publicApiGraph(root, state.project, [...entryPoints, ...owned]);
    collected.exports.push(
      ...graph.exports.map((entry) =>
        stableSymbolIdentity(root, entry.declaration, entry.namespace, entry.exportedName),
      ),
    );
    collected.entries.push(...ownedApiEntries(root, state.project, graph, ownership));
    collected.leaks.push(...graph.leaks);
    collected.edges.push(...graph.edges);
    graph.untypedExports.forEach((key) => collected.untypedExports.add(key));
  });
  return collected;
};

const missingEntryPoints = (query, resolvedEntryPoints) =>
  query.entryPoints.filter(
    (entryPoint) => !resolvedEntryPoints.has(canonicalFileIdentity(entryPoint.absolutePath)),
  ).length;

const boundedApiEntries = (entries, evidenceLimit) => {
  let omissionCount = 0;
  const bounded = entries.slice(0, evidenceLimit).map((entry) => {
    omissionCount += Math.max(0, entry.referenced_types.length - evidenceLimit);
    return {
      ...entry,
      referenced_types: entry.referenced_types.slice(0, evidenceLimit),
      total_referenced_type_count: entry.referenced_types.length,
    };
  });
  return { bounded, omissionCount };
};

const apiEvidenceOmissionCount = (collections, evidenceLimit, nestedCount) =>
  collections.reduce(
    (count, entries) => count + Math.max(0, entries.length - evidenceLimit),
    nestedCount,
  );

const apiEvidence = (leaks, edges) => (leaks.length > 0 ? leaks : edges);
const apiAssertion = (leaks) => (leaks.length > 0 ? "leak-confirmed" : "no-leak-confirmed");
const apiConfirmationComplete = (unavailableCount, missingCount) =>
  unavailableCount === 0 && missingCount === 0;

const analyzeApiSurface = (root, query, states, evidenceLimit) => {
  const readiness = readyProjectStates(query, states);
  const ownership = apiSurfaceEntryPoints(root, query, states, discoverEntryPoints);
  if (readiness.error) return withEntryPointRows(readiness.error, ownership);
  const collected = collectApiSurfaceGraph(root, query, readiness.ready, ownership);
  const orderedExports = uniqueSorted(collected.exports);
  const orderedEntries = uniqueSorted(joinEntries(collected.entries));
  const orderedLeaks = uniqueSorted(collected.leaks);
  const orderedEdges = uniqueSorted(collected.edges);
  const missingEntryPointCount = missingEntryPoints(query, collected.resolvedEntryPoints);
  const confirmedCandidateIds = confirmedPrivateLeakIds(query, orderedLeaks);
  const unavailableProjectCount = states.length - readiness.ready.length;
  const boundedEntries = boundedApiEntries(orderedEntries, evidenceLimit);
  const omissionCount = apiEvidenceOmissionCount(
    [orderedExports, orderedEntries, orderedLeaks, orderedEdges],
    evidenceLimit,
    boundedEntries.omissionCount,
  );
  return boundedResult({
    query,
    assertion: apiAssertion(orderedLeaks),
    inputGaps: signatureInputGaps(collected.untypedExports),
    evidence: apiEvidence(orderedLeaks, orderedEdges),
    evidenceLimit,
    data: {
      entry_points: entryPointItems(ownership, orderedEntries),
      exports: orderedExports.slice(0, evidenceLimit),
      total_export_count: orderedExports.length,
      entries: boundedEntries.bounded,
      total_entry_count: orderedEntries.length,
      leaks: orderedLeaks.slice(0, evidenceLimit),
      private_leak_confirmation: {
        requested_candidate_count: query.privateLeakCandidates.length,
        confirmation_complete: apiConfirmationComplete(
          unavailableProjectCount,
          missingEntryPointCount,
        ),
        confirmed_candidate_ids: confirmedCandidateIds,
      },
      total_leak_count: orderedLeaks.length,
      public_signature_edges: orderedEdges.slice(0, evidenceLimit),
      total_public_signature_edge_count: orderedEdges.length,
    },
    omissions: [
      {
        reason_code: "evidence-limit",
        count: omissionCount,
      },
      ...unavailableProjectOmissions(states),
      { reason_code: "unknown-entry-point", count: missingEntryPointCount },
    ],
  });
};

// An unavailable api-surface result still reports each entry point.
const withEntryPointRows = (result, ownership) => ({
  ...result,
  data: { entry_points: entryPointItems(ownership, []) },
});

const emptyQueryResult = (root, query, result) =>
  query.operation === "api-surface"
    ? withEntryPointRows(result, apiSurfaceEntryPoints(root, query, [], discoverEntryPoints))
    : result;

const emptyProjectWarnings = (projects, warnings) => {
  if (warnings.length > 0 || !projectsNamed(projects)) return warnings;
  if (projects.length === 0) {
    return [
      "Explicit project selection matched no TypeScript projects inside the project root. Select a tsconfig inside the project root.",
    ];
  }
  const names = projects.map((project) => project.path).join(", ");
  return [
    `Explicit project selection (${names}) matched no TypeScript projects with source files. Select a tsconfig that includes project source files.`,
  ];
};

const emptySemanticAnalysis = (root, queries, projects = [], warnings = []) => {
  const noProjectAction = projectsNamed(projects)
    ? "Select a leaf tsconfig that includes source files inside the project root and retry."
    : "Pass an explicit tsconfig with --type-aware-project and retry.";
  return {
    selectedTsconfigs: [],
    projectResults: [],
    results: queries.map((query) =>
      emptyQueryResult(
        root,
        query,
        unavailable(
          query,
          isSupportedSemanticQuery(query) ? "no-project" : "unsupported-syntax",
          isSupportedSemanticQuery(query)
            ? noProjectAction
            : "Use a supported TypeScript or JavaScript declaration or retain the syntactic finding.",
        ),
      ),
    ),
    phaseTimings: { project_setup: 0, diagnostics: 0, semantic_queries: 0 },
    warnings: emptyProjectWarnings(projects, warnings),
  };
};

const resolveSemanticQueries = ({
  root,
  snapshot,
  explicitProjects,
  statesByProject,
  queries,
  allowDefaultFallback,
}) => {
  const resolvedByQuery = new Map();
  for (const query of queries) {
    if (!query.symbol) continue;
    resolvedByQuery.set(
      query.id,
      resolveSymbolQuery(
        root,
        snapshot,
        explicitProjects,
        statesByProject,
        query,
        allowDefaultFallback,
      ),
    );
  }
  return resolvedByQuery;
};

const runSymbolUseBatch = (
  root,
  queries,
  resolvedByQuery,
  semanticProjects,
  evidenceLimit,
  scopeFileIdentities,
  hiddenUses,
  lexicalModule,
) => {
  const resolvedSymbolUses = queries
    .filter((query) => query.symbol)
    .flatMap((query) => {
      const resolved = resolvedByQuery.get(query.id);
      return resolved?.error ? [] : [{ query, resolved }];
    });
  if (resolvedSymbolUses.length === 0) {
    return {
      evidenceByQuery: new Map(),
      totalByQuery: new Map(),
      directFilesByQuery: new Map(),
      aliasHopTotalByQuery: new Map(),
      contractRelationsByQuery: new Map(),
      uncertaintiesByQuery: new Map(),
      outOfScopeUncertaintiesByQuery: new Map(),
      sourceScanCount: 0,
    };
  }
  return batchSymbolUseEvidence(
    root,
    resolvedSymbolUses,
    semanticProjects,
    evidenceLimit,
    scopeFileIdentities,
    hiddenUses,
    lexicalModule,
  );
};

const analyzeGraphSemanticQuery = (root, query, graphStates, evidenceLimit) => {
  if (query.operation === "api-surface") {
    return analyzeApiSurface(root, query, graphStates, query.evidenceLimit ?? evidenceLimit);
  }
  return analyzeTypeCoupling(
    { root, query, states: graphStates, evidenceLimit: query.evidenceLimit ?? evidenceLimit },
    {
      boundedResult,
      discoverEntryPoints,
      missingEntryPoints,
      publicApiGraph,
      readyProjectStates,
      unavailableProjectOmissions,
      uniqueSorted,
    },
  );
};

const analyzeSymbolUseQuery = (root, query, resolved, evidenceLimit, symbolUseBatch) => {
  const evidence = symbolUseBatch.evidenceByQuery.get(query.id);
  const total = symbolUseBatch.totalByQuery.get(query.id);
  return analyzeSymbolUse(
    root,
    query,
    resolved,
    evidenceLimit,
    evidence === undefined ? [] : evidence,
    total === undefined ? 0 : total,
    symbolUseBatch.uncertaintiesByQuery.get(query.id) ?? new Set(),
    symbolUseBatch.outOfScopeUncertaintiesByQuery.get(query.id) ?? new Set(),
    symbolUseBatch.hiddenUses,
  );
};

const analyzeResolvedSemanticQuery = ({
  root,
  query,
  resolved,
  evidenceLimit,
  symbolUseBatch,
  semanticProjects,
}) => {
  if (resolved.error) return resolved.error;
  if (query.operation === "symbol-use") {
    return analyzeSymbolUseQuery(root, query, resolved, evidenceLimit, symbolUseBatch);
  }
  const references = symbolUseBatch.evidenceByQuery.get(query.id) ?? [];
  const totalReferenceCount = symbolUseBatch.totalByQuery.get(query.id) ?? 0;
  if (query.operation === "symbol-trace") {
    return analyzeSymbolTrace(
      root,
      query,
      resolved,
      evidenceLimit,
      references,
      totalReferenceCount,
      symbolUseBatch.aliasHopTotalByQuery.get(query.id) ?? 0,
    );
  }
  return analyzeSymbolImpact(
    {
      root,
      query,
      resolved,
      evidenceLimit,
      scanProjects: semanticProjects,
      directReferenceFiles: symbolUseBatch.directFilesByQuery.get(query.id) ?? new Set(),
    },
    { boundedResult },
  );
};

const analyzeSemanticQuery = (context, query) => {
  if (query.operation === "api-surface" || query.operation === "type-coupling") {
    return analyzeGraphSemanticQuery(
      context.root,
      query,
      context.graphStates,
      context.evidenceLimit,
    );
  }
  return analyzeResolvedSemanticQuery({
    ...context,
    query,
    resolved: context.resolvedByQuery.get(query.id),
  });
};

const emptyRequestedAnalysis = () => ({
  selectedTsconfigs: [],
  projectResults: [],
  results: [],
  phaseTimings: { project_setup: 0, diagnostics: 0, semantic_queries: 0 },
  warnings: [],
});

const semanticProjectSelection = (snapshot, openProjects, openFiles, allowDefaultFallback) => {
  const openedProjects = openProjects
    .map((project) => snapshot.getProject(project))
    .filter(Boolean);
  const explicitProjects = allowDefaultFallback ? [] : openedProjects;
  if (!allowDefaultFallback && explicitProjects.length === 0)
    return { explicitProjects, selectedProjects: [] };
  const symbolProjects = openFiles
    .map((file) => selectProjectForSymbol(snapshot, openedProjects, file, allowDefaultFallback))
    .filter(Boolean);
  const selectedProjects = [
    ...new Set([...graphProjects(snapshot, explicitProjects), ...symbolProjects]),
  ];
  return { explicitProjects, selectedProjects };
};

const semanticSetup = (root, projects, queries, api, sessionState) => {
  const openFiles = semanticOpenFiles(queries);
  const openFileSet = new Set(openFiles);
  const newlyOpenedFiles = sessionState
    ? openFiles.filter((file) => !sessionState.openFiles.has(file))
    : openFiles;
  const closeFiles = sessionState
    ? [...sessionState.openFiles].filter((file) => !openFileSet.has(file))
    : [];
  const allowDefaultFallback = !projectsNamed(projects);
  api.startRevision?.();
  // A failure can leave some changes applied, so the checker and the session
  // state can differ until this update completes.
  if (sessionState) sessionState.tainted = true;
  const { snapshot, openProjects, openProjectSet, warnings } = openSemanticSnapshot({
    root,
    projects,
    newlyOpenedFiles,
    closeFiles,
    api,
    sessionState,
    allowDefaultFallback,
  });
  if (sessionState) {
    const previousSnapshot = sessionState.snapshot;
    sessionState.snapshot = snapshot;
    sessionState.openFiles = openFileSet;
    sessionState.openProjects = openProjectSet;
    sessionState.tainted = false;
    previousSnapshot?.dispose();
  }
  return {
    snapshot,
    openFiles,
    allowDefaultFallback,
    warnings,
    refusedFiles: () => api.refusedFiles?.() ?? [],
    oversizedFiles: () => api.oversizedFiles?.() ?? [],
    readScope: api.readScope,
    ...semanticProjectSelection(snapshot, openProjects, openFiles, allowDefaultFallback),
  };
};

const semanticStates = (root, projects, setup) => {
  const source = projects.length > 0 ? "explicit" : "auto";
  const options = {
    refusedFiles: setup.refusedFiles(),
    oversizedFiles: setup.oversizedFiles(),
    readScope: setup.readScope,
  };
  return setup.selectedProjects.map((project) => projectState(root, project, source, options));
};

const graphProjectStates = (states, explicitProjects) => {
  const explicitProjectSet = new Set(explicitProjects);
  if (explicitProjectSet.size === 0) return states;
  return states.filter((state) => explicitProjectSet.has(state.project));
};

const refusedWarnings = (root, { selectedProjects, refusedFiles }) =>
  refusedPackageWarnings(refusedPackageNames(root, selectedProjects, refusedFiles()));

const executeSemanticAnalysis = ({
  root,
  projects,
  queries,
  evidenceLimit,
  scopeFiles = null,
  setupStartedAt,
  setup,
}) => {
  if (setup.selectedProjects.length === 0) {
    const empty = emptySemanticAnalysis(root, queries, projects, setup.warnings);
    return { ...empty, warnings: [...empty.warnings, ...refusedWarnings(root, setup)] };
  }
  const projectSetupMs = performance.now() - setupStartedAt;
  const diagnosticsStartedAt = performance.now();
  const states = semanticStates(root, projects, setup);
  const diagnosticsMs = performance.now() - diagnosticsStartedAt;
  const statesByProject = new Map(states.map((state) => [state.project, state]));
  const graphStates = graphProjectStates(states, setup.explicitProjects);
  const queryStartedAt = performance.now();
  const resolvedByQuery = resolveSemanticQueries({
    root,
    snapshot: setup.snapshot,
    explicitProjects: setup.explicitProjects,
    statesByProject,
    queries,
    allowDefaultFallback: setup.allowDefaultFallback,
  });
  const semanticProjects = states
    .filter((state) => state.status === "complete")
    .toSorted((left, right) => compareText(left.config, right.config))
    .map((state) => state.project);
  const scopeFileIdentities =
    scopeFiles === null ? null : new Set(scopeFiles.map((file) => canonicalFileIdentity(file)));
  const symbolUseBatch = runSymbolUseBatch(
    root,
    queries,
    resolvedByQuery,
    semanticProjects,
    evidenceLimit,
    scopeFileIdentities,
    createHiddenUses(root, states),
    createLexicalModules(setup.readScope),
  );
  const context = {
    root,
    graphStates,
    evidenceLimit,
    resolvedByQuery,
    symbolUseBatch,
    semanticProjects,
  };
  const results = queries.map((query) => analyzeSemanticQuery(context, query));
  recordProjectOutcomes(queries, resolvedByQuery);
  recordProgramReuse(states, graphStates, queries, resolvedByQuery);
  const refused = refusedWarnings(root, setup);
  const unresolvedWarnings = unresolvedRequestWarnings(states);
  return {
    selectedTsconfigs: states.map((state) => state.config),
    projectResults: states.map(projectResult),
    results,
    phaseTimings: {
      project_setup: projectSetupMs,
      diagnostics: diagnosticsMs,
      semantic_queries: performance.now() - queryStartedAt,
    },
    warnings: [...setup.warnings, ...refused, ...unresolvedWarnings],
    sourceScanCount: symbolUseBatch.sourceScanCount,
    referenceScanCount: 0,
  };
};

const executeDisposableSemanticAnalysis = (input) => {
  try {
    return executeSemanticAnalysis(input);
  } finally {
    input.setup.snapshot.dispose();
  }
};

export const analyzeSemanticQueries = (
  { root, projects, queries, evidenceLimit, scopeFiles = null },
  { createApi = (cwd) => createBackendApi({ cwd }) } = {},
) => {
  if (queries.length === 0) return emptyRequestedAnalysis();
  resetFileIdentityCache();
  const setupStartedAt = performance.now();
  const api = createApi(root);
  try {
    return executeDisposableSemanticAnalysis({
      root,
      projects,
      queries,
      evidenceLimit,
      scopeFiles,
      setupStartedAt,
      setup: semanticSetup(root, projects, queries, api),
    });
  } finally {
    api.close();
  }
};

export const createSemanticSession = (
  root,
  { createApi = (cwd) => createBackendApi({ cwd }) } = {},
) => {
  let api = createApi(root);
  const state = {
    openFiles: new Set(),
    openProjects: new Set(),
    fileChanges: undefined,
    revision: 0,
    analyzed: false,
    closed: false,
    tainted: false,
    snapshot: undefined,
  };
  const closeApi = () => {
    try {
      state.snapshot?.dispose();
    } finally {
      state.snapshot = undefined;
      api.close();
    }
  };
  // A new checker reads each file again, so it needs no changes of earlier
  // revisions.
  const restart = () => {
    try {
      closeApi();
    } catch {
      // The checker that failed an update can also fail to close.
    }
    api = createApi(root);
    Object.assign(state, {
      openFiles: new Set(),
      openProjects: new Set(),
      analyzed: false,
      tainted: false,
    });
  };
  return {
    analyze(request, { revision, fileChanges: requestedChanges } = {}) {
      if (state.closed) throw new Error("semantic session is closed");
      if (request.root !== root) throw new Error("semantic session root mismatch");
      if (!Number.isSafeInteger(revision) || revision <= state.revision) {
        throw new Error("semantic session revision must increase");
      }
      const isRestart = state.tainted;
      if (isRestart) restart();
      const fileChanges = isRestart ? undefined : requestedChanges;
      state.fileChanges = fileChanges;
      resetFileIdentityCache();
      const setupStartedAt = performance.now();
      const result = executeSemanticAnalysis({
        root,
        projects: request.projects,
        queries: request.queries,
        evidenceLimit: request.evidenceLimit,
        scopeFiles: request.scopeFiles ?? null,
        setupStartedAt,
        setup: semanticSetup(root, request.projects, request.queries, api, state),
      });
      const invalidationKind = fileChanges?.invalidateAll
        ? "full"
        : fileChanges
          ? "incremental"
          : state.analyzed
            ? "none"
            : "full";
      result.projectResults = result.projectResults.map((project) => ({
        ...project,
        program_reused_from_previous_snapshot: state.analyzed && invalidationKind !== "full",
        snapshot_revision: revision,
        invalidation_kind: invalidationKind,
      }));
      state.revision = revision;
      state.analyzed = true;
      state.fileChanges = undefined;
      return result;
    },
    close() {
      if (state.closed) return;
      state.closed = true;
      closeApi();
    },
  };
};
