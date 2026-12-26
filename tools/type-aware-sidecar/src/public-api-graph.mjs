// The exports of the package entry points, and the project types that their
// signatures name.

import { ast, sync } from "./backend.mjs";
import { isPrivateTypeLeakTarget } from "./private-type-leaks.mjs";
import {
  declarationName,
  declarationNamespaces,
  declarationsForSymbol,
  isDeclaration,
  isProjectSource,
  resolveAlias,
  sourceFileIdentity,
  stableDeclarationKey,
  stableSymbolIdentity,
  symbolForDeclaration,
} from "./semantic-identity.mjs";
import { signatureFingerprint } from "./signature-fingerprint.mjs";
import { isTypePosition, location } from "./source-position.mjs";

const { SignatureKind, SymbolFlags } = sync;
const {
  isClassDeclaration,
  isClassExpression,
  isExportDeclaration,
  isFunctionBody,
  isIdentifier,
  isImportTypeNode,
  isPrivateIdentifier,
  isQualifiedName,
  isSourceFile,
  isTypeQueryNode,
} = ast;

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

/** The distinct values in the order of the JSON text of their projection. */
export const uniqueSorted = (values, projection = (value) => value) =>
  [...new Map(values.map((value) => [JSON.stringify(projection(value)), value])).values()].toSorted(
    (left, right) =>
      compareText(JSON.stringify(projection(left)), JSON.stringify(projection(right))),
  );

const isPrivateMember = (node) =>
  Boolean(node.name && isPrivateIdentifier(node.name)) ||
  Boolean(node.modifiers?.some((modifier) => modifier.getText(node.getSourceFile()) === "private"));

const skipTypeReferenceNode = (declaration, node) => {
  if (isFunctionBody(node)) return true;
  return node !== declaration && isDeclaration(node) && isPrivateMember(node);
};

const isTypeofNode = (node) => isTypeQueryNode(node) || (isImportTypeNode(node) && node.isTypeOf);

const scanTypeReferenceNode = (declaration, nodes, node) => {
  if (skipTypeReferenceNode(declaration, node)) return;
  if (isIdentifier(node) && isTypePosition(node)) nodes.typeNames.push(node);
  if (isTypeofNode(node)) nodes.typeofNodes.push(node);
  node.forEachChild((child) => {
    scanTypeReferenceNode(declaration, nodes, child);
    return undefined;
  });
};

/** The type names of a signature, and the `typeof` nodes that read the type of a value. */
const typeReferenceNodes = (declaration) => {
  const nodes = { typeNames: [], typeofNodes: [] };
  scanTypeReferenceNode(declaration, nodes, declaration);
  return nodes;
};

// `resolveAlias` keeps the alias when its module request does not resolve.
const isUnresolvedAlias = (target) => (target.flags & SymbolFlags.Alias) !== 0;

const isInInitializer = (declaration, node) => {
  for (let current = node; current !== declaration; current = current.parent) {
    if (current.parent.initializer === current) return true;
  }
  return false;
};

const isImportTypeName = (node) => {
  const parent = node.parent;
  return isImportTypeNode(parent) || (isQualifiedName(parent) && isImportTypeName(parent));
};

/** Whether a type name comes from a module request that does not resolve. */
const isUnresolvedTypeName = (declaration, node, target) =>
  !isInInitializer(declaration, node) &&
  (target ? isUnresolvedAlias(target) : isImportTypeName(node));

/** Whether a `typeof` in the signature reads a value that the checker cannot type. */
const hasUntypedTypeof = (project, declaration, typeofNodes) => {
  const nodes = typeofNodes.filter((node) => !isInInitializer(declaration, node));
  return (
    nodes.length > 0 && project.checker.getTypeAtLocation(nodes).some((type) => type?.isErrorType())
  );
};

// The names behind `export * from` a module that does not resolve are not in
// the exports of the entry point.
const recordUnresolvedStarExports = (project, entryPoint, untypedExports) => {
  const seen = new Set([entryPoint]);
  for (const sourceFile of seen) {
    const specifiers = sourceFile.statements
      .filter((statement) => isExportDeclaration(statement) && !statement.exportClause)
      .map((statement) => statement.moduleSpecifier)
      .filter(Boolean);
    if (specifiers.length === 0) continue;
    project.checker.getSymbolAtLocation(specifiers).forEach((symbol, index) => {
      if (!symbol) {
        untypedExports.add(`${sourceFileIdentity(sourceFile)}\0* ${specifiers[index].text}`);
      }
      declarationsForSymbol(project, symbol)
        .filter((declaration) => isSourceFile(declaration) && isProjectSource(project, declaration))
        .forEach((declaration) => seen.add(declaration));
    });
  }
};

