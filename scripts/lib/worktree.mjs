import { spawnSync } from "node:child_process";
import { closeSync, mkdtempSync, openSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

/** Run `git args` in `cwd` and return the trimmed stdout. Throws on a non-zero exit. */
export const git = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(
      `git ${args.join(" ")} failed (exit ${result.status})\n${result.stderr.trim()}`,
    );
  }
  return result.stdout.trim();
};

/**
 * Run `[command, args]` in `cwd` and write its output to `logPath`. Returns
 * the exit status, or `null` when a signal stopped the process.
 */
export const runLogged = ([command, args], { cwd, env, logPath }) => {
  const fd = openSync(logPath, "w");
  try {
    const result = spawnSync(command, args, { cwd, env, stdio: ["ignore", fd, fd] });
    if (result.error) throw result.error;
    return result.status;
  } finally {
    closeSync(fd);
  }
};

/**
 * Check out `commit` of the repository at `source` in a new detached
 * worktree in the system temp directory. `prefix` starts the folder name.
 * Returns the worktree path.
 */
export const addWorktree = (source, commit, prefix) => {
  const tree = mkdtempSync(join(resolve(tmpdir()), prefix));
  rmSync(tree, { recursive: true, force: true });
  git(source, ["worktree", "add", "--quiet", "--detach", tree, commit]);
  return tree;
};

/** Remove `tree`, and warn instead of throw, so a failed removal does not hide a result. */
export const removeWorktree = (source, tree) => {
  try {
    git(source, ["worktree", "remove", "--force", tree]);
  } catch (error) {
    console.error(`warning: could not remove the worktree ${tree}\n${error.message}`);
  }
};
