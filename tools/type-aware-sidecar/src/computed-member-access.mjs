import { SyntaxKind, ast, sync } from "./backend.mjs";
import { ownerDeclaration, projectSourceFiles } from "./semantic-identity.mjs";
import { patternOfKey, patternSourceType } from "./shorthand-references.mjs";
import { matchingSymbolEntries, recordSymbolUncertainty } from "./symbol-targets.mjs";

const { SignatureKind, SymbolFlags, TypeFlags } = sync;
const {
  isClassDeclaration,
  isClassExpression,
  isComputedPropertyName,
  isElementAccessExpression,
  isIdentifier,
  isIndexSignatureDeclaration,
  isStringLiteralLikeNode,
} = ast;

const NULLISH_OR_NEVER_FLAGS =
  TypeFlags.Null | TypeFlags.Undefined | TypeFlags.Void | TypeFlags.Never;
const UNTYPED_FLAGS = TypeFlags.Any | TypeFlags.Unknown;
const GENERIC_TYPE_FLAGS =
  TypeFlags.TypeParameter |
  TypeFlags.IndexedAccess |
  TypeFlags.Conditional |
  TypeFlags.Substitution;
const CONSTRAINED_TYPE_FLAGS = GENERIC_TYPE_FLAGS | TypeFlags.Index;
const STRING_LIKE_KEY_FLAGS =
  TypeFlags.String | TypeFlags.TemplateLiteral | TypeFlags.StringMapping;
const SYMBOL_KEY_FLAGS = TypeFlags.ESSymbol | TypeFlags.UniqueESSymbol;
const PRIMITIVE_FLAGS =
  TypeFlags.StringLike |
  TypeFlags.NumberLike |
  TypeFlags.BigIntLike |
  TypeFlags.BooleanLike |
  TypeFlags.ESSymbolLike;
const NUMERIC_INDEX_NAME = /^(0|[1-9]\d*)$/;
const MAX_TYPE_DEPTH = 8;
const MAX_UNION_MEMBERS = 64;

// Per-entry-set caches avoid re-inspecting repeated receiver types, owner
// types, or class index signatures across files in the same project.
const projectCachesByEntries = new WeakMap();

const projectCacheFor = (entries, project) => {
  let byProject = projectCachesByEntries.get(entries);
  if (!byProject) {
    byProject = new Map();
    projectCachesByEntries.set(entries, byProject);
  }
  let cache = byProject.get(project);
  if (!cache) {
    cache = {
      seenTypes: new Set(),
      seenOutOfScopeTypes: new Set(),
      ownerTypes: new Map(),
      ownerPropertyNames: new Map(),
      indexedOwners: null,
    };
    byProject.set(project, cache);
  }
  return cache;
};

const isComputedAccess = (node) =>
  isElementAccessExpression(node) &&
  node.argumentExpression !== undefined &&
  !isStringLiteralLikeNode(node.argumentExpression);

const isComputedKey = (node) =>
  isComputedPropertyName(node) && !isStringLiteralLikeNode(node.expression);

// `object[key]` and `const { [key]: value } = object` both read a member of
// `object` that the checker cannot name. A null type is an unknown receiver.
const computedReceiverType = (project, node) => {
  if (isComputedAccess(node)) return project.checker.getTypeAtLocation(node.expression);
  if (!isComputedKey(node)) return undefined;
  const pattern = patternOfKey(node.expression);
  if (!pattern) return undefined;
  return patternSourceType(project, pattern) ?? null;
};

const typeMembers = (type) => {
  try {
    return type.getTypes?.() ?? [];
  } catch {
    return [];
  }
};

// TypeScript allows any class instance or constructor to be assigned to
// `{ [key: string]: any }` (including `Record<string, any>`), and any class
// with matching named properties to `{ prop: T; [key: string]: any }`.
const isAnyStringIndexInfo = (info) =>
  ((info.keyType?.flags ?? 0) & TypeFlags.String) !== 0 &&
  ((info.valueType?.flags ?? 0) & TypeFlags.Any) !== 0;