const publicExportsFrom = (project, sourceFile, untypedExports) => {
  const moduleSymbol = project.checker.getSymbolAtLocation(sourceFile);
  if (!moduleSymbol) return [];
  recordUnresolvedStarExports(project, sourceFile, untypedExports);
  return project.checker.getExportsOfModule(moduleSymbol).flatMap((exportedSymbol) => {
    const target = resolveAlias(project.checker, exportedSymbol);
    return declarationsForSymbol(project, target)
      .filter((declaration) => isProjectSource(project, declaration.getSourceFile()))
      .map((declaration) => {
        const namespace = declarationNamespaces(declaration).has("type") ? "type" : "value";
        return {
          exportedName: exportedSymbol.name,
          declaration,
          namespace,
          key: stableDeclarationKey(declaration, namespace),
          entryPoint: sourceFile,
        };
      });
  });
};

const collectPublicExports = (project, entryPoints, untypedExports) => {
  const exports = [];
  const publicKeys = new Set();
  entryPoints
    .flatMap((sourceFile) => publicExportsFrom(project, sourceFile, untypedExports))
    .forEach((entry) => {
      publicKeys.add(entry.key);
      exports.push(entry);
    });
  return { exports, publicKeys };
};

const publicTypeDeclaration = (project, declaration) =>
  isProjectSource(project, declaration.getSourceFile()) &&
  isDeclaration(declaration) &&
  declarationNamespaces(declaration).has("type");

const safeCheckerValue = (operation, fallback) => {
  try {
    return operation() ?? fallback;
  } catch {
    return fallback;
  }
};

const checkerNamedTypeDeclarations = (project, type) => {
  const symbols = [type.getAliasSymbol(), type.getSymbol()].filter(Boolean);
  const declarations = symbols.flatMap((symbol) =>
    declarationsForSymbol(project, resolveAlias(project.checker, symbol)),
  );
  return uniqueSorted(
    declarations.filter(
      (declaration) => isDeclaration(declaration) && declarationNamespaces(declaration).has("type"),
    ),
    (declaration) => stableDeclarationKey(declaration, "type"),
  );
};

const signatureTypes = (project, type, anchor) =>
  [SignatureKind.Call, SignatureKind.Construct].flatMap((kind) =>
    safeCheckerValue(() => project.checker.getSignaturesOfType(type, kind), []).flatMap(
      (signature) => [
        safeCheckerValue(() => project.checker.getReturnTypeOfSignature(signature), undefined),
        ...signature.getParameters().map((parameter) => {
          const declaration =
            declarationsForSymbol(project, parameter).find((candidate) =>
              isProjectSource(project, candidate.getSourceFile()),
            ) ?? anchor;
          return safeCheckerValue(
            () => project.checker.getTypeOfSymbolAtLocation(parameter, declaration),
            undefined,
          );
        }),
      ],
    ),
  );

const checkerTypeChildren = (project, type, anchor, hasNamedDeclaration) => {
  if (type.isTypeParameter()) {
    const constraint = safeCheckerValue(() => project.checker.getConstraintOfTypeParameter(type));
    return constraint ? [constraint] : [];
  }
  const structural = [
    ...(type.getTypes() ?? []),
    ...safeCheckerValue(() => type.getAliasTypeArguments(), []),
    // On tsrs, this call panics to stderr for a type that is not a reference.
    ...(type.isTypeReference()
      ? safeCheckerValue(() => project.checker.getTypeArguments(type), [])
      : []),
  ].filter(Boolean);
  if (hasNamedDeclaration) return structural;
  const direct = [...structural, ...signatureTypes(project, type, anchor)];
  if (direct.length > 0) return direct;
  return safeCheckerValue(() => project.checker.getPropertiesOfType(type), []).flatMap(
    (property) => {
      const declaration =
        declarationsForSymbol(project, property).find((candidate) =>
          isProjectSource(project, candidate.getSourceFile()),
        ) ?? anchor;
      const propertyType = safeCheckerValue(
        () => project.checker.getTypeOfSymbolAtLocation(property, declaration),
        undefined,
      );
      return propertyType ? [propertyType] : [];
    },
  );
};

const publicApiEdge = (root, exported, declaration, evidence) => ({
  source: stableSymbolIdentity(
    root,
    exported.declaration,
    exported.namespace,
    exported.exportedName,
  ),
  target: stableSymbolIdentity(
    root,
    declaration,
    "type",
    declarationName(declaration) ?? "default",
  ),
  relation: "public API depends on",
  evidence,
});

