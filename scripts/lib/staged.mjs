// Reads the git index for the checks of the pre-commit hook. A check that
// reads the staged content gives the result for the commit, also when the
// working tree has other edits.

import { execFileSync } from "node:child_process";

/** Returns a function that runs git in `root` and gives the output as bytes. */
export const gitReader =
  (root) =>
  (args, input = "") =>
    execFileSync("git", args, { cwd: root, input, maxBuffer: 1 << 30 });

/** The paths in the output of a git command with `-z`. */
export const pathList = (output) => output.toString("utf8").split("\0").filter(Boolean);

/**
 * The paths that differ between the index and HEAD. A rename gives the old and
 * the new path, unless `options` leaves out deleted files.
 */
export const stagedPaths = (git, options = []) =>
  pathList(
    git(["diff", "--cached", "--name-only", "--no-renames", "--no-ext-diff", "-z", ...options]),
  );

/** The bytes of each object name in `names`, in order. A missing object gives null. */
export const readObjects = (git, names) => {
  if (names.length === 0) return [];
  const output = git(["cat-file", "--batch"], `${names.join("\n")}\n`);
  let offset = 0;
  return names.map((name) => {
    const headerEnd = output.indexOf(10, offset);
    const header = output.subarray(offset, headerEnd).toString("utf8");
    offset = headerEnd + 1;
    if (header === `${name} missing`) return null;
    const size = /^[0-9a-f]+ blob ([0-9]+)$/u.exec(header)?.[1];
    if (size === undefined) throw new Error(`git has no blob for ${name}`);
    const start = offset;
    offset = start + Number(size) + 1;
    return output.subarray(start, start + Number(size));
  });
};

/** The text of each object name in `names`, in order. Throws on a missing object. */
export const readBlobs = (git, names) =>
  readObjects(git, names).map((bytes, index) => {
    if (bytes === null) throw new Error(`git has no blob for ${names[index]}`);
    return bytes.toString("utf8");
  });

/** The number of lines as `wc -l` counts them, plus a last line without a newline. */
export const countLines = (bytes) => {
  let lines = 0;
  for (let index = bytes.indexOf(10); index !== -1; index = bytes.indexOf(10, index + 1))
    lines += 1;
  return bytes.length > 0 && bytes.at(-1) !== 10 ? lines + 1 : lines;
};
