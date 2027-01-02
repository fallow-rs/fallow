import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

const realPathOrNull = (value) => {
  if (typeof value !== "string" || value.length === 0) return null;
  try {
    return realpathSync(value);
  } catch {
    return null;
  }
};

/**
 * Return true when `metaUrl` is the module directly executed by Node.
 * Resolves symlinks on both paths so symlinked checkouts and worktrees run
 * the entry point instead of exiting silently. Avoids `import.meta.main`,
 * which is undefined on Node 22.13 through 22.17.
 */
export const isDirectInvocation = (metaUrl) => {
  const argvPath = realPathOrNull(process.argv[1]);
  const selfPath = realPathOrNull(fileURLToPath(metaUrl));
  return argvPath !== null && selfPath !== null && argvPath === selfPath;
};