const recordPublicApiEdge = (root, project, state, exported, declaration, evidence) => {
  const targetKey = stableDeclarationKey(declaration, "type");
  if (targetKey === exported.key) return;
  const edgeKey = `${exported.key}\0${targetKey}`;
  if (state.seenEdges.has(edgeKey)) return;
  state.seenEdges.add(edgeKey);
  const edge = publicApiEdge(root, exported, declaration, evidence);
  state.edges.push(edge);
  if (isPrivateTypeLeakTarget(project, state, exported, declaration, targetKey)) {
    state.leaks.push({
      exposed_symbol: edge.source,
      private_declaration: edge.target,
      relation: "public-signature-private-type",
      evidence,
    });
  }
};

// A member without a type annotation has no type name to scan.
const inferredMemberTypes = (project, { declaration }) =>
  isClassDeclaration(declaration) || isClassExpression(declaration)
    ? declaration.members
        .filter((member) => member.name && !member.type && !isPrivateMember(member))
        .map((member) => symbolForDeclaration(project, member))
        .filter(Boolean)
        .map((symbol) =>
          safeCheckerValue(
            () => project.checker.getTypeOfSymbolAtLocation(symbol, declaration),
            undefined,
          ),
        )
    : [];

const inspectDeclarationCheckerType = (project, declaration, onNamedDeclaration) => {
  const symbol = symbolForDeclaration(project, declaration);
  if (!symbol) return false;
  const target = resolveAlias(project.checker, symbol);
  const initial = safeCheckerValue(
    () => project.checker.getTypeOfSymbolAtLocation(target, declaration),
    undefined,
  );
  if (!initial) return false;
  // The checker gives the error type as the value type of a symbol without a
  // value: an interface, a type alias, or a namespace that holds only types.
  const isTypeOnly =
    (target.flags & SymbolFlags.Value) === 0 && !isUnresolvedAlias(target) && initial.isErrorType();
  const pending = [
    ...(isTypeOnly ? [] : [initial]),
    ...inferredMemberTypes(project, { declaration }),
  ];
  const seen = new Set();
  let hasErrorType = false;
  while (pending.length > 0) {
    const type = pending.pop();
    if (!type || seen.has(type.id)) continue;
    seen.add(type.id);
    if (type.isErrorType()) hasErrorType = true;
    const namedDeclarations = checkerNamedTypeDeclarations(project, type);
    const declarations = namedDeclarations.filter((candidate) =>
      isProjectSource(project, candidate.getSourceFile()),
    );
    declarations.forEach(onNamedDeclaration);
    pending.push(...checkerTypeChildren(project, type, declaration, namedDeclarations.length > 0));
  }
  return hasErrorType;
};

const scanCheckerType = (root, project, state, exported, directReferencedDecls) => {
  const evidence = location(root, exported.declaration);
  const hasErrorType = inspectDeclarationCheckerType(
    project,
    exported.declaration,
    (declaration) => {
      recordPublicApiEdge(root, project, state, exported, declaration, evidence);
      directReferencedDecls.push(declaration);
    },
  );
  if (hasErrorType) state.untypedExports.add(exported.key);
};

const declarationGapInfo = (project, state, declaration) => {
  const key = stableDeclarationKey(declaration, "type");
  const cached = state.declarationGapCache.get(key);
  if (cached) return cached;

  let hasDirectGap = false;
  const referencedByKey = new Map();
  const addReferenced = (candidate) => {
    const candidateKey = stableDeclarationKey(candidate, "type");
    if (candidateKey !== key && !referencedByKey.has(candidateKey)) {
      referencedByKey.set(candidateKey, candidate);
    }
  };

  const { typeNames, typeofNodes } = typeReferenceNodes(declaration);
  const symbols = project.checker.getSymbolAtLocation(typeNames);
  typeNames.forEach((node, index) => {
    if (isInInitializer(declaration, node)) return;
    const target = resolveAlias(project.checker, symbols[index]);
    if (isUnresolvedTypeName(declaration, node, target)) {
      hasDirectGap = true;
    }
    declarationsForSymbol(project, target)
      .filter((candidate) => publicTypeDeclaration(project, candidate))
      .forEach(addReferenced);
  });
  if (hasUntypedTypeof(project, declaration, typeofNodes)) {
    hasDirectGap = true;
  }
  if (inspectDeclarationCheckerType(project, declaration, addReferenced)) {
    hasDirectGap = true;
  }

  const info = { hasDirectGap, referencedDecls: [...referencedByKey.values()] };
  state.declarationGapCache.set(key, info);
  return info;
};

