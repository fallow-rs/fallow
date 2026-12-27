// The rules that tie Rust files with Windows-specific code to the Windows
// jobs of ci.yml. The workflow policy test applies them to every file. The
// pre-commit check applies them to the staged files.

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

// A predicate that names Windows or excludes Unix selects code that only
// compiles and runs on Windows. `any(unix, windows)` means "any supported host"
// and is not Windows-specific, so an `any(...)` group must not also name unix.
const windowsCfgPattern =
  /\bcfg(?:_attr)?!?\s*\(\s*(?:windows\b|target_(?:os|family)\s*=\s*"windows"|not\s*\(\s*unix\s*\)|all\s*\([^()]*(?:\bwindows\b|"windows"|not\s*\(\s*unix\s*\))|any\s*\((?![^()]*\bunix\b)[^()]*(?:\bwindows\b|"windows")|any\s*\([^()]*not\s*\(\s*unix\s*\))/;

// The test of the full text is a fast filter: most files have no match, so the
// split into lines is not necessary.
export const hasWindowsSpecificCode = (source) =>
  windowsCfgPattern.test(source) &&
  source
    .split(/\r?\n/)
    .some((line) => !line.trimStart().startsWith("//") && windowsCfgPattern.test(line));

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
