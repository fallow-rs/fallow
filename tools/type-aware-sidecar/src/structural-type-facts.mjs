import { ast, sync, SyntaxKind } from "./backend.mjs";
import {
  declarationName,
  declarationsForSymbol,
  isProjectSource,
  ownerDeclaration,
  projectSourceFiles,
  stableDeclarationKey,
} from "./semantic-identity.mjs";

const { SignatureKind, SymbolFlags, TypeFlags } = sync;
const {
  isCallExpression,
  isClassDeclaration,
  isClassExpression,
  isGetAccessorDeclaration,
  isIdentifier,
  isInterfaceDeclaration,
  isMethodSignatureDeclaration,
  isObjectLiteralExpression,
  isPrivateIdentifier,
  isPropertyAccessExpression,
  isPropertySignatureDeclaration,
  isSetAccessorDeclaration,
  isTypeAliasDeclaration,
  isTypeLiteralNode,
} = ast;

export const MAX_ASSIGNABILITY_CHECKS_PER_PROJECT = 5_000;
export const MAX_CHECKER_CALLS_PER_PROJECT = 8_000;
export const MAX_TYPE_UNWRAP_DEPTH = 6;
export const MAX_PAIR_DEPTH = 3;
export const MAX_OBJECT_PAIR_PROPERTIES = 16;

export const CHECKER_FAILED = Symbol("checker-failed");

export const DISALLOWED_RECEIVER_FLAGS =
  TypeFlags.Any |
  TypeFlags.Unknown |
  TypeFlags.Never |
  TypeFlags.Void |
  TypeFlags.Null |
  TypeFlags.Undefined |
  TypeFlags.NonPrimitive |
  TypeFlags.StringLike |
  TypeFlags.NumberLike |
  TypeFlags.BigIntLike |
  TypeFlags.BooleanLike |
  TypeFlags.ESSymbolLike |
  TypeFlags.EnumLike;

const CONSTRAINT_TYPE_FLAGS =
  TypeFlags.TypeParameter |
  TypeFlags.IndexedAccess |
  TypeFlags.Substitution |
  TypeFlags.Conditional;

export const visitAst = (node, callback) => {
  callback(node);
  node.forEachChild((child) => {
    visitAst(child, callback);
    return undefined;
  });
};

export const hasModifier = (node, kind) =>
  Boolean(node?.modifiers?.some((modifier) => modifier.kind === kind));

export const isNonPublicMember = (declaration) =>
  Boolean(declaration.name && isPrivateIdentifier(declaration.name)) ||
  hasModifier(declaration, SyntaxKind.PrivateKeyword) ||
  hasModifier(declaration, SyntaxKind.ProtectedKeyword);

export const isClassNode = (node) =>
  Boolean(node && (isClassDeclaration(node) || isClassExpression(node)));

const chargeChecker = (context, count = 1) => {
  if (context.budgetExhausted) return false;
  context.checkerCalls += count;
  if (context.checkerCalls > MAX_CHECKER_CALLS_PER_PROJECT) {
    context.budgetExhausted = true;
    return false;
  }
  return true;
};

// Calls a checker operation while charging the project budget. Returns
// `CHECKER_FAILED` on budget exhaustion or thrown backend error so callers
// fail closed to `virtual-dispatch` instead of treating errors as false.
export const checkedCall = (context, operation, count = 1) => {
  if (!chargeChecker(context, count)) return CHECKER_FAILED;
  try {
    return operation();
  } catch {
    return CHECKER_FAILED;
  }
};

export const checkedResolveAlias = (project, symbol, context) => {
  if (!symbol) return undefined;
  if (context.aliasCache.has(symbol)) return context.aliasCache.get(symbol);
  const seen = new Set();
  let current = symbol;
  while ((current.flags & SymbolFlags.Alias) !== 0 && !seen.has(current)) {
    seen.add(current);
    const aliased = checkedCall(context, () => project.checker.getAliasedSymbol(current));
    if (aliased === CHECKER_FAILED) return CHECKER_FAILED;
    if (!aliased) break;
    const isUnknown = checkedCall(context, () => project.checker.isUnknownSymbol(aliased));
    if (isUnknown === CHECKER_FAILED) return CHECKER_FAILED;
    if (isUnknown || aliased === current) break;
    current = aliased;
  }
  context.aliasCache.set(symbol, current);
  return current;
};

