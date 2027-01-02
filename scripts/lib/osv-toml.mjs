// Synchronous, zero-dependency, fail-closed TOML parser for `osv-scanner.toml`
// `IgnoredVulns` entries. Supports `[[IgnoredVulns]]` table arrays, top-level
// `IgnoredVulns = [{ ... }]` inline arrays, comments, indentation, basic and
// literal strings (single-line and multiline), and strict table boundaries so
// keys from following tables (such as `[[PackageOverrides]]`) cannot leak into
// an earlier `IgnoredVulns` entry.

const BARE_KEY_CHAR = /[A-Za-z0-9_-]/u;
const HEX_4 = /^[0-9A-Fa-f]{4}$/u;
const HEX_8 = /^[0-9A-Fa-f]{8}$/u;

const fail = (sourceLabel, message) => {
  throw new Error(`${sourceLabel}: ${message}`);
};

const hasIgnoredVulnsVariant = (segments) =>
  segments.some((segment) => segment.toLowerCase() === "ignoredvulns");

const isHorizontalSpace = (ch) => ch === " " || ch === "\t";

const skipHorizontal = (src, pos) => {
  let i = pos;
  while (i < src.length && isHorizontalSpace(src[i])) i += 1;
  return i;
};

const skipCommentToEol = (src, pos) => {
  let i = pos;
  while (i < src.length && src[i] !== "\n") i += 1;
  return i;
};

const skipWsAndComments = (src, pos, allowNewlines) => {
  let i = pos;
  while (i < src.length) {
    const ch = src[i];
    if (isHorizontalSpace(ch) || (allowNewlines && ch === "\n")) {
      i += 1;
    } else if (ch === "#") {
      i = skipCommentToEol(src, i);
    } else {
      break;
    }
  }
  return i;
};

const expectEndOfLine = (src, pos, sourceLabel) => {
  const i = skipHorizontal(src, pos);
  if (i >= src.length) return i;
  if (src[i] === "#") return skipCommentToEol(src, i);
  if (src[i] === "\n") return i + 1;
  fail(sourceLabel, `unexpected token near "${src.slice(i, i + 20)}"`);
};

const decodeEscape = (src, pos, multiline, sourceLabel) => {
  const ch = src[pos];
  if (ch === undefined) fail(sourceLabel, "unterminated escape sequence in string");
  switch (ch) {
    case "b":
      return { value: "\b", nextPos: pos + 1 };
    case "t":
      return { value: "\t", nextPos: pos + 1 };
    case "n":
      return { value: "\n", nextPos: pos + 1 };
    case "f":
      return { value: "\f", nextPos: pos + 1 };
    case "r":
      return { value: "\r", nextPos: pos + 1 };
    case '"':
      return { value: '"', nextPos: pos + 1 };
    case "\\":
      return { value: "\\", nextPos: pos + 1 };
    case "u": {
      const hex = src.slice(pos + 1, pos + 5);
      if (!HEX_4.test(hex)) fail(sourceLabel, `invalid \\u escape "\\u${hex}"`);
      const code = Number.parseInt(hex, 16);
      if (code >= 0xd800 && code <= 0xdfff)
        fail(sourceLabel, "surrogate escape is invalid in TOML");
      return { value: String.fromCodePoint(code), nextPos: pos + 5 };
    }
    case "U": {
      const hex = src.slice(pos + 1, pos + 9);
      if (!HEX_8.test(hex)) fail(sourceLabel, `invalid \\U escape "\\U${hex}"`);
      const code = Number.parseInt(hex, 16);
      if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
        fail(sourceLabel, "unicode scalar value out of range in TOML");
      }
      return { value: String.fromCodePoint(code), nextPos: pos + 9 };
    }
    default: {
      if (multiline && (ch === "\n" || isHorizontalSpace(ch))) {
        let i = skipHorizontal(src, pos);
        if (src[i] !== "\n") fail(sourceLabel, `invalid escape sequence "\\${ch}"`);
        while (i < src.length && (src[i] === "\n" || isHorizontalSpace(src[i]))) i += 1;
        return { value: "", nextPos: i };
      }
      fail(sourceLabel, `invalid escape sequence "\\${ch}"`);
    }
  }
};