const hasReachableTypeGap = (project, state, exportedKey, directReferencedDecls) => {
  const visited = new Set([exportedKey]);
  const visitedTypeKeys = [];
  const pending = [...directReferencedDecls];
  while (pending.length > 0) {
    const candidate = pending.pop();
    const key = stableDeclarationKey(candidate, "type");
    if (visited.has(key)) continue;
    const cached = state.reachableGapCache.get(key);
    if (cached === true) return true;
    if (cached === false) continue;
    visited.add(key);
    visitedTypeKeys.push(key);
    const info = declarationGapInfo(project, state, candidate);
    if (info.hasDirectGap) {
      state.reachableGapCache.set(key, true);
      return true;
    }
    for (const next of info.referencedDecls) {
      pending.push(next);
    }
  }
  for (const key of visitedTypeKeys) {
    state.reachableGapCache.set(key, false);
  }
  return false;
};

const scanPublicExport = (root, project, state, exported) => {
  const directReferencedDecls = [];
  const { typeNames, typeofNodes } = typeReferenceNodes(exported.declaration);
  const symbols = project.checker.getSymbolAtLocation(typeNames);
  typeNames.forEach((node, index) => {
    const target = resolveAlias(project.checker, symbols[index]);
    const inInitializer = isInInitializer(exported.declaration, node);
    if (isUnresolvedTypeName(exported.declaration, node, target)) {
      state.untypedExports.add(exported.key);
    }
    declarationsForSymbol(project, target)
      .filter((declaration) => publicTypeDeclaration(project, declaration))
      .forEach((declaration) => {
        recordPublicApiEdge(root, project, state, exported, declaration, location(root, node));
        if (!inInitializer) {
          directReferencedDecls.push(declaration);
        }
      });
  });
  if (hasUntypedTypeof(project, exported.declaration, typeofNodes)) {
    state.untypedExports.add(exported.key);
  }
  scanCheckerType(root, project, state, exported, directReferencedDecls);
  if (
    !state.untypedExports.has(exported.key) &&
    directReferencedDecls.length > 0 &&
    hasReachableTypeGap(project, state, exported.key, directReferencedDecls)
  ) {
    state.untypedExports.add(exported.key);
  }
};

const collectPublicApiEdges = (root, project, exports, { publicKeys, untypedExports }) => {
  const state = {
    edges: [],
    leaks: [],
    seenEdges: new Set(),
    publicKeys,
    untypedExports,
    moduleExportsCache: new Map(),
    declarationGapCache: new Map(),
    reachableGapCache: new Map(),
  };
  exports.forEach((exported) => scanPublicExport(root, project, state, exported));
  return state;
};

const comparableSymbolIdentity = ({ path: filePath, namespace, local_name, line, col }) =>
  JSON.stringify([filePath, namespace, local_name, line, col]);

const sameSymbolIdentity = (left, right) =>
  comparableSymbolIdentity(left) === comparableSymbolIdentity(right);

const referencedTypes = (edges, exposed) =>
  edges
    .filter((edge) => sameSymbolIdentity(edge.source, exposed))
    .map((edge) => ({ declaration: edge.target, relation: edge.relation }))
    .toSorted((left, right) => compareText(JSON.stringify(left), JSON.stringify(right)));

export const publicApiEntry = (root, project, edges, entry) => {
  const exposed = stableSymbolIdentity(
    root,
    entry.declaration,
    entry.namespace,
    entry.exportedName,
  );
  return {
    exposed,
    origin: exposed,
    signature_fingerprint: signatureFingerprint(project, entry),
    referenced_types: referencedTypes(edges, exposed),
  };
};

/** The input gaps of a query that reads the public signatures. */
export const signatureInputGaps = (untypedExports) =>
  untypedExports.size > 0 ? [{ kind: "untyped-public-signature", count: untypedExports.size }] : [];

/**
 * The exports of `entryPoints`, the type edges and private type leaks of their
 * signatures, and `untypedExports`: a key for each export that the checker
 * cannot type, because its signature reaches the error type or its module
 * request does not resolve.
 */
export const publicApiGraph = (root, project, entryPoints) => {
  const untypedExports = new Set();
  const { exports, publicKeys } = collectPublicExports(project, entryPoints, untypedExports);
  const { edges, leaks } = collectPublicApiEdges(root, project, exports, {
    publicKeys,
    untypedExports,
  });
  return { exports, edges, leaks, untypedExports };
};