const containsGenericType = (type, seen = new Set(), depth = 0) => {
  if (!type || depth > MAX_TYPE_DEPTH || seen.has(type)) return false;
  if ((type.flags & GENERIC_TYPE_FLAGS) !== 0) return true;
  if ((type.flags & (TypeFlags.Union | TypeFlags.Intersection)) !== 0) {
    seen.add(type);
    return typeMembers(type).some((member) => containsGenericType(member, seen, depth + 1));
  }
  return false;
};

const inspectReceiverType = (project, type, result, seen = new Set(), depth = 0) => {
  if (result.unknown) return;
  if (!type || type.flags === 0 || type.isErrorType?.() || (type.flags & UNTYPED_FLAGS) !== 0) {
    result.unknown = true;
    return;
  }
  if ((type.flags & NULLISH_OR_NEVER_FLAGS) !== 0) return;
  if (seen.has(type)) return;
  if (depth > MAX_TYPE_DEPTH) {
    result.unknown = true;
    return;
  }
  seen.add(type);

  if ((type.flags & TypeFlags.Union) !== 0) {
    const members = typeMembers(type);
    if (members.length === 0 || members.length > MAX_UNION_MEMBERS) {
      result.unknown = true;
      return;
    }
    for (const member of members) {
      inspectReceiverType(project, member, result, seen, depth + 1);
      if (result.unknown) return;
    }
    return;
  }

  if ((type.flags & CONSTRAINED_TYPE_FLAGS) !== 0) {
    const constraint = project.checker.getBaseConstraintOfType(type);
    if (!constraint) {
      result.unknown = true;
      return;
    }
    if (constraint !== type) {
      inspectReceiverType(project, constraint, result, seen, depth + 1);
      return;
    }
  }

  const properties = project.checker.getPropertiesOfType(type);
  const indexInfos = project.checker.getIndexInfosOfType(type);
  if (indexInfos.some(isAnyStringIndexInfo)) {
    result.unknown = true;
    return;
  }
  if (properties.length > 0) {
    result.propertyBranches.push({ branchType: type, properties });
    if (indexInfos.length > 0) result.indexBranches.push({ type, indexInfos });
    return;
  }
  if (indexInfos.length === 0) {
    result.unknown = true;
    return;
  }
  result.indexBranches.push({ type, indexInfos });
};

const hasStaticModifier = (node) =>
  (node.modifiers ?? []).some((modifier) => modifier.kind === SyntaxKind.StaticKeyword);

const defaultExportSymbol = (project, owner) => {
  const fileSymbol = project.checker.getSymbolAtLocation(owner.getSourceFile());
  if (!fileSymbol) return undefined;
  return project.checker.getExportsOfModule(fileSymbol).find((symbol) => symbol.name === "default");
};

const ownerClassType = (project, owner, isStatic) => {
  if (owner.name) {
    const symbol = project.checker.getSymbolAtLocation(owner.name);
    if (!symbol) return null;
    return isStatic
      ? project.checker.getTypeOfSymbol(symbol)
      : project.checker.getDeclaredTypeOfSymbol(symbol);
  }
  const ctorType = project.checker.getTypeAtLocation(owner);
  if (isStatic) {
    if (
      ctorType &&
      (project.checker.getPropertiesOfType(ctorType).length > 0 ||
        project.checker.getIndexInfosOfType(ctorType).length > 0)
    ) {
      return ctorType;
    }
    const symbol = defaultExportSymbol(project, owner);
    return symbol ? project.checker.getTypeOfSymbol(symbol) : null;
  }
  const constructSig = ctorType
    ? project.checker.getSignaturesOfType(ctorType, SignatureKind.Construct)[0]
    : undefined;
  if (constructSig) return project.checker.getReturnTypeOfSignature(constructSig);
  const symbol = defaultExportSymbol(project, owner);
  return symbol ? project.checker.getDeclaredTypeOfSymbol(symbol) : null;
};