export const createProjectContext = (hasStaticCandidates) => ({
  hasStaticCandidates,
  assignCache: new Map(),
  assignChecks: 0,
  checkerCalls: 0,
  budgetExhausted: false,
  aliasCache: new Map(),
  nonNullCache: new Map(),
  unwrapCache: new Map(),
  propsCache: new Map(),
  propByNameCache: new Map(),
  sigsCache: new Map(),
  typeArgsCache: new Map(),
  structuralCache: new Map(),
  classTypesCache: new Map(),
  classInfoCache: new Map(),
  nominalInfoCache: new Map(),
});

export const nonNullable = (project, type, context) => {
  if (!type) return undefined;
  if (
    (type.flags &
      (TypeFlags.Union | TypeFlags.TypeParameter | TypeFlags.Null | TypeFlags.Undefined)) ===
    0
  ) {
    return type;
  }
  if (context.nonNullCache.has(type.id)) return context.nonNullCache.get(type.id);
  const res = checkedCall(context, () => project.checker.getNonNullableType(type));
  if (res === CHECKER_FAILED) return CHECKER_FAILED;
  const resolved = res ?? type;
  context.nonNullCache.set(type.id, resolved);
  return resolved;
};

export const unwrapReceiverTypes = (project, type, context, depth = 0) => {
  if (!type || depth > MAX_TYPE_UNWRAP_DEPTH) return [];
  if (depth === 0 && context.unwrapCache.has(type.id)) return context.unwrapCache.get(type.id);
  const nonNull = nonNullable(project, type, context);
  if (nonNull === CHECKER_FAILED) return CHECKER_FAILED;
  let result;
  if (!nonNull || (nonNull.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) {
    result = [];
  } else if ((nonNull.flags & CONSTRAINT_TYPE_FLAGS) !== 0) {
    const constraint = checkedCall(context, () => project.checker.getBaseConstraintOfType(nonNull));
    if (constraint === CHECKER_FAILED) return CHECKER_FAILED;
    result =
      constraint && constraint !== nonNull
        ? unwrapReceiverTypes(project, constraint, context, depth + 1)
        : [];
    if (result === CHECKER_FAILED) return CHECKER_FAILED;
  } else if ((nonNull.flags & TypeFlags.Union) !== 0) {
    result = [];
    for (const member of nonNull.getTypes?.() ?? []) {
      const part = unwrapReceiverTypes(project, member, context, depth + 1);
      if (part === CHECKER_FAILED) return CHECKER_FAILED;
      result.push(...part);
    }
  } else {
    result = [nonNull];
  }
  if (depth === 0) context.unwrapCache.set(type.id, result);
  return result;
};

export const cachedPropertiesOfType = (project, type, context) => {
  if (context.propsCache.has(type.id)) return context.propsCache.get(type.id);
  const res = checkedCall(context, () => project.checker.getPropertiesOfType(type) ?? []);
  if (res === CHECKER_FAILED) return CHECKER_FAILED;
  context.propsCache.set(type.id, res);
  return res;
};

export const cachedPropertyOfType = (project, type, name, context) => {
  const key = `${type.id}\0${name}`;
  if (context.propByNameCache.has(key)) return context.propByNameCache.get(key);
  const res = checkedCall(context, () => project.checker.getPropertyOfType(type, name));
  if (res === CHECKER_FAILED) return CHECKER_FAILED;
  context.propByNameCache.set(key, res);
  return res;
};

export const cachedSignaturesOfType = (project, type, kind, context) => {
  const key = `${type.id}\0${kind}`;
  if (context.sigsCache.has(key)) return context.sigsCache.get(key);
  const res = checkedCall(context, () => project.checker.getSignaturesOfType(type, kind) ?? []);
  if (res === CHECKER_FAILED) return CHECKER_FAILED;
  context.sigsCache.set(key, res);
  return res;
};

export const cachedTypeArguments = (project, type, context) => {
  if (!type.isTypeReference?.()) return [];
  if (context.typeArgsCache.has(type.id)) return context.typeArgsCache.get(type.id);
  const res = checkedCall(context, () => project.checker.getTypeArguments(type) ?? []);
  if (res === CHECKER_FAILED) return CHECKER_FAILED;
  context.typeArgsCache.set(type.id, res);
  return res;
};

export const cachedAssignable = (project, source, target, context) => {
  const key = `${source.id}\0${target.id}`;
  if (context.assignCache.has(key)) return context.assignCache.get(key);
  if (context.assignChecks >= MAX_ASSIGNABILITY_CHECKS_PER_PROJECT || !chargeChecker(context)) {
    context.budgetExhausted = true;
    return CHECKER_FAILED;
  }
  context.assignChecks += 1;
  try {
    const assignable = Boolean(project.checker.isTypeAssignableTo(source, target));
    context.assignCache.set(key, assignable);
    return assignable;
  } catch {
    context.assignCache.set(key, CHECKER_FAILED);
    return CHECKER_FAILED;
  }
};

const isClassOrObjectLiteral = (declaration) =>
  Boolean(declaration && (isClassNode(declaration) || isObjectLiteralExpression(declaration)));

const isProjectStructuralDeclaration = (project, declaration) =>
  isProjectSource(project, declaration.getSourceFile()) &&
  (isInterfaceDeclaration(declaration) ||
    isTypeLiteralNode(declaration) ||
    isTypeAliasDeclaration(declaration));

const isProjectStructuralMember = (project, declaration) =>
  isProjectSource(project, declaration.getSourceFile()) &&
  (isMethodSignatureDeclaration(declaration) ||
    isPropertySignatureDeclaration(declaration) ||
    isGetAccessorDeclaration(declaration) ||
    isSetAccessorDeclaration(declaration)) &&
  Boolean(
    declaration.parent &&
    (isInterfaceDeclaration(declaration.parent) || isTypeLiteralNode(declaration.parent)),
  );

export const isProjectStructuralType = (project, type, memberName, context, depth = 0) => {
  if (!type || depth > MAX_TYPE_UNWRAP_DEPTH) return false;
  const cacheKey = `${type.id}\0${memberName ?? ""}`;
  if (context.structuralCache.has(cacheKey)) return context.structuralCache.get(cacheKey);
  const result = computeIsProjectStructuralType(project, type, memberName, context, depth);
  if (result === CHECKER_FAILED) return CHECKER_FAILED;
  context.structuralCache.set(cacheKey, result);
  return result;
};

const computeIsProjectStructuralType = (project, type, memberName, context, depth) => {
  if ((type.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) return false;
  const props = cachedPropertiesOfType(project, type, context);
  if (props === CHECKER_FAILED) return CHECKER_FAILED;
  if (props.length === 0) return false;
  if (memberName !== undefined) {
    const memberProp = cachedPropertyOfType(project, type, memberName, context);
    if (memberProp === CHECKER_FAILED) return CHECKER_FAILED;
    if (!memberProp) return false;
  }
  if ((type.flags & TypeFlags.Intersection) !== 0) {
    const aliasDecls = declarationsForSymbol(project, type.getAliasSymbol?.());
    const constituents = type.getTypes?.() ?? [];
    if (
      constituents.some((part) =>
        declarationsForSymbol(project, part.getSymbol?.()).some(isClassOrObjectLiteral),
      )
    ) {
      return false;
    }
    if (aliasDecls.some((decl) => isProjectStructuralDeclaration(project, decl))) return true;
    for (const part of constituents) {
      const partResult = isProjectStructuralType(project, part, undefined, context, depth + 1);
      if (partResult === CHECKER_FAILED) return CHECKER_FAILED;
      if (partResult) return true;
    }
    return false;
  }
  const symbolDecls = declarationsForSymbol(project, type.getSymbol?.());
  if (symbolDecls.some(isClassOrObjectLiteral)) return false;
  const aliasDecls = declarationsForSymbol(project, type.getAliasSymbol?.());
  if (aliasDecls.some((decl) => isProjectStructuralDeclaration(project, decl))) return true;
  if (symbolDecls.some((decl) => isProjectStructuralDeclaration(project, decl))) return true;
  if (memberName !== undefined) {
    const prop = cachedPropertyOfType(project, type, memberName, context);
    if (prop === CHECKER_FAILED) return CHECKER_FAILED;
    const propDecls = declarationsForSymbol(project, prop);
    if (propDecls.some((decl) => decl.parent && isObjectLiteralExpression(decl.parent))) {
      return false;
    }
    return propDecls.some((decl) => isProjectStructuralMember(project, decl));
  }
  if (props.length <= MAX_OBJECT_PAIR_PROPERTIES) {
    let hasProjectStructuralProp = false;
    for (const prop of props) {
      const propDecls = declarationsForSymbol(project, prop);
      if (propDecls.some((decl) => decl.parent && isClassOrObjectLiteral(decl.parent))) {
        return false;
      }
      if (propDecls.some((decl) => isProjectStructuralMember(project, decl))) {
        hasProjectStructuralProp = true;
      }
    }
    if (hasProjectStructuralProp) return true;
  }
  return false;
};

const resolveClassTypes = (project, owner, context) => {
  const ownerKey = stableDeclarationKey(owner, "value");
  if (context.classTypesCache.has(ownerKey)) return context.classTypesCache.get(ownerKey);
  const defaultModifier = owner.modifiers?.find(
    (modifier) => modifier.kind === SyntaxKind.DefaultKeyword,
  );
  const classSymbol = owner.name
    ? checkedCall(context, () => project.checker.getSymbolAtLocation(owner.name))
    : defaultModifier
      ? checkedCall(context, () => project.checker.getSymbolAtLocation(defaultModifier))
      : undefined;
  if (classSymbol === CHECKER_FAILED) return CHECKER_FAILED;
  const ctorType = classSymbol
    ? checkedCall(context, () => project.checker.getTypeOfSymbol(classSymbol))
    : checkedCall(context, () => project.checker.getTypeAtLocation(owner));
  if (ctorType === CHECKER_FAILED) return CHECKER_FAILED;
  let instType;
  if (classSymbol) {
    instType = checkedCall(context, () => project.checker.getDeclaredTypeOfSymbol(classSymbol));
    if (instType === CHECKER_FAILED) return CHECKER_FAILED;
  } else if (ctorType) {
    const sigs = cachedSignaturesOfType(project, ctorType, SignatureKind.Construct, context);
    if (sigs === CHECKER_FAILED) return CHECKER_FAILED;
    if (sigs.length > 0) {
      instType = checkedCall(context, () => project.checker.getReturnTypeOfSignature(sigs[0]));
      if (instType === CHECKER_FAILED) return CHECKER_FAILED;
    }
  }
  const result = {
    owner,
    ownerKey,
    ownerName: declarationName(owner) ?? "default",
    isGenericClass: Boolean(owner.typeParameters?.length),
    instType,
    ctorType,
  };
  context.classTypesCache.set(ownerKey, result);
  return result;
};

// Cached per type.id:
// - `selfOwnerKeys`: the concrete class key(s) of this type (or of class parts
//   in an intersection such as `Object.assign(new C(), { flag: 1 })`), WITHOUT
//   ancestors, so an overriding subclass `D` never matches ancestor `C`.
// - `ownerKeys`: `selfOwnerKeys` plus all nominal `extends` ancestors.
export const typeNominalInfo = (project, type, context, depth = 0) => {
  if (!type || depth > MAX_TYPE_UNWRAP_DEPTH) return null;
  if ((type.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) return null;
  if (context.nominalInfoCache.has(type.id)) return context.nominalInfoCache.get(type.id);
  const placeholder = {
    isStaticCtor: false,
    selfOwnerKeys: new Set(),
    ownerKeys: new Set(),
    instType: null,
  };
  context.nominalInfoCache.set(type.id, placeholder);
  const info = computeTypeNominalInfo(project, type, context, depth);
  if (info === CHECKER_FAILED) {
    context.nominalInfoCache.delete(type.id);
    return CHECKER_FAILED;
  }
  context.nominalInfoCache.set(type.id, info);
  return info;
};

const computeTypeNominalInfo = (project, type, context, depth) => {
  const nonNull = nonNullable(project, type, context);
  if (nonNull === CHECKER_FAILED) return CHECKER_FAILED;
  if (!nonNull || (nonNull.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) return null;

  if ((nonNull.flags & TypeFlags.Intersection) !== 0) {
    const selfOwnerKeys = new Set();
    const ownerKeys = new Set();
    let isStaticCtor = false;
    let sawClass = false;
    for (const part of nonNull.getTypes?.() ?? []) {
      const partInfo = typeNominalInfo(project, part, context, depth + 1);
      if (partInfo === CHECKER_FAILED) return CHECKER_FAILED;
      if (!partInfo || partInfo.selfOwnerKeys.size === 0) continue;
      sawClass = true;
      if (partInfo.isStaticCtor) isStaticCtor = true;
      for (const k of partInfo.selfOwnerKeys) selfOwnerKeys.add(k);
      for (const k of partInfo.ownerKeys) ownerKeys.add(k);
    }
    return sawClass ? { isStaticCtor, selfOwnerKeys, ownerKeys, instType: nonNull } : null;
  }

  const symbol = nonNull.getSymbol?.();
  const classDecls = declarationsForSymbol(project, symbol).filter(isClassNode);
  if (classDecls.length === 0) {
    if (!context.hasStaticCandidates) return null;
    const sigs = cachedSignaturesOfType(project, nonNull, SignatureKind.Construct, context);
    if (sigs === CHECKER_FAILED) return CHECKER_FAILED;
    if (sigs.length === 0) return null;
    const ret = checkedCall(context, () => project.checker.getReturnTypeOfSignature(sigs[0]));
    if (ret === CHECKER_FAILED) return CHECKER_FAILED;
    const retInfo = ret ? typeNominalInfo(project, ret, context, depth + 1) : null;
    if (retInfo === CHECKER_FAILED) return CHECKER_FAILED;
    return retInfo
      ? {
          isStaticCtor: true,
          selfOwnerKeys: retInfo.selfOwnerKeys,
          ownerKeys: retInfo.ownerKeys,
          instType: ret,
        }
      : null;
  }

  let isStaticCtor = false;
  if (symbol) {
    const ctorType = checkedCall(context, () => project.checker.getTypeOfSymbol(symbol));
    if (ctorType === CHECKER_FAILED) return CHECKER_FAILED;
    if (ctorType && ctorType.id === nonNull.id) {
      isStaticCtor = true;
    }
  }

  const selfOwnerKeys = new Set(classDecls.map((decl) => stableDeclarationKey(decl, "value")));
  const ownerKeys = new Set(selfOwnerKeys);
  let instType = nonNull;
  if (isStaticCtor) {
    const declInst = checkedCall(context, () => project.checker.getDeclaredTypeOfSymbol(symbol));
    if (declInst === CHECKER_FAILED) return CHECKER_FAILED;
    if (declInst) instType = declInst;
  }
  const baseTypes = checkedCall(context, () => project.checker.getBaseTypes(instType) ?? []);
  if (baseTypes === CHECKER_FAILED) return CHECKER_FAILED;
  for (const base of baseTypes) {
    const baseInfo = typeNominalInfo(project, base, context, depth + 1);
    if (baseInfo === CHECKER_FAILED) return CHECKER_FAILED;
    if (baseInfo) {
      for (const key of baseInfo.ownerKeys) ownerKeys.add(key);
    }
  }
  return { isStaticCtor, selfOwnerKeys, ownerKeys, instType };
};

const isObjectAssignCall = (node) =>
  isCallExpression(node) &&
  isPropertyAccessExpression(node.expression) &&
  isIdentifier(node.expression.expression) &&
  node.expression.expression.text === "Object" &&
  node.expression.name.text === "assign" &&
  (node.arguments?.length ?? 0) >= 2;

// Collects nominal subclasses (`D extends C`) and intersection-augmented
// instances (`Object.assign(new C(), { flag: 1 })`) once per project so members
// inherited or preserved on extended shapes are evaluated alongside `C`.
// Returns `CHECKER_FAILED` on any checker error or budget exhaustion.
export const collectProjectDerivedClasses = (project, targetOwnerKeys, context) => {
  const byAncestor = new Map();
  if (targetOwnerKeys.size === 0) return byAncestor;
  let failed = false;
  const addVariant = (ancestorKey, variant) => {
    const list = byAncestor.get(ancestorKey) ?? [];
    list.push(variant);
    byAncestor.set(ancestorKey, list);
  };

  for (const sourceFile of projectSourceFiles(project)) {
    if (failed || context.budgetExhausted) return CHECKER_FAILED;
    visitAst(sourceFile, (node) => {
      if (failed || context.budgetExhausted) return;
      if (isClassNode(node) && node.heritageClauses?.length) {
        const hasExtends = node.heritageClauses.some(
          (clause) => clause.token === SyntaxKind.ExtendsKeyword,
        );
        if (!hasExtends) return;
        const types = resolveClassTypes(project, node, context);
        if (types === CHECKER_FAILED) {
          failed = true;
          return;
        }
        if (!types.instType) return;
        const info = typeNominalInfo(project, types.instType, context);
        if (info === CHECKER_FAILED) {
          failed = true;
          return;
        }
        if (!info) return;
        for (const ancestorKey of info.ownerKeys) {
          if (ancestorKey === types.ownerKey || !targetOwnerKeys.has(ancestorKey)) continue;
          addVariant(ancestorKey, { ...types, isIntersection: false });
        }
        return;
      }
      if (isObjectAssignCall(node)) {
        const assignedType = checkedCall(context, () => project.checker.getTypeAtLocation(node));
        if (assignedType === CHECKER_FAILED) {
          failed = true;
          return;
        }
        if (!assignedType || (assignedType.flags & TypeFlags.Intersection) === 0) return;
        const info = typeNominalInfo(project, assignedType, context);
        if (info === CHECKER_FAILED) {
          failed = true;
          return;
        }
        if (!info) return;
        for (const ancestorKey of info.ownerKeys) {
          if (!targetOwnerKeys.has(ancestorKey)) continue;
          addVariant(ancestorKey, {
            ownerKey: ancestorKey,
            ownerName: "",
            isGenericClass: false,
            instType: assignedType,
            ctorType: info.isStaticCtor ? assignedType : undefined,
            isIntersection: true,
          });
        }
      }
    });
  }
  return failed || context.budgetExhausted ? CHECKER_FAILED : byAncestor;
};

const variantPreservesMember = (project, variant, classInfo, context) => {
  const targetType = classInfo.isStatic ? variant.ctorType : variant.instType;
  if (!targetType) return false;
  const prop = cachedPropertyOfType(
    project,
    targetType,
    classInfo.entry.query.symbol.localName,
    context,
  );
  if (prop === CHECKER_FAILED) return CHECKER_FAILED;
  const decls = declarationsForSymbol(project, prop);
  return decls.some((decl) => stableDeclarationKey(decl, "value") === classInfo.memberKey);
};

export const resolveCandidateClassInfo = (project, entry, derivedByAncestor, context) => {
  if (context.classInfoCache.has(entry)) return context.classInfoCache.get(entry);
  const ownerContext = entry.resolved.ownerContexts.find((owner) => owner.project === project);
  if (!ownerContext) {
    context.classInfoCache.set(entry, null);
    return null;
  }
  const { declaration } = ownerContext;
  if (isNonPublicMember(declaration)) {
    context.classInfoCache.set(entry, null);
    return null;
  }
  const owner = ownerDeclaration(declaration);
  if (!isClassNode(owner)) {
    context.classInfoCache.set(entry, null);
    return null;
  }
  const isStatic = hasModifier(declaration, SyntaxKind.StaticKeyword);
  const baseTypes = resolveClassTypes(project, owner, context);
  if (baseTypes === CHECKER_FAILED) return CHECKER_FAILED;
  const classInfo = {
    entry,
    declaration,
    memberKey: stableDeclarationKey(declaration, "value"),
    owner,
    ownerKey: baseTypes.ownerKey,
    ownerName: baseTypes.ownerName,
    isStatic,
    isGenericClass: baseTypes.isGenericClass,
    classType: isStatic ? baseTypes.ctorType : baseTypes.instType,
    effectiveClasses: [
      {
        ownerKey: baseTypes.ownerKey,
        ownerName: baseTypes.ownerName,
        isGenericClass: baseTypes.isGenericClass,
        classType: isStatic ? baseTypes.ctorType : baseTypes.instType,
      },
    ],
    inheritingOwnerKeys: new Set([baseTypes.ownerKey]),
  };
  for (const variant of derivedByAncestor.get(baseTypes.ownerKey) ?? []) {
    const keeps = variantPreservesMember(project, variant, classInfo, context);
    if (keeps === CHECKER_FAILED) return CHECKER_FAILED;
    if (!keeps) continue;
    if (!variant.isIntersection) {
      classInfo.inheritingOwnerKeys.add(variant.ownerKey);
    }
    classInfo.effectiveClasses.push({
      ownerKey: variant.ownerKey,
      ownerName: variant.ownerName || baseTypes.ownerName,
      isGenericClass: variant.isGenericClass,
      classType: isStatic ? variant.ctorType : variant.instType,
    });
  }
  context.classInfoCache.set(entry, classInfo);
  return classInfo;
};
