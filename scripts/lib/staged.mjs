// Reads the git index for the checks of the pre-commit hook. A check that
// reads the staged content gives the result for the commit, also when the
// working tree has other edits.

import { execFileSync } from "node:child_process";

const DELETED = "000000";

/** Returns a function that runs git in `root` and gives the output as bytes. */
export const gitReader =
  (root) =>
  (args, input = "") =>
    execFileSync("git", args, { cwd: root, input, maxBuffer: 1 << 30 });

/** The paths in the output of a git command with `-z`. */
export const pathList = (output) => output.toString("utf8").split("\0").filter(Boolean);

/**
 * The changes between the index and HEAD as `{ path, mode, blob, oldBlob }`. A
 * rename is one deleted and one new file. `mode` is null for a deleted file,
 * and `oldBlob` is null for a new file.
 */
export const stagedChanges = (git) => {
  const args = ["diff", "--cached", "--raw", "--no-abbrev", "--no-renames", "--no-ext-diff", "-z"];
  const fields = pathList(git(args));
  const changes = [];
  for (let index = 0; index < fields.length; index += 2) {
    const [oldMode, mode, oldBlob, blob] = fields[index].slice(1).split(" ");
    changes.push({
      path: fields[index + 1],
      mode: mode === DELETED ? null : mode,
      blob,
      oldBlob: oldMode === DELETED ? null : oldBlob,
    });
  }
  return changes;
};

/** True for a change that leaves a regular file, and not a symlink or a submodule. */
export const isRegularFile = ({ mode }) => mode !== null && mode.startsWith("100");

/** The bytes of each object name in `names`, in order. Throws on a missing object. */
export const readObjects = (git, names) => {
  if (names.length === 0) return [];
  // git reads one name per line, so a name with a newline gives another object.
  const split = names.find((name) => name.includes("\n"));
  if (split !== undefined) throw new Error(`the path has a newline: ${JSON.stringify(split)}`);
  const output = git(["cat-file", "--batch"], `${names.join("\n")}\n`);
  let offset = 0;
  return names.map((name) => {
    const start = output.indexOf(10, offset) + 1;
    const header = output.subarray(offset, start).toString("utf8");
    const size = /^[0-9a-f]+ blob ([0-9]+)\n$/u.exec(header)?.[1];
    if (size === undefined) throw new Error(`git has no blob for ${name}`);
    const end = start + Number(size);
    offset = end + 1;
    return output.subarray(start, end);
  });
};

/** The text of each object name in `names`, in order. Throws on a missing object. */
export const readBlobs = (git, names) =>
  readObjects(git, names).map((bytes) => bytes.toString("utf8"));

/** The number of lines as `wc -l` counts them, plus a last line without a newline. */
export const countLines = (bytes) => {
  let lines = 0;
  for (let index = bytes.indexOf(10); index !== -1; index = bytes.indexOf(10, index + 1)) {
    lines += 1;
  }
  return bytes.length > 0 && bytes.at(-1) !== 10 ? lines + 1 : lines;
};