const cachedOwnerType = (cache, project, owner, isStatic) => {
  let byStatic = cache.ownerTypes.get(owner);
  if (!byStatic) {
    byStatic = new Map();
    cache.ownerTypes.set(owner, byStatic);
  }
  if (!byStatic.has(isStatic)) {
    byStatic.set(isStatic, ownerClassType(project, owner, isStatic));
  }
  return byStatic.get(isStatic);
};

const ownerTypeForEntry = (cache, entry, project) => {
  const context = entry.resolved.ownerContexts.find((item) => item.project === project);
  if (!context) return null;
  const owner = ownerDeclaration(context.declaration);
  if (!owner) return null;
  return cachedOwnerType(cache, project, owner, hasStaticModifier(context.declaration));
};

const collectIndexedClassesInNode = (node, out) => {
  if (isClassDeclaration(node) || isClassExpression(node)) {
    const indexMembers = (node.members ?? []).filter(isIndexSignatureDeclaration);
    if (indexMembers.length > 0) {
      out.push({
        owner: node,
        hasInstanceIndex: indexMembers.some((member) => !hasStaticModifier(member)),
        hasStaticIndex: indexMembers.some(hasStaticModifier),
      });
    }
  }
  node.forEachChild((child) => {
    collectIndexedClassesInNode(child, out);
    return undefined;
  });
};

// Collect both candidate classes that have an index signature directly and any
// project subclass that adds an index signature over inherited candidate members.
const indexedOwnersFor = (cache, entries, project, state) => {
  if (cache.indexedOwners !== null) return cache.indexedOwners;
  const groups = new Map();
  const seenOwners = new Set();

  for (const entry of entries) {
    const context = entry.resolved.ownerContexts.find((item) => item.project === project);
    if (!context) continue;
    const owner = ownerDeclaration(context.declaration);
    if (!owner) continue;
    const isStatic = hasStaticModifier(context.declaration);
    let byStatic = groups.get(owner);
    if (!byStatic) {
      byStatic = new Map();
      groups.set(owner, byStatic);
    }
    let group = byStatic.get(isStatic);
    if (!group) {
      group = new Set();
      byStatic.set(isStatic, group);
    }
    group.add(entry);
  }

  const indexed = [];
  for (const [owner, byStatic] of groups) {
    for (const [isStatic, ownerEntries] of byStatic) {
      const ownerType = cachedOwnerType(cache, project, owner, isStatic);
      if (ownerType) {
        const indexInfos = project.checker.getIndexInfosOfType(ownerType);
        if (indexInfos.length > 0) {
          seenOwners.add(ownerType.id ?? ownerType);
          indexed.push({ ownerType, indexInfos, entries: [...ownerEntries] });
        }
      } else if (owner.members?.some(isIndexSignatureDeclaration)) {
        indexed.push({ ownerType: null, indexInfos: [], entries: [...ownerEntries] });
      }
    }
  }

  const projectIndexedClasses = [];
  for (const sourceFile of projectSourceFiles(project)) {
    if (!sourceFile.text.includes("class") || !sourceFile.text.includes("[")) continue;
    collectIndexedClassesInNode(sourceFile, projectIndexedClasses);
  }

  for (const { owner, hasInstanceIndex, hasStaticIndex } of projectIndexedClasses) {
    for (const isStatic of [false, true]) {
      if (isStatic ? !hasStaticIndex : !hasInstanceIndex) continue;
      const ownerType = cachedOwnerType(cache, project, owner, isStatic);
      if (!ownerType) continue;
      const ownerKey = ownerType.id ?? ownerType;
      if (seenOwners.has(ownerKey)) continue;
      const indexInfos = project.checker.getIndexInfosOfType(ownerType);
      if (indexInfos.length === 0) continue;
      const reachable = new Set();
      for (const property of project.checker.getPropertiesOfType(ownerType)) {
        if (!state.candidateNames.has(property.name)) continue;
        for (const entry of matchingSymbolEntries(project, property, "value", state)) {
          if (entries.has(entry)) reachable.add(entry);
        }
      }
      if (reachable.size > 0) {
        seenOwners.add(ownerKey);
        indexed.push({ ownerType, indexInfos, entries: [...reachable] });
      }
    }
  }

  cache.indexedOwners = indexed;
  return indexed;
};

