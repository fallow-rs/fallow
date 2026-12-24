import { targetDirection } from "./accessor-direction.mjs";
import { ast, sync, SyntaxKind } from "./backend.mjs";
import {
  declarationsForSymbol,
  ownerDeclaration,
  projectSourceFiles,
  sourceFileIdentity,
  stableDeclarationKey,
} from "./semantic-identity.mjs";
import { isRepeatedUse, moveGeneratedNodesLast } from "./original-position.mjs";
import { isLiteralMemberName, patternOfKey, patternSourceType } from "./shorthand-references.mjs";
import {
  CHECKER_FAILED,
  DISALLOWED_RECEIVER_FLAGS,
  MAX_OBJECT_PAIR_PROPERTIES,
  MAX_PAIR_DEPTH,
  cachedAssignable,
  cachedPropertiesOfType,
  cachedPropertyOfType,
  cachedSignaturesOfType,
  cachedTypeArguments,
  checkedCall,
  checkedResolveAlias,
  collectProjectDerivedClasses,
  createProjectContext,
  hasModifier,
  isClassNode,
  isNonPublicMember,
  isProjectStructuralType,
  nonNullable,
  resolveCandidateClassInfo,
  typeNominalInfo,
  unwrapReceiverTypes,
  visitAst,
} from "./structural-type-facts.mjs";
import { isFileInScope, recordSymbolUncertainty } from "./symbol-targets.mjs";
import { recordBoundedUse } from "./symbol-use-evidence.mjs";

const { SignatureKind, TypeFlags } = sync;
const {
  isArrayLiteralExpression,
  isArrowFunction,
  isAsExpression,
  isBinaryExpression,
  isBindingElement,
  isCallExpression,
  isConstructorDeclaration,
  isElementAccessExpression,
  isForOfStatement,
  isFunctionDeclaration,
  isFunctionExpression,
  isGetAccessorDeclaration,
  isIdentifier,
  isMethodDeclaration,
  isNewExpression,
  isNonNullExpression,
  isObjectBindingPattern,
  isParameterDeclaration,
  isParenthesizedExpression,
  isPropertyAccessExpression,
  isPropertyDeclaration,
  isSatisfiesExpression,
  isSetAccessorDeclaration,
  isStringLiteralLikeNode,
  isVariableDeclaration,
} = ast;

const MAX_BINDING_TRACE_DEPTH = 6;
const MAX_FORWARD_HOPS = 3;
const MUTATION_METHOD_NAMES = new Set(["push", "unshift", "add", "set"]);

const isCallableNode = (node) =>
  Boolean(
    node &&
    (isFunctionDeclaration(node) ||
      isFunctionExpression(node) ||
      isArrowFunction(node) ||
      isMethodDeclaration(node) ||
      isConstructorDeclaration(node)),
  );

const stableNodeKey = (node) =>
  `${sourceFileIdentity(node.getSourceFile())}\0${node.pos}\0${node.end}`;

const memberAccessExpression = (node) => {
  const parent = node.parent;
  if (parent?.kind === SyntaxKind.PropertyAccessExpression && parent.name === node) {
    return { kind: "access", receiver: parent.expression, accessNode: parent };
  }
  if (parent?.kind === SyntaxKind.ElementAccessExpression && parent.argumentExpression === node) {
    return { kind: "access", receiver: parent.expression, accessNode: parent };
  }
  const pattern = patternOfKey(node);
  return pattern ? { kind: "pattern", pattern, accessNode: node } : undefined;
};

const matchesStructuralAccessorDirection = (declaration, access) => {
  if (!isGetAccessorDeclaration(declaration) && !isSetAccessorDeclaration(declaration)) {
    return true;
  }
  const direction = access.kind === "pattern" ? "read" : targetDirection(access.accessNode);
  return isSetAccessorDeclaration(declaration) ? direction !== "read" : direction !== "write";
};

/**
 * Records a value-namespace member access whose name matches one or more class
 * member candidates in `projectEntries` that were not already matched directly.
 * Performs no checker calls during the main file scan.
 */
export const collectStructuralAccessSite = (
  state,
  project,
  projectEntries,
  node,
  directEntries,
) => {
  if (projectEntries.size === 0) return;
  const named = state.classMemberEntriesByName.get(node.text);
  if (!named || named.length === 0) return;
  const access = memberAccessExpression(node);
  if (!access) return;
  const candidates = named.filter(
    (entry) =>
      entry.query.operation === "symbol-use" &&
      projectEntries.has(entry) &&
      !directEntries.has(entry),
  );
  if (candidates.length === 0) return;
  state.structuralAccessSites.push({ project, node, access, candidates });
};

const collectSkippedSharedFileSites = (state, project, projectEntries, skippedFiles) => {
  if (projectEntries.size === 0 || !skippedFiles || skippedFiles.length === 0) return;
  const emptyDirect = new Set();
  for (const sourceFile of skippedFiles) {
    const nodes = [];
    visitAst(sourceFile, (node) => {
      const isName =
        (isIdentifier(node) && state.classMemberEntriesByName.has(node.text)) ||
        (isStringLiteralLikeNode(node) &&
          isLiteralMemberName(node) &&
          state.classMemberEntriesByName.has(node.text));
      if (isName) nodes.push(node);
    });
    moveGeneratedNodesLast(nodes, sourceFile);
    for (const node of nodes) {
      collectStructuralAccessSite(state, project, projectEntries, node, emptyDirect);
    }
  }
};

const hasDecidingContract = (entry) =>
  entry.resolved.frameworkContractRelations.length > 0 ||
  entry.resolved.contractRelations.some((relation) => relation.relation !== "optional-contract");

const unwrapExpression = (expr) => {
  let current = expr;
  while (current) {
    if (
      isParenthesizedExpression(current) ||
      isNonNullExpression(current) ||
      isAsExpression(current) ||
      isSatisfiesExpression(current) ||
      current.kind === SyntaxKind.TypeAssertionExpression
    ) {
      current = current.expression;
      continue;
    }
    return current;
  }
  return undefined;
};

const isAssignmentOp = (kind) =>
  kind >= SyntaxKind.FirstAssignment && kind <= SyntaxKind.LastAssignment;

// Returns true when `paramName` is reassigned anywhere inside `callable.body`
// (e.g. `run(r: R) { r = new Other(); r.ping(); }`). Reassigned parameters fall
// back to `virtual-dispatch` instead of trusting the caller's argument.
const isIdentifierReassignedInBody = (callable, paramName) => {
  if (!callable?.body || !paramName) return false;
  let reassigned = false;
  visitAst(callable.body, (node) => {
    if (reassigned) return;
    if (isBinaryExpression(node) && isAssignmentOp(node.operatorToken?.kind)) {
      const lhs = unwrapExpression(node.left);
      if (lhs && isIdentifier(lhs) && lhs.text === paramName) {
        reassigned = true;
      }
    }
  });
  return reassigned;
};

const enclosingCallableOfParameter = (paramDecl) => {
  const parent = paramDecl?.parent;
  if (!isCallableNode(parent)) return undefined;
  const paramIndex = parent.parameters?.indexOf(paramDecl) ?? -1;
  return paramIndex >= 0 ? { callable: parent, paramIndex } : undefined;
};

const findTypeParamIndex = (project, callable, typeParamId, context) => {
  if (typeParamId === undefined || !callable) return undefined;
  const typeParams =
    callable.typeParameters?.length > 0
      ? callable.typeParameters
      : isConstructorDeclaration(callable) && isClassNode(callable.parent)
        ? (callable.parent.typeParameters ?? [])
        : [];
  for (let i = 0; i < typeParams.length; i += 1) {
    const tpType = checkedCall(context, () => project.checker.getTypeAtLocation(typeParams[i]));
    if (tpType === CHECKER_FAILED) return CHECKER_FAILED;
    if (tpType && tpType.id === typeParamId) return i;
  }
  return undefined;
};