const parseBasicString = (src, pos, multiline, sourceLabel) => {
  let i = pos + (multiline ? 3 : 1);
  if (multiline && src[i] === "\n") i += 1;
  let out = "";
  while (i < src.length) {
    if (multiline && src.startsWith('"""', i)) {
      let quotes = 0;
      while (src[i + quotes] === '"') quotes += 1;
      if (quotes > 5) fail(sourceLabel, "too many quotes closing multiline basic string");
      out += '"'.repeat(quotes - 3);
      return { value: out, nextPos: i + quotes };
    }
    const ch = src[i];
    if (!multiline && ch === '"') return { value: out, nextPos: i + 1 };
    if (!multiline && ch === "\n") fail(sourceLabel, "unterminated basic string");
    if (ch === "\\") {
      const decoded = decodeEscape(src, i + 1, multiline, sourceLabel);
      out += decoded.value;
      i = decoded.nextPos;
    } else {
      out += ch;
      i += 1;
    }
  }
  fail(sourceLabel, "unterminated basic string");
};

const parseLiteralString = (src, pos, multiline, sourceLabel) => {
  let i = pos + (multiline ? 3 : 1);
  if (multiline && src[i] === "\n") i += 1;
  let out = "";
  while (i < src.length) {
    if (multiline && src.startsWith("'''", i)) {
      let quotes = 0;
      while (src[i + quotes] === "'") quotes += 1;
      if (quotes > 5) fail(sourceLabel, "too many quotes closing multiline literal string");
      out += "'".repeat(quotes - 3);
      return { value: out, nextPos: i + quotes };
    }
    const ch = src[i];
    if (!multiline && ch === "'") return { value: out, nextPos: i + 1 };
    if (!multiline && ch === "\n") fail(sourceLabel, "unterminated literal string");
    out += ch;
    i += 1;
  }
  fail(sourceLabel, "unterminated literal string");
};

const isStringStart = (src, pos) => src[pos] === '"' || src[pos] === "'";

const parseString = (src, pos, sourceLabel) => {
  if (src.startsWith('"""', pos)) return parseBasicString(src, pos, true, sourceLabel);
  if (src.startsWith("'''", pos)) return parseLiteralString(src, pos, true, sourceLabel);
  if (src[pos] === '"') return parseBasicString(src, pos, false, sourceLabel);
  if (src[pos] === "'") return parseLiteralString(src, pos, false, sourceLabel);
  fail(sourceLabel, `expected a string near "${src.slice(pos, pos + 20)}"`);
};

const parseKeySegment = (src, pos, sourceLabel) => {
  const i = skipHorizontal(src, pos);
  if (src[i] === '"') {
    if (src.startsWith('"""', i)) fail(sourceLabel, "multiline strings are not valid TOML keys");
    return parseBasicString(src, i, false, sourceLabel);
  }
  if (src[i] === "'") {
    if (src.startsWith("'''", i)) fail(sourceLabel, "multiline strings are not valid TOML keys");
    return parseLiteralString(src, i, false, sourceLabel);
  }
  let end = i;
  while (end < src.length && BARE_KEY_CHAR.test(src[end])) end += 1;
  if (end === i) fail(sourceLabel, `expected a TOML key near "${src.slice(i, i + 20)}"`);
  return { value: src.slice(i, end), nextPos: end };
};

const parseKeyPath = (src, pos, sourceLabel) => {
  const segments = [];
  let i = pos;
  for (;;) {
    const segment = parseKeySegment(src, i, sourceLabel);
    segments.push(segment.value);
    i = skipHorizontal(src, segment.nextPos);
    if (src[i] !== ".") break;
    i += 1;
  }
  return { segments, nextPos: i };
};

const skipArrayValue = (src, pos, sourceLabel) => {
  let i = pos + 1;
  for (;;) {
    i = skipWsAndComments(src, i, true);
    if (i >= src.length) fail(sourceLabel, "unterminated array");
    if (src[i] === "]") return i + 1;
    i = skipValue(src, i, sourceLabel);
    i = skipWsAndComments(src, i, true);
    if (src[i] === ",") {
      i += 1;
    } else if (src[i] === "]") {
      return i + 1;
    } else {
      fail(sourceLabel, `expected "," or "]" in array near "${src.slice(i, i + 20)}"`);
    }
  }
};