const isMemberAddressableByIndex = (entry, hasStringKey, hasNumberKey, hasSymbolKey) => {
  if (hasStringKey) return true;
  const declarationName = entry.resolved.declaration?.name;
  if (declarationName && !isIdentifier(declarationName)) return true;
  if (hasNumberKey) return NUMERIC_INDEX_NAME.test(entry.query.symbol.localName);
  return hasSymbolKey && false;
};

const compatibleIndexKeyKinds = (ownerInfo, receiverInfo) => {
  const ownerFlags = ownerInfo.keyType?.flags ?? 0;
  const receiverFlags = receiverInfo.keyType?.flags ?? 0;
  if ((ownerFlags & STRING_LIKE_KEY_FLAGS) !== 0 && (receiverFlags & STRING_LIKE_KEY_FLAGS) !== 0) {
    return true;
  }
  if ((ownerFlags & TypeFlags.Number) !== 0 && (receiverFlags & TypeFlags.Number) !== 0) {
    return true;
  }
  if ((ownerFlags & TypeFlags.String) !== 0 && (receiverFlags & TypeFlags.Number) !== 0) {
    return true;
  }
  return (ownerFlags & SYMBOL_KEY_FLAGS) !== 0 && (receiverFlags & SYMBOL_KEY_FLAGS) !== 0;
};

// `isTypeAssignableTo` compares uninstantiated type parameters strictly, so a
// concrete indexed class passed to `Record<string, T>` (or a generic indexed
// class passed to `Record<string, number>`) needs a fallback check.
const hasGenericCompatibleIndexInfo = (ownerInfos, receiverInfos) =>
  ownerInfos.some((ownerInfo) =>
    receiverInfos.some(
      (receiverInfo) =>
        compatibleIndexKeyKinds(ownerInfo, receiverInfo) &&
        (containsGenericType(ownerInfo.valueType) || containsGenericType(receiverInfo.valueType)),
    ),
  );

const propertyTypeContainsGeneric = (project, property) => {
  const propType = project.checker.getTypeOfSymbol(property);
  if (containsGenericType(propType)) return true;
  return project.checker
    .getSignaturesOfType(propType, SignatureKind.Call)
    .some((signature) => containsGenericType(project.checker.getReturnTypeOfSignature(signature)));
};

const cachedOwnerPropertyNames = (cache, project, ownerType) => {
  const key = ownerType.id ?? ownerType;
  let names = cache.ownerPropertyNames.get(key);
  if (!names) {
    names = new Set(
      project.checker.getPropertiesOfType(ownerType).map((property) => property.name),
    );
    cache.ownerPropertyNames.set(key, names);
  }
  return names;
};

const isGenericStructuralMatch = (cache, project, ownerType, branchType, branchProperties) => {
  if (
    (branchType.flags & PRIMITIVE_FLAGS) !== 0 ||
    project.checker.isArrayLikeType?.(branchType) ||
    project.checker.isTupleType?.(branchType)
  ) {
    return false;
  }
  const ownerNames = cachedOwnerPropertyNames(cache, project, ownerType);
  if (
    !branchProperties.every(
      (property) => (property.flags & SymbolFlags.Optional) !== 0 || ownerNames.has(property.name),
    )
  ) {
    return false;
  }
  if ((ownerType.getTypeParameters?.()?.length ?? 0) > 0 || containsGenericType(branchType)) {
    return true;
  }
  return branchProperties.some((property) => propertyTypeContainsGeneric(project, property));
};

const hasDynamicMemberAccess = (state, entry, inScope) =>
  state.uncertaintiesByQuery.get(entry.query.id).has("dynamic-member-access") ||
  (!inScope &&
    state.outOfScopeUncertaintiesByQuery.get(entry.query.id).has("dynamic-member-access"));

