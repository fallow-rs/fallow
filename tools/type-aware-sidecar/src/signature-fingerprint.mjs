import { createHash } from "node:crypto";

import { ast, SyntaxKind } from "./backend.mjs";
import { symbolForDeclaration } from "./semantic-identity.mjs";

const {
  isFunctionDeclaration,
  isGetAccessorDeclaration,
  isMethodDeclaration,
  isMethodSignatureDeclaration,
  isParameterDeclaration,
  isPropertyDeclaration,
  isPropertySignatureDeclaration,
  isTypeAliasDeclaration,
  isVariableDeclaration,
} = ast;

// TypeFormatFlags of the checker. The API packages do not export this enum,
// so the values come from `TypeFormatFlags` in the checker source.
const NO_TRUNCATION = 1 << 0;
const IN_TYPE_ALIAS = 1 << 23;

// Scalar node fields that change the meaning of a node but are not child
// nodes, for example `keyof T` and `unique symbol` share one node kind.
const SCALAR_FIELDS = ["operator", "token", "keywordToken", "isTypeOf"];

// The module path of a type in the pnpm global virtual store, from its package,
// its version and its file: `@/dep/1.0.0/<64 hex digits>/node_modules/dep/a`.
const STORE_MODULE =
  /import\("[^"]*\/v\d+\/links\/(@[^/"]*\/[^/"]+\/[^/"]+)\/[0-9a-f]{64}\/node_modules\//gu;

/**
 * The checker text of `type`. The checker prints a type that the file does not
 * import with the path from the file to its module. For a package store
 * outside the project, that path differs between a checkout and its base
 * snapshot. The hash of a store entry changes when a dependency of the package
 * changes. So the text has neither of them.
 */
const typeText = (project, type, node, flags = NO_TRUNCATION) =>
  project.checker.typeToString(type, node, flags).replaceAll(STORE_MODULE, 'import("$1/');

const isFunctionBody = (parent, child) => parent.parameters !== undefined && parent.body === child;

// An initializer is a value, not a signature. The type annotation, or else
// the inferred type, stands for it.
const isInitializer = (parent, child) =>
  (isPropertyDeclaration(parent) || isParameterDeclaration(parent)) && parent.initializer === child;

// The declaration kinds that take a type annotation. Without one, the type
// comes from an initializer, a body, or an assignment in the constructor.
const ANNOTATABLE = [
  isFunctionDeclaration,
  isGetAccessorDeclaration,
  isMethodDeclaration,
  isMethodSignatureDeclaration,
  isParameterDeclaration,
  isPropertyDeclaration,
  isPropertySignatureDeclaration,
  isVariableDeclaration,
];

// The checker text of the inferred type stands for a declaration without a
// type annotation. So `count = 1` and `count = 2` keep one fingerprint, and
// `this.count = "x"` in the constructor moves the fingerprint of `count`.
const inferredType = (project, node) => {
  if (node.type !== undefined || node.name === undefined) return undefined;
  if (!ANNOTATABLE.some((isKind) => isKind(node))) return undefined;
  try {
    const symbol = project.checker.getSymbolAtLocation(node.name);
    const type = symbol ? project.checker.getTypeOfSymbolAtLocation(symbol, node) : undefined;
    return type ? typeText(project, type, node) : undefined;
  } catch {
    return undefined;
  }
};

const writeShape = (node, parts, project) => {
  parts.push(SyntaxKind[node.kind] ?? String(node.kind));
  if (typeof node.text === "string") parts.push(JSON.stringify(node.text));
  for (const field of SCALAR_FIELDS) {
    const value = node[field];
    if (typeof value === "number" || typeof value === "boolean") parts.push(`${field}=${value}`);
  }
  // A parameter with a default value is optional, so the presence of the
  // initializer is part of the signature, and its value is not. A property
  // initializer does not change the signature: a property assignment in the
  // constructor gives the same class type.
  if (isParameterDeclaration(node) && node.initializer !== undefined) {
    parts.push("initializer");
  }
  const inferred = inferredType(project, node);
  if (inferred !== undefined) parts.push(`inferred=${JSON.stringify(inferred)}`);
  parts.push("(");
  node.forEachChild((child) => {
    if (!isFunctionBody(node, child) && !isInitializer(node, child)) {
      writeShape(child, parts, project);
    }
    return undefined;
  });
  parts.push(")");
};

/**
 * The syntax shape of a declaration: node kinds, names and literal text.
 * Comments, whitespace, member separators, function bodies and initializers
 * are not part of the shape, so only an edit of the declared signature
 * changes it. A member without a type annotation adds the type that the
 * checker infers for it.
 *
 * @param {object} declaration
 * @param {object} project
 * @returns {string}
 */
const declarationShape = (declaration, project) => {
  const parts = [];
  writeShape(declaration, parts, project);
  return parts.join(" ");
};

const typeAliasSignature = (project, declaration) => {
  const symbol = symbolForDeclaration(project, declaration);
  const declared = symbol ? project.checker.getDeclaredTypeOfSymbol(symbol) : undefined;
  const expanded = declared
    ? typeText(project, declared, declaration, NO_TRUNCATION | IN_TYPE_ALIAS)
    : "";
  // The checker text resolves indirect types such as `keyof Config`. The
  // shape covers type parameters and their defaults, which the checker text
  // does not show.
  return `${declarationShape(declaration, project)}\n${expanded}`;
};

const valueSignature = (project, declaration) => {
  const symbol = symbolForDeclaration(project, declaration);
  const type = symbol ? project.checker.getTypeOfSymbolAtLocation(symbol, declaration) : undefined;
  return type ? typeText(project, type, declaration) : declarationShape(declaration, project);
};

const exportSignature = (project, entry) => {
  if (isTypeAliasDeclaration(entry.declaration)) {
    return typeAliasSignature(project, entry.declaration);
  }
  // The type of an interface, class or enum symbol prints as its name, so
  // the checker text does not change when the members change.
  if (entry.namespace === "type") return declarationShape(entry.declaration, project);
  return valueSignature(project, entry.declaration);
};

/**
 * The `sha256:` fingerprint of the signature of one public export.
 *
 * @param {object} project
 * @param {{ declaration: object, namespace: "type" | "value" }} entry
 * @returns {string}
 */
export const signatureFingerprint = (project, entry) => {
  let signature;
  try {
    signature = exportSignature(project, entry);
  } catch {
    signature = declarationShape(entry.declaration, project);
  }
  return `sha256:${createHash("sha256").update(signature).digest("hex")}`;
};
