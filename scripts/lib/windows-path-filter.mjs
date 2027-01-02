// The rules that tie Rust files with Windows-specific code to the Windows
// jobs of ci.yml. The workflow policy test applies them to every file. The
// pre-commit check applies them to the staged files.
import { stripComments, stripLiterals } from "./rust-source.mjs";

export const isIgnoredLine = (line) => line.trim() === "" || line.trimStart().startsWith("#");

const indentationOf = (line) => line.length - line.trimStart().length;

const isBlockBoundary = (line, indent) => !isIgnoredLine(line) && indentationOf(line) <= indent;

const findBlockEnd = (lines, start, indent) => {
  const relativeEnd = lines.slice(start + 1).findIndex((line) => isBlockBoundary(line, indent));
  return relativeEnd === -1 ? lines.length : start + 1 + relativeEnd;
};

/** Returns the text of the YAML block `key` at `indent` spaces. Throws when it is missing. */
export const indentedBlock = (source, key, indent) => {
  const lines = source.split(/\r?\n/);
  const prefix = " ".repeat(indent);
  const start = lines.findIndex((line) => line === `${prefix}${key}:`);
  if (start === -1) throw new Error(`missing ${key} block`);
  const end = findBlockEnd(lines, start, indent);
  return lines.slice(start, end).join("\n");
};

/** Returns each single-quoted list item of a YAML block. */
export const listedPaths = (block) =>
  Array.from(block.matchAll(/^\s+- '([^']+)'$/gm), (match) => match[1]);

export const matchesListedPath = (patterns, path) =>
  patterns.some((pattern) =>
    pattern.endsWith("/**") ? path.startsWith(pattern.slice(0, -2)) : path === pattern,
  );

const CFG_START = /(?<![A-Za-z0-9_.])(cfg_attr|cfg!|cfg)\s*\(/gu;
const IS_WINDOWS = /^(?:windows|target_(?:os|family)\s*=\s*"windows")$/u;
const IS_UNIX = /^(?:unix|target_family\s*=\s*"unix")$/u;
const PREDICATE_CALL = /^(all|any|not)\s*\(([\s\S]*)\)$/u;

const findMatchingParen = (text, openIndex) => {
  let depth = 0;
  for (let index = openIndex; index < text.length; index += 1) {
    if (text[index] === "(") depth += 1;
    if (text[index] === ")") depth -= 1;
    if (depth === 0) return index;
  }
  return -1;
};

/** Splits `text` at each comma outside parentheses and string literals. */
const splitTopLevelArgs = (text) => {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (const match of text.matchAll(/"(?:[^"\\]|\\[\s\S])*"|[(),]/gu)) {
    if (match[0] === "(") depth += 1;
    if (match[0] === ")") depth -= 1;
    if (match[0] === "," && depth === 0) {
      parts.push(text.slice(start, match.index));
      start = match.index + 1;
    }
  }
  parts.push(text.slice(start));
  return parts.map((part) => part.trim()).filter(Boolean);
};

// A predicate that names Windows or excludes Unix selects code that only
// compiles and runs on Windows. `any(unix, windows)` means "any supported host"
// and is not Windows-specific, so an `any(...)` group must not also name unix.
const isWindowsPredicate = (predicate) => {
  if (IS_WINDOWS.test(predicate)) return true;
  const call = PREDICATE_CALL.exec(predicate);
  if (!call) return false;
  const args = splitTopLevelArgs(call[2]);
  if (call[1] === "not") return args.length === 1 && IS_UNIX.test(args[0]);
  if (call[1] === "any" && args.some((arg) => IS_UNIX.test(arg))) return false;
  return args.some(isWindowsPredicate);
};

/**
 * True when a `cfg` attribute, a `cfg!` macro or the predicate of a `cfg_attr`
 * selects Windows. The search for `cfg` and for its closing parenthesis reads
 * the source with literals blanked, so a string cannot start or end a
 * predicate. The predicate itself keeps its strings, such as `"windows"`.
 */
export const hasWindowsSpecificCode = (source) => {
  // Most files name neither family, and the two strip passes cost more.
  if (!/\b(?:windows|unix)\b/u.test(source)) return false;
  const code = stripLiterals(source);
  const withoutComments = stripComments(source);
  return [...code.matchAll(CFG_START)].some((match) => {
    const open = match.index + match[0].length - 1;
    const close = findMatchingParen(code, open);
    if (close === -1) return false;
    const [predicate = ""] = splitTopLevelArgs(withoutComments.slice(open + 1, close));
    return isWindowsPredicate(predicate);
  });
};

/**
 * Returns the paths that start a Windows job. The `windows-type-aware` filter
 * counts as coverage because its job runs the type-aware transport tests on
 * Windows.
 */
export const windowsFilterPaths = (workflow) => [
  ...listedPaths(indentedBlock(workflow, "windows-rust", 12)),
  ...listedPaths(indentedBlock(workflow, "windows-type-aware", 12)),
];

/** Returns the names of the packages that the Windows Clippy step lints. */
export const windowsLintedPackages = (workflow) => {
  const clippyLine = indentedBlock(workflow, "windows-clippy", 2)
    .split("\n")
    .find((line) => line.includes("cargo clippy"));
  if (!clippyLine) throw new Error("the windows-clippy job must run cargo clippy");
  return new Set([...clippyLine.matchAll(/-p ([\w-]+)/g)].map((match) => match[1]));
};

export const manifestOf = (path) => `crates/${path.split("/")[1]}/Cargo.toml`;

export const packageName = (manifest) => manifest.match(/^name\s*=\s*"([^"]+)"/m)[1];
