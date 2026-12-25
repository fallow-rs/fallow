import { readFileSync, statSync } from "node:fs";

/**
 * `readFileSync` for a path in the project. A path that is not a regular file
 * throws, because a read of a special file can wait or can have no end.
 *
 * @param {string} file
 * @param {BufferEncoding} [encoding]
 */
export const readRegularFile = (file, encoding) => {
  if (!statSync(file).isFile()) throw new Error(`${file} is not a regular file`);
  return readFileSync(file, encoding);
};
