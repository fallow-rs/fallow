// A small Rust lexer for the repository checks. It knows comments, string
// literals and char literals, so that a check can ignore text inside them.

// Each alternative is one token, in priority order. A token without an end
// goes to the end of the source. One regular expression reads the whole
// source, because a loop over each character takes seconds for this workspace.
const LINE_COMMENT = String.raw`\/\/[^\n]*`;
const BLOCK_COMMENT = String.raw`\/\*(?:[\s\S]*?\*\/|[\s\S]*)`;
const STRING = String.raw`(?:(?<!\w)b)?"[^"\\]*(?:\\[\s\S][^"\\]*)*(?:"|\\?$)`;
const RAW_STRING = String.raw`(?<!\w)b?r(?<hashes>#*)"(?:[\s\S]*?"\k<hashes>|[\s\S]*)`;
const CHAR = String.raw`'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])'`;
const TOKEN = new RegExp([LINE_COMMENT, BLOCK_COMMENT, STRING, RAW_STRING, CHAR].join("|"), "gu");

const blank = (text) =>
  text.includes("\n")
    ? text.replace(/[^\n]+/g, (line) => " ".repeat(line.length))
    : " ".repeat(text.length);

/**
 * Replaces comments, string literals and char literals with spaces. The
 * result has the same length and line breaks as the input, so an offset in
 * the result is the same offset in the source.
 */
export const stripLiterals = (source) => source.replace(TOKEN, blank);

/**
 * Replaces comments with spaces and keeps string and char literals. The
 * result has the same length and line breaks as the input.
 */
export const stripComments = (source) =>
  source.replace(TOKEN, (text) => (text.startsWith("/") ? blank(text) : text));
