import path from "node:path";

const withSeparator = (dir) => (dir.endsWith(path.sep) ? dir : `${dir}${path.sep}`);

const lowerCase = (value) => value.toLowerCase();
const sameCase = (value) => value;

/**
 * True when `file` is `dir` or below it. Windows paths compare without case,
 * because the file system of Windows ignores case.
 */
export const isWithin = (dir, file, platform = process.platform) => {
  const fold = platform === "win32" ? lowerCase : sameCase;
  const folded = fold(file);
  return folded === fold(dir) || folded.startsWith(fold(withSeparator(dir)));
};
