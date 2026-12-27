import { existsSync, realpathSync } from "node:fs";
import { dirname, posix, win32 } from "node:path";

const ESC = 0x1b;
const WINDOWS_DRIVE_PATH = /^[A-Za-z]:[\\/]/;
const STANDARD_DIAGNOSTIC = /^(.+?)\((\d+),(\d+)\):\s*(error|warning)\s+(TS\d+):\s*(.*)$/;
const PRETTY_DIAGNOSTIC = /^(.+?):(\d+):(\d+)\s*-\s*(error|warning)\s+(TS\d+):\s*(.*)$/;
const GLOBAL_DIAGNOSTIC = /^(error|warning)\s+(TS\d+):\s*(.*)$/;
const PRETTY_SUMMARY = /^Found \d+ errors?(?:\s|$)/;
const PRETTY_SNIPPET_LINE = /^\s*\d+\s+/;
const PRETTY_UNDERLINE = /^\s*~+\s*$/;

/** Removes ANSI CSI escape sequences from terminal output. */
export const stripAnsi = (input) => {
  let out = "";
  let index = 0;
  while (index < input.length) {
    if (input.charCodeAt(index) === ESC && input[index + 1] === "[") {
      index += 2;
      while (index < input.length) {
        const code = input.charCodeAt(index);
        index += 1;
        if (code >= 0x40 && code <= 0x7e) {
          break;
        }
      }
      continue;
    }
    out += input[index];
    index += 1;
  }
  return out;
};

const isWindowsPath = (value) =>
  typeof value === "string" && (WINDOWS_DRIVE_PATH.test(value) || value.startsWith("\\\\"));

const canonicalizePath = (targetPath, pathApi) => {
  if (pathApi !== posix) {
    return pathApi.normalize(targetPath);
  }
  try {
    if (existsSync(targetPath)) {
      return realpathSync(targetPath);
    }
    const parent = dirname(targetPath);
    if (parent && parent !== targetPath && existsSync(parent)) {
      return posix.join(realpathSync(parent), posix.basename(targetPath));
    }
  } catch {
    // Fall back to lexical normalization when the path does not exist on disk.
  }
  return posix.normalize(targetPath);
};

/** Converts a file path into a normalized POSIX path relative to `projectRoot`. */
export const normalizeDiagnosticPath = (rawPath, projectRoot, typecheckCwd = projectRoot) => {
  const trimmed = rawPath.trim();
  if (!trimmed) {
    return "";
  }
  const useWin32 =
    isWindowsPath(trimmed) || isWindowsPath(projectRoot) || isWindowsPath(typecheckCwd);
  const pathApi = useWin32 ? win32 : posix;

  const canonicalRoot = canonicalizePath(projectRoot, pathApi);
  const canonicalCwd = canonicalizePath(typecheckCwd, pathApi);
  const absolute = pathApi.isAbsolute(trimmed)
    ? canonicalizePath(trimmed, pathApi)
    : canonicalizePath(pathApi.resolve(canonicalCwd, trimmed), pathApi);
  const rel = pathApi.relative(canonicalRoot, absolute);
  return rel.replaceAll("\\", "/");
};

export const diagnosticKey = (diagnostic) =>
  `${diagnostic.file}\0${diagnostic.code}\0${diagnostic.message}`;

/** Returns diagnostics deduplicated by `(file, code, message)` in first-seen order. */
export const deduplicateDiagnostics = (diagnostics) => {
  const seen = new Set();
  const unique = [];
  for (const diag of diagnostics) {
    const key = diagnosticKey(diag);
    if (seen.has(key)) {
      continue;
    }
    seen.add(key);
    unique.push({
      file: diag.file,
      code: diag.code,
      message: diag.message,
    });
  }
  return unique;
};

const matchDiagnosticHeader = (line) => {
  const standard = STANDARD_DIAGNOSTIC.exec(line);
  if (standard) {
    return {
      rawFile: standard[1],
      line: Number(standard[2]),
      column: Number(standard[3]),
      severity: standard[4],
      code: standard[5],
      message: standard[6].trimEnd(),
    };
  }
  const pretty = PRETTY_DIAGNOSTIC.exec(line);
  if (pretty) {
    return {
      rawFile: pretty[1],
      line: Number(pretty[2]),
      column: Number(pretty[3]),
      severity: pretty[4],
      code: pretty[5],
      message: pretty[6].trimEnd(),
    };
  }
  const globalMatch = GLOBAL_DIAGNOSTIC.exec(line);
  if (globalMatch) {
    return {
      rawFile: "",
      line: null,
      column: null,
      severity: globalMatch[1],
      code: globalMatch[2],
      message: globalMatch[3].trimEnd(),
    };
  }
  return null;
};

/**
 * Parses `tsc` stdout and stderr into a normalized, deduplicated set of error
 * diagnostics keyed by `(file, code, message)` without line or column numbers.
 */
export const parseTypecheckDiagnostics = (
  output,
  { projectRoot, typecheckCwd = projectRoot, includeWarnings = false } = {},
) => {
  const cleaned = stripAnsi(String(output ?? "")).replaceAll("\r\n", "\n");
  const lines = cleaned.split("\n");
  const diagnostics = [];
  let current = null;
  let acceptContinuation = false;

  const flush = () => {
    if (!current) {
      return;
    }
    if (current.severity === "error" || includeWarnings) {
      diagnostics.push({
        file: current.file,
        code: current.code,
        message: current.message,
      });
    }
    current = null;
    acceptContinuation = false;
  };

  for (const rawLine of lines) {
    const header = matchDiagnosticHeader(rawLine);
    if (header) {
      flush();
      const file =
        header.rawFile && projectRoot
          ? normalizeDiagnosticPath(header.rawFile, projectRoot, typecheckCwd)
          : header.rawFile.replaceAll("\\", "/");
      current = {
        file,
        code: header.code,
        severity: header.severity,
        message: header.message,
      };
      acceptContinuation = true;
      continue;
    }

    if (!current || !acceptContinuation) {
      continue;
    }

    if (
      rawLine.trim() === "" ||
      PRETTY_SUMMARY.test(rawLine) ||
      PRETTY_SNIPPET_LINE.test(rawLine) ||
      PRETTY_UNDERLINE.test(rawLine)
    ) {
      acceptContinuation = false;
      continue;
    }

    if (rawLine.startsWith("  ")) {
      current.message = `${current.message}\n${rawLine.trimEnd()}`;
      continue;
    }

    acceptContinuation = false;
  }

  flush();
  return deduplicateDiagnostics(diagnostics);
};

/**
 * Computes the set difference `after - before` keyed by `(file, code, message)`.
 * Both inputs are deduplicated by key before subtraction.
 */
export const diffDiagnostics = (before, after) => {
  const baselineKeys = new Set(before.map(diagnosticKey));
  return deduplicateDiagnostics(after).filter((diag) => !baselineKeys.has(diagnosticKey(diag)));
};