const skipInlineTableValue = (src, pos, sourceLabel) => {
  let i = skipHorizontal(src, pos + 1);
  if (src[i] === "}") return i + 1;
  for (;;) {
    const key = parseKeyPath(src, i, sourceLabel);
    if (hasIgnoredVulnsVariant(key.segments)) {
      fail(
        sourceLabel,
        `unsupported nested IgnoredVulns key "${key.segments.join(".")}" in inline table`,
      );
    }
    i = skipHorizontal(src, key.nextPos);
    if (src[i] !== "=")
      fail(sourceLabel, `expected "=" in inline table near "${src.slice(i, i + 20)}"`);
    i = skipHorizontal(src, i + 1);
    i = skipValue(src, i, sourceLabel);
    i = skipHorizontal(src, i);
    if (src[i] === ",") {
      i = skipHorizontal(src, i + 1);
      if (src[i] === "}") return i + 1;
    } else if (src[i] === "}") {
      return i + 1;
    } else {
      fail(sourceLabel, `expected "," or "}" in inline table near "${src.slice(i, i + 20)}"`);
    }
  }
};

const skipValue = (src, pos, sourceLabel) => {
  const i = skipHorizontal(src, pos);
  if (i >= src.length || src[i] === "\n" || src[i] === "#") {
    fail(sourceLabel, "missing TOML value");
  }
  if (isStringStart(src, i)) return parseString(src, i, sourceLabel).nextPos;
  if (src[i] === "[") return skipArrayValue(src, i, sourceLabel);
  if (src[i] === "{") return skipInlineTableValue(src, i, sourceLabel);
  let end = i;
  while (end < src.length && !"\n#,]}".includes(src[end])) end += 1;
  const raw = src.slice(i, end).trim();
  if (raw.length === 0) fail(sourceLabel, "missing TOML value");
  return end;
};

const assignIgnoredField = (entry, segments, src, valuePos, sourceLabel) => {
  if (segments.length === 1) {
    const rawKey = segments[0];
    const lowerKey = rawKey.toLowerCase();
    if ((lowerKey === "id" || lowerKey === "reason") && rawKey !== lowerKey) {
      fail(sourceLabel, `unsupported case variant "${rawKey}" inside IgnoredVulns entry`);
    }
    if (rawKey === "id" || rawKey === "reason") {
      if (entry[rawKey] !== null) {
        fail(sourceLabel, `duplicate "${rawKey}" key inside IgnoredVulns entry`);
      }
      if (!isStringStart(src, valuePos)) {
        fail(sourceLabel, `IgnoredVulns "${rawKey}" must be a string`);
      }
      const parsed = parseString(src, valuePos, sourceLabel);
      entry[rawKey] = parsed.value;
      return parsed.nextPos;
    }
  }
  return skipValue(src, valuePos, sourceLabel);
};

const parseIgnoredInlineTable = (src, pos, sourceLabel) => {
  if (src[pos] !== "{") {
    fail(
      sourceLabel,
      `IgnoredVulns array elements must be inline tables near "${src.slice(pos, pos + 20)}"`,
    );
  }
  const entry = { id: null, reason: null };
  let i = skipWsAndComments(src, pos + 1, true);
  if (src[i] === "}") return { entry, nextPos: i + 1 };
  for (;;) {
    const key = parseKeyPath(src, i, sourceLabel);
    i = skipHorizontal(src, key.nextPos);
    if (src[i] !== "=") {
      fail(sourceLabel, `expected "=" in IgnoredVulns inline table near "${src.slice(i, i + 20)}"`);
    }
    i = skipHorizontal(src, i + 1);
    i = assignIgnoredField(entry, key.segments, src, i, sourceLabel);
    i = skipWsAndComments(src, i, true);
    if (src[i] === ",") {
      i = skipWsAndComments(src, i + 1, true);
      if (src[i] === "}") return { entry, nextPos: i + 1 };
    } else if (src[i] === "}") {
      return { entry, nextPos: i + 1 };
    } else {
      fail(
        sourceLabel,
        `expected "," or "}" in IgnoredVulns inline table near "${src.slice(i, i + 20)}"`,
      );
    }
  }
};