const destructuredSourceExpr = (pattern) => {
  const parent = pattern?.parent;
  if (!parent) return undefined;
  if (isVariableDeclaration(parent) && parent.name === pattern) return parent.initializer;
  if (isParameterDeclaration(parent) && parent.name === pattern) return parent;
  if (isBinaryExpression(parent) && parent.left === pattern) return parent.right;
  if (
    isBindingElement(parent) &&
    parent.name === pattern &&
    parent.parent &&
    isObjectBindingPattern(parent.parent)
  ) {
    return destructuredSourceExpr(parent.parent);
  }
  return undefined;
};

const makeParamBinding = (project, paramDecl, typeParamId, propertyPath, context) => {
  const info = enclosingCallableOfParameter(paramDecl);
  if (!info) return null;
  const paramName =
    paramDecl.name && isIdentifier(paramDecl.name) ? paramDecl.name.text : undefined;
  if (paramName && isIdentifierReassignedInBody(info.callable, paramName)) return null;
  const typeParamIndex = findTypeParamIndex(project, info.callable, typeParamId, context);
  if (typeParamIndex === CHECKER_FAILED) return CHECKER_FAILED;
  return {
    kind: "param",
    callableKey: stableNodeKey(info.callable),
    paramIndex: info.paramIndex,
    typeParamId,
    typeParamIndex,
    propertyPath,
  };
};

// Resolves a structural access site back to the specific receiving parameter,
// class member, or variable (plus any intermediate property path such as
// `p.live` -> `propertyPath: ["live"]`).
const resolveSiteBinding = (project, access, rawReceiverType, context) => {
  const rawNonNull = nonNullable(project, rawReceiverType, context);
  if (rawNonNull === CHECKER_FAILED) return CHECKER_FAILED;
  const typeParamId =
    rawNonNull && (rawNonNull.flags & TypeFlags.TypeParameter) !== 0 ? rawNonNull.id : undefined;

  const startExpr =
    access.kind === "access" ? access.receiver : destructuredSourceExpr(access.pattern);
  if (!startExpr) return null;
  if (isParameterDeclaration(startExpr)) {
    return makeParamBinding(project, startExpr, typeParamId, [], context);
  }
  return traceExpressionBinding(project, startExpr, typeParamId, [], context, 0);
};

const traceExpressionBinding = (project, expr, typeParamId, propertyPath, context, depth) => {
  if (!expr || depth > MAX_BINDING_TRACE_DEPTH) return null;
  const unwrapped = unwrapExpression(expr);
  if (!unwrapped) return null;

  if (isElementAccessExpression(unwrapped)) {
    // Indexing into an array/tuple (`pair[1]`) keeps the surrounding path only
    // when the outer receiver is already tracked by typeParamId or container flow.
    return traceExpressionBinding(
      project,
      unwrapped.expression,
      typeParamId,
      propertyPath,
      context,
      depth + 1,
    );
  }
  if (isPropertyAccessExpression(unwrapped)) {
    if (unwrapped.expression.kind === SyntaxKind.ThisKeyword) {
      const owner = ownerDeclaration(unwrapped);
      if (!isClassNode(owner)) return null;
      return {
        kind: "class-member",
        classKey: stableDeclarationKey(owner, "value"),
        memberName: unwrapped.name.text,
        typeParamId,
        propertyPath,
      };
    }
    return traceExpressionBinding(
      project,
      unwrapped.expression,
      typeParamId,
      [unwrapped.name.text, ...propertyPath],
      context,
      depth + 1,
    );
  }
  if (!isIdentifier(unwrapped)) return null;

  const rawSym = checkedCall(context, () => project.checker.getSymbolAtLocation(unwrapped));
  if (rawSym === CHECKER_FAILED) return CHECKER_FAILED;
  const sym = checkedResolveAlias(project, rawSym, context);
  if (sym === CHECKER_FAILED) return CHECKER_FAILED;
  const decl = declarationsForSymbol(project, sym)[0];
  if (!decl) return null;

  if (isParameterDeclaration(decl)) {
    const info = enclosingCallableOfParameter(decl);
    if (!info) return null;
    const cbParent = info.callable.parent;
    if (
      (isArrowFunction(info.callable) || isFunctionExpression(info.callable)) &&
      cbParent &&
      isCallExpression(cbParent) &&
      cbParent.expression &&
      isPropertyAccessExpression(cbParent.expression) &&
      cbParent.arguments?.includes(info.callable)
    ) {
      return traceExpressionBinding(
        project,
        cbParent.expression.expression,
        typeParamId,
        propertyPath,
        context,
        depth + 1,
      );
    }
    return makeParamBinding(project, decl, typeParamId, propertyPath, context);
  }
  if (isVariableDeclaration(decl)) {
    if (decl.parent?.parent && isForOfStatement(decl.parent.parent)) {
      return traceExpressionBinding(
        project,
        decl.parent.parent.expression,
        typeParamId,
        propertyPath,
        context,
        depth + 1,
      );
    }
    if (decl.initializer && !decl.type) {
      const traced = traceExpressionBinding(
        project,
        decl.initializer,
        typeParamId,
        propertyPath,
        context,
        depth + 1,
      );
      if (traced !== null) return traced;
    }
    return {
      kind: "variable",
      symbolKey: stableDeclarationKey(decl, "value"),
      typeParamId,
      propertyPath,
    };
  }
  if (isBindingElement(decl) && decl.parent && isObjectBindingPattern(decl.parent)) {
    const keyName =
      decl.propertyName && isIdentifier(decl.propertyName)
        ? decl.propertyName.text
        : decl.name && isIdentifier(decl.name)
          ? decl.name.text
          : undefined;
    const nextPath = keyName ? [keyName, ...propertyPath] : propertyPath;
    const source = destructuredSourceExpr(decl.parent);
    if (!source) return null;
    if (isParameterDeclaration(source)) {
      return makeParamBinding(project, source, typeParamId, nextPath, context);
    }
    return traceExpressionBinding(project, source, typeParamId, nextPath, context, depth + 1);
  }
  return null;
};

