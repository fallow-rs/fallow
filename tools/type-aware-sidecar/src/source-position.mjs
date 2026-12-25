import { ast } from "./backend.mjs";
import { isDeclaration, relativePath } from "./semantic-identity.mjs";

const {
  isExportDeclaration,
  isExportSpecifier,
  isExpressionWithTypeArguments,
  isImportDeclaration,
  isImportSpecifier,
  isImportTypeNode,
  isTypeNode,
  isTypeQueryNode,
} = ast;

/** The project-relative path, line and UTF-8 column of the start of `node`. */
export const location = (root, node) => {
  const sourceFile = node.getSourceFile();
  const start = node.getStart(sourceFile);
  const { line } = sourceFile.getLineAndCharacterOfPosition(start);
  const lineStart = sourceFile.getPositionOfLineAndCharacter(line, 0);
  return {
    path: relativePath(root, sourceFile.fileName),
    line: line + 1,
    col: Buffer.byteLength(sourceFile.text.slice(lineStart, start), "utf8"),
  };
};

const TYPE_POSITION_RULES = [
  [isTypeQueryNode, () => false],
  [isImportTypeNode, (node) => !node.isTypeOf],
  [
    (node) => isImportSpecifier(node) || isExportSpecifier(node),
    (node) => Boolean(node.isTypeOnly || node.parent?.parent?.isTypeOnly),
  ],
  // On tsrs, `isTypeNode` is false for the type of a heritage clause.
  [(node) => isTypeNode(node) || isExpressionWithTypeArguments(node), () => true],
  [
    (node) => isDeclaration(node) || isImportDeclaration(node) || isExportDeclaration(node),
    () => false,
  ],
];

const typePositionAt = (node) => {
  const rule = TYPE_POSITION_RULES.find(([matches]) => matches(node));
  return rule?.[1](node);
};

/** Whether `node` is a reference to a type and not to a value. */
export const isTypePosition = (node) => {
  let current = node.parent;
  while (current) {
    const result = typePositionAt(current);
    if (result !== undefined) return result;
    current = current.parent;
  }
  return false;
};
