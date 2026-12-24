/**
 * Positions in the file on disk for nodes of a mapped file.
 *
 * A content mapper turns a file such as `App.vue` into generated TypeScript,
 * and the checker gives each position in that generated text. The span map of
 * the source file links the generated text to the original text. It has no
 * entry for text that only the mapper wrote, such as a helper declaration.
 */

const FILE_START = Object.freeze({ line: 1, col: 0 });

const lineAndColumn = (text, position) => {
  // A negative index for `lastIndexOf` finds a line break at offset 0.
  const lineStart = position === 0 ? 0 : text.lastIndexOf("\n", position - 1) + 1;
  let line = 1;
  for (let at = text.indexOf("\n"); at !== -1 && at < position; at = text.indexOf("\n", at + 1)) {
    line += 1;
  }
  return { line, col: Buffer.byteLength(text.slice(lineStart, position), "utf8") };
};

/**
 * The offset in the original text, or `undefined` for text that only the
 * mapper wrote. A span map also maps the end of its last segment, but text
 * that starts there is not a part of that segment.
 */
const originalOffset = ({ spanMap }, position) => {
  if (position === spanMap.segments.at(-1)?.virtualEnd) return undefined;
  const mapped = spanMap.virtualToOriginalPosition(position);
  return spanMap.constructor.isNone(mapped.fidelity) ? undefined : mapped.position;
};

/** Whether `node` is in a mapped file and only the mapper wrote its text. */
const isGeneratedNode = (node, sourceFile = node.getSourceFile()) =>
  Boolean(sourceFile.spanMap) &&
  originalOffset(sourceFile, node.getStart(sourceFile)) === undefined;

/**
 * The line (from 1) and the UTF-8 byte column (from 0) of an offset, in the
 * file on disk. Text that only the mapper wrote has no line in that file, so
 * it gives the start of the file and never a line of the generated text.
 */
export const originalLocation = (sourceFile, position) => {
  if (!sourceFile.spanMap) {
    const { line } = sourceFile.getLineAndCharacterOfPosition(position);
    const lineStart = sourceFile.getPositionOfLineAndCharacter(line, 0);
    return {
      line: line + 1,
      col: Buffer.byteLength(sourceFile.text.slice(lineStart, position), "utf8"),
    };
  }
  const offset = originalOffset(sourceFile, position);
  return offset === undefined ? FILE_START : lineAndColumn(sourceFile.originalText, offset);
};

/**
 * The text and the range on disk for a range of the parsed text. A range that
 * only the mapper wrote gives an empty range.
 */
export const originalRange = (sourceFile, start, end) => {
  if (!sourceFile.spanMap) return { text: sourceFile.text, start, end };
  const { range, fidelity } = sourceFile.spanMap.virtualToOriginalSpan({ pos: start, end });
  const text = sourceFile.originalText;
  return sourceFile.spanMap.constructor.isNone(fidelity)
    ? { text, start: 0, end: 0 }
    : { text, start: range.pos, end: range.end };
};

/**
 * The text on disk that the position of a diagnostic refers to. The backend
 * gives a position in the original text, but it keeps the position in the
 * generated text when only the mapper wrote that text. The line that the
 * backend shows with the diagnostic tells the two apart. The second case gives
 * `undefined`, because the position means nothing in the file on disk.
 */
export const diagnosticText = (sourceFile, { pos, startPosition, sourceLines }) => {
  if (!sourceFile?.spanMap) return sourceFile?.text;
  const shown = sourceLines?.find(({ line }) => line === startPosition?.line)?.text;
  const text = sourceFile.originalText;
  if (typeof shown !== "string" || pos > text.length) return undefined;
  const lines = text.split("\n", startPosition.line + 1);
  const isSameLine =
    lineAndColumn(text, pos).line === startPosition.line + 1 &&
    lines[startPosition.line].trimEnd() === shown.trimEnd();
  return isSameLine ? text : undefined;
};

/** Put the nodes with a real position first, because the first use of a file decides. */
export const moveGeneratedNodesLast = (nodes, sourceFile) => {
  if (!sourceFile.spanMap) return;
  const generated = new Set(nodes.filter((node) => isGeneratedNode(node, sourceFile)));
  const written = nodes.filter((node) => !generated.has(node));
  nodes.splice(0, nodes.length, ...written, ...generated);
};

/**
 * Whether a use in a mapped file repeats a use that the entry already has. A
 * mapper can write one use more than one time, and it can add a use of its own
 * next to the use in the file. `seen` keeps the uses of the entry. Uses with a
 * different `witness` are different uses, because each one is evidence from
 * another file.
 */
export const isRepeatedUse = (seen, node, witness = "") => {
  const sourceFile = node.getSourceFile();
  if (!sourceFile.spanMap) return false;
  const offset = originalOffset(sourceFile, node.getStart(sourceFile));
  const key = `${sourceFile.fileName}\0${witness}\0`;
  if (offset === undefined ? seen.has(key) : seen.has(key + offset)) return true;
  seen.add(key).add(key + (offset ?? ""));
  return false;
};