const parseIgnoredInlineArray = (src, pos, sourceLabel) => {
  if (src[pos] !== "[") {
    fail(sourceLabel, "IgnoredVulns must be an array of inline tables");
  }
  const items = [];
  let i = pos + 1;
  for (;;) {
    i = skipWsAndComments(src, i, true);
    if (i >= src.length) fail(sourceLabel, "unterminated IgnoredVulns array");
    if (src[i] === "]") return { items, nextPos: i + 1 };
    const parsed = parseIgnoredInlineTable(src, i, sourceLabel);
    items.push(parsed.entry);
    i = skipWsAndComments(src, parsed.nextPos, true);
    if (src[i] === ",") {
      i += 1;
    } else if (src[i] === "]") {
      return { items, nextPos: i + 1 };
    } else {
      fail(sourceLabel, `expected "," or "]" in IgnoredVulns array near "${src.slice(i, i + 20)}"`);
    }
  }
};

const parseTableHeader = (src, pos, sourceLabel) => {
  const isArray = src.startsWith("[[", pos);
  const openLen = isArray ? 2 : 1;
  const key = parseKeyPath(src, pos + openLen, sourceLabel);
  const closePos = skipHorizontal(src, key.nextPos);
  const closing = isArray ? "]]" : "]";
  if (!src.startsWith(closing, closePos)) {
    fail(sourceLabel, `expected "${closing}" to close table header`);
  }
  const nextPos = expectEndOfLine(src, closePos + closing.length, sourceLabel);
  return { isArray, segments: key.segments, nextPos };
};

/**
 * Parse every `IgnoredVulns` entry in an `osv-scanner.toml` file.
 * Fails closed on unsupported `IgnoredVulns` syntax or entries without a string `id`.
 *
 * @param {string} toml
 * @param {string} [sourceLabel]
 * @returns {Array<{ id: string, reason: string | null }>}
 */
export const parseIgnoredVulns = (toml, sourceLabel = "osv-scanner.toml") => {
  const src = toml.replaceAll("\r\n", "\n");
  const entries = [];
  let inTable = false;
  let currentIgnored = null;
  let pos = 0;

  while (pos < src.length) {
    pos = skipWsAndComments(src, pos, true);
    if (pos >= src.length) break;

    if (src[pos] === "[") {
      const header = parseTableHeader(src, pos, sourceLabel);
      pos = header.nextPos;
      inTable = true;
      if (header.isArray && header.segments.length === 1 && header.segments[0] === "IgnoredVulns") {
        currentIgnored = { id: null, reason: null };
        entries.push(currentIgnored);
      } else if (hasIgnoredVulnsVariant(header.segments)) {
        fail(sourceLabel, `unsupported IgnoredVulns table header "${header.segments.join(".")}"`);
      } else {
        currentIgnored = null;
      }
      continue;
    }

    const key = parseKeyPath(src, pos, sourceLabel);
    pos = skipHorizontal(src, key.nextPos);
    if (src[pos] !== "=") {
      fail(sourceLabel, `expected "=" after key "${key.segments.join(".")}"`);
    }
    pos = skipHorizontal(src, pos + 1);

    if (!inTable && key.segments.length === 1 && key.segments[0] === "IgnoredVulns") {
      const parsed = parseIgnoredInlineArray(src, pos, sourceLabel);
      entries.push(...parsed.items);
      pos = expectEndOfLine(src, parsed.nextPos, sourceLabel);
      continue;
    }

    if (hasIgnoredVulnsVariant(key.segments)) {
      fail(sourceLabel, `unsupported IgnoredVulns assignment "${key.segments.join(".")}"`);
    }

    if (currentIgnored !== null) {
      pos = assignIgnoredField(currentIgnored, key.segments, src, pos, sourceLabel);
    } else {
      pos = skipValue(src, pos, sourceLabel);
    }
    pos = expectEndOfLine(src, pos, sourceLabel);
  }

  for (const [index, entry] of entries.entries()) {
    if (typeof entry.id !== "string" || entry.id.trim().length === 0) {
      fail(sourceLabel, `IgnoredVulns entry #${index + 1} is missing a string id`);
    }
  }

  return entries;
};
