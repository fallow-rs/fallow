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
  stableDeclarationKey,
  stableSymbolIdentity,
  symbolForDeclaration,
} from "./semantic-identity.mjs";
import { signatureFingerprint } from "./signature-fingerprint.mjs";
import { isTypePosition, location } from "./source-position.mjs";

const { SignatureKind } = sync;
const { isFunctionBody, isIdentifier, isPrivateIdentifier } = ast;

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

const scanTypeReferenceNode = (declaration, nodes, node) => {
  if (skipTypeReferenceNode(declaration, node)) return;
  if (isIdentifier(node) && isTypePosition(node)) nodes.push(node);
  node.forEachChild((child) => {
    scanTypeReferenceNode(declaration, nodes, child);
    return undefined;
  });
};

const typeReferenceNodes = (declaration) => {
  const nodes = [];
  scanTypeReferenceNode(declaration, nodes, declaration);
  return nodes;
};

const publicExportsFrom = (project, sourceFile) => {
  const moduleSymbol = project.checker.getSymbolAtLocation(sourceFile);
  if (!moduleSymbol) return [];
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

const collectPublicExports = (project, entryPoints) => {
  const exports = [];
  const publicKeys = new Set();
  entryPoints
    .flatMap((sourceFile) => publicExportsFrom(project, sourceFile))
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

const scanCheckerType = (root, project, state, exported) => {
  const symbol = symbolForDeclaration(project, exported.declaration);
  if (!symbol) return;
  const initial = safeCheckerValue(
    () =>
      project.checker.getTypeOfSymbolAtLocation(
        resolveAlias(project.checker, symbol),
        exported.declaration,
      ),
    undefined,
  );
  if (!initial) return;
  const pending = [initial];
  const seen = new Set();
  const evidence = location(root, exported.declaration);
  while (pending.length > 0) {
    const type = pending.pop();
    if (!type || seen.has(type.id)) continue;
    seen.add(type.id);
    const namedDeclarations = checkerNamedTypeDeclarations(project, type);
    const declarations = namedDeclarations.filter((declaration) =>
      isProjectSource(project, declaration.getSourceFile()),
    );
    declarations.forEach((declaration) =>
      recordPublicApiEdge(root, project, state, exported, declaration, evidence),
    );
    pending.push(
      ...checkerTypeChildren(project, type, exported.declaration, namedDeclarations.length > 0),
    );
  }
};

const scanPublicExport = (root, project, state, exported) => {
  const nodes = typeReferenceNodes(exported.declaration);
  const symbols = project.checker.getSymbolAtLocation(nodes);
  nodes.forEach((node, index) => {
    const target = resolveAlias(project.checker, symbols[index]);
    declarationsForSymbol(project, target)
      .filter((declaration) => publicTypeDeclaration(project, declaration))
      .forEach((declaration) =>
        recordPublicApiEdge(root, project, state, exported, declaration, location(root, node)),
      );
  });
  scanCheckerType(root, project, state, exported);
};

const collectPublicApiEdges = (root, project, exports, publicKeys) => {
  const state = {
    edges: [],
    leaks: [],
    seenEdges: new Set(),
    publicKeys,
    moduleExportsCache: new Map(),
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

export const publicApiGraph = (root, project, entryPoints) => {
  const { exports, publicKeys } = collectPublicExports(project, entryPoints);
  const { edges, leaks } = collectPublicApiEdges(root, project, exports, publicKeys);
  return { exports, edges, leaks };
};
