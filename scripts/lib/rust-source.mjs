// A small Rust lexer for the repository checks. It knows comments, string
// literals and char literals, so that a check can ignore text inside them.

// Each alternative is one token, in priority order. A token without an end
// goes to the end of the source. One regular expression finds the tokens,
// because a loop over each character takes seconds for this workspace. Rust
// block comments nest, which a regular expression cannot match, so the token
// holds only the start of a block comment.
const LINE_COMMENT = String.raw`\/\/[^\n]*`;
const BLOCK_COMMENT_START = String.raw`\/\*`;
const STRING = String.raw`(?:(?<!\w)[bc])?"[^"\\]*(?:\\[\s\S][^"\\]*)*(?:"|\\?$)`;
const RAW_STRING = String.raw`(?<!\w)[bc]?r(?<hashes>#*)"(?:[\s\S]*?"\k<hashes>|[\s\S]*)`;
const CHAR = String.raw`'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'\n])'`;
const TOKEN = new RegExp(
  [LINE_COMMENT, BLOCK_COMMENT_START, STRING, RAW_STRING, CHAR].join("|"),
  "gu",
);

const blank = (text) =>
  text.includes("\n")
    ? text.replace(/[^\n]+/g, (line) => " ".repeat(line.length))
    : " ".repeat(text.length);

/** Returns the offset after the block comment that starts at `start`. */
const blockCommentEnd = (source, start) => {
  const delimiter = /\/\*|\*\//g;
  delimiter.lastIndex = start;
  let depth = 0;
  for (let match = delimiter.exec(source); match !== null; match = delimiter.exec(source)) {
    depth += match[0] === "/*" ? 1 : -1;
    if (depth === 0) return delimiter.lastIndex;
  }
  return source.length;
};

/** Replaces each token of `source` with the result of `replace`. */
const replaceTokens = (source, replace) => {
  if (!source.includes("/*")) return source.replace(TOKEN, (text) => replace(text));
  const parts = [];
  let end = 0;
  TOKEN.lastIndex = 0;
  for (let match = TOKEN.exec(source); match !== null; match = TOKEN.exec(source)) {
    parts.push(source.slice(end, match.index));
    end = match[0] === "/*" ? blockCommentEnd(source, match.index) : TOKEN.lastIndex;
    parts.push(replace(source.slice(match.index, end)));
    TOKEN.lastIndex = end;
  }
  parts.push(source.slice(end));
  return parts.join("");
};

/**
 * Replaces comments, string literals and char literals with spaces. The
 * result has the same length and line breaks as the input, so an offset in
 * the result is the same offset in the source.
 */
export const stripLiterals = (source) => replaceTokens(source, blank);

/**
 * Replaces comments with spaces and keeps string and char literals. The
 * result has the same length and line breaks as the input.
 */
export const stripComments = (source) =>
  replaceTokens(source, (text) => (text.startsWith("/") ? blank(text) : text));

/**
 * Replaces string and char literals with spaces and keeps comments. The
 * result has the same length and line breaks as the input.
 */
export const stripStrings = (source) =>
  replaceTokens(source, (text) => (text.startsWith("/") ? text : blank(text)));