const projectTypeByPath = (project, type, propertyPath, context) => {
  let current = type;
  for (const propName of propertyPath) {
    if (!current) return undefined;
    const nonNull = nonNullable(project, current, context);
    if (nonNull === CHECKER_FAILED) return CHECKER_FAILED;
    if (!nonNull || (nonNull.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) return undefined;
    const prop = cachedPropertyOfType(project, nonNull, propName, context);
    if (prop === CHECKER_FAILED) return CHECKER_FAILED;
    if (!prop) return undefined;
    const propType = checkedCall(context, () => project.checker.getTypeOfSymbol(prop));
    if (propType === CHECKER_FAILED) return CHECKER_FAILED;
    current = propType;
  }
  return current;
};

const resolveCallableDeclarations = (project, expr, context) => {
  const unwrapped = unwrapExpression(expr);
  if (!unwrapped) return [];
  const targetNode = isPropertyAccessExpression(unwrapped) ? unwrapped.name : unwrapped;
  if (!targetNode || !isIdentifier(targetNode)) return [];
  const rawSym = checkedCall(context, () => project.checker.getSymbolAtLocation(targetNode));
  if (rawSym === CHECKER_FAILED) return CHECKER_FAILED;
  const sym = checkedResolveAlias(project, rawSym, context);
  if (sym === CHECKER_FAILED) return CHECKER_FAILED;
  if (!sym) return [];
  const decls = [];
  for (const decl of declarationsForSymbol(project, sym)) {
    if (isCallableNode(decl)) {
      decls.push(decl);
    } else if ((isVariableDeclaration(decl) || isPropertyDeclaration(decl)) && decl.initializer) {
      const init = unwrapExpression(decl.initializer);
      if (isCallableNode(init)) decls.push(init);
    }
  }
  return decls;
};

const resolveCallableKeys = (project, expr, context) => {
  const decls = resolveCallableDeclarations(project, expr, context);
  if (decls === CHECKER_FAILED) return CHECKER_FAILED;
  return decls.map(stableNodeKey);
};

// Checks whether a method or constructor parameter `paramIndex` is actually
// assigned to or pushed into `this.<memberName>` (or is a parameter property
// declaring `memberName`), so `h.park(new C())` cannot witness `this.live.ping()`.
const callableFlowsParamToMember = (callable, memberName, paramIndex) => {
  const params = callable?.parameters ?? [];
  if (paramIndex >= params.length) return false;
  const param = params[paramIndex];
  if (!param?.name || !isIdentifier(param.name)) return false;
  const paramName = param.name.text;
  if (
    isConstructorDeclaration(callable) &&
    paramName === memberName &&
    (param.modifiers?.length ?? 0) > 0
  ) {
    return true;
  }
  if (!callable.body) return false;
  let flows = false;
  const exprUsesParam = (node) => {
    if (!node) return false;
    let used = false;
    visitAst(node, (child) => {
      if (used) return;
      if (isIdentifier(child) && child.text === paramName) used = true;
    });
    return used;
  };
  visitAst(callable.body, (node) => {
    if (flows) return;
    if (isBinaryExpression(node) && node.operatorToken?.kind === SyntaxKind.EqualsToken) {
      const lhs = unwrapExpression(node.left);
      if (
        lhs &&
        isPropertyAccessExpression(lhs) &&
        lhs.expression.kind === SyntaxKind.ThisKeyword &&
        lhs.name.text === memberName &&
        exprUsesParam(node.right)
      ) {
        flows = true;
      }
      return;
    }
    if (isCallExpression(node) && node.expression && isPropertyAccessExpression(node.expression)) {
      const methodName = node.expression.name.text;
      const recv = unwrapExpression(node.expression.expression);
      if (
        MUTATION_METHOD_NAMES.has(methodName) &&
        recv &&
        isPropertyAccessExpression(recv) &&
        recv.expression.kind === SyntaxKind.ThisKeyword &&
        recv.name.text === memberName &&
        (node.arguments ?? []).some(exprUsesParam)
      ) {
        flows = true;
      }
    }
  });
  return flows;
};

const signatureTypeParameters = (project, sig, calleeType) => {
  const decl = sig.declaration?.resolve?.(project) ?? sig.declaration;
  if (decl) {
    const own = decl.typeParameters ?? [];
    if (own.length > 0) return own;
    if (isConstructorDeclaration(decl) && isClassNode(decl.parent)) {
      return decl.parent.typeParameters ?? [];
    }
    return [];
  }
  const classDecl = declarationsForSymbol(project, calleeType?.getSymbol?.()).find(
    (candidate) => isClassNode(candidate) && candidate.typeParameters?.length > 0,
  );
  return classDecl?.typeParameters ?? [];
};

const selectMatchingSignature = (project, sigs, args, argTypes, context) => {
  if (sigs.length <= 1) return sigs[0];
  let firstArityMatch;
  for (const sig of sigs) {
    const decl = sig.declaration?.resolve?.(project) ?? sig.declaration;
    const declParams = decl?.parameters ?? [];
    const sigParams = sig.getParameters?.() ?? [];
    let minArgs = 0;
    let hasRest = false;
    for (const p of declParams) {
      if (p.dotDotDotToken) hasRest = true;
      else if (!p.questionToken && !p.initializer) minArgs += 1;
    }
    const maxArgs = declParams.length || sigParams.length;
    if (args.length < minArgs || (!hasRest && args.length > maxArgs)) continue;
    if (!firstArityMatch) firstArityMatch = sig;

    let compatible = true;
    for (let i = 0; i < args.length && i < sigParams.length; i += 1) {
      const argType = argTypes[i];
      if (!argType) continue;
      const paramType = checkedCall(context, () => project.checker.getTypeOfSymbol(sigParams[i]));
      if (paramType === CHECKER_FAILED) return CHECKER_FAILED;
      if (!paramType) continue;
      // Skip generic parameter positions during overload discrimination.
      const nonNullParam = nonNullable(project, paramType, context);
      if (nonNullParam === CHECKER_FAILED) return CHECKER_FAILED;
      if (!nonNullParam || (nonNullParam.flags & TypeFlags.TypeParameter) !== 0) continue;
      const ok = cachedAssignable(project, argType, paramType, context);
      if (ok === CHECKER_FAILED) return CHECKER_FAILED;
      if (!ok) {
        compatible = false;
        break;
      }
    }
    if (compatible) return sig;
  }
  return firstArityMatch ?? sigs[0];
};

// Positionally pairs `argType` / `argNode` with `paramType` and collects ONLY
// the actual types bound to `targetTpId` (e.g. index 1 of `[X, Y]` for `Y`).
const collectTypeParamActuals = (
  project,
  argType,
  argNode,
  paramType,
  targetTpId,
  out,
  context,
  depth = 0,
) => {
  if (!argType || !paramType || depth > MAX_PAIR_DEPTH) return;
  const p = nonNullable(project, paramType, context);
  const a = nonNullable(project, argType, context);
  if (p === CHECKER_FAILED || a === CHECKER_FAILED) return CHECKER_FAILED;
  if (!p || !a || (a.flags & DISALLOWED_RECEIVER_FLAGS) !== 0) return;

  if ((p.flags & TypeFlags.TypeParameter) !== 0) {
    if (p.id === targetTpId) out.push(a);
    return;
  }
  if ((a.flags & TypeFlags.Union) !== 0) {
    for (const part of a.getTypes?.() ?? []) {
      const r = collectTypeParamActuals(
        project,
        part,
        undefined,
        p,
        targetTpId,
        out,
        context,
        depth + 1,
      );
      if (r === CHECKER_FAILED) return CHECKER_FAILED;
    }
    return;
  }
  if ((p.flags & (TypeFlags.Union | TypeFlags.Intersection)) !== 0) {
    for (const part of p.getTypes?.() ?? []) {
      const r = collectTypeParamActuals(
        project,
        a,
        argNode,
        part,
        targetTpId,
        out,
        context,
        depth + 1,
      );
      if (r === CHECKER_FAILED) return CHECKER_FAILED;
    }
    return;
  }
  const pIsTuple = checkedCall(context, () => project.checker.isTupleType(p));
  if (pIsTuple === CHECKER_FAILED) return CHECKER_FAILED;
  if (pIsTuple) {
    return pairTupleTypeParam(project, a, argNode, p, targetTpId, out, context, depth);
  }
  if (p.isTypeReference?.() && a.isTypeReference?.()) {
    const pArgs = cachedTypeArguments(project, p, context);
    const aArgs = cachedTypeArguments(project, a, context);
    if (pArgs === CHECKER_FAILED || aArgs === CHECKER_FAILED) return CHECKER_FAILED;
    const len = Math.min(aArgs.length, pArgs.length);
    for (let i = 0; i < len; i += 1) {
      const r = collectTypeParamActuals(
        project,
        aArgs[i],
        undefined,
        pArgs[i],
        targetTpId,
        out,
        context,
        depth + 1,
      );
      if (r === CHECKER_FAILED) return CHECKER_FAILED;
    }
    return;
  }
  const pSigs = cachedSignaturesOfType(project, p, SignatureKind.Call, context);
  const aSigs = cachedSignaturesOfType(project, a, SignatureKind.Call, context);
  if (pSigs === CHECKER_FAILED || aSigs === CHECKER_FAILED) return CHECKER_FAILED;
  if (pSigs.length > 0 && aSigs.length > 0) {
    const pRet = checkedCall(context, () => project.checker.getReturnTypeOfSignature(pSigs[0]));
    const aRet = checkedCall(context, () => project.checker.getReturnTypeOfSignature(aSigs[0]));
    if (pRet === CHECKER_FAILED || aRet === CHECKER_FAILED) return CHECKER_FAILED;
    return collectTypeParamActuals(
      project,
      aRet,
      undefined,
      pRet,
      targetTpId,
      out,
      context,
      depth + 1,
    );
  }
  if (depth < MAX_PAIR_DEPTH && !p.isTypeReference?.()) {
    const pProps = cachedPropertiesOfType(project, p, context);
    if (pProps === CHECKER_FAILED) return CHECKER_FAILED;
    if (pProps.length > 0 && pProps.length <= MAX_OBJECT_PAIR_PROPERTIES) {
      for (const pProp of pProps) {
        const aProp = cachedPropertyOfType(project, a, pProp.name, context);
        if (aProp === CHECKER_FAILED) return CHECKER_FAILED;
        if (!aProp) continue;
        const pPropType = checkedCall(context, () => project.checker.getTypeOfSymbol(pProp));
        const aPropType = checkedCall(context, () => project.checker.getTypeOfSymbol(aProp));
        if (pPropType === CHECKER_FAILED || aPropType === CHECKER_FAILED) return CHECKER_FAILED;
        const r = collectTypeParamActuals(
          project,
          aPropType,
          undefined,
          pPropType,
          targetTpId,
          out,
          context,
          depth + 1,
        );
        if (r === CHECKER_FAILED) return CHECKER_FAILED;
      }
    }
  }
};

const pairTupleTypeParam = (project, a, argNode, p, targetTpId, out, context, depth) => {
  const pArgs = cachedTypeArguments(project, p, context);
  if (pArgs === CHECKER_FAILED) return CHECKER_FAILED;
  if (argNode && isArrayLiteralExpression(argNode)) {
    const elements = argNode.elements ?? [];
    const len = Math.min(elements.length, pArgs.length);
    for (let i = 0; i < len; i += 1) {
      if (elements[i].kind === SyntaxKind.SpreadElement) return;
      const elType = checkedCall(context, () => project.checker.getTypeAtLocation(elements[i]));
      if (elType === CHECKER_FAILED) return CHECKER_FAILED;
      const r = collectTypeParamActuals(
        project,
        elType,
        elements[i],
        pArgs[i],
        targetTpId,
        out,
        context,
        depth + 1,
      );
      if (r === CHECKER_FAILED) return CHECKER_FAILED;
    }
    return;
  }
  const aIsTuple = checkedCall(context, () => project.checker.isTupleType(a));
  if (aIsTuple === CHECKER_FAILED) return CHECKER_FAILED;
  if (!aIsTuple) return;
  const aArgs = cachedTypeArguments(project, a, context);
  if (aArgs === CHECKER_FAILED) return CHECKER_FAILED;
  const len = Math.min(aArgs.length, pArgs.length);
  for (let i = 0; i < len; i += 1) {
    const r = collectTypeParamActuals(
      project,
      aArgs[i],
      undefined,
      pArgs[i],
      targetTpId,
      out,
      context,
      depth + 1,
    );
    if (r === CHECKER_FAILED) return CHECKER_FAILED;
  }
};

const collectFlowPairs = (project, source, target, pairs, context, depth = 0) => {
  if (!source || !target || depth > MAX_PAIR_DEPTH) return;
  const src = nonNullable(project, source, context);
  const dst = nonNullable(project, target, context);
  if (src === CHECKER_FAILED || dst === CHECKER_FAILED) return CHECKER_FAILED;
  if (
    !src ||
    !dst ||
    (src.flags & DISALLOWED_RECEIVER_FLAGS) !== 0 ||
    (dst.flags & DISALLOWED_RECEIVER_FLAGS) !== 0
  ) {
    return;
  }
  if ((src.flags & TypeFlags.Union) !== 0) {
    for (const part of src.getTypes?.() ?? []) {
      if (collectFlowPairs(project, part, dst, pairs, context, depth + 1) === CHECKER_FAILED) {
        return CHECKER_FAILED;
      }
    }
    return;
  }
  if ((dst.flags & TypeFlags.Union) !== 0) {
    for (const part of dst.getTypes?.() ?? []) {
      if (collectFlowPairs(project, src, part, pairs, context, depth + 1) === CHECKER_FAILED) {
        return CHECKER_FAILED;
      }
    }
    return;
  }
  pairs.push([src, dst]);
  if (src.isTypeReference?.() && dst.isTypeReference?.()) {
    const srcArgs = cachedTypeArguments(project, src, context);
    const dstArgs = cachedTypeArguments(project, dst, context);
    if (srcArgs === CHECKER_FAILED || dstArgs === CHECKER_FAILED) return CHECKER_FAILED;
    const len = Math.min(srcArgs.length, dstArgs.length);
    for (let i = 0; i < len; i += 1) {
      if (
        collectFlowPairs(project, srcArgs[i], dstArgs[i], pairs, context, depth + 1) ===
        CHECKER_FAILED
      ) {
        return CHECKER_FAILED;
      }
    }
  }
};

const collectContainerTypes = (project, type, out, seen, context, depth = 0) => {
  if (!type || depth > MAX_PAIR_DEPTH || seen.has(type.id)) return;
  const nonNull = nonNullable(project, type, context);
  if (nonNull === CHECKER_FAILED) return CHECKER_FAILED;
  if (!nonNull || (nonNull.flags & DISALLOWED_RECEIVER_FLAGS) !== 0 || seen.has(nonNull.id)) {
    return;
  }
  seen.add(nonNull.id);
  if ((nonNull.flags & TypeFlags.Union) !== 0) {
    for (const part of nonNull.getTypes?.() ?? []) {
      if (collectContainerTypes(project, part, out, seen, context, depth + 1) === CHECKER_FAILED) {
        return CHECKER_FAILED;
      }
    }
    return;
  }
  out.push(nonNull);
  if (nonNull.isTypeReference?.()) {
    const args = cachedTypeArguments(project, nonNull, context);
    if (args === CHECKER_FAILED) return CHECKER_FAILED;
    for (const arg of args) {
      if (collectContainerTypes(project, arg, out, seen, context, depth + 1) === CHECKER_FAILED) {
        return CHECKER_FAILED;
      }
    }
  }
};

// Matches `srcType`'s concrete `selfOwnerKeys` against each item's
// `inheritingOwnerKeys` so an overriding subclass `D` never witnesses `C.ping`.
const matchingPendingForSource = (project, srcType, items, context) => {
  const info = typeNominalInfo(project, srcType, context);
  if (info === CHECKER_FAILED) return CHECKER_FAILED;
  if (!info || info.selfOwnerKeys.size === 0) return [];
  const matched = [];
  for (const item of items) {
    if (item.classInfo.isStatic !== info.isStaticCtor) continue;
    for (const key of info.selfOwnerKeys) {
      if (item.classInfo.inheritingOwnerKeys.has(key)) {
        matched.push(item);
        break;
      }
    }
  }
  return matched;
};

const recordWitnessForItems = (
  project,
  srcType,
  dstType,
  witnessNode,
  items,
  witnesses,
  context,
) => {
  const matchedItems = matchingPendingForSource(project, srcType, items, context);
  if (matchedItems === CHECKER_FAILED || matchedItems.length === 0) return matchedItems;

  const dstConstituents = unwrapReceiverTypes(project, dstType, context);
  if (dstConstituents === CHECKER_FAILED) return CHECKER_FAILED;
  const structuralDsts = [];
  for (const part of dstConstituents) {
    const ok = isProjectStructuralType(project, part, undefined, context);
    if (ok === CHECKER_FAILED) return CHECKER_FAILED;
    if (ok) structuralDsts.push(part);
  }
  if (structuralDsts.length === 0) return;

  const witnessFile = sourceFileIdentity(witnessNode.getSourceFile());
  for (const item of matchedItems) {
    for (const dst of structuralDsts) {
      const srcToDst = cachedAssignable(project, srcType, dst, context);
      if (srcToDst === CHECKER_FAILED) return CHECKER_FAILED;
      if (!srcToDst) continue;
      if (item.requiresInstantiationCheck) {
        const srcToTarget = cachedAssignable(project, srcType, item.targetType, context);
        if (srcToTarget === CHECKER_FAILED) return CHECKER_FAILED;
        if (!srcToTarget) continue;
      }
      const dstToTarget =
        dst.id === item.targetType.id
          ? true
          : cachedAssignable(project, dst, item.targetType, context);
      if (dstToTarget === CHECKER_FAILED) return CHECKER_FAILED;
      if (!dstToTarget) continue;
      const byFile = witnesses.get(item.pendingKey) ?? new Map();
      if (!byFile.has(witnessFile)) {
        const targetSym = item.targetType.getAliasSymbol?.() ?? item.targetType.getSymbol?.();
        byFile.set(witnessFile, {
          node: witnessNode,
          fromName: item.classInfo.ownerName,
          toName: targetSym?.name ?? item.entry.query.symbol.localName,
        });
        witnesses.set(item.pendingKey, byFile);
      }
      break;
    }
  }
};

const witnessFlowPairs = (project, srcType, dstType, node, items, witnesses, context) => {
  for (const item of items) {
    const path = item.binding.propertyPath ?? [];
    const projSrc = path.length > 0 ? projectTypeByPath(project, srcType, path, context) : srcType;
    const projDst = path.length > 0 ? projectTypeByPath(project, dstType, path, context) : dstType;
    if (projSrc === CHECKER_FAILED || projDst === CHECKER_FAILED) return CHECKER_FAILED;
    if (!projSrc || !projDst) continue;
    const pairs = [];
    if (collectFlowPairs(project, projSrc, projDst, pairs, context) === CHECKER_FAILED) {
      return CHECKER_FAILED;
    }
    for (const [src, dst] of pairs) {
      if (
        recordWitnessForItems(project, src, dst, node, [item], witnesses, context) ===
        CHECKER_FAILED
      ) {
        return CHECKER_FAILED;
      }
    }
  }
};

const witnessContainerValues = (project, argType, node, items, witnesses, context) => {
  for (const item of items) {
    const path = item.binding.propertyPath ?? [];
    const projArg = path.length > 0 ? projectTypeByPath(project, argType, path, context) : argType;
    if (projArg === CHECKER_FAILED) return CHECKER_FAILED;
    if (!projArg) continue;
    const carried = [];
    if (collectContainerTypes(project, projArg, carried, new Set(), context) === CHECKER_FAILED) {
      return CHECKER_FAILED;
    }
    for (const srcType of carried) {
      if (
        recordWitnessForItems(
          project,
          srcType,
          item.targetType,
          node,
          [item],
          witnesses,
          context,
        ) === CHECKER_FAILED
      ) {
        return CHECKER_FAILED;
      }
    }
  }
};

const buildForwardingMap = (project, paramBindingsByCallable, context) => {
  if (paramBindingsByCallable.size === 0) return;
  const forwardEdges = [];
  for (const sourceFile of projectSourceFiles(project)) {
    if (context.budgetExhausted) return;
    visitAst(sourceFile, (node) => {
      if (context.budgetExhausted || !isCallExpression(node) || !node.arguments?.length) return;
      const calleeKeys = resolveCallableKeys(project, node.expression, context);
      if (calleeKeys === CHECKER_FAILED || calleeKeys.length === 0) return;
      for (let i = 0; i < node.arguments.length; i += 1) {
        const arg = unwrapExpression(node.arguments[i]);
        if (!arg || !isIdentifier(arg)) continue;
        const rawSym = checkedCall(context, () => project.checker.getSymbolAtLocation(arg));
        if (rawSym === CHECKER_FAILED || !rawSym) continue;
        const sym = checkedResolveAlias(project, rawSym, context);
        if (sym === CHECKER_FAILED || !sym) continue;
        const decl = declarationsForSymbol(project, sym)[0];
        if (!decl || !isParameterDeclaration(decl)) continue;
        const outer = enclosingCallableOfParameter(decl);
        if (!outer) continue;
        if (
          decl.name &&
          isIdentifier(decl.name) &&
          isIdentifierReassignedInBody(outer.callable, decl.name.text)
        ) {
          continue;
        }
        const outerKey = stableNodeKey(outer.callable);
        for (const innerKey of calleeKeys) {
          forwardEdges.push({ innerKey, innerParam: i, outerKey, outerParam: outer.paramIndex });
        }
      }
    });
  }
  for (let hop = 0; hop < MAX_FORWARD_HOPS; hop += 1) {
    let added = false;
    for (const edge of forwardEdges) {
      const innerList = paramBindingsByCallable.get(edge.innerKey);
      if (!innerList) continue;
      const matching = innerList.filter((item) => item.binding.paramIndex === edge.innerParam);
      if (matching.length === 0) continue;
      const outerList = paramBindingsByCallable.get(edge.outerKey) ?? [];
      for (const item of matching) {
        const already = outerList.some(
          (existing) =>
            existing.pendingKey === item.pendingKey &&
            existing.binding.paramIndex === edge.outerParam,
        );
        if (!already) {
          outerList.push({
            ...item,
            binding: {
              kind: "param",
              callableKey: edge.outerKey,
              paramIndex: edge.outerParam,
              typeParamId: undefined,
              typeParamIndex: undefined,
              propertyPath: item.binding.propertyPath,
            },
          });
          added = true;
        }
      }
      paramBindingsByCallable.set(edge.outerKey, outerList);
    }
    if (!added) break;
  }
};

const scanDirectCallableCall = (project, node, items, witnesses, context) => {
  const args = node.arguments ?? [];
  const calleeType = checkedCall(context, () => project.checker.getTypeAtLocation(node.expression));
  if (calleeType === CHECKER_FAILED || !calleeType) return;
  const sigs = cachedSignaturesOfType(project, calleeType, SignatureKind.Call, context);
  if (sigs === CHECKER_FAILED || sigs.length === 0) return;

  const argTypes = [];
  for (const argNode of args) {
    const t = checkedCall(context, () => project.checker.getTypeAtLocation(argNode));
    if (t === CHECKER_FAILED) return;
    argTypes.push(t);
  }
  const sig = selectMatchingSignature(project, sigs, args, argTypes, context);
  if (sig === CHECKER_FAILED || !sig) return;

  const params = sig.getParameters?.() ?? [];
  const typeParams = signatureTypeParameters(project, sig, calleeType);
  const sigTpByIndex = [];
  const constraintByTpId = new Map();
  for (const tp of typeParams) {
    const tpType = checkedCall(context, () => project.checker.getTypeAtLocation(tp));
    if (tpType === CHECKER_FAILED) return;
    const constraint = tpType
      ? checkedCall(context, () => project.checker.getConstraintOfTypeParameter(tpType))
      : undefined;
    if (constraint === CHECKER_FAILED) return;
    sigTpByIndex.push({ tpId: tpType?.id, constraint });
    if (tpType && constraint) constraintByTpId.set(tpType.id, constraint);
  }

  const byParamIndex = new Map();
  for (const item of items) {
    const list = byParamIndex.get(item.binding.paramIndex) ?? [];
    list.push(item);
    byParamIndex.set(item.binding.paramIndex, list);
  }

  for (const [paramIndex, paramItems] of byParamIndex) {
    if (paramIndex >= args.length) continue;
    const argNode = args[paramIndex];
    const argType = argTypes[paramIndex];
    if (!argType) continue;

    const genericItems = paramItems.filter((item) => item.binding.typeParamId !== undefined);
    const nonGenericItems = paramItems.filter((item) => item.binding.typeParamId === undefined);

    if (genericItems.length > 0 && params.length > 0) {
      const paramSym = params[Math.min(paramIndex, params.length - 1)];
      const paramType = checkedCall(context, () => project.checker.getTypeOfSymbol(paramSym));
      if (paramType === CHECKER_FAILED) return;
      if (paramType) {
        for (const item of genericItems) {
          // Map overload type parameter by positional index when the selected
          // overload declaration differs from the implementation declaration.
          let targetTpId = item.binding.typeParamId;
          let constraint = constraintByTpId.get(targetTpId);
          if (!constraint && item.binding.typeParamIndex !== undefined) {
            const indexed = sigTpByIndex[item.binding.typeParamIndex];
            if (indexed?.tpId !== undefined && indexed.constraint) {
              targetTpId = indexed.tpId;
              constraint = indexed.constraint;
            }
          }
          if (!constraint) continue;
          const path = item.binding.propertyPath ?? [];
          const projArg =
            path.length > 0 ? projectTypeByPath(project, argType, path, context) : argType;
          const projParam =
            path.length > 0 ? projectTypeByPath(project, paramType, path, context) : paramType;
          if (projArg === CHECKER_FAILED || projParam === CHECKER_FAILED) return;
          if (!projArg || !projParam) continue;
          const actuals = [];
          const res = collectTypeParamActuals(
            project,
            projArg,
            path.length === 0 ? argNode : undefined,
            projParam,
            targetTpId,
            actuals,
            context,
          );
          if (res === CHECKER_FAILED) return;
          for (const actual of actuals) {
            if (
              recordWitnessForItems(
                project,
                actual,
                constraint,
                node,
                [item],
                witnesses,
                context,
              ) === CHECKER_FAILED
            ) {
              return;
            }
          }
        }
      }
    }

    if (nonGenericItems.length > 0) {
      const ctxType = checkedCall(context, () => project.checker.getContextualType(argNode));
      if (ctxType === CHECKER_FAILED) return;
      const paramSym = params[Math.min(paramIndex, params.length - 1)];
      const dstType =
        ctxType ??
        (paramSym
          ? checkedCall(context, () => project.checker.getTypeOfSymbol(paramSym))
          : undefined);
      if (dstType === CHECKER_FAILED || !dstType) continue;
      if (
        witnessFlowPairs(project, argType, dstType, node, nonGenericItems, witnesses, context) ===
        CHECKER_FAILED
      ) {
        return;
      }
    }
  }
};

const scanCallbackArguments = (project, node, byCallable, witnesses, context) => {
  for (const argNode of node.arguments ?? []) {
    const unwrappedArg = unwrapExpression(argNode);
    if (!unwrappedArg || (!isIdentifier(unwrappedArg) && !isPropertyAccessExpression(unwrappedArg)))
      continue;
    const argKeys = resolveCallableKeys(project, unwrappedArg, context);
    if (argKeys === CHECKER_FAILED) return;
    for (const key of argKeys) {
      const items = byCallable.get(key);
      if (!items || items.length === 0) continue;
      const ctxType = checkedCall(context, () => project.checker.getContextualType(argNode));
      const fnType = checkedCall(context, () => project.checker.getTypeAtLocation(argNode));
      if (ctxType === CHECKER_FAILED || fnType === CHECKER_FAILED || !ctxType || !fnType) continue;
      const ctxSigs = cachedSignaturesOfType(project, ctxType, SignatureKind.Call, context);
      const fnSigs = cachedSignaturesOfType(project, fnType, SignatureKind.Call, context);
      if (ctxSigs === CHECKER_FAILED || fnSigs === CHECKER_FAILED) return;
      if (ctxSigs.length === 0 || fnSigs.length === 0) continue;
      const ctxParams = ctxSigs[0].getParameters?.() ?? [];
      const fnParams = fnSigs[0].getParameters?.() ?? [];
      for (const item of items) {
        const idx = item.binding.paramIndex;
        if (idx >= ctxParams.length || idx >= fnParams.length) continue;
        const srcType = checkedCall(context, () => project.checker.getTypeOfSymbol(ctxParams[idx]));
        const dstType = checkedCall(context, () => project.checker.getTypeOfSymbol(fnParams[idx]));
        if (srcType === CHECKER_FAILED || dstType === CHECKER_FAILED) return;
        if (
          witnessFlowPairs(project, srcType, dstType, node, [item], witnesses, context) ===
          CHECKER_FAILED
        ) {
          return;
        }
      }
    }
  }
};

const scanMutationCall = (project, node, byClassKey, byVarKey, witnesses, context) => {
  if (!node.expression || !isPropertyAccessExpression(node.expression)) return;
  const recv = unwrapExpression(node.expression.expression);
  if (!recv) return;
  const args = node.arguments ?? [];
  const calledName = node.expression.name.text;

  if (byClassKey.size > 0) {
    const isDirectFieldMutation =
      isPropertyAccessExpression(recv) && MUTATION_METHOD_NAMES.has(calledName);
    const methodTarget = isDirectFieldMutation ? recv.expression : recv;
    const recvType = checkedCall(context, () => project.checker.getTypeAtLocation(methodTarget));
    if (recvType === CHECKER_FAILED) return;
    const recvInfo = recvType ? typeNominalInfo(project, recvType, context) : null;
    if (recvInfo === CHECKER_FAILED) return;
    if (recvInfo) {
      let methodDecls;
      if (!isDirectFieldMutation) {
        methodDecls = resolveCallableDeclarations(project, node.expression, context);
        if (methodDecls === CHECKER_FAILED) return;
      }
      for (const classKey of recvInfo.ownerKeys) {
        const items = byClassKey.get(classKey);
        if (!items || items.length === 0) continue;
        for (let argIdx = 0; argIdx < args.length; argIdx += 1) {
          const matchingItems = items.filter((item) =>
            isDirectFieldMutation
              ? recv.name.text === item.binding.memberName
              : methodDecls.some((decl) =>
                  callableFlowsParamToMember(decl, item.binding.memberName, argIdx),
                ),
          );
          if (matchingItems.length === 0) continue;
          const argType = checkedCall(context, () =>
            project.checker.getTypeAtLocation(args[argIdx]),
          );
          if (argType === CHECKER_FAILED || !argType) continue;
          if (
            witnessContainerValues(project, argType, node, matchingItems, witnesses, context) ===
            CHECKER_FAILED
          ) {
            return;
          }
        }
      }
    }
  }

  if (byVarKey.size > 0 && MUTATION_METHOD_NAMES.has(calledName) && isIdentifier(recv)) {
    const rawSym = checkedCall(context, () => project.checker.getSymbolAtLocation(recv));
    if (rawSym === CHECKER_FAILED) return;
    const sym = checkedResolveAlias(project, rawSym, context);
    if (sym === CHECKER_FAILED) return;
    const decl = declarationsForSymbol(project, sym)[0];
    const items = decl ? byVarKey.get(stableDeclarationKey(decl, "value")) : undefined;
    if (!items || items.length === 0) return;
    for (const argNode of args) {
      const argType = checkedCall(context, () => project.checker.getTypeAtLocation(argNode));
      const ctxType = checkedCall(context, () => project.checker.getContextualType(argNode));
      if (argType === CHECKER_FAILED || ctxType === CHECKER_FAILED) return;
      if (
        witnessFlowPairs(project, argType, ctxType, node, items, witnesses, context) ===
        CHECKER_FAILED
      ) {
        return;
      }
    }
  }
};

const scanNewContainer = (project, node, byClassKey, witnesses, context) => {
  const calleeType = checkedCall(context, () => project.checker.getTypeAtLocation(node.expression));
  if (calleeType === CHECKER_FAILED || !calleeType) return;
  const calleeInfo = typeNominalInfo(project, calleeType, context);
  if (calleeInfo === CHECKER_FAILED || !calleeInfo) return;
  const sigs = cachedSignaturesOfType(project, calleeType, SignatureKind.Construct, context);
  if (sigs === CHECKER_FAILED) return;
  const ctorDecls = sigs
    .map((sig) => sig.declaration?.resolve?.(project) ?? sig.declaration)
    .filter((decl) => Boolean(decl && isConstructorDeclaration(decl)));
  if (ctorDecls.length === 0) return;

  for (const classKey of calleeInfo.ownerKeys) {
    const items = byClassKey.get(classKey);
    if (!items || items.length === 0) continue;
    for (let argIdx = 0; argIdx < node.arguments.length; argIdx += 1) {
      const matchingItems = items.filter((item) =>
        ctorDecls.some((ctor) => callableFlowsParamToMember(ctor, item.binding.memberName, argIdx)),
      );
      if (matchingItems.length === 0) continue;
      const argType = checkedCall(context, () =>
        project.checker.getTypeAtLocation(node.arguments[argIdx]),
      );
      if (argType === CHECKER_FAILED || !argType) continue;
      if (
        witnessContainerValues(project, argType, node, matchingItems, witnesses, context) ===
        CHECKER_FAILED
      ) {
        return;
      }
    }
  }
};

const scanAssignmentFlow = (project, node, byClassKey, byVarKey, witnesses, context) => {
  const lhs = unwrapExpression(node.left);
  if (!lhs) return;
  if (isIdentifier(lhs) && byVarKey.size > 0) {
    const rawSym = checkedCall(context, () => project.checker.getSymbolAtLocation(lhs));
    if (rawSym === CHECKER_FAILED) return;
    const sym = checkedResolveAlias(project, rawSym, context);
    if (sym === CHECKER_FAILED) return;
    const decl = declarationsForSymbol(project, sym)[0];
    const items = decl ? byVarKey.get(stableDeclarationKey(decl, "value")) : undefined;
    if (!items || items.length === 0) return;
    const srcType = checkedCall(context, () => project.checker.getTypeAtLocation(node.right));
    const dstType = checkedCall(context, () => project.checker.getTypeAtLocation(lhs));
    if (srcType === CHECKER_FAILED || dstType === CHECKER_FAILED) return;
    witnessFlowPairs(project, srcType, dstType, node, items, witnesses, context);
  } else if (isPropertyAccessExpression(lhs) && byClassKey.size > 0) {
    const recvType = checkedCall(context, () => project.checker.getTypeAtLocation(lhs.expression));
    if (recvType === CHECKER_FAILED || !recvType) return;
    const recvInfo = typeNominalInfo(project, recvType, context);
    if (recvInfo === CHECKER_FAILED || !recvInfo) return;
    const writtenField = lhs.name.text;
    for (const classKey of recvInfo.ownerKeys) {
      const items = byClassKey
        .get(classKey)
        ?.filter((item) => item.binding.memberName === writtenField);
      if (!items || items.length === 0) continue;
      const srcType = checkedCall(context, () => project.checker.getTypeAtLocation(node.right));
      if (srcType === CHECKER_FAILED || !srcType) continue;
      if (
        witnessContainerValues(project, srcType, node, items, witnesses, context) === CHECKER_FAILED
      ) {
        return;
      }
    }
  }
};

const scanBindingFlowsInFile = (project, sourceFile, indexes, witnesses, context) => {
  const { byCallable, byClassKey, byVarKey } = indexes;

  visitAst(sourceFile, (node) => {
    if (context.budgetExhausted) return;
    if (isCallExpression(node) && (node.arguments?.length ?? 0) > 0) {
      if (byCallable.size > 0) {
        const calleeKeys = resolveCallableKeys(project, node.expression, context);
        if (calleeKeys === CHECKER_FAILED) return;
        for (const calleeKey of calleeKeys) {
          const items = byCallable.get(calleeKey);
          if (items && items.length > 0) {
            scanDirectCallableCall(project, node, items, witnesses, context);
          }
        }
        scanCallbackArguments(project, node, byCallable, witnesses, context);
      }
      scanMutationCall(project, node, byClassKey, byVarKey, witnesses, context);
      return;
    }
    if (isNewExpression(node) && byClassKey.size > 0 && (node.arguments?.length ?? 0) > 0) {
      scanNewContainer(project, node, byClassKey, witnesses, context);
      return;
    }
    if (isVariableDeclaration(node) && byVarKey.size > 0 && node.initializer) {
      const items = byVarKey.get(stableDeclarationKey(node, "value"));
      if (!items || items.length === 0) return;
      const srcType = checkedCall(context, () =>
        project.checker.getTypeAtLocation(node.initializer),
      );
      const dstType = checkedCall(context, () => project.checker.getTypeAtLocation(node));
      if (srcType === CHECKER_FAILED || dstType === CHECKER_FAILED) return;
      witnessFlowPairs(project, srcType, dstType, node, items, witnesses, context);
      return;
    }
    if (
      isBinaryExpression(node) &&
      node.operatorToken?.kind === SyntaxKind.EqualsToken &&
      (byVarKey.size > 0 || byClassKey.size > 0)
    ) {
      scanAssignmentFlow(project, node, byClassKey, byVarKey, witnesses, context);
    }
  });
};

const recordStructuralUse = (root, state, entry, callNode, witness, witnessFile, locate) => {
  const id = entry.query.id;
  if (isRepeatedUse(state.mappedUsesByQuery.get(id), callNode, witnessFile)) return;
  state.totalByQuery.set(id, state.totalByQuery.get(id) + 1);
  state.directFilesByQuery.get(id).add(sourceFileIdentity(callNode.getSourceFile()));
  recordBoundedUse(
    state.evidenceByQuery.get(id),
    {
      ...locate(root, callNode),
      role: "structural-call",
      source: "checker",
      namespace: "value",
      via: [
        {
          ...locate(root, witness.node),
          from_name: witness.fromName,
          to_name: witness.toName,
          relation: "structural-flow",
        },
      ],
    },
    entry.query.operation,
    state.evidenceLimit,
  );
};

const resolveSiteReceiverTypes = (project, sites, context) => {
  const accessNodes = [];
  const accessIndexes = new Map();
  sites.forEach(({ access }, index) => {
    if (access.kind === "access") {
      accessIndexes.set(index, accessNodes.length);
      accessNodes.push(access.receiver);
    }
  });
  let batchedTypes = [];
  if (accessNodes.length > 0) {
    batchedTypes = checkedCall(context, () => project.checker.getTypeAtLocation(accessNodes));
  }
  return sites.map(({ access }, index) => {
    if (access.kind === "access") {
      return batchedTypes === CHECKER_FAILED
        ? CHECKER_FAILED
        : batchedTypes?.[accessIndexes.get(index)];
    }
    return checkedCall(context, () => patternSourceType(project, access.pattern));
  });
};

const evaluateProjectSites = (root, state, project, sites, locate) => {
  const activeSites = sites
    .map((site) => ({
      ...site,
      candidates: site.candidates.filter((entry) => !hasDecidingContract(entry)),
    }))
    .filter((site) => site.candidates.length > 0);
  if (activeSites.length === 0) return;

  const uniqueEntries = new Set(activeSites.flatMap((site) => site.candidates));
  const candidateOwnerKeys = new Set();
  let hasStaticCandidates = false;
  for (const entry of uniqueEntries) {
    const ownerContext = entry.resolved.ownerContexts.find((owner) => owner.project === project);
    if (!ownerContext || isNonPublicMember(ownerContext.declaration)) continue;
    const owner = ownerDeclaration(ownerContext.declaration);
    if (!isClassNode(owner)) continue;
    candidateOwnerKeys.add(stableDeclarationKey(owner, "value"));
    if (hasModifier(ownerContext.declaration, SyntaxKind.StaticKeyword)) {
      hasStaticCandidates = true;
    }
  }

  const context = createProjectContext(hasStaticCandidates);
  const derivedByAncestor = collectProjectDerivedClasses(project, candidateOwnerKeys, context);
  const inScopeSiteEntries = new Set(
    activeSites
      .filter((site) => isFileInScope(state, sourceFileIdentity(site.node.getSourceFile())))
      .flatMap((site) => site.candidates),
  );
  if (derivedByAncestor === CHECKER_FAILED) {
    for (const entry of uniqueEntries) {
      if (state.totalByQuery.get(entry.query.id) > 0 || hasDecidingContract(entry)) continue;
      recordSymbolUncertainty(state, entry, "virtual-dispatch", inScopeSiteEntries.has(entry));
    }
    return;
  }

  const tier1Sites = [];
  const unresolvedPending = new Map();
  const inScopeTier2Entries = new Set();
  const outOfScopeTier2Entries = new Set();
  const markTier2 = (entry, siteInScope) =>
    (siteInScope ? inScopeTier2Entries : outOfScopeTier2Entries).add(entry);

  const receiverTypes = resolveSiteReceiverTypes(project, activeSites, context);

  activeSites.forEach(({ node, access, candidates }, siteIndex) => {
    const siteInScope = isFileInScope(state, sourceFileIdentity(node.getSourceFile()));
    const rawReceiver = receiverTypes[siteIndex];
    if (rawReceiver === CHECKER_FAILED) {
      candidates.forEach((entry) => markTier2(entry, siteInScope));
      return;
    }
    const constituents = unwrapReceiverTypes(project, rawReceiver, context);
    if (constituents === CHECKER_FAILED) {
      candidates.forEach((entry) => markTier2(entry, siteInScope));
      return;
    }
    if (constituents.length === 0) return;
    const memberName = node.text;
    let cachedSiteBinding;

    const getSiteBinding = () => {
      if (cachedSiteBinding === undefined) {
        cachedSiteBinding = resolveSiteBinding(project, access, rawReceiver, context);
      }
      return cachedSiteBinding;
    };

    for (const constituent of constituents) {
      const props = cachedPropertiesOfType(project, constituent, context);
      if (props === CHECKER_FAILED) {
        candidates.forEach((entry) => markTier2(entry, siteInScope));
        continue;
      }
      if (props.length === 0) continue;
      const memberProp = cachedPropertyOfType(project, constituent, memberName, context);
      if (memberProp === CHECKER_FAILED) {
        candidates.forEach((entry) => markTier2(entry, siteInScope));
        continue;
      }
      if (!memberProp) continue;

      const projectStructural = isProjectStructuralType(project, constituent, memberName, context);
      if (projectStructural === CHECKER_FAILED) {
        candidates.forEach((entry) => markTier2(entry, siteInScope));
        continue;
      }

      for (const entry of candidates) {
        const classInfo = resolveCandidateClassInfo(project, entry, derivedByAncestor, context);
        if (classInfo === CHECKER_FAILED) {
          markTier2(entry, siteInScope);
          continue;
        }
        if (!classInfo) continue;
        if (!matchesStructuralAccessorDirection(classInfo.declaration, access)) continue;

        let matchedDirect = false;
        let hasGenericPossibility = false;
        let failed = false;
        for (const effective of classInfo.effectiveClasses) {
          if (!effective.classType) {
            failed = true;
            break;
          }
          const assignable = cachedAssignable(project, effective.classType, constituent, context);
          if (assignable === CHECKER_FAILED) {
            failed = true;
            break;
          }
          if (assignable) {
            matchedDirect = true;
            break;
          }
          if (effective.isGenericClass) hasGenericPossibility = true;
        }
        if (failed) {
          markTier2(entry, siteInScope);
          continue;
        }
        if (!matchedDirect && !hasGenericPossibility) continue;

        if (!projectStructural) {
          markTier2(entry, siteInScope);
          continue;
        }

        const binding = getSiteBinding();
        if (binding === CHECKER_FAILED || !binding) {
          markTier2(entry, siteInScope);
          continue;
        }

        const pathKey = (binding.propertyPath ?? []).join(".");
        const bindingKey =
          binding.kind === "param"
            ? `p:${binding.callableKey}:${binding.paramIndex}:${binding.typeParamId ?? ""}:${pathKey}`
            : binding.kind === "class-member"
              ? `c:${binding.classKey}:${binding.memberName}:${binding.typeParamId ?? ""}:${pathKey}`
              : `v:${binding.symbolKey}:${binding.typeParamId ?? ""}:${pathKey}`;
        const pendingKey = `${entry.query.id}\0${constituent.id}\0${bindingKey}`;
        tier1Sites.push({ pendingKey, entry, node, targetType: constituent, siteInScope });
        if (!unresolvedPending.has(pendingKey)) {
          unresolvedPending.set(pendingKey, {
            pendingKey,
            entry,
            classInfo,
            targetType: constituent,
            binding,
            requiresInstantiationCheck: !matchedDirect && hasGenericPossibility,
          });
        }
      }
    }
  });

  const witnesses = new Map();
  if (unresolvedPending.size > 0 && !context.budgetExhausted) {
    const byCallable = new Map();
    const byClassKey = new Map();
    const byVarKey = new Map();
    for (const item of unresolvedPending.values()) {
      if (item.binding.kind === "param") {
        const list = byCallable.get(item.binding.callableKey) ?? [];
        list.push(item);
        byCallable.set(item.binding.callableKey, list);
      } else if (item.binding.kind === "class-member") {
        const list = byClassKey.get(item.binding.classKey) ?? [];
        list.push(item);
        byClassKey.set(item.binding.classKey, list);
      } else if (item.binding.kind === "variable") {
        const list = byVarKey.get(item.binding.symbolKey) ?? [];
        list.push(item);
        byVarKey.set(item.binding.symbolKey, list);
      }
    }
    buildForwardingMap(project, byCallable, context);
    const indexes = { byCallable, byClassKey, byVarKey };
    for (const sourceFile of projectSourceFiles(project)) {
      if (context.budgetExhausted) break;
      scanBindingFlowsInFile(project, sourceFile, indexes, witnesses, context);
    }
  }

  const creditedKeys = new Set();
  for (const site of tier1Sites) {
    const witnessByFile = witnesses.get(site.pendingKey);
    if (witnessByFile && witnessByFile.size > 0) {
      for (const [witnessFile, witness] of witnessByFile) {
        const dedupKey = `${site.entry.query.id}\0${sourceFileIdentity(site.node.getSourceFile())}\0${site.node.pos}\0${witnessFile}`;
        if (!creditedKeys.has(dedupKey)) {
          creditedKeys.add(dedupKey);
          recordStructuralUse(root, state, site.entry, site.node, witness, witnessFile, locate);
        }
      }
    } else {
      markTier2(site.entry, site.siteInScope);
    }
  }

  for (const entry of inScopeTier2Entries) {
    if (state.totalByQuery.get(entry.query.id) > 0 || hasDecidingContract(entry)) continue;
    recordSymbolUncertainty(state, entry, "virtual-dispatch", true);
  }
  for (const entry of outOfScopeTier2Entries) {
    if (
      inScopeTier2Entries.has(entry) ||
      state.totalByQuery.get(entry.query.id) > 0 ||
      hasDecidingContract(entry)
    ) {
      continue;
    }
    recordSymbolUncertainty(state, entry, "virtual-dispatch", false);
  }
};

/**
 * Resolves structural-interface and generic-constraint class-member accesses
 * collected during the symbol-use scan:
 * - Tier 1: credits assignable project-declared structural receivers with a
 *   site-bound nominal class-to-receiver flow as `confirmed-used`
 *   (`role: "structural-call"` with `structural-flow` witness provenance).
 * - Tier 2: abstains with `virtual-dispatch` when assignability holds without
 *   witnessed flow, against external/non-structural receivers, for unproved
 *   generic instantiations, on checker errors, or on budget exhaustion,
 *   withholding `closed_world_eligible` / auto-fix.
 */
export const resolveStructuralMemberUses = (root, state, locate, classMemberEntrySetForProject) => {
  if (state.skippedSharedFilesByProject && classMemberEntrySetForProject) {
    for (const [project, skippedFiles] of state.skippedSharedFilesByProject) {
      collectSkippedSharedFileSites(
        state,
        project,
        classMemberEntrySetForProject(state, project),
        skippedFiles,
      );
    }
  }
  if (state.structuralAccessSites.length === 0) return;
  const sitesByProject = new Map();
  for (const site of state.structuralAccessSites) {
    const list = sitesByProject.get(site.project) ?? [];
    list.push(site);
    sitesByProject.set(site.project, list);
  }
  for (const [project, sites] of sitesByProject) {
    evaluateProjectSites(root, state, project, sites, locate);
  }
};
