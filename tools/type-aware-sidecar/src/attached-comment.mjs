// Leading-comment detection for edit_blockers on symbol-use declarations.

import { ast } from "./backend.mjs";
import {
  declarationNamespaces,
  declarationsForSymbol,
  ownerDeclaration,
  symbolForDeclaration,
} from "./semantic-identity.mjs";

const { isExportDeclaration, isSourceFile, isVariableDeclaration, isVariableStatement } = ast;

const ATTACHED_COMMENT_PATTERN = /\/\/|\/\*/u;
const LINE_TERMINATOR = /[\r\n\u2028\u2029]/u;

const stripSameLineTrailingTrivia = (trivia) => {
  const newline = trivia.search(LINE_TERMINATOR);
  if (newline === -1) return trivia;
  const firstLine = trivia.slice(0, newline);
  let cursor = 0;
  while (cursor < firstLine.length) {
    const ch = firstLine[cursor];
    if (ch === " " || ch === "\t") {
      cursor += 1;
    } else if (firstLine.startsWith("/*", cursor)) {
      const close = firstLine.indexOf("*/", cursor + 2);
      if (close === -1) return trivia;
      cursor = close + 2;
    } else if (firstLine.startsWith("//", cursor)) {
      cursor = firstLine.length;
    } else {
      return trivia;
    }
  }
  const afterNewline =
    trivia[newline] === "\r" && trivia[newline + 1] === "\n" ? newline + 2 : newline + 1;
  return trivia.slice(afterNewline);
};

const nodeHasAttachedComment = (node) => {
  const sourceFile = node.getSourceFile();
  const fullStart = node.getFullStart();
  let trivia = sourceFile.text.slice(fullStart, node.getStart(sourceFile));
  if (fullStart > 0 && !LINE_TERMINATOR.test(sourceFile.text[fullStart - 1])) {
    trivia = stripSameLineTrailingTrivia(trivia);
  }
  return ATTACHED_COMMENT_PATTERN.test(trivia);
};

const commentCandidatesForDeclaration = (declaration) => {
  if (isSourceFile(declaration)) return [];
  const candidates = [declaration];
  const statement = declaration.parent?.parent;
  if (isVariableDeclaration(declaration) && statement && isVariableStatement(statement)) {
    candidates.push(statement);
  }
  return candidates;
};

export const hasAttachedComment = (project, declaration, anchor) => {
  const candidates = [];
  const sameFileAsAnchor = !anchor || anchor.getSourceFile() === declaration.getSourceFile();
  if (sameFileAsAnchor) {
    candidates.push(...commentCandidatesForDeclaration(declaration));
    if (!isSourceFile(declaration) && !ownerDeclaration(declaration)) {
      const namespaces = declarationNamespaces(declaration);
      const symbol = symbolForDeclaration(project, declaration);
      const sourceFile = declaration.getSourceFile();
      for (const merged of declarationsForSymbol(project, symbol)) {
        if (
          merged !== declaration &&
          merged.getSourceFile() === sourceFile &&
          [...declarationNamespaces(merged)].some((ns) => namespaces.has(ns))
        ) {
          candidates.push(...commentCandidatesForDeclaration(merged));
        }
      }
    }
  }
  if (anchor) {
    candidates.push(anchor);
    if (anchor.parent && isExportDeclaration(anchor.parent)) {
      candidates.push(anchor.parent);
    } else if (anchor.parent?.parent && isExportDeclaration(anchor.parent.parent)) {
      candidates.push(anchor.parent.parent);
    }
  }
  return candidates.some(nodeHasAttachedComment);
};