const markPropertyBranches = (state, project, entries, cache, propertyBranches, inScope) => {
  for (const { branchType, properties } of propertyBranches) {
    for (const property of properties) {
      if (!state.candidateNames.has(property.name)) continue;
      for (const entry of matchingSymbolEntries(project, property, "value", state)) {
        recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope);
      }
      const sameNameEntries = state.classMemberEntriesByName.get(property.name) ?? [];
      for (const entry of sameNameEntries) {
        if (!entries.has(entry)) continue;
        if (hasDynamicMemberAccess(state, entry, inScope)) continue;
        const ownerType = ownerTypeForEntry(cache, entry, project);
        if (!ownerType) continue;
        if (
          project.checker.isTypeAssignableTo(ownerType, branchType) ||
          isGenericStructuralMatch(cache, project, ownerType, branchType, properties)
        ) {
          recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope);
        }
      }
    }
  }
};

const markIndexBranches = (state, project, entries, cache, indexBranches, inScope) => {
  const indexedOwners = indexedOwnersFor(cache, entries, project, state);
  if (indexedOwners.length === 0) return;

  for (const { type: indexType, indexInfos: receiverInfos } of indexBranches) {
    const hasStringKey = receiverInfos.some(
      (info) => ((info.keyType?.flags ?? 0) & STRING_LIKE_KEY_FLAGS) !== 0,
    );
    const hasNumberKey = receiverInfos.some(
      (info) => ((info.keyType?.flags ?? 0) & TypeFlags.Number) !== 0,
    );
    const hasSymbolKey = receiverInfos.some(
      (info) => ((info.keyType?.flags ?? 0) & SYMBOL_KEY_FLAGS) !== 0,
    );

    for (const { ownerType, indexInfos: ownerInfos, entries: ownerEntries } of indexedOwners) {
      const pending = ownerEntries.filter(
        (entry) =>
          !hasDynamicMemberAccess(state, entry, inScope) &&
          isMemberAddressableByIndex(entry, hasStringKey, hasNumberKey, hasSymbolKey),
      );
      if (pending.length === 0) continue;
      if (
        !ownerType ||
        project.checker.isTypeAssignableTo(ownerType, indexType) ||
        hasGenericCompatibleIndexInfo(ownerInfos, receiverInfos)
      ) {
        pending.forEach((entry) =>
          recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope),
        );
      }
    }
  }
};

/**
 * Records a `dynamic-member-access` uncertainty for the class members that a
 * computed member access or a computed pattern key can read.
 */
export const recordComputedMemberAccess = (state, project, entries, node, inScope = true) => {
  if (entries.size === 0 || state.projectsWithUnknownDynamicAccess.has(project)) return;
  if (!inScope && state.projectsWithOutOfScopeUnknownDynamicAccess.has(project)) return;
  const receiverType = computedReceiverType(project, node);
  if (receiverType === undefined) return;
  if (receiverType === null) {
    entries.forEach((entry) =>
      recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope),
    );
    (inScope
      ? state.projectsWithUnknownDynamicAccess
      : state.projectsWithOutOfScopeUnknownDynamicAccess
    ).add(project);
    return;
  }

  const cache = projectCacheFor(entries, project);
  const typeKey = receiverType.id ?? receiverType;
  if (cache.seenTypes.has(typeKey)) return;
  if (!inScope && cache.seenOutOfScopeTypes.has(typeKey)) return;
  (inScope ? cache.seenTypes : cache.seenOutOfScopeTypes).add(typeKey);

  const inspection = { unknown: false, propertyBranches: [], indexBranches: [] };
  inspectReceiverType(project, receiverType, inspection);
  if (inspection.unknown) {
    entries.forEach((entry) =>
      recordSymbolUncertainty(state, entry, "dynamic-member-access", inScope),
    );
    (inScope
      ? state.projectsWithUnknownDynamicAccess
      : state.projectsWithOutOfScopeUnknownDynamicAccess
    ).add(project);
    return;
  }

  if (inspection.propertyBranches.length > 0) {
    markPropertyBranches(state, project, entries, cache, inspection.propertyBranches, inScope);
  }
  if (inspection.indexBranches.length > 0) {
    markIndexBranches(state, project, entries, cache, inspection.indexBranches, inScope);
  }
};
